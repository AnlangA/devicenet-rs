use super::{DnDeviceStorage, ProfileDictionary, run, valid};
use crate::{DN_INVALID, DN_OK, DN_STATE};
use cip_semiconductor_objects::{SensorCalibrationCommand, SensorCalibrationValue};
use core::{ffi::c_void, ptr, slice};
use devicenet_core::{CipError, ObjectPath, ResetKind};

#[cfg(all(not(feature = "mfc"), feature = "emfc"))]
use devicenet_emfc as shared;
#[cfg(feature = "mfc")]
use devicenet_mfc as shared;

pub(crate) use shared::{
    ExceptionDetail, OutputUpdate, RealOutputUpdate, ShortText, StandardValue, SupervisorCommand,
    SupervisorEvent, SupervisorState, VendorAssemblySpec,
};

/// Baseline `INT` flow process inputs (`dn_mfc_int_inputs_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DnFlowIntInputs {
    /// Device exception status byte (`S-Device Supervisor` attribute 12).
    pub status: u8,
    /// Active valve override mode (`0` normal, `1` closed/zero, `2` open/max, `3` hold, `4` safe).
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
#[derive(Clone, Copy, Debug, Default)]
pub struct DnFlowRealInputs {
    /// Device exception status byte (`S-Device Supervisor` attribute 12).
    pub status: u8,
    /// Active valve override mode (`0` normal, `1` closed/zero, `2` open/max, `3` hold, `4` safe).
    pub override_mode: u8,
    /// Measured mass flow reading (`REAL`).
    pub flow: f32,
    /// Active flow setpoint (`REAL`).
    pub setpoint: f32,
    /// Valve position / drive reading (`REAL`).
    pub valve: f32,
}

/// Output update bitmask flag indicating that `setpoint` is present (`1`).
pub const DN_OUTPUT_SETPOINT: u8 = 1;
/// Output update bitmask flag indicating that `override_mode` is present (`2`).
pub const DN_OUTPUT_OVERRIDE: u8 = 2;
/// Output update bitmask flag indicating that `valve` is present (`4`).
pub const DN_OUTPUT_VALVE: u8 = 4;

const DN_STANDARD_UNSET: u8 = 0;
const DN_STANDARD_BOOL: u8 = 1;
const DN_STANDARD_USINT: u8 = 2;
const DN_STANDARD_UINT: u8 = 3;
const DN_STANDARD_TEXT: u8 = 4;
const DN_STANDARD_EXCEPTION_DETAIL: u8 = 5;
const DN_STANDARD_UDINT: u8 = 6;
const DN_STANDARD_INT: u8 = 7;
const DN_STANDARD_DINT: u8 = 8;
const DN_STANDARD_REAL: u8 = 9;
const DN_STANDARD_BYTES: u8 = 10;
const EXCEPTION_DETAIL_WIRE_LEN: usize = 5;

const DN_CAL_ZERO_ADJUST: u8 = 0;
const DN_CAL_GAIN_ADJUST: u8 = 1;
const DN_CAL_TARGET_NONE: u8 = 0;
const DN_CAL_TARGET_INT: u8 = 1;
const DN_CAL_TARGET_REAL: u8 = 2;

/// Partial `INT` controller/actuator output update (`dn_int_output_update_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DnIntOutputUpdate {
    /// Bitmask of valid fields (`DN_OUTPUT_SETPOINT | DN_OUTPUT_OVERRIDE | DN_OUTPUT_VALVE`).
    pub fields: u8,
    /// Requested valve override mode when `DN_OUTPUT_OVERRIDE` is set in `fields`.
    pub override_mode: u8,
    /// Requested `INT` flow setpoint when `DN_OUTPUT_SETPOINT` is set in `fields`.
    pub setpoint: i16,
    /// Requested `INT` valve actuator value when `DN_OUTPUT_VALVE` is set in `fields`.
    pub valve: i16,
}

