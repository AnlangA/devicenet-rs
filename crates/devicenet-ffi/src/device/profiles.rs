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
    pub status: u8,
    pub override_mode: u8,
    pub flow: i16,
    pub setpoint: i16,
    pub valve: i16,
}

/// Baseline `REAL` flow process inputs (`dn_mfc_real_inputs_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DnFlowRealInputs {
    pub status: u8,
    pub override_mode: u8,
    pub flow: f32,
    pub setpoint: f32,
    pub valve: f32,
}

pub const DN_OUTPUT_SETPOINT: u8 = 1;
pub const DN_OUTPUT_OVERRIDE: u8 = 2;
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
    pub fields: u8,
    pub override_mode: u8,
    pub setpoint: i16,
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
    pub fields: u8,
    pub override_mode: u8,
    pub setpoint: f32,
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
    pub class_id: u16,
    pub instance_id: u16,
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
    pub kind: u8,
    pub len: u8,
    pub number: u16,
    pub signed_val: i32,
    pub unsigned_val: u32,
    pub real_val: f32,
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
    pub instance: u16,
    pub is_output: u8,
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
    pub instance_id: u16,
    pub command: u8,
    pub target_kind: u8,
    pub int_val: i16,
    pub reserved: u16,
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
/// # Safety
/// Storage must hold a live MFC or EMFC device initialized via `dn_mfc_init` or `dn_emfc_init`.
/// When `spec_count > 0`, `specs` must point to `spec_count` initialized `DnVendorAssemblySpec`
/// entries and `ctx` must remain valid until cleared or `dn_device_deinit`.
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
/// # Safety
/// Storage must hold a live MFC or EMFC device initialized via `dn_mfc_init` or `dn_emfc_init`.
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

pub const DN_APP_OK: u8 = 0;
pub const DN_APP_UNAVAILABLE: u8 = 1;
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
