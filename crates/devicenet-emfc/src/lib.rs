#![no_std]
#![forbid(unsafe_code)]

//! Enhanced Mass Flow Controller (EMFC), CIP Volume 1 Ed. 3.37 §6-39 (`Device Type = 0x27`).
//!
//! Thin, zero-duplication wrapper over [`FlowControllerProfile<A, 3>`] supporting the
//! three EMFC S-Analog Sensor (`0x31/1..=3`) instances (flow, upstream pressure, upstream
//! temperature), S-Device Supervisor (`0x30`), S-Analog Actuator (`0x32`), S-Single-Stage
//! Controller (`0x33`), S-Gas Calibration (`0x34`), and INT/REAL Assemblies
//! `{2, 6, 7, 8, 14, 18, 19, 20, 21, 23}`.

use core::mem::MaybeUninit;
use core::ops::{Deref, DerefMut};

pub use cip_semiconductor_objects::{
    ActuatorSnapshot, AssemblyBinding, AssemblySpec, DataType, DeviceCapabilities, EmfcSnapshot,
    ExceptionDetail, FlowControllerProfile, FlowSnapshot, IntInputs, IntUpstream, OutputUpdate,
    ProcessInputs, ProcessSample, RealInputs, RealOutputUpdate, RealUpstream, SemiconductorDevice,
    ShortText, StandardValue, SupervisorCommand, SupervisorEvent, SupervisorState, ValveOverride,
};
pub use devicenet_core::{CipError, MacId, ResetKind};
pub use devicenet_device::{
    BaudRate, Device, DeviceConfig, DeviceMode, Identity, NetworkState, NoStorage,
    NonvolatileStore, PollAssemblyMap, PollConfig, PredefinedCapability, PredefinedConnection,
    ReceiveBusy,
};

use devicenet_core::{
    CanFrame, ExplicitError, Node, ObjectDictionary, ObjectPath, Request, RoutedDictionary,
    TaggedNode,
};

/// CIP Device Type for Enhanced Mass Flow Controller (`0x27` = `39`, CIP Vol. 1 Ed. 3.37 §6-39).
pub const DEVICE_TYPE: u16 = 0x27;

/// Number of S-Analog Sensor (`0x31`) instances required for EMFC (`3`, CIP Vol. 1 §6-39.4).
pub const SENSOR_INSTANCES: u16 = 3;

/// Default Poll mapping, CIP Volume 1 Ed. 3.37, Tables 6-39.6/7.
pub const DEFAULT_POLL: PollConfig = PollConfig {
    input_instance: 2,
    output_instance: 7,
    input_size: 3,
    output_size: 2,
};

/// Constructs an EMFC [`Identity`] with `device_type` set to [`DEVICE_TYPE`] (`0x27`).
#[must_use]
pub const fn identity(
    vendor_id: u16,
    product_code: u16,
    major_revision: u8,
    minor_revision: u8,
    serial_number: u32,
) -> Identity {
    Identity {
        vendor_id,
        device_type: DEVICE_TYPE,
        product_code,
        major_revision,
        minor_revision,
        serial_number,
    }
}

/// Initializes a [`Device<Emfc<A>, S, EXP_CAP, IO_CAP>`] directly in caller-owned
/// `MaybeUninit` storage without stack temporaries.
pub fn init_device_in_place<
    A: SemiconductorDevice,
    S: NonvolatileStore,
    const EXP_CAP: usize,
    const IO_CAP: usize,
>(
    slot: &mut MaybeUninit<Device<Emfc<A>, S, EXP_CAP, IO_CAP>>,
    config: DeviceConfig,
    app: A,
) -> &mut Device<Emfc<A>, S, EXP_CAP, IO_CAP> {
    Device::init_in_place(slot, config, Emfc::new(app))
}

/// Enhanced Mass Flow Controller CIP profile dictionary (`0x04` + `0x30..=0x34`, `3` sensors).
///
/// Delegates Assembly routing, Class `0` attributes, `Data_Type` persistence, and
/// INT/REAL mutual exclusion to [`FlowControllerProfile<A, 3>`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Emfc<A> {
    profile: FlowControllerProfile<A, SENSOR_INSTANCES>,
}

impl<A: SemiconductorDevice> Emfc<A> {
    /// Wraps an application [`SemiconductorDevice`] as an EMFC CIP profile dictionary.
    #[must_use]
    pub const fn new(app: A) -> Self {
        Self {
            profile: FlowControllerProfile::new(app),
        }
    }

    /// Borrows the underlying application device.
    #[must_use]
    pub const fn app(&self) -> &A {
        self.profile.device()
    }

    /// Mutably borrows the underlying application device.
    #[must_use]
    pub fn app_mut(&mut self) -> &mut A {
        self.profile.device_mut()
    }