impl From<OutputUpdate> for DnIntOutputUpdate {
    fn from(update: OutputUpdate) -> Self {
        let mut fields = 0u8;
        let mut out = Self::default();
        if let Some(sp) = update.setpoint {
            fields |= DN_OUTPUT_SETPOINT;
            out.setpoint = sp;
        }
        if let Some(mode) = update.override_mode {
            fields |= DN_OUTPUT_OVERRIDE;
            out.override_mode = mode as u8;
        }
        if let Some(v) = update.valve {
            fields |= DN_OUTPUT_VALVE;
            out.valve = v;
        }
        out.fields = fields;
        out
    }
}

/// Partial `REAL` controller/actuator output update (`dn_real_output_update_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DnRealOutputUpdate {
    /// Bitmask of valid fields (`DN_OUTPUT_SETPOINT | DN_OUTPUT_OVERRIDE | DN_OUTPUT_VALVE`).
    pub fields: u8,
    /// Requested valve override mode when `DN_OUTPUT_OVERRIDE` is set in `fields`.
    pub override_mode: u8,
    /// Requested `REAL` flow setpoint when `DN_OUTPUT_SETPOINT` is set in `fields`.
    pub setpoint: f32,
    /// Requested `REAL` valve actuator value when `DN_OUTPUT_VALVE` is set in `fields`.
    pub valve: f32,
}

impl From<RealOutputUpdate> for DnRealOutputUpdate {
    fn from(update: RealOutputUpdate) -> Self {
        let mut fields = 0u8;
        let mut out = Self::default();
        if let Some(sp) = update.setpoint {
            fields |= DN_OUTPUT_SETPOINT;
            out.setpoint = sp;
        }
        if let Some(mode) = update.override_mode {
            fields |= DN_OUTPUT_OVERRIDE;
            out.override_mode = mode as u8;
        }
        if let Some(v) = update.valve {
            fields |= DN_OUTPUT_VALVE;
            out.valve = v;
        }
        out.fields = fields;
        out
    }
}

/// CIP path key for standard S-series attribute callbacks (`dn_standard_key_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnStandardKey {
    /// Target CIP Object Class ID (`0x30..=0x34`).
    pub class_id: u16,
    /// Target CIP Instance ID (`0` for class attributes or `>= 1` for instance attributes).
    pub instance_id: u16,
    /// Target CIP Attribute ID or class service selector (e.g. `0x4B` for `0x34/0` gas list).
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

/// Tagged CIP S-series attribute value (`dn_standard_value_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnStandardValue {
    /// Value variant discriminator (`DN_STANDARD_*` tag from `devicenet_profiles.h`).
    pub kind: u8,
    /// Valid byte length in `bytes` for `TEXT`, `EXCEPTION_DETAIL` (`5`), or `BYTES` values.
    pub len: u8,
    /// Unsigned 16-bit payload used for `BOOL` (`0`/`1`), `USINT` (`0..=255`), and `UINT`.
    pub number: u16,
    /// Signed 32-bit payload used for `INT` and `DINT`.
    pub signed_val: i32,
    /// Unsigned 32-bit payload used for `UDINT`.
    pub unsigned_val: u32,
    /// Finite IEEE-754 single-precision float payload used for `REAL`.
    pub real_val: f32,
    /// Byte storage for `TEXT` (`SHORT_STRING`), `EXCEPTION_DETAIL`, and raw `BYTES` payloads.
    pub bytes: [u8; 64],
}

impl Default for DnStandardValue {
    fn default() -> Self {
        Self {
            kind: DN_STANDARD_UNSET,
            len: 0,
            number: 0,
            signed_val: 0,
            unsigned_val: 0,
            real_val: 0.0,
            bytes: [0; 64],
        }
    }
}

