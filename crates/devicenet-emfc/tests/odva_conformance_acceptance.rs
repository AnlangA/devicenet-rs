//! Black-box ODVA `DeviceNet` conformance acceptance and regression tests.
//!
//! Covers:
//! 1. Preserved §1.1 spec-compliant behaviors (`0x33/1/19` `Ramp_Rate` `UDINT` ms,
//!    `0x03/1` `0x4C` Release ignoring source MAC mismatch, `0x03/1` `0x4B` Allocate
//!    allowing `Allocator != CAN header MAC`, `0x2B` retry counter reset & latch,
//!    `0x30/1` Attr `24`/`25` delegation).
//! 2. Fixed `R1`/`R3`/`R4` conformance items (`RS-01`, `RS-02`, `RS-03`, `RS-04`,
//!    `RS-06`, `RS-07`).

use core::cell::Cell;

use cip_semiconductor_objects::protocol::limits;
use cip_semiconductor_objects::{
    DeviceCapabilities, FlowControllerProfile, GasCalibrationEntry, GasCalibrationSlot,
    GasFullScale, IntInputs, IntOutputCommand, IntUpstream, RealInputs, RealOutputCommand,
    RealUpstream, SemiconductorDevice, ShortText, StandardValue, SupervisorCommand,
    SupervisorEvent, SupervisorState, ValveOverride, VendorAssemblySpec, read_gas_slot_attribute,
    visit_gas_slots, write_gas_slot_attribute,
};
use devicenet_core::protocol::{can_id, ucmm_status};
use devicenet_core::{
    BaudRate, CanFrame, CanId, CipError, ExplicitError, ExplicitGroup, IoAssemblyPair, IoDirection,
    MacId, NetworkState, ObjectDictionary, ObjectPath, PredefinedConnection, Request, TxOutcome,
};
use devicenet_device::{
    BaudSwitchMode, Device, DeviceConfig, DeviceMode, MacSwitchMode, NonvolatileStore, SwitchConfig,
};
use devicenet_emfc::{Emfc, EmfcDevice, ProductIdentity, identity, new_device};

const DUT_MAC: u8 = 2;
const MASTER_MAC: u8 = 1;
const ALT_MASTER_MAC: u8 = 5;

fn mac(raw: u8) -> MacId {
    MacId::new(raw).expect("test MAC ID must be in 0..=63")
}

fn test_identity() -> devicenet_core::Identity {
    identity(ProductIdentity {
        vendor_id: 0x0715,
        product_code: 0x0027,
        major_revision: 1,
        minor_revision: 0,
        serial_number: 0x1234_5678,
    })
}

fn can_frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::new(CanId::try_from(id).expect("valid 11-bit CAN ID"), data)
        .expect("valid <= 8-byte CAN frame")
}

const fn g2_id(node_mac: u8, msg_id: u8) -> u16 {
    0x400 | ((node_mac as u16) << 3) | (msg_id as u16)
}

const fn g1_poll_rsp_id(node_mac: u8) -> u16 {
    0x3C0 | (node_mac as u16)
}

const fn g1_cos_cyclic_id(node_mac: u8) -> u16 {
    0x340 | (node_mac as u16)
}

const fn ucmm_req_id(peer_mac: u8) -> u16 {
    0x780 | (peer_mac as u16)
}

const fn ucmm_rsp_id(server_mac: u8) -> u16 {
    0x740 | (server_mac as u16)
}

fn bring_online<D: ObjectDictionary, S: NonvolatileStore, const EXP: usize, const IO: usize>(
    dev: &mut Device<D, S, EXP, IO>,
) {
    assert_eq!(
        dev.state(),
        NetworkState::Checking,
        "device must start in Checking state"
    );
    assert!(
        dev.pending_frame().is_some(),
        "initial Dup-MAC probe must be queued"
    );
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    assert!(
        dev.pending_frame().is_some(),
        "second Dup-MAC probe must be queued at 1000 ms"
    );
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    assert_eq!(
        dev.state(),
        NetworkState::Online,
        "device must be Online after 2000 ms Dup-MAC window"
    );
}

fn exchange_explicit<
    D: ObjectDictionary,
    S: NonvolatileStore,
    const EXP: usize,
    const IO: usize,
>(
    dev: &mut Device<D, S, EXP, IO>,
    rx_id: u16,
    req_data: &[u8],
    expected_tx_id: u16,
    expected_reply: &[u8],
) {
    dev.on_frame(&can_frame(rx_id, req_data))
        .expect("device accepts request frame");
    let tx = dev
        .pending_frame()
        .expect("device queues expected reply frame");
    assert_eq!(
        tx.id().raw(),
        expected_tx_id,
        "reply CAN ID mismatch for request {req_data:02x?}"
    );
    assert_eq!(
        tx.data(),
        expected_reply,
        "reply payload mismatch for request {req_data:02x?}"
    );
    dev.tx_result(TxOutcome::Sent);
}

struct AcceptanceApp {
    supervisor: SupervisorState,
    endpoint_flag: bool,
    recipe_id: u16,
    ramp_rate_ms: u32,
    data_units: [u16; 5],
    sensor_cal_inst: [u16; 3],
    gas_slots: [GasCalibrationSlot; 2],
    last_diag: Option<u8>,
    io_closed_events: usize,
    io_opened_events: usize,
    int_flow: i16,
    int_setpoint: i16,
    int_valve: i16,
    override_mode: ValveOverride,
    real_flow: f32,
    real_setpoint: f32,
    real_valve: f32,
    fail_output: bool,
    vendor_specs: [VendorAssemblySpec; 1],
    vendor_out_err: bool,
    reads: Cell<usize>,
}

impl Default for AcceptanceApp {
    fn default() -> Self {
        let mut slot1 = GasCalibrationSlot::new(1, 13, 1)
            .with_symbol(ShortText::try_new("N2").expect("valid symbol"))
            .with_full_scale(GasFullScale::slm(10.0));
        slot1.calibration_pressure = Some(limits::GAS_CAL_DEFAULT_PRESSURE_KPA);
        let mut slot2 = GasCalibrationSlot::new(2, 4, 2)
            .with_symbol(ShortText::try_new("Ar").expect("valid symbol"))
            .with_full_scale(GasFullScale::slm(20.0));
        slot2.calibration_pressure = Some(limits::GAS_CAL_DEFAULT_PRESSURE_KPA);
        Self {
            supervisor: SupervisorState::Idle,
            endpoint_flag: false,
            recipe_id: 7,
            ramp_rate_ms: 250,
            data_units: [0x1001; 5],
            sensor_cal_inst: [0; 3],
            gas_slots: [slot1, slot2],
            last_diag: None,
            io_closed_events: 0,
            io_opened_events: 0,
            int_flow: 1000,
            int_setpoint: 2000,
            int_valve: 0x4321,
            override_mode: ValveOverride::Hold,
            real_flow: 1.25,
            real_setpoint: -2.5,
            real_valve: 0.125,
            fail_output: false,
            vendor_specs: [VendorAssemblySpec::try_new(100, IoDirection::Consumed, 10)
                .expect("valid vendor output assembly spec")],
            vendor_out_err: false,
            reads: Cell::new(0),
        }
    }
}

