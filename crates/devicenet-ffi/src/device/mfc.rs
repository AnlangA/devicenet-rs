use super::profiles::{
    CalibrationHook, DnFlowIntInputs, DnFlowRealInputs, DnIntOutputUpdate, DnRealOutputUpdate,
    DnSensorCalibration, DnStandardKey, DnStandardValue, IdentityStatusFn, ReadStandardFn,
    ResetApplicationFn, SupervisorCommandFn, SupervisorIoStateFn, SupervisorStateFn,
    WriteStandardFn, application_result, supervisor_command_args, supervisor_event_state,
};
use super::{DnDeviceConfig, DnDeviceStorage, FfiDictionary, ProfileDictionary, initialize, valid};
use crate::DN_INVALID;
use cip_semiconductor_objects::SensorCalibrationCommand;
use core::{ffi::c_void, mem};
use devicenet_core::{CipError, ObjectPath, ResetKind};
use devicenet_mfc::{
    DeviceCapabilities, IntInputs, OutputUpdate, RealInputs, RealOutputUpdate, SemiconductorDevice,
    StandardValue, SupervisorCommand, SupervisorEvent, SupervisorState, ValveOverride,
};

pub type DnMfcIntInputs = DnFlowIntInputs;
pub type DnMfcRealInputs = DnFlowRealInputs;