impl DnStandardValue {
    pub(crate) fn decode(&self) -> Result<StandardValue, CipError> {
        match self.kind {
            DN_STANDARD_BOOL if self.number <= 1 => Ok(StandardValue::Bool(self.number != 0)),
            DN_STANDARD_USINT => Ok(StandardValue::Usint(
                u8::try_from(self.number).map_err(|_| CipError::InvalidAttributeValue)?,
            )),
            DN_STANDARD_UINT => Ok(StandardValue::Uint(self.number)),
            DN_STANDARD_TEXT => {
                let slice = self
                    .bytes
                    .get(..usize::from(self.len))
                    .ok_or(CipError::InvalidAttributeValue)?;
                let text =
                    core::str::from_utf8(slice).map_err(|_| CipError::InvalidAttributeValue)?;
                Ok(StandardValue::ShortString(ShortText::new(text)?))
            }
            DN_STANDARD_EXCEPTION_DETAIL => {
                if usize::from(self.len) != EXCEPTION_DETAIL_WIRE_LEN {
                    return Err(CipError::InvalidAttributeValue);
                }
                Ok(StandardValue::ExceptionDetail(ExceptionDetail {
                    common: [self.bytes[0], self.bytes[1]],
                    device: [self.bytes[2], self.bytes[3]],
                    manufacturer: self.bytes[4],
                }))
            }
            DN_STANDARD_UDINT => Ok(StandardValue::Udint(self.unsigned_val)),
            DN_STANDARD_INT => Ok(StandardValue::Int(
                i16::try_from(self.signed_val).map_err(|_| CipError::InvalidAttributeValue)?,
            )),
            DN_STANDARD_DINT => Ok(StandardValue::Dint(self.signed_val)),
            DN_STANDARD_REAL => {
                if !self.real_val.is_finite() {
                    return Err(CipError::InvalidAttributeValue);
                }
                Ok(StandardValue::Real(self.real_val))
            }
            DN_STANDARD_BYTES => {
                let slice = self
                    .bytes
                    .get(..usize::from(self.len))
                    .ok_or(CipError::InvalidAttributeValue)?;
                StandardValue::bytes(slice)
            }
            _ => Err(CipError::InvalidAttributeValue),
        }
    }
}

impl From<StandardValue> for DnStandardValue {
    fn from(value: StandardValue) -> Self {
        let mut out = Self::default();
        match value {
            StandardValue::Bool(v) => {
                out.kind = DN_STANDARD_BOOL;
                out.number = u16::from(v);
            }
            StandardValue::Usint(v) => {
                out.kind = DN_STANDARD_USINT;
                out.number = u16::from(v);
            }
            StandardValue::Uint(v) => {
                out.kind = DN_STANDARD_UINT;
                out.number = v;
            }
            StandardValue::ShortString(text) => {
                out.kind = DN_STANDARD_TEXT;
                let b = text.as_bytes();
                out.len = b.len() as u8;
                out.bytes[..b.len()].copy_from_slice(b);
            }
            StandardValue::ExceptionDetail(detail) => {
                out.kind = DN_STANDARD_EXCEPTION_DETAIL;
                out.len = EXCEPTION_DETAIL_WIRE_LEN as u8;
                out.bytes[..EXCEPTION_DETAIL_WIRE_LEN].copy_from_slice(&[
                    detail.common[0],
                    detail.common[1],
                    detail.device[0],
                    detail.device[1],
                    detail.manufacturer,
                ]);
            }
            StandardValue::Udint(v) => {
                out.kind = DN_STANDARD_UDINT;
                out.unsigned_val = v;
            }
            StandardValue::Int(v) => {
                out.kind = DN_STANDARD_INT;
                out.signed_val = i32::from(v);
            }
            StandardValue::Dint(v) => {
                out.kind = DN_STANDARD_DINT;
                out.signed_val = v;
            }
            StandardValue::Real(v) => {
                out.kind = DN_STANDARD_REAL;
                out.real_val = v;
            }
            StandardValue::Bytes(bytes) => {
                out.kind = DN_STANDARD_BYTES;
                let slice = bytes.as_slice();
                out.len = slice.len() as u8;
                out.bytes[..slice.len()].copy_from_slice(slice);
            }
            _ => {}
        }
        out
    }
}

pub(crate) type ApplyIntOutputsFn =
    unsafe extern "C" fn(*mut c_void, *const DnIntOutputUpdate) -> u8;
pub(crate) type ApplyRealOutputsFn =
    unsafe extern "C" fn(*mut c_void, *const DnRealOutputUpdate) -> u8;
