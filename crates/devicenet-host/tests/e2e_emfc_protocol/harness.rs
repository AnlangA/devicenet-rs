//! Self-contained opaque-box CAN-wire test harness for a Group 2 Only EMFC (`0x27`) DUT.
//!
//! Interacts strictly via public `Device`, `Node`, `TaggedNode`, `NonvolatileStore`,
//! `ObjectDictionary`, `CanFrame`, and millisecond `on_time` boundaries.

#![allow(
    dead_code,
    reason = "shared test harness helpers are selectively used across test submodules"
)]

use core::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use devicenet_core::{
    BaudRate, CanFrame, CipError, MacId, Node, ObjectDictionary, ObjectPath, ReceiveBusy, Request,
    ResetKind, TxOutcome,
};
use devicenet_device::{
    Device, DeviceConfig, DeviceMode, Identity, NetworkState, NonvolatileStore, PollConfig,
};

pub const VENDOR_ID: u16 = 0x0715;
pub const DEVICE_TYPE_EMFC: u16 = 0x0027;
pub const PRODUCT_CODE: u16 = 0x0100;
pub const MAJOR_REVISION: u8 = 1;
pub const MINOR_REVISION: u8 = 2;
pub const SERIAL_NUMBER: u32 = 0x1122_3344;
pub const PRODUCT_NAME: &str = "H06-EMFC";

pub const MASTER_MAC: u8 = 1;
pub const DUT_MAC: u8 = 2;
pub const ALT_MASTER_MAC: u8 = 5;

pub const CLASS_TEST_BLOB: u16 = 0x64;
pub const ASM_TEST_OUT_12B: u16 = 100;
pub const ASM_TEST_IN_12B: u16 = 101;

pub const fn mac(raw: u8) -> MacId {
    match MacId::new(raw) {
        Some(m) => m,
        None => panic!("MAC ID out of 0..=63 range"),
    }
}

/// Group 2 CAN identifier: `0b10_MMMMMM_III` (Vol. 3 Ed. 1.16 §2-2.2).
pub const fn g2_id(mac_id: u8, msg_id: u8) -> u16 {
    0x400 | ((mac_id as u16) << 3) | (msg_id as u16)
}

/// Group 1 Poll Response (`MsgID 15`): `0x3C0 | mac` (Vol. 3 Ed. 1.16 §2-2.1).
pub const fn g1_poll_rsp_id(mac_id: u8) -> u16 {
    0x3c0 | (mac_id as u16)
}

/// Group 1 Bit-Strobe Response (`MsgID 14`): `0x380 | mac` (Vol. 3 Ed. 1.16 §2-2.1).
pub const fn g1_strobe_rsp_id(mac_id: u8) -> u16 {
    0x380 | (mac_id as u16)
}

/// Group 1 COS / Cyclic Producer (`MsgID 13`): `0x340 | mac` (Vol. 3 Ed. 1.16 §2-2.1).
pub const fn g1_cos_cyclic_id(mac_id: u8) -> u16 {
    0x340 | (mac_id as u16)
}

/// Group 1 Multicast Poll Response (`MsgID 12`): `0x300 | mac` (Vol. 3 Ed. 1.16 §2-2.1).
pub const fn g1_multicast_rsp_id(mac_id: u8) -> u16 {
    0x300 | (mac_id as u16)
}

/// Group 3 UCMM Request (`0x780 | source_mac`) (Vol. 3 Ed. 1.16 §2-2.3).
pub const fn ucmm_req_id(source_mac: u8) -> u16 {
    0x780 | (source_mac as u16)
}

/// Group 3 UCMM Response (`0x740 | server_mac`) (Vol. 3 Ed. 1.16 §2-2.3).
pub const fn ucmm_rsp_id(server_mac: u8) -> u16 {
    0x740 | (server_mac as u16)
}

pub fn can_frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::new(id, data).expect("valid CAN 2.0A frame")
}

/// Construct a 7-byte Duplicate MAC ID Request (`bit7=0`) or Response (`bit7=1`)
/// per DeviceNet Vol. 3 Ed. 1.16 §2-3.2.
pub fn dup_mac_frame(target_mac: u8, is_response: bool, vendor_id: u16, serial: u32) -> CanFrame {
    let mut payload = [0u8; 7];
    payload[0] = if is_response { 0x80 } else { 0x00 };
    payload[1..3].copy_from_slice(&vendor_id.to_le_bytes());
    payload[3..7].copy_from_slice(&serial.to_le_bytes());
    can_frame(g2_id(target_mac, 7), &payload)
}