    /// Unwraps and returns the underlying application device.
    #[must_use]
    pub fn into_app(self) -> A {
        self.profile.into_device()
    }

    /// Borrows the underlying shared [`FlowControllerProfile`].
    #[must_use]
    pub const fn profile(&self) -> &FlowControllerProfile<A, SENSOR_INSTANCES> {
        &self.profile
    }

    /// Mutably borrows the underlying shared [`FlowControllerProfile`].
    #[must_use]
    pub fn profile_mut(&mut self) -> &mut FlowControllerProfile<A, SENSOR_INSTANCES> {
        &mut self.profile
    }

    /// Returns the static capability flags reported by the application.
    #[must_use]
    pub fn capabilities(&self) -> DeviceCapabilities {
        self.profile.capabilities()
    }

    /// Computes the device-wide coherent numeric representation (`INT` vs `REAL`).
    pub fn active_representation(&mut self) -> Result<DataType, CipError> {
        self.profile.active_representation()
    }

    /// Resolves and validates an `(input, output)` Poll Assembly pair.
    ///
    /// Rejects unknown instances, unsupported capabilities, reversed directions, and
    /// mixed `INT`/`REAL` representations.
    pub fn poll_config(&self, input: u16, output: u16) -> Result<PollConfig, CipError> {
        let binding = self.profile.poll_binding(Some(input), Some(output))?;
        let input_size =
            u8::try_from(binding.input_len).map_err(|_| CipError::InvalidParameter)?;
        let output_size =
            u8::try_from(binding.output_len).map_err(|_| CipError::InvalidParameter)?;
        Ok(PollConfig {
            input_instance: input,
            output_instance: output,
            input_size,
            output_size,
        })
    }

    /// Resolves and validates a predefined I/O `(input, output)` Assembly pair.
    ///
    /// An instance ID of `0` denotes an unused direction (input-only or output-only).
    pub fn predefined_config(
        &self,
        kind: PredefinedConnection,
        input: u16,
        output: u16,
    ) -> Result<PollConfig, CipError> {
        let in_opt = (input != 0).then_some(input);
        let out_opt = (output != 0).then_some(output);
        let (output_len, input_len) = self.profile.predefined_binding(in_opt, out_opt)?;
        let input_size = u8::try_from(input_len).map_err(|_| CipError::InvalidParameter)?;
        let output_size = u8::try_from(output_len).map_err(|_| CipError::InvalidParameter)?;
        if kind == PredefinedConnection::BitStrobe && (input_size > 8 || output_size > 1) {
            return Err(CipError::InvalidParameter);
        }
        if kind == PredefinedConnection::Explicit && (input != 0 || output != 0) {
            return Err(CipError::InvalidParameter);
        }
        Ok(PollConfig {
            input_instance: input,
            output_instance: output,
            input_size,
            output_size,
        })
    }
}

impl<A: SemiconductorDevice> PollAssemblyMap for Emfc<A> {
    fn poll_config(&self, input: u16, output: u16) -> Result<PollConfig, CipError> {
        Emfc::poll_config(self, input, output)
    }

    fn predefined_config(
        &self,
        kind: PredefinedConnection,
        input: u16,
        output: u16,
    ) -> Result<PollConfig, CipError> {
        Emfc::predefined_config(self, kind, input, output)
    }
}

impl<A: SemiconductorDevice> ObjectDictionary for Emfc<A> {
    fn validate_io_assemblies(
        &self,
        input: Option<u16>,
        output: Option<u16>,
    ) -> Result<(), CipError> {
        self.profile.validate_io_assemblies(input, output)
    }

    fn io_data_received(&mut self) {
        self.profile.io_data_received();
    }

    fn io_connection_opened(&mut self, input: Option<u16>, output: Option<u16>) {
        self.profile.io_connection_opened(input, output);
    }

    fn io_connection_closed(&mut self, input: Option<u16>, output: Option<u16>) {
        self.profile.io_connection_closed(input, output);
    }

    fn product_name(&self) -> &str {
        self.profile.product_name()
    }

    fn identity_status(&self) -> u16 {
        self.profile.identity_status()
    }

    fn reset_application(&mut self, kind: ResetKind) {
        self.profile.reset_application(kind);
    }

    fn class_ids(&self, out: &mut [u16]) -> usize {
        self.profile.class_ids(out)
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        self.profile.claims_extension(path, service)
    }

    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
        self.profile.dispatch(request, output)
    }

    fn dispatch_explicit(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.profile.dispatch_explicit(request, output)
    }
}

impl<A: SemiconductorDevice> RoutedDictionary for Emfc<A> {
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        self.profile.declares(path, service)
    }
}

/// Static-capacity DeviceNet server wrapping an [`Emfc`] profile dictionary.
#[repr(transparent)]
pub struct EmfcDevice<
    A,
    S = NoStorage,
    const EXP_CAP: usize = 64,
    const IO_CAP: usize = 16,
