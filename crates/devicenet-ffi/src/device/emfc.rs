//! Enhanced Mass Flow Controller (`0x27`) C11 FFI hooks and initialization.

use super::custom::{DnReadVendorAssemblyFn, DnVendorAssemblySpec, DnWriteVendorAssemblyFn};
use super::profiles::{
    CommonHooks, DnApplyIntOutputsFn, DnApplyRealOutputsFn, DnCalibrateSensorFn, DnFlowIntInputs,
    DnFlowRealInputs, DnProfileCaps, DnReadStandardFn, DnSupervisorCommandFn,
    DnSupervisorIoStateFn, DnSupervisorStateFn, DnVisitGasCalibrationsFn, DnWriteStandardFn,
    ProfileBackend, ProfileInputReaders, VendorAssemblyTable, cip_status_result, decode_flow_int,
    decode_flow_real, validate_capabilities,
};
use super::{
    DnDeviceConfig, DnDeviceHooks, DnDeviceStorage, FfiDictionary, ProfileDictionary, initialize,
    valid,
};
use crate::{DN_INVALID, DnCipStatus, DnStatus};
use cip_semiconductor_objects::{
    DeviceCapabilities, IntInputs, IntUpstream, RealInputs, RealUpstream,
};
use core::ffi::c_void;
use devicenet_core::CipError;

/// Default capability bitmask for a standard EMFC (`0x27`) device
/// (`ACTUATOR | GAS_CALIBRATION | EXTENDED_EXCEPTION = 0x0D`).
pub const DN_PROFILE_CAP_EMFC_DEFAULT: DnProfileCaps = 0x0D;

const _: () = assert!(
    DN_PROFILE_CAP_EMFC_DEFAULT == DeviceCapabilities::emfc().bits(),
    "DN_PROFILE_CAP_EMFC_DEFAULT parity"
);

/// `INT` process inputs for EMFC (`0x27`) devices (`dn_emfc_int_inputs_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnEmfcIntInputs {
    /// Baseline `INT` flow, setpoint, valve, status, and override fields.
    pub base: DnFlowIntInputs,
    /// Upstream pressure sensor reading (`INT`, S-Analog Sensor instance 2).
    pub pressure: i16,
    /// Upstream temperature sensor reading (`INT`, S-Analog Sensor instance 3).
    pub temperature: i16,
}

/// `REAL` process inputs for EMFC (`0x27`) devices (`dn_emfc_real_inputs_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DnEmfcRealInputs {
    /// Baseline `REAL` flow, setpoint, valve, status, and override fields.
    pub base: DnFlowRealInputs,
    /// Upstream pressure sensor reading (`REAL`, S-Analog Sensor instance 2, must be finite).
    pub pressure: f32,
    /// Upstream temperature sensor reading (`REAL`, S-Analog Sensor instance 3, must be finite).
    pub temperature: f32,
}

/// Callback reading an atomic `INT` process input snapshot for an EMFC (`0x27`) device.
pub type DnReadEmfcIntInputsFn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, out: *mut DnEmfcIntInputs) -> DnCipStatus>;
/// Callback reading an atomic `REAL` process input snapshot for an EMFC (`0x27`) device.
pub type DnReadEmfcRealInputsFn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, out: *mut DnEmfcRealInputs) -> DnCipStatus>;

type RawReadEmfcIntInputsFn =
    unsafe extern "C" fn(ctx: *mut c_void, out: *mut DnEmfcIntInputs) -> DnCipStatus;

