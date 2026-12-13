//! Strictly opaque-box CAN-wire harness for Group 2 Only EMFC (`0x27`) E2E tests.

use core::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use cip_semiconductor_objects::{
    DataType, DeviceCapabilities, ExceptionDetail, ExceptionStatus, GasCalibrationEntry, IntInputs,
    IntOutputCommand, IntUpstream, RealInputs, RealOutputCommand, RealUpstream,
    SemiconductorDevice, SensorCalibrationCommand, ShortText, StandardValue, SupervisorCommand,
    SupervisorEvent, SupervisorState, ValveOverride,
};
use devicenet_core::{
    BaudRate, CanFrame, CanId, CipError, IoAssemblyPair, MacId, MessageBodyFormat, Node,
    ObjectPath, PendingTx, ReceiveBusy, Request, ResetKind, TxCompletion, TxOutcome, TxToken,
};
use devicenet_device::{
    DeviceConfig, DeviceMode, Identity, NetworkState, NonvolatileStore, SwitchConfig,
};
use devicenet_emfc::{EmfcDevice, ProductIdentity};
use devicenet_host::scanner::Scanner;
use devicenet_host::{
    ClientError, Group2Admission, Group2Client, Group2Outcome, Group2State, PollSizes,
};

pub(crate) const VENDOR_ID: u16 = 0x0715;
pub(crate) const DEVICE_TYPE_EMFC: u16 = 0x0027;
pub(crate) const PRODUCT_CODE: u16 = 0x0100;
pub(crate) const MAJOR_REVISION: u8 = 1;
pub(crate) const MINOR_REVISION: u8 = 2;
pub(crate) const SERIAL_NUMBER: u32 = 0x1122_3344;
pub(crate) const PRODUCT_NAME: &str = "H06-EMFC";

pub(crate) const MASTER_MAC: u8 = 1;
pub(crate) const DUT_MAC: u8 = 2;
pub(crate) const ALT_MASTER_MAC: u8 = 5;

pub(crate) const fn mac(raw: u8) -> MacId {
    match MacId::new(raw) {
        Some(m) => m,
        None => panic!("MAC ID out of 0..=63 range"),
    }
}

pub(crate) const fn g2_id(mac_id: u8, msg_id: u8) -> u16 {
    0x400 | ((mac_id as u16) << 3) | (msg_id as u16)
}

pub(crate) fn can_frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::new(CanId::try_from(id).expect("valid 11-bit CAN ID"), data)
        .expect("valid classic CAN frame")
}

pub(crate) fn dup_mac_request(target_mac: u8, vendor_id: u16, serial: u32) -> CanFrame {
    let mut payload = [0u8; 7];
    payload[0] = 0x00;
    payload[1..3].copy_from_slice(&vendor_id.to_le_bytes());
    payload[3..7].copy_from_slice(&serial.to_le_bytes());
    can_frame(g2_id(target_mac, 7), &payload)
}

pub(crate) fn default_emfc_identity() -> Identity {
    devicenet_emfc::identity(ProductIdentity {
        vendor_id: VENDOR_ID,
        product_code: PRODUCT_CODE,
        major_revision: MAJOR_REVISION,
        minor_revision: MINOR_REVISION,
        serial_number: SERIAL_NUMBER,
    })
}

#[derive(Debug, Clone, Default)]
pub(crate) struct NvInner {
    pub(crate) map: BTreeMap<(u16, u16, Option<u16>), Vec<u8>>,
    pub(crate) fail_save: bool,
    pub(crate) clears: usize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TestNvStore {
    pub(crate) inner: Rc<RefCell<NvInner>>,
}

impl TestNvStore {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn preseed(&self, class: u16, instance: u16, attribute: Option<u16>, data: &[u8]) {
        self.inner
            .borrow_mut()
            .map
            .insert((class, instance, attribute), data.to_vec());
    }

