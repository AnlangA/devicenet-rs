//! Shared MFC/EMFC C-ABI types, hook validation, and `SemiconductorDevice` bridge.

use crate::{DN_INVALID, DnCipStatus, DnStatus, valid};
use cip_semiconductor_objects::protocol::s_service;
use cip_semiconductor_objects::{
    DeviceCapabilities, ExceptionDetail, ExceptionStatus, GasCalibrationEntry, GasFullScale,
    IntInputs, IntOutputCommand, RealInputs, RealOutputCommand, SemiconductorDevice,
    SensorCalibrationCommand, SensorCalibrationValue, ShortText, StandardBytes, StandardValue,
    SupervisorCommand, SupervisorEvent, SupervisorState, ValveOverride, VendorAssemblySpec,
};
use core::ffi::c_void;
use core::{fmt, slice};
use devicenet_core::{CipError, IoDirection, ObjectPath};

const _: () = {
    assert!(
        ShortText::MAX_LEN <= 64,
        "ShortText::MAX_LEN exceeds DnStandardPayload::bytes capacity"
    );
    assert!(
        StandardBytes::MAX_LEN <= 64,
        "StandardBytes::MAX_LEN exceeds DnStandardPayload::bytes capacity"
    );
};

/// Capability bitmask passed to MFC/EMFC profile initialization (`dn_profile_caps_t`).
pub type DnProfileCaps = u8;

/// Enable S-Analog Actuator (`0x32`) and actuator assemblies (`6`/`8`, `18`/`20`, `0x01`).
pub const DN_PROFILE_CAP_ACTUATOR: DnProfileCaps = 0x01;
/// Enable `REAL` (`0xCA`) process representation and `REAL` assemblies (`0x02`).
pub const DN_PROFILE_CAP_REAL: DnProfileCaps = 0x02;
/// Enable S-Gas Calibration (`0x34`) and Sensor attribute `35` (`0x04`).
pub const DN_PROFILE_CAP_GAS_CALIBRATION: DnProfileCaps = 0x04;
/// Enable `Exception_Detail_Alarm` (`0x30/1/13`) and `Exception_Detail_Warning` (`0x30/1/14`, `0x08`).
pub const DN_PROFILE_CAP_EXTENDED_EXCEPTION: DnProfileCaps = 0x08;
const DN_PROFILE_CAP_VALID_MASK: u8 = DN_PROFILE_CAP_ACTUATOR
    | DN_PROFILE_CAP_REAL
    | DN_PROFILE_CAP_GAS_CALIBRATION
    | DN_PROFILE_CAP_EXTENDED_EXCEPTION;

const _: () = {
    assert!(
        DN_PROFILE_CAP_ACTUATOR == DeviceCapabilities::ACTUATOR.bits(),
        "DN_PROFILE_CAP_ACTUATOR parity"
    );
    assert!(
        DN_PROFILE_CAP_REAL == DeviceCapabilities::REAL.bits(),
        "DN_PROFILE_CAP_REAL parity"
    );
    assert!(
        DN_PROFILE_CAP_GAS_CALIBRATION == DeviceCapabilities::GAS_CALIBRATION.bits(),
        "DN_PROFILE_CAP_GAS_CALIBRATION parity"
    );
    assert!(
        DN_PROFILE_CAP_EXTENDED_EXCEPTION == DeviceCapabilities::EXTENDED_EXCEPTION.bits(),
        "DN_PROFILE_CAP_EXTENDED_EXCEPTION parity"
    );
};

/// Baseline `INT` flow process inputs (`dn_mfc_int_inputs_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnFlowIntInputs {
    /// Device exception status byte (`S-Device Supervisor` attribute 12).
    pub status: u8,
    /// Active valve override mode (`DN_SEMI_ACTUATOR_OVERRIDE_*`, `0..=4`).
    pub override_mode: u8,
    /// Measured mass flow reading (`INT`).
    pub flow: i16,
    /// Active flow setpoint (`INT`).
    pub setpoint: i16,
    /// Valve position / drive reading (`INT`).
    pub valve: i16,
}

/// Baseline `REAL` flow process inputs (`dn_mfc_real_inputs_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DnFlowRealInputs {
    /// Device exception status byte (`S-Device Supervisor` attribute 12).
    pub status: u8,
    /// Active valve override mode (`DN_SEMI_ACTUATOR_OVERRIDE_*`, `0..=4`).
    pub override_mode: u8,
    /// Measured mass flow reading (`REAL`, must be finite).
    pub flow: f32,
    /// Active flow setpoint (`REAL`, must be finite).
    pub setpoint: f32,
    /// Valve position / drive reading (`REAL`, must be finite).
    pub valve: f32,
}

/// Output update bitmask flag indicating that `setpoint` is present (`1`).
pub const DN_OUTPUT_SETPOINT: u8 = 1;
/// Output update bitmask flag indicating that `override_mode` is present (`2`).
pub const DN_OUTPUT_OVERRIDE: u8 = 2;
/// Output update bitmask flag indicating that `valve` is present (`4`).
pub const DN_OUTPUT_VALVE: u8 = 4;