pub(crate) type ReadStandardFn =
    unsafe extern "C" fn(*mut c_void, DnStandardKey, *mut DnStandardValue) -> u8;
pub(crate) type WriteStandardFn =
    unsafe extern "C" fn(*mut c_void, DnStandardKey, *const DnStandardValue) -> u8;
pub(crate) type SupervisorStateFn = unsafe extern "C" fn(*mut c_void, *mut u8) -> u8;
pub(crate) type SupervisorCommandFn = unsafe extern "C" fn(*mut c_void, u8, u8, u8) -> u8;
pub(crate) type SupervisorIoStateFn = unsafe extern "C" fn(*mut c_void, u8);
pub(crate) type IdentityStatusFn = unsafe extern "C" fn(*mut c_void) -> u16;
pub(crate) type ResetApplicationFn = unsafe extern "C" fn(*mut c_void, u8);
pub(crate) type CalibrateSensorFn =
    unsafe extern "C" fn(*mut c_void, *const DnSensorCalibration) -> u8;
pub(crate) type ReadVendorAssemblyFn =
    unsafe extern "C" fn(*mut c_void, u16, *mut u8, usize, *mut usize) -> u8;
pub(crate) type WriteVendorAssemblyFn =
    unsafe extern "C" fn(*mut c_void, u16, *const u8, usize) -> u8;

/// Maximum number of vendor-specific Assembly (`100..=199`) entries per device (`DN_MAX_VENDOR_ASSEMBLIES`).
pub const DN_MAX_VENDOR_ASSEMBLIES: usize = 8;
const VENDOR_ASSEMBLY_MIN_INSTANCE: u16 = 100;
const VENDOR_ASSEMBLY_MAX_INSTANCE: u16 = 199;

/// C ABI descriptor for one vendor-specific Assembly (`dn_vendor_assembly_spec_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DnVendorAssemblySpec {
    /// Vendor-specific CIP Assembly (`0x04`) instance ID (`100..=199`).
    pub instance: u16,
    /// Assembly direction (`0` = input produced by device, `1` = output consumed by device).
    pub is_output: u8,
    /// Exact payload length in bytes (must be `>= 1`).
    pub byte_len: u8,
}

#[derive(Clone, Copy)]
pub(crate) struct VendorAssemblyTable {
    specs: [VendorAssemblySpec; DN_MAX_VENDOR_ASSEMBLIES],
    len: usize,
    read_cb: Option<ReadVendorAssemblyFn>,
    write_cb: Option<WriteVendorAssemblyFn>,
    ctx: *mut c_void,
}

impl Default for VendorAssemblyTable {
    fn default() -> Self {
        Self {
            specs: [VendorAssemblySpec {
                instance: 0,
                is_output: false,
                byte_len: 0,
            }; DN_MAX_VENDOR_ASSEMBLIES],
            len: 0,
            read_cb: None,
            write_cb: None,
            ctx: ptr::null_mut(),
        }
    }
}

/// S-Analog Sensor calibration service arguments (`dn_sensor_calibration_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnSensorCalibration {
    /// Target S-Analog Sensor (`0x31`) instance ID.
    pub instance_id: u16,
    /// Calibration command (`0` = `Zero_Adjust` `0x4B`, `1` = `Gain_Adjust` `0x4C`).
    pub command: u8,
    /// Target value encoding (`0` = none, `1` = `INT` in `int_val`, `2` = `REAL` in `real_val`).
    pub target_kind: u8,
    /// `INT` calibration target when `target_kind` is `1`; `0` otherwise.
    pub int_val: i16,
    /// Explicit padding bytes for C ABI alignment (always `0`).
    pub reserved: u16,
    /// `REAL` calibration target when `target_kind` is `2`; `0.0` otherwise.
    pub real_val: f32,
}

