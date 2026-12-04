use super::profiles::{
    ApplyIntOutputsFn, ApplyRealOutputsFn, CalibrationHook, CommonCallbacks, DnFlowIntInputs,
    DnFlowRealInputs, IdentityStatusFn, ReadStandardFn, ResetApplicationFn, SupervisorCommandFn,
    SupervisorIoStateFn, SupervisorStateFn, VendorAssemblyTable, WriteStandardFn,
    application_result,
};
use super::{DnDeviceConfig, DnDeviceStorage, FfiDictionary, ProfileDictionary, initialize, valid};
use crate::DN_INVALID;
use cip_semiconductor_objects::SensorCalibrationCommand;
use core::{ffi::c_void, mem};
use devicenet_core::{CipError, ObjectPath, ResetKind};
use devicenet_emfc::{
    DeviceCapabilities, IntInputs, IntUpstream, OutputUpdate, RealInputs, RealOutputUpdate,
    RealUpstream, SemiconductorDevice, StandardValue, SupervisorCommand, SupervisorEvent,
    SupervisorState, ValveOverride, VendorAssemblySpec,
};

/// `INT` process inputs for EMFC (`0x27`) devices (`dn_emfc_int_inputs_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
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
#[derive(Clone, Copy, Debug, Default)]
pub struct DnEmfcRealInputs {
    /// Baseline `REAL` flow, setpoint, valve, status, and override fields.
    pub base: DnFlowRealInputs,
    /// Upstream pressure sensor reading (`REAL`, S-Analog Sensor instance 2).
    pub pressure: f32,
    /// Upstream temperature sensor reading (`REAL`, S-Analog Sensor instance 3).
    pub temperature: f32,
}

type ReadIntInputsFn = unsafe extern "C" fn(*mut c_void, *mut DnEmfcIntInputs) -> u8;
type ReadRealInputsFn = unsafe extern "C" fn(*mut c_void, *mut DnEmfcRealInputs) -> u8;

/// Application callback table for EMFC (`0x27`) devices (`dn_emfc_callbacks_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnEmfcCallbacks {
    /// Opaque caller-owned context pointer forwarded unchanged to every callback.
    pub ctx: *mut c_void,
    /// Required callback that reads current `INT` flow, pressure, and temperature inputs.
    pub read_int_inputs: Option<ReadIntInputsFn>,
    /// Required callback that applies `INT` controller/actuator output updates.
    pub apply_int_outputs: Option<ApplyIntOutputsFn>,
    /// Optional callback that reads `REAL` process inputs (must pair with `apply_real_outputs`).
    pub read_real_inputs: Option<ReadRealInputsFn>,
    /// Optional callback that applies `REAL` output updates (must pair with `read_real_inputs`).
    pub apply_real_outputs: Option<ApplyRealOutputsFn>,
    /// Optional callback that reads standard S-series (`0x30..=0x34`) attributes.
    pub read_standard: Option<ReadStandardFn>,
    /// Optional callback that writes standard S-series (`0x30..=0x34`) attributes.
    pub write_standard: Option<WriteStandardFn>,
    /// Optional callback returning the current S-Device Supervisor (`0x30`) state.
    pub supervisor_state: Option<SupervisorStateFn>,
    /// Optional callback handling S-Device Supervisor (`0x30`) state-transition commands.
    pub supervisor_command: Option<SupervisorCommandFn>,
    /// Optional callback notified when I/O connection open/close changes supervisor state.
    pub supervisor_io_state: Option<SupervisorIoStateFn>,
    /// Optional callback returning extra CIP Identity Status bits (masked to application bits).
    pub identity_status: Option<IdentityStatusFn>,
    /// Optional callback invoked on CIP Identity Reset (`0` = power cycle, `1` = restore defaults).
    pub reset_application: Option<ResetApplicationFn>,
    /// Whether S-Analog Actuator (`0x32`) support is advertised (`0` or `1`).
    pub supports_actuator: u8,
    /// Whether S-Gas Calibration (`0x34`) support is advertised (`0` or `1`).
    pub supports_gas_calibration: u8,
}

pub(crate) struct EmfcBackend {
    read_int_inputs: ReadIntInputsFn,
    read_real_inputs: Option<ReadRealInputsFn>,
    supports_actuator: bool,
    supports_gas_calibration: bool,
    common: CommonCallbacks,
}