    pub(crate) fn clear_count(&self) -> usize {
        self.inner.borrow().clears
    }
}

impl NonvolatileStore for TestNvStore {
    fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        let inner = self.inner.borrow();
        let Some(bytes) = inner.map.get(&(key.class, key.instance, key.attribute)) else {
            return Ok(None);
        };
        let dst = out
            .get_mut(..bytes.len())
            .ok_or(CipError::StoreOperationFailure)?;
        dst.copy_from_slice(bytes);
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
pub(crate) struct GasSlot {
    pub(crate) instance: u16,
    pub(crate) gas_std_number: u16,
    pub(crate) valid_sensor_instance: u16,
    pub(crate) gas_symbol: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ExceptionEnables {
    pub(crate) alarm: bool,
    pub(crate) warning: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct EmfcPlantInner {
    pub(crate) capabilities: DeviceCapabilities,
    pub(crate) product_name: &'static str,
    pub(crate) supervisor_state: SupervisorState,
    pub(crate) flow_int: i16,
    pub(crate) pressure_int: i16,
    pub(crate) temperature_int: i16,
    pub(crate) setpoint_int: i16,
    pub(crate) valve_int: i16,
    pub(crate) flow_real: f32,
    pub(crate) pressure_real: f32,
    pub(crate) temperature_real: f32,
    pub(crate) setpoint_real: f32,
    pub(crate) valve_real: f32,
    pub(crate) override_mode: ValveOverride,
    pub(crate) alarm_bits: u8,
    pub(crate) warning_bits: u8,
    pub(crate) enables: ExceptionEnables,
    pub(crate) alarm_detail: ExceptionDetail,
    pub(crate) warning_detail: ExceptionDetail,
    pub(crate) sensor_reading_valid: [bool; 3],
    pub(crate) sensor_units: [u16; 3],
    pub(crate) actuator_units: u16,
    pub(crate) controller_units: u16,
    pub(crate) controller_mode: u8,
    pub(crate) active_gas_cal_inst: u16,
    pub(crate) gas_slots: Vec<GasSlot>,
    pub(crate) nv_data_types: BTreeMap<(u16, u16), u8>,
    pub(crate) raw_corrupt_gas_cal: Option<u16>,
    pub(crate) expose_forbidden_controller_attrs: bool,
    pub(crate) fail_nv_save: bool,
    pub(crate) events: Vec<SupervisorEvent>,
    pub(crate) commands: Vec<SupervisorCommand>,
    pub(crate) resets: Vec<ResetKind>,
    pub(crate) last_diag_id: Option<u8>,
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
            enables: ExceptionEnables {
                alarm: true,
                warning: true,
            },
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
    pub(crate) fn computed_exception_status(&self) -> u8 {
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

    pub(crate) fn inject_sensor_alarm(&mut self, detail_byte: u8) {
        self.alarm_bits |= detail_byte;
        self.alarm_detail = ExceptionDetail::emfc([0x01, 0x00], [detail_byte, 0x00], 0);
    }

    pub(crate) fn inject_warning(&mut self, detail_byte: u8) {
        self.warning_bits |= detail_byte;
        self.warning_detail = ExceptionDetail::emfc([0x00, 0x01], [0x00, detail_byte], 0);
    }

    pub(crate) fn clear_exceptions(&mut self) {
        self.alarm_bits = 0;
        self.warning_bits = 0;
        self.alarm_detail = ExceptionDetail::default();
        self.warning_detail = ExceptionDetail::default();
        self.sensor_reading_valid = [true, true, true];
    }

    fn nv_data_type(&self, class: u16, inst: u16) -> StandardValue {
        let val = self
            .nv_data_types
            .get(&(class, inst))
            .copied()
            .unwrap_or(DataType::Int.as_u8());
        StandardValue::Usint(val)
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
pub(crate) struct EmfcPlant {
    pub(crate) inner: Rc<RefCell<EmfcPlantInner>>,
}

impl EmfcPlant {
    pub(crate) fn new(caps: DeviceCapabilities) -> Self {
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
    fn product_name(&self) -> &str {
        self.inner.borrow().product_name
    }

    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        let s = self.inner.borrow();
        Ok(IntInputs {
            status: ExceptionStatus::from_bits(s.computed_exception_status()),
            flow: s.flow_int,
            setpoint: s.setpoint_int,
            valve: s.valve_int,
            override_mode: s.override_mode,
            upstream: Some(IntUpstream {
                pressure: s.pressure_int,
                temperature: s.temperature_int,
            }),
        })
    }

    fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
        let mut s = self.inner.borrow_mut();
        if let Some(sp) = command.setpoint() {
            s.setpoint_int = sp;
        }
        if let Some(ov) = command.override_mode() {
            s.override_mode = ov;
        }
        if let Some(v) = command.valve() {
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
            status: ExceptionStatus::from_bits(s.computed_exception_status()),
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

    fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
        let mut s = self.inner.borrow_mut();
        if !s.capabilities.supports_real() {
            return Err(CipError::AttributeNotSupported);
        }
        if let Some(sp) = command.setpoint() {
            s.setpoint_real = sp;
        }
        if let Some(ov) = command.override_mode() {
            s.override_mode = ov;
        }
        if let Some(v) = command.valve() {
            s.valve_real = v;
        }
        s.apply_control_step();
        Ok(())
    }

    fn visit_gas_calibrations(
        &self,
        visit: &mut dyn FnMut(GasCalibrationEntry),
    ) -> Result<bool, CipError> {
        let s = self.inner.borrow();
        for slot in &s.gas_slots {
            visit(GasCalibrationEntry {
                instance: slot.instance,
                gas_standard_number: slot.gas_std_number,
                valid_sensor_instance: slot.valid_sensor_instance,
            });
        }
        Ok(true)
    }

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        let s = self.inner.borrow();
        match (path.class, path.instance, path.attribute) {
            // 0x30 Supervisor standard attributes
            (0x30, 1, Some(3)) => Ok(StandardValue::ShortString(ShortText::try_new("EMFC")?)),
            (0x30, 1, Some(4)) => Ok(StandardValue::ShortString(ShortText::try_new("E54-0999")?)),
            (0x30, 1, Some(5)) => Ok(StandardValue::ShortString(ShortText::try_new(
                "BlueDynamics",
            )?)),
            (0x30, 1, Some(6)) => Ok(StandardValue::ShortString(ShortText::try_new("BD-H06")?)),
            (0x30, 1, Some(7)) => Ok(StandardValue::ShortString(ShortText::try_new("1.2.0")?)),
            (0x30, 1, Some(8)) => Ok(StandardValue::ShortString(ShortText::try_new("HW-RevA")?)),
            (0x30, 1, Some(13)) => Ok(StandardValue::ExceptionDetail(s.alarm_detail)),
            (0x30, 1, Some(14)) => Ok(StandardValue::ExceptionDetail(s.warning_detail)),
            (0x30, 1, Some(15)) => Ok(StandardValue::Bool(s.enables.alarm)),
            (0x30, 1, Some(16)) => Ok(StandardValue::Bool(s.enables.warning)),

            // 0x31 S-Analog Sensor
            (0x31, inst @ 1..=3, Some(3)) => Ok(s.nv_data_type(0x31, inst)),
            (0x31, inst @ 1..=3, Some(4)) => {
                let unit = s
                    .sensor_units
                    .get(usize::from(inst - 1))
                    .copied()
                    .ok_or(CipError::ObjectDoesNotExist)?;
                Ok(StandardValue::Uint(unit))
            }
            (0x31, inst @ 1..=3, Some(5)) => {
                let valid = s
                    .sensor_reading_valid
                    .get(usize::from(inst - 1))
                    .copied()
                    .ok_or(CipError::ObjectDoesNotExist)?;
                Ok(StandardValue::Bool(valid))
            }
            (0x31, 1..=3, Some(7)) => {
                let st = if s.alarm_bits != 0 {
                    2
                } else {
                    u8::from(s.warning_bits != 0)
                };
                Ok(StandardValue::Usint(st))
            }
            (0x31, 1, Some(35)) => Ok(StandardValue::Uint(
                s.raw_corrupt_gas_cal.unwrap_or(s.active_gas_cal_inst),
            )),
            (0x31, 2 | 3, Some(35)) => Ok(StandardValue::Uint(0)),

            // 0x32 S-Analog Actuator
            (0x32, 1, Some(3)) => Ok(s.nv_data_type(0x32, 1)),
            (0x32, 1, Some(4)) => Ok(StandardValue::Uint(s.actuator_units)),
            (0x32, 1, Some(7)) => Ok(StandardValue::Usint(u8::from(
                s.override_mode == ValveOverride::Safe,
            ))),

            // 0x33 S-Single Stage Controller (Attr 8 & 9 exposed only when testing profile guard)
            (0x33, 1, Some(3)) => Ok(s.nv_data_type(0x33, 1)),
            (0x33, 1, Some(4)) => Ok(StandardValue::Uint(s.controller_units)),
            (0x33, 1, Some(5)) => Ok(StandardValue::Usint(s.controller_mode)),
            (0x33, 1, Some(8)) if s.expose_forbidden_controller_attrs => {
                Ok(StandardValue::Usint(DataType::Int.as_u8()))
            }
            (0x33, 1, Some(9)) if s.expose_forbidden_controller_attrs => Ok(StandardValue::Int(42)),
            (0x33, 1, Some(10)) => Ok(StandardValue::Usint(u8::from(
                s.supervisor_state == SupervisorState::Executing,
            ))),

            // 0x34 S-Gas Calibration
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
                Ok(StandardValue::ShortString(ShortText::try_new(
                    slot.gas_symbol,
                )?))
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
                s.enables.alarm = v;
                Ok(())
            }
            (0x30, 1, Some(16), StandardValue::Bool(v)) => {
                s.enables.warning = v;
                Ok(())
            }
            (c @ 0x31..=0x33, inst, Some(3), StandardValue::Usint(v)) => {
                s.nv_data_types.insert((c, inst), v);
                Ok(())
            }
            (0x31, inst @ 1..=3, Some(4), StandardValue::Uint(u)) => {
                let slot = s
                    .sensor_units
                    .get_mut(usize::from(inst - 1))
                    .ok_or(CipError::ObjectDoesNotExist)?;
                *slot = u;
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

    fn supervisor_event(&mut self, event: SupervisorEvent) {
        self.inner.borrow_mut().events.push(event);
    }

    fn calibrate_sensor(&mut self, _command: SensorCalibrationCommand) -> Result<(), CipError> {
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
pub(crate) struct RawCanPeer {
    pub(crate) tx_queue: VecDeque<CanFrame>,
    pub(crate) rx_log: Vec<CanFrame>,
    next_token: u32,
}

impl RawCanPeer {
    pub(crate) fn send(&mut self, frame: CanFrame) {
        self.tx_queue.push_back(frame);
        self.next_token = self.next_token.wrapping_add(1).max(1);
    }

    pub(crate) fn clear_rx(&mut self) {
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

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        self.tx_queue.front().map(|frame| PendingTx {
            token: TxToken::from_raw(self.next_token),
            frame,
        })
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        if self.tx_queue.is_empty() || token.raw() != self.next_token {
            return TxCompletion::Stale;
        }
        if outcome == TxOutcome::Sent {
            self.tx_queue.pop_front();
            self.next_token = self.next_token.wrapping_add(1).max(1);
        }
        TxCompletion::Applied
    }
}

pub(crate) struct CanBus {
    pub(crate) dut: EmfcDevice<EmfcPlant, TestNvStore, 64, 16>,
    pub(crate) client: Option<Group2Client<64, 16>>,
    pub(crate) scanner: Option<Scanner<4, 2, 64, 16>>,
    pub(crate) admission: Option<Group2Admission>,
    pub(crate) raw: RawCanPeer,
    pub(crate) plant_state: Rc<RefCell<EmfcPlantInner>>,
    pub(crate) store: TestNvStore,
    pub(crate) now_ms: u64,
    pub(crate) rx: [VecDeque<CanFrame>; 5],
    pub(crate) wire: Vec<(usize, CanFrame)>,
    /// Number of upcoming DUT TX attempts that will fail arbitration (`sent=false`)
    /// before succeeding (`sent=true`).
    pub(crate) dut_arb_losses: usize,
    pub(crate) reset_reply_arb_losses: usize,
}

impl CanBus {
    pub(crate) fn new(mac_id: u8, caps: DeviceCapabilities) -> Self {
        Self::with_baud_and_store(mac_id, BaudRate::Baud125k, caps, TestNvStore::new())
    }

    pub(crate) fn with_baud_and_store(
        mac_id: u8,
        baud_rate: BaudRate,
        caps: DeviceCapabilities,
        store: TestNvStore,
    ) -> Self {
        Self::with_baud_switches_and_store(mac_id, baud_rate, None, caps, store)
    }

    pub(crate) fn with_baud_switches_and_store(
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
        let mut dut = devicenet_emfc::new_device(config, plant, caps);
        dut.configure_poll(devicenet_emfc::DEFAULT_POLL_MAPPING)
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

    pub(crate) fn bind_store(&mut self) -> Result<(), CipError> {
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
            0 => self.dut.pending_frame().copied(),
            1 => self.client.as_ref().and_then(Node::pending_frame).copied(),
            2 => self.scanner.as_ref().and_then(Node::pending_frame).copied(),
            3 => self
                .admission
                .as_ref()
                .and_then(Node::pending_frame)
                .copied(),
            4 => self.raw.pending_frame().copied(),
            _ => unreachable!(),
        }
    }

    pub(crate) fn pump(&mut self) {
        let t = self.now_ms;
        for idx in 0..5 {
            self.node_on_time(idx, t);
        }
        for _ in 0..512 {
            for idx in 0..5 {
                while let Some(next) = self.rx.get(idx).and_then(VecDeque::front).copied() {
                    if self.node_on_frame(idx, &next).is_err() {
                        break;
                    }
                    if let Some(queue) = self.rx.get_mut(idx) {
                        queue.pop_front();
                    }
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
                    let token = self.dut.pending_tx().expect("DUT pending TX").token;
                    assert_eq!(
                        self.dut.complete_tx(token, TxOutcome::Retry),
                        TxCompletion::Applied,
                        "DUT retry completion must apply"
                    );
                    continue;
                }
                if is_reset_reply && self.reset_reply_arb_losses > 0 {
                    self.reset_reply_arb_losses -= 1;
                    let token = self.dut.pending_tx().expect("DUT pending TX").token;
                    assert_eq!(
                        self.dut.complete_tx(token, TxOutcome::Retry),
                        TxCompletion::Applied,
                        "reset reply retry must apply"
                    );
                    assert_eq!(
                        self.dut.state(),
                        NetworkState::Online,
                        "DUT must remain Online while 0x85 TX loses arbitration"
                    );
                    continue;
                }
                let token = self.dut.pending_tx().expect("DUT pending TX").token;
                assert_eq!(
                    self.dut.complete_tx(token, TxOutcome::Sent),
                    TxCompletion::Applied,
                    "DUT sent completion must apply"
                );
            } else {
                match source {
                    1 => self
                        .client
                        .as_mut()
                        .expect("client present")
                        .tx_result(TxOutcome::Sent),
                    2 => self
                        .scanner
                        .as_mut()
                        .expect("scanner present")
                        .tx_result(TxOutcome::Sent),
                    3 => self
                        .admission
                        .as_mut()
                        .expect("admission present")
                        .tx_result(TxOutcome::Sent),
                    4 => self.raw.tx_result(TxOutcome::Sent),
                    _ => unreachable!(),
                }
            }
            self.wire.push((source, frame));
            for dst in 0..5 {
                if dst != source
                    && self.node_present(dst)
                    && let Some(queue) = self.rx.get_mut(dst)
                {
                    queue.push_back(frame);
                }
            }
        }
        panic!("virtual CAN bus did not settle at {}ms", self.now_ms);
    }

    pub(crate) fn advance(&mut self, ms: u64) {
        for _ in 0..ms {
            self.now_ms += 1;
            self.pump();
        }
    }

    pub(crate) fn bring_dut_online(&mut self) {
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

    pub(crate) fn allocate_group2(&mut self, master_mac: u8, dut_mac: u8) {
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
            .expect("client present")
            .take_result(&mut buf)
            .expect("allocate succeeds")
            .expect("allocate response present");
        assert_eq!(
            resp,
            Group2Outcome::Allocated {
                format: MessageBodyFormat::EightEight,
                raw_format: 0x00,
            },
            "Group 2 allocation must negotiate 8/8 format"
        );
        assert_eq!(
            self.client.as_ref().expect("client present").state(),
            Group2State::ConfiguringPoll,
            "Group2Client must enter ConfiguringPoll after Allocate"
        );
    }

    pub(crate) fn configure_poll(&mut self, epr_ms: u16) {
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
            .expect("client present")
            .take_result(&mut buf)
            .expect("EPR set succeeds")
            .expect("EPR set response present");
        assert_eq!(
            resp,
            Group2Outcome::Explicit {
                service: 0x90,
                len: 2,
            },
            "configure_poll must return SET 0x90 echo"
        );
        assert_eq!(
            self.client.as_ref().expect("client present").state(),
            Group2State::Ready,
            "Group2Client must enter Ready after EPR set"
        );
    }

    pub(crate) fn connect_poll(&mut self, input_asm: u16, output_asm: u16, epr_ms: u16) {
        let pair = IoAssemblyPair::new(Some(input_asm), Some(output_asm));
        self.dut
            .select_poll(pair)
            .expect("valid EMFC Poll assembly pair");
        let mapping = self
            .dut
            .dictionary()
            .poll_mapping(pair)
            .expect("valid EMFC Poll mapping");
        let input = mapping.produced.expect("Poll produced endpoint").size();
        let output = mapping.consumed.expect("Poll consumed endpoint").size();
        self.bring_dut_online();
        self.allocate_group2(MASTER_MAC, self.dut.mac().get());
        self.client
            .as_mut()
            .expect("client present")
            .set_poll_sizes(PollSizes { input, output })
            .expect("set Poll sizes");
        self.configure_poll(epr_ms);
    }

    pub(crate) fn explicit(
        &mut self,
        service: u8,
        class: u16,
        instance: u16,
        attribute: Option<u16>,
        data: &[u8],
    ) -> Result<(u8, Vec<u8>), (u8, u8)> {
        let req = Request {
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
        let reply = self
            .client
            .as_mut()
            .expect("client present")
            .take_result(&mut buf);
        if let Err(ClientError::Remote(err)) = reply {
            return Err(err.codes());
        }
        let outcome = reply
            .expect("unexpected explicit transport error")
            .expect("explicit response ready before timeout");
        let (reply_svc, len) = match outcome {
            Group2Outcome::Explicit { service, len } => Some((service, len)),
            _ => None,
        }
        .expect("expected Group2Outcome::Explicit");
        let slice = buf.get(..len).expect("explicit length within buffer");
        Ok((reply_svc, slice.to_vec()))
    }

    pub(crate) fn get_attr(
        &mut self,
        class: u16,
        instance: u16,
        attribute: u16,
    ) -> Result<Vec<u8>, (u8, u8)> {
        self.explicit(0x0e, class, instance, Some(attribute), &[])
            .map(|(svc, bytes)| {
                (svc == 0x8e)
                    .then_some(bytes)
                    .expect("GET must return 0x8E reply")
            })
    }

    pub(crate) fn set_attr(
        &mut self,
        class: u16,
        instance: u16,
        attribute: u16,
        data: &[u8],
    ) -> Result<Vec<u8>, (u8, u8)> {
        self.explicit(0x10, class, instance, Some(attribute), data)
            .map(|(svc, bytes)| {
                (svc == 0x90)
                    .then_some(bytes)
                    .expect("SET must return 0x90 reply")
            })
    }

    pub(crate) fn poll_once(&mut self, output: &[u8]) -> Vec<u8> {
        let client = self.client.as_mut().expect("Group2Client attached");
        client.poll(output).expect("poll enqueue");
        self.pump();
        let mut buf = [0u8; 64];
        let resp = self
            .client
            .as_mut()
            .expect("client present")
            .take_result(&mut buf)
            .expect("poll succeeds")
            .expect("poll reply present");
        let Group2Outcome::Poll { len } = resp else {
            panic!("expected Poll outcome, got {resp:?}");
        };
        buf.get(..len).expect("poll length within buffer").to_vec()
    }

    pub(crate) fn release_group2(&mut self) {
        self.client
            .as_mut()
            .expect("client present")
            .release()
            .expect("release enqueued");
        self.pump();
        let mut buf = [0u8; 64];
        let resp = self
            .client
            .as_mut()
            .expect("client present")
            .take_result(&mut buf)
            .expect("release succeeds")
            .expect("release reply present");
        assert_eq!(
            resp,
            Group2Outcome::Released,
            "release must return Group2Outcome::Released"
        );
        self.client = None;
    }

    pub(crate) fn send_raw_and_collect(&mut self, frame: CanFrame, wait_ms: u64) -> Vec<CanFrame> {
        self.raw.clear_rx();
        self.raw.send(frame);
        self.pump();
        if wait_ms > 0 {
            self.advance(wait_ms);
        }
        self.raw.rx_log.clone()
    }
}