impl AcceptanceApp {
    fn unit_slot(class: u16, inst: u16) -> Option<usize> {
        match (class, inst) {
            (0x31, 1) => Some(0),
            (0x31, 2) => Some(1),
            (0x31, 3) => Some(2),
            (0x32, 1) => Some(3),
            (0x33, 1) => Some(4),
            _ => None,
        }
    }
}

impl SemiconductorDevice for AcceptanceApp {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        self.reads.set(self.reads.get() + 1);
        Ok(IntInputs {
            status: cip_semiconductor_objects::ExceptionStatus::from_bits(0x05),
            flow: self.int_flow,
            setpoint: self.int_setpoint,
            valve: self.int_valve,
            override_mode: self.override_mode,
            upstream: Some(IntUpstream {
                pressure: 500,
                temperature: -10,
            }),
        })
    }

    fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
        if self.fail_output {
            return Err(CipError::ObjectStateConflict);
        }
        if let Some(sp) = command.setpoint() {
            self.int_setpoint = sp;
        }
        if let Some(ov) = command.override_mode() {
            self.override_mode = ov;
        }
        if let Some(v) = command.valve() {
            self.int_valve = v;
        }
        Ok(())
    }

    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        self.reads.set(self.reads.get() + 1);
        Ok(RealInputs {
            status: cip_semiconductor_objects::ExceptionStatus::from_bits(0x05),
            flow: self.real_flow,
            setpoint: self.real_setpoint,
            valve: self.real_valve,
            override_mode: self.override_mode,
            upstream: Some(RealUpstream {
                pressure: 9.25,
                temperature: -18.5,
            }),
        })
    }

    fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
        if self.fail_output {
            return Err(CipError::ObjectStateConflict);
        }
        if let Some(sp) = command.setpoint() {
            self.real_setpoint = sp;
        }
        if let Some(ov) = command.override_mode() {
            self.override_mode = ov;
        }
        if let Some(v) = command.valve() {
            self.real_valve = v;
        }
        Ok(())
    }

    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        Ok(self.supervisor)
    }

    fn supervisor_event(&mut self, event: SupervisorEvent) {
        match event {
            SupervisorEvent::IoOpened => self.io_opened_events += 1,
            SupervisorEvent::IoClosed => self.io_closed_events += 1,
            _ => {}
        }
    }

    fn supervisor_command(&mut self, command: SupervisorCommand) -> Result<(), CipError> {
        if let SupervisorCommand::PerformDiagnostics(id) = command {
            self.last_diag = Some(id);
        }
        Ok(())
    }

    fn visit_gas_calibrations(
        &self,
        visit: &mut dyn FnMut(GasCalibrationEntry),
    ) -> Result<bool, CipError> {
        visit_gas_slots(&self.gas_slots, visit)
    }

    fn vendor_assemblies(&self) -> &[VendorAssemblySpec] {
        &self.vendor_specs
    }

    fn write_vendor_assembly(&mut self, instance: u16, _data: &[u8]) -> Result<(), CipError> {
        if instance != 100 {
            return Err(CipError::ObjectDoesNotExist);
        }
        if self.vendor_out_err {
            return Err(CipError::InvalidAttributeValue);
        }
        Ok(())
    }

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        match (path.class, path.instance, path.attribute) {
            (0x30, 1, Some(24)) => Ok(StandardValue::Bool(self.endpoint_flag)),
            (0x30, 1, Some(25)) => Ok(StandardValue::Uint(self.recipe_id)),
            (0x31..=0x33, _, Some(4)) => {
                let idx = Self::unit_slot(path.class, path.instance)
                    .ok_or(CipError::ObjectDoesNotExist)?;
                let unit = *self
                    .data_units
                    .get(idx)
                    .ok_or(CipError::ObjectDoesNotExist)?;
                Ok(StandardValue::Uint(unit))
            }
            (0x31, inst @ 1..=3, Some(35)) => {
                let idx = usize::from(inst - 1);
                let val = *self
                    .sensor_cal_inst
                    .get(idx)
                    .ok_or(CipError::ObjectDoesNotExist)?;
                Ok(StandardValue::Uint(val))
            }
            (0x33, 1, Some(5)) => Ok(StandardValue::Usint(0)),
            (0x33, 1, Some(19)) => Ok(StandardValue::Udint(self.ramp_rate_ms)),
            (0x34, 1..=2, _) => read_gas_slot_attribute(&self.gas_slots, path),
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    fn write_standard(&mut self, path: ObjectPath, value: StandardValue) -> Result<(), CipError> {
        match (path.class, path.instance, path.attribute, value) {
            // Deliberately permissive so the supervisor test detects a forwarded SET.
            (0x30, 1, Some(24), StandardValue::Bytes(raw)) => {
                let &[b] = raw.as_slice() else {
                    return Err(if raw.is_empty() {
                        CipError::NotEnoughData
                    } else {
                        CipError::TooMuchData
                    });
                };
                match b {
                    0 => self.endpoint_flag = false,
                    1 => self.endpoint_flag = true,
                    _ => return Err(CipError::InvalidAttributeValue),
                }
                Ok(())
            }
            (0x30, 1, Some(25), StandardValue::Bytes(raw)) => {
                let bytes: [u8; 2] = raw
                    .as_slice()
                    .try_into()
                    .map_err(|_err| CipError::InvalidAttributeValue)?;
                self.recipe_id = u16::from_le_bytes(bytes);
                Ok(())
            }
            (0x31..=0x33, _, Some(4), StandardValue::Uint(units)) => {
                let idx = Self::unit_slot(path.class, path.instance)
                    .ok_or(CipError::ObjectDoesNotExist)?;
                if let Some(slot) = self.data_units.get_mut(idx) {
                    *slot = units;
                }
                Ok(())
            }
            (0x31, inst @ 1..=3, Some(35), StandardValue::Uint(cal_id)) => {
                let idx = usize::from(inst - 1);
                if let Some(slot) = self.sensor_cal_inst.get_mut(idx) {
                    *slot = cal_id;
                }
                Ok(())
            }
            (0x33, 1, Some(19), StandardValue::Bytes(raw)) => {
                let bytes: [u8; 4] = raw.as_slice().try_into().map_err(|_err| {
                    if raw.len() < 4 {
                        CipError::NotEnoughData
                    } else {
                        CipError::TooMuchData
                    }
                })?;
                self.ramp_rate_ms = u32::from_le_bytes(bytes);
                Ok(())
            }
            (0x34, 1..=2, _, val) => write_gas_slot_attribute(&mut self.gas_slots, path, val),
            _ => Err(CipError::AttributeNotSupported),
        }
    }
}

#[derive(Default)]
struct MemoryStore {
    mac: Option<u8>,
    baud: Option<u8>,
    boi: Option<u8>,
}

