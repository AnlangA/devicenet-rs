//! Mass Flow Controller (`0x1A`) C11 FFI hooks and initialization.

use super::profiles::{
    DnApplyIntOutputsFn, DnApplyRealOutputsFn, DnCalibrateSensorFn, DnFlowIntInputs,
    DnFlowRealInputs, DnProfileCaps, DnReadStandardFn, DnSupervisorCommandFn,
    DnSupervisorIoStateFn, DnSupervisorStateFn, DnVisitGasCalibrationsFn, DnWriteStandardFn,
    ProfileBackend,
};
use super::{DnDeviceConfig, DnDeviceHooks, DnDeviceStorage, ProfileDictionary, initialize, valid};
use crate::{DN_INVALID, DnCipStatus, DnStatus};
use cip_semiconductor_objects::DeviceCapabilities;
use core::ffi::c_void;
use core::ptr;

/// Default controller capabilities for MFC (`0x1A`) devices (`ACTUATOR | REAL = 0x03`).
/// CIP Vol. 1 Ed. 3.37 Table 6-29.1 requires the actuator for a controller.
/// A reduced capability mask remains available for nonstandard configurations.
pub const DN_PROFILE_CAP_MFC_DEFAULT: DnProfileCaps = 0x03;

const _: () = assert!(
    DN_PROFILE_CAP_MFC_DEFAULT == DeviceCapabilities::mfc().bits(),
    "DN_PROFILE_CAP_MFC_DEFAULT parity"
);

/// `INT` process inputs for MFC (`0x1A`) devices (`dn_mfc_int_inputs_t`).
pub type DnMfcIntInputs = DnFlowIntInputs;
/// `REAL` process inputs for MFC (`0x1A`) devices (`dn_mfc_real_inputs_t`).
pub type DnMfcRealInputs = DnFlowRealInputs;

/// Callback reading an atomic `INT` process input snapshot for an MFC (`0x1A`) device.
pub type DnReadMfcIntInputsFn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, out: *mut DnMfcIntInputs) -> DnCipStatus>;
/// Callback reading an atomic `REAL` process input snapshot for an MFC (`0x1A`) device.
pub type DnReadMfcRealInputsFn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, out: *mut DnMfcRealInputs) -> DnCipStatus>;

/// Complete application hook table for MFC (`0x1A`) devices (`dn_mfc_hooks_t`).
///
/// Register optional vendor Assemblies (`100..=199`), custom CIP attributes, or custom CIP classes
/// after [`dn_mfc_init`] and before `Online` using the unified `dn_device_set_*` APIs in
/// `devicenet.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnMfcHooks {
    /// Opaque caller-owned context pointer forwarded unchanged to every profile hook.
    pub ctx: *mut c_void,
    /// Static capability bitmask (`DN_PROFILE_CAP_*`, default [`DN_PROFILE_CAP_MFC_DEFAULT`]).
    pub capabilities: DnProfileCaps,
    /// Required callback reading current `INT` flow process inputs.
    pub read_int_inputs: DnReadMfcIntInputsFn,
    /// Required callback applying `INT` controller/actuator output updates.
    pub apply_int_outputs: DnApplyIntOutputsFn,
    /// Optional callback reading `REAL` process inputs (must pair with `apply_real_outputs`).
    pub read_real_inputs: DnReadMfcRealInputsFn,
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
    /// Optional callback for S-Device Supervisor transitions on valid I/O, timeout or close.
    pub supervisor_io_state: DnSupervisorIoStateFn,
    /// Optional callback executing S-Analog Sensor (`0x31`) Zero/Gain calibration services.
    pub calibrate_sensor: DnCalibrateSensorFn,
}

impl Default for DnMfcHooks {
    fn default() -> Self {
        Self {
            ctx: ptr::null_mut(),
            capabilities: DN_PROFILE_CAP_MFC_DEFAULT,
            read_int_inputs: None,
            apply_int_outputs: None,
            read_real_inputs: None,
            apply_real_outputs: None,
            read_standard: None,
            write_standard: None,
            visit_gas_calibrations: None,
            supervisor_state: None,
            supervisor_command: None,
            supervisor_io_state: None,
            calibrate_sensor: None,
        }
    }
}

pub(crate) type MfcBackend = ProfileBackend<DnMfcIntInputs, DnMfcRealInputs>;

/// Initializes a Mass Flow Controller (`0x1A`) device in place inside caller-owned static storage.
///
/// `device_hooks` is optional (`NULL` omits NV storage and Identity status/reset hooks).
/// `profile_hooks` is required and copied by value. Provide both INT callbacks.
/// The two REAL callbacks must be either both present or both absent. Supplying
/// both enables REAL. The default capability mask requests REAL, so clear
/// `DN_PROFILE_CAP_REAL` explicitly if the device implements only INT.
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
/// - All non-null callback pointers and `ctx` pointers must remain valid until replaced or
///   [`dn_device_deinit`](crate::dn_device_deinit) completes; callbacks run synchronously and must
///   not unwind or `longjmp` across FFI.
/// - Keep `storage` at a fixed address and serialize all access, including
///   interrupt handlers. Callback input and output pointers are borrowed only
///   for the call. On success a reader must initialize every field of its snapshot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_mfc_init(
    storage: *mut DnDeviceStorage,
    storage_bytes: usize,
    config: *const DnDeviceConfig,
    device_hooks: *const DnDeviceHooks,
    profile_hooks: *const DnMfcHooks,
) -> DnStatus {
    if !valid(profile_hooks) {
        return DN_INVALID;
    }
    // SAFETY: `profile_hooks` was validated non-null and aligned and points to initialized `DnMfcHooks`.
    let hooks = unsafe { profile_hooks.read() };
    // SAFETY: The caller keeps the profile callbacks and context valid for
    // the device lifetime. bind checks the required and paired operations.
    let (backend, caps) = match unsafe { MfcBackend::bind(hooks) } {
        Ok(bound) => bound,
        Err(status) => return status,
    };
    // SAFETY: Caller upholds the `dn_mfc_init` storage, config, and optional device_hooks contract.
    unsafe {
        initialize(
            storage,
            storage_bytes,
            config,
            devicenet_mfc::DEVICE_TYPE,
            device_hooks,
            || ProfileDictionary::Mfc(devicenet_mfc::Mfc::with_capabilities(backend, caps)),
        )
    }
}
