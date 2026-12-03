use devicenet_core::protocol::{attr as core_attr, service};
use devicenet_core::{CipError, ObjectPath, Request};

use crate::numeric::{DataType, RealField};
use crate::protocol::{
    EMFC_SENSOR_INSTANCES, MFC_SENSOR_INSTANCES, attr, class_id, limits, s_service,
};
use crate::{
    DeviceCapabilities, SemiconductorDevice, SensorCalibrationCommand, SensorCalibrationValue,
    unsupported_instance,
};

const CLASS_SUPERVISOR: u16 = class_id::SUPERVISOR;
const CLASS_SENSOR: u16 = class_id::SENSOR;
const CLASS_ACTUATOR: u16 = class_id::ACTUATOR;
const CLASS_CONTROLLER: u16 = class_id::CONTROLLER;
const CLASS_GAS_CALIBRATION: u16 = class_id::GAS_CALIBRATION;

const SERVICE_GET_ATTRIBUTE_SINGLE: u8 = service::GET_ATTRIBUTE_SINGLE;
const SERVICE_SET_ATTRIBUTE_SINGLE: u8 = service::SET_ATTRIBUTE_SINGLE;
const SERVICE_GAS_LIST: u8 = s_service::GAS_CAL_GET_ALL_INSTANCES;

const ATTR_CLASS_REVISION: u16 = core_attr::CLASS_REVISION;
const ATTR_MAX_INSTANCE: u16 = core_attr::CLASS_MAX_INSTANCE;
const ATTR_NUM_INSTANCES: u16 = core_attr::CLASS_NUM_INSTANCES;

const SUPERVISOR_CLASS_REVISION: u16 = attr::SUPERVISOR_CLASS_REVISION;
const DEFAULT_CLASS_REVISION: u16 = attr::DEFAULT_CLASS_REVISION;
const SINGLE_INSTANCE_COUNT: u16 = 1;

const ATTR_SUPERVISOR_DEVICE_STATUS: u16 = attr::supervisor::DEVICE_STATUS;
const ATTR_SUPERVISOR_EXCEPTION_STATUS: u16 = attr::supervisor::EXCEPTION_STATUS;
const ATTR_SUPERVISOR_EXCEPTION_DETAIL_ALARM: u16 = attr::supervisor::EXCEPTION_DETAIL_ALARM;
const ATTR_SUPERVISOR_EXCEPTION_DETAIL_WARNING: u16 = attr::supervisor::EXCEPTION_DETAIL_WARNING;
const ATTR_SUPERVISOR_ALARM_ENABLE: u16 = attr::supervisor::ALARM_ENABLE;
const ATTR_SUPERVISOR_WARNING_ENABLE: u16 = attr::supervisor::WARNING_ENABLE;

/// Device profile shortcut for MFC (`1` sensor) vs EMFC (`3` sensors).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    Mfc,
    Emfc,
}

impl ProfileKind {
    /// Returns the number of S-Analog Sensor (`0x31`) instances for this profile.
    #[must_use]
    pub const fn sensors(self) -> u16 {
        match self {
            Self::Mfc => MFC_SENSOR_INSTANCES,
            Self::Emfc => EMFC_SENSOR_INSTANCES,
        }
    }
}

/// Fixed-capacity CIP `SHORT_STRING` payload (`1`-byte length + up to `64` UTF-8 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortText {
    len: u8,
    bytes: [u8; Self::MAX_LEN],
}

impl ShortText {
    /// cbindgen:ignore
    pub const MAX_LEN: usize = 64;

    /// Empty `ShortText`.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            len: 0,
            bytes: [0; Self::MAX_LEN],
        }
    }

    /// Creates a `ShortText` from a string slice, rejecting strings longer than `64` bytes.
    pub fn new(text: &str) -> Result<Self, CipError> {
        let raw = text.as_bytes();
        if raw.len() > Self::MAX_LEN {
            return Err(CipError::InvalidAttributeValue);
        }
        let mut out = Self::empty();
        out.len = raw.len() as u8;
        out.bytes[..raw.len()].copy_from_slice(raw);
        Ok(out)
    }

    /// Returns the raw byte slice.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }

    /// Returns the text slice if valid UTF-8.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        core::str::from_utf8(self.as_bytes()).ok()
    }

    /// Encodes as a CIP `SHORT_STRING` (`[len, bytes...]`).
    pub fn encode(&self, output: &mut [u8]) -> Result<usize, CipError> {
        let total = 1 + self.len as usize;
        if output.len() < total {
            return Err(CipError::ReplyDataTooLarge);
        }
        output[0] = self.len;
        output[1..total].copy_from_slice(self.as_bytes());
        Ok(total)
    }
}

impl Default for ShortText {
    fn default() -> Self {
        Self::empty()
    }
}

/// CIP Vol. 1 §5A-35.3 `Exception_Detail_Alarm` / `Exception_Detail_Warning` payload.
///
/// Encodes as 3 counted byte blocks:
/// - MFC (`sensors == 1`): `[2, c0, c1, 1, d0, 1, m0]` (`7` bytes)
/// - EMFC (`sensors >= 3`): `[2, c0, c1, 2, d0, d1, 1, m0]` (`8` bytes)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExceptionDetail {
    pub common: [u8; 2],
    pub device: [u8; 2],
    pub manufacturer: u8,
}

impl ExceptionDetail {
    /// Reserved bits in `common` bytes for EMFC (`Vol. 1 Table 6-39.10`): `[0] & 0xA0`, `[1] & 0x82`.
    ///
    /// cbindgen:ignore
    pub const COMMON_RESERVED_MASK: [u8; 2] = [0xA0, 0x82];
    /// Reserved bits in `device` bytes for EMFC (`Vol. 1 Table 6-39.10`): `[0] & 0xC0`, `[1] & 0xC0`.
    ///
    /// cbindgen:ignore
    pub const DEVICE_RESERVED_MASK: [u8; 2] = [0xC0, 0xC0];

    /// Builds an MFC exception detail record (`1` device exception byte).
    #[must_use]
    pub const fn mfc(common: [u8; 2], device: u8, manufacturer: u8) -> Self {
        Self {
            common,
            device: [device, 0],
            manufacturer,
        }
    }

    /// Builds an EMFC exception detail record (`2` device exception bytes).
    #[must_use]
    pub const fn emfc(common: [u8; 2], device: [u8; 2], manufacturer: u8) -> Self {
        Self {
            common,
            device,
            manufacturer,
        }
    }

    /// Builds an EMFC exception detail record with reserved bits cleared.
    #[must_use]
    pub const fn emfc_masked(common: [u8; 2], device: [u8; 2], manufacturer: u8) -> Self {
        Self {
            common: [
                common[0] & !Self::COMMON_RESERVED_MASK[0],
                common[1] & !Self::COMMON_RESERVED_MASK[1],
            ],
            device: [
                device[0] & !Self::DEVICE_RESERVED_MASK[0],
                device[1] & !Self::DEVICE_RESERVED_MASK[1],
            ],
            manufacturer,
        }
    }

    /// Returns `true` when all EMFC reserved exception bits in `common` and `device` are zero.
    #[must_use]
    pub const fn is_valid_emfc_bits(&self) -> bool {
        (self.common[0] & Self::COMMON_RESERVED_MASK[0]) == 0
            && (self.common[1] & Self::COMMON_RESERVED_MASK[1]) == 0
            && (self.device[0] & Self::DEVICE_RESERVED_MASK[0]) == 0
            && (self.device[1] & Self::DEVICE_RESERVED_MASK[1]) == 0
    }

    /// Encodes the exception detail structure for `sensors` (`1` -> 7 bytes, `>= 3` -> 8 bytes).
    pub fn encode(&self, sensors: u16, output: &mut [u8]) -> Result<usize, CipError> {
        let device_len = if sensors >= 3 { 2 } else { 1 };
        let total = 3 + (1 + device_len) + 2;
        if output.len() < total {
            return Err(CipError::ReplyDataTooLarge);
        }
        output[0] = 2;
        output[1] = self.common[0];
        output[2] = self.common[1];
        output[3] = device_len as u8;
        output[4] = self.device[0];
        let mut cursor = 5;
        if device_len == 2 {
            output[cursor] = self.device[1];
            cursor += 1;
        }
        output[cursor] = 1;
        output[cursor + 1] = self.manufacturer;
        Ok(total)
    }
}