impl From<SensorCalibrationCommand> for DnSensorCalibration {
    fn from(command: SensorCalibrationCommand) -> Self {
        let (instance_id, op, target) = match command {
            SensorCalibrationCommand::ZeroAdjust { instance, target } => {
                (instance, DN_CAL_ZERO_ADJUST, target)
            }
            SensorCalibrationCommand::GainAdjust { instance, target } => {
                (instance, DN_CAL_GAIN_ADJUST, Some(target))
            }
            _ => (0, DN_CAL_ZERO_ADJUST, None),
        };
        match target {
            Some(SensorCalibrationValue::Int(val)) => Self {
                instance_id,
                command: op,
                target_kind: DN_CAL_TARGET_INT,
                int_val: val,
                reserved: 0,
                real_val: 0.0,
            },
            Some(SensorCalibrationValue::Real(val)) => Self {
                instance_id,
                command: op,
                target_kind: DN_CAL_TARGET_REAL,
                int_val: 0,
                reserved: 0,
                real_val: val,
            },
            None | Some(_) => Self {
                instance_id,
                command: op,
                target_kind: DN_CAL_TARGET_NONE,
                int_val: 0,
                reserved: 0,
                real_val: 0.0,
            },
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CalibrationHook {
    pub(crate) cb: Option<CalibrateSensorFn>,
    pub(crate) ctx: *mut c_void,
}

impl Default for CalibrationHook {
    fn default() -> Self {
        Self {
            cb: None,
            ctx: ptr::null_mut(),
        }
    }
}

/// Shared callback dispatch glue used by both MFC and EMFC FFI backends.
#[derive(Clone, Copy)]
pub(crate) struct CommonCallbacks {
    pub(crate) ctx: *mut c_void,
    pub(crate) apply_int_outputs: ApplyIntOutputsFn,
    pub(crate) apply_real_outputs: Option<ApplyRealOutputsFn>,
    pub(crate) read_standard: Option<ReadStandardFn>,
    pub(crate) write_standard: Option<WriteStandardFn>,
    pub(crate) supervisor_state: Option<SupervisorStateFn>,
    pub(crate) supervisor_command: Option<SupervisorCommandFn>,
    pub(crate) supervisor_io_state: Option<SupervisorIoStateFn>,
    pub(crate) identity_status: Option<IdentityStatusFn>,
    pub(crate) reset_application: Option<ResetApplicationFn>,
    pub(crate) calibration: CalibrationHook,
    pub(crate) vendor_assemblies: VendorAssemblyTable,
}

impl CommonCallbacks {
    pub(crate) fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
        let raw = DnIntOutputUpdate::from(update);
        // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`; `&raw`
        // points to an initialized `DnIntOutputUpdate` for the duration of the synchronous call.
        application_result(unsafe { (self.apply_int_outputs)(self.ctx, &raw) })
    }

    pub(crate) fn apply_real_outputs(&mut self, update: RealOutputUpdate) -> Result<(), CipError> {
        let apply = self
            .apply_real_outputs
            .ok_or(CipError::AttributeNotSupported)?;
        let raw = DnRealOutputUpdate::from(update);
        // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`; `&raw`
        // points to an initialized `DnRealOutputUpdate` for the duration of the synchronous call.
        application_result(unsafe { apply(self.ctx, &raw) })
    }

    pub(crate) fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        let read = self.read_standard.ok_or(CipError::AttributeNotSupported)?;
        let mut out = DnStandardValue::default();
        // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`; `&mut out`
        // is a valid, initialized local `DnStandardValue` for the duration of the synchronous call.
        application_result(unsafe { read(self.ctx, path.try_into()?, &mut out) })?;
        out.decode()
    }

    pub(crate) fn write_standard(
        &mut self,
        path: ObjectPath,
        value: StandardValue,
    ) -> Result<(), CipError> {
        let write = self.write_standard.ok_or(CipError::AttributeNotSupported)?;
        let raw = DnStandardValue::from(value);
        // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`; `&raw`
        // points to an initialized `DnStandardValue` for the duration of the synchronous call.
        application_result(unsafe { write(self.ctx, DnStandardKey::try_from(path)?, &raw) })
    }

    pub(crate) fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        let read = self.supervisor_state.ok_or(CipError::ResourceUnavailable)?;
        let mut raw = 0u8;
        // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`; `&mut raw`
        // is a valid local byte for the duration of the synchronous call.
        application_result(unsafe { read(self.ctx, &mut raw) })?;
        SupervisorState::from_raw(raw)
    }