> {
    inner: Device<Emfc<A>, S, EXP_CAP, IO_CAP>,
}

impl<A: SemiconductorDevice, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    EmfcDevice<A, S, EXP_CAP, IO_CAP>
{
    /// Constructs an [`EmfcDevice`] with compile-time static capacities.
    #[must_use]
    pub fn new(config: DeviceConfig, app: A) -> Self {
        Self {
            inner: Device::new(config, Emfc::new(app)),
        }
    }

    /// Constructs an [`EmfcDevice`] and selects the default EMFC Poll mapping (`2`/`7`).
    pub fn with_default_poll(config: DeviceConfig, app: A) -> Result<Self, CipError> {
        let mut dev = Self::new(config, app);
        dev.inner
            .select_poll(DEFAULT_POLL.input_instance, DEFAULT_POLL.output_instance)?;
        Ok(dev)
    }

    /// Initializes an [`EmfcDevice`] into caller-owned `MaybeUninit` storage.
    pub fn init_in_place(
        slot: &mut MaybeUninit<Self>,
        config: DeviceConfig,
        app: A,
    ) -> &mut Self {
        slot.write(Self::new(config, app))
    }

    /// Borrows the underlying generic [`Device`].
    #[must_use]
    pub const fn device(&self) -> &Device<Emfc<A>, S, EXP_CAP, IO_CAP> {
        &self.inner
    }

    /// Mutably borrows the underlying generic [`Device`].
    #[must_use]
    pub fn device_mut(&mut self) -> &mut Device<Emfc<A>, S, EXP_CAP, IO_CAP> {
        &mut self.inner
    }

    /// Unwraps and returns the underlying generic [`Device`].
    #[must_use]
    pub fn into_inner(self) -> Device<Emfc<A>, S, EXP_CAP, IO_CAP> {
        self.inner
    }

    /// Borrows the [`Emfc`] profile dictionary.
    #[must_use]
    pub fn profile(&self) -> &Emfc<A> {
        self.inner.dictionary()
    }

    /// Mutably borrows the [`Emfc`] profile dictionary.
    #[must_use]
    pub fn profile_mut(&mut self) -> &mut Emfc<A> {
        self.inner.dictionary_mut()
    }

    /// Borrows the application [`SemiconductorDevice`].
    #[must_use]
    pub fn app(&self) -> &A {
        self.inner.dictionary().app()
    }

    /// Mutably borrows the application [`SemiconductorDevice`].
    #[must_use]
    pub fn app_mut(&mut self) -> &mut A {
        self.inner.dictionary_mut().app_mut()
    }
}