/// Typed CIP attribute value exchanged with [`SemiconductorDevice::read_standard`] and
/// [`SemiconductorDevice::write_standard`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StandardValue {
    Bool(bool),
    Usint(u8),
    Uint(u16),
    Udint(u32),
    Int(i16),
    Dint(i32),
    Real(f32),
    ShortString(ShortText),
    ExceptionDetail(ExceptionDetail),
    Bytes {
        len: u8,
        data: [u8; Self::MAX_BYTES],
    },
}

impl StandardValue {
    /// Maximum byte payload capacity carried by [`StandardValue::Bytes`].
    ///
    /// cbindgen:ignore
    pub const MAX_BYTES: usize = 64;

    /// Constructs a raw `Bytes` payload (up to `64` bytes).
    pub fn bytes(slice: &[u8]) -> Result<Self, CipError> {
        if slice.len() > Self::MAX_BYTES {
            return Err(CipError::TooMuchData);
        }
        let mut data = [0u8; Self::MAX_BYTES];
        data[..slice.len()].copy_from_slice(slice);
        Ok(Self::Bytes {
            len: slice.len() as u8,
            data,
        })
    }

    /// Encodes the value in CIP little-endian wire format.
    pub fn encode(&self, sensors: u16, output: &mut [u8]) -> Result<usize, CipError> {
        match *self {
            Self::Bool(v) => write_slice(output, &[u8::from(v)]),
            Self::Usint(v) => write_slice(output, &[v]),
            Self::Uint(v) => write_slice(output, &v.to_le_bytes()),
            Self::Udint(v) => write_slice(output, &v.to_le_bytes()),
            Self::Int(v) => write_slice(output, &v.to_le_bytes()),
            Self::Dint(v) => write_slice(output, &v.to_le_bytes()),
            Self::Real(v) => write_slice(output, &v.to_le_bytes()),
            Self::ShortString(text) => text.encode(output),
            Self::ExceptionDetail(detail) => detail.encode(sensors, output),
            Self::Bytes { len, ref data } => write_slice(output, &data[..len as usize]),
        }
    }
}

/// Zero-heap S-Gas Calibration (`0x34`) instance record for multi-instance devices.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GasCalibrationSlot {
    pub instance: u16,
    pub gas_standard_number: u16,
    pub valid_sensor_instance: u16,
    pub gas_symbol: ShortText,
    pub full_scale_amount: Option<f32>,
    pub full_scale_units: u16,
    pub additional_scaler: Option<f32>,
    pub calibration_date: Option<u16>,
    pub calibration_gas_number: Option<u16>,
    pub gas_correction_factor: Option<f32>,
    pub calibration_pressure: Option<f32>,
    pub calibration_temperature: Option<f32>,
}

impl GasCalibrationSlot {
    /// Creates a baseline calibration slot with mandatory attributes `3` and `4`.
    #[must_use]
    pub const fn new(instance: u16, gas_standard_number: u16, valid_sensor_instance: u16) -> Self {
        Self {
            instance,
            gas_standard_number,
            valid_sensor_instance,
            gas_symbol: ShortText::empty(),
            full_scale_amount: None,
            full_scale_units: limits::GAS_FULL_SCALE_DEFAULT_UNITS,
            additional_scaler: None,
            calibration_date: None,
            calibration_gas_number: None,
            gas_correction_factor: None,
            calibration_pressure: None,
            calibration_temperature: None,
        }
    }

    /// Attaches a gas symbol (`Attr 5`).
    #[must_use]
    pub const fn with_symbol(mut self, gas_symbol: ShortText) -> Self {
        self.gas_symbol = gas_symbol;
        self
    }
}

/// Encodes `0x34/0/0x4B` (`Get_All_Instances`) as `[count: u16 LE] + N * [inst: u16, gas_std: u16, valid_sensor: u16]`.
pub fn encode_gas_calibration_list(
    slots: &[GasCalibrationSlot],
    output: &mut [u8],
) -> Result<usize, CipError> {
    let count = u16::try_from(slots.len()).map_err(|_| CipError::TooMuchData)?;
    let total = 2usize
        .checked_add(slots.len().saturating_mul(limits::GAS_LIST_ENTRY_BYTES))
        .ok_or(CipError::ReplyDataTooLarge)?;
    if output.len() < total {
        return Err(CipError::ReplyDataTooLarge);
    }
    output[..2].copy_from_slice(&count.to_le_bytes());
    let mut offset = 2;
    for slot in slots {
        output[offset..offset + 2].copy_from_slice(&slot.instance.to_le_bytes());
        output[offset + 2..offset + 4].copy_from_slice(&slot.gas_standard_number.to_le_bytes());
        output[offset + 4..offset + 6].copy_from_slice(&slot.valid_sensor_instance.to_le_bytes());
        offset += limits::GAS_LIST_ENTRY_BYTES;
    }
    Ok(total)
}

/// Encodes `slots` into a bounded [`StandardValue::Bytes`] for `read_standard((0x34, 0, Some(0x4B)))`.
pub fn gas_calibration_list_value(slots: &[GasCalibrationSlot]) -> Result<StandardValue, CipError> {
    let mut buf = [0u8; StandardValue::MAX_BYTES];
    let len = encode_gas_calibration_list(slots, &mut buf).map_err(|err| match err {
        CipError::ReplyDataTooLarge => CipError::TooMuchData,
        other => other,
    })?;
    StandardValue::bytes(&buf[..len])
}

/// Reads an S-Gas Calibration (`0x34`) instance attribute from a slice of [`GasCalibrationSlot`].
pub fn read_gas_slot_attribute(
    slots: &[GasCalibrationSlot],
    path: ObjectPath,
) -> Result<StandardValue, CipError> {
    let slot = slots
        .iter()
        .find(|slot| slot.instance == path.instance)
        .ok_or(CipError::ObjectDoesNotExist)?;
    match path.attribute {
        Some(attr::gas_calibration::GAS_STD_NUMBER) => {
            Ok(StandardValue::Uint(slot.gas_standard_number))
        }
        Some(attr::gas_calibration::VALID_SENSOR_INSTANCE) => {
            Ok(StandardValue::Uint(slot.valid_sensor_instance))
        }
        Some(attr::gas_calibration::GAS_SYMBOL) => Ok(StandardValue::ShortString(slot.gas_symbol)),
        Some(attr::gas_calibration::FULL_SCALE) => {
            let amount = slot
                .full_scale_amount
                .ok_or(CipError::AttributeNotSupported)?;
            let mut buf = [0u8; limits::GAS_FULL_SCALE_BYTES];
            buf[0..4].copy_from_slice(&amount.to_le_bytes());
            buf[4..6].copy_from_slice(&slot.full_scale_units.to_le_bytes());
            StandardValue::bytes(&buf)
        }
        Some(attr::gas_calibration::ADDITIONAL_SCALER) => slot
            .additional_scaler
            .map(StandardValue::Real)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::CALIBRATION_DATE) => slot
            .calibration_date
            .map(StandardValue::Uint)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::CALIBRATION_GAS_NUMBER) => slot
            .calibration_gas_number
            .map(StandardValue::Uint)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::GAS_CORRECTION_FACTOR) => slot
            .gas_correction_factor
            .map(StandardValue::Real)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::CALIBRATION_PRESSURE) => slot
            .calibration_pressure
            .map(StandardValue::Real)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::CALIBRATION_TEMPERATURE) => slot
            .calibration_temperature
            .map(StandardValue::Real)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::SUBCLASS) => Ok(StandardValue::Uint(1)),
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Writes a settable S-Gas Calibration (`0x34`) instance attribute into `slots`.
pub fn write_gas_slot_attribute(
    slots: &mut [GasCalibrationSlot],
    path: ObjectPath,
    value: StandardValue,
) -> Result<(), CipError> {
    let slot = slots
        .iter_mut()
        .find(|slot| slot.instance == path.instance)
        .ok_or(CipError::ObjectDoesNotExist)?;
    match (path.attribute, value) {
        (
            Some(
                attr::gas_calibration::GAS_STD_NUMBER
                | attr::gas_calibration::VALID_SENSOR_INSTANCE
                | attr::gas_calibration::SUBCLASS,
            ),
            _,
        ) => Err(CipError::AttributeNotSettable),
        (
            Some(
                attr @ (attr::gas_calibration::CALIBRATION_DATE
                | attr::gas_calibration::CALIBRATION_GAS_NUMBER
                | attr::gas_calibration::GAS_CORRECTION_FACTOR
                | attr::gas_calibration::CALIBRATION_PRESSURE
                | attr::gas_calibration::CALIBRATION_TEMPERATURE),
            ),
            _,
        ) => {
            let present = match attr {
                attr::gas_calibration::CALIBRATION_DATE => slot.calibration_date.is_some(),
                attr::gas_calibration::CALIBRATION_GAS_NUMBER => {
                    slot.calibration_gas_number.is_some()
                }
                attr::gas_calibration::GAS_CORRECTION_FACTOR => {
                    slot.gas_correction_factor.is_some()
                }
                attr::gas_calibration::CALIBRATION_PRESSURE => slot.calibration_pressure.is_some(),
                attr::gas_calibration::CALIBRATION_TEMPERATURE => {
                    slot.calibration_temperature.is_some()
                }
                _ => false,
            };
            if present {
                Err(CipError::AttributeNotSettable)
            } else {
                Err(CipError::AttributeNotSupported)
            }
        }
        (Some(attr::gas_calibration::GAS_SYMBOL), StandardValue::ShortString(text)) => {
            slot.gas_symbol = text;
            Ok(())
        }
        (Some(attr::gas_calibration::FULL_SCALE), StandardValue::Bytes { len: 6, data }) => {
            let amount = f32::from_le_bytes([data[0], data[1], data[2], data[3]]);
            if !amount.is_finite() {
                return Err(CipError::InvalidAttributeValue);
            }
            slot.full_scale_amount = Some(amount);
            slot.full_scale_units = u16::from_le_bytes([data[4], data[5]]);
            Ok(())
        }
        (Some(attr::gas_calibration::ADDITIONAL_SCALER), StandardValue::Real(scaler)) => {
            if !scaler.is_finite() {
                return Err(CipError::InvalidAttributeValue);
            }
            slot.additional_scaler = Some(scaler);
            Ok(())
        }
        (
            Some(
                attr::gas_calibration::GAS_SYMBOL
                | attr::gas_calibration::FULL_SCALE
                | attr::gas_calibration::ADDITIONAL_SCALER,
            ),
            _,
        ) => Err(CipError::InvalidAttributeValue),
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// S-Device Supervisor (`0x30/1/11`) state machine states (CIP Vol. 1 §5A-35.2).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SupervisorState {
    SelfTesting = 1,
    #[default]
    Idle = 2,
    SelfTestException = 3,
    Executing = 4,
    Abort = 5,
    CriticalFault = 6,
}

impl SupervisorState {
    /// Decodes a raw `USINT` supervisor state.
    pub const fn from_raw(value: u8) -> Result<Self, CipError> {
        match value {
            1 => Ok(Self::SelfTesting),
            2 => Ok(Self::Idle),
            3 => Ok(Self::SelfTestException),
            4 => Ok(Self::Executing),
            5 => Ok(Self::Abort),
            6 => Ok(Self::CriticalFault),
            _ => Err(CipError::InvalidAttributeValue),
        }
    }

    /// Returns `true` if explicit output writes (setpoint / override / actuator) are allowed.
    #[must_use]
    pub const fn allows_output_write(self) -> bool {
        matches!(self, Self::Idle | Self::Executing)
    }
}

/// Explicit service commands targeting S-Device Supervisor (`0x30/1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorCommand {
    Reset,
    Start,
    Stop,
    Abort,
    PerformDiagnostics(u8),
    Recover,
}