pub fn default_emfc_identity() -> Identity {
    Identity {
        vendor_id: VENDOR_ID,
        device_type: DEVICE_TYPE_EMFC,
        product_code: PRODUCT_CODE,
        major_revision: MAJOR_REVISION,
        minor_revision: MINOR_REVISION,
        serial_number: SERIAL_NUMBER,
    }
}

pub const fn emfc_poll_asm_2_7() -> PollConfig {
    PollConfig {
        input_instance: 2,
        output_instance: 7,
        input_size: 3,
        output_size: 2,
    }
}

pub const fn emfc_poll_asm_6_8() -> PollConfig {
    PollConfig {
        input_instance: 6,
        output_instance: 8,
        input_size: 8,
        output_size: 3,
    }
}

pub const fn emfc_poll_asm_18_20() -> PollConfig {
    PollConfig {
        input_instance: 18,
        output_instance: 20,
        input_size: 14,
        output_size: 5,
    }
}

pub const fn emfc_poll_asm_23_19() -> PollConfig {
    PollConfig {
        input_instance: 23,
        output_instance: 19,
        input_size: 13,
        output_size: 4,
    }
}

#[derive(Default, Debug, Clone)]
pub struct NvState {
    pub boi: Option<u8>,
    pub fail_save: bool,
    pub fail_load: bool,
    pub clear_count: usize,
    pub save_count: usize,
}

#[derive(Clone)]
pub struct TestNvStore {
    pub state: Rc<RefCell<NvState>>,
}

impl TestNvStore {
    pub fn new(state: Rc<RefCell<NvState>>) -> Self {
        Self { state }
    }
}

