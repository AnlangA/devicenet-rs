//! Shared CIP Semiconductor Flow Controller profile (`0x04` Assembly + `0x30..=0x34` S-Series).
//!
//! Wraps a [`SemiconductorDevice`] inside [`FlowControllerProfile`] with immutable
//! [`DeviceCapabilities`] to implement [`ObjectDictionary`], [`IoAssemblyMap`], and
//! [`RoutedDictionary`], unifying Assembly metadata/codecs, optional validated vendor
//! assemblies (`100..=199`), S-series explicit dispatch, and active `INT`/`REAL` I/O
//! mutual exclusion across MFC (`SENSORS = 1`) and EMFC (`SENSORS = 3`).

mod assembly;

use devicenet_core::classes::AssemblyClass;
use devicenet_core::protocol::{IdentityStatus, WatchdogTimeoutAction, connection};
use devicenet_core::{
    CipError, ClassSet, ExplicitError, IoAssemblyMap, IoAssemblyPair, IoDirection, IoMapping,
    ObjectDictionary, ObjectPath, PredefinedConnection, Request, ResetKind, RoutedDictionary,
    classes,
};

use crate::assembly::AssemblyBinding;
use crate::numeric::{DataType, NumericState};
#[cfg(test)]
use crate::protocol::attr;
use crate::protocol::{EMFC_SENSOR_INSTANCES, MFC_SENSOR_INSTANCES};
use crate::standard::{ProfileKind, SupervisorEvent, SupervisorState};
use crate::{DeviceCapabilities, SemiconductorDevice};

type ProfileClasses = (AssemblyClass<assembly::Backend>, crate::standard::Classes);

/// Visits the enabled profile class IDs, including Assembly, in ascending order.
/// Uses the same class descriptors and capability gates as online dispatch.
/// The caller can generate an offline descriptor without a device backend.
/// This list excludes the network classes supplied by the enclosing device.
///
/// # Examples
///
/// ```
/// use cip_semiconductor_objects::{DeviceCapabilities, visit_profile_classes};
///
/// let mut ids = Vec::new();
/// visit_profile_classes(DeviceCapabilities::mfc(), &mut |id| ids.push(id));
/// assert_eq!(ids, [0x04, 0x30, 0x31, 0x32, 0x33]);
/// ```
pub fn visit_profile_classes(capabilities: DeviceCapabilities, visit: &mut dyn FnMut(u16)) {
    visit(classes::ASSEMBLY.id);
    crate::standard::visit_classes(capabilities, visit);
}

/// Shared CIP Semiconductor Flow Controller profile wrapper (`0x04` + `0x30..=0x34`).
///
/// Parametrized by a [`SemiconductorDevice`] implementation and the sensor instance count
/// (`1` for MFC, `3` for EMFC), with [`DeviceCapabilities`] locked immutably at construction,
/// so `devicenet-mfc` and `devicenet-emfc` become thin facades without duplicating Assembly
/// routing, Class `0` attributes, `Data_Type` persistence, `IoAssemblyMap`, or INT/REAL
/// mutual exclusion.
///
/// # Examples
///
/// Switching an active Poll connection to `REAL` assemblies synchronizes S-series
/// `Data_Type` (`Attr 3`) and blocks conflicting `INT` I/O connections until closed:
///
/// ```
/// # fn main() -> Result<(), devicenet_core::ExplicitError> {
/// use cip_semiconductor_objects::{
///     DataType, DeviceCapabilities, FlowControllerProfile, IntInputs, IntOutputCommand,
///     RealInputs, RealOutputCommand, SemiconductorDevice,
/// };
/// use devicenet_core::{CipError, IoAssemblyPair, ObjectDictionary, Request};
///
/// struct RealMfc {
///     flow: f32,
///     setpoint: f32,
/// }
///
/// impl SemiconductorDevice for RealMfc {
///     fn int_inputs(&self) -> Result<IntInputs, CipError> {
///         Ok(IntInputs::default())
///     }
///
///     fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
///         Ok(())
///     }
///
///     fn real_inputs(&self) -> Result<RealInputs, CipError> {
///         Ok(RealInputs {
///             flow: self.flow,
///             setpoint: self.setpoint,
///             ..RealInputs::default()
///         })
///     }
///
///     fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
///         if let Some(sp) = command.setpoint() {
///             self.setpoint = sp;
///         }
///         Ok(())
///     }
/// }
///
/// let mut profile = FlowControllerProfile::<_, 1>::new(
///     RealMfc {
///         flow: 12.5,
///         setpoint: 12.5,
///     },
///     DeviceCapabilities::mfc().with_real(),
/// );
/// let real_pair = IoAssemblyPair::new(Some(14), Some(19));
/// let int_pair = IoAssemblyPair::new(Some(2), Some(7));
/// profile.on_io_open(real_pair)?;
/// assert_eq!(profile.active_representation()?, DataType::Real);
/// assert_eq!(
///     profile.validate_io_assemblies(int_pair),
///     Err(CipError::ObjectStateConflict)
/// );
///
/// let mut out = [0u8; 8];
/// let len = profile.dispatch(Request::get_attribute(0x31, 1, 6), &mut out)?;
/// assert_eq!(&out[..len], &12.5f32.to_le_bytes());
///
/// profile.on_io_close(real_pair);
/// profile.validate_io_assemblies(int_pair)?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowControllerProfile<D, const SENSORS: u16> {
    device: D,
    capabilities: DeviceCapabilities,
    numeric: NumericState,
}

impl<D: SemiconductorDevice, const SENSORS: u16> crate::standard::Context
    for FlowControllerProfile<D, SENSORS>
{
    type Device = D;
    fn capabilities(&self) -> DeviceCapabilities {
        self.capabilities
    }
    fn profile(&self) -> ProfileKind {
        Self::profile_kind()
    }
    fn device(&self) -> &D {
        &self.device
    }
    fn split(&mut self) -> (&mut D, &mut NumericState) {
        (&mut self.device, &mut self.numeric)
    }
}

impl<D: SemiconductorDevice, const SENSORS: u16> FlowControllerProfile<D, SENSORS> {
    /// Wraps `device` in a shared flow controller profile handler with locked `capabilities`.
    ///
    /// Enforces at compile time that `SENSORS` is `1` (MFC) or `3` (EMFC).
    #[must_use]
    pub const fn new(device: D, capabilities: DeviceCapabilities) -> Self {
        // Evaluate the same const guard used by offline metadata queries.
        let _profile = Self::profile_kind();
        Self {
            device,
            capabilities,
            numeric: NumericState::new(),
        }
    }
}

impl<D, const SENSORS: u16> FlowControllerProfile<D, SENSORS> {
    /// Returns the profile determined by `SENSORS` at compile time.
    ///
    /// A profile has either one sensor (MFC) or three sensors (EMFC).
    /// An unsupported count is rejected during constant evaluation, even
    /// when inspecting metadata without an application backend.
    ///
    /// # Examples
    ///
    /// ```
    /// use cip_semiconductor_objects::{FlowControllerProfile, ProfileKind};
    /// const PROFILE: ProfileKind = FlowControllerProfile::<(), 3>::profile_kind();
    /// assert_eq!(PROFILE.device_type(), 0x27);
    /// ```
    ///
    /// ```compile_fail,E0080
    /// use cip_semiconductor_objects::{FlowControllerProfile, ProfileKind};
    /// const INVALID: ProfileKind = FlowControllerProfile::<(), 2>::profile_kind();
    /// ```
    #[must_use]
    pub const fn profile_kind() -> ProfileKind {
        const {
            match SENSORS {
                MFC_SENSOR_INSTANCES => ProfileKind::Mfc,
                EMFC_SENSOR_INSTANCES => ProfileKind::Emfc,
                _ => panic!("FlowControllerProfile SENSORS must be 1 (MFC) or 3 (EMFC)"),
            }
        }
    }

    /// Borrows the underlying device implementation.
    #[must_use]
    pub const fn device(&self) -> &D {
        &self.device
    }

    /// Mutably borrows the underlying device implementation.
    #[must_use]
    pub fn device_mut(&mut self) -> &mut D {
        &mut self.device
    }