/// I/O lifecycle notifications delivered to [`SemiconductorDevice::supervisor_event`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorEvent {
    IoOpened,
    IoDataReceived,
    IoClosed,
}

/// Notifies the device that an I/O connection has opened.
pub fn notify_io_opened<D: SemiconductorDevice + ?Sized>(device: &mut D) {
    let _ = device.supervisor_event(SupervisorEvent::IoOpened);
}

/// Notifies the device that fresh I/O output data was received.
pub fn notify_io_data<D: SemiconductorDevice + ?Sized>(device: &mut D) {
    let _ = device.supervisor_event(SupervisorEvent::IoDataReceived);
}

/// Notifies the device that an I/O connection has closed.
pub fn notify_io_closed<D: SemiconductorDevice + ?Sized>(device: &mut D) {
    let _ = device.supervisor_event(SupervisorEvent::IoClosed);
}

/// Returns `true` if the path/service belongs to the S-series objects (`0x30..=0x34`)
/// enabled under `capabilities` and `sensors`.
#[must_use]
pub const fn standard_declares(
    path: ObjectPath,
    service: u8,
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> bool {
    let _ = service;
    match path.class {
        CLASS_SUPERVISOR => path.instance <= 1,
        CLASS_SENSOR => path.instance <= sensors,
        CLASS_ACTUATOR => capabilities.actuator && path.instance <= 1,
        CLASS_CONTROLLER => path.instance <= 1,
        CLASS_GAS_CALIBRATION => capabilities.gas_calibration,
        _ => false,
    }
}

fn check_supervisor_output_writable<D: SemiconductorDevice + ?Sized>(
    device: &D,
    conflict: CipError,
) -> Result<(), CipError> {
    match device.supervisor_state() {
        Ok(state) if state.allows_output_write() => Ok(()),
        Ok(_) => Err(conflict),
        Err(CipError::ResourceUnavailable) => Ok(()),
        Err(err) => Err(err),
    }
}

/// Checks Supervisor state before permitting an explicit setpoint/override/actuator write.
///
/// Rejects `SelfTesting`, `SelfTestException`, `Abort`, and `CriticalFault` with
/// [`CipError::DeviceStateConflict`] (`0x10`). Allows `Idle`, `Executing`, or devices
/// that return [`CipError::ResourceUnavailable`] (not tracking supervisor state).
pub fn ensure_output_writable<D: SemiconductorDevice + ?Sized>(device: &D) -> Result<(), CipError> {
    check_supervisor_output_writable(device, CipError::DeviceStateConflict)
}

/// Checks Supervisor state before permitting S-Analog Actuator (`0x32/1/5..=6`) writes.
///
/// Rejects `SelfTesting`, `SelfTestException`, `Abort`, and `CriticalFault` with
/// [`CipError::ObjectStateConflict`] (`0x0C`) per CIP Vol. 1 §5A-37 & CIP PCTS §4.35.
pub(crate) fn ensure_actuator_writable<D: SemiconductorDevice + ?Sized>(
    device: &D,
) -> Result<(), CipError> {
    check_supervisor_output_writable(device, CipError::ObjectStateConflict)
}

/// Dispatches Class `0` attributes (`1`, `2`, `3`, `99`) and S-Gas Calibration Class
/// service `0x4B` (`Gas_List`), plus non-numeric instance services for `0x30..=0x34`.
///
/// Numeric attributes (`Data_Type` attr `3`, `Value`/`Setpoint` attr `6`, `Override` attr `5`
/// on `0x32`, and `Exception_Status` `0x30/1/12`) are handled by [`crate::NumericState`]
/// before delegating here.
pub fn dispatch_standard<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    sensors: u16,
) -> Result<usize, CipError> {
    let capabilities = device.capabilities();
    if !class_supported(request.path.class, capabilities) {
        return Err(CipError::ObjectDoesNotExist);
    }

    if request.path.instance == 0 {
        return dispatch_class0(device, request, output, sensors);
    }

    match request.path.class {
        CLASS_SUPERVISOR => dispatch_supervisor(device, request, output, capabilities, sensors),
        CLASS_SENSOR => dispatch_sensor(device, request, output, capabilities, sensors),
        CLASS_ACTUATOR => dispatch_actuator(device, request, output),
        CLASS_CONTROLLER => dispatch_controller(device, request, output, sensors),
        CLASS_GAS_CALIBRATION => dispatch_gas_calibration(device, request, output, sensors),
        _ => Err(CipError::ObjectDoesNotExist),
    }
}

const fn class_supported(class: u16, capabilities: DeviceCapabilities) -> bool {
    match class {
        CLASS_SUPERVISOR | CLASS_SENSOR | CLASS_CONTROLLER => true,
        CLASS_ACTUATOR => capabilities.actuator,
        CLASS_GAS_CALIBRATION => capabilities.gas_calibration,
        _ => false,
    }
}

pub(crate) const fn attr_path(class: u16, instance: u16, attribute: u16) -> ObjectPath {
    ObjectPath {
        class,
        instance,
        attribute: Some(attribute),
    }
}