    pub(crate) fn supervisor_event(&mut self, event: SupervisorEvent) -> Result<(), CipError> {
        if let Some(notify) = self.supervisor_io_state
            && let Some(next) = supervisor_event_state(event)
        {
            // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`.
            unsafe { notify(self.ctx, next) };
        }
        Ok(())
    }

    pub(crate) fn supervisor_command(
        &mut self,
        command: SupervisorCommand,
    ) -> Result<(), CipError> {
        let send = self
            .supervisor_command
            .ok_or(CipError::ServiceNotSupported)?;
        let (op, test_id, next) = supervisor_command_args(command);
        // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`.
        application_result(unsafe { send(self.ctx, op, test_id, next) })
    }

    pub(crate) fn calibrate_sensor(
        &mut self,
        command: SensorCalibrationCommand,
    ) -> Result<(), CipError> {
        let Some(cb) = self.calibration.cb else {
            return Ok(());
        };
        let raw = DnSensorCalibration::from(command);
        // SAFETY: Callback pointer and `self.calibration.ctx` remain valid until replaced or
        // `dn_device_deinit`; `&raw` is a valid initialized `DnSensorCalibration`.
        application_result(unsafe { cb(self.calibration.ctx, &raw) })
    }

    pub(crate) fn reset_application(&mut self, kind: ResetKind) {
        if let Some(reset) = self.reset_application {
            // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`.
            unsafe { reset(self.ctx, kind.as_u8()) };
        }
    }

    pub(crate) fn extra_identity_status(&self) -> u16 {
        self.identity_status.map_or(0, |read| {
            // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`.
            unsafe { read(self.ctx) }
        })
    }

    pub(crate) fn set_calibration_hook(&mut self, hook: CalibrationHook) {
        self.calibration = hook;
    }

    pub(crate) fn vendor_assemblies(&self) -> &[VendorAssemblySpec] {
        &self.vendor_assemblies.specs[..self.vendor_assemblies.len]
    }

    pub(crate) fn read_vendor_assembly(
        &self,
        instance: u16,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let read = self
            .vendor_assemblies
            .read_cb
            .ok_or(CipError::ObjectDoesNotExist)?;
        let mut written = 0usize;
        // SAFETY: Callback pointer and `ctx` remain valid until replaced or `dn_device_deinit`;
        // `output` is a valid mutable slice and `&mut written` is a local `usize`.
        application_result(unsafe {
            read(
                self.vendor_assemblies.ctx,
                instance,
                output.as_mut_ptr(),
                output.len(),
                &mut written,
            )
        })?;
        if written > output.len() {
            return Err(CipError::ReplyDataTooLarge);
        }
        Ok(written)
    }

    pub(crate) fn write_vendor_assembly(
        &mut self,
        instance: u16,
        data: &[u8],
    ) -> Result<(), CipError> {
        let write = self
            .vendor_assemblies
            .write_cb
            .ok_or(CipError::ObjectDoesNotExist)?;
        // SAFETY: Callback pointer and `ctx` remain valid until replaced or `dn_device_deinit`;
        // `data` is a valid initialized byte slice of `data.len()` bytes.
        application_result(unsafe {
            write(
                self.vendor_assemblies.ctx,
                instance,
                data.as_ptr(),
                data.len(),
            )
        })
    }

    pub(crate) fn set_vendor_assemblies(&mut self, table: VendorAssemblyTable) {
        self.vendor_assemblies = table;
    }
}