impl NonvolatileStore for TestNvStore {
    fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        let st = self.state.borrow();
        if st.fail_load {
            return Err(CipError::StoreOperationFailure);
        }
        if key
            == (ObjectPath {
                class: 3,
                instance: 1,
                attribute: Some(3),
            })
            && let Some(v) = st.boi
        {
            let dst = out.first_mut().ok_or(CipError::ReplyDataTooLarge)?;
            *dst = v;
            return Ok(Some(1));
        }
        Ok(None)
    }

    fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
        let mut st = self.state.borrow_mut();
        if st.fail_save {
            return Err(CipError::StoreOperationFailure);
        }
        if key
            == (ObjectPath {
                class: 3,
                instance: 1,
                attribute: Some(3),
            })
        {
            let &[v] = data else {
                return Err(CipError::InvalidAttributeValue);
            };
            st.boi = Some(v);
            st.save_count += 1;
        }
        Ok(())
    }

    fn clear_all(&mut self) -> Result<(), CipError> {
        let mut st = self.state.borrow_mut();
        st.boi = None;
        st.clear_count += 1;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct PlantState {
    pub status: u8,
    pub flow_int: i16,
    pub setpoint_int: i16,
    pub valve_int: i16,
    pub override_mode: u8,
    pub pressure_int: i16,
    pub temperature_int: i16,
    pub flow_real: f32,
    pub setpoint_real: f32,
    pub valve_real: f32,
    pub pressure_real: f32,
    pub temperature_real: f32,
    pub explicit_blob: Vec<u8>,
    pub asm100_out: [u8; 12],
    pub asm101_in: [u8; 12],
    pub output_writes: usize,
    pub input_reads: usize,
    pub io_data_events: usize,
    pub io_opened: Vec<(Option<u16>, Option<u16>)>,
    pub io_closed: Vec<(Option<u16>, Option<u16>)>,
    pub resets: Vec<ResetKind>,
    pub reject_io_validation: bool,
    pub identity_status_bits: u16,
}

impl Default for PlantState {
    fn default() -> Self {
        Self {
            status: 0x01,
            flow_int: 0x1234,
            setpoint_int: 0x0500,
            valve_int: 0x0200,
            override_mode: 0,
            pressure_int: 0x0333,
            temperature_int: 0x0190,
            flow_real: 1.25,
            setpoint_real: -2.5,
            valve_real: 0.125,
            pressure_real: 9.25,
            temperature_real: -18.5,
            explicit_blob: (1u8..=20).collect(),
            asm100_out: [0; 12],
            asm101_in: [0xa5; 12],
            output_writes: 0,
            input_reads: 0,
            io_data_events: 0,
            io_opened: Vec::new(),
            io_closed: Vec::new(),
            resets: Vec::new(),
            reject_io_validation: false,
            identity_status_bits: 0,
        }
    }
}

#[derive(Clone)]
pub struct EmfcPlant {
    pub state: Rc<RefCell<PlantState>>,
}

impl EmfcPlant {
    pub fn new(state: Rc<RefCell<PlantState>>) -> Self {
        Self { state }
    }

    fn is_int_input(inst: u16) -> bool {
        matches!(inst, 2 | 6 | 21)
    }

    fn is_int_output(inst: u16) -> bool {
        matches!(inst, 7 | 8)
    }

    fn is_real_input(inst: u16) -> bool {
        matches!(inst, 14 | 18 | 23)
    }

    fn is_real_output(inst: u16) -> bool {
        matches!(inst, 19 | 20)
    }
}

impl ObjectDictionary for EmfcPlant {
    fn validate_io_assemblies(
        &self,
        input: Option<u16>,
        output: Option<u16>,
    ) -> Result<(), CipError> {
        let st = self.state.borrow();
        if st.reject_io_validation {
            return Err(CipError::InvalidAttributeValue);
        }
        let in_int = input.is_some_and(Self::is_int_input);
        let in_real = input.is_some_and(Self::is_real_input);
        let out_int = output.is_some_and(Self::is_int_output);
        let out_real = output.is_some_and(Self::is_real_output);

        // Allow test 12B assembly pair for >8B RX fragmentation tests.
        if input == Some(ASM_TEST_IN_12B) && output == Some(ASM_TEST_OUT_12B) {
            return Ok(());
        }
        // INT and REAL assemblies are mutually exclusive (Vol. 1 §6-39).
        if (in_int && out_real) || (in_real && out_int) {
            return Err(CipError::ObjectStateConflict);
        }
        let valid_in = input.is_none() || in_int || in_real;
        let valid_out = output.is_none() || out_int || out_real;
        if !valid_in || !valid_out {
            return Err(CipError::InvalidAttributeValue);
        }
        Ok(())
    }

    fn io_data_received(&mut self) {
        self.state.borrow_mut().io_data_events += 1;
    }

    fn io_connection_opened(&mut self, input: Option<u16>, output: Option<u16>) {
        self.state.borrow_mut().io_opened.push((input, output));
    }

    fn io_connection_closed(&mut self, input: Option<u16>, output: Option<u16>) {
        self.state.borrow_mut().io_closed.push((input, output));
    }

    fn product_name(&self) -> &str {
        PRODUCT_NAME
    }

    fn identity_status(&self) -> u16 {
        self.state.borrow().identity_status_bits
    }

    fn reset_application(&mut self, kind: ResetKind) {
        let mut st = self.state.borrow_mut();
        st.resets.push(kind);
        if kind == ResetKind::RestoreDefaults {
            st.setpoint_int = 0;
            st.setpoint_real = 0.0;
            st.override_mode = 0;
        }
    }

    fn class_ids(&self, out: &mut [u16]) -> usize {
        let ids = [0x04, CLASS_TEST_BLOB];
        let n = ids.len().min(out.len());
        out[..n].copy_from_slice(&ids[..n]);
        n
    }

    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
        let mut st = self.state.borrow_mut();
        match (
            request.path.class,
            request.path.instance,
            request.path.attribute,
            request.service,
        ) {
            // EMFC Input Assemblies (Vol. 1 §6-39.7)
            (0x04, 2, Some(3), 0x0e) => {
                if !request.data.is_empty() {
                    return Err(CipError::TooMuchData);
                }
                let dst = output.get_mut(..3).ok_or(CipError::ReplyDataTooLarge)?;
                dst[0] = st.status;
                dst[1..3].copy_from_slice(&st.flow_int.to_le_bytes());
                st.input_reads += 1;
                Ok(3)
            }
            (0x04, 6, Some(3), 0x0e) => {
                if !request.data.is_empty() {
                    return Err(CipError::TooMuchData);
                }
                let dst = output.get_mut(..8).ok_or(CipError::ReplyDataTooLarge)?;
                dst[0] = st.status;
                dst[1..3].copy_from_slice(&st.flow_int.to_le_bytes());
                dst[3..5].copy_from_slice(&st.setpoint_int.to_le_bytes());
                dst[5..7].copy_from_slice(&st.valve_int.to_le_bytes());
                dst[7] = st.override_mode;
                st.input_reads += 1;
                Ok(8)
            }
            (0x04, 14, Some(3), 0x0e) => {
                if !request.data.is_empty() {
                    return Err(CipError::TooMuchData);
                }
                let dst = output.get_mut(..5).ok_or(CipError::ReplyDataTooLarge)?;
                dst[0] = st.status;
                dst[1..5].copy_from_slice(&st.flow_real.to_le_bytes());
                st.input_reads += 1;
                Ok(5)
            }
            (0x04, 18, Some(3), 0x0e) => {
                if !request.data.is_empty() {
                    return Err(CipError::TooMuchData);
                }
                let dst = output.get_mut(..14).ok_or(CipError::ReplyDataTooLarge)?;
                dst[0] = st.status;
                dst[1..5].copy_from_slice(&st.flow_real.to_le_bytes());
                dst[5..9].copy_from_slice(&st.setpoint_real.to_le_bytes());
                dst[9..13].copy_from_slice(&st.valve_real.to_le_bytes());
                dst[13] = st.override_mode;
                st.input_reads += 1;
                Ok(14)
            }
            (0x04, 21, Some(3), 0x0e) => {
                if !request.data.is_empty() {
                    return Err(CipError::TooMuchData);
                }
                let dst = output.get_mut(..7).ok_or(CipError::ReplyDataTooLarge)?;
                dst[0] = st.status;
                dst[1..3].copy_from_slice(&st.flow_int.to_le_bytes());
                dst[3..5].copy_from_slice(&st.pressure_int.to_le_bytes());
                dst[5..7].copy_from_slice(&st.temperature_int.to_le_bytes());
                st.input_reads += 1;
                Ok(7)
            }
            (0x04, 23, Some(3), 0x0e) => {
                if !request.data.is_empty() {
                    return Err(CipError::TooMuchData);
                }
                let dst = output.get_mut(..13).ok_or(CipError::ReplyDataTooLarge)?;
                dst[0] = st.status;
                dst[1..5].copy_from_slice(&st.flow_real.to_le_bytes());
                dst[5..9].copy_from_slice(&st.pressure_real.to_le_bytes());
                dst[9..13].copy_from_slice(&st.temperature_real.to_le_bytes());
                st.input_reads += 1;
                Ok(13)
            }

            // EMFC Output Assemblies (Vol. 1 §6-39.8)
            (0x04, 7, Some(3), 0x10) => {
                let &[lo, hi] = request.data else {
                    return Err(if request.data.len() < 2 {
                        CipError::NotEnoughData
                    } else {
                        CipError::TooMuchData
                    });
                };
                st.setpoint_int = i16::from_le_bytes([lo, hi]);
                st.output_writes += 1;
                Ok(0)
            }
            (0x04, 8, Some(3), 0x10) => {
                let &[ov, lo, hi] = request.data else {
                    return Err(if request.data.len() < 3 {
                        CipError::NotEnoughData
                    } else {
                        CipError::TooMuchData
                    });
                };
                if ov > 4 {
                    return Err(CipError::InvalidAttributeValue);
                }
                st.override_mode = ov;
                st.setpoint_int = i16::from_le_bytes([lo, hi]);
                st.output_writes += 1;
                Ok(0)
            }
            (0x04, 19, Some(3), 0x10) => {
                let bytes: [u8; 4] = request.data.try_into().map_err(|_| {
                    if request.data.len() < 4 {
                        CipError::NotEnoughData
                    } else {
                        CipError::TooMuchData
                    }
                })?;
                st.setpoint_real = f32::from_le_bytes(bytes);
                st.output_writes += 1;
                Ok(0)
            }
            (0x04, 20, Some(3), 0x10) => {
                if request.data.len() != 5 {
                    return Err(if request.data.len() < 5 {
                        CipError::NotEnoughData
                    } else {
                        CipError::TooMuchData
                    });
                }
                if request.data[0] > 4 {
                    return Err(CipError::InvalidAttributeValue);
                }
                st.override_mode = request.data[0];
                st.setpoint_real = f32::from_le_bytes([
                    request.data[1],
                    request.data[2],
                    request.data[3],
                    request.data[4],
                ]);
                st.output_writes += 1;
                Ok(0)
            }

            // Auxiliary 12-byte I/O test assemblies for >8B RX fragmentation tests.
            (0x04, ASM_TEST_IN_12B, Some(3), 0x0e) => {
                let dst = output.get_mut(..12).ok_or(CipError::ReplyDataTooLarge)?;
                dst.copy_from_slice(&st.asm101_in);
                st.input_reads += 1;
                Ok(12)
            }
            (0x04, ASM_TEST_OUT_12B, Some(3), 0x10) => {
                let bytes: [u8; 12] = request.data.try_into().map_err(|_| {
                    if request.data.len() < 12 {
                        CipError::NotEnoughData
                    } else {
                        CipError::TooMuchData
                    }
                })?;
                st.asm100_out = bytes;
                st.output_writes += 1;
                Ok(0)
            }

            // Explicit test object 0x64 for arbitrary fragmented lengths.
            (CLASS_TEST_BLOB, 1, Some(3), 0x0e) => {
                let n = st.explicit_blob.len();
                let dst = output.get_mut(..n).ok_or(CipError::ReplyDataTooLarge)?;
                dst.copy_from_slice(&st.explicit_blob);
                Ok(n)
            }
            (CLASS_TEST_BLOB, 1, Some(3), 0x10) => {
                st.explicit_blob = request.data.to_vec();
                Ok(0)
            }
            (CLASS_TEST_BLOB, 1, Some(4), 0x32) => {
                // Echo arbitrary service payload for explicit testing.
                let n = request.data.len();
                let dst = output.get_mut(..n).ok_or(CipError::ReplyDataTooLarge)?;
                dst.copy_from_slice(request.data);
                Ok(n)
            }
            _ => Err(CipError::PathDestinationUnknown),
        }
    }
}

