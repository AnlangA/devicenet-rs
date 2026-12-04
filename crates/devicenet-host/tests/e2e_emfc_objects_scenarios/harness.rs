//! Strictly opaque-box CAN-wire harness for Group 2 Only EMFC (`0x27`) E2E tests.

use core::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use cip_semiconductor_objects::{
    DataType, DeviceCapabilities, ExceptionDetail, IntInputs, IntUpstream, OutputUpdate,
    RealInputs, RealOutputUpdate, RealUpstream, SemiconductorDevice, ShortText, StandardValue,
    SupervisorCommand, SupervisorEvent, SupervisorState, ValveOverride,
};
use devicenet_core::{
    BaudRate, CanFrame, CipError, MacId, Node, ObjectPath, ReceiveBusy, ResetKind, TxOutcome,
};
use devicenet_device::{
    DeviceConfig, DeviceMode, Identity, NetworkState, NonvolatileStore, SwitchConfig,
};
use devicenet_emfc::EmfcDevice;
use devicenet_host::scanner::Scanner;
use devicenet_host::{ClientError, ClientResponse, Group2Admission, Group2Client, Group2State};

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

pub const fn mac(raw: u8) -> MacId {
    match MacId::new(raw) {
        Some(m) => m,
        None => panic!("MAC ID out of 0..=63 range"),
    }
}

pub const fn g2_id(mac_id: u8, msg_id: u8) -> u16 {
    0x400 | ((mac_id as u16) << 3) | (msg_id as u16)
}

pub fn can_frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::new(id, data).expect("valid classic CAN frame")
}

pub fn dup_mac_frame(target_mac: u8, is_response: bool, vendor_id: u16, serial: u32) -> CanFrame {
    let mut payload = [0u8; 7];
    payload[0] = if is_response { 0x80 } else { 0x00 };
    payload[1..3].copy_from_slice(&vendor_id.to_le_bytes());
    payload[3..7].copy_from_slice(&serial.to_le_bytes());
    can_frame(g2_id(target_mac, 7), &payload)
}

pub fn default_emfc_identity() -> Identity {
    devicenet_emfc::identity(
        VENDOR_ID,
        PRODUCT_CODE,
        MAJOR_REVISION,
        MINOR_REVISION,
        SERIAL_NUMBER,
    )
}

#[derive(Debug, Clone, Default)]
pub struct NvInner {
    pub map: BTreeMap<(u16, u16, Option<u16>), Vec<u8>>,
    pub fail_save: bool,
    pub clears: usize,
}

#[derive(Debug, Clone, Default)]
pub struct TestNvStore {
    pub inner: Rc<RefCell<NvInner>>,
}

impl TestNvStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn preseed(&self, class: u16, instance: u16, attribute: Option<u16>, data: &[u8]) {
        self.inner
            .borrow_mut()
            .map
            .insert((class, instance, attribute), data.to_vec());
    }

    pub fn clear_count(&self) -> usize {
        self.inner.borrow().clears
    }
}

impl NonvolatileStore for TestNvStore {
    fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        let inner = self.inner.borrow();
        let Some(bytes) = inner.map.get(&(key.class, key.instance, key.attribute)) else {
            return Ok(None);
        };
        if bytes.len() > out.len() {
            return Err(CipError::StoreOperationFailure);
        }
        out[..bytes.len()].copy_from_slice(bytes);
        Ok(Some(bytes.len()))
    }

    fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
        let mut inner = self.inner.borrow_mut();
        if inner.fail_save {
            return Err(CipError::StoreOperationFailure);
        }
        inner
            .map
            .insert((key.class, key.instance, key.attribute), data.to_vec());
        Ok(())
    }

    fn clear_all(&mut self) -> Result<(), CipError> {
        let mut inner = self.inner.borrow_mut();
        inner.clears += 1;
        inner.map.clear();
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct GasSlot {
    pub instance: u16,
    pub gas_std_number: u16,
    pub valid_sensor_instance: u16,
    pub gas_symbol: &'static str,
}

#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "test plant fixture stores independent mock flags"
)]
pub struct EmfcPlantInner {
    pub capabilities: DeviceCapabilities,
    pub product_name: &'static str,
    pub supervisor_state: SupervisorState,
    pub flow_int: i16,
    pub pressure_int: i16,
    pub temperature_int: i16,
    pub setpoint_int: i16,
    pub valve_int: i16,
    pub flow_real: f32,
    pub pressure_real: f32,
    pub temperature_real: f32,
    pub setpoint_real: f32,
    pub valve_real: f32,
    pub override_mode: ValveOverride,
    pub alarm_bits: u8,
    pub warning_bits: u8,
    pub alarm_enable: bool,
    pub warning_enable: bool,
    pub alarm_detail: ExceptionDetail,
    pub warning_detail: ExceptionDetail,
    pub sensor_reading_valid: [bool; 3],
    pub sensor_units: [u16; 3],
    pub actuator_units: u16,
    pub controller_units: u16,
    pub controller_mode: u8,
    pub active_gas_cal_inst: u16,
    pub gas_slots: Vec<GasSlot>,
    pub nv_data_types: BTreeMap<(u16, u16), u8>,
    pub raw_corrupt_gas_cal: Option<u16>,
    pub expose_forbidden_controller_attrs: bool,
    pub fail_nv_save: bool,
    pub events: Vec<SupervisorEvent>,
    pub commands: Vec<SupervisorCommand>,
    pub resets: Vec<ResetKind>,
    pub last_diag_id: Option<u8>,
}