/// Unset / empty [`DnStandardValue`] tag (`0`).
pub const DN_STANDARD_UNSET: u8 = 0;
/// `BOOL` value in `data.bool_val` (`0` or `1`, `1`).
pub const DN_STANDARD_BOOL: u8 = 1;
/// `USINT` / `BYTE` value in `data.usint_val` (`2`).
pub const DN_STANDARD_USINT: u8 = 2;
/// `UINT` / `ENGUNIT` value in `data.uint_val` (`3`).
pub const DN_STANDARD_UINT: u8 = 3;
/// `UDINT` value in `data.udint_val` (`4`).
pub const DN_STANDARD_UDINT: u8 = 4;
/// `INT` value in `data.int_val` (`5`).
pub const DN_STANDARD_INT: u8 = 5;
/// `DINT` value in `data.dint_val` (`6`).
pub const DN_STANDARD_DINT: u8 = 6;
/// Finite `REAL` value in `data.real_val` (`7`).
pub const DN_STANDARD_REAL: u8 = 7;
/// UTF-8 `SHORT_STRING` value in `data.bytes[..len]` (`len <= 64`, `8`).
pub const DN_STANDARD_TEXT: u8 = 8;
/// S-Device Supervisor exception detail in `data.exception_detail` (`9`).
pub const DN_STANDARD_EXCEPTION_DETAIL: u8 = 9;
/// S-Gas Calibration `Full_Scale` (`REAL` + `ENGUNIT`) in `data.gas_full_scale` (`10`).
pub const DN_STANDARD_GAS_FULL_SCALE: u8 = 10;
/// Raw pre-encoded CIP bytes in `data.bytes[..len]` (`len <= 64`, `11`).
pub const DN_STANDARD_BYTES: u8 = 11;

/// Calibration target kind: no explicit target supplied (`0`).
pub const DN_CAL_TARGET_NONE: u8 = 0;
/// Calibration target kind: `INT` target in `int_val` (`1`).
pub const DN_CAL_TARGET_INT: u8 = 1;
/// Calibration target kind: finite `REAL` target in `real_val` (`2`).
pub const DN_CAL_TARGET_REAL: u8 = 2;

/// Vendor assembly direction: device-produced input assembly (`0`).
pub const DN_IO_DIR_INPUT: u8 = 0;
/// Vendor assembly direction: device-consumed output assembly (`1`).
pub const DN_IO_DIR_OUTPUT: u8 = 1;

/// Maximum number of vendor-specific Assembly (`100..=199`) entries per device.
pub const DN_MAX_VENDOR_ASSEMBLIES: usize = 8;

/// Partial `INT` controller/actuator output update (`dn_int_output_update_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnIntOutputUpdate {
    /// Bitmask of valid fields (`DN_OUTPUT_SETPOINT | DN_OUTPUT_OVERRIDE | DN_OUTPUT_VALVE`).
    pub fields: u8,
    /// Requested valve override mode (`DN_SEMI_ACTUATOR_OVERRIDE_*`) when `DN_OUTPUT_OVERRIDE` is set.
    pub override_mode: u8,
    /// Requested `INT` flow setpoint when `DN_OUTPUT_SETPOINT` is set.
    pub setpoint: i16,
    /// Requested `INT` valve actuator value when `DN_OUTPUT_VALVE` is set.
    pub valve: i16,
}

impl From<IntOutputCommand> for DnIntOutputUpdate {
    fn from(command: IntOutputCommand) -> Self {
        let mut fields = 0u8;
        let mut out = Self::default();
        if let Some(sp) = command.setpoint() {
            fields |= DN_OUTPUT_SETPOINT;
            out.setpoint = sp;
        }
        if let Some(mode) = command.override_mode() {
            fields |= DN_OUTPUT_OVERRIDE;
            out.override_mode = u8::from(mode);
        }
        if let Some(valve) = command.valve() {
            fields |= DN_OUTPUT_VALVE;
            out.valve = valve;
        }
        out.fields = fields;
        out
    }
}

/// Partial `REAL` controller/actuator output update (`dn_real_output_update_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DnRealOutputUpdate {
    /// Bitmask of valid fields (`DN_OUTPUT_SETPOINT | DN_OUTPUT_OVERRIDE | DN_OUTPUT_VALVE`).
    pub fields: u8,
    /// Requested valve override mode (`DN_SEMI_ACTUATOR_OVERRIDE_*`) when `DN_OUTPUT_OVERRIDE` is set.
    pub override_mode: u8,
    /// Requested `REAL` flow setpoint when `DN_OUTPUT_SETPOINT` is set.
    pub setpoint: f32,
    /// Requested `REAL` valve actuator value when `DN_OUTPUT_VALVE` is set.
    pub valve: f32,
}

impl From<RealOutputCommand> for DnRealOutputUpdate {
    fn from(command: RealOutputCommand) -> Self {
        let mut fields = 0u8;
        let mut out = Self::default();
        if let Some(sp) = command.setpoint() {
            fields |= DN_OUTPUT_SETPOINT;
            out.setpoint = sp;
        }
        if let Some(mode) = command.override_mode() {
            fields |= DN_OUTPUT_OVERRIDE;
            out.override_mode = u8::from(mode);
        }
        if let Some(valve) = command.valve() {
            fields |= DN_OUTPUT_VALVE;
            out.valve = valve;
        }
        out.fields = fields;
        out
    }
}

/// CIP path key for standard S-series attribute callbacks (`dn_standard_key_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnStandardKey {
    /// Target CIP Object Class ID (`0x30..=0x34`).
    pub class_id: u16,
    /// Target CIP Instance ID (`0` for class attributes or `>= 1` for instance attributes).
    pub instance_id: u16,
    /// Target CIP Attribute ID.
    pub attribute_id: u16,
}

impl TryFrom<ObjectPath> for DnStandardKey {
    type Error = CipError;

    fn try_from(path: ObjectPath) -> Result<Self, Self::Error> {
        Ok(Self {
            class_id: path.class,
            instance_id: path.instance,
            attribute_id: path.attribute.ok_or(CipError::AttributeNotSupported)?,
        })
    }
}

/// S-Device Supervisor exception detail payload (`dn_exception_detail_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnExceptionDetail {
    /// Two-byte common exception bitmask (`[byte0, byte1]`).
    pub common: [u8; 2],
    /// Profile-specific device exception bitmask (`[byte0, byte1]`; MFC uses `device[0]` only).
    pub device: [u8; 2],
    /// Manufacturer-specific exception byte.
    pub manufacturer: u8,
}