pub struct DutHarness {
    pub dut: Device<EmfcPlant, TestNvStore, 64, 16>,
    pub nv: Rc<RefCell<NvState>>,
    pub plant: Rc<RefCell<PlantState>>,
    pub now_ms: u64,
    pub tx_wire: Vec<(u64, CanFrame)>,
}

impl DutHarness {
    pub fn new(mac_id: u8) -> Self {
        Self::with_poll(mac_id, emfc_poll_asm_2_7())
    }

    pub fn with_poll(mac_id: u8, poll: PollConfig) -> Self {
        let nv = Rc::new(RefCell::new(NvState::default()));
        let plant = Rc::new(RefCell::new(PlantState::default()));
        Self::with_shared(mac_id, poll, nv, plant)
    }

    pub fn with_shared(
        mac_id: u8,
        poll: PollConfig,
        nv: Rc<RefCell<NvState>>,
        plant: Rc<RefCell<PlantState>>,
    ) -> Self {
        let cfg = DeviceConfig::new(mac(mac_id), default_emfc_identity())
            .with_mode(DeviceMode::Group2Only)
            .with_baud_rate(BaudRate::Baud500k);
        let mut dut = Device::new(cfg, EmfcPlant::new(Rc::clone(&plant)));
        dut.bind_storage(TestNvStore::new(Rc::clone(&nv)))
            .expect("bind NV storage before Online");
        dut.configure_poll(poll).expect("configure Poll endpoints");
        Self {
            dut,
            nv,
            plant,
            now_ms: 0,
            tx_wire: Vec::new(),
        }
    }