impl Default for EmfcPlantInner {
    fn default() -> Self {
        Self {
            capabilities: DeviceCapabilities::emfc().with_real(),
            product_name: PRODUCT_NAME,
            supervisor_state: SupervisorState::Idle,
            flow_int: 0,
            pressure_int: 1013,
            temperature_int: 250,
            setpoint_int: 0,
            valve_int: 0,
            flow_real: 0.0,
            pressure_real: 14.7,
            temperature_real: 25.0,
            setpoint_real: 0.0,
            valve_real: 0.0,
            override_mode: ValveOverride::Normal,
            alarm_bits: 0,
            warning_bits: 0,
            alarm_enable: true,
            warning_enable: true,
            alarm_detail: ExceptionDetail::default(),
            warning_detail: ExceptionDetail::default(),
            sensor_reading_valid: [true, true, true],
            sensor_units: [0x1401, 0x1301, 0x1201],
            actuator_units: 0x1007,
            controller_units: 0x1401,
            controller_mode: 1,
            active_gas_cal_inst: 1,
            gas_slots: vec![
                GasSlot {
                    instance: 1,
                    gas_std_number: 13,
                    valid_sensor_instance: 1,
                    gas_symbol: "N2",
                },
                GasSlot {
                    instance: 2,
                    gas_std_number: 4,
                    valid_sensor_instance: 1,
                    gas_symbol: "Ar",
                },
                GasSlot {
                    instance: 3,
                    gas_std_number: 14,
                    valid_sensor_instance: 1,
                    gas_symbol: "O2",
                },
                GasSlot {
                    instance: 4,
                    gas_std_number: 21,
                    valid_sensor_instance: 1,
                    gas_symbol: "CF4",
                },
                GasSlot {
                    instance: 5,
                    gas_std_number: 28,
                    valid_sensor_instance: 1,
                    gas_symbol: "SF6",
                },
            ],
            nv_data_types: BTreeMap::new(),
            raw_corrupt_gas_cal: None,
            expose_forbidden_controller_attrs: false,
            fail_nv_save: false,
            events: Vec::new(),
            commands: Vec::new(),
            resets: Vec::new(),
            last_diag_id: None,
        }
    }
}

impl EmfcPlantInner {
    pub fn computed_exception_status(&self) -> u8 {
        let mut status = 0u8;
        if self.warning_bits != 0 {
            status |= 0x01;
        }
        if self.alarm_bits != 0 {
            status |= 0x02;
        }
        if matches!(
            self.supervisor_state,
            SupervisorState::Abort
                | SupervisorState::CriticalFault
                | SupervisorState::SelfTestException
        ) {
            status |= 0x02;
        }
        if !self.sensor_reading_valid.iter().all(|&ok| ok) {
            status |= 0x04;
        }
        if status != 0 {
            status |= 0x80;
        }
        status
    }

    pub fn inject_sensor_alarm(&mut self, detail_byte: u8) {
        self.alarm_bits |= detail_byte;
        self.alarm_detail = ExceptionDetail::emfc([0x01, 0x00], [detail_byte, 0x00], 0);
    }

    pub fn inject_warning(&mut self, detail_byte: u8) {
        self.warning_bits |= detail_byte;
        self.warning_detail = ExceptionDetail::emfc([0x00, 0x01], [0x00, detail_byte], 0);
    }

    pub fn clear_exceptions(&mut self) {
        self.alarm_bits = 0;
        self.warning_bits = 0;
        self.alarm_detail = ExceptionDetail::default();
        self.warning_detail = ExceptionDetail::default();
        self.sensor_reading_valid = [true, true, true];
    }