/// S-Gas Calibration (`0x34/<inst>/6`) `Full_Scale` payload (`dn_gas_full_scale_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DnGasFullScale {
    /// Finite full-scale magnitude (`REAL`).
    pub amount: f32,
    /// CIP engineering unit code (`ENGUNIT`, e.g. `0x1401` sccm).
    pub units: u16,
}

/// Compact union payload carried inside [`DnStandardValue`] (`dn_standard_payload_t`).
#[repr(C)]
#[derive(Clone, Copy)]
pub union DnStandardPayload {
    /// `BOOL` payload (`0` or `1`) when `kind == DN_STANDARD_BOOL`.
    pub bool_val: u8,
    /// `USINT` / `BYTE` payload when `kind == DN_STANDARD_USINT`.
    pub usint_val: u8,
    /// `UINT` / `ENGUNIT` payload when `kind == DN_STANDARD_UINT`.
    pub uint_val: u16,
    /// `UDINT` payload when `kind == DN_STANDARD_UDINT`.
    pub udint_val: u32,
    /// `INT` payload when `kind == DN_STANDARD_INT`.
    pub int_val: i16,
    /// `DINT` payload when `kind == DN_STANDARD_DINT`.
    pub dint_val: i32,
    /// Finite `REAL` payload when `kind == DN_STANDARD_REAL`.
    pub real_val: f32,
    /// Supervisor exception detail when `kind == DN_STANDARD_EXCEPTION_DETAIL`.
    pub exception_detail: DnExceptionDetail,
    /// Gas calibration full scale when `kind == DN_STANDARD_GAS_FULL_SCALE`.
    pub gas_full_scale: DnGasFullScale,
    /// Raw byte or UTF-8 string payload (`bytes[..len]`) for `DN_STANDARD_TEXT` / `DN_STANDARD_BYTES`.
    pub bytes: [u8; 64],
}

impl fmt::Debug for DnStandardPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DnStandardPayload").finish_non_exhaustive()
    }
}

/// Tagged CIP S-series attribute value (`dn_standard_value_t`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DnStandardValue {
    /// Active payload discriminator (`DN_STANDARD_*`).
    pub kind: u8,
    /// Byte length in `data.bytes[..len]` for `DN_STANDARD_TEXT` and `DN_STANDARD_BYTES`.
    pub len: u8,
    /// Tagged payload union; only the member matching `kind` is active.
    pub data: DnStandardPayload,
}

impl Default for DnStandardValue {
    fn default() -> Self {
        Self {
            kind: DN_STANDARD_UNSET,
            len: 0,
            data: DnStandardPayload { bytes: [0; 64] },
        }
    }
}

impl fmt::Debug for DnStandardValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut ds = f.debug_struct("DnStandardValue");
        ds.field("kind", &self.kind);
        match self.kind {
            DN_STANDARD_BOOL => {
                // SAFETY: `self.kind == DN_STANDARD_BOOL` selects `bool_val`.
                let v = unsafe { self.data.bool_val };
                ds.field("bool_val", &v)
            }
            DN_STANDARD_USINT => {
                // SAFETY: `self.kind == DN_STANDARD_USINT` selects `usint_val`.
                let v = unsafe { self.data.usint_val };
                ds.field("usint_val", &v)
            }
            DN_STANDARD_UINT => {
                // SAFETY: `self.kind == DN_STANDARD_UINT` selects `uint_val`.
                let v = unsafe { self.data.uint_val };
                ds.field("uint_val", &v)
            }
            DN_STANDARD_UDINT => {
                // SAFETY: `self.kind == DN_STANDARD_UDINT` selects `udint_val`.
                let v = unsafe { self.data.udint_val };
                ds.field("udint_val", &v)
            }
            DN_STANDARD_INT => {
                // SAFETY: `self.kind == DN_STANDARD_INT` selects `int_val`.
                let v = unsafe { self.data.int_val };
                ds.field("int_val", &v)
            }
            DN_STANDARD_DINT => {
                // SAFETY: `self.kind == DN_STANDARD_DINT` selects `dint_val`.
                let v = unsafe { self.data.dint_val };
                ds.field("dint_val", &v)
            }
            DN_STANDARD_REAL => {
                // SAFETY: `self.kind == DN_STANDARD_REAL` selects `real_val`.
                let v = unsafe { self.data.real_val };
                ds.field("real_val", &v)
            }
            DN_STANDARD_EXCEPTION_DETAIL => {
                // SAFETY: `self.kind == DN_STANDARD_EXCEPTION_DETAIL` selects `exception_detail`.
                let v = unsafe { self.data.exception_detail };
                ds.field("exception_detail", &v)
            }
            DN_STANDARD_GAS_FULL_SCALE => {
                // SAFETY: `self.kind == DN_STANDARD_GAS_FULL_SCALE` selects `gas_full_scale`.
                let v = unsafe { self.data.gas_full_scale };
                ds.field("gas_full_scale", &v)
            }
            DN_STANDARD_TEXT | DN_STANDARD_BYTES => {
                // SAFETY: `DN_STANDARD_TEXT`/`DN_STANDARD_BYTES` select `bytes`; all 64 bytes are initialized.
                let bytes = unsafe { self.data.bytes };
                let slice = bytes.get(..usize::from(self.len)).unwrap_or(&[]);
                ds.field("len", &self.len).field("bytes", &slice)
            }
            _ => ds.field("len", &self.len),
        };
        ds.finish()
    }
}