    pub fn mac_u8(&self) -> u8 {
        self.dut.mac().get()
    }

    /// Drives the 2x Duplicate MAC ID Check sequence (t=0, t=1000, t=2000) to reach Online.
    pub fn bring_online(&mut self) -> [CanFrame; 2] {
        let first = *self.dut.pending_tx().expect("1st DupMAC Req queued at t=0");
        self.tx_wire.push((self.now_ms, first));
        self.dut.tx_result(TxOutcome::Sent);

        self.now_ms += 1_000;
        self.dut.on_time(self.now_ms);
        let second = *self
            .dut
            .pending_tx()
            .expect("2nd DupMAC Req queued at +1000ms");
        self.tx_wire.push((self.now_ms, second));
        self.dut.tx_result(TxOutcome::Sent);

        self.now_ms += 1_000;
        self.dut.on_time(self.now_ms);
        assert_eq!(
            self.dut.state(),
            NetworkState::Online,
            "DUT must reach Online after 2000ms"
        );
        [first, second]
    }

    pub fn inject(&mut self, id: u16, data: &[u8]) -> Result<(), ReceiveBusy> {
        self.dut.on_frame(&can_frame(id, data))
    }

    pub fn pop_tx(&mut self) -> Option<CanFrame> {
        let frame = *self.dut.pending_tx()?;
        self.tx_wire.push((self.now_ms, frame));
        self.dut.tx_result(TxOutcome::Sent);
        Some(frame)
    }

    pub fn drain_tx(&mut self) -> Vec<CanFrame> {
        let mut out = Vec::new();
        while let Some(frame) = self.pop_tx() {
            out.push(frame);
        }
        out
    }