/// Registers or clears vendor-specific Assembly (`0x04`, instances `100..=199`) callbacks.
///
/// Pass `spec_count = 0` to clear all registered vendor assemblies. Returns [`DN_OK`] on success,
/// [`DN_INVALID`] if `storage` is null/misaligned, `spec_count > 8` (`DN_MAX_VENDOR_ASSEMBLIES`),
/// or (when `spec_count > 0`) `specs` is null/misaligned, `read_cb` is `None`, any instance is
/// outside `100..=199` or duplicated, any `is_output > 1`, any `byte_len == 0`, or an output
/// assembly is declared without `write_cb`, [`DN_STATE`] if `storage` is inactive or holds a
/// generic (non-MFC/EMFC) device, or [`DN_BUSY`](crate::DN_BUSY) on reentrant calls.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract initialized via `dn_mfc_init` or `dn_emfc_init`.
/// - When `spec_count > 0` and `specs` is non-null and aligned, `specs` must point to
///   `spec_count` initialized, readable [`DnVendorAssemblySpec`] elements disjoint from `storage`
///   for the duration of the call (entries are copied by value).
/// - When `spec_count > 0`, `read_cb`, optional `write_cb`, and `ctx` must remain valid until
///   replaced, cleared (`spec_count == 0`), or [`dn_device_deinit`](crate::dn_device_deinit)
///   completes.
/// - Callbacks execute synchronously during CIP/I/O dispatch, must not unwind or `longjmp` across
///   FFI, must not write past the supplied capacity or report `*out_len > cap`, and any reentrant
///   call on `storage` returns [`DN_BUSY`](crate::DN_BUSY).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_vendor_assemblies(
    storage: *mut DnDeviceStorage,
    specs: *const DnVendorAssemblySpec,
    spec_count: usize,
    read_cb: Option<ReadVendorAssemblyFn>,
    write_cb: Option<WriteVendorAssemblyFn>,
    ctx: *mut c_void,
) -> i32 {
    if spec_count > DN_MAX_VENDOR_ASSEMBLIES {
        return DN_INVALID;
    }

    let mut table = VendorAssemblyTable::default();
    if spec_count > 0 {
        if !valid(specs) || read_cb.is_none() {
            return DN_INVALID;
        }
        // SAFETY: Caller guarantees `specs` points to `spec_count` valid `DnVendorAssemblySpec` items.
        let slice = unsafe { slice::from_raw_parts(specs, spec_count) };
        let mut has_output = false;
        for (idx, item) in slice.iter().enumerate() {
            if !(VENDOR_ASSEMBLY_MIN_INSTANCE..=VENDOR_ASSEMBLY_MAX_INSTANCE)
                .contains(&item.instance)
                || item.is_output > 1
                || item.byte_len < 1
                || table.specs[..idx]
                    .iter()
                    .any(|prev| prev.instance == item.instance)
            {
                return DN_INVALID;
            }
            let is_output = item.is_output != 0;
            has_output |= is_output;
            table.specs[idx] = VendorAssemblySpec {
                instance: item.instance,
                is_output,
                byte_len: item.byte_len,
            };
        }
        if has_output && write_cb.is_none() {
            return DN_INVALID;
        }
        table.len = spec_count;
        table.read_cb = read_cb;
        table.write_cb = write_cb;
        table.ctx = ctx;
    }

    // SAFETY: Caller upholds the live, serialized `storage` contract and keeps `ctx` valid while bound.
    unsafe {
        run(storage, |device| match &mut device.dictionary_mut().inner {
            #[cfg(feature = "mfc")]
            ProfileDictionary::Mfc(profile) => {
                profile.app_mut().set_vendor_assemblies(table);
                DN_OK
            }
            #[cfg(feature = "emfc")]
            ProfileDictionary::Emfc(profile) => {
                profile.app_mut().set_vendor_assemblies(table);
                DN_OK
            }
            ProfileDictionary::Generic => DN_STATE,
        })
    }
}