fn dispatch_class0<D: SemiconductorDevice + ?Sized>(
    device: &D,
    request: Request<'_>,
    output: &mut [u8],
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.class == CLASS_GAS_CALIBRATION && request.service == SERVICE_GAS_LIST {
        if !request.data.is_empty() {
            return Err(CipError::TooMuchData);
        }
        return match device.read_standard(attr_path(
            CLASS_GAS_CALIBRATION,
            0,
            u16::from(SERVICE_GAS_LIST),
        )) {
            Ok(value) => value.encode(sensors, output),
            Err(CipError::AttributeNotSupported) => write_slice(output, &0u16.to_le_bytes()),
            Err(err) => Err(err),
        };
    }

    match request.service {
        SERVICE_GET_ATTRIBUTE_SINGLE => {
            if !request.data.is_empty() {
                return Err(CipError::TooMuchData);
            }
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            let value = match (request.path.class, attr) {
                (CLASS_SUPERVISOR, ATTR_CLASS_REVISION) => {
                    StandardValue::Uint(SUPERVISOR_CLASS_REVISION)
                }
                (CLASS_SENSOR..=CLASS_GAS_CALIBRATION, ATTR_CLASS_REVISION) => {
                    StandardValue::Uint(DEFAULT_CLASS_REVISION)
                }
                (CLASS_SENSOR, ATTR_MAX_INSTANCE | ATTR_NUM_INSTANCES) => {
                    StandardValue::Uint(sensors)
                }
                (CLASS_GAS_CALIBRATION, ATTR_MAX_INSTANCE | ATTR_NUM_INSTANCES) => {
                    match device.read_standard(request.path) {
                        Ok(val) => val,
                        Err(CipError::AttributeNotSupported | CipError::ObjectDoesNotExist) => {
                            let stats = gas_list_stats(device);
                            match (attr, stats) {
                                (ATTR_MAX_INSTANCE, Some((max_inst, _))) => {
                                    StandardValue::Uint(max_inst)
                                }
                                (ATTR_NUM_INSTANCES, Some((_, count))) => {
                                    StandardValue::Uint(count)
                                }
                                _ => StandardValue::Uint(SINGLE_INSTANCE_COUNT),
                            }
                        }
                        Err(err) => return Err(err),
                    }
                }
                (
                    CLASS_SUPERVISOR | CLASS_ACTUATOR | CLASS_CONTROLLER,
                    ATTR_MAX_INSTANCE | ATTR_NUM_INSTANCES,
                ) => StandardValue::Uint(SINGLE_INSTANCE_COUNT),
                // Class Attribute 99 (Subclass) is optional and must not be fabricated unless
                // explicitly backed by `device.read_standard` (CIP Vol. 1 §5A-35..39 / CIP PCTS §4.33..4.37).
                // `0x34/0/0x4B` is reserved inside `read_standard` for service `0x4B` (`Gas_List`);
                // Class Attribute `75` (`0x4B`) is undefined per CIP Vol. 1 §5A-39 & CIP PCTS §4.37.
                (CLASS_GAS_CALIBRATION, a) if a == u16::from(SERVICE_GAS_LIST) => {
                    return Err(CipError::AttributeNotSupported);
                }
                _ => match device.read_standard(request.path) {
                    Ok(val) => val,
                    Err(CipError::ObjectDoesNotExist) => {
                        return Err(CipError::AttributeNotSupported);
                    }
                    Err(err) => return Err(err),
                },
            };
            value.encode(sensors, output)
        }
        // CIP PCTS §4.0.1 / §4.33..4.37: Class 0 SET and other services return ServiceNotSupported.
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn validate_supervisor_transition<D: SemiconductorDevice + ?Sized>(
    device: &D,
    command: SupervisorCommand,
) -> Result<(), CipError> {
    let state = match device.supervisor_state() {
        Ok(s) => s,
        Err(CipError::ResourceUnavailable) => return Ok(()),
        Err(err) => return Err(err),
    };
    match command {
        SupervisorCommand::Start => match state {
            SupervisorState::Executing => Err(CipError::AlreadyInRequestedMode),
            SupervisorState::SelfTesting
            | SupervisorState::SelfTestException
            | SupervisorState::Abort
            | SupervisorState::CriticalFault => Err(CipError::ObjectStateConflict),
            SupervisorState::Idle => Ok(()),
        },
        SupervisorCommand::Stop => match state {
            SupervisorState::Idle => Err(CipError::AlreadyInRequestedMode),
            SupervisorState::SelfTesting
            | SupervisorState::SelfTestException
            | SupervisorState::Abort
            | SupervisorState::CriticalFault => Err(CipError::ObjectStateConflict),
            SupervisorState::Executing => Ok(()),
        },
        SupervisorCommand::Abort => match state {
            SupervisorState::Abort => Err(CipError::AlreadyInRequestedMode),
            SupervisorState::SelfTestException | SupervisorState::CriticalFault => {
                Err(CipError::ObjectStateConflict)
            }
            SupervisorState::SelfTesting | SupervisorState::Idle | SupervisorState::Executing => {
                Ok(())
            }
        },
        SupervisorCommand::Recover => match state {
            SupervisorState::Idle | SupervisorState::Executing | SupervisorState::CriticalFault => {
                Err(CipError::ObjectStateConflict)
            }
            SupervisorState::Abort
            | SupervisorState::SelfTesting
            | SupervisorState::SelfTestException => Ok(()),
        },
        SupervisorCommand::Reset | SupervisorCommand::PerformDiagnostics(_) => match state {
            SupervisorState::CriticalFault => Err(CipError::ObjectStateConflict),
            _ => Ok(()),
        },
    }
}

fn dispatch_supervisor<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.instance != 1 {
        return Err(unsupported_instance(request.path.instance));
    }

    match request.service {
        s_service::SUPERVISOR_RESET => {
            match request.data {
                [] | [0] => {}
                [_] => return Err(CipError::InvalidParameter),
                _ => return Err(CipError::TooMuchData),
            }
            validate_supervisor_transition(device, SupervisorCommand::Reset)?;
            device.supervisor_command(SupervisorCommand::Reset)?;
            Ok(0)
        }
        s_service::SUPERVISOR_START => {
            ensure_empty(request.data)?;
            validate_supervisor_transition(device, SupervisorCommand::Start)?;
            device.supervisor_command(SupervisorCommand::Start)?;
            Ok(0)
        }
        s_service::SUPERVISOR_STOP => {
            ensure_empty(request.data)?;
            validate_supervisor_transition(device, SupervisorCommand::Stop)?;
            device.supervisor_command(SupervisorCommand::Stop)?;
            Ok(0)
        }
        s_service::SUPERVISOR_ABORT => {
            ensure_empty(request.data)?;
            validate_supervisor_transition(device, SupervisorCommand::Abort)?;
            device.supervisor_command(SupervisorCommand::Abort)?;
            Ok(0)
        }
        s_service::SUPERVISOR_RECOVER => {
            ensure_empty(request.data)?;
            validate_supervisor_transition(device, SupervisorCommand::Recover)?;
            device.supervisor_command(SupervisorCommand::Recover)?;
            Ok(0)
        }
        s_service::SUPERVISOR_PERFORM_DIAGNOSTICS => {
            if request.data.is_empty() {
                return Err(CipError::NotEnoughData);
            }
            if request.data.len() > 1 {
                return Err(CipError::TooMuchData);
            }
            let id = request.data[0];
            // CIP Vol. 1 §5A-35.4.5 / CIP PCTS §4.33: IDs 1..=127 are invalid.
            if (limits::DIAG_INVALID_ID_START..limits::DIAG_INVALID_ID_END_EXCL).contains(&id) {
                return Err(CipError::InvalidParameter);
            }
            let cmd = SupervisorCommand::PerformDiagnostics(id);
            validate_supervisor_transition(device, cmd)?;
            device.supervisor_command(cmd)?;
            Ok(0)
        }
        SERVICE_GET_ATTRIBUTE_SINGLE => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                ATTR_SUPERVISOR_DEVICE_STATUS => {
                    let state = match device.supervisor_state() {
                        Ok(s) => s as u8,
                        Err(CipError::ResourceUnavailable) => {
                            match device.read_standard(request.path) {
                                Ok(StandardValue::Usint(v)) => v,
                                Ok(_) => return Err(CipError::InvalidAttributeValue),
                                Err(CipError::AttributeNotSupported) => SupervisorState::Idle as u8,
                                Err(err) => return Err(err),
                            }
                        }
                        Err(err) => return Err(err),
                    };
                    write_slice(output, &[state])
                }
                ATTR_SUPERVISOR_EXCEPTION_DETAIL_ALARM
                | ATTR_SUPERVISOR_EXCEPTION_DETAIL_WARNING => {
                    if !capabilities.extended_exception {
                        return Err(CipError::AttributeNotSupported);
                    }
                    match device.read_standard(request.path) {
                        Ok(val) => val.encode(sensors, output),
                        Err(CipError::AttributeNotSupported) => {
                            ExceptionDetail::default().encode(sensors, output)
                        }
                        Err(err) => Err(err),
                    }
                }
                _ => device.read_standard(request.path)?.encode(sensors, output),
            }
        }
        SERVICE_SET_ATTRIBUTE_SINGLE => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                ATTR_SUPERVISOR_DEVICE_STATUS | ATTR_SUPERVISOR_EXCEPTION_STATUS => {
                    Err(CipError::AttributeNotSettable)
                }
                ATTR_SUPERVISOR_EXCEPTION_DETAIL_ALARM
                | ATTR_SUPERVISOR_EXCEPTION_DETAIL_WARNING => {
                    if capabilities.extended_exception {
                        Err(CipError::AttributeNotSettable)
                    } else {
                        Err(CipError::AttributeNotSupported)
                    }
                }
                ATTR_SUPERVISOR_ALARM_ENABLE | ATTR_SUPERVISOR_WARNING_ENABLE => {
                    let val = decode_bool(request.data)?;
                    device.write_standard(request.path, StandardValue::Bool(val))?;
                    Ok(0)
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    match device.write_standard(request.path, val) {
                        Ok(()) => Ok(0),
                        Err(CipError::AttributeNotSupported) => {
                            if device.read_standard(request.path).is_ok() {
                                Err(CipError::AttributeNotSettable)
                            } else {
                                Err(CipError::AttributeNotSupported)
                            }
                        }
                        Err(err) => Err(err),
                    }
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

#[derive(Clone, Copy)]
enum SensorCalMismatchError {
    Conflict,
    InvalidValue,
}

impl SensorCalMismatchError {
    const fn into_cip(self) -> CipError {
        match self {
            Self::Conflict => CipError::ObjectStateConflict,
            Self::InvalidValue => CipError::InvalidAttributeValue,
        }
    }
}

fn parse_gas_list_record(bytes: &[u8], cal_id: u16) -> Option<Option<u16>> {
    if bytes.len() < 2 {
        return None;
    }
    let count = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
    if bytes.len() != 2 + count.saturating_mul(limits::GAS_LIST_ENTRY_BYTES) {
        return None;
    }
    let (chunks, remainder) = bytes[2..].as_chunks::<{ limits::GAS_LIST_ENTRY_BYTES }>();
    if !remainder.is_empty() {
        return None;
    }
    for chunk in chunks {
        let inst = u16::from_le_bytes([chunk[0], chunk[1]]);
        let sensor = u16::from_le_bytes([chunk[4], chunk[5]]);
        if inst == cal_id {
            return Some(Some(sensor));
        }
    }
    Some(None)
}

fn gas_list_stats<D: SemiconductorDevice + ?Sized>(device: &D) -> Option<(u16, u16)> {
    let Ok(StandardValue::Bytes { len, data }) = device.read_standard(attr_path(
        CLASS_GAS_CALIBRATION,
        0,
        u16::from(SERVICE_GAS_LIST),
    )) else {
        return None;
    };
    let bytes = &data[..usize::from(len)];
    if bytes.len() < 2 {
        return None;
    }
    let count = u16::from_le_bytes([bytes[0], bytes[1]]);
    if bytes.len() != 2 + usize::from(count).saturating_mul(limits::GAS_LIST_ENTRY_BYTES) {
        return None;
    }
    let (chunks, remainder) = bytes[2..].as_chunks::<{ limits::GAS_LIST_ENTRY_BYTES }>();
    if !remainder.is_empty() {
        return None;
    }
    let mut max_inst = 0u16;
    for chunk in chunks {
        let inst = u16::from_le_bytes([chunk[0], chunk[1]]);
        if inst > max_inst {
            max_inst = inst;
        }
    }
    Some((max_inst, count))
}

fn validate_gas_cal_instance<D: SemiconductorDevice + ?Sized>(
    device: &D,
    sensor_inst: u16,
    cal_id: u16,
    mismatch: SensorCalMismatchError,
) -> Result<(), CipError> {
    if cal_id == 0 {
        return Ok(());
    }
    match device.read_standard(attr_path(
        CLASS_GAS_CALIBRATION,
        cal_id,
        attr::gas_calibration::VALID_SENSOR_INSTANCE,
    )) {
        Ok(StandardValue::Uint(s)) => {
            if s == sensor_inst {
                Ok(())
            } else {
                Err(mismatch.into_cip())
            }
        }
        Ok(StandardValue::Usint(s)) => {
            if u16::from(s) == sensor_inst {
                Ok(())
            } else {
                Err(mismatch.into_cip())
            }
        }
        Ok(_) => Err(CipError::InvalidAttributeValue),
        Err(CipError::ObjectDoesNotExist) => Err(CipError::InvalidAttributeValue),
        Err(CipError::AttributeNotSupported) => {
            if let Ok(StandardValue::Bytes { len, data }) = device.read_standard(attr_path(
                CLASS_GAS_CALIBRATION,
                0,
                u16::from(SERVICE_GAS_LIST),
            )) && let Some(found) = parse_gas_list_record(&data[..usize::from(len)], cal_id)
            {
                return match found {
                    Some(s) if s == sensor_inst => Ok(()),
                    Some(_) => Err(mismatch.into_cip()),
                    None => Err(CipError::InvalidAttributeValue),
                };
            }
            if cal_id == 1 {
                Ok(())
            } else {
                Err(CipError::InvalidAttributeValue)
            }
        }
        Err(err) => Err(err),
    }
}

pub(crate) fn dispatch_sensor_calibration<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    fmt: DataType,
) -> Result<usize, CipError> {
    let instance = request.path.instance;
    match request.service {
        s_service::SENSOR_ZERO_ADJUST => {
            let target = if request.data.is_empty() {
                None
            } else {
                Some(match fmt {
                    DataType::Int => {
                        SensorCalibrationValue::Int(RealField::decode_i16(request.data)?)
                    }
                    DataType::Real => {
                        SensorCalibrationValue::Real(RealField::decode_f32(request.data)?)
                    }
                })
            };
            device.calibrate_sensor(SensorCalibrationCommand::ZeroAdjust { instance, target })?;
            Ok(0)
        }
        s_service::SENSOR_GAIN_ADJUST => {
            let target = match fmt {
                DataType::Int => SensorCalibrationValue::Int(RealField::decode_i16(request.data)?),
                DataType::Real => {
                    SensorCalibrationValue::Real(RealField::decode_f32(request.data)?)
                }
            };
            device.calibrate_sensor(SensorCalibrationCommand::GainAdjust { instance, target })?;
            Ok(0)
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn dispatch_sensor<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.instance > sensors {
        return Err(unsupported_instance(request.path.instance));
    }

    if matches!(
        request.service,
        s_service::SENSOR_ZERO_ADJUST | s_service::SENSOR_GAIN_ADJUST
    ) {
        let fmt = if capabilities.real
            && let Ok(StandardValue::Usint(raw)) = device.read_standard(attr_path(
                CLASS_SENSOR,
                request.path.instance,
                attr::sensor::DATA_TYPE,
            )) {
            DataType::from_raw(raw)?
        } else {
            DataType::Int
        };
        return dispatch_sensor_calibration(device, request, fmt);
    }

    match request.service {
        SERVICE_GET_ATTRIBUTE_SINGLE => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                attr::sensor::ACTIVE_GAS_CAL_INSTANCE => {
                    if !capabilities.gas_calibration {
                        return Err(CipError::AttributeNotSupported);
                    }
                    let id = match device.read_standard(request.path) {
                        Ok(StandardValue::Uint(id)) => id,
                        Ok(StandardValue::Usint(id)) => u16::from(id),
                        Ok(_) => return Err(CipError::InvalidAttributeValue),
                        Err(CipError::AttributeNotSupported) => 0,
                        Err(err) => return Err(err),
                    };
                    validate_gas_cal_instance(
                        device,
                        request.path.instance,
                        id,
                        SensorCalMismatchError::InvalidValue,
                    )?;
                    write_slice(output, &id.to_le_bytes())
                }
                attr::sensor::SUBCLASS => {
                    if request.path.instance == 1 {
                        write_slice(output, &1u16.to_le_bytes())
                    } else {
                        Err(CipError::AttributeNotSupported)
                    }
                }
                _ => device.read_standard(request.path)?.encode(sensors, output),
            }
        }
        SERVICE_SET_ATTRIBUTE_SINGLE => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                attr::sensor::ACTIVE_GAS_CAL_INSTANCE => {
                    if !capabilities.gas_calibration {
                        return Err(CipError::AttributeNotSupported);
                    }
                    let id = decode_uint(request.data)?;
                    validate_gas_cal_instance(
                        device,
                        request.path.instance,
                        id,
                        SensorCalMismatchError::Conflict,
                    )?;
                    match device.write_standard(request.path, StandardValue::Uint(id)) {
                        Ok(()) | Err(CipError::AttributeNotSupported) => Ok(0),
                        Err(err) => Err(err),
                    }
                }
                attr::sensor::SUBCLASS => {
                    if request.path.instance == 1 {
                        Err(CipError::AttributeNotSettable)
                    } else {
                        Err(CipError::AttributeNotSupported)
                    }
                }
                attr::sensor::DATA_UNITS => {
                    let units = decode_uint(request.data)?;
                    device.write_standard(request.path, StandardValue::Uint(units))?;
                    Ok(0)
                }
                attr::sensor::STATUS => Err(CipError::AttributeNotSettable),
                attr::sensor::READING_VALID => {
                    if device.read_standard(request.path).is_ok() {
                        Err(CipError::AttributeNotSettable)
                    } else {
                        Err(CipError::AttributeNotSupported)
                    }
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn dispatch_actuator<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
) -> Result<usize, CipError> {
    if request.path.instance != 1 {
        return Err(unsupported_instance(request.path.instance));
    }
    match request.service {
        SERVICE_GET_ATTRIBUTE_SINGLE => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            if attr == attr::SUBCLASS {
                return Err(CipError::AttributeNotSupported);
            }
            device.read_standard(request.path)?.encode(1, output)
        }
        SERVICE_SET_ATTRIBUTE_SINGLE => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                attr::actuator::STATUS => Err(CipError::AttributeNotSettable),
                attr::SUBCLASS => Err(CipError::AttributeNotSupported),
                attr::actuator::DATA_UNITS => {
                    let units = decode_uint(request.data)?;
                    device.write_standard(request.path, StandardValue::Uint(units))?;
                    Ok(0)
                }
                attr::actuator::ALARM_ENABLE | attr::actuator::WARNING_ENABLE => {
                    let _ = device.read_standard(request.path)?;
                    let val = decode_bool(request.data)?;
                    device.write_standard(request.path, StandardValue::Bool(val))?;
                    Ok(0)
                }
                attr::actuator::SAFE_STATE => {
                    let _ = device.read_standard(request.path)?;
                    let mode = decode_usint(request.data)?;
                    if mode > limits::ACTUATOR_MAX_SAFE_ACTION {
                        return Err(CipError::InvalidAttributeValue);
                    }
                    device.write_standard(request.path, StandardValue::Usint(mode))?;
                    Ok(0)
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn dispatch_controller<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.instance != 1 {
        return Err(unsupported_instance(request.path.instance));
    }
    match request.service {
        SERVICE_GET_ATTRIBUTE_SINGLE => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            if matches!(
                attr,
                attr::controller::CV_DATA_TYPE
                    | attr::controller::CONTROL_VARIABLE
                    | attr::SUBCLASS
            ) {
                return Err(CipError::AttributeNotSupported);
            }
            device.read_standard(request.path)?.encode(sensors, output)
        }
        SERVICE_SET_ATTRIBUTE_SINGLE => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                attr::controller::CV_DATA_TYPE
                | attr::controller::CONTROL_VARIABLE
                | attr::SUBCLASS => Err(CipError::AttributeNotSupported),
                attr::controller::STATUS => Err(CipError::AttributeNotSettable),
                attr::controller::PROCESS_VARIABLE => {
                    if sensors >= EMFC_SENSOR_INSTANCES
                        || device.read_standard(request.path).is_ok()
                    {
                        Err(CipError::AttributeNotSettable)
                    } else {
                        Err(CipError::AttributeNotSupported)
                    }
                }
                attr::controller::DATA_UNITS => {
                    let units = decode_uint(request.data)?;
                    device.write_standard(request.path, StandardValue::Uint(units))?;
                    Ok(0)
                }
                attr::controller::CONTROL_MODE => {
                    let mode = decode_usint(request.data)?;
                    device.write_standard(request.path, StandardValue::Usint(mode))?;
                    Ok(0)
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn gas_calibration_instance_exists<D: SemiconductorDevice + ?Sized>(
    device: &D,
    instance: u16,
) -> Result<(), CipError> {
    if let Ok(StandardValue::Bytes { len, data }) = device.read_standard(attr_path(
        CLASS_GAS_CALIBRATION,
        0,
        u16::from(SERVICE_GAS_LIST),
    )) && let Some(found) = parse_gas_list_record(&data[..usize::from(len)], instance)
    {
        return if found.is_some() {
            Ok(())
        } else {
            Err(CipError::ObjectDoesNotExist)
        };
    }
    if instance == 1 {
        return Ok(());
    }
    match device.read_standard(attr_path(
        CLASS_GAS_CALIBRATION,
        instance,
        attr::gas_calibration::GAS_STD_NUMBER,
    )) {
        Ok(_) => Ok(()),
        Err(CipError::AttributeNotSupported | CipError::ObjectDoesNotExist) => {
            Err(CipError::ObjectDoesNotExist)
        }
        Err(err) => Err(err),
    }
}

fn decode_short_string(data: &[u8]) -> Result<ShortText, CipError> {
    let (&str_len, rest) = data.split_first().ok_or(CipError::NotEnoughData)?;
    let expected = usize::from(str_len);
    if expected > ShortText::MAX_LEN {
        return Err(CipError::InvalidAttributeValue);
    }
    if rest.len() < expected {
        return Err(CipError::NotEnoughData);
    }
    if rest.len() > expected {
        return Err(CipError::TooMuchData);
    }
    let text = core::str::from_utf8(rest).map_err(|_| CipError::InvalidAttributeValue)?;
    ShortText::new(text)
}

fn dispatch_gas_calibration<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    sensors: u16,
) -> Result<usize, CipError> {
    gas_calibration_instance_exists(device, request.path.instance)?;
    match request.service {
        SERVICE_GET_ATTRIBUTE_SINGLE => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                attr::gas_calibration::GAS_STD_NUMBER
                | attr::gas_calibration::VALID_SENSOR_INSTANCE => {
                    match device.read_standard(request.path) {
                        Ok(val) => val.encode(sensors, output),
                        Err(CipError::AttributeNotSupported) => {
                            write_slice(output, &0u16.to_le_bytes())
                        }
                        Err(err) => Err(err),
                    }
                }
                attr::gas_calibration::SUBCLASS => match device.read_standard(request.path) {
                    Ok(val) => val.encode(sensors, output),
                    Err(CipError::AttributeNotSupported) => {
                        write_slice(output, &1u16.to_le_bytes())
                    }
                    Err(err) => Err(err),
                },
                _ => device.read_standard(request.path)?.encode(sensors, output),
            }
        }
        SERVICE_SET_ATTRIBUTE_SINGLE => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                attr::gas_calibration::GAS_STD_NUMBER
                | attr::gas_calibration::VALID_SENSOR_INSTANCE
                | attr::gas_calibration::SUBCLASS => Err(CipError::AttributeNotSettable),
                attr::gas_calibration::CALIBRATION_DATE
                | attr::gas_calibration::CALIBRATION_GAS_NUMBER
                | attr::gas_calibration::GAS_CORRECTION_FACTOR
                | attr::gas_calibration::CALIBRATION_PRESSURE
                | attr::gas_calibration::CALIBRATION_TEMPERATURE => {
                    if device.read_standard(request.path).is_ok() {
                        Err(CipError::AttributeNotSettable)
                    } else {
                        Err(CipError::AttributeNotSupported)
                    }
                }
                attr::gas_calibration::GAS_SYMBOL => {
                    let text = decode_short_string(request.data)?;
                    device.write_standard(request.path, StandardValue::ShortString(text))?;
                    Ok(0)
                }
                attr::gas_calibration::FULL_SCALE => {
                    if request.data.len() < limits::GAS_FULL_SCALE_BYTES {
                        return Err(CipError::NotEnoughData);
                    }
                    if request.data.len() > limits::GAS_FULL_SCALE_BYTES {
                        return Err(CipError::TooMuchData);
                    }
                    let _ = RealField::decode_f32(&request.data[..4])?;
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
                attr::gas_calibration::ADDITIONAL_SCALER => {
                    let scaler = RealField::decode_f32(request.data)?;
                    device.write_standard(request.path, StandardValue::Real(scaler))?;
                    Ok(0)
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

pub(crate) fn ensure_empty(data: &[u8]) -> Result<(), CipError> {
    if data.is_empty() {
        Ok(())
    } else {
        Err(CipError::TooMuchData)
    }
}

pub(crate) fn decode_usint(data: &[u8]) -> Result<u8, CipError> {
    if data.is_empty() {
        return Err(CipError::NotEnoughData);
    }
    if data.len() > 1 {
        return Err(CipError::TooMuchData);
    }
    Ok(data[0])
}

pub(crate) fn decode_bool(data: &[u8]) -> Result<bool, CipError> {
    let raw = decode_usint(data)?;
    match raw {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(CipError::InvalidAttributeValue),
    }
}

pub(crate) fn decode_uint(data: &[u8]) -> Result<u16, CipError> {
    if data.len() < 2 {
        return Err(CipError::NotEnoughData);
    }
    if data.len() > 2 {
        return Err(CipError::TooMuchData);
    }
    Ok(u16::from_le_bytes([data[0], data[1]]))
}

pub(crate) fn write_slice(output: &mut [u8], src: &[u8]) -> Result<usize, CipError> {
    if output.len() < src.len() {
        return Err(CipError::ReplyDataTooLarge);
    }
    output[..src.len()].copy_from_slice(src);
    Ok(src.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IntInputs, OutputUpdate};

    struct TestDevice {
        caps: DeviceCapabilities,
        state: SupervisorState,
        last_diag: Option<u8>,
        slots: [GasCalibrationSlot; 5],
        gas_cal_inst: u16,
    }

    impl Default for TestDevice {
        fn default() -> Self {
            Self {
                caps: DeviceCapabilities::emfc(),
                state: SupervisorState::Idle,
                last_diag: None,
                slots: [
                    GasCalibrationSlot::new(1, 13, 1).with_symbol(ShortText::new("N2").unwrap()),
                    GasCalibrationSlot::new(2, 4, 2).with_symbol(ShortText::new("Ar").unwrap()),
                    GasCalibrationSlot::new(3, 14, 1).with_symbol(ShortText::new("O2").unwrap()),
                    GasCalibrationSlot::new(4, 21, 1).with_symbol(ShortText::new("CF4").unwrap()),
                    GasCalibrationSlot::new(5, 28, 1).with_symbol(ShortText::new("SF6").unwrap()),
                ],
                gas_cal_inst: 0,
            }
        }
    }

    impl SemiconductorDevice for TestDevice {
        fn capabilities(&self) -> DeviceCapabilities {
            self.caps
        }

        fn int_inputs(&self) -> IntInputs {
            IntInputs::default()
        }

        fn apply_int_outputs(&mut self, _update: OutputUpdate) -> Result<(), CipError> {
            Ok(())
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            Ok(self.state)
        }

        fn supervisor_command(&mut self, command: SupervisorCommand) -> Result<(), CipError> {
            if let SupervisorCommand::PerformDiagnostics(id) = command {
                self.last_diag = Some(id);
            }
            Ok(())
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            match (path.class, path.instance, path.attribute) {
                (0x34, 0, Some(0x4B)) => gas_calibration_list_value(&self.slots),
                (0x34, 1..=5, _) => read_gas_slot_attribute(&self.slots, path),
                (0x31, 1..=3, Some(35)) => Ok(StandardValue::Uint(self.gas_cal_inst)),
                (0x30, 1, Some(13)) => Ok(StandardValue::ExceptionDetail(ExceptionDetail::emfc(
                    [0x01, 0x02],
                    [0x03, 0x04],
                    0x05,
                ))),
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            match (path.class, path.instance, path.attribute, value) {
                (0x34, 1..=5, _, val) => write_gas_slot_attribute(&mut self.slots, path, val),
                (0x31, 1..=3, Some(35), StandardValue::Uint(id)) => {
                    self.gas_cal_inst = id;
                    Ok(())
                }
                _ => Err(CipError::AttributeNotSupported),
            }
        }
    }

    fn inst_path(class: u16, instance: u16) -> ObjectPath {
        ObjectPath {
            class,
            instance,
            attribute: None,
        }
    }

    fn get_attr(
        dev: &mut TestDevice,
        class: u16,
        inst: u16,
        attr: u16,
        sensors: u16,
    ) -> Result<[u8; 32], (CipError, usize)> {
        let mut out = [0u8; 32];
        let req = Request {
            service: 0x0E,
            path: attr_path(class, inst, attr),
            data: &[],
        };
        match dispatch_standard(dev, req, &mut out, sensors) {
            Ok(len) => {
                let mut copy = [0u8; 32];
                copy[..len].copy_from_slice(&out[..len]);
                if len == 0 {
                    Err((CipError::VendorSpecificError, 0))
                } else {
                    Ok(copy)
                }
            }
            Err(e) => Err((e, 0)),
        }
    }

    #[test]
    fn class0_attributes_across_s_series_match_cip_pcts() {
        let mut dev = TestDevice::default();
        let expected = [
            (0x30u16, 2u16, 1u16, 1u16),
            (0x31, 1, 3, 3),
            (0x32, 1, 1, 1),
            (0x33, 1, 1, 1),
            (0x34, 1, 5, 5),
        ];
        for (class, rev, max_inst, num_inst) in expected {
            let mut out = [0u8; 8];
            for (attr, want) in [(1, rev), (2, max_inst), (3, num_inst)] {
                let len = dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x0E,
                        path: attr_path(class, 0, attr),
                        data: &[],
                    },
                    &mut out,
                    3,
                )
                .unwrap();
                assert_eq!(len, 2);
                assert_eq!(u16::from_le_bytes([out[0], out[1]]), want);
            }
            // Class Attribute 99 (Subclass) returns 0x14 unless explicitly implemented by device.
            let sub0_err = dispatch_standard(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(class, 0, 99),
                    data: &[],
                },
                &mut out,
                3,
            )
            .unwrap_err();
            assert_eq!(sub0_err, CipError::AttributeNotSupported);
            // SET on Class 0 returns ServiceNotSupported (0x08) per CIP PCTS §4.0.1.
            let set_err = dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(class, 0, 1),
                    data: &[1, 0],
                },
                &mut out,
                3,
            )
            .unwrap_err();
            assert_eq!(set_err, CipError::ServiceNotSupported);
        }
        // Sensor 1 has Subclass 1, Sensor 2/3 do not.
        let sub1 = get_attr(&mut dev, 0x31, 1, 99, 3).unwrap();
        assert_eq!(&sub1[..2], &1u16.to_le_bytes());
        assert_eq!(
            get_attr(&mut dev, 0x31, 2, 99, 3).unwrap_err().0,
            CipError::AttributeNotSupported
        );
    }

    #[test]
    fn perform_diagnostics_validates_id_range() {
        // CIP Vol. 1 §5A-35.4.5 / CIP PCTS §4.33: 1..=127 => InvalidParameter (0x20); 0 and 128..=255 valid.
        let mut dev = TestDevice::default();
        let mut out = [0u8; 8];
        for invalid in [1u8, 2, 64, 127] {
            let err = dispatch_standard(
                &mut dev,
                Request {
                    service: 0x4E,
                    path: inst_path(0x30, 1),
                    data: &[invalid],
                },
                &mut out,
                3,
            )
            .unwrap_err();
            assert_eq!(err, CipError::InvalidParameter);
        }
        for valid in [0u8, 128, 200, 255] {
            let len = dispatch_standard(
                &mut dev,
                Request {
                    service: 0x4E,
                    path: inst_path(0x30, 1),
                    data: &[valid],
                },
                &mut out,
                3,
            )
            .unwrap();
            assert_eq!(len, 0);
            assert_eq!(dev.last_diag, Some(valid));
        }
    }

    #[test]
    fn gas_calibration_list_and_sensor_attr35_cross_validation() {
        let mut dev = TestDevice::default();
        let mut out = [0u8; 64];
        // Class service 0x4B Get_All_Instances on 0x34/0 returns 2 + 5*6 = 32 bytes.
        let len = dispatch_standard(
            &mut dev,
            Request {
                service: 0x4B,
                path: inst_path(0x34, 0),
                data: &[],
            },
            &mut out,
            3,
        )
        .unwrap();
        assert_eq!(len, 32);
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 5);
        assert_eq!(&out[2..8], &[1, 0, 13, 0, 1, 0]);
        assert_eq!(&out[8..14], &[2, 0, 4, 0, 2, 0]);

        // Attr 3 (Gas_Standard_Number) & Attr 4 (Valid_Sensor_Instance) are UINT RO; Attr 99 = 1.
        assert_eq!(
            get_attr(&mut dev, 0x34, 2, 3, 3).unwrap()[..2],
            4u16.to_le_bytes()
        );
        assert_eq!(
            get_attr(&mut dev, 0x34, 2, 4, 3).unwrap()[..2],
            2u16.to_le_bytes()
        );
        assert_eq!(
            get_attr(&mut dev, 0x34, 2, 99, 3).unwrap()[..2],
            1u16.to_le_bytes()
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x34, 1, 4),
                    data: &2u16.to_le_bytes(),
                },
                &mut out,
                3,
            )
            .unwrap_err(),
            CipError::AttributeNotSettable
        );
        assert_eq!(
            get_attr(&mut dev, 0x34, 99, 3, 3).unwrap_err().0,
            CipError::ObjectDoesNotExist
        );

        // Sensor 1 attr 35 cannot select cal instance 2 while 0x34/2/4 == 2
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x31, 1, 35),
                    data: &2u16.to_le_bytes(),
                },
                &mut out,
                3,
            )
            .unwrap_err(),
            CipError::ObjectStateConflict
        );
        // Sensor 2 attr 35 CAN select cal instance 2 while 0x34/2/4 == 2
        dispatch_standard(
            &mut dev,
            Request {
                service: 0x10,
                path: attr_path(0x31, 2, 35),
                data: &2u16.to_le_bytes(),
            },
            &mut out,
            3,
        )
        .unwrap();
        // Absent calibration instance ID (99) rejected with InvalidAttributeValue (0x09)
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x31, 2, 35),
                    data: &99u16.to_le_bytes(),
                },
                &mut out,
                3,
            )
            .unwrap_err(),
            CipError::InvalidAttributeValue
        );
        // Corrupted NV cal ID (999) rejected on GET too
        dev.gas_cal_inst = 999;
        assert_eq!(
            get_attr(&mut dev, 0x31, 1, 35, 3).unwrap_err().0,
            CipError::InvalidAttributeValue
        );
    }

    #[test]
    fn extended_exception_gated_on_capability() {
        let mut dev = TestDevice::default();
        let mut out = [0u8; 16];
        let len = dispatch_standard(
            &mut dev,
            Request {
                service: 0x0E,
                path: attr_path(0x30, 1, 13),
                data: &[],
            },
            &mut out,
            3,
        )
        .unwrap();
        assert_eq!(&out[..len], &[2, 1, 2, 2, 3, 4, 1, 5]);
        assert!(!ExceptionDetail::emfc([0x01, 0x02], [0x03, 0x04], 0x05).is_valid_emfc_bits());
        assert!(
            ExceptionDetail::emfc_masked([0xFF, 0xFF], [0xFF, 0xFF], 0x05).is_valid_emfc_bits()
        );

        dev.caps.extended_exception = false;
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x30, 1, 13),
                    data: &[],
                },
                &mut out,
                1,
            )
            .unwrap_err(),
            CipError::AttributeNotSupported
        );
    }

    #[test]
    fn s_series_opcodes_ro_guards_and_unsupported_attrs() {
        let mut dev = TestDevice::default();
        let mut out = [0u8; 64];

        // 0x30 opcodes: 0x4D/0x4F -> ServiceNotSupported (0x08), Attr 8 -> RO (0x0E), Attr 99 -> 0x14
        for svc in [0x4Du8, 0x4F] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: svc,
                        path: inst_path(0x30, 1),
                        data: &[]
                    },
                    &mut out,
                    3
                ),
                Err(CipError::ServiceNotSupported)
            );
        }
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x30, 1, 13),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSettable)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x30, 1, 8),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSupported)
        );
        // CIP Vol. 1 §5A-39 / CIP PCTS §4.37: Class 0 attr 75 (0x4B) must return 0x14
        // rather than colliding with service 0x4B (`Gas_List`).
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x34, 0, 0x4B),
                    data: &[],
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSupported)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x30, 1, 99),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSupported)
        );

        // 0x31 Attr 99 SET on inst 2..=3 -> AttributeNotSupported (0x14); inst 1 -> RO (0x0E)
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x31, 1, 99),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSettable)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x31, 2, 99),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSupported)
        );

        // 0x32 Attr 7 RO -> 0x0E, Attr 99 -> 0x14
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x32, 1, 7),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSettable)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x32, 1, 99),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSupported)
        );

        // 0x33 Attr 8/9/99 -> 0x14 (GET & SET), Attr 10 RO -> 0x0E
        for attr in [8u16, 9, 99] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x0E,
                        path: attr_path(0x33, 1, attr),
                        data: &[]
                    },
                    &mut out,
                    3,
                ),
                Err(CipError::AttributeNotSupported)
            );
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x10,
                        path: attr_path(0x33, 1, attr),
                        data: &[0]
                    },
                    &mut out,
                    3,
                ),
                Err(CipError::AttributeNotSupported)
            );
        }
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x33, 1, 10),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSettable)
        );

        // 0x34 supports >= 6 slots (> 32B Bytes capacity up to 64B)
        let six_slots = [
            GasCalibrationSlot::new(1, 13, 1),
            GasCalibrationSlot::new(2, 4, 1),
            GasCalibrationSlot::new(3, 14, 1),
            GasCalibrationSlot::new(4, 21, 1),
            GasCalibrationSlot::new(5, 28, 1),
            GasCalibrationSlot::new(6, 30, 1),
        ];
        let val = gas_calibration_list_value(&six_slots).unwrap();
        let written = val.encode(3, &mut out).unwrap();
        assert_eq!(written, 2 + 6 * 6);
    }

    #[test]
    fn supervisor_recover_and_reset_payload_follow_vol1_table_5a_35_12() {
        let mut dev = TestDevice::default();
        let mut out = [0u8; 16];

        // Recover (0x4C) per CIP Vol. 1 Table 5A-35.12 & CIP PCTS §4.33 Step 6.7:
        // Ok in Abort | SelfTesting | SelfTestException; 0x0C in Idle | Executing | CriticalFault.
        for valid_state in [
            SupervisorState::Abort,
            SupervisorState::SelfTesting,
            SupervisorState::SelfTestException,
        ] {
            dev.state = valid_state;
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x4C,
                        path: inst_path(0x30, 1),
                        data: &[],
                    },
                    &mut out,
                    3,
                ),
                Ok(0),
                "0x30 Recover must succeed in {valid_state:?}"
            );
        }
        for conflict_state in [
            SupervisorState::Idle,
            SupervisorState::Executing,
            SupervisorState::CriticalFault,
        ] {
            dev.state = conflict_state;
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x4C,
                        path: inst_path(0x30, 1),
                        data: &[],
                    },
                    &mut out,
                    3,
                ),
                Err(CipError::ObjectStateConflict),
                "0x30 Recover must return 0x0C in {conflict_state:?}"
            );
        }

        // Reset (0x05): accepts [] and [0]; rejects [1]/[2] with 0x20 and >1B with 0x15.
        dev.state = SupervisorState::Idle;
        for valid_data in [&[][..], &[0][..]] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x05,
                        path: inst_path(0x30, 1),
                        data: valid_data,
                    },
                    &mut out,
                    3,
                ),
                Ok(0)
            );
        }
        for invalid_param in [&[1u8][..], &[2u8][..]] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x05,
                        path: inst_path(0x30, 1),
                        data: invalid_param,
                    },
                    &mut out,
                    3,
                ),
                Err(CipError::InvalidParameter)
            );
        }
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x05,
                    path: inst_path(0x30, 1),
                    data: &[0, 0],
                },
                &mut out,
                3,
            ),
            Err(CipError::TooMuchData)
        );
    }

    #[test]
    fn write_gas_slot_attribute_distinguishes_absent_optional_ro_from_present_ro() {
        let mut slots = [GasCalibrationSlot::new(1, 13, 1)];
        slots[0].calibration_date = Some(2026);
        for absent_attr in [9u16, 10, 95, 96] {
            assert_eq!(
                write_gas_slot_attribute(
                    &mut slots,
                    attr_path(0x34, 1, absent_attr),
                    StandardValue::Uint(1),
                ),
                Err(CipError::AttributeNotSupported)
            );
        }
        assert_eq!(
            write_gas_slot_attribute(&mut slots, attr_path(0x34, 1, 8), StandardValue::Uint(2027),),
            Err(CipError::AttributeNotSettable)
        );
    }
}