impl NonvolatileStore for MemoryStore {
    fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        let val = match (key.class, key.instance, key.attribute) {
            (0x03, 1, Some(1)) => self.mac,
            (0x03, 1, Some(2)) => self.baud,
            (0x03, 1, Some(3)) => self.boi,
            _ => None,
        };
        let Some(byte) = val else {
            return Ok(None);
        };
        let dst = out.first_mut().ok_or(CipError::ReplyDataTooLarge)?;
        *dst = byte;
        Ok(Some(1))
    }

    fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
        let &[byte] = data else {
            return Err(CipError::InvalidAttributeValue);
        };
        match (key.class, key.instance, key.attribute) {
            (0x03, 1, Some(1)) => self.mac = Some(byte),
            (0x03, 1, Some(2)) => self.baud = Some(byte),
            (0x03, 1, Some(3)) => self.boi = Some(byte),
            _ => {}
        }
        Ok(())
    }

    fn clear_all(&mut self) -> Result<(), CipError> {
        self.mac = None;
        self.baud = None;
        self.boi = None;
        Ok(())
    }
}

// ============================================================================
// 1. Preserved §1.1 Spec-Compliant Behaviors
// ============================================================================

#[test]
fn preserved_ramp_rate_0x33_1_19_is_udint_ms() {
    let mut dev: EmfcDevice<AcceptanceApp> = new_device(
        DeviceConfig::new(mac(DUT_MAC), test_identity()).with_mode(DeviceMode::Local),
        AcceptanceApp::default(),
        DeviceCapabilities::emfc(),
    );
    let mut out = [0u8; 8];

    // 0x33/1/19 Ramp_Rate as UDINT (4 bytes LE) in ms.
    assert_eq!(
        dev.dispatch(Request::get_attribute(0x33, 1, 19), &mut out),
        Ok(4),
        "0x33/1/19 GET must encode 4-byte UDINT"
    );
    assert_eq!(
        out.get(..4),
        Some(&250u32.to_le_bytes()[..]),
        "initial Ramp_Rate must be 250 ms"
    );

    let new_ramp_ms = 12_345u32;
    assert_eq!(
        dev.dispatch(
            Request::set_attribute(0x33, 1, 19, &new_ramp_ms.to_le_bytes()),
            &mut out
        ),
        Ok(0),
        "0x33/1/19 SET must accept 4-byte UDINT"
    );
    assert_eq!(
        dev.dispatch(Request::get_attribute(0x33, 1, 19), &mut out),
        Ok(4),
        "0x33/1/19 GET after SET must return 4 bytes"
    );
    assert_eq!(
        out.get(..4),
        Some(&new_ramp_ms.to_le_bytes()[..]),
        "0x33/1/19 must persist updated UDINT ms"
    );
    assert_eq!(
        dev.dispatch(Request::set_attribute(0x33, 1, 19, &[1, 2]), &mut out),
        Err(ExplicitError::from(CipError::NotEnoughData)),
        "2-byte write to UDINT Ramp_Rate must fail with NotEnoughData"
    );
}

#[test]
fn supervisor_endpoint_is_read_only_and_recipe_is_writable() {
    // CIP Vol. 1 Ed. 3.37 Table 5A-35.2 and §§5A-35.3.16–17.
    let mut dev: EmfcDevice<AcceptanceApp> = new_device(
        DeviceConfig::new(mac(DUT_MAC), test_identity()).with_mode(DeviceMode::Local),
        AcceptanceApp::default(),
        DeviceCapabilities::emfc(),
    );
    let mut out = [0u8; 2];

    assert_eq!(
        dev.dispatch(Request::get_attribute(0x30, 1, 24), &mut out),
        Ok(1),
        "0x30/1/24 Endpoint GET must encode 1-byte BOOL"
    );
    assert_eq!(out.first(), Some(&0u8), "initial Endpoint must be false");
    assert_eq!(
        dev.dispatch(Request::set_attribute(0x30, 1, 24, &[1]), &mut out),
        Err(ExplicitError::from(CipError::AttributeNotSettable)),
        "0x30/1/24 Endpoint SET must return 0x0E even when the backend allows writes"
    );
    assert_eq!(
        dev.dispatch(Request::get_attribute(0x30, 1, 24), &mut out),
        Ok(1),
        "0x30/1/24 Endpoint GET after rejected SET must return 1 byte"
    );
    assert_eq!(out.first(), Some(&0u8), "Endpoint must remain false");

    assert_eq!(
        dev.dispatch(Request::get_attribute(0x30, 1, 25), &mut out),
        Ok(2),
        "0x30/1/25 Recipe GET must encode 2-byte UINT"
    );
    assert_eq!(
        out.get(..2),
        Some(&7u16.to_le_bytes()[..]),
        "initial Recipe must be 7"
    );
    assert_eq!(
        dev.dispatch(
            Request::set_attribute(0x30, 1, 25, &420u16.to_le_bytes()),
            &mut out
        ),
        Ok(0),
        "0x30/1/25 Recipe SET must accept 2-byte UINT"
    );
    assert_eq!(
        dev.dispatch(Request::get_attribute(0x30, 1, 25), &mut out),
        Ok(2),
        "0x30/1/25 Recipe GET after SET must return 2 bytes"
    );
    assert_eq!(
        out.get(..2),
        Some(&420u16.to_le_bytes()[..]),
        "Recipe must reflect updated UINT"
    );
}

#[test]
fn preserved_0x03_allocate_and_release_allow_can_header_mac_mismatch() {
    let mut dev: EmfcDevice<AcceptanceApp> = new_device(
        DeviceConfig::group2_only(mac(DUT_MAC), test_identity()),
        AcceptanceApp::default(),
        DeviceCapabilities::emfc(),
    );
    dev.select_poll(IoAssemblyPair::new(Some(2), Some(7)))
        .expect("EMFC supports default Poll (2, 7)");
    bring_online(&mut dev);

    // 0x4B Allocate: CAN header source MAC = MASTER_MAC (1), Allocator's MAC ID = ALT_MASTER_MAC (5).
    exchange_explicit(
        &mut dev,
        g2_id(DUT_MAC, 6),
        &[MASTER_MAC, 0x4B, 0x03, 0x01, 0x03, ALT_MASTER_MAC],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0xCB, 0x00],
    );

    // Verify 0x03/1/5 Allocation_Info records Allocator's MAC ID (5), not CAN header MAC (1).
    let mut out = [0u8; 4];
    assert_eq!(
        dev.dispatch(Request::get_attribute(0x03, 1, 5), &mut out),
        Ok(2),
        "0x03/1/5 Allocation_Info must return 2 bytes"
    );
    assert_eq!(
        out.get(..2),
        Some(&[0x03u8, ALT_MASTER_MAC][..]),
        "Allocation_Info must store Allocator's MAC ID even when != CAN header MAC"
    );

    // 0x4C Release: sent with CAN source MAC = 7 != owner MAC (5) and != initial requester MAC (1).
    let other_mac = 7u8;
    exchange_explicit(
        &mut dev,
        g2_id(DUT_MAC, 6),
        &[other_mac, 0x4C, 0x03, 0x01, 0x03],
        g2_id(DUT_MAC, 3),
        &[other_mac, 0xCC],
    );

    assert_eq!(
        dev.dispatch(Request::get_attribute(0x03, 1, 5), &mut out),
        Ok(2),
        "0x03/1/5 after Release must return 2 bytes"
    );
    assert_eq!(
        out.get(..2),
        Some(&[0x00u8, 0xFF][..]),
        "Release from different CAN source MAC must release ownership cleanly"
    );
}