impl DnStandardValue {
    pub(crate) fn decode(&self) -> Result<StandardValue, CipError> {
        match self.kind {
            DN_STANDARD_BOOL => {
                // SAFETY: `self.kind == DN_STANDARD_BOOL` selects `bool_val` (zero-initialized before callback).
                let raw = unsafe { self.data.bool_val };
                match raw {
                    0 => Ok(StandardValue::Bool(false)),
                    1 => Ok(StandardValue::Bool(true)),
                    _ => Err(CipError::InvalidAttributeValue),
                }
            }
            DN_STANDARD_USINT => {
                // SAFETY: `self.kind == DN_STANDARD_USINT` selects `usint_val`.
                Ok(StandardValue::Usint(unsafe { self.data.usint_val }))
            }
            DN_STANDARD_UINT => {
                // SAFETY: `self.kind == DN_STANDARD_UINT` selects `uint_val`.
                Ok(StandardValue::Uint(unsafe { self.data.uint_val }))
            }
            DN_STANDARD_UDINT => {
                // SAFETY: `self.kind == DN_STANDARD_UDINT` selects `udint_val`.
                Ok(StandardValue::Udint(unsafe { self.data.udint_val }))
            }
            DN_STANDARD_INT => {
                // SAFETY: `self.kind == DN_STANDARD_INT` selects `int_val`.
                Ok(StandardValue::Int(unsafe { self.data.int_val }))
            }
            DN_STANDARD_DINT => {
                // SAFETY: `self.kind == DN_STANDARD_DINT` selects `dint_val`.
                Ok(StandardValue::Dint(unsafe { self.data.dint_val }))
            }
            DN_STANDARD_REAL => {
                // SAFETY: `self.kind == DN_STANDARD_REAL` selects `real_val`.
                let v = unsafe { self.data.real_val };
                if !v.is_finite() {
                    return Err(CipError::InvalidAttributeValue);
                }
                Ok(StandardValue::Real(v))
            }
            DN_STANDARD_TEXT => {
                // SAFETY: `self.kind == DN_STANDARD_TEXT` selects `bytes` (zero-initialized before callback).
                let raw = unsafe { self.data.bytes };
                let slice = raw
                    .get(..usize::from(self.len))
                    .ok_or(CipError::InvalidAttributeValue)?;
                let text =
                    core::str::from_utf8(slice).map_err(|_err| CipError::InvalidAttributeValue)?;
                Ok(StandardValue::ShortString(ShortText::try_new(text)?))
            }
            DN_STANDARD_EXCEPTION_DETAIL => {
                // SAFETY: `self.kind == DN_STANDARD_EXCEPTION_DETAIL` selects `exception_detail`.
                let d = unsafe { self.data.exception_detail };
                Ok(StandardValue::ExceptionDetail(ExceptionDetail {
                    common: d.common,
                    device: d.device,
                    manufacturer: d.manufacturer,
                }))
            }
            DN_STANDARD_GAS_FULL_SCALE => {
                // SAFETY: `self.kind == DN_STANDARD_GAS_FULL_SCALE` selects `gas_full_scale`.
                let fs = unsafe { self.data.gas_full_scale };
                if !fs.amount.is_finite() {
                    return Err(CipError::InvalidAttributeValue);
                }
                Ok(StandardValue::GasFullScale(GasFullScale::new(
                    fs.amount, fs.units,
                )))
            }
            DN_STANDARD_BYTES => {
                // SAFETY: `self.kind == DN_STANDARD_BYTES` selects `bytes` (zero-initialized before callback).
                let raw = unsafe { self.data.bytes };
                let slice = raw
                    .get(..usize::from(self.len))
                    .ok_or(CipError::InvalidAttributeValue)?;
                StandardValue::bytes(slice)
            }
            _ => Err(CipError::InvalidAttributeValue),
        }
    }
}

impl TryFrom<StandardValue> for DnStandardValue {
    type Error = CipError;

    fn try_from(value: StandardValue) -> Result<Self, Self::Error> {
        let mut out = Self::default();
        match value {
            StandardValue::Bool(v) => {
                out.kind = DN_STANDARD_BOOL;
                out.data.bool_val = u8::from(v);
            }
            StandardValue::Usint(v) => {
                out.kind = DN_STANDARD_USINT;
                out.data.usint_val = v;
            }
            StandardValue::Uint(v) => {
                out.kind = DN_STANDARD_UINT;
                out.data.uint_val = v;
            }
            StandardValue::Udint(v) => {
                out.kind = DN_STANDARD_UDINT;
                out.data.udint_val = v;
            }
            StandardValue::Int(v) => {
                out.kind = DN_STANDARD_INT;
                out.data.int_val = v;
            }
            StandardValue::Dint(v) => {
                out.kind = DN_STANDARD_DINT;
                out.data.dint_val = v;
            }
            StandardValue::Real(v) => {
                if !v.is_finite() {
                    return Err(CipError::InvalidAttributeValue);
                }
                out.kind = DN_STANDARD_REAL;
                out.data.real_val = v;
            }
            StandardValue::ShortString(text) => {
                let b = text.as_bytes();
                let len = u8::try_from(b.len()).map_err(|_err| CipError::InvalidAttributeValue)?;
                let mut buf = [0u8; 64];
                let dst = buf
                    .get_mut(..b.len())
                    .ok_or(CipError::InvalidAttributeValue)?;
                dst.copy_from_slice(b);
                out.kind = DN_STANDARD_TEXT;
                out.len = len;
                out.data = DnStandardPayload { bytes: buf };
            }
            StandardValue::ExceptionDetail(detail) => {
                out.kind = DN_STANDARD_EXCEPTION_DETAIL;
                out.data.exception_detail = DnExceptionDetail {
                    common: detail.common,
                    device: detail.device,
                    manufacturer: detail.manufacturer,
                };
            }
            StandardValue::GasFullScale(fs) => {
                if !fs.amount.is_finite() {
                    return Err(CipError::InvalidAttributeValue);
                }
                out.kind = DN_STANDARD_GAS_FULL_SCALE;
                out.data.gas_full_scale = DnGasFullScale {
                    amount: fs.amount,
                    units: fs.units,
                };
            }
            StandardValue::Bytes(bytes) => {
                let slice = bytes.as_slice();
                let len =
                    u8::try_from(slice.len()).map_err(|_err| CipError::InvalidAttributeValue)?;
                let mut buf = [0u8; 64];
                let dst = buf
                    .get_mut(..slice.len())
                    .ok_or(CipError::InvalidAttributeValue)?;
                dst.copy_from_slice(slice);
                out.kind = DN_STANDARD_BYTES;
                out.len = len;
                out.data = DnStandardPayload { bytes: buf };
            }
            _ => return Err(CipError::InvalidAttributeValue),
        }
        Ok(out)
    }
}