impl EmfcBackend {
    /// Validates and copies a C `DnEmfcCallbacks` table by value.
    ///
    /// # Safety
    /// If non-null and aligned with `bytes == size_of::<DnEmfcCallbacks>()`, `ptr` must point to an
    /// initialized `DnEmfcCallbacks` whose non-null callbacks and `ctx` remain valid until deinit.
    unsafe fn from_ptr(ptr: *const DnEmfcCallbacks, bytes: usize) -> Result<Self, i32> {
        if !valid(ptr) || bytes != mem::size_of::<DnEmfcCallbacks>() {
            return Err(DN_INVALID);
        }
        // SAFETY: `ptr` was validated non-null, aligned, and sized for `DnEmfcCallbacks`.
        let cb = unsafe { ptr.read() };
        let (Some(read_int_inputs), Some(apply_int_outputs)) =
            (cb.read_int_inputs, cb.apply_int_outputs)
        else {
            return Err(DN_INVALID);
        };
        if (cb.read_real_inputs.is_some() != cb.apply_real_outputs.is_some())
            || cb.supports_actuator > 1
            || cb.supports_gas_calibration > 1
        {
            return Err(DN_INVALID);
        }
        Ok(Self {
            read_int_inputs,
            read_real_inputs: cb.read_real_inputs,
            supports_actuator: cb.supports_actuator != 0,
            supports_gas_calibration: cb.supports_gas_calibration != 0,
            common: CommonCallbacks {
                ctx: cb.ctx,
                apply_int_outputs,
                apply_real_outputs: cb.apply_real_outputs,
                read_standard: cb.read_standard,
                write_standard: cb.write_standard,
                supervisor_state: cb.supervisor_state,
                supervisor_command: cb.supervisor_command,
                supervisor_io_state: cb.supervisor_io_state,
                identity_status: cb.identity_status,
                reset_application: cb.reset_application,
                calibration: CalibrationHook::default(),
                vendor_assemblies: VendorAssemblyTable::default(),
            },
        })
    }
}

impl SemiconductorDevice for EmfcBackend {
    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::emfc();
        if !self.supports_actuator {
            caps = caps.without_actuator();
        }
        if self.read_real_inputs.is_some() && self.common.apply_real_outputs.is_some() {
            caps = caps.with_real();
        }
        if !self.supports_gas_calibration {
            caps = caps.without_gas_calibration();
        }
        caps
    }

    fn int_inputs(&self) -> IntInputs {
        let mut raw = DnEmfcIntInputs::default();
        // SAFETY: Callback pointer and `self.common.ctx` remain valid until `dn_device_deinit`;
        // `&mut raw` is a valid initialized local struct for the duration of the synchronous call.
        if unsafe { (self.read_int_inputs)(self.common.ctx, &mut raw) } != 0 {
            return IntInputs::default();
        }
        IntInputs {
            status: raw.base.status,
            flow: raw.base.flow,
            setpoint: raw.base.setpoint,
            valve: raw.base.valve,
            override_mode: ValveOverride::from_raw(raw.base.override_mode).unwrap_or_default(),
            upstream: Some(IntUpstream {
                pressure: raw.pressure,
                temperature: raw.temperature,
            }),
        }
    }

    fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
        self.common.apply_int_outputs(update)
    }

    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        let read = self
            .read_real_inputs
            .ok_or(CipError::AttributeNotSupported)?;
        let mut raw = DnEmfcRealInputs::default();
        // SAFETY: Callback pointer and `self.common.ctx` remain valid until `dn_device_deinit`;
        // `&mut raw` is a valid initialized local struct for the duration of the synchronous call.
        application_result(unsafe { read(self.common.ctx, &mut raw) })?;
        Ok(RealInputs {
            status: raw.base.status,
            flow: raw.base.flow,
            setpoint: raw.base.setpoint,
            valve: raw.base.valve,
            override_mode: ValveOverride::from_raw(raw.base.override_mode)?,
            upstream: Some(RealUpstream {
                pressure: raw.pressure,
                temperature: raw.temperature,
            }),
        })
    }

    fn apply_real_outputs(&mut self, update: RealOutputUpdate) -> Result<(), CipError> {
        self.common.apply_real_outputs(update)
    }

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        self.common.read_standard(path)
    }

    fn write_standard(&mut self, path: ObjectPath, value: StandardValue) -> Result<(), CipError> {
        self.common.write_standard(path, value)
    }

    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        self.common.supervisor_state()
    }

    fn supervisor_event(&mut self, event: SupervisorEvent) -> Result<(), CipError> {
        self.common.supervisor_event(event)
    }

    fn supervisor_command(&mut self, command: SupervisorCommand) -> Result<(), CipError> {
        self.common.supervisor_command(command)
    }

    fn calibrate_sensor(&mut self, command: SensorCalibrationCommand) -> Result<(), CipError> {
        self.common.calibrate_sensor(command)
    }

    fn reset_application(&mut self, kind: ResetKind) {
        self.common.reset_application(kind);
    }

    fn vendor_assemblies(&self) -> &[VendorAssemblySpec] {
        self.common.vendor_assemblies()
    }

    fn read_vendor_assembly(&self, instance: u16, output: &mut [u8]) -> Result<usize, CipError> {
        self.common.read_vendor_assembly(instance, output)
    }

    fn write_vendor_assembly(&mut self, instance: u16, data: &[u8]) -> Result<(), CipError> {
        self.common.write_vendor_assembly(instance, data)
    }
}