#[test]
fn preserved_0x2b_ack_handler_retry_counter_resets_on_set_and_latches_limit() {
    let mut dev: EmfcDevice<AcceptanceApp> = new_device(
        DeviceConfig::group2_only(mac(DUT_MAC), test_identity()),
        AcceptanceApp::default(),
        DeviceCapabilities::emfc(),
    );
    dev.select_predefined(
        PredefinedConnection::ChangeOfState,
        IoAssemblyPair::new(Some(2), None),
    )
    .expect("COS input assembly 2 supported");
    bring_online(&mut dev);

    // Allocate Explicit + COS (0x11) with ACK enabled.
    exchange_explicit(
        &mut dev,
        g2_id(DUT_MAC, 6),
        &[MASTER_MAC, 0x4B, 0x03, 0x01, 0x11, MASTER_MAC],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0xCB, 0x00],
    );

    // Set Ack_Timer (0x2B/1/1) = 100 ms, Retry_Limit (0x2B/1/2) = 2.
    exchange_explicit(
        &mut dev,
        g2_id(DUT_MAC, 4),
        &[MASTER_MAC, 0x10, 0x2B, 0x01, 0x01, 100, 0],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0x90, 100, 0],
    );
    exchange_explicit(
        &mut dev,
        g2_id(DUT_MAC, 4),
        &[MASTER_MAC, 0x10, 0x2B, 0x01, 0x02, 2],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0x90],
    );

    // Establish COS Connection Instance 4 with EPR = 1000 ms (triggers initial COS frame).
    exchange_explicit(
        &mut dev,
        g2_id(DUT_MAC, 4),
        &[MASTER_MAC, 0x10, 0x05, 0x04, 0x09, 0xE8, 0x03],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0x90, 0xE8, 0x03],
    );

    // Drain initial COS production at t = 2000 ms.
    let initial = dev
        .pending_frame()
        .expect("initial COS frame must be queued");
    assert_eq!(
        initial.id().raw(),
        g1_cos_cyclic_id(DUT_MAC),
        "COS producer must use Group 1 MsgID 13"
    );
    dev.tx_result(TxOutcome::Sent);

    // At t = 2100 ms: Retry 1 fires (retries = 1 < 2), retry_limit_reached not yet latched.
    dev.on_time(2_100);
    assert_eq!(
        dev.pending_frame().map(|f| f.id().raw()),
        Some(g1_cos_cyclic_id(DUT_MAC)),
        "first COS retry must fire after Ack_Timer (100 ms)"
    );
    dev.tx_result(TxOutcome::Sent);
    assert!(
        !dev.take_retry_limit_reached(),
        "retry_limit_reached must remain false before limit is exhausted"
    );

    // SET 0x2B/1/2 Retry_Limit = 1 mid-sequence: resets active retries counter back to 0.
    exchange_explicit(
        &mut dev,
        g2_id(DUT_MAC, 4),
        &[MASTER_MAC, 0x10, 0x2B, 0x01, 0x02, 1],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0x90],
    );

    // At t = 2200 ms: Because retries reset to 0 on SET, one full retry occurs (retries 0 -> 1 == limit 1)
    // and latches retry_limit_reached.
    dev.on_time(2_200);
    assert_eq!(
        dev.pending_frame().map(|f| f.id().raw()),
        Some(g1_cos_cyclic_id(DUT_MAC)),
        "after SET Retry_Limit=1 resets retries=0, one more retry must be transmitted"
    );
    dev.tx_result(TxOutcome::Sent);
    assert!(
        dev.take_retry_limit_reached(),
        "retry_limit_reached must latch once retries reach retry_limit"
    );
    assert!(
        !dev.take_retry_limit_reached(),
        "take_retry_limit_reached must clear the latch on read"
    );
}

// ============================================================================
// 2. Fixed R1/R3/R4 Conformance Items
// ============================================================================

#[test]
fn rs01_input_assemblies_6_and_18_put_override_before_valve() {
    let mut profile = Emfc::with_capabilities(
        AcceptanceApp {
            int_flow: 0x1122,
            int_setpoint: 0x3344,
            override_mode: ValveOverride::Closed,
            int_valve: 0x5566,
            real_flow: 1.25,
            real_setpoint: -2.5,
            real_valve: 0.125,
            ..AcceptanceApp::default()
        },
        DeviceCapabilities::emfc(),
    );

    // Input Assembly 6 (8 B): [Status(1), Flow(2), Setpoint(2), Override(1), Valve(2)]
    let mut buf6 = [0u8; 8];
    assert_eq!(
        profile.dispatch(Request::get_attribute(0x04, 6, 3), &mut buf6),
        Ok(8),
        "Input Assembly 6 must be 8 bytes"
    );
    assert_eq!(
        buf6,
        [0x05, 0x22, 0x11, 0x44, 0x33, 0x01, 0x66, 0x55],
        "Assembly 6 wire order must be [Status, Flow, Setpoint, Override, Valve]"
    );

    // Input Assembly 18 (14 B): [Status(1), Flow(4), Setpoint(4), Override(1), Valve(4)]
    let mut buf18 = [0u8; 14];
    assert_eq!(
        profile.dispatch(Request::get_attribute(0x04, 18, 3), &mut buf18),
        Ok(14),
        "Input Assembly 18 must be 14 bytes"
    );
    let mut want18 = [0u8; 14];
    want18[0] = 0x05;
    want18[1..5].copy_from_slice(&1.25f32.to_le_bytes());
    want18[5..9].copy_from_slice(&(-2.5f32).to_le_bytes());
    want18[9] = 0x01; // ValveOverride::Closed
    want18[10..14].copy_from_slice(&0.125f32.to_le_bytes());
    assert_eq!(
        buf18, want18,
        "Assembly 18 wire order must be [Status, Flow, Setpoint, Override, Valve]"
    );
}

fn establish_poll_dev(pair: IoAssemblyPair, epr_ms: u16) -> EmfcDevice<AcceptanceApp> {
    let mut dev: EmfcDevice<AcceptanceApp> = new_device(
        DeviceConfig::group2_only(mac(DUT_MAC), test_identity()),
        AcceptanceApp::default(),
        DeviceCapabilities::emfc(),
    );
    dev.select_poll(pair)
        .expect("EMFC supports requested Poll pair");
    bring_online(&mut dev);
    exchange_explicit(
        &mut dev,
        g2_id(DUT_MAC, 6),
        &[MASTER_MAC, 0x4B, 0x03, 0x01, 0x03, MASTER_MAC],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0xCB, 0x00],
    );
    let [lo, hi] = epr_ms.to_le_bytes();
    exchange_explicit(
        &mut dev,
        g2_id(DUT_MAC, 4),
        &[MASTER_MAC, 0x10, 0x05, 0x02, 0x09, lo, hi],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0x90, lo, hi],
    );
    dev
}