/// Summary record emitted for each active S-Gas Calibration (`0x34`) instance (`dn_gas_calibration_entry_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnGasCalibrationEntry {
    /// 1-based S-Gas Calibration (`0x34`) instance ID.
    pub instance_id: u16,
    /// Attribute `3` (`Gas_Standard_Number`, `UINT`): SEMI E52 standard gas code.
    pub gas_standard_number: u16,
    /// Attribute `4` (`Valid_Sensor_Instance`, `UINT`): S-Analog Sensor instance bound to this slot.
    pub valid_sensor_instance: u16,
}

/// Visitor sink invoked once per active gas calibration slot inside [`DnVisitGasCalibrationsFn`].
pub type DnGasCalibrationVisitFn =
    unsafe extern "C" fn(visit_ctx: *mut c_void, entry: *const DnGasCalibrationEntry);

/// Callback enumerating S-Gas Calibration (`0x34`) slots for `0x34/0/0x4B` (`Get_All_Instances`).
///
/// Call `visit(visit_ctx, &entry)` once per active calibration slot and return
/// `DN_CIP_STATUS_SUCCESS` (`0`).
pub type DnVisitGasCalibrationsFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        visit: DnGasCalibrationVisitFn,
        visit_ctx: *mut c_void,
    ) -> DnCipStatus,
>;

/// S-Analog Sensor (`0x31`) calibration service arguments (`dn_sensor_calibration_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DnSensorCalibration {
    /// Target S-Analog Sensor (`0x31`) instance ID.
    pub instance_id: u16,
    /// CIP service code (`DN_SEMI_SENSOR_SVC_ZERO_ADJUST = 0x4B` or `DN_SEMI_SENSOR_SVC_GAIN_ADJUST = 0x4C`).
    pub service: u8,
    /// Target value encoding (`DN_CAL_TARGET_NONE`, `DN_CAL_TARGET_INT`, or `DN_CAL_TARGET_REAL`).
    pub target_kind: u8,
    /// `INT` calibration target when `target_kind == DN_CAL_TARGET_INT`; `0` otherwise.
    pub int_val: i16,
    /// Explicit padding bytes for C ABI alignment (always `0`).
    pub reserved: u16,
    /// Finite `REAL` calibration target when `target_kind == DN_CAL_TARGET_REAL`; `0.0` otherwise.
    pub real_val: f32,
}

impl TryFrom<SensorCalibrationCommand> for DnSensorCalibration {
    type Error = CipError;

    fn try_from(command: SensorCalibrationCommand) -> Result<Self, Self::Error> {
        let (instance_id, service, target) = match command {
            SensorCalibrationCommand::ZeroAdjust { instance, target } => {
                (instance, s_service::SENSOR_ZERO_ADJUST, target)
            }
            SensorCalibrationCommand::GainAdjust { instance, target } => {
                (instance, s_service::SENSOR_GAIN_ADJUST, Some(target))
            }
            _ => return Err(CipError::ServiceNotSupported),
        };
        match target {
            None => Ok(Self {
                instance_id,
                service,
                target_kind: DN_CAL_TARGET_NONE,
                int_val: 0,
                reserved: 0,
                real_val: 0.0,
            }),
            Some(SensorCalibrationValue::Int(val)) => Ok(Self {
                instance_id,
                service,
                target_kind: DN_CAL_TARGET_INT,
                int_val: val,
                reserved: 0,
                real_val: 0.0,
            }),
            Some(SensorCalibrationValue::Real(val)) => {
                if !val.is_finite() {
                    return Err(CipError::InvalidAttributeValue);
                }
                Ok(Self {
                    instance_id,
                    service,
                    target_kind: DN_CAL_TARGET_REAL,
                    int_val: 0,
                    reserved: 0,
                    real_val: val,
                })
            }
            Some(_) => Err(CipError::InvalidAttributeValue),
        }
    }
}

/// C ABI descriptor for one vendor-specific Assembly (`dn_vendor_assembly_spec_t`, instances `100..=199`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnVendorAssemblySpec {
    /// Vendor-specific CIP Assembly (`0x04`) instance ID (`100..=199`).
    pub instance_id: u16,
    /// Assembly direction (`DN_IO_DIR_INPUT = 0` produced by device, `DN_IO_DIR_OUTPUT = 1` consumed by device).
    pub direction: u8,
    /// Exact payload length in bytes (must be `>= 1`).
    pub byte_len: u8,
}

/// Callback applying an `INT` setpoint, override, or valve command.
pub type DnApplyIntOutputsFn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, update: *const DnIntOutputUpdate) -> DnCipStatus>;
/// Callback applying a `REAL` setpoint, override, or valve command.
pub type DnApplyRealOutputsFn = Option<
    unsafe extern "C" fn(ctx: *mut c_void, update: *const DnRealOutputUpdate) -> DnCipStatus,
>;
/// Callback reading an optional standard S-series (`0x30..=0x34`) attribute.
pub type DnReadStandardFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        key: DnStandardKey,
        value: *mut DnStandardValue,
    ) -> DnCipStatus,
>;
/// Callback writing an optional standard S-series (`0x30..=0x34`) attribute.
pub type DnWriteStandardFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        key: DnStandardKey,
        value: *const DnStandardValue,
    ) -> DnCipStatus,
