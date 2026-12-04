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
    pub base: DnFlowIntInputs,
    pub pressure: i16,
    pub temperature: i16,
}

/// `REAL` process inputs for EMFC (`0x27`) devices (`dn_emfc_real_inputs_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DnEmfcRealInputs {
    pub base: DnFlowRealInputs,
    pub pressure: f32,
    pub temperature: f32,
}

type ReadIntInputsFn = unsafe extern "C" fn(*mut c_void, *mut DnEmfcIntInputs) -> u8;
type ReadRealInputsFn = unsafe extern "C" fn(*mut c_void, *mut DnEmfcRealInputs) -> u8;

/// Application callback table for EMFC (`0x27`) devices (`dn_emfc_callbacks_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnEmfcCallbacks {
    pub ctx: *mut c_void,
    pub read_int_inputs: Option<ReadIntInputsFn>,
    pub apply_int_outputs: Option<ApplyIntOutputsFn>,
    pub read_real_inputs: Option<ReadRealInputsFn>,
    pub apply_real_outputs: Option<ApplyRealOutputsFn>,
    pub read_standard: Option<ReadStandardFn>,
    pub write_standard: Option<WriteStandardFn>,
    pub supervisor_state: Option<SupervisorStateFn>,
    pub supervisor_command: Option<SupervisorCommandFn>,
    pub supervisor_io_state: Option<SupervisorIoStateFn>,
    pub identity_status: Option<IdentityStatusFn>,
    pub reset_application: Option<ResetApplicationFn>,
    pub supports_actuator: u8,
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

/// Initializes an Enhanced Mass Flow Controller (`0x27`) device inside caller-owned static storage.
///
/// # Safety
/// Storage, config, and callbacks must obey `include/devicenet.h` and `include/devicenet_profiles.h`.
/// `callbacks` is validated (`callbacks_bytes == sizeof(*callbacks)`) and copied by value.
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