    /// Unwraps the underlying device implementation.
    #[must_use]
    pub fn into_device(self) -> D {
        self.device
    }

    /// Returns the immutable capability flags locked at construction.
    #[must_use]
    pub const fn capabilities(&self) -> DeviceCapabilities {
        self.capabilities
    }
}

impl<D: SemiconductorDevice, const SENSORS: u16> FlowControllerProfile<D, SENSORS> {
    /// Tests whether this profile exposes the class (instance zero) or instance.
    /// Dynamic gas slot lookups can invoke the application. Use [`Self::check_instance`]
    /// to distinguish a lookup failure from a missing instance.
    #[must_use]
    pub fn contains_instance(&self, class: u16, instance: u16) -> bool {
        ProfileClasses::contains_instance(self, class, instance)
    }

    /// Checks the same class and instance rules used by explicit services.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::PathDestinationUnknown`] for disabled or unknown classes,
    /// [`CipError::ObjectDoesNotExist`] for absent instances of supported classes
    /// and propagates backend errors while resolving sparse gas calibration tables
    /// (Vol. 1 Ed. 3.37 Table B-1.1).
    pub fn check_instance(&self, class: u16, instance: u16) -> Result<(), CipError> {
        ProfileClasses::check_instance(self, class, instance)
    }

    fn resolve_binding(&self, pair: IoAssemblyPair) -> Result<AssemblyBinding, CipError> {
        AssemblyBinding::resolve(pair, self.capabilities, Self::profile_kind(), || {
            self.device.vendor_assemblies()
        })
    }