    fn gas_list_bytes(&self) -> Vec<u8> {
        let count = u16::try_from(self.gas_slots.len()).unwrap();
        let mut buf = Vec::with_capacity(2 + self.gas_slots.len() * 6);
        buf.extend_from_slice(&count.to_le_bytes());
        for slot in &self.gas_slots {
            buf.extend_from_slice(&slot.instance.to_le_bytes());
            buf.extend_from_slice(&slot.gas_std_number.to_le_bytes());
            buf.extend_from_slice(&slot.valid_sensor_instance.to_le_bytes());
        }
        buf
    }

    fn apply_control_step(&mut self) {
        match self.override_mode {
            ValveOverride::Normal => {
                self.flow_int = self.setpoint_int;
                self.valve_int = self.setpoint_int / 2;
                self.flow_real = self.setpoint_real;
                self.valve_real = self.setpoint_real * 0.5;
            }
            ValveOverride::Closed | ValveOverride::Safe => {
                self.flow_int = 0;
                self.valve_int = 0;
                self.flow_real = 0.0;
                self.valve_real = 0.0;
            }
            ValveOverride::Open => {
                self.flow_int = 10_000;
                self.valve_int = 10_000;
                self.flow_real = 100.0;
                self.valve_real = 100.0;
            }
            ValveOverride::Hold => {}
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct EmfcPlant {
    pub inner: Rc<RefCell<EmfcPlantInner>>,
}

impl EmfcPlant {
    pub fn new(caps: DeviceCapabilities) -> Self {
        let inner = EmfcPlantInner {
            capabilities: caps,
            ..EmfcPlantInner::default()
        };
        Self {
            inner: Rc::new(RefCell::new(inner)),
        }
    }
}

impl SemiconductorDevice for EmfcPlant {
    fn capabilities(&self) -> DeviceCapabilities {
        self.inner.borrow().capabilities
    }

    fn product_name(&self) -> &str {
        self.inner.borrow().product_name
    }

    fn int_inputs(&self) -> IntInputs {
        let s = self.inner.borrow();
        IntInputs {
            status: s.computed_exception_status(),
            flow: s.flow_int,
            setpoint: s.setpoint_int,
            valve: s.valve_int,
            override_mode: s.override_mode,
            upstream: Some(IntUpstream {
                pressure: s.pressure_int,
                temperature: s.temperature_int,
            }),
        }
    }

    fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
        let mut s = self.inner.borrow_mut();
        if let Some(sp) = update.setpoint {
            s.setpoint_int = sp;
        }
        if let Some(ov) = update.override_mode {
            s.override_mode = ov;
        }
        if let Some(v) = update.valve {
            s.valve_int = v;
        }
        s.apply_control_step();
        Ok(())
    }

    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        let s = self.inner.borrow();
        if !s.capabilities.supports_real() {
            return Err(CipError::AttributeNotSupported);
        }
        Ok(RealInputs {
            status: s.computed_exception_status(),
            flow: s.flow_real,
            setpoint: s.setpoint_real,
            valve: s.valve_real,
            override_mode: s.override_mode,
            upstream: Some(RealUpstream {
                pressure: s.pressure_real,
                temperature: s.temperature_real,
            }),
        })
    }

    fn apply_real_outputs(&mut self, update: RealOutputUpdate) -> Result<(), CipError> {
        let mut s = self.inner.borrow_mut();
        if !s.capabilities.supports_real() {
            return Err(CipError::AttributeNotSupported);
        }
        if let Some(sp) = update.setpoint {
            s.setpoint_real = sp;
        }
        if let Some(ov) = update.override_mode {
            s.override_mode = ov;
        }
        if let Some(v) = update.valve {
            s.valve_real = v;
        }
        s.apply_control_step();
        Ok(())
    }

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        let s = self.inner.borrow();
        match (path.class, path.instance, path.attribute) {
            // 0x30 Supervisor standard attributes
            (0x30, 1, Some(3)) => Ok(StandardValue::ShortString(ShortText::new("EMFC")?)),
            (0x30, 1, Some(4)) => Ok(StandardValue::ShortString(ShortText::new("E54-0999")?)),
            (0x30, 1, Some(5)) => Ok(StandardValue::ShortString(ShortText::new("BlueDynamics")?)),
            (0x30, 1, Some(6)) => Ok(StandardValue::ShortString(ShortText::new("BD-H06")?)),
            (0x30, 1, Some(7)) => Ok(StandardValue::ShortString(ShortText::new("1.2.0")?)),
            (0x30, 1, Some(8)) => Ok(StandardValue::ShortString(ShortText::new("HW-RevA")?)),
            (0x30, 1, Some(13)) => Ok(StandardValue::ExceptionDetail(s.alarm_detail)),
            (0x30, 1, Some(14)) => Ok(StandardValue::ExceptionDetail(s.warning_detail)),
            (0x30, 1, Some(15)) => Ok(StandardValue::Bool(s.alarm_enable)),
            (0x30, 1, Some(16)) => Ok(StandardValue::Bool(s.warning_enable)),

            // 0x31 S-Analog Sensor
            (0x31, inst @ 1..=3, Some(3)) => {
                let val = s
                    .nv_data_types
                    .get(&(0x31, inst))
                    .copied()
                    .unwrap_or(DataType::Int as u8);
                Ok(StandardValue::Usint(val))
            }
            (0x31, inst @ 1..=3, Some(4)) => {
                Ok(StandardValue::Uint(s.sensor_units[usize::from(inst - 1)]))
            }
            (0x31, inst @ 1..=3, Some(5)) => Ok(StandardValue::Bool(
                s.sensor_reading_valid[usize::from(inst - 1)],
            )),
            (0x31, 1..=3, Some(7)) => {
                let st = if s.alarm_bits != 0 {
                    2
                } else if s.warning_bits != 0 {
                    1
                } else {
                    0
                };
                Ok(StandardValue::Usint(st))
            }
            (0x31, 1, Some(35)) => {
                if let Some(corrupt) = s.raw_corrupt_gas_cal {
                    return Ok(StandardValue::Uint(corrupt));
                }
                Ok(StandardValue::Uint(s.active_gas_cal_inst))
            }
            (0x31, 2 | 3, Some(35)) => Ok(StandardValue::Uint(0)),

            // 0x32 S-Analog Actuator
            (0x32, 1, Some(3)) => {
                let val = s
                    .nv_data_types
                    .get(&(0x32, 1))
                    .copied()
                    .unwrap_or(DataType::Int as u8);
                Ok(StandardValue::Usint(val))
            }
            (0x32, 1, Some(4)) => Ok(StandardValue::Uint(s.actuator_units)),
            (0x32, 1, Some(7)) => {
                let st = u8::from(s.override_mode == ValveOverride::Safe);
                Ok(StandardValue::Usint(st))
            }

            // 0x33 S-Single Stage Controller (Attr 8 & 9 exposed only when testing profile guard)
            (0x33, 1, Some(3)) => {
                let val = s
                    .nv_data_types
                    .get(&(0x33, 1))
                    .copied()
                    .unwrap_or(DataType::Int as u8);
                Ok(StandardValue::Usint(val))
            }
            (0x33, 1, Some(4)) => Ok(StandardValue::Uint(s.controller_units)),
            (0x33, 1, Some(5)) => Ok(StandardValue::Usint(s.controller_mode)),
            (0x33, 1, Some(8)) if s.expose_forbidden_controller_attrs => {
                Ok(StandardValue::Usint(DataType::Int as u8))
            }
            (0x33, 1, Some(9)) if s.expose_forbidden_controller_attrs => Ok(StandardValue::Int(42)),
            (0x33, 1, Some(10)) => Ok(StandardValue::Usint(u8::from(
                s.supervisor_state == SupervisorState::Executing,
            ))),

            // 0x34 S-Gas Calibration
            (0x34, 0, Some(0x4b)) => StandardValue::bytes(&s.gas_list_bytes()),
            (0x34, inst, Some(3)) => s
                .gas_slots
                .iter()
                .find(|g| g.instance == inst)
                .map(|g| StandardValue::Uint(g.gas_std_number))
                .ok_or(CipError::ObjectDoesNotExist),
            (0x34, inst, Some(4)) => s
                .gas_slots
                .iter()
                .find(|g| g.instance == inst)
                .map(|g| StandardValue::Uint(g.valid_sensor_instance))
                .ok_or(CipError::ObjectDoesNotExist),
            (0x34, inst, Some(5)) => {
                let slot = s
                    .gas_slots
                    .iter()
                    .find(|g| g.instance == inst)
                    .ok_or(CipError::ObjectDoesNotExist)?;
                Ok(StandardValue::ShortString(ShortText::new(slot.gas_symbol)?))
            }
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    fn write_standard(&mut self, path: ObjectPath, value: StandardValue) -> Result<(), CipError> {
        let mut s = self.inner.borrow_mut();
        if s.fail_nv_save {
            return Err(CipError::StoreOperationFailure);
        }
        match (path.class, path.instance, path.attribute, value) {
            (0x30, 1, Some(15), StandardValue::Bool(v)) => {
                s.alarm_enable = v;
                Ok(())
            }
            (0x30, 1, Some(16), StandardValue::Bool(v)) => {
                s.warning_enable = v;
                Ok(())
            }
            (c @ 0x31..=0x33, inst, Some(3), StandardValue::Usint(v)) => {
                s.nv_data_types.insert((c, inst), v);
                Ok(())
            }
            (0x31, inst @ 1..=3, Some(4), StandardValue::Uint(u)) => {
                s.sensor_units[usize::from(inst - 1)] = u;
                Ok(())
            }
            (0x31, 1, Some(35), StandardValue::Usint(id)) => {
                s.active_gas_cal_inst = u16::from(id);
                s.raw_corrupt_gas_cal = None;
                Ok(())
            }
            (0x31, 1, Some(35), StandardValue::Uint(id)) => {
                s.active_gas_cal_inst = id;
                s.raw_corrupt_gas_cal = None;
                Ok(())
            }
            (0x32, 1, Some(4), StandardValue::Uint(u)) => {
                s.actuator_units = u;
                Ok(())
            }
            (0x33, 1, Some(4), StandardValue::Uint(u)) => {
                s.controller_units = u;
                Ok(())
            }
            (0x33, 1, Some(5), StandardValue::Usint(m)) => {
                s.controller_mode = m;
                Ok(())
            }
            (0x33, 1, Some(8 | 9), _) if s.expose_forbidden_controller_attrs => Ok(()),
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        Ok(self.inner.borrow().supervisor_state)
    }

    fn supervisor_event(&mut self, event: SupervisorEvent) -> Result<(), CipError> {
        self.inner.borrow_mut().events.push(event);
        Ok(())
    }

    fn supervisor_command(&mut self, command: SupervisorCommand) -> Result<(), CipError> {
        let mut s = self.inner.borrow_mut();
        s.commands.push(command);
        match command {
            SupervisorCommand::Start => match s.supervisor_state {
                SupervisorState::Idle => {
                    s.supervisor_state = SupervisorState::Executing;
                    Ok(())
                }
                SupervisorState::Executing => Err(CipError::AlreadyInRequestedMode),
                _ => Err(CipError::ObjectStateConflict),
            },
            SupervisorCommand::Stop => match s.supervisor_state {
                SupervisorState::Executing => {
                    s.supervisor_state = SupervisorState::Idle;
                    Ok(())
                }
                SupervisorState::Idle => Err(CipError::AlreadyInRequestedMode),
                _ => Err(CipError::ObjectStateConflict),
            },
            SupervisorCommand::Abort => match s.supervisor_state {
                SupervisorState::Idle | SupervisorState::Executing => {
                    s.supervisor_state = SupervisorState::Abort;
                    s.override_mode = ValveOverride::Safe;
                    s.apply_control_step();
                    s.inject_sensor_alarm(0x08);
                    Ok(())
                }
                SupervisorState::Abort => Err(CipError::AlreadyInRequestedMode),
                _ => Err(CipError::ObjectStateConflict),
            },
            SupervisorCommand::Recover => match s.supervisor_state {
                SupervisorState::Abort => {
                    s.supervisor_state = SupervisorState::Idle;
                    s.override_mode = ValveOverride::Normal;
                    s.clear_exceptions();
                    Ok(())
                }
                SupervisorState::Idle => Err(CipError::AlreadyInRequestedMode),
                _ => Err(CipError::ObjectStateConflict),
            },
            SupervisorCommand::Reset => match s.supervisor_state {
                SupervisorState::Idle
                | SupervisorState::Abort
                | SupervisorState::SelfTestException => {
                    s.supervisor_state = SupervisorState::Idle;
                    s.override_mode = ValveOverride::Normal;
                    s.clear_exceptions();
                    Ok(())
                }
                SupervisorState::Executing
                | SupervisorState::CriticalFault
                | SupervisorState::SelfTesting => Err(CipError::ObjectStateConflict),
            },
            SupervisorCommand::PerformDiagnostics(test_id) => {
                if (1..=127).contains(&test_id) {
                    return Err(CipError::InvalidParameter);
                }
                s.last_diag_id = Some(test_id);
                Ok(())
            }
            _ => Err(CipError::ServiceNotSupported),
        }
    }

    fn reset_application(&mut self, kind: ResetKind) {
        let mut s = self.inner.borrow_mut();
        s.resets.push(kind);
        s.supervisor_state = SupervisorState::Idle;
        s.override_mode = ValveOverride::Normal;
        s.clear_exceptions();
        if kind == ResetKind::RestoreDefaults {
            s.active_gas_cal_inst = 1;
            s.raw_corrupt_gas_cal = None;
            s.nv_data_types.clear();
            s.setpoint_int = 0;
            s.setpoint_real = 0.0;
            s.apply_control_step();
        }
    }
}

#[derive(Default)]
pub struct RawCanPeer {
    pub tx_queue: VecDeque<CanFrame>,
    pub rx_log: Vec<CanFrame>,
}

impl RawCanPeer {
    pub fn send(&mut self, frame: CanFrame) {
        self.tx_queue.push_back(frame);
    }

    pub fn clear_rx(&mut self) {
        self.rx_log.clear();
    }
}

impl Node for RawCanPeer {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        self.rx_log.push(*frame);
        Ok(())
    }

    fn on_time(&mut self, _now_ms: u64) {}

    fn next_deadline(&self) -> Option<u64> {
        None
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        self.tx_queue.front()
    }

    fn tx_result(&mut self, outcome: TxOutcome) {
        if outcome == TxOutcome::Sent {
            self.tx_queue.pop_front();
        }
    }
}

pub struct CanBus {
    pub dut: EmfcDevice<EmfcPlant, TestNvStore, 64, 16>,
    pub client: Option<Group2Client<64, 16>>,
    pub scanner: Option<Scanner<4, 2, 64, 16>>,
    pub admission: Option<Group2Admission>,
    pub raw: RawCanPeer,
    pub plant_state: Rc<RefCell<EmfcPlantInner>>,
    pub store: TestNvStore,
    pub now_ms: u64,
    pub rx: [VecDeque<CanFrame>; 5],
    pub wire: Vec<(usize, CanFrame)>,
    /// Number of upcoming DUT TX attempts that will fail arbitration (`sent=false`)
    /// before succeeding (`sent=true`).
    pub dut_arb_losses: usize,
    pub reset_reply_arb_losses: usize,
}

impl CanBus {
    pub fn new(mac_id: u8, caps: DeviceCapabilities) -> Self {
        Self::with_baud_and_store(mac_id, BaudRate::Baud125k, caps, TestNvStore::new())
    }

    pub fn with_baud_and_store(
        mac_id: u8,
        baud_rate: BaudRate,
        caps: DeviceCapabilities,
        store: TestNvStore,
    ) -> Self {
        Self::with_baud_switches_and_store(mac_id, baud_rate, None, caps, store)
    }

    pub fn with_baud_switches_and_store(
        mac_id: u8,
        baud_rate: BaudRate,
        switches: Option<SwitchConfig>,
        caps: DeviceCapabilities,
        store: TestNvStore,
    ) -> Self {
        let plant = EmfcPlant::new(caps);
        let plant_state = Rc::clone(&plant.inner);
        let mut config = DeviceConfig::new(mac(mac_id), default_emfc_identity())
            .with_mode(DeviceMode::Group2Only)
            .with_baud_rate(baud_rate);
        if let Some(sw) = switches {
            config = config.with_switches(sw);
        }
        let mut dut = devicenet_emfc::new_device(config, plant);
        dut.configure_poll(devicenet_emfc::DEFAULT_POLL)
            .expect("default EMFC Poll (2/7) is valid");
        Self {
            dut,
            client: None,
            scanner: None,
            admission: None,
            raw: RawCanPeer::default(),
            plant_state,
            store,
            now_ms: 0,
            rx: std::array::from_fn(|_| VecDeque::new()),
            wire: Vec::new(),
            dut_arb_losses: 0,
            reset_reply_arb_losses: 0,
        }
    }

    pub fn bind_store(&mut self) -> Result<(), CipError> {
        let store = self.store.clone();
        self.dut.bind_storage(store)
    }

    fn node_present(&self, idx: usize) -> bool {
        match idx {
            0 | 4 => true,
            1 => self.client.is_some(),
            2 => self.scanner.is_some(),
            3 => self.admission.is_some(),
            _ => false,
        }
    }

    fn node_on_time(&mut self, idx: usize, now: u64) {
        match idx {
            0 => self.dut.on_time(now),
            1 => {
                if let Some(c) = &mut self.client {
                    c.on_time(now);
                }
            }
            2 => {
                if let Some(s) = &mut self.scanner {
                    s.on_time(now);
                }
            }
            3 => {
                if let Some(a) = &mut self.admission {
                    a.on_time(now);
                }
            }
            4 => self.raw.on_time(now),
            _ => unreachable!(),
        }
    }

    fn node_on_frame(&mut self, idx: usize, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        match idx {
            0 => self.dut.on_frame(frame),
            1 => self.client.as_mut().map_or(Ok(()), |c| c.on_frame(frame)),
            2 => self.scanner.as_mut().map_or(Ok(()), |s| s.on_frame(frame)),
            3 => self
                .admission
                .as_mut()
                .map_or(Ok(()), |a| a.on_frame(frame)),
            4 => self.raw.on_frame(frame),
            _ => unreachable!(),
        }
    }

    fn node_pending_tx(&self, idx: usize) -> Option<CanFrame> {
        match idx {
            0 => self.dut.pending_tx().copied(),
            1 => self.client.as_ref().and_then(Node::pending_tx).copied(),
            2 => self.scanner.as_ref().and_then(Node::pending_tx).copied(),
            3 => self.admission.as_ref().and_then(Node::pending_tx).copied(),
            4 => self.raw.pending_tx().copied(),
            _ => unreachable!(),
        }
    }

    pub fn pump(&mut self) {
        let t = self.now_ms;
        for idx in 0..5 {
            self.node_on_time(idx, t);
        }
        for _ in 0..512 {
            for idx in 0..5 {
                while let Some(next) = self.rx[idx].front().copied() {
                    if self.node_on_frame(idx, &next).is_err() {
                        break;
                    }
                    self.rx[idx].pop_front();
                }
            }
            let winner = (0..5)
                .filter_map(|idx| self.node_pending_tx(idx).map(|f| (idx, f)))
                .min_by_key(|(_, f)| f.id());
            let Some((source, frame)) = winner else {
                assert!(
                    self.rx.iter().all(VecDeque::is_empty),
                    "RX queue stalled at {}ms",
                    self.now_ms
                );
                return;
            };
            if source == 0 {
                let is_reset_reply = matches!(frame.data(), [hdr, 0x85] if hdr & 0x80 == 0);
                if self.dut_arb_losses > 0 {
                    self.dut_arb_losses -= 1;
                    let (token, _) = self
                        .dut
                        .pending_transmission()
                        .expect("DUT pending transmission");
                    assert!(self.dut.complete_transmission(token, TxOutcome::Retry));
                    continue;
                }
                if is_reset_reply && self.reset_reply_arb_losses > 0 {
                    self.reset_reply_arb_losses -= 1;
                    let (token, _) = self
                        .dut
                        .pending_transmission()
                        .expect("DUT pending transmission");
                    assert!(self.dut.complete_transmission(token, TxOutcome::Retry));
                    assert_eq!(
                        self.dut.state(),
                        NetworkState::Online,
                        "DUT must remain Online while 0x85 TX loses arbitration"
                    );
                    continue;
                }
                let (token, _) = self
                    .dut
                    .pending_transmission()
                    .expect("DUT pending transmission");
                assert!(self.dut.complete_transmission(token, TxOutcome::Sent));
            } else {
                match source {
                    1 => self.client.as_mut().unwrap().tx_result(TxOutcome::Sent),
                    2 => self.scanner.as_mut().unwrap().tx_result(TxOutcome::Sent),
                    3 => self.admission.as_mut().unwrap().tx_result(TxOutcome::Sent),
                    4 => self.raw.tx_result(TxOutcome::Sent),
                    _ => unreachable!(),
                }
            }
            self.wire.push((source, frame));
            for dst in 0..5 {
                if dst != source && self.node_present(dst) {
                    self.rx[dst].push_back(frame);
                }
            }
        }
        panic!("virtual CAN bus did not settle at {}ms", self.now_ms);
    }

    pub fn advance(&mut self, ms: u64) {
        for _ in 0..ms {
            self.now_ms += 1;
            self.pump();
        }
    }

    pub fn bring_dut_online(&mut self) {
        self.pump();
        if self.dut.state() != NetworkState::Online {
            self.advance(2_000);
        }
        assert_eq!(
            self.dut.state(),
            NetworkState::Online,
            "DUT failed to reach Online after 2000ms DupMAC"
        );
    }

    pub fn allocate_group2(&mut self, master_mac: u8, dut_mac: u8) {
        let mut client =
            Group2Client::<64, 16>::allocate_prequalified(mac(master_mac), mac(dut_mac))
                .expect("valid Group2Client");
        client.on_time(self.now_ms);
        self.client = Some(client);
        self.pump();
        let mut buf = [0u8; 64];
        let resp = self
            .client
            .as_mut()
            .unwrap()
            .take_result(&mut buf)
            .expect("allocate succeeds")
            .expect("allocate response present");
        assert_eq!(resp.service, 0xcb);
        assert_eq!(
            self.client.as_ref().unwrap().state(),
            Group2State::ConfiguringPoll
        );
    }

    pub fn configure_poll(&mut self, epr_ms: u16) {
        self.client
            .as_mut()
            .expect("client allocated")
            .configure_poll(epr_ms)
            .expect("configure_poll request accepted");
        self.pump();
        let mut buf = [0u8; 64];
        let resp = self
            .client
            .as_mut()
            .unwrap()
            .take_result(&mut buf)
            .expect("EPR set succeeds")
            .expect("EPR set response present");
        assert_eq!(resp.service, 0x90);
        assert_eq!(self.client.as_ref().unwrap().state(), Group2State::Ready);
    }

    pub fn connect_poll(&mut self, input_asm: u16, output_asm: u16, epr_ms: u16) {
        self.dut
            .select_poll(input_asm, output_asm)
            .expect("valid EMFC Poll assembly pair");
        let cfg = self
            .dut
            .dictionary()
            .poll_config(input_asm, output_asm)
            .unwrap();
        self.bring_dut_online();
        self.allocate_group2(MASTER_MAC, self.dut.mac().get());
        self.client
            .as_mut()
            .unwrap()
            .set_poll_sizes(u16::from(cfg.input_size), u16::from(cfg.output_size))
            .unwrap();
        self.configure_poll(epr_ms);
    }

    pub fn explicit(
        &mut self,
        service: u8,
        class: u16,
        instance: u16,
        attribute: Option<u16>,
        data: &[u8],
    ) -> Result<(u8, Vec<u8>), (u8, u8)> {
        let req = devicenet_core::Request {
            service,
            path: ObjectPath {
                class,
                instance,
                attribute,
            },
            data,
        };
        let client = self.client.as_mut().expect("Group2Client attached");
        client.explicit(req).expect("explicit enqueue succeeds");
        self.pump();
        let mut buf = [0u8; 64];
        match self.client.as_mut().unwrap().take_result(&mut buf) {
            Ok(Some(ClientResponse { service, len, .. })) => Ok((service, buf[..len].to_vec())),
            Ok(None) => panic!(
                "explicit timeout/no response for svc=0x{service:02x} {class:#x}/{instance}/{attribute:?}"
            ),
            Err(ClientError::Remote {
                general,
                additional,
            }) => Err((general, additional)),
            Err(other) => panic!("unexpected explicit transport error: {other:?}"),
        }
    }

    pub fn get_attr(
        &mut self,
        class: u16,
        instance: u16,
        attribute: u16,
    ) -> Result<Vec<u8>, (u8, u8)> {
        self.explicit(0x0e, class, instance, Some(attribute), &[])
            .map(|(svc, bytes)| {
                assert_eq!(svc, 0x8e);
                bytes
            })
    }

    pub fn set_attr(
        &mut self,
        class: u16,
        instance: u16,
        attribute: u16,
        data: &[u8],
    ) -> Result<Vec<u8>, (u8, u8)> {
        self.explicit(0x10, class, instance, Some(attribute), data)
            .map(|(svc, bytes)| {
                assert_eq!(svc, 0x90);
                bytes
            })
    }

    pub fn poll_once(&mut self, output: &[u8]) -> Vec<u8> {
        let client = self.client.as_mut().expect("Group2Client attached");
        client.poll(output).expect("poll enqueue");
        self.pump();
        let mut buf = [0u8; 64];
        let resp = self
            .client
            .as_mut()
            .unwrap()
            .take_result(&mut buf)
            .expect("poll succeeds")
            .expect("poll reply present");
        assert_eq!((resp.service, resp.instance), (0, 2));
        buf[..resp.len].to_vec()
    }

    pub fn release_group2(&mut self) {
        self.client.as_mut().unwrap().release().unwrap();
        self.pump();
        let mut buf = [0u8; 64];
        let resp = self
            .client
            .as_mut()
            .unwrap()
            .take_result(&mut buf)
            .unwrap()
            .unwrap();
        assert_eq!(resp.service, 0xcc);
        self.client = None;
    }

    pub fn send_raw_and_collect(&mut self, frame: CanFrame, wait_ms: u64) -> Vec<CanFrame> {
        self.raw.clear_rx();
        self.raw.send(frame);
        self.pump();
        if wait_ms > 0 {
            self.advance(wait_ms);
        }
        self.raw.rx_log.clone()
    }
}