#[test]
fn rs02_poll_output_set_error_emits_zero_byte_reply_and_refreshes_epr() {
    // Vol. 3 §3-11.2 / CT31.5 Tests 37-39: produced_len <= 8 (Input 2 = 3 B, Output 7 = 2 B).
    // Valid-length Poll SET Err emits 0-byte reply on 0x3C2 and refreshes Connection 2 EPR (watchdog = 4 * 100 ms).
    let mut dev = establish_poll_dev(IoAssemblyPair::new(Some(2), Some(7)), 100);
    dev.on_time(2_300);
    dev.dictionary_mut().app_mut().fail_output = true;
    let reads_before = dev.dictionary().app().reads.get();
    dev.on_frame(&can_frame(g2_id(DUT_MAC, 5), &[0xFF, 0xFF]))
        .expect("device processes valid-length Poll command on SET error");
    let empty_rsp = dev
        .pending_frame()
        .expect("RS-02 (<=8B): Poll SET error must emit 0-byte Poll Response on 0x3C2");
    assert_eq!(
        empty_rsp.id().raw(),
        g1_poll_rsp_id(DUT_MAC),
        "0-byte Poll error reply must use Group 1 MsgID 15"
    );
    assert!(
        empty_rsp.data().is_empty(),
        "RS-02 (<=8B): Poll SET error reply length must be 0 bytes"
    );
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(
        dev.dictionary().app().reads.get(),
        reads_before,
        "RS-02: Poll SET error must skip input GET"
    );

    // Advance past initial 2400 ms watchdog to 2550 ms (< 2300 + 400): Connection 2 stays Established.
    dev.on_time(2_550);
    assert!(
        !dev.indicator_status().has_io_timed_out,
        "RS-02: 0-byte Poll reply must refresh Connection 2 EPR watchdog"
    );
    let mut state_out = [0u8; 4];
    assert_eq!(
        dev.dispatch(Request::get_attribute(0x05, 2, 1), &mut state_out),
        Ok(1),
        "0x05/2/1 State GET succeeds"
    );
    assert_eq!(
        state_out.first(),
        Some(&3u8),
        "Connection 2 must remain Established (3) after EPR refresh"
    );

    // Oversized (> limit 2) Poll command 0xFF 0xFF 0xFF must return None.
    dev.on_frame(&can_frame(g2_id(DUT_MAC, 5), &[0xFF, 0xFF, 0xFF]))
        .expect("device drops oversized Poll command cleanly");
    assert!(
        dev.pending_frame().is_none(),
        "RS-02: oversized (> limit) Poll command must not emit a reply"
    );
}

#[test]
fn rs02_poll_output_set_error_emits_0x3f_and_preserves_fragmented_reply() {
    // Vol. 3 §3-11.2 / Group 2 Server Tests 2-3: produced_len > 8 (Input 18 = 14 B, Output 20 = 5 B).
    let mut dev = establish_poll_dev(IoAssemblyPair::new(Some(18), Some(20)), 1_000);
    let reads_before = dev.dictionary().app().reads.get();

    // 1. Invalid Poll output command (ValveOverride = 0x55 -> Err) emits [0x3F] and skips GET.
    dev.on_frame(&can_frame(g2_id(DUT_MAC, 5), &[0x55, 0, 0, 0, 0]))
        .expect("device processes invalid Poll command");
    let rsp1 = dev
        .pending_frame()
        .expect("RS-02 (>8B): Poll SET error must emit [0x3F] reply");
    assert_eq!(
        (rsp1.id().raw(), rsp1.data()),
        (g1_poll_rsp_id(DUT_MAC), &[0x3Fu8][..]),
        "RS-02 (>8B): Poll SET error must emit single-fragment empty Poll reply [0x3F]"
    );
    dev.tx_result(TxOutcome::Sent);

    // 2. Application rejects output write -> emits [0x3F] and skips GET.
    dev.dictionary_mut().app_mut().fail_output = true;
    dev.on_frame(&can_frame(g2_id(DUT_MAC, 5), &[0x00, 0, 0, 0, 0]))
        .expect("device processes rejected Poll command");
    let rsp2 = dev
        .pending_frame()
        .expect("RS-02 (>8B): application SET error must emit [0x3F] reply");
    assert_eq!(
        (rsp2.id().raw(), rsp2.data()),
        (g1_poll_rsp_id(DUT_MAC), &[0x3Fu8][..]),
        "RS-02 (>8B): application SET error must emit [0x3F]"
    );
    dev.tx_result(TxOutcome::Sent);
    dev.dictionary_mut().app_mut().fail_output = false;
    assert_eq!(
        dev.dictionary().app().reads.get(),
        reads_before,
        "RS-02 (>8B): Poll SET errors must skip input GET"
    );

    // 3. Oversized (> limit 5) Poll command emits None.
    dev.on_frame(&can_frame(g2_id(DUT_MAC, 5), &[0x00; 6]))
        .expect("device drops oversized 6-byte Poll command");
    assert!(
        dev.pending_frame().is_none(),
        "RS-02 (>8B): oversized (> limit) Poll command must emit None"
    );

    // 4. Subsequent valid Poll command produces the complete 2-fragment 14-byte reply intact.
    let sp_bytes = 3.5f32.to_le_bytes();
    dev.on_frame(&can_frame(
        g2_id(DUT_MAC, 5),
        &[0x00, sp_bytes[0], sp_bytes[1], sp_bytes[2], sp_bytes[3]],
    ))
    .expect("valid Poll command succeeds after prior output SET error");

    let mut reassembled = [0u8; 14];
    for (idx, (hdr, dst_range)) in [(0x00u8, 0..7usize), (0x81u8, 7..14usize)]
        .into_iter()
        .enumerate()
    {
        let frag = dev
            .pending_frame()
            .expect("fragment of 14-byte Poll reply queued");
        assert_eq!(
            frag.id().raw(),
            g1_poll_rsp_id(DUT_MAC),
            "Poll fragment {idx} must use Group 1 MsgID 15"
        );
        assert_eq!(frag.data().len(), 8, "Poll fragment {idx} must be 8 bytes");
        assert_eq!(
            frag.data().first(),
            Some(&hdr),
            "Poll fragment {idx} header mismatch"
        );
        let dst = reassembled.get_mut(dst_range).expect("14-byte destination");
        dst.copy_from_slice(frag.data().get(1..8).expect("7 data bytes per fragment"));
        dev.tx_result(TxOutcome::Sent);
    }

    assert!(
        dev.pending_frame().is_none(),
        "no trailing frames after complete 14-byte Poll reply"
    );
    assert_eq!(
        reassembled.get(5..9),
        Some(&3.5f32.to_le_bytes()[..]),
        "reassembled Poll reply must carry the updated setpoint without corruption"
    );
}