    /// Resolves and validates a Poll I/O `(produced, consumed)` assembly pair.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if either assembly ID is unsupported,
    /// has the wrong direction, or mixes `INT` and `REAL` assemblies.
    pub fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        Ok(self.resolve_binding(pair)?.mapping)
    }

    /// Resolves and validates an I/O assembly pair for a specific [`PredefinedConnection`].
    ///
    /// - [`PredefinedConnection::Explicit`] requires an empty pair (`produced: None`, `consumed: None`).
    /// - [`PredefinedConnection::BitStrobe`] enforces `produced <= 8` bytes and `consumed <= 1` byte
    ///   per `DeviceNet` Vol. 3 §3-5.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidParameter`] if `kind` constraints are violated.
    /// - Returns [`CipError::InvalidAttributeValue`] if any assembly ID is unsupported, reversed,
    ///   or mixes `INT` and `REAL`.
    pub fn predefined_mapping(
        &self,
        kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        kind.resolve_mapping(pair, |pair| self.poll_mapping(pair))
    }

    /// Resolves the byte width of an I/O assembly endpoint for `direction` without requiring
    /// the opposite direction to match yet.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `instance` is not a supported assembly
    /// for `direction` under this profile's capabilities.
    pub fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        self.resolve_any_assembly(instance)
            .filter(|entry| entry.direction() == direction)
            .map(|entry| usize::from(entry.endpoint().size()))
            .ok_or(CipError::InvalidAttributeValue)
    }

    /// Returns the format used to read the supervisor's exception status.
    ///
    /// An active standard I/O binding selects its format. Without one, the
    /// profile reads the active `Data_Type` slots and uses [`DataType::Real`]
    /// only when every slot is `REAL`. A mixed configuration uses [`DataType::Int`].
    ///
    /// # Errors
    ///
    /// Propagates any error encountered while probing per-instance `Data_Type` slots.
    pub fn active_representation(&mut self) -> Result<DataType, CipError> {
        self.numeric
            .active_representation(&self.device, self.capabilities, Self::profile_kind())
    }

    /// Opens an I/O connection using `pair`, enforcing INT/REAL exclusion for standard endpoints.
    ///
    /// Pure-vendor and empty pairs increment the open-connection guard without altering
    /// S-series `Data_Type` slots or locking `INT`/`REAL`.
    /// A mixed vendor/standard pair adopts the standard endpoint's format.
    /// [`SupervisorEvent::IoOpened`] is sent only after the binding is committed.
    ///
    /// A `DeviceNet` device using [`ObjectDictionary::try_io_connection_opened`]
    /// manages this lifecycle automatically. When driving the profile directly,
    /// follow each successful open with one [`Self::on_io_close`].
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidAttributeValue`] if the assembly pair is invalid.
    /// - Returns [`CipError::ObjectStateConflict`] if an active standard I/O connection uses
    ///   the opposite numeric representation.
    /// - Returns [`CipError::ResourceUnavailable`] if the reference count for
    ///   standard or untyped connections has reached `u8::MAX`.
    /// - Propagates persistence errors, including [`CipError::ResourceUnavailable`],
    ///   when synchronizing S-series `Data_Type` attributes fails. The profile
    ///   attempts to restore previously written slots and invalidates cached
    ///   values that it could not restore.
    pub fn on_io_open(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        let binding = self.resolve_binding(pair)?;
        let next = self.numeric.with_io_open(binding)?;
        // The first standard connection selects the format. Subsequent
        // compatible connections already share it (Vol. 1 §§6-29.6, 6-39.8.1).
        if let Some(fmt) = binding.format
            && self.numeric.active_io_format().is_none()
        {
            self.numeric.sync_nv(
                &mut self.device,
                self.capabilities,
                Self::profile_kind(),
                fmt,
            )?;
        }
        self.numeric = next;
        self.notify_supervisor(SupervisorEvent::IoOpened);
        Ok(())
    }

    fn notify_supervisor(&mut self, event: SupervisorEvent) {
        // Table 5A-35.12: opening alone never changes state. Lifecycle events
        // have no error response, so a failed read suppresses the transition.
        let next = if event == SupervisorEvent::IoOpened {
            None
        } else {
            self.numeric
                .supervisor
                .resolve(&self.device)
                .ok()
                .and_then(|state| event.target_state(state))
        };
        if let Some(target) = next {
            self.numeric.supervisor = target;
        }
        self.device.supervisor_event_with_state(event, next);
    }

    /// Closes an active I/O connection, releasing the INT/REAL lock when the last standard
    /// connection closes.
    ///
    /// Pair each successful [`Self::on_io_open`] with one close of the same
    /// pair. The profile counts bindings by representation and relies on the
    /// caller to track individual connections. An invalid pair is ignored.
    /// Each registered close emits [`SupervisorEvent::IoClosed`] (Table 5A-35.12).
    pub fn on_io_close(&mut self, pair: IoAssemblyPair) {
        let Ok(binding) = self.resolve_binding(pair) else {
            return;
        };
        if self.numeric.on_io_close(binding) {
            self.notify_supervisor(SupervisorEvent::IoClosed);
        }
    }
}

impl<D: SemiconductorDevice, const SENSORS: u16> ObjectDictionary
    for FlowControllerProfile<D, SENSORS>
{
    fn supports_io_path_config(&self) -> bool {
        true
    }

    fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        Self::resolve_io_assembly_size(self, instance, direction)
    }

    fn validate_io_assemblies(&self, pair: IoAssemblyPair) -> Result<(), CipError> {
        let binding = self.resolve_binding(pair)?;
        self.numeric.with_io_open(binding).map(|_| ())
    }

    fn io_data_received(&mut self) {
        self.notify_supervisor(SupervisorEvent::IoDataReceived);
    }

    fn io_connection_opened(&mut self, pair: IoAssemblyPair) {
        // `validate_io_assemblies` guards openings; ignore NV sync errors on infallible trait method.
        self.on_io_open(pair).ok();
    }

    fn try_io_connection_opened(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.on_io_open(pair)
    }

    fn connection_timed_out(&mut self, instance: u16, action: WatchdogTimeoutAction) {
        self.device.connection_timed_out(instance, action);
        // AutoReset remains Established, so there will be no close event.
        // Other I/O timeout actions deliver IoClosed through the binding hook.
        if action == WatchdogTimeoutAction::AutoReset
            && (connection::INSTANCE_POLL..=connection::INSTANCE_MULTICAST_POLL).contains(&instance)
        {
            self.notify_supervisor(SupervisorEvent::IoTimedOut);
        }
    }

    fn io_connection_closed(&mut self, pair: IoAssemblyPair) {
        self.on_io_close(pair);
    }

    fn product_name(&self) -> &str {
        self.device.product_name()
    }

    fn identity_status(&self) -> IdentityStatus {
        match self.numeric.supervisor.resolve(&self.device) {
            Ok(SupervisorState::SelfTestException | SupervisorState::Abort) => {
                IdentityStatus::MAJOR_RECOVERABLE_FAULT
            }
            Ok(SupervisorState::CriticalFault) => IdentityStatus::MAJOR_UNRECOVERABLE_FAULT,
            Err(_) => IdentityStatus::MINOR_RECOVERABLE_FAULT,
            Ok(_) => IdentityStatus::EMPTY,
        }
    }

    fn reset_application(&mut self, kind: ResetKind) {
        self.try_reset_application(kind).ok();
    }

    fn try_reset_application(&mut self, kind: ResetKind) -> Result<(), CipError> {
        self.numeric.try_reset(
            &mut self.device,
            self.capabilities,
            Self::profile_kind(),
            kind,
        )
    }

    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        ProfileClasses::visit(self, visit);
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        // A missing instance or backend failure must never fall through
        // to a vendor handler. Fallible dispatch preserves the precise error.
        self.try_declares(path, service).unwrap_or(true)
    }

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        ProfileClasses::route(self, request, output)
            .unwrap_or_else(|| Err(CipError::PathDestinationUnknown.into()))
    }

    fn write_io_assembly(&mut self, instance: u16, data: &[u8]) -> Result<(), ExplicitError> {
        self.write_output_assembly(instance, data)
            .map_err(Into::into)
    }
}

impl<D: SemiconductorDevice, const SENSORS: u16> IoAssemblyMap
    for FlowControllerProfile<D, SENSORS>
{
    fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        Self::poll_mapping(self, pair)
    }
}

impl<D: SemiconductorDevice, const SENSORS: u16> RoutedDictionary
    for FlowControllerProfile<D, SENSORS>
{
    fn reserves_class(&self, id: u16) -> bool {
        ProfileClasses::registered(self, id)
    }

    fn try_declares(&self, path: ObjectPath, service: u8) -> Result<bool, CipError> {
        ProfileClasses::try_owns(self, path, service)
    }

    fn dispatch_if_declared(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Option<Result<usize, ExplicitError>> {
        // Route and check extension eligibility in one pass. A failed lookup
        // consumes the request even if a vendor handler claims the attribute.
        ProfileClasses::route_or_extend(self, request, output, |_, _, _| true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ExceptionStatus, IntInputs, IntOutputCommand, IntUpstream, RealInputs, RealOutputCommand,
        RealUpstream, StandardValue, SupervisorCommand, SupervisorEvent, ValveOverride,
        VendorAssemblySpec,
    };

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<FlowControllerProfile<DummyController, 1>>();
        assert_send_sync::<FlowControllerProfile<DummyController, 3>>();
    };

    #[derive(Clone)]
    struct DummyController {
        real_enabled: bool,
        state: SupervisorState,
        int_sp: i16,
        real_sp: f32,
        override_mode: ValveOverride,
        valve_int: i16,
        valve_real: f32,
        pressure: i16,
        temperature: i16,
        fail_int_read: bool,
        events: [Option<SupervisorEvent>; 4],
        event_count: usize,
        reset_seen: Option<ResetKind>,
    }

    impl DummyController {
        fn new(caps: DeviceCapabilities) -> Self {
            Self {
                real_enabled: caps.supports_real(),
                state: SupervisorState::Idle,
                int_sp: 100,
                real_sp: 10.5,
                override_mode: ValveOverride::Normal,
                valve_int: 250,
                valve_real: 25.0,
                pressure: 500,
                temperature: 295,
                fail_int_read: false,
                events: [None; 4],
                event_count: 0,
                reset_seen: None,
            }
        }
    }

    impl SemiconductorDevice for DummyController {
        #[expect(
            clippy::unnecessary_literal_bound,
            reason = "SemiconductorDevice::product_name borrows from self"
        )]
        fn product_name(&self) -> &str {
            "Test-MFC"
        }

        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            if self.fail_int_read {
                return Err(CipError::ResourceUnavailable);
            }
            Ok(IntInputs {
                status: ExceptionStatus::from_bits(0x03),
                flow: 99,
                setpoint: self.int_sp,
                valve: self.valve_int,
                override_mode: self.override_mode,
                upstream: Some(IntUpstream {
                    pressure: self.pressure,
                    temperature: self.temperature,
                }),
            })
        }

        fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
            if let Some(sp) = command.setpoint() {
                self.int_sp = sp;
            }
            if let Some(mode) = command.override_mode() {
                self.override_mode = mode;
            }
            if let Some(v) = command.valve() {
                self.valve_int = v;
            }
            Ok(())
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            if !self.real_enabled {
                return Err(CipError::AttributeNotSupported);
            }
            Ok(RealInputs {
                status: ExceptionStatus::from_bits(0x05),
                flow: 9.75,
                setpoint: self.real_sp,
                valve: self.valve_real,
                override_mode: self.override_mode,
                upstream: Some(RealUpstream {
                    pressure: 101.25,
                    temperature: 23.5,
                }),
            })
        }

        fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
            if !self.real_enabled {
                return Err(CipError::AttributeNotSupported);
            }
            if let Some(sp) = command.setpoint() {
                self.real_sp = sp;
            }
            if let Some(mode) = command.override_mode() {
                self.override_mode = mode;
            }
            if let Some(v) = command.valve() {
                self.valve_real = v;
            }
            Ok(())
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            Ok(self.state)
        }

        fn supervisor_event(&mut self, event: SupervisorEvent) {
            if self.event_count < self.events.len() {
                self.events[self.event_count] = Some(event);
                self.event_count += 1;
            }
        }

        fn supervisor_command(&mut self, _command: SupervisorCommand) -> Result<(), CipError> {
            Ok(())
        }

        fn reset_application(&mut self, kind: ResetKind) {
            self.reset_seen = Some(kind);
        }
    }

    #[test]
    fn assembly_class0_and_size_attributes_reflect_capabilities() {
        let mut out = [0u8; 32];

        let caps = DeviceCapabilities::mfc().without_actuator();
        let mut basic = FlowControllerProfile::<_, 1>::new(DummyController::new(caps), caps);
        assert_eq!(
            basic.dispatch(Request::get_attribute(0x04, 0, 1), &mut out),
            Ok(2)
        );
        // Vol. 1 Ed. 3.37 Table 5A-5.3 assigns Assembly revision 3.
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 3);
        basic
            .dispatch(Request::get_attribute(0x04, 0, 2), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 19);
        basic
            .dispatch(Request::get_attribute(0x04, 0, 3), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 4);

        let int_only = DeviceCapabilities::mfc().without_actuator().without_real();
        let mut basic_int =
            FlowControllerProfile::<_, 1>::new(DummyController::new(int_only), int_only);
        basic_int
            .dispatch(Request::get_attribute(0x04, 0, 2), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 7);
        basic_int
            .dispatch(Request::get_attribute(0x04, 0, 3), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 2);

        let emfc_caps = DeviceCapabilities::emfc().with_real();
        let mut emfc =
            FlowControllerProfile::<_, 3>::new(DummyController::new(emfc_caps), emfc_caps);
        emfc.dispatch(Request::get_attribute(0x04, 0, 2), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 23);
        emfc.dispatch(Request::get_attribute(0x04, 0, 3), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 10);

        emfc.dispatch(Request::get_attribute(0x04, 23, 4), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 13);

        assert_eq!(
            emfc.dispatch(Request::set_attribute(0x04, 23, 4, &[13, 0]), &mut out),
            Err(ExplicitError::from(CipError::ServiceNotSupported))
        );
        assert_eq!(
            emfc.dispatch(Request::set_attribute(0x04, 20, 4, &[5, 0]), &mut out),
            Err(ExplicitError::from(CipError::AttributeNotSettable))
        );
    }

    #[test]
    fn io_mutual_exclusion_class_ids_and_predefined_explicit_precedence() {
        let caps = DeviceCapabilities::mfc_with_actuator().with_real();
        let mut mfc = FlowControllerProfile::<_, 1>::new(DummyController::new(caps), caps);
        let mut classes = [0u16; 8];
        let mut count = 0;
        mfc.for_each_class_id(&mut |id| {
            classes[count] = id;
            count += 1;
        });
        assert_eq!(&classes[..count], &[0x04, 0x30, 0x31, 0x32, 0x33]);

        // Predefined Explicit rejects unknown non-empty pairs with InvalidParameter first.
        assert_eq!(
            mfc.predefined_mapping(PredefinedConnection::Explicit, IoAssemblyPair::EMPTY),
            Ok(IoMapping::EMPTY)
        );
        assert_eq!(
            mfc.predefined_mapping(
                PredefinedConnection::Explicit,
                IoAssemblyPair::new(Some(999), None)
            ),
            Err(CipError::InvalidParameter)
        );
        assert_eq!(
            mfc.predefined_mapping(
                PredefinedConnection::BitStrobe,
                IoAssemblyPair::new(Some(18), None)
            ),
            Err(CipError::InvalidParameter)
        );
        assert_eq!(
            mfc.predefined_mapping(
                PredefinedConnection::BitStrobe,
                IoAssemblyPair::new(Some(2), Some(7))
            ),
            Err(CipError::InvalidParameter)
        );

        let int_pair = IoAssemblyPair::new(Some(2), Some(7));
        let real_pair = IoAssemblyPair::new(Some(14), Some(19));
        mfc.validate_io_assemblies(int_pair).unwrap();
        mfc.io_connection_opened(int_pair);

        assert_eq!(
            mfc.validate_io_assemblies(real_pair),
            Err(CipError::ObjectStateConflict)
        );
        mfc.validate_io_assemblies(IoAssemblyPair::new(Some(6), Some(8)))
            .unwrap();

        let mut out = [0u8; 8];
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(0x31, 1, 3, &[DataType::Real.as_u8()]),
                &mut out,
            ),
            Err(ExplicitError::from(CipError::ObjectStateConflict))
        );

        mfc.io_connection_closed(int_pair);
        mfc.validate_io_assemblies(real_pair).unwrap();
    }

    #[test]
    fn int_inputs_failure_propagates_to_explicit_and_assembly_reads() {
        let caps = DeviceCapabilities::mfc();
        let mut mfc = FlowControllerProfile::<_, 1>::new(DummyController::new(caps), caps);
        mfc.device_mut().fail_int_read = true;
        let mut out = [0u8; 8];

        assert_eq!(
            mfc.dispatch(Request::get_attribute(0x04, 2, 3), &mut out),
            Err(ExplicitError::from(CipError::ResourceUnavailable))
        );
        assert_eq!(
            mfc.dispatch(Request::get_attribute(0x31, 1, 6), &mut out),
            Err(ExplicitError::from(CipError::ResourceUnavailable))
        );
        assert_eq!(
            mfc.dispatch(Request::get_attribute(0x30, 1, 12), &mut out),
            Err(ExplicitError::from(CipError::ResourceUnavailable))
        );
    }

    #[test]
    fn supervisor_state_blocks_output_writes_when_faulted_or_aborted() {
        let caps = DeviceCapabilities::mfc_with_actuator();
        let mut mfc = FlowControllerProfile::<_, 1>::new(DummyController::new(caps), caps);
        let mut out = [0u8; 8];

        mfc.dispatch(
            Request::set_attribute(0x33, 1, 6, &500i16.to_le_bytes()),
            &mut out,
        )
        .unwrap();
        assert_eq!(mfc.device().int_sp, 500);

        mfc.device_mut().state = SupervisorState::Abort;
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(0x33, 1, 6, &600i16.to_le_bytes()),
                &mut out,
            ),
            Err(ExplicitError::from(CipError::DeviceStateConflict))
        );
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(0x04, 8, 3, &[1, 0x10, 0x00]),
                &mut out,
            ),
            Err(ExplicitError::from(CipError::DeviceStateConflict))
        );
        assert_eq!(
            mfc.identity_status(),
            IdentityStatus::MAJOR_RECOVERABLE_FAULT
        );

        mfc.device_mut().state = SupervisorState::Executing;
        mfc.dispatch(
            Request::set_attribute(0x04, 8, 3, &[ValveOverride::Open.as_u8(), 0x10, 0x00]),
            &mut out,
        )
        .unwrap();
        assert_eq!(mfc.device().override_mode, ValveOverride::Open);
        assert_eq!(mfc.device().int_sp, 0x0010);
    }

    #[test]
    fn emfc_atomic_upstream_assembly21_and_sensor2_sensor3() {
        let caps = DeviceCapabilities::emfc();
        let mut emfc = FlowControllerProfile::<_, 3>::new(DummyController::new(caps), caps);
        let mut out = [0u8; 16];

        let len = emfc
            .dispatch(Request::get_attribute(0x04, 21, 3), &mut out)
            .unwrap();
        assert_eq!(len, 7);
        assert_eq!(out[0], 0x03);
        assert_eq!(i16::from_le_bytes([out[1], out[2]]), 99);
        assert_eq!(i16::from_le_bytes([out[3], out[4]]), 500);
        assert_eq!(i16::from_le_bytes([out[5], out[6]]), 295);

        emfc.dispatch(Request::get_attribute(0x31, 2, 6), &mut out)
            .unwrap();
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 500);

        emfc.dispatch(Request::get_attribute(0x31, 3, 6), &mut out)
            .unwrap();
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 295);
    }

    #[test]
    fn real_output_assembly_readback_rejects_non_finite_setpoint() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut emfc = FlowControllerProfile::<_, 3>::new(DummyController::new(caps), caps);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            emfc.device_mut().real_sp = bad;
            for inst in [19u16, 20] {
                let mut out = [0xAA; 8];
                assert_eq!(
                    emfc.dispatch(Request::get_attribute(0x04, inst, 3), &mut out),
                    Err(ExplicitError::from(CipError::InvalidAttributeValue))
                );
                assert_eq!(out, [0xAA; 8]);
            }
        }
    }

    struct VendorApp {
        inner: DummyController,
        specs: [VendorAssemblySpec; 4],
        cmd_mode: u8,
        cmd_sp: f32,
        nv_datatype_writes: usize,
    }

    impl VendorApp {
        fn new() -> Self {
            let caps = DeviceCapabilities::emfc().with_real();
            Self {
                inner: DummyController::new(caps),
                specs: [
                    VendorAssemblySpec::try_new(0x64, IoDirection::Produced, 32).unwrap(),
                    VendorAssemblySpec::try_new(0x65, IoDirection::Consumed, 5).unwrap(),
                    VendorAssemblySpec::try_new(0x66, IoDirection::Produced, 20).unwrap(),
                    // Duplicate instance ID 0x64 must not double-count in Class 0 Num Instances.
                    VendorAssemblySpec::try_new(0x64, IoDirection::Produced, 32).unwrap(),
                ],
                cmd_mode: 0,
                cmd_sp: 0.0,
                nv_datatype_writes: 0,
            }
        }
    }

    impl SemiconductorDevice for VendorApp {
        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            self.inner.int_inputs()
        }

        fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
            self.inner.apply_int_outputs(command)
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            self.inner.real_inputs()
        }

        fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
            self.inner.apply_real_outputs(command)
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            self.inner.read_standard(path)
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            if path.attribute == Some(attr::sensor::DATA_TYPE) {
                self.nv_datatype_writes += 1;
            }
            self.inner.write_standard(path, value)
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            self.inner.supervisor_state()
        }

        fn vendor_assemblies(&self) -> &[VendorAssemblySpec] {
            &self.specs
        }

        fn read_vendor_assembly(
            &self,
            instance: u16,
            output: &mut [u8],
        ) -> Result<usize, CipError> {
            match instance {
                0x64 => {
                    for (idx, chunk) in output[..32].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let idx = u16::try_from(idx).expect("32-byte chunk count fits u16");
                        chunk.copy_from_slice(&(f32::from(idx) + 1.5).to_le_bytes());
                    }
                    Ok(32)
                }
                0x65 => {
                    output[0] = self.cmd_mode;
                    output[1..5].copy_from_slice(&self.cmd_sp.to_le_bytes());
                    Ok(5)
                }
                0x66 => {
                    for (idx, chunk) in output[..20].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let idx = u16::try_from(idx).expect("20-byte chunk count fits u16");
                        chunk.copy_from_slice(&(f32::from(idx) + 10.25).to_le_bytes());
                    }
                    Ok(20)
                }
                _ => Err(CipError::ObjectDoesNotExist),
            }
        }

        fn write_vendor_assembly(&mut self, instance: u16, data: &[u8]) -> Result<(), CipError> {
            if instance != 0x65 {
                return Err(CipError::ObjectDoesNotExist);
            }
            let sp = f32::from_le_bytes([data[1], data[2], data[3], data[4]]);
            if !sp.is_finite() {
                return Err(CipError::InvalidAttributeValue);
            }
            self.cmd_mode = data[0];
            self.cmd_sp = sp;
            Ok(())
        }
    }

    #[test]
    fn vendor_assemblies_deduplicate_class0_and_support_read_write() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut emfc = FlowControllerProfile::<_, 3>::new(VendorApp::new(), caps);
        let mut out = [0u8; 64];

        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 0, 2), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 0x66);
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 0, 3), &mut out),
            Ok(2)
        );
        // 10 standard + 3 distinct vendor (duplicate 0x64 ignored) = 13.
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 13);

        assert_eq!(
            emfc.resolve_io_assembly_size(0x64, IoDirection::Produced),
            Ok(32)
        );
        assert_eq!(
            emfc.resolve_io_assembly_size(0x65, IoDirection::Consumed),
            Ok(5)
        );
        assert_eq!(
            emfc.resolve_io_assembly_size(0x66, IoDirection::Produced),
            Ok(20)
        );
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 0x64, 4), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 32);
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 0x64, 3), &mut out),
            Ok(32)
        );
        assert_eq!(
            f32::from_le_bytes([out[0], out[1], out[2], out[3]]).to_bits(),
            1.5f32.to_bits()
        );
        assert_eq!(
            f32::from_le_bytes([out[28], out[29], out[30], out[31]]).to_bits(),
            8.5f32.to_bits()
        );

        assert_eq!(
            emfc.dispatch(Request::set_attribute(0x04, 0x64, 3, &[0; 32]), &mut out),
            Err(ExplicitError::from(CipError::ServiceNotSupported))
        );
        let mut cmd = [0u8; 5];
        cmd[0] = 0x15;
        cmd[1..5].copy_from_slice(&42.25f32.to_le_bytes());
        assert_eq!(
            emfc.dispatch(Request::set_attribute(0x04, 0x65, 3, &cmd), &mut out),
            Ok(0)
        );
        assert_eq!(emfc.device().cmd_mode, 0x15);
        assert_eq!(emfc.device().cmd_sp.to_bits(), 42.25f32.to_bits());
    }

    #[test]
    fn invalid_close_cannot_release_an_untyped_binding() {
        let mut profile =
            FlowControllerProfile::<_, 3>::new(VendorApp::new(), DeviceCapabilities::emfc());
        let vendor = IoAssemblyPair::new(Some(100), Some(101));
        profile.on_io_open(vendor).unwrap();
        profile.on_io_close(IoAssemblyPair::new(Some(101), Some(100)));
        let format = [DataType::Int.as_u8()];
        let request = Request::set_attribute(0x31, 1, 3, &format);
        assert_eq!(
            profile.dispatch(request, &mut []),
            Err(CipError::ObjectStateConflict.into())
        );
        profile.on_io_close(vendor);
        assert_eq!(profile.dispatch(request, &mut []), Ok(0));
    }

    #[test]
    fn representable_binding_limit_is_checked_before_nv_writes() {
        let int = IoAssemblyPair::new(Some(2), Some(7));
        let real = IoAssemblyPair::new(Some(14), Some(19));
        let mut profile =
            FlowControllerProfile::<_, 3>::new(VendorApp::new(), DeviceCapabilities::emfc());
        for _ in 0..u8::MAX {
            profile.on_io_open(int).unwrap();
        }
        let before = profile.device().nv_datatype_writes;
        assert_eq!(
            before, 5,
            "only the first binding synchronizes the five EMFC slots"
        );
        assert_eq!(
            profile.validate_io_assemblies(int),
            Err(CipError::ResourceUnavailable)
        );
        assert_eq!(profile.on_io_open(int), Err(CipError::ResourceUnavailable));
        assert_eq!(profile.device().nv_datatype_writes, before);
        for _ in 1..u8::MAX {
            profile.on_io_close(int);
        }
        assert_eq!(
            profile.validate_io_assemblies(real),
            Err(CipError::ObjectStateConflict)
        );
        profile.on_io_close(int);
        assert_eq!(profile.validate_io_assemblies(real), Ok(()));
    }

    #[test]
    fn pure_vendor_poll_preserves_int_datatype_and_allows_concurrent_standard_io() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut emfc = FlowControllerProfile::<_, 3>::new(VendorApp::new(), caps);
        let mut out = [0u8; 8];

        let vendor_pair = IoAssemblyPair::new(Some(0x64), Some(0x65));
        let int_cos = IoAssemblyPair::new(Some(2), None);
        let real_poll = IoAssemblyPair::new(Some(14), Some(19));

        let mapping = emfc.poll_mapping(vendor_pair).unwrap();
        assert_eq!(
            (
                mapping.produced.map(devicenet_core::AssemblyEndpoint::size),
                mapping.consumed.map(devicenet_core::AssemblyEndpoint::size),
            ),
            (Some(32), Some(5))
        );

        // Opening pure-vendor Poll on a REAL-capable device keeps RAM Data_Type = INT and skips NV writes.
        emfc.on_io_open(vendor_pair).unwrap();
        assert_eq!(emfc.device().nv_datatype_writes, 0);
        assert_eq!(emfc.active_representation(), Ok(DataType::Int));
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 1, 3), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], DataType::Int.as_u8());

        // Concurrent standard INT connection succeeds, locks INT, then releases lock on close.
        emfc.validate_io_assemblies(int_cos).unwrap();
        emfc.on_io_open(int_cos).unwrap();
        assert_eq!(
            emfc.validate_io_assemblies(real_poll),
            Err(CipError::ObjectStateConflict)
        );
        emfc.on_io_close(int_cos);
        emfc.validate_io_assemblies(real_poll).unwrap();
        emfc.on_io_close(vendor_pair);

        // Mixed vendor + standard REAL 19 binds cleanly and syncs NV Data_Type.
        let mixed_pair = IoAssemblyPair::new(Some(0x64), Some(19));
        let mixed = emfc.poll_mapping(mixed_pair).unwrap();
        assert_eq!(
            (
                mixed.produced.map(devicenet_core::AssemblyEndpoint::size),
                mixed.consumed.map(devicenet_core::AssemblyEndpoint::size),
            ),
            (Some(32), Some(4))
        );
        emfc.on_io_open(mixed_pair).unwrap();
        assert_eq!(emfc.active_representation(), Ok(DataType::Real));
        assert!(
            emfc.device().nv_datatype_writes > 0,
            "standard endpoint must sync NV Data_Type"
        );
        emfc.on_io_close(mixed_pair);
    }

    #[test]
    fn try_io_connection_opened_and_try_reset_propagate_store_operation_failure() {
        struct NvFailDevice {
            inner: DummyController,
            fail_nv: bool,
        }

        impl SemiconductorDevice for NvFailDevice {
            fn int_inputs(&self) -> Result<IntInputs, CipError> {
                self.inner.int_inputs()
            }

            fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
                self.inner.apply_int_outputs(command)
            }

            fn real_inputs(&self) -> Result<RealInputs, CipError> {
                self.inner.real_inputs()
            }

            fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
                self.inner.apply_real_outputs(command)
            }

            fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
                self.inner.supervisor_state()
            }

            fn supervisor_event(&mut self, event: SupervisorEvent) {
                self.inner.supervisor_event(event);
            }

            fn write_standard(
                &mut self,
                path: ObjectPath,
                value: StandardValue,
            ) -> Result<(), CipError> {
                if path.attribute == Some(attr::sensor::DATA_TYPE) && self.fail_nv {
                    return Err(CipError::StoreOperationFailure);
                }
                self.inner.write_standard(path, value)
            }

            fn reset_application(&mut self, kind: ResetKind) {
                self.inner.reset_application(kind);
            }
        }

        let caps = DeviceCapabilities::emfc().with_real();
        let mut profile = FlowControllerProfile::<_, 3>::new(
            NvFailDevice {
                inner: DummyController::new(caps),
                fail_nv: true,
            },
            caps,
        );
        let real_pair = IoAssemblyPair::new(Some(14), Some(19));

        assert_eq!(
            profile.try_io_connection_opened(real_pair),
            Err(CipError::StoreOperationFailure)
        );
        assert_eq!(profile.device().inner.event_count, 0);
        // Since NV write failed before committing RAM lock, INT assembly remains valid.
        profile
            .validate_io_assemblies(IoAssemblyPair::new(Some(2), Some(7)))
            .unwrap();

        assert_eq!(
            profile.try_reset_application(ResetKind::RestoreDefaults),
            Err(CipError::StoreOperationFailure)
        );
        assert_eq!(
            profile.device().inner.reset_seen,
            Some(ResetKind::RestoreDefaults)
        );

        profile.device_mut().fail_nv = false;
        assert_eq!(profile.try_io_connection_opened(real_pair), Ok(()));
        assert_eq!(profile.active_representation(), Ok(DataType::Real));
        assert_eq!(
            profile.try_reset_application(ResetKind::RestoreDefaults),
            Ok(())
        );
        assert_eq!(profile.active_representation(), Ok(DataType::Int));
    }

    #[test]
    fn real_profile_dispatch_and_assembly_canonicalize_negative_zero() {
        struct NegZeroDevice;

        impl SemiconductorDevice for NegZeroDevice {
            fn int_inputs(&self) -> Result<IntInputs, CipError> {
                Ok(IntInputs::default())
            }

            fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
                Ok(())
            }

            fn real_inputs(&self) -> Result<RealInputs, CipError> {
                Ok(RealInputs {
                    status: ExceptionStatus::from_bits(0x01),
                    flow: -0.0,
                    setpoint: -0.0,
                    valve: -0.0,
                    override_mode: ValveOverride::Normal,
                    upstream: Some(RealUpstream {
                        pressure: -0.0,
                        temperature: -0.0,
                    }),
                })
            }
        }

        let caps = DeviceCapabilities::emfc().with_real();
        let mut profile = FlowControllerProfile::<_, 3>::new(NegZeroDevice, caps);
        let mut neg_img = [0u8; 16];
        let mut pos_img = [0u8; 16];

        let n1 = profile.read_input_assembly(18, &mut neg_img).unwrap();
        assert_eq!(n1, 14);
        assert_eq!(&neg_img[1..5], &0.0f32.to_le_bytes());
        assert_eq!(&neg_img[5..9], &0.0f32.to_le_bytes());
        assert_eq!(neg_img[9], ValveOverride::Normal.as_u8());
        assert_eq!(&neg_img[10..14], &0.0f32.to_le_bytes());

        let n2 = profile
            .dispatch(Request::get_attribute(0x04, 23, 3), &mut pos_img)
            .unwrap();
        assert_eq!(n2, 13);
        assert_eq!(&pos_img[1..5], &0.0f32.to_le_bytes());
        assert_eq!(&pos_img[5..9], &0.0f32.to_le_bytes());
        assert_eq!(&pos_img[9..13], &0.0f32.to_le_bytes());

        profile
            .dispatch(
                Request::set_attribute(0x31, 1, 3, &[DataType::Real.as_u8()]),
                &mut [],
            )
            .unwrap();
        let n3 = profile
            .dispatch(Request::get_attribute(0x31, 1, 6), &mut neg_img)
            .unwrap();
        assert_eq!(n3, 4);
        assert_eq!(&neg_img[..4], &0.0f32.to_le_bytes());
    }

    #[test]
    fn flow_controller_routes_watchdog_and_delete_without_unlocking_live_io() {
        #[derive(Default)]
        struct App {
            timed_out: Option<(u16, WatchdogTimeoutAction)>,
        }

        impl SemiconductorDevice for App {
            fn int_inputs(&self) -> Result<IntInputs, CipError> {
                Ok(IntInputs::default())
            }
            fn apply_int_outputs(&mut self, _: IntOutputCommand) -> Result<(), CipError> {
                Ok(())
            }
            fn connection_timed_out(&mut self, instance: u16, action: WatchdogTimeoutAction) {
                self.timed_out = Some((instance, action));
            }
        }

        let mut node = crate::FlowController::<App, 3>::new(App::default());
        let int = IoAssemblyPair::new(Some(2), Some(7));
        let second = IoAssemblyPair::new(Some(6), None);
        let real = IoAssemblyPair::new(Some(14), Some(19));
        let get_state = Request::get_attribute(0x30, 1, 11);
        let mut state = [0];
        node.try_io_connection_opened(int).unwrap();
        node.try_io_connection_opened(second).unwrap();
        node.io_data_received();
        // Table 5A-35.12 covers I/O loss only. Explicit timeout still
        // reaches the product's generic watchdog callback.
        node.connection_timed_out(1, WatchdogTimeoutAction::AutoDelete);
        assert_eq!(
            node.app().timed_out,
            Some((1, WatchdogTimeoutAction::AutoDelete))
        );
        node.dispatch(get_state, &mut state).unwrap();
        assert_eq!(state, [SupervisorState::Executing.as_u8()]);

        node.connection_timed_out(2, WatchdogTimeoutAction::AutoReset);
        assert_eq!(
            node.app().timed_out,
            Some((2, WatchdogTimeoutAction::AutoReset))
        );
        node.dispatch(get_state, &mut state).unwrap();
        assert_eq!(state, [SupervisorState::Idle.as_u8()]);
        assert_eq!(
            node.validate_io_assemblies(real),
            Err(CipError::ObjectStateConflict)
        );
        node.io_data_received();
        node.dispatch(get_state, &mut state).unwrap();
        assert_eq!(state, [SupervisorState::Executing.as_u8()]);

        node.io_connection_closed(second);
        node.dispatch(get_state, &mut state).unwrap();
        assert_eq!(state, [SupervisorState::Idle.as_u8()]);
        assert_eq!(
            node.validate_io_assemblies(real),
            Err(CipError::ObjectStateConflict)
        );
        node.io_connection_closed(int);
        assert_eq!(node.validate_io_assemblies(real), Ok(()));
    }

    #[test]
    fn expanded_detail_controls_the_summary_of_every_standard_input() {
        struct App {
            fail_warning: bool,
        }
        impl SemiconductorDevice for App {
            fn int_inputs(&self) -> Result<IntInputs, CipError> {
                Ok(IntInputs {
                    status: ExceptionStatus::from_bits(0xFF),
                    upstream: Some(IntUpstream::default()),
                    ..IntInputs::default()
                })
            }

            fn real_inputs(&self) -> Result<RealInputs, CipError> {
                Ok(RealInputs {
                    status: ExceptionStatus::from_bits(0x80),
                    upstream: Some(RealUpstream::default()),
                    ..RealInputs::default()
                })
            }

            fn apply_int_outputs(&mut self, _: IntOutputCommand) -> Result<(), CipError> {
                Ok(())
            }

            fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
                match (path.class, path.attribute) {
                    (0x30, Some(13)) => Ok(StandardValue::ExceptionDetail(
                        crate::ExceptionDetail::emfc([1, 0], [1, 0x30], 0xFF),
                    )),
                    (0x30, Some(14)) if self.fail_warning => Err(CipError::ResourceUnavailable),
                    (0x30, Some(14)) => Ok(StandardValue::ExceptionDetail(
                        crate::ExceptionDetail::emfc([0xA0, 0x82], [2, 0], 0xFF),
                    )),
                    _ => Err(CipError::AttributeNotSupported),
                }
            }
        }
        // Tables 5A-35.4, 6-29.10 and 6-39.10. Warning-only alarm bits and
        // reserved common bits do not contribute. Only MFC has manufacturer flags.
        fn check<const N: u16>(caps: DeviceCapabilities, instances: &[u16], expected: u8) {
            let mut profile = FlowControllerProfile::<_, N>::new(
                App {
                    fail_warning: false,
                },
                caps,
            );
            let mut out = [0; 16];
            let status = Request::get_attribute(0x30, 1, 12);
            assert_eq!(profile.dispatch(status, &mut out), Ok(1));
            assert_eq!(out[0], expected);
            for &instance in instances {
                let get = Request::get_attribute(4, instance, 3);
                profile.dispatch(get, &mut out).unwrap();
                assert_eq!(out[0], expected, "Assembly {instance}");
            }
            profile.device_mut().fail_warning = true;
            for &instance in instances {
                out.fill(0xAA);
                assert_eq!(
                    profile.read_input_assembly(instance, &mut out),
                    Err(CipError::ResourceUnavailable)
                );
                assert_eq!(out, [0xAA; 16]);
            }
        }
        check::<1>(
            DeviceCapabilities::mfc().with_extended_exception(),
            &[2, 6, 14, 18],
            0xE5,
        );
        check::<3>(DeviceCapabilities::emfc(), &[2, 6, 14, 18, 21, 23], 0xA1);
    }

    #[test]
    fn every_io_deletion_notifies_supervisor_but_only_last_unlocks_format() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut emfc = FlowControllerProfile::<_, 3>::new(DummyController::new(caps), caps);
        let pair1 = IoAssemblyPair::new(Some(14), Some(19));
        let pair2 = IoAssemblyPair::new(Some(18), None);

        emfc.io_connection_opened(pair1);
        emfc.io_connection_opened(pair2);
        assert_eq!(emfc.device().event_count, 2);

        emfc.io_connection_closed(pair1);
        assert_eq!(emfc.device().event_count, 3);
        assert_eq!(emfc.device().events[2], Some(SupervisorEvent::IoClosed));
        assert_eq!(emfc.numeric.active_io_format(), Some(DataType::Real));
        emfc.io_connection_closed(pair2);
        assert_eq!(emfc.device().event_count, 4);
        assert_eq!(emfc.device().events[3], Some(SupervisorEvent::IoClosed));
        assert_eq!(emfc.numeric.active_io_format(), None);
        emfc.io_connection_closed(pair2);
        assert_eq!(emfc.device().event_count, 4);
    }

    struct MidFailNvDevice {
        inner: DummyController,
        nv_formats: [u8; 5],
        sensor2_error: Option<CipError>,
        fail_rollback: bool,
        sensor1_writes: usize,
    }

    impl MidFailNvDevice {
        fn slot(class: u16, instance: u16) -> Option<usize> {
            match (class, instance) {
                (0x31, 1) => Some(0),
                (0x31, 2) => Some(1),
                (0x31, 3) => Some(2),
                (0x32, 1) => Some(3),
                (0x33, 1) => Some(4),
                _ => None,
            }
        }
    }

    impl SemiconductorDevice for MidFailNvDevice {
        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            self.inner.int_inputs()
        }

        fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
            self.inner.apply_int_outputs(command)
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            self.inner.real_inputs()
        }

        fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
            self.inner.apply_real_outputs(command)
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            self.inner.supervisor_state()
        }

        fn supervisor_event(&mut self, event: SupervisorEvent) {
            self.inner.supervisor_event(event);
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            if path.attribute == Some(attr::sensor::DATA_TYPE)
                && let Some(idx) = Self::slot(path.class, path.instance)
            {
                return Ok(StandardValue::Usint(self.nv_formats[idx]));
            }
            self.inner.read_standard(path)
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            if path.attribute == Some(attr::sensor::DATA_TYPE)
                && let (Some(idx), StandardValue::Usint(raw)) =
                    (Self::slot(path.class, path.instance), &value)
            {
                let raw = *raw;
                if idx == 1
                    && let Some(error) = self.sensor2_error
                {
                    return Err(error);
                }
                if idx == 0 {
                    self.sensor1_writes += 1;
                    if self.fail_rollback && raw == DataType::Int.as_u8() {
                        return Err(CipError::StoreOperationFailure);
                    }
                }
                self.nv_formats[idx] = raw;
                return Ok(());
            }
            self.inner.write_standard(path, value)
        }
    }

    #[test]
    fn on_io_open_does_not_overwrite_an_unreadable_nv_format() {
        let caps = DeviceCapabilities::emfc();
        let mut profile = FlowControllerProfile::<_, 3>::new(
            MidFailNvDevice {
                inner: DummyController::new(caps),
                nv_formats: [0xc3, 0xc3, 0xc3, 0xc3, 0xff],
                sensor2_error: None,
                fail_rollback: false,
                sensor1_writes: 0,
            },
            caps,
        );
        let pair = IoAssemblyPair::new(Some(14), Some(19));
        assert_eq!(
            profile.on_io_open(pair),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(profile.device().sensor1_writes, 0);
        assert_eq!(profile.device().inner.event_count, 0);
        assert_eq!(profile.device().nv_formats[4], 0xff);
        profile.device_mut().nv_formats[4] = 0xc3;
        assert_eq!(profile.on_io_open(pair), Ok(()));
        assert_eq!(profile.device().sensor1_writes, 1);
        assert_eq!(profile.device().nv_formats, [0xca; 5]);
    }

    #[test]
    fn busy_second_nv_slot_rolls_back_changed_values_and_skips_equal_slots() {
        let caps = DeviceCapabilities::emfc();
        let mut profile = FlowControllerProfile::<_, 3>::new(
            MidFailNvDevice {
                inner: DummyController::new(caps),
                nv_formats: [0xc3; 5],
                sensor2_error: Some(CipError::ResourceUnavailable),
                fail_rollback: false,
                sensor1_writes: 0,
            },
            caps,
        );
        let pair = IoAssemblyPair::new(Some(14), Some(19));
        assert_eq!(profile.on_io_open(pair), Err(CipError::ResourceUnavailable));
        assert_eq!(profile.device().sensor1_writes, 2);
        assert_eq!(profile.device().nv_formats, [0xc3; 5]);
        assert_eq!(profile.device().inner.event_count, 0);
        profile
            .validate_io_assemblies(IoAssemblyPair::new(Some(2), Some(7)))
            .unwrap();

        // Both the failed attempt and its compensation skip the first slot.
        profile.device_mut().nv_formats[0] = 0xca;
        assert_eq!(profile.on_io_open(pair), Err(CipError::ResourceUnavailable));
        assert_eq!(profile.device().sensor1_writes, 2);
        assert_eq!(profile.device().nv_formats[0], 0xca);
        profile.device_mut().sensor2_error = None;
        profile.on_io_open(pair).unwrap();
        assert_eq!(profile.device().sensor1_writes, 2);
        assert_eq!(profile.device().nv_formats, [0xca; 5]);
        assert_eq!(profile.device().inner.event_count, 1);
    }

    #[test]
    fn on_io_open_rolls_back_prior_nv_slots_on_mid_loop_failure() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut profile = FlowControllerProfile::<_, 3>::new(
            MidFailNvDevice {
                inner: DummyController::new(caps),
                nv_formats: [DataType::Int.as_u8(); 5],
                sensor2_error: Some(CipError::StoreOperationFailure),
                fail_rollback: false,
                sensor1_writes: 0,
            },
            caps,
        );
        let real_pair = IoAssemblyPair::new(Some(14), Some(19));

        assert_eq!(
            profile.on_io_open(real_pair),
            Err(CipError::StoreOperationFailure),
            "mid-loop NV write failure on 0x31/2/3 must abort on_io_open"
        );
        assert_eq!(
            profile.device().sensor1_writes,
            2,
            "0x31/1/3 must be written to REAL and then rolled back to INT"
        );
        assert_eq!(
            profile.device().nv_formats[0],
            DataType::Int.as_u8(),
            "0x31/1/3 must be rolled back to INT on the device"
        );
        assert_eq!(
            profile.device().inner.event_count,
            0,
            "failed on_io_open must not emit IoOpened"
        );
        assert_eq!(
            profile.active_representation(),
            Ok(DataType::Int),
            "active representation must remain INT after rollback"
        );

        let mut out = [0u8; 4];
        assert_eq!(
            profile.dispatch(Request::get_attribute(0x31, 1, 3), &mut out),
            Ok(1),
            "GET 0x31/1/3 must succeed after rollback"
        );
        assert_eq!(
            out[0],
            DataType::Int.as_u8(),
            "GET 0x31/1/3 must report INT after rollback"
        );

        // If rollback itself fails, cache for 0x31/1/3 must be invalidated instead of staying stale.
        profile.device_mut().fail_rollback = true;
        assert_eq!(
            profile.on_io_open(real_pair),
            Err(CipError::StoreOperationFailure),
            "mid-loop NV failure still returns StoreOperationFailure when rollback fails"
        );
        assert_eq!(
            profile.device().nv_formats[0],
            DataType::Real.as_u8(),
            "failed rollback leaves 0x31/1/3 at REAL in NV"
        );
        assert_eq!(
            profile.dispatch(Request::get_attribute(0x31, 1, 3), &mut out),
            Ok(1),
            "GET 0x31/1/3 must re-probe NV after failed rollback"
        );
        assert_eq!(
            out[0],
            DataType::Real.as_u8(),
            "invalidated cache must observe true NV REAL value rather than stale INT"
        );
    }

    #[test]
    fn active_static_output_assembly_blocks_explicit_set_but_allows_cyclic_io_and_get() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut profile = FlowControllerProfile::<_, 3>::new(VendorApp::new(), caps);
        let mut out = [0u8; 8];

        // Open standard INT (2, 7): explicit SET 0x04/7/3 -> 0x0C, while 0x04/8/3 remains writable,
        // GET 0x04/7/3 still works, and cyclic write_output_assembly(7, ...) still works.
        let int_7 = IoAssemblyPair::new(Some(2), Some(7));
        profile.on_io_open(int_7).unwrap();
        assert_eq!(
            profile.dispatch(
                Request::set_attribute(0x04, 7, 3, &123i16.to_le_bytes()),
                &mut out
            ),
            Err(ExplicitError::from(CipError::ObjectStateConflict))
        );
        assert_eq!(
            profile.dispatch(
                Request::set_attribute(0x04, 8, 3, &[ValveOverride::Hold.as_u8(), 10, 0]),
                &mut out
            ),
            Ok(0)
        );
        assert_eq!(profile.device().inner.int_sp, 10);
        // Cyclic I/O writes via ObjectDictionary::write_io_assembly still succeed while active.
        assert_eq!(profile.write_io_assembly(7, &456i16.to_le_bytes()), Ok(()));
        assert_eq!(profile.device().inner.int_sp, 456);
        assert_eq!(
            profile.write_output_assembly(7, &321i16.to_le_bytes()),
            Ok(())
        );
        assert_eq!(profile.device().inner.int_sp, 321);
        assert_eq!(
            profile.dispatch(Request::get_attribute(0x04, 7, 3), &mut out),
            Ok(2)
        );
        assert_eq!(&out[..2], &321i16.to_le_bytes());

        // Second connection sharing output 7 keeps output 7 locked after closing the first.
        let int_7_again = IoAssemblyPair::new(Some(6), Some(7));
        profile.on_io_open(int_7_again).unwrap();
        profile.on_io_close(int_7);
        assert_eq!(
            profile.dispatch(
                Request::set_attribute(0x04, 7, 3, &111i16.to_le_bytes()),
                &mut out
            ),
            Err(ExplicitError::from(CipError::ObjectStateConflict))
        );
        profile.on_io_close(int_7_again);
        assert_eq!(
            profile.dispatch(
                Request::set_attribute(0x04, 7, 3, &111i16.to_le_bytes()),
                &mut out
            ),
            Ok(0)
        );
        assert_eq!(profile.device().inner.int_sp, 111);

        // Consumed vendor assembly 0x65 behaves identically when active on I/O, and reset clears lock.
        let vendor_pair = IoAssemblyPair::new(Some(0x64), Some(0x65));
        let mut cmd = [0u8; 5];
        cmd[0] = 0x02;
        cmd[1..5].copy_from_slice(&12.5f32.to_le_bytes());
        profile.on_io_open(vendor_pair).unwrap();
        assert_eq!(
            profile.dispatch(Request::set_attribute(0x04, 0x65, 3, &cmd), &mut out),
            Err(ExplicitError::from(CipError::ObjectStateConflict))
        );
        assert_eq!(profile.write_io_assembly(0x65, &cmd), Ok(()));
        assert_eq!(profile.device().cmd_sp.to_bits(), 12.5f32.to_bits());
        profile
            .try_reset_application(ResetKind::PowerCycle)
            .unwrap();
        cmd[0] = 0x03;
        assert_eq!(
            profile.dispatch(Request::set_attribute(0x04, 0x65, 3, &cmd), &mut out),
            Ok(0)
        );
        assert_eq!(profile.device().cmd_mode, 0x03);
    }

    #[test]
    fn wire_probe_required_status_fallback_and_gas_cal_edge_cases() {
        use crate::GasCalibrationEntry;

        struct MinimalGasDevice {
            entries: &'static [(u16, u16)],
        }
        impl SemiconductorDevice for MinimalGasDevice {
            fn int_inputs(&self) -> Result<IntInputs, CipError> {
                Ok(IntInputs::default())
            }
            fn apply_int_outputs(&mut self, _: IntOutputCommand) -> Result<(), CipError> {
                Ok(())
            }
            fn visit_gas_calibrations(
                &self,
                visit: &mut dyn FnMut(GasCalibrationEntry),
            ) -> Result<bool, CipError> {
                if self.entries.is_empty() {
                    return Ok(false);
                }
                for &(instance, valid_sensor_instance) in self.entries {
                    visit(GasCalibrationEntry {
                        instance,
                        gas_standard_number: 13,
                        valid_sensor_instance,
                    });
                }
                Ok(true)
            }
            fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
                match (path.class, path.instance, path.attribute) {
                    (0x34, 1, Some(3)) => StandardValue::bytes(&13u16.to_le_bytes()),
                    (0x34, 1, Some(4)) => StandardValue::bytes(&1u16.to_le_bytes()),
                    _ => Err(CipError::AttributeNotSupported),
                }
            }
        }

        let caps = DeviceCapabilities::emfc();
        let mut profile =
            FlowControllerProfile::<_, 3>::new(MinimalGasDevice { entries: &[] }, caps);
        let mut out = [0u8; 8];

        // wire::write probes read_standard before validating payload.
        assert_eq!(
            profile.dispatch(Request::set_attribute(0x33, 1, 19, &[1, 2]), &mut out),
            Err(ExplicitError::from(CipError::AttributeNotSupported))
        );

        // Required Status attributes (0x32/1/7 and 0x33/1/10) fall back to [0].
        for (class, attr) in [(0x32u16, 7u16), (0x33, 10)] {
            out[0] = 0xAA;
            assert_eq!(
                profile.dispatch(Request::get_attribute(class, 1, attr), &mut out),
                Ok(1)
            );
            assert_eq!(out[0], 0);
        }

        // 0x34 GET precedence and default_uint Bytes handling.
        assert_eq!(
            profile.dispatch(Request::get_attribute(0x34, 99, 200), &mut out),
            Err(ExplicitError::from(CipError::ObjectDoesNotExist))
        );
        assert_eq!(
            profile.dispatch(Request::get_attribute(0x34, 1, 3), &mut out),
            Ok(2)
        );
        assert_eq!(out.get(..2), Some(&13u16.to_le_bytes()[..]));

        // 0x34/0 instance_stats rejects 0 and duplicate IDs.
        for bad in [&[(0, 1)][..], &[(2, 1), (3, 1), (2, 1)][..]] {
            profile.device_mut().entries = bad;
            assert_eq!(
                profile.dispatch(Request::get_attribute(0x34, 0, 3), &mut out),
                Err(ExplicitError::from(CipError::InvalidAttributeValue))
            );
        }
    }
}