>;
/// Callback querying the current S-Device Supervisor (`0x30/1/11`) state (`DN_SEMI_DEV_STATUS_*`).
pub type DnSupervisorStateFn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, state: *mut u8) -> DnCipStatus>;
/// Callback executing an S-Device Supervisor (`0x30`) service (`DN_SEMI_SUP_SVC_*`).
pub type DnSupervisorCommandFn = Option<
    unsafe extern "C" fn(ctx: *mut c_void, service: u8, test_id: u8, next_state: u8) -> DnCipStatus,
>;
/// Callback notified when I/O open/close transitions the S-Device Supervisor state (`DN_SEMI_DEV_STATUS_*`).
pub type DnSupervisorIoStateFn = Option<unsafe extern "C" fn(ctx: *mut c_void, next_state: u8)>;
/// Callback executing an S-Analog Sensor (`0x31`) `Zero_Adjust` or `Gain_Adjust` calibration command.
pub type DnCalibrateSensorFn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, cmd: *const DnSensorCalibration) -> DnCipStatus>;
/// Callback reading a vendor-specific Assembly (`0x04`, instances `100..=199`) wire image.
pub type DnReadVendorAssemblyFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        instance_id: u16,
        out: *mut u8,
        capacity: usize,
        written: *mut usize,
    ) -> DnCipStatus,
>;
/// Callback writing a vendor-specific Output Assembly (`0x04`, instances `100..=199`) wire image.
pub type DnWriteVendorAssemblyFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        instance_id: u16,
        data: *const u8,
        len: usize,
    ) -> DnCipStatus,
>;

pub(crate) type RawApplyIntOutputsFn =
    unsafe extern "C" fn(ctx: *mut c_void, update: *const DnIntOutputUpdate) -> DnCipStatus;

const VENDOR_SPEC_PLACEHOLDER: VendorAssemblySpec =
    match VendorAssemblySpec::try_new(VendorAssemblySpec::MIN_INSTANCE, IoDirection::Produced, 1) {
        Ok(spec) => spec,
        Err(_) => panic!("placeholder vendor assembly spec must be valid"),
    };

#[derive(Clone, Copy)]
pub(crate) struct VendorAssemblyTable {
    specs: [VendorAssemblySpec; DN_MAX_VENDOR_ASSEMBLIES],
    len: usize,
    read_cb: DnReadVendorAssemblyFn,
    write_cb: DnWriteVendorAssemblyFn,
}

impl Default for VendorAssemblyTable {
    fn default() -> Self {
        Self {
            specs: [VENDOR_SPEC_PLACEHOLDER; DN_MAX_VENDOR_ASSEMBLIES],
            len: 0,
            read_cb: None,
            write_cb: None,
        }
    }
}

impl VendorAssemblyTable {
    /// Validates and copies caller-provided vendor assembly descriptors by value.
    ///
    /// # Safety
    /// When `count > 0` and `specs` is non-null and aligned, `specs` must point to `count`
    /// initialized `DnVendorAssemblySpec` items readable for the duration of this call.
    pub(crate) unsafe fn from_raw(
        specs: *const DnVendorAssemblySpec,
        count: usize,
        read_cb: DnReadVendorAssemblyFn,
        write_cb: DnWriteVendorAssemblyFn,
    ) -> Result<Self, DnStatus> {
        if count > DN_MAX_VENDOR_ASSEMBLIES {
            return Err(DN_INVALID);
        }
        let mut table = Self::default();
        if count == 0 {
            return Ok(table);
        }
        if !valid(specs) || read_cb.is_none() {
            return Err(DN_INVALID);
        }
        // SAFETY: Caller guarantees `specs` points to `count` valid `DnVendorAssemblySpec` items.
        let raw_slice = unsafe { slice::from_raw_parts(specs, count) };
        let mut has_output = false;
        for (idx, item) in raw_slice.iter().enumerate() {
            let direction = match item.direction {
                DN_IO_DIR_INPUT => IoDirection::Produced,
                DN_IO_DIR_OUTPUT => {
                    has_output = true;
                    IoDirection::Consumed
                }
                _ => return Err(DN_INVALID),
            };
            let Ok(spec) = VendorAssemblySpec::try_new(item.instance_id, direction, item.byte_len)
            else {
                return Err(DN_INVALID);
            };
            let prev = table.specs.get(..idx).ok_or(DN_INVALID)?;
            if prev
                .iter()
                .any(|existing| existing.instance() == spec.instance())
            {
                return Err(DN_INVALID);
            }
            let slot = table.specs.get_mut(idx).ok_or(DN_INVALID)?;
            *slot = spec;
        }
        if has_output && write_cb.is_none() {
            return Err(DN_INVALID);
        }
        table.len = count;
        table.read_cb = read_cb;
        table.write_cb = write_cb;
        Ok(table)
    }

    pub(crate) fn as_slice(&self) -> &[VendorAssemblySpec] {
        self.specs.get(..self.len).unwrap_or(&[])
    }
}

pub(crate) fn validate_capabilities<R, W>(
    raw_caps: DnProfileCaps,
    read_real: Option<R>,
    apply_real: Option<W>,
) -> Result<DeviceCapabilities, DnStatus> {
    if raw_caps & !DN_PROFILE_CAP_VALID_MASK != 0 {
        return Err(DN_INVALID);
    }
    let has_real = match (read_real, apply_real) {
        (Some(_), Some(_)) => true,
        (None, None) => false,
        (Some(_), None) | (None, Some(_)) => return Err(DN_INVALID),
    };
    if (raw_caps & DN_PROFILE_CAP_REAL) != 0 && !has_real {
        return Err(DN_INVALID);
    }
    let mut caps = DeviceCapabilities::from_bits_truncate(raw_caps);
    if has_real {
        caps = caps.with_real();
    }
    Ok(caps)
}