impl EmfcBackend {
    pub(crate) fn extra_identity_status(&self) -> u16 {
        self.common.extra_identity_status()
    }

    pub(crate) fn set_calibration_hook(&mut self, hook: CalibrationHook) {
        self.common.set_calibration_hook(hook);
    }

    pub(crate) fn set_vendor_assemblies(&mut self, table: VendorAssemblyTable) {
        self.common.set_vendor_assemblies(table);
    }
}

/// Initializes an Enhanced Mass Flow Controller (`0x27`) device in place inside caller storage.
///
/// Returns [`DN_OK`](crate::DN_OK) on success, [`DN_INVALID`] if any pointer is null/misaligned,
/// `storage_bytes < size_of::<DnDeviceStorage>()`, `callbacks_bytes != size_of::<DnEmfcCallbacks>()`,
/// required `INT` callbacks are null, only one `REAL` callback is set, capability flags exceed `1`,
/// or `config` fields are invalid, [`DN_BUSY`](crate::DN_BUSY) on reentrant calls,
/// [`DN_STATE`](crate::DN_STATE) if `storage` is already live, or a positive CIP General Status
/// code (`0x01..=0xFF`) if binding the default Poll assembly fails.
///
/// # Safety
///
/// - If non-null and aligned, `storage` must point to caller-owned [`DnDeviceStorage`] of at
///   least `storage_bytes` bytes that was zero-initialized before first use (or previously
///   released via [`dn_device_deinit`](crate::dn_device_deinit)).
/// - If non-null and aligned, `config` must point to an initialized [`DnDeviceConfig`] and
///   `callbacks` (with `callbacks_bytes == size_of::<DnEmfcCallbacks>()`) must point to an
///   initialized `DnEmfcCallbacks`, both disjoint from `storage` for the duration of the call
///   (`callbacks` is copied by value).
/// - Every non-null callback pointer in `*callbacks` and `callbacks.ctx` must remain valid until
///   [`dn_device_deinit`](crate::dn_device_deinit) completes; callbacks run synchronously, must
///   not unwind or `longjmp` across FFI, and any reentrant call on `storage` returns
///   [`DN_BUSY`](crate::DN_BUSY).
/// - Once initialized, `storage` must stay at a fixed address with externally serialized access
///   (including ISR access) until [`dn_device_deinit`](crate::dn_device_deinit) succeeds.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_emfc_init(
    storage: *mut DnDeviceStorage,
    storage_bytes: usize,
    config: *const DnDeviceConfig,
    callbacks: *const DnEmfcCallbacks,
    callbacks_bytes: usize,
) -> i32 {
    // SAFETY: Caller upholds the `dn_emfc_callbacks_t` pointer and lifetime contract.
    let backend = match unsafe { EmfcBackend::from_ptr(callbacks, callbacks_bytes) } {
        Ok(backend) => backend,
        Err(status) => return status,
    };
    let dictionary =
        FfiDictionary::new(ProfileDictionary::Emfc(devicenet_emfc::Emfc::new(backend)));
    // SAFETY: Caller upholds the `dn_emfc_init` storage and config contract.
    unsafe {
        initialize(
            storage,
            storage_bytes,
            config,
            devicenet_emfc::DEVICE_TYPE,
            dictionary,
        )
    }
}