    pub fn tick_to(&mut self, target_ms: u64) -> Vec<CanFrame> {
        assert!(target_ms >= self.now_ms, "monotonic clock");
        let mut out = Vec::new();
        while self.now_ms < target_ms {
            self.now_ms += 1;
            self.dut.on_time(self.now_ms);
            out.extend(self.drain_tx());
        }
        out
    }

    pub fn advance_ms(&mut self, delta_ms: u64) -> Vec<CanFrame> {
        let target = self.now_ms + delta_ms;
        self.tick_to(target)
    }

    pub fn exchange_msg6(&mut self, header: u8, service: u8, args: &[u8]) -> CanFrame {
        let mut buf = Vec::with_capacity(2 + args.len());
        buf.push(header);
        buf.push(service);
        buf.extend_from_slice(args);
        self.inject(g2_id(self.mac_u8(), 6), &buf)
            .expect("MsgID 6 accepted");
        self.pop_tx().expect("expected MsgID 3 reply")
    }

    pub fn exchange_explicit(&mut self, header: u8, payload: &[u8]) -> CanFrame {
        let mut buf = Vec::with_capacity(1 + payload.len());
        buf.push(header);
        buf.extend_from_slice(payload);
        self.inject(g2_id(self.mac_u8(), 4), &buf)
            .expect("MsgID 4 accepted");
        self.pop_tx().expect("expected MsgID 3 reply")
    }

    pub fn allocate_explicit_poll(&mut self, master_mac: u8) {
        let reply = self.exchange_msg6(master_mac, 0x4b, &[3, 1, 0x03, master_mac]);
        assert_eq!(reply.id(), g2_id(self.mac_u8(), 3));
        assert_eq!(reply.data(), &[master_mac, 0xcb, 0x00]);
    }

    pub fn set_poll_epr(&mut self, master_mac: u8, epr_ms: u16) {
        let [lo, hi] = epr_ms.to_le_bytes();
        let reply = self.exchange_explicit(master_mac, &[0x10, 5, 2, 9, lo, hi]);
        assert_eq!(reply.id(), g2_id(self.mac_u8(), 3));
        assert_eq!(reply.data(), &[master_mac, 0x90, lo, hi]);
    }

    /// Arbitrated 2-node CAN bus pump between DUT and a host/client `Node` (lowest ID wins).
    pub fn pump_with_peer(&mut self, peer: &mut impl Node) -> Vec<(bool, CanFrame)> {
        let mut dut_rx: VecDeque<CanFrame> = VecDeque::new();
        let mut peer_rx: VecDeque<CanFrame> = VecDeque::new();
        let mut frames = Vec::new();

        self.dut.on_time(self.now_ms);
        peer.on_time(self.now_ms);

        for _ in 0..256 {
            while let Some(f) = dut_rx.front().copied() {
                if self.dut.on_frame(&f).is_err() {
                    break;
                }
                dut_rx.pop_front();
            }
            while let Some(f) = peer_rx.front().copied() {
                if peer.on_frame(&f).is_err() {
                    break;
                }
                peer_rx.pop_front();
            }

            let dut_tx = self.dut.pending_tx().copied();
            let peer_tx = peer.pending_tx().copied();
            match (dut_tx, peer_tx) {
                (None, None) => {
                    assert!(
                        dut_rx.is_empty() && peer_rx.is_empty(),
                        "bus stalled with pending RX at t={}ms",
                        self.now_ms
                    );
                    return frames;
                }
                (Some(df), Some(pf)) if df.id() <= pf.id() => {
                    self.dut.tx_result(TxOutcome::Sent);
                    self.tx_wire.push((self.now_ms, df));
                    frames.push((true, df));
                    peer_rx.push_back(df);
                }
                (_, Some(pf)) => {
                    peer.tx_result(TxOutcome::Sent);
                    frames.push((false, pf));
                    dut_rx.push_back(pf);
                }
                (Some(df), None) => {
                    self.dut.tx_result(TxOutcome::Sent);
                    self.tx_wire.push((self.now_ms, df));
                    frames.push((true, df));
                    peer_rx.push_back(df);
                }
            }
        }
        panic!("virtual CAN bus did not settle at t={}ms", self.now_ms);
    }

    pub fn run_with_peer_for(&mut self, peer: &mut impl Node, ms: u64) -> Vec<(bool, CanFrame)> {
        let mut frames = Vec::new();
        for _ in 0..ms {
            self.now_ms += 1;
            frames.extend(self.pump_with_peer(peer));
        }
        frames
    }
}