pub(crate) fn cip_status_result(code: DnCipStatus) -> Result<(), CipError> {
    if code == 0 {
        Ok(())
    } else {
        Err(CipError::from_code(code).unwrap_or(CipError::VendorSpecificError))
    }
}

pub(crate) fn ensure_finite_flow(raw: &DnFlowRealInputs) -> Result<(), CipError> {
    if raw.flow.is_finite() && raw.setpoint.is_finite() && raw.valve.is_finite() {
        Ok(())
    } else {
        Err(CipError::InvalidAttributeValue)
    }
}

pub(crate) fn decode_flow_int(raw: DnFlowIntInputs) -> Result<IntInputs, CipError> {
    Ok(IntInputs {
        status: ExceptionStatus::from_bits(raw.status),
        flow: raw.flow,
        setpoint: raw.setpoint,
        valve: raw.valve,
        override_mode: ValveOverride::try_from(raw.override_mode)?,
        upstream: None,
    })
}

pub(crate) fn decode_flow_real(raw: DnFlowRealInputs) -> Result<RealInputs, CipError> {
    ensure_finite_flow(&raw)?;
    Ok(RealInputs {
        status: ExceptionStatus::from_bits(raw.status),
        flow: raw.flow,
        setpoint: raw.setpoint,
        valve: raw.valve,
        override_mode: ValveOverride::try_from(raw.override_mode)?,
        upstream: None,
    })
}

/// Shared callback dispatch glue used by both MFC and EMFC FFI backends.
#[derive(Clone, Copy)]
pub(crate) struct CommonHooks {
    pub(crate) ctx: *mut c_void,
    pub(crate) apply_int_outputs: RawApplyIntOutputsFn,
    pub(crate) apply_real_outputs: DnApplyRealOutputsFn,
    pub(crate) read_standard: DnReadStandardFn,
    pub(crate) write_standard: DnWriteStandardFn,
    pub(crate) visit_gas_calibrations: DnVisitGasCalibrationsFn,
    pub(crate) supervisor_state: DnSupervisorStateFn,
    pub(crate) supervisor_command: DnSupervisorCommandFn,
    pub(crate) supervisor_io_state: DnSupervisorIoStateFn,
    pub(crate) calibrate_sensor: DnCalibrateSensorFn,
    pub(crate) vendor_assemblies: VendorAssemblyTable,
}

struct GasVisitor<'a> {
    sink: &'a mut dyn FnMut(GasCalibrationEntry),
}