/// Complete application hook table for EMFC (`0x27`) devices (`dn_emfc_hooks_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnEmfcHooks {
    /// Opaque caller-owned context pointer forwarded unchanged to every profile hook.
    pub ctx: *mut c_void,
    /// Static capability bitmask (`DN_PROFILE_CAP_*`, default [`DN_PROFILE_CAP_EMFC_DEFAULT`]).
    pub capabilities: DnProfileCaps,
    /// Required callback reading current `INT` flow, pressure, and temperature inputs.
    pub read_int_inputs: DnReadEmfcIntInputsFn,
    /// Required callback applying `INT` controller/actuator output updates.
    pub apply_int_outputs: DnApplyIntOutputsFn,
    /// Optional callback reading `REAL` process inputs (must pair with `apply_real_outputs`).
    pub read_real_inputs: DnReadEmfcRealInputsFn,
    /// Optional callback applying `REAL` output updates (must pair with `read_real_inputs`).
    pub apply_real_outputs: DnApplyRealOutputsFn,
    /// Optional callback reading standard S-series (`0x30..=0x34`) attributes.
    pub read_standard: DnReadStandardFn,
    /// Optional callback writing standard S-series (`0x30..=0x34`) attributes.
    pub write_standard: DnWriteStandardFn,
    /// Optional callback enumerating S-Gas Calibration (`0x34`) slots for `0x34/0/0x4B`.
    pub visit_gas_calibrations: DnVisitGasCalibrationsFn,
    /// Optional callback returning the current S-Device Supervisor (`0x30/1/11`) state.
    pub supervisor_state: DnSupervisorStateFn,
    /// Optional callback executing S-Device Supervisor (`0x30`) commands (`DN_SEMI_SUP_SVC_*`).
    pub supervisor_command: DnSupervisorCommandFn,
    /// Optional callback notified when I/O open/close updates S-Device Supervisor state.
    pub supervisor_io_state: DnSupervisorIoStateFn,
    /// Optional callback executing S-Analog Sensor (`0x31`) Zero/Gain calibration services.
    pub calibrate_sensor: DnCalibrateSensorFn,
    /// Optional pointer to `vendor_assembly_count` vendor Assembly (`100..=199`) descriptors.
    pub vendor_assemblies: *const DnVendorAssemblySpec,
    /// Number of entries in `vendor_assemblies` (`0..=DN_MAX_VENDOR_ASSEMBLIES`).
    pub vendor_assembly_count: usize,
    /// Callback reading vendor Assemblies (required when `vendor_assembly_count > 0`).
    pub read_vendor_assembly: DnReadVendorAssemblyFn,
    /// Callback writing vendor Output Assemblies (required when any descriptor is an output).
    pub write_vendor_assembly: DnWriteVendorAssemblyFn,
}

pub(crate) struct EmfcReaders {
    read_int: RawReadEmfcIntInputsFn,
    read_real: DnReadEmfcRealInputsFn,
}

impl ProfileInputReaders for EmfcReaders {
    fn read_int(&self, ctx: *mut c_void) -> Result<IntInputs, CipError> {
        let mut raw = DnEmfcIntInputs::default();
        // SAFETY: Callback pointer and `ctx` remain valid until `dn_device_deinit`;
        // `&raw mut raw` is a valid initialized local struct for the synchronous call.
        let status = unsafe { (self.read_int)(ctx, &raw mut raw) };
        cip_status_result(status)?;
        let mut inputs = decode_flow_int(raw.base)?;
        inputs.upstream = Some(IntUpstream {
            pressure: raw.pressure,
            temperature: raw.temperature,
        });
        Ok(inputs)
    }

    fn read_real(&self, ctx: *mut c_void) -> Result<RealInputs, CipError> {
        let read = self.read_real.ok_or(CipError::AttributeNotSupported)?;
        let mut raw = DnEmfcRealInputs::default();
        // SAFETY: Callback pointer and `ctx` remain valid until `dn_device_deinit`;
        // `&raw mut raw` is a valid initialized local struct for the synchronous call.
        let status = unsafe { read(ctx, &raw mut raw) };
        cip_status_result(status)?;
        if !raw.pressure.is_finite() || !raw.temperature.is_finite() {
            return Err(CipError::InvalidAttributeValue);
        }
        let mut inputs = decode_flow_real(raw.base)?;
        inputs.upstream = Some(RealUpstream {
            pressure: raw.pressure,
            temperature: raw.temperature,
        });
        Ok(inputs)
    }
}

pub(crate) type EmfcBackend = ProfileBackend<EmfcReaders>;