#[test]
fn rs03_rs04_gas_full_scale_units_defaults_class0_set_and_subclass() {
    struct MinimalGasApp;
    impl SemiconductorDevice for MinimalGasApp {
        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            Ok(IntInputs::default())
        }
        fn apply_int_outputs(&mut self, _cmd: IntOutputCommand) -> Result<(), CipError> {
            Ok(())
        }
        fn visit_gas_calibrations(
            &self,
            visit: &mut dyn FnMut(GasCalibrationEntry),
        ) -> Result<bool, CipError> {
            visit(GasCalibrationEntry {
                instance: 1,
                gas_standard_number: 13,
                valid_sensor_instance: 1,
            });
            Ok(true)
        }
    }

    // RS-03: GAS_FULL_SCALE_DEFAULT_UNITS == 0x1401 (SLM).
    assert_eq!(
        limits::GAS_FULL_SCALE_DEFAULT_UNITS,
        0x1401,
        "GAS_FULL_SCALE_DEFAULT_UNITS must be 0x1401 (SLM)"
    );
    assert_eq!(
        GasFullScale::slm(50.0).units,
        0x1401,
        "GasFullScale::slm must use 0x1401"
    );
    // §D-2.7 distinguishes SCCM from SLM even for the same REAL magnitude.
    for (scale, unit) in [
        (GasFullScale::sccm(50.0), 0x1400u16),
        (GasFullScale::try_sccm(50.0).unwrap(), 0x1400),
        (GasFullScale::slm(50.0), 0x1401),
        (GasFullScale::try_slm(50.0).unwrap(), 0x1401),
    ] {
        let mut wire = [0u8; 6];
        assert_eq!(scale.encode(&mut wire), Ok(6));
        assert_eq!(wire[..4], 50.0f32.to_le_bytes());
        assert_eq!(wire[4..], unit.to_le_bytes());
    }

    // RS-04: Calibration_Pressure default 101.32 kPa & GasFullScale::try_new(0.0, 0) accepted.
    assert_eq!(
        limits::GAS_CAL_DEFAULT_PRESSURE_KPA.to_bits(),
        101.32f32.to_bits(),
        "GAS_CAL_DEFAULT_PRESSURE_KPA must be 101.32"
    );
    let zero_fs = GasFullScale::try_new(0.0, 0)
        .expect("GasFullScale::try_new(0.0, 0) must be accepted for wire default");
    assert_eq!(
        (zero_fs.amount.to_bits(), zero_fs.units),
        (0.0f32.to_bits(), 0),
        "zero GasFullScale must preserve (0.0, 0)"
    );

    let mut dev: EmfcDevice<AcceptanceApp> = new_device(
        DeviceConfig::new(mac(DUT_MAC), test_identity()).with_mode(DeviceMode::Local),
        AcceptanceApp::default(),
        DeviceCapabilities::emfc(),
    );
    let mut out = [0u8; 16];

    // 0x34/0 SET: supported RO attrs 1..=3 -> 0x0E (AttributeNotSettable); unsupported attr 200 -> 0x14 (AttributeNotSupported).
    for ro_attr in [1u16, 2, 3] {
        assert_eq!(
            dev.dispatch(Request::set_attribute(0x34, 0, ro_attr, &[1, 0]), &mut out),
            Err(ExplicitError::from(CipError::AttributeNotSettable)),
            "0x34/0 SET on RO attr {ro_attr} must return 0x0E AttributeNotSettable"
        );
    }
    assert_eq!(
        dev.dispatch(Request::set_attribute(0x34, 0, 200, &[1, 0]), &mut out),
        Err(ExplicitError::from(CipError::AttributeNotSupported)),
        "0x34/0 SET on unsupported attr 200 must return 0x14 AttributeNotSupported"
    );

    // 0x34/1/95 Calibration_Pressure GET returns 101.32.
    assert_eq!(
        dev.dispatch(Request::get_attribute(0x34, 1, 95), &mut out),
        Ok(4),
        "0x34/1/95 GET must return 4-byte REAL"
    );
    assert_eq!(
        out.get(..4),
        Some(&101.32f32.to_le_bytes()[..]),
        "0x34/1/95 Calibration_Pressure default must be 101.32"
    );

    // 0x34/<inst>/99 Subclass returns 0x14 (AttributeNotSupported) when unimplemented.
    let mut min_emfc = Emfc::new(MinimalGasApp);
    assert_eq!(
        min_emfc.dispatch(Request::get_attribute(0x34, 1, 99), &mut out),
        Err(ExplicitError::from(CipError::AttributeNotSupported)),
        "0x34/1/99 GET when unimplemented must return 0x14 AttributeNotSupported"
    );
    assert_eq!(
        min_emfc.dispatch(Request::set_attribute(0x34, 1, 99, &[1, 0]), &mut out),
        Err(ExplicitError::from(CipError::AttributeNotSupported)),
        "0x34/1/99 SET when unimplemented must return 0x14 AttributeNotSupported"
    );
}

#[test]
fn rs04_data_units_match_the_sensor_or_controller_and_require_idle() {
    let mut dev: EmfcDevice<AcceptanceApp> = new_device(
        DeviceConfig::new(mac(DUT_MAC), test_identity()).with_mode(DeviceMode::Local),
        AcceptanceApp::default(),
        DeviceCapabilities::emfc(),
    );
    let mut out = [0u8; 8];

    // Tables 6-39.1, 6-39.11–14 and Appendix D, with a permissive backend.
    let unit_targets = [
        (0x31u16, 1u16, 0x1400u16, 0x1494u16),
        (0x31, 2, 0x1300, 0x1400),
        (0x31, 3, 0x1200, 0x1208),
        (0x32, 1, 0x1007, 0x1100),
        (0x33, 1, 0x2d00, 0x1300),
    ];
    for &(class, inst, unit, invalid) in &unit_targets {
        assert_eq!(
            dev.dispatch(
                Request::set_attribute(class, inst, 4, &unit.to_le_bytes()),
                &mut out
            ),
            Ok(0),
            "Data_Units SET on 0x{class:02X}/{inst}/4 must succeed when Idle"
        );
        assert_eq!(
            dev.dispatch(
                Request::set_attribute(class, inst, 4, &invalid.to_le_bytes()),
                &mut out
            ),
            Err(ExplicitError::from(CipError::InvalidAttributeValue)),
        );
        assert_eq!(
            dev.dispatch(Request::get_attribute(class, inst, 4), &mut out),
            Ok(2)
        );
        assert_eq!(out[..2], unit.to_le_bytes());
    }

    // Data_Units SET on 0x31..=0x33 rejects non-Idle supervisor states with 0x0C ObjectStateConflict.
    for non_idle in [
        SupervisorState::SelfTesting,
        SupervisorState::Executing,
        SupervisorState::Abort,
        SupervisorState::CriticalFault,
    ] {
        dev.dictionary_mut().app_mut().supervisor = non_idle;
        for &(class, inst, unit, _) in &unit_targets {
            assert_eq!(
                dev.dispatch(
                    Request::set_attribute(class, inst, 4, &unit.to_le_bytes()),
                    &mut out
                ),
                Err(ExplicitError::from(CipError::ObjectStateConflict)),
                "Data_Units SET on 0x{class:02X}/{inst}/4 in {non_idle} must return 0x0C"
            );
        }
    }
    dev.dictionary_mut().app_mut().data_units[0] = 0x1300;
    assert_eq!(
        dev.dispatch(Request::get_attribute(0x31, 1, 4), &mut out),
        Err(ExplicitError::from(CipError::InvalidAttributeValue)),
        "an invalid stored unit cannot be advertised by the flow sensor"
    );
}