unsafe extern "C" fn gas_visit_trampoline(
    visit_ctx: *mut c_void,
    entry: *const DnGasCalibrationEntry,
) {
    if visit_ctx.is_null() || !valid(entry) {
        return;
    }
    // SAFETY: `entry` was validated non-null and aligned and points to a readable `DnGasCalibrationEntry`.
    let raw = unsafe { entry.read() };
    // SAFETY: `visit_ctx` points to a stack-local `GasVisitor` for the duration of the synchronous
    // `visit_gas_calibrations` call.
    let visitor = unsafe { &mut *visit_ctx.cast::<GasVisitor<'_>>() };
    (visitor.sink)(GasCalibrationEntry {
        instance: raw.instance_id,
        gas_standard_number: raw.gas_standard_number,
        valid_sensor_instance: raw.valid_sensor_instance,
    });
}

fn supervisor_command_args(cmd: SupervisorCommand) -> Result<(u8, u8, u8), CipError> {
    match cmd {
        SupervisorCommand::Reset => Ok((
            s_service::SUPERVISOR_RESET,
            0,
            SupervisorState::Idle.as_u8(),
        )),
        SupervisorCommand::Start => Ok((
            s_service::SUPERVISOR_START,
            0,
            SupervisorState::Executing.as_u8(),
        )),
        SupervisorCommand::Stop => {
            Ok((s_service::SUPERVISOR_STOP, 0, SupervisorState::Idle.as_u8()))
        }
        SupervisorCommand::Abort => Ok((
            s_service::SUPERVISOR_ABORT,
            0,
            SupervisorState::Abort.as_u8(),
        )),
        SupervisorCommand::Recover => Ok((
            s_service::SUPERVISOR_RECOVER,
            0,
            SupervisorState::Idle.as_u8(),
        )),
        SupervisorCommand::PerformDiagnostics(id) => Ok((
            s_service::SUPERVISOR_PERFORM_DIAGNOSTICS,
            id,
            SupervisorState::SelfTesting.as_u8(),
        )),
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn supervisor_event_state(event: SupervisorEvent) -> Option<u8> {
    match event {
        SupervisorEvent::IoOpened => Some(SupervisorState::Executing.as_u8()),
        SupervisorEvent::IoClosed => Some(SupervisorState::Idle.as_u8()),
        SupervisorEvent::IoDataReceived | _ => None,
    }
}

/// Profile-specific INT/REAL process input reader pair.
pub(crate) trait ProfileInputReaders {
    fn read_int(&self, ctx: *mut c_void) -> Result<IntInputs, CipError>;
    fn read_real(&self, ctx: *mut c_void) -> Result<RealInputs, CipError>;
}

/// Unified `SemiconductorDevice` implementation shared by MFC (`0x1A`) and EMFC (`0x27`) FFI.
pub(crate) struct ProfileBackend<R> {
    pub(crate) readers: R,
    pub(crate) common: CommonHooks,
}

impl<R: ProfileInputReaders> SemiconductorDevice for ProfileBackend<R> {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        self.readers.read_int(self.common.ctx)
    }

    fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
        let raw = DnIntOutputUpdate::from(command);
        // SAFETY: Callback pointer and `self.common.ctx` remain valid until `dn_device_deinit`;
        // `&raw const raw` points to an initialized `DnIntOutputUpdate` for the synchronous call.
        let status = unsafe { (self.common.apply_int_outputs)(self.common.ctx, &raw const raw) };
        cip_status_result(status)
    }

    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        self.readers.read_real(self.common.ctx)
    }

    fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
        let apply = self
            .common
            .apply_real_outputs
            .ok_or(CipError::AttributeNotSupported)?;
        let raw = DnRealOutputUpdate::from(command);
        // SAFETY: Callback pointer and `self.common.ctx` remain valid until `dn_device_deinit`;
        // `&raw const raw` points to an initialized `DnRealOutputUpdate` for the synchronous call.
        let status = unsafe { apply(self.common.ctx, &raw const raw) };
        cip_status_result(status)
    }

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        let read = self
            .common
            .read_standard
            .ok_or(CipError::AttributeNotSupported)?;
        let key = DnStandardKey::try_from(path)?;
        let mut out = DnStandardValue::default();
        // SAFETY: Callback pointer and `self.common.ctx` remain valid until `dn_device_deinit`;
        // `&raw mut out` is a valid, initialized local `DnStandardValue` for the synchronous call.
        let status = unsafe { read(self.common.ctx, key, &raw mut out) };
        cip_status_result(status)?;
        out.decode()
    }

    fn write_standard(&mut self, path: ObjectPath, value: StandardValue) -> Result<(), CipError> {
        let write = self
            .common
            .write_standard
            .ok_or(CipError::AttributeNotSupported)?;
        let key = DnStandardKey::try_from(path)?;
        let raw = DnStandardValue::try_from(value)?;
        // SAFETY: Callback pointer and `self.common.ctx` remain valid until `dn_device_deinit`;
        // `&raw const raw` points to an initialized `DnStandardValue` for the synchronous call.
        let status = unsafe { write(self.common.ctx, key, &raw const raw) };
        cip_status_result(status)
    }

    fn visit_gas_calibrations(
        &self,
        visit: &mut dyn FnMut(GasCalibrationEntry),
    ) -> Result<bool, CipError> {
        let Some(callback) = self.common.visit_gas_calibrations else {
            return Ok(false);
        };
        let mut visitor = GasVisitor { sink: visit };
        let visit_ctx = (&raw mut visitor).cast::<c_void>();
        // SAFETY: `callback` and `self.common.ctx` remain valid until `dn_device_deinit`;
        // `visit_ctx` points to the stack-local `sink` fat pointer for this synchronous call.
        let status = unsafe { callback(self.common.ctx, gas_visit_trampoline, visit_ctx) };
        cip_status_result(status)?;
        Ok(true)
    }

    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        let read = self
            .common
            .supervisor_state
            .ok_or(CipError::ResourceUnavailable)?;
        let mut raw = 0u8;
        // SAFETY: Callback pointer and `self.common.ctx` remain valid until `dn_device_deinit`;
        // `&raw mut raw` is a valid local byte for the duration of the synchronous call.
        let status = unsafe { read(self.common.ctx, &raw mut raw) };
        cip_status_result(status)?;
        SupervisorState::try_from(raw)
    }

    fn supervisor_event(&mut self, event: SupervisorEvent) {
        if let Some(notify) = self.common.supervisor_io_state
            && let Some(next) = supervisor_event_state(event)
        {
            // SAFETY: Callback pointer and `self.common.ctx` remain valid until `dn_device_deinit`.
            unsafe { notify(self.common.ctx, next) };
        }
    }

    fn supervisor_command(&mut self, command: SupervisorCommand) -> Result<(), CipError> {
        let send = self
            .common
            .supervisor_command
            .ok_or(CipError::ServiceNotSupported)?;
        let (service, test_id, next) = supervisor_command_args(command)?;
        // SAFETY: Callback pointer and `self.common.ctx` remain valid until `dn_device_deinit`.
        let status = unsafe { send(self.common.ctx, service, test_id, next) };
        cip_status_result(status)
    }

    fn calibrate_sensor(&mut self, command: SensorCalibrationCommand) -> Result<(), CipError> {
        let cb = self
            .common
            .calibrate_sensor
            .ok_or(CipError::ServiceNotSupported)?;
        let raw = DnSensorCalibration::try_from(command)?;
        // SAFETY: Callback pointer and `self.common.ctx` remain valid until `dn_device_deinit`;
        // `&raw const raw` is a valid initialized `DnSensorCalibration`.
        let status = unsafe { cb(self.common.ctx, &raw const raw) };
        cip_status_result(status)
    }

    fn vendor_assemblies(&self) -> &[VendorAssemblySpec] {
        self.common.vendor_assemblies.as_slice()
    }

    fn read_vendor_assembly(&self, instance: u16, output: &mut [u8]) -> Result<usize, CipError> {
        let read = self
            .common
            .vendor_assemblies
            .read_cb
            .ok_or(CipError::ObjectDoesNotExist)?;
        let mut written = 0usize;
        // SAFETY: Callback pointer and `self.common.ctx` remain valid until `dn_device_deinit`;
        // `output` is a valid mutable slice and `&raw mut written` is a local `usize`.
        let status = unsafe {
            read(
                self.common.ctx,
                instance,
                output.as_mut_ptr(),
                output.len(),
                &raw mut written,
            )
        };
        cip_status_result(status)?;
        if written > output.len() {
            return Err(CipError::ReplyDataTooLarge);
        }
        Ok(written)
    }

    fn write_vendor_assembly(&mut self, instance: u16, data: &[u8]) -> Result<(), CipError> {
        let write = self
            .common
            .vendor_assemblies
            .write_cb
            .ok_or(CipError::ObjectDoesNotExist)?;
        // SAFETY: Callback pointer and `self.common.ctx` remain valid until `dn_device_deinit`;
        // `data` is a valid initialized byte slice of `data.len()` bytes.
        let status = unsafe { write(self.common.ctx, instance, data.as_ptr(), data.len()) };
        cip_status_result(status)
    }
}