/// Initializes an Enhanced Mass Flow Controller (`0x27`) device in place inside caller storage.
///
/// `device_hooks` is optional (`NULL` omits NV storage and Identity status/reset hooks).
/// `profile_hooks` is required and copied by value (including any `vendor_assemblies` descriptors).
///
/// Returns [`DN_OK`](crate::DN_OK) on success, [`DN_INVALID`] if any required pointer is
/// null/misaligned, `storage_bytes < size_of::<DnDeviceStorage>()`, hook or capability fields are
/// invalid, or `config` fields are out of range, [`DN_BUSY`](crate::DN_BUSY) on reentrant calls,
/// [`DN_STATE`](crate::DN_STATE) if `storage` is already live, or a positive CIP General Status
/// code (`0x01..=0xFF`) if initial NV loading or default Poll binding fails.
///
/// # Safety
///
/// - If non-null and aligned, `storage` must point to zero-initialized caller-owned
///   [`DnDeviceStorage`] of at least `storage_bytes` bytes (or storage released by
///   [`dn_device_deinit`](crate::dn_device_deinit)).
/// - If non-null and aligned, `config` and `profile_hooks` (and optional `device_hooks`) must
///   point to initialized structs disjoint from `storage` for the duration of the call.
/// - When `profile_hooks.vendor_assembly_count > 0`, `profile_hooks.vendor_assemblies` must point
///   to that many initialized [`DnVendorAssemblySpec`] elements readable for the call.
/// - All non-null callback pointers and `ctx` pointers must remain valid until replaced or
///   [`dn_device_deinit`](crate::dn_device_deinit) completes; callbacks run synchronously and must
///   not unwind or `longjmp` across FFI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_emfc_init(
    storage: *mut DnDeviceStorage,
    storage_bytes: usize,
    config: *const DnDeviceConfig,
    device_hooks: *const DnDeviceHooks,
    profile_hooks: *const DnEmfcHooks,
) -> DnStatus {
    if !valid(profile_hooks) {
        return DN_INVALID;
    }
    // SAFETY: `profile_hooks` was validated non-null and aligned and points to initialized `DnEmfcHooks`.
    let hooks = unsafe { profile_hooks.read() };
    let (Some(read_int), Some(apply_int_outputs)) =
        (hooks.read_int_inputs, hooks.apply_int_outputs)
    else {
        return DN_INVALID;
    };
    let caps = match validate_capabilities(
        hooks.capabilities,
        hooks.read_real_inputs,
        hooks.apply_real_outputs,
    ) {
        Ok(caps) => caps,
        Err(status) => return status,
    };
    // SAFETY: Caller guarantees `vendor_assemblies` points to `vendor_assembly_count` valid entries.
    let vendor_assemblies = match unsafe {
        VendorAssemblyTable::from_raw(
            hooks.vendor_assemblies,
            hooks.vendor_assembly_count,
            hooks.read_vendor_assembly,
            hooks.write_vendor_assembly,
        )
    } {
        Ok(table) => table,
        Err(status) => return status,
    };
    let backend = EmfcBackend {
        readers: EmfcReaders {
            read_int,
            read_real: hooks.read_real_inputs,
        },
        common: CommonHooks {
            ctx: hooks.ctx,
            apply_int_outputs,
            apply_real_outputs: hooks.apply_real_outputs,
            read_standard: hooks.read_standard,
            write_standard: hooks.write_standard,
            visit_gas_calibrations: hooks.visit_gas_calibrations,
            supervisor_state: hooks.supervisor_state,
            supervisor_command: hooks.supervisor_command,
            supervisor_io_state: hooks.supervisor_io_state,
            calibrate_sensor: hooks.calibrate_sensor,
            vendor_assemblies,
        },
    };
    let dictionary = FfiDictionary::new(ProfileDictionary::Emfc(
        devicenet_emfc::Emfc::with_capabilities(backend, caps),
    ));
    // SAFETY: Caller upholds the `dn_emfc_init` storage, config, and optional device_hooks contract.
    unsafe {
        initialize(
            storage,
            storage_bytes,
            config,
            devicenet_emfc::DEVICE_TYPE,
            device_hooks,
            dictionary,
        )
    }
}