impl<A: SemiconductorDevice, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize> Deref
    for EmfcDevice<A, S, EXP_CAP, IO_CAP>
{
    type Target = Device<Emfc<A>, S, EXP_CAP, IO_CAP>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<A: SemiconductorDevice, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    DerefMut for EmfcDevice<A, S, EXP_CAP, IO_CAP>
{
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl<A: SemiconductorDevice, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    From<Device<Emfc<A>, S, EXP_CAP, IO_CAP>> for EmfcDevice<A, S, EXP_CAP, IO_CAP>
{
    fn from(inner: Device<Emfc<A>, S, EXP_CAP, IO_CAP>) -> Self {
        Self { inner }
    }
}

impl<A: SemiconductorDevice, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    From<EmfcDevice<A, S, EXP_CAP, IO_CAP>> for Device<Emfc<A>, S, EXP_CAP, IO_CAP>
{
    fn from(wrapper: EmfcDevice<A, S, EXP_CAP, IO_CAP>) -> Self {
        wrapper.inner
    }
}

impl<A: SemiconductorDevice, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize> Node
    for EmfcDevice<A, S, EXP_CAP, IO_CAP>
{
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        self.inner.on_frame(frame)
    }

    fn on_time(&mut self, now_ms: u64) {
        self.inner.on_time(now_ms);
    }

    fn next_deadline(&self) -> Option<u64> {
        self.inner.next_deadline()
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        self.inner.pending_tx()
    }

    fn tx_result(&mut self, sent: bool) {
        self.inner.tx_result(sent);
    }
}

impl<A: SemiconductorDevice, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    TaggedNode for EmfcDevice<A, S, EXP_CAP, IO_CAP>
{
    fn pending_transmission(&self) -> Option<(u32, &CanFrame)> {
        self.inner.pending_transmission()
    }

    fn complete_transmission(&mut self, token: u32, sent: bool) -> bool {
        self.inner.complete_transmission(token, sent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestEmfc {
        caps: DeviceCapabilities,
        state: SupervisorState,
        int_flow: i16,
        int_sp: i16,
        int_valve: i16,
        int_pressure: i16,
        int_temp: i16,
        real_flow: f32,
        real_sp: f32,
        real_valve: f32,
        real_pressure: f32,
        real_temp: f32,
        override_mode: ValveOverride,
        nv_data_types: [u8; 5],
        nv_backed: bool,
        fail_nv: bool,
        active_gas_sensor: u8,
        gas_std_id: u16,
        gas_factor: f32,
        sensor_35: [u8; 3],
        resets: [Option<ResetKind>; 4],
        reset_count: usize,
    }

    impl TestEmfc {
        fn new(caps: DeviceCapabilities) -> Self {
            Self {
                caps,
                state: SupervisorState::Idle,
                int_flow: 1000,
                int_sp: 2000,
                int_valve: 300,
                int_pressure: 500,
                int_temp: -10,
                real_flow: 1.25,
                real_sp: -2.5,
                real_valve: 0.125,
                real_pressure: 9.25,
                real_temp: -18.5,
                override_mode: ValveOverride::Normal,
                nv_data_types: [DataType::Int.to_raw(); 5],
                nv_backed: false,
                fail_nv: false,
                active_gas_sensor: 1,
                gas_std_id: 13,
                gas_factor: 1.0,
                sensor_35: [0; 3],
                resets: [None; 4],
                reset_count: 0,
            }
        }

        fn nv_slot(class: u16, inst: u16) -> Option<usize> {
            match (class, inst) {
                (0x31, 1) => Some(0),
                (0x31, 2) => Some(1),
                (0x31, 3) => Some(2),
                (0x32, 1) => Some(3),
                (0x33, 1) => Some(4),
                _ => None,
            }
        }
    }

    impl SemiconductorDevice for TestEmfc {
        fn capabilities(&self) -> DeviceCapabilities {
            self.caps
        }

        fn product_name(&self) -> &str {
            "Enhanced Mass Flow Controller"
        }

        fn int_inputs(&self) -> IntInputs {
            IntInputs {
                status: 0x01,
                flow: self.int_flow,
                setpoint: self.int_sp,
                valve: self.int_valve,
                override_mode: self.override_mode,
                upstream: Some(IntUpstream {
                    pressure: self.int_pressure,
                    temperature: self.int_temp,
                }),
            }
        }

        fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
            if let Some(sp) = update.setpoint {
                self.int_sp = sp;
            }
            if let Some(mode) = update.override_mode {
                self.override_mode = mode;
            }
            if let Some(v) = update.valve {
                self.int_valve = v;
            }
            Ok(())
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            if !self.caps.real {
                return Err(CipError::AttributeNotSupported);
            }
            Ok(RealInputs {
                status: 0x05,
                flow: self.real_flow,
                setpoint: self.real_sp,
                valve: self.real_valve,
                override_mode: self.override_mode,
                upstream: Some(RealUpstream {
                    pressure: self.real_pressure,
                    temperature: self.real_temp,
                }),
            })
        }

        fn apply_real_outputs(&mut self, update: RealOutputUpdate) -> Result<(), CipError> {
            if !self.caps.real {
                return Err(CipError::AttributeNotSupported);
            }
            if let Some(sp) = update.setpoint {
                self.real_sp = sp;
            }
            if let Some(mode) = update.override_mode {
                self.override_mode = mode;
            }
            if let Some(v) = update.valve {
                self.real_valve = v;
            }
            Ok(())
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            if path.attribute == Some(3)
                && let Some(idx) = Self::nv_slot(path.class, path.instance)
            {
                if !self.nv_backed {
                    return Err(CipError::AttributeNotSupported);
                }
                return Ok(StandardValue::Usint(self.nv_data_types[idx]));
            }
            match (path.class, path.instance, path.attribute) {
                (0x30, 1, Some(3)) => Ok(StandardValue::ShortString(ShortText::new("EMFC")?)),
                (0x31, inst @ 1..=3, Some(35)) => {
                    Ok(StandardValue::Usint(self.sensor_35[usize::from(inst - 1)]))
                }
                (0x34, 0, Some(0x4B)) => {
                    // GasList: 1 entry (std_id=13, factor=1.0 placeholder bytes)
                    StandardValue::bytes(&[1, 0, 13, 0, 1, 0])
                }
                (0x34, 1, Some(3)) => Ok(StandardValue::Usint(self.active_gas_sensor)),
                (0x34, 1, Some(4)) => Ok(StandardValue::Uint(self.gas_std_id)),
                (0x34, 1, Some(5)) => Ok(StandardValue::Real(self.gas_factor)),
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            if path.attribute == Some(3)
                && let Some(idx) = Self::nv_slot(path.class, path.instance)
            {
                if !self.nv_backed {
                    return Err(CipError::ResourceUnavailable);
                }
                if self.fail_nv {
                    return Err(CipError::StoreOperationFailure);
                }
                let StandardValue::Usint(raw) = value else {
                    return Err(CipError::InvalidAttributeValue);
                };
                self.nv_data_types[idx] = raw;
                return Ok(());
            }
            match (path.class, path.instance, path.attribute, value) {
                (0x31, inst @ 1..=3, Some(35), StandardValue::Usint(v)) => {
                    self.sensor_35[usize::from(inst - 1)] = v;
                    Ok(())
                }
                (0x34, 1, Some(3), StandardValue::Usint(s)) => {
                    self.active_gas_sensor = s;
                    Ok(())
                }
                (0x34, 1, Some(4), StandardValue::Uint(id)) => {
                    self.gas_std_id = id;
                    Ok(())
                }
                (0x34, 1, Some(5), StandardValue::Real(f)) => {
                    self.gas_factor = f;
                    Ok(())
                }
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            Ok(self.state)
        }

        fn reset_application(&mut self, kind: ResetKind) {
            if self.reset_count < self.resets.len() {
                self.resets[self.reset_count] = Some(kind);
                self.reset_count += 1;
            }
            if kind == ResetKind::RestoreDefaults {
                self.int_sp = 0;
                self.real_sp = 0.0;
                self.override_mode = ValveOverride::Normal;
                self.active_gas_sensor = 1;
                self.gas_std_id = 13;
                self.sensor_35 = [0; 3];
            }
        }
    }

    fn req(class: u16, instance: u16, attribute: Option<u16>, service: u8, data: &[u8]) -> Request<'_> {
        Request {
            service,
            path: ObjectPath {
                class,
                instance,
                attribute,
            },
            data,
        }
    }

    fn get(class: u16, instance: u16, attr: u16) -> Request<'static> {
        req(class, instance, Some(attr), 0x0E, &[])
    }

    fn set(class: u16, instance: u16, attr: u16, data: &[u8]) -> Request<'_> {
        req(class, instance, Some(attr), 0x10, data)
    }

    #[test]
    fn all_ten_emfc_assemblies_layouts_and_direction_representation_checks() {
        let mut emfc = Emfc::new(TestEmfc::new(DeviceCapabilities::emfc().with_real(true)));

        // All valid INT and REAL EMFC Poll pairs: {2, 6, 7, 8, 14, 18, 19, 20, 21, 23}
        for (input, output, in_len, out_len) in [
            (2, 7, 3, 2),
            (6, 8, 8, 3),
            (21, 7, 7, 2),
            (14, 19, 5, 4),
            (18, 20, 14, 5),
            (23, 19, 13, 4),
        ] {
            let poll = emfc.poll_config(input, output).unwrap();
            assert_eq!(
                (poll.input_instance, poll.output_instance, poll.input_size, poll.output_size),
                (input, output, in_len, out_len)
            );
            let pre = emfc
                .predefined_config(PredefinedConnection::Poll, input, output)
                .unwrap();
            assert_eq!(pre, poll);
        }

        // Unidirectional predefined configs
        let in_only = emfc
            .predefined_config(PredefinedConnection::ChangeOfState, 23, 0)
            .unwrap();
        assert_eq!((in_only.input_size, in_only.output_size), (13, 0));
        let out_only = emfc
            .predefined_config(PredefinedConnection::Cyclic, 0, 8)
            .unwrap();
        assert_eq!((out_only.input_size, out_only.output_size), (0, 3));

        // BitStrobe and Explicit connection constraints
        let strobe = emfc
            .predefined_config(PredefinedConnection::BitStrobe, 2, 0)
            .unwrap();
        assert_eq!((strobe.input_size, strobe.output_size), (3, 0));
        assert_eq!(
            emfc.predefined_config(PredefinedConnection::BitStrobe, 18, 0)
                .unwrap_err(),
            CipError::InvalidParameter
        );
        assert_eq!(
            emfc.predefined_config(PredefinedConnection::BitStrobe, 2, 7)
                .unwrap_err(),
            CipError::InvalidParameter
        );
        assert_eq!(
            emfc.predefined_config(PredefinedConnection::Explicit, 0, 0)
                .unwrap(),
            PollConfig {
                input_instance: 0,
                output_instance: 0,
                input_size: 0,
                output_size: 0,
            }
        );
        assert_eq!(
            emfc.predefined_config(PredefinedConnection::Explicit, 2, 0)
                .unwrap_err(),
            CipError::InvalidParameter
        );
        assert_eq!(
            emfc.predefined_config(PredefinedConnection::Explicit, 0, 7)
                .unwrap_err(),
            CipError::InvalidParameter
        );

        // Reversed directions rejected
        for (input, output) in [(7, 2), (8, 6), (19, 14), (20, 18), (7, 21), (19, 23)] {
            assert_eq!(
                emfc.poll_config(input, output).unwrap_err(),
                CipError::InvalidAttributeValue
            );
        }

        // Mixed INT/REAL rejected
        for (input, output) in [(2, 19), (21, 20), (14, 7), (23, 8)] {
            assert_eq!(
                emfc.poll_config(input, output).unwrap_err(),
                CipError::InvalidAttributeValue
            );
        }

        // Explicit assembly reads & writes across all 10 assemblies
        let mut out = [0u8; 16];
        // Input 2: [status, flow_le]
        assert_eq!(emfc.dispatch(get(0x04, 2, 3), &mut out), Ok(3));
        assert_eq!(&out[..3], &[0x01, 0xE8, 0x03]);
        // Input 6: [status, flow, sp, valve, override]
        assert_eq!(emfc.dispatch(get(0x04, 6, 3), &mut out), Ok(8));
        assert_eq!(
            &out[..8],
            &[0x01, 0xE8, 0x03, 0xD0, 0x07, 0x2C, 0x01, ValveOverride::Normal as u8]
        );
        // Input 21: [status, flow, pressure, temperature]
        assert_eq!(emfc.dispatch(get(0x04, 21, 3), &mut out), Ok(7));
        assert_eq!(&out[..7], &[0x01, 0xE8, 0x03, 0xF4, 0x01, 0xF6, 0xFF]);
        // Input 14: [status, flow_f32]
        assert_eq!(emfc.dispatch(get(0x04, 14, 3), &mut out), Ok(5));
        assert_eq!(out[0], 0x05);
        assert_eq!(&out[1..5], &1.25f32.to_le_bytes());
        // Input 18: [status, flow, sp, valve, override]
        assert_eq!(emfc.dispatch(get(0x04, 18, 3), &mut out), Ok(14));
        assert_eq!(&out[1..5], &1.25f32.to_le_bytes());
        assert_eq!(&out[5..9], &(-2.5f32).to_le_bytes());
        assert_eq!(&out[9..13], &0.125f32.to_le_bytes());
        assert_eq!(out[13], ValveOverride::Normal as u8);
        // Input 23: [status, flow, pressure, temperature]
        assert_eq!(emfc.dispatch(get(0x04, 23, 3), &mut out), Ok(13));
        assert_eq!(&out[5..9], &9.25f32.to_le_bytes());
        assert_eq!(&out[9..13], &(-18.5f32).to_le_bytes());

        // Output 7, 8, 19, 20
        assert_eq!(emfc.dispatch(set(0x04, 7, 3, &1234i16.to_le_bytes()), &mut []), Ok(0));
        assert_eq!(emfc.app().int_sp, 1234);
        assert_eq!(
            emfc.dispatch(
                set(0x04, 8, 3, &[ValveOverride::Hold as u8, 0x34, 0x12]),
                &mut []
            ),
            Ok(0)
        );
        assert_eq!(emfc.app().override_mode, ValveOverride::Hold);
        assert_eq!(emfc.app().int_sp, 0x1234);
        assert_eq!(
            emfc.dispatch(set(0x04, 19, 3, &4.5f32.to_le_bytes()), &mut []),
            Ok(0)
        );
        assert_eq!(emfc.app().real_sp, 4.5);
        let mut out20 = [0u8; 5];
        out20[0] = ValveOverride::Open as u8;
        out20[1..5].copy_from_slice(&7.25f32.to_le_bytes());
        assert_eq!(emfc.dispatch(set(0x04, 20, 3, &out20), &mut []), Ok(0));
        assert_eq!(emfc.app().override_mode, ValveOverride::Open);
        assert_eq!(emfc.app().real_sp, 7.25);

        // Input assembly is not settable
        assert_eq!(
            emfc.dispatch(set(0x04, 21, 3, &[0; 7]), &mut []),
            Err(CipError::AttributeNotSettable)
        );
    }

    #[test]
    fn assembly_class0_and_attr4_size_reflect_capabilities() {
        let mut out = [0u8; 8];

        // Full EMFC (actuator + real): {2, 6, 7, 8, 14, 18, 19, 20, 21, 23} => max=23, count=10
        let mut full = Emfc::new(TestEmfc::new(DeviceCapabilities::emfc().with_real(true)));
        assert_eq!(full.dispatch(get(0x04, 0, 1), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 2);
        assert_eq!(full.dispatch(get(0x04, 0, 2), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 23);
        assert_eq!(full.dispatch(get(0x04, 0, 3), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 10);

        for (inst, expected_size) in [
            (2u16, 3u16),
            (6, 8),
            (7, 2),
            (8, 3),
            (14, 5),
            (18, 14),
            (19, 4),
            (20, 5),
            (21, 7),
            (23, 13),
        ] {
            assert_eq!(full.dispatch(get(0x04, inst, 4), &mut out), Ok(2));
            assert_eq!(u16::from_le_bytes([out[0], out[1]]), expected_size);
            assert_eq!(
                full.dispatch(set(0x04, inst, 4, &expected_size.to_le_bytes()), &mut []),
                Err(CipError::AttributeNotSettable)
            );
        }

        // Minimal EMFC (no actuator, no real): {2, 7, 21} => max=21, count=3
        let mut minimal = Emfc::new(TestEmfc::new(
            DeviceCapabilities::mfc(false).with_gas_calibration(true),
        ));
        assert_eq!(minimal.dispatch(get(0x04, 0, 2), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 21);
        assert_eq!(minimal.dispatch(get(0x04, 0, 3), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 3);
        assert_eq!(
            minimal.dispatch(get(0x04, 6, 4), &mut out),
            Err(CipError::ObjectDoesNotExist)
        );
        assert_eq!(
            minimal.dispatch(get(0x04, 23, 4), &mut out),
            Err(CipError::ObjectDoesNotExist)
        );
        assert_eq!(
            minimal.dispatch(set(0x04, 0, 1, &[2, 0]), &mut []),
            Err(CipError::ServiceNotSupported)
        );
    }

    #[test]
    fn three_sensor_instances_and_gas_calibration_0x4b() {
        let mut emfc = Emfc::new(TestEmfc::new(DeviceCapabilities::emfc().with_real(true)));
        let mut out = [0u8; 16];

        // Class 0x31 Instance 0: Max Instance = 3, Num Instances = 3
        assert_eq!(emfc.dispatch(get(0x31, 0, 2), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 3);
        assert_eq!(emfc.dispatch(get(0x31, 0, 3), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 3);

        // Sensor 1..=3 INT values, Instance 4 -> ObjectDoesNotExist
        assert_eq!(emfc.dispatch(get(0x31, 1, 6), &mut out), Ok(2));
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 1000);
        assert_eq!(emfc.dispatch(get(0x31, 2, 6), &mut out), Ok(2));
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 500);
        assert_eq!(emfc.dispatch(get(0x31, 3, 6), &mut out), Ok(2));
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), -10);
        assert_eq!(
            emfc.dispatch(get(0x31, 4, 6), &mut out),
            Err(CipError::ObjectDoesNotExist)
        );

        // Subclass attr 99 only on sensor instance 1
        assert_eq!(emfc.dispatch(get(0x31, 1, 99), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 1);
        assert_eq!(
            emfc.dispatch(get(0x31, 2, 99), &mut out),
            Err(CipError::AttributeNotSupported)
        );

        // Class 0x34 Gas Calibration: Class 0 attrs & service 0x4B GasList
        assert_eq!(emfc.dispatch(get(0x34, 0, 2), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 1);
        assert_eq!(
            emfc.dispatch(req(0x34, 0, None, 0x4B, &[]), &mut out),
            Ok(6)
        );
        assert_eq!(&out[..6], &[1, 0, 13, 0, 1, 0]);
        assert_eq!(
            emfc.dispatch(req(0x34, 0, None, 0x4B, &[0]), &mut out),
            Err(CipError::TooMuchData)
        );

        // Sensor Attr 35 cross-validation with 0x34/1/3 (currently sensor 1)
        assert_eq!(
            emfc.dispatch(set(0x31, 2, 35, &[1]), &mut []),
            Err(CipError::ObjectStateConflict)
        );
        assert_eq!(emfc.dispatch(set(0x31, 1, 35, &[1]), &mut []), Ok(0));
        assert_eq!(emfc.dispatch(set(0x34, 1, 3, &[2]), &mut []), Ok(0));
        assert_eq!(emfc.dispatch(set(0x31, 2, 35, &[1]), &mut []), Ok(0));
        // Invalid sensor ID (> 3) rejected
        assert_eq!(
            emfc.dispatch(set(0x34, 1, 3, &[4]), &mut []),
            Err(CipError::InvalidAttributeValue)
        );

        // class_ids includes 0x32 and 0x34 when enabled
        let mut classes = [0u16; 8];
        let count = emfc.class_ids(&mut classes);
        assert_eq!(&classes[..count], &[0x04, 0x30, 0x31, 0x32, 0x33, 0x34]);
        assert!(emfc.declares(ObjectPath { class: 0x34, instance: 0, attribute: None }, 0x4B));
    }

    #[test]
    fn int_real_mutual_exclusion_and_reset_kinds() {
        let mut emfc = Emfc::new(TestEmfc::new(DeviceCapabilities::emfc().with_real(true)));
        emfc.app_mut().nv_backed = true;
        let mut out = [0u8; 8];

        // Switch sensor 2 to REAL while Idle and no I/O active
        assert_eq!(emfc.dispatch(get(0x31, 2, 3), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Int.to_raw());
        assert_eq!(
            emfc.dispatch(set(0x31, 2, 3, &[DataType::Real.to_raw()]), &mut []),
            Ok(0)
        );
        assert_eq!(emfc.dispatch(get(0x31, 2, 6), &mut out), Ok(4));
        assert_eq!(&out[..4], &9.25f32.to_le_bytes());

        // Type 0 (PowerCycle) retains NV/cached REAL DataType
        emfc.reset_application(ResetKind::PowerCycle);
        assert_eq!(emfc.app().resets[0], Some(ResetKind::PowerCycle));
        assert_eq!(emfc.dispatch(get(0x31, 2, 3), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Real.to_raw());

        // Open INT I/O connection (21 / 7) -> blocks REAL I/O and Data_Type writes
        emfc.validate_io_assemblies(Some(21), Some(7)).unwrap();
        emfc.io_connection_opened(Some(21), Some(7));
        assert_eq!(
            emfc.validate_io_assemblies(Some(23), Some(19)),
            Err(CipError::ObjectStateConflict)
        );
        assert_eq!(
            emfc.dispatch(set(0x31, 1, 3, &[DataType::Real.to_raw()]), &mut []),
            Err(CipError::ObjectStateConflict)
        );

        // Close I/O connection -> releases lock so REAL I/O is allowed
        emfc.io_connection_closed(Some(21), Some(7));
        emfc.validate_io_assemblies(Some(23), Some(19)).unwrap();

        // Type 1 (RestoreDefaults) resets DataType slots to INT (0xC3) and resets app defaults
        emfc.reset_application(ResetKind::RestoreDefaults);
        assert_eq!(emfc.app().resets[1], Some(ResetKind::RestoreDefaults));
        assert_eq!(emfc.dispatch(get(0x31, 2, 3), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Int.to_raw());
        assert_eq!(emfc.app().nv_data_types, [DataType::Int.to_raw(); 5]);
    }

    #[test]
    fn emfc_device_group2_poll_and_identity_reset_types() {
        let cfg = DeviceConfig::new(
            MacId::new(2).unwrap(),
            identity(0x1234, 0x0027, 1, 2, 0xAABB_CCDD),
        )
        .with_mode(DeviceMode::Group2Only);
        let mut dev = EmfcDevice::<_, NoStorage, 64, 16>::with_default_poll(
            cfg,
            TestEmfc::new(DeviceCapabilities::emfc().with_real(true)),
        )
        .unwrap();

        // Complete Duplicate MAC check -> Online
        assert_eq!(dev.pending_tx().unwrap().id(), 0x417);
        dev.tx_result(true);
        dev.on_time(1_000);
        assert_eq!(dev.pending_tx().unwrap().id(), 0x417);
        dev.tx_result(true);
        dev.on_time(2_000);
        assert_eq!(dev.state(), NetworkState::Online);

        // Check Identity Device Type (0x01/1/2 = 0x27) & Message Router Object_list (0x02/1/1)
        let mut out = [0u8; 32];
        assert_eq!(dev.dispatch(get(0x01, 1, 2), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), DEVICE_TYPE);
        let list_len = dev.dispatch(get(0x02, 1, 1), &mut out).unwrap();
        let count = u16::from_le_bytes([out[0], out[1]]) as usize;
        assert_eq!(list_len, 2 + count * 2);
        let mut has_gas_cal = false;
        let mut has_sensor = false;
        let (pairs, remainder) = out[2..list_len].as_chunks::<2>();
        assert!(remainder.is_empty());
        for &pair in pairs {
            let class_id = u16::from_le_bytes(pair);
            if class_id == 0x34 {
                has_gas_cal = true;
            }
            if class_id == 0x31 {
                has_sensor = true;
            }
        }
        assert!(has_sensor && has_gas_cal);

        // Local Identity Reset Type 0 vs Type 1
        dev.dispatch(set(0x31, 3, 3, &[DataType::Real.to_raw()]), &mut [])
            .unwrap();
        assert_eq!(dev.dispatch(get(0x31, 3, 3), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Real.to_raw());

        // Type 0 retains DataType
        dev.dispatch(req(0x01, 1, None, 0x05, &[0]), &mut out).unwrap();
        assert_eq!(dev.app().resets[0], Some(ResetKind::PowerCycle));
        assert_eq!(dev.dispatch(get(0x31, 3, 3), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Real.to_raw());

        // Type 1 restores INT default
        dev.dispatch(req(0x01, 1, None, 0x05, &[1]), &mut out).unwrap();
        assert_eq!(dev.app().resets[1], Some(ResetKind::RestoreDefaults));
        assert_eq!(dev.dispatch(get(0x31, 3, 3), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Int.to_raw());

        // Invalid reset type rejected with InvalidParameter (0x20)
        assert_eq!(
            dev.dispatch(req(0x01, 1, None, 0x05, &[2]), &mut out),
            Err(CipError::InvalidParameter)
        );
    }
}