#[test]
fn rs04_sensor_attr35_rejects_other_sensor_and_diag_1_to_127() {
    let mut dev: EmfcDevice<AcceptanceApp> = new_device(
        DeviceConfig::new(mac(DUT_MAC), test_identity()).with_mode(DeviceMode::Local),
        AcceptanceApp::default(),
        DeviceCapabilities::emfc(),
    );
    let mut out = [0u8; 8];

    // 0x31/<inst>/35 rejects another sensor's calibration ID (0x09 InvalidAttributeValue).
    // Slot 1 has valid_sensor_instance = 1; Slot 2 has valid_sensor_instance = 2.
    assert_eq!(
        dev.dispatch(
            Request::set_attribute(0x31, 1, 35, &1u16.to_le_bytes()),
            &mut out
        ),
        Ok(0),
        "0x31/1/35 must accept slot 1 (valid_sensor_instance = 1)"
    );
    assert_eq!(
        dev.dispatch(
            Request::set_attribute(0x31, 1, 35, &2u16.to_le_bytes()),
            &mut out
        ),
        Err(ExplicitError::from(CipError::InvalidAttributeValue)),
        "0x31/1/35 must reject slot 2 belonging to sensor 2 with 0x09"
    );
    assert_eq!(
        dev.dispatch(
            Request::set_attribute(0x31, 2, 35, &1u16.to_le_bytes()),
            &mut out
        ),
        Err(ExplicitError::from(CipError::InvalidAttributeValue)),
        "0x31/2/35 must reject slot 1 belonging to sensor 1 with 0x09"
    );
    assert_eq!(
        dev.dispatch(
            Request::set_attribute(0x31, 1, 35, &99u16.to_le_bytes()),
            &mut out
        ),
        Err(ExplicitError::from(CipError::InvalidAttributeValue)),
        "0x31/1/35 must reject unknown calibration instance with 0x09"
    );

    // 0x30/1 Perform_Diagnostics (0x4E): CIP_PCTS §5.2 p. 268 rejects reserved/undefined TestID 1..=127 (0x20),
    // while permitting standard 0 and vendor-specific 128..=255.
    for invalid_id in [1u8, 32, 63, 64, 96, 127] {
        assert_eq!(
            dev.dispatch(Request::service(0x4E, 0x30, 1, &[invalid_id]), &mut out),
            Err(ExplicitError::from(CipError::InvalidParameter)),
            "0x30/1 Perform_Diagnostics must reject reserved/undefined TestID {invalid_id}"
        );
    }
    for valid_id in [0u8, 128, 255] {
        assert_eq!(
            dev.dispatch(Request::service(0x4E, 0x30, 1, &[valid_id]), &mut out),
            Ok(0),
            "0x30/1 Perform_Diagnostics must permit TestID {valid_id}"
        );
        assert_eq!(
            dev.dictionary().app().last_diag,
            Some(valid_id),
            "Perform_Diagnostics must forward TestID {valid_id} to device"
        );
    }
}

#[test]
fn rs04_on_io_close_respects_has_io_and_mfc_emfc_capabilities_include_real_fp() {
    // 1. DeviceCapabilities::mfc() and DeviceCapabilities::emfc() both enable REAL and FP assemblies.
    let mfc_caps = DeviceCapabilities::mfc();
    let emfc_caps = DeviceCapabilities::emfc();
    assert!(
        mfc_caps.supports_real(),
        "DeviceCapabilities::mfc() must support REAL"
    );
    assert!(
        emfc_caps.supports_real(),
        "DeviceCapabilities::emfc() must support REAL"
    );

    let mfc_profile = FlowControllerProfile::<_, 1>::new(AcceptanceApp::default(), mfc_caps);
    assert!(
        mfc_profile
            .poll_mapping(IoAssemblyPair::new(Some(14), Some(19)))
            .is_ok(),
        "MFC default capabilities must support FP assemblies (14, 19)"
    );

    let emfc_profile = Emfc::new(AcceptanceApp::default());
    for (in_asm, out_asm) in [(14u16, 19u16), (18, 20), (23, 19)] {
        assert!(
            emfc_profile
                .poll_mapping(IoAssemblyPair::new(Some(in_asm), Some(out_asm)))
                .is_ok(),
            "EMFC default capabilities must support FP assemblies ({in_asm}, {out_asm})"
        );
    }

    // 2. on_io_close respects has_io(): IoClosed fires only on closing the last open I/O connection.
    let mut profile = FlowControllerProfile::<_, 3>::new(AcceptanceApp::default(), emfc_caps);
    let pair_a = IoAssemblyPair::new(Some(14), Some(19));
    let pair_b = IoAssemblyPair::new(Some(18), Some(20));

    // Closing when no I/O connection is open must NOT fire IoClosed.
    profile.on_io_close(pair_a);
    assert_eq!(
        profile.device().io_closed_events,
        0,
        "on_io_close must not fire IoClosed when no I/O is open"
    );

    profile.on_io_open(pair_a).expect("first I/O opens");
    profile.on_io_open(pair_b).expect("second I/O opens");
    profile.on_io_close(pair_a);
    assert_eq!(
        profile.device().io_closed_events,
        0,
        "on_io_close must not fire IoClosed while second I/O connection remains open"
    );
    profile.on_io_close(pair_b);
    assert_eq!(
        profile.device().io_closed_events,
        1,
        "on_io_close must fire IoClosed when the last I/O connection closes"
    );
}

#[test]
fn rs06_ucmm_group2_open_errors_and_reserved_body_formats() {
    let mut dev: EmfcDevice<AcceptanceApp> = new_device(
        DeviceConfig::ucmm(mac(DUT_MAC), test_identity()),
        AcceptanceApp::default(),
        DeviceCapabilities::emfc(),
    );
    bring_online(&mut dev);

    let group2_sel = ExplicitGroup::Two.as_u8() << can_id::UCMM_GROUP_SHIFT;

    // 1. Reserved body formats 5..=0x0F must return 0x20 (InvalidParameter).
    for fmt in 5u8..=0x0F {
        exchange_explicit(
            &mut dev,
            ucmm_req_id(MASTER_MAC),
            &[DUT_MAC, 0x4B, fmt, group2_sel | 0x01],
            ucmm_rsp_id(DUT_MAC),
            &[MASTER_MAC, 0x94, 0x20, 0xFF],
        );
    }

    // 2. Open Group 2 UCMM connection (format 0, Group 2).
    exchange_explicit(
        &mut dev,
        ucmm_req_id(MASTER_MAC),
        &[DUT_MAC, 0x4B, 0x00, group2_sel | 0x01],
        ucmm_rsp_id(DUT_MAC),
        &[MASTER_MAC, 0xCB, 0x00, 0x10, 0x06, 0x00],
    );

    // 3. Second Group 2 Open from same peer while active must return (0x02, 0x02) NO_MORE_CONNECTIONS, never (0x02, 0x04).
    exchange_explicit(
        &mut dev,
        ucmm_req_id(MASTER_MAC),
        &[DUT_MAC, 0x4B, 0x00, group2_sel | 0x01],
        ucmm_rsp_id(DUT_MAC),
        &[MASTER_MAC, 0x94, 0x02, ucmm_status::NO_MORE_CONNECTIONS],
    );

    // 4. Close UCMM connection (instance 6) and immediately reopen Group 2 within cooldown -> (0x02, 0x03) NO_MORE_IDENTIFIERS.
    exchange_explicit(
        &mut dev,
        ucmm_req_id(MASTER_MAC),
        &[DUT_MAC, 0x4C, 0x06, 0x00],
        ucmm_rsp_id(DUT_MAC),
        &[MASTER_MAC, 0xCC],
    );
    exchange_explicit(
        &mut dev,
        ucmm_req_id(MASTER_MAC),
        &[DUT_MAC, 0x4B, 0x00, group2_sel | 0x01],
        ucmm_rsp_id(DUT_MAC),
        &[MASTER_MAC, 0x94, 0x02, ucmm_status::NO_MORE_IDENTIFIERS],
    );
}