/// Registers or clears the optional S-Analog Sensor (`0x31`) Zero/Gain calibration callback.
///
/// Pass `cb = None` to clear the callback (calibration services then succeed as a no-op). Returns
/// [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, [`DN_STATE`] if `storage`
/// is inactive or holds a generic (non-MFC/EMFC) device, or [`DN_BUSY`](crate::DN_BUSY) on
/// reentrant calls.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract initialized via `dn_mfc_init` or `dn_emfc_init`.
/// - When `cb` is `Some`, the callback pointer and `ctx` must remain valid until replaced,
///   cleared (`cb = None`), or [`dn_device_deinit`](crate::dn_device_deinit) completes.
/// - The callback executes synchronously during `0x31` `Zero_Adjust`/`Gain_Adjust` dispatch, must
///   not unwind or `longjmp` across FFI, and any reentrant call on `storage` returns
///   [`DN_BUSY`](crate::DN_BUSY).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_sensor_calibration_callback(
    storage: *mut DnDeviceStorage,
    cb: Option<CalibrateSensorFn>,
    ctx: *mut c_void,
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract and keeps `ctx` valid while bound.
    unsafe {
        run(storage, |device| {
            let hook = CalibrationHook {
                cb,
                ctx: if cb.is_some() { ctx } else { ptr::null_mut() },
            };
            match &mut device.dictionary_mut().inner {
                #[cfg(feature = "mfc")]
                ProfileDictionary::Mfc(profile) => {
                    profile.app_mut().set_calibration_hook(hook);
                    DN_OK
                }
                #[cfg(feature = "emfc")]
                ProfileDictionary::Emfc(profile) => {
                    profile.app_mut().set_calibration_hook(hook);
                    DN_OK
                }
                ProfileDictionary::Generic => DN_STATE,
            }
        })
    }
}

/// Application callback return code indicating success (`0`).
pub const DN_APP_OK: u8 = 0;
/// Application callback return code mapped to CIP `ResourceUnavailable` (`1`).
pub const DN_APP_UNAVAILABLE: u8 = 1;
/// Application callback return code mapped to CIP `InvalidAttributeValue` (`2`).
pub const DN_APP_INVALID_VALUE: u8 = 2;
const DN_APP_CIP_STATUS_FLAG: u8 = 0x80;
const DN_APP_CIP_STATUS_MASK: u8 = 0x7f;

pub(crate) fn application_result(code: u8) -> Result<(), CipError> {
    match code {
        DN_APP_OK => Ok(()),
        DN_APP_UNAVAILABLE => Err(CipError::ResourceUnavailable),
        DN_APP_INVALID_VALUE => Err(CipError::InvalidAttributeValue),
        c if c & DN_APP_CIP_STATUS_FLAG != 0 => {
            Err(CipError::from_code(c & DN_APP_CIP_STATUS_MASK)
                .unwrap_or(CipError::ResourceUnavailable))
        }
        _ => Err(CipError::ResourceUnavailable),
    }
}

pub(crate) const DN_SUP_CMD_RESET: u8 = 0;
pub(crate) const DN_SUP_CMD_START: u8 = 1;
pub(crate) const DN_SUP_CMD_STOP: u8 = 2;
pub(crate) const DN_SUP_CMD_ABORT: u8 = 3;
pub(crate) const DN_SUP_CMD_RECOVER: u8 = 4;
pub(crate) const DN_SUP_CMD_DIAGNOSTICS: u8 = 5;

pub(crate) fn supervisor_command_args(cmd: SupervisorCommand) -> (u8, u8, u8) {
    match cmd {
        SupervisorCommand::Start => (DN_SUP_CMD_START, 0, SupervisorState::Executing as u8),
        SupervisorCommand::Stop => (DN_SUP_CMD_STOP, 0, SupervisorState::Idle as u8),
        SupervisorCommand::Abort => (DN_SUP_CMD_ABORT, 0, SupervisorState::Abort as u8),
        SupervisorCommand::Recover => (DN_SUP_CMD_RECOVER, 0, SupervisorState::Idle as u8),
        SupervisorCommand::PerformDiagnostics(id) => (
            DN_SUP_CMD_DIAGNOSTICS,
            id,
            SupervisorState::SelfTesting as u8,
        ),
        SupervisorCommand::Reset | _ => (DN_SUP_CMD_RESET, 0, SupervisorState::Idle as u8),
    }
}

pub(crate) fn supervisor_event_state(event: SupervisorEvent) -> Option<u8> {
    match event {
        SupervisorEvent::IoOpened => Some(SupervisorState::Executing as u8),
        SupervisorEvent::IoClosed => Some(SupervisorState::Idle as u8),
        SupervisorEvent::IoDataReceived | _ => None,
    }
}