type ReadIntInputsFn = unsafe extern "C" fn(*mut c_void, *mut DnMfcIntInputs) -> u8;
type ApplyIntOutputsFn = unsafe extern "C" fn(*mut c_void, *const DnIntOutputUpdate) -> u8;
type ReadRealInputsFn = unsafe extern "C" fn(*mut c_void, *mut DnMfcRealInputs) -> u8;
type ApplyRealOutputsFn = unsafe extern "C" fn(*mut c_void, *const DnRealOutputUpdate) -> u8;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DnMfcCallbacks {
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

pub(crate) struct MfcBackend {
    callbacks: DnMfcCallbacks,
    calibration: CalibrationHook,
}

impl MfcBackend {
    unsafe fn from_ptr(ptr: *const DnMfcCallbacks, bytes: usize) -> Result<Self, i32> {
        if !valid(ptr) || bytes != mem::size_of::<DnMfcCallbacks>() {
            return Err(DN_INVALID);
        }
        let cb = unsafe { ptr.read() };
        if cb.read_int_inputs.is_none()
            || cb.apply_int_outputs.is_none()
            || (cb.read_real_inputs.is_some() != cb.apply_real_outputs.is_some())
            || cb.supports_actuator > 1
            || cb.supports_gas_calibration > 1
        {
            return Err(DN_INVALID);
        }
        Ok(Self {
            callbacks: cb,
            calibration: CalibrationHook::default(),
        })
    }
}

impl SemiconductorDevice for MfcBackend {
    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities::mfc(self.callbacks.supports_actuator != 0)
            .with_real(
                self.callbacks.read_real_inputs.is_some()
                    && self.callbacks.apply_real_outputs.is_some(),
            )
            .with_gas_calibration(self.callbacks.supports_gas_calibration != 0)
    }

    fn int_inputs(&self) -> IntInputs {
        let Some(read) = self.callbacks.read_int_inputs else {
            return IntInputs::default();
        };
        let mut raw = DnMfcIntInputs::default();
        if unsafe { read(self.callbacks.ctx, &mut raw) } != 0 {
            return IntInputs::default();
        }
        IntInputs {
            status: raw.status,
            flow: raw.flow,
            setpoint: raw.setpoint,
            valve: raw.valve,
            override_mode: ValveOverride::from_raw(raw.override_mode).unwrap_or_default(),
            upstream: None,
        }
    }

    fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
        let apply = self
            .callbacks
            .apply_int_outputs
            .ok_or(CipError::ResourceUnavailable)?;
        let raw = DnIntOutputUpdate::from(update);
        application_result(unsafe { apply(self.callbacks.ctx, &raw) })
    }

    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        let read = self
            .callbacks
            .read_real_inputs
            .ok_or(CipError::AttributeNotSupported)?;
        let mut raw = DnMfcRealInputs::default();
        application_result(unsafe { read(self.callbacks.ctx, &mut raw) })?;
        Ok(RealInputs {
            status: raw.status,
            flow: raw.flow,
            setpoint: raw.setpoint,
            valve: raw.valve,
            override_mode: ValveOverride::from_raw(raw.override_mode)?,
            upstream: None,
        })
    }

    fn apply_real_outputs(&mut self, update: RealOutputUpdate) -> Result<(), CipError> {
        let apply = self
            .callbacks
            .apply_real_outputs
            .ok_or(CipError::AttributeNotSupported)?;
        let raw = DnRealOutputUpdate::from(update);
        application_result(unsafe { apply(self.callbacks.ctx, &raw) })
    }

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        let read = self
            .callbacks
            .read_standard
            .ok_or(CipError::AttributeNotSupported)?;
        let mut out = DnStandardValue::default();
        application_result(unsafe { read(self.callbacks.ctx, path.try_into()?, &mut out) })?;
        out.decode()
    }

    fn write_standard(&mut self, path: ObjectPath, value: StandardValue) -> Result<(), CipError> {
        let write = self
            .callbacks
            .write_standard
            .ok_or(CipError::AttributeNotSupported)?;
        let raw = DnStandardValue::from(value);
        application_result(unsafe {
            write(self.callbacks.ctx, DnStandardKey::try_from(path)?, &raw)
        })
    }

    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        let read = self
            .callbacks
            .supervisor_state
            .ok_or(CipError::ResourceUnavailable)?;
        let mut raw = 0u8;
        application_result(unsafe { read(self.callbacks.ctx, &mut raw) })?;
        SupervisorState::from_raw(raw)
    }

    fn supervisor_event(&mut self, event: SupervisorEvent) -> Result<(), CipError> {
        if let Some(notify) = self.callbacks.supervisor_io_state
            && let Some(next) = supervisor_event_state(event)
        {
            unsafe { notify(self.callbacks.ctx, next) };
        }
        Ok(())
    }

    fn supervisor_command(&mut self, command: SupervisorCommand) -> Result<(), CipError> {
        let send = self
            .callbacks
            .supervisor_command
            .ok_or(CipError::ServiceNotSupported)?;
        let (op, test_id, next) = supervisor_command_args(command);
        application_result(unsafe { send(self.callbacks.ctx, op, test_id, next) })
    }

    fn calibrate_sensor(&mut self, command: SensorCalibrationCommand) -> Result<(), CipError> {
        let Some(cb) = self.calibration.cb else {
            return Ok(());
        };
        let raw = DnSensorCalibration::from(command);
        application_result(unsafe { cb(self.calibration.ctx, &raw) })
    }

    fn reset_application(&mut self, kind: ResetKind) {
        if let Some(reset) = self.callbacks.reset_application {
            unsafe { reset(self.callbacks.ctx, kind.as_u8()) };
        }
    }
}

impl MfcBackend {
    pub(crate) fn extra_identity_status(&self) -> u16 {
        self.callbacks
            .identity_status
            .map_or(0, |read| unsafe { read(self.callbacks.ctx) })
    }

    pub(crate) fn set_calibration_hook(&mut self, hook: CalibrationHook) {
        self.calibration = hook;
    }
}

/// # Safety
/// Storage, config, and callbacks must obey `include/devicenet.h` and `include/devicenet_profiles.h`.
/// `callbacks` is validated (`callbacks_bytes == sizeof(*callbacks)`) and copied by value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_mfc_init(
    storage: *mut DnDeviceStorage,
    storage_bytes: usize,
    config: *const DnDeviceConfig,
    callbacks: *const DnMfcCallbacks,
    callbacks_bytes: usize,
) -> i32 {
    let backend = match unsafe { MfcBackend::from_ptr(callbacks, callbacks_bytes) } {
        Ok(backend) => backend,
        Err(status) => return status,
    };
    let dictionary = FfiDictionary::new(ProfileDictionary::Mfc(devicenet_mfc::Mfc::new(backend)));
    unsafe {
        initialize(
            storage,
            storage_bytes,
            config,
            devicenet_mfc::DEVICE_TYPE,
            dictionary,
        )
    }
}