#[test]
fn rs07_baud_switch_to_pgm_latches_attr7_without_fault_and_cold_pgm_defaults_125k() {
    // 1. Cold PGM boot with empty NV storage defaults to 125 kbps.
    let mut pgm_dev: Device<Emfc<AcceptanceApp>, MemoryStore> = Device::new(
        DeviceConfig::group2_only(mac(DUT_MAC), test_identity())
            .with_baud_rate(BaudRate::Baud500k)
            .with_switches(SwitchConfig::new(
                MacSwitchMode::Software { switch_value: 99 },
                BaudSwitchMode::Software { switch_value: 9 },
            )),
        Emfc::new(AcceptanceApp::default()),
    );
    pgm_dev
        .bind_storage(MemoryStore::default())
        .expect("empty NV storage binds cleanly");
    pgm_dev.reset();
    assert_eq!(
        pgm_dev.baud_rate(),
        BaudRate::Baud125k,
        "RS-07: cold PGM boot with empty NV storage must default to 125 kbps"
    );
    let mut out = [0u8; 4];
    assert_eq!(
        pgm_dev.dispatch(Request::get_attribute(0x03, 1, 2), &mut out),
        Ok(1),
        "0x03/1/2 Baud_Rate GET returns 1 byte"
    );
    assert_eq!(
        out.first(),
        Some(&(BaudRate::Baud125k.as_u8())),
        "0x03/1/2 must report 125 kbps (0)"
    );

    // 2. Dialing baud switch from hardware (0..=2) -> PGM (>= 3) latches 0x03/1/7 = 1 without fault.
    let mut hw_dev: EmfcDevice<AcceptanceApp> = new_device(
        DeviceConfig::group2_only(mac(10), test_identity())
            .with_switches(SwitchConfig::hardware(mac(10), BaudRate::Baud500k)),
        AcceptanceApp::default(),
        DeviceCapabilities::emfc(),
    );
    assert_eq!(
        hw_dev.baud_rate(),
        BaudRate::Baud500k,
        "hardware baud switch starts at 500 kbps"
    );
    assert_eq!(
        hw_dev.dispatch(Request::get_attribute(0x03, 1, 7), &mut out),
        Ok(1),
        "0x03/1/7 GET returns 1 byte"
    );
    assert_eq!(
        out.first(),
        Some(&0u8),
        "initial BaudRate_Switch_Changed must be 0"
    );

    hw_dev.update_hardware_switches(10, 3);
    assert_eq!(
        hw_dev.dispatch(Request::get_attribute(0x03, 1, 7), &mut out),
        Ok(1),
        "0x03/1/7 GET after switch to PGM returns 1 byte"
    );
    assert_eq!(
        out.first(),
        Some(&1u8),
        "RS-07: dialing baud 2 -> PGM (3) must latch 0x03/1/7 = 1"
    );
    assert_eq!(
        hw_dev.dispatch(Request::get_attribute(0x03, 1, 9), &mut out),
        Ok(1),
        "0x03/1/9 BaudRate_Switch_Value GET returns 1 byte"
    );
    assert_eq!(
        out.first(),
        Some(&3u8),
        "0x03/1/9 must report live PGM reading 3"
    );
    let status = hw_dev.indicator_status();
    assert!(
        !status.has_baud_switch_mismatch(),
        "RS-07: dialing baud to PGM (>= 3) must NOT raise baud switch mismatch"
    );
    assert!(
        !status.has_minor_recoverable_fault(),
        "RS-07: dialing baud to PGM (>= 3) must NOT raise minor recoverable fault"
    );
}

#[test]
fn rs07_cyclic_rejects_zero_epr_while_cos_allows_zero_epr() {
    // Cyclic (Instance 4) rejects EPR == 0 with InvalidAttributeValue (0x09).
    let mut cyclic_dev: EmfcDevice<AcceptanceApp> = new_device(
        DeviceConfig::group2_only(mac(DUT_MAC), test_identity()),
        AcceptanceApp::default(),
        DeviceCapabilities::emfc(),
    );
    cyclic_dev
        .select_predefined(
            PredefinedConnection::Cyclic,
            IoAssemblyPair::new(Some(2), None),
        )
        .expect("Cyclic input assembly 2 supported");
    bring_online(&mut cyclic_dev);
    exchange_explicit(
        &mut cyclic_dev,
        g2_id(DUT_MAC, 6),
        &[MASTER_MAC, 0x4B, 0x03, 0x01, 0x21, MASTER_MAC],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0xCB, 0x00],
    );
    exchange_explicit(
        &mut cyclic_dev,
        g2_id(DUT_MAC, 4),
        &[MASTER_MAC, 0x10, 0x05, 0x04, 0x09, 0x00, 0x00],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0x94, 0x09, 0xFF],
    );
    exchange_explicit(
        &mut cyclic_dev,
        g2_id(DUT_MAC, 4),
        &[MASTER_MAC, 0x10, 0x05, 0x04, 0x09, 100, 0],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0x90, 100, 0],
    );

    // COS (Instance 4) allows EPR == 0.
    let mut cos_dev: EmfcDevice<AcceptanceApp> = new_device(
        DeviceConfig::group2_only(mac(DUT_MAC), test_identity()),
        AcceptanceApp::default(),
        DeviceCapabilities::emfc(),
    );
    cos_dev
        .select_predefined(
            PredefinedConnection::ChangeOfState,
            IoAssemblyPair::new(Some(2), None),
        )
        .expect("COS input assembly 2 supported");
    bring_online(&mut cos_dev);
    exchange_explicit(
        &mut cos_dev,
        g2_id(DUT_MAC, 6),
        &[MASTER_MAC, 0x4B, 0x03, 0x01, 0x11, MASTER_MAC],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0xCB, 0x00],
    );
    exchange_explicit(
        &mut cos_dev,
        g2_id(DUT_MAC, 4),
        &[MASTER_MAC, 0x10, 0x05, 0x04, 0x09, 0x00, 0x00],
        g2_id(DUT_MAC, 3),
        &[MASTER_MAC, 0x90, 0x00, 0x00],
    );
}
