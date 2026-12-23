//! Public MFC and EMFC dictionary adapters over one shared class registry.

use core::mem::MaybeUninit;

use devicenet_core::protocol::{IdentityStatus, WatchdogTimeoutAction};
use devicenet_core::{
    CipError, ExplicitError, IoAssemblyMap, IoAssemblyPair, IoDirection, IoMapping,
    ObjectDictionary, ObjectPath, PredefinedConnection, Request, ResetKind, RoutedDictionary,
};

use crate::{DataType, DeviceCapabilities, FlowControllerProfile, SemiconductorDevice};

mod sealed {
    use super::FlowController;
    use crate::protocol::{EMFC_SENSOR_INSTANCES, MFC_SENSOR_INSTANCES};

    pub trait Supported {}
    impl<A> Supported for FlowController<A, MFC_SENSOR_INSTANCES> {}
    impl<A> Supported for FlowController<A, EMFC_SENSOR_INSTANCES> {}
}

/// A flow controller exposing the CIP classes of a [`FlowControllerProfile`].
///
/// The device crates specialize this adapter to one sensor (MFC, CIP Vol. 1
/// Ed. 3.37 Table 6-29.1) or three sensors (EMFC, Table 6-39.1). Both delegate
/// routing, extension checks and I/O notifications to the same profile instance.
///
/// Use [`Self::new`] for the product defaults or [`Self::with_capabilities`] for
/// an explicit capability set. [`Self::from_profile`] and [`Self::into_profile`]
/// preserve cached data types and active I/O bindings. [`Self::into_app`] discards
/// that state and returns the application alone.
///
/// # Examples
///
/// Bind a small integer-only application and read its flow through an explicit
/// request. The default MFC profile also supports `REAL`, which requires the
/// corresponding input and output hooks.
///
/// ```
/// use cip_semiconductor_objects::{
///     DeviceCapabilities, FlowController, IntInputs, IntOutputCommand, SemiconductorDevice,
/// };
/// use devicenet_core::{CipError, ObjectDictionary, Request};
///
/// struct Plant(i16);
/// impl SemiconductorDevice for Plant {
///     fn int_inputs(&self) -> Result<IntInputs, CipError> {
///         Ok(IntInputs { flow: self.0, ..IntInputs::default() })
///     }
///     fn apply_int_outputs(&mut self, _: IntOutputCommand) -> Result<(), CipError> {
///         Err(CipError::DeviceStateConflict)
///     }
/// }
///
/// let caps = DeviceCapabilities::mfc().without_real();
/// let mut controller = FlowController::<_, 1>::with_capabilities(Plant(500), caps);
/// let mut response = [0; 2];
/// let request = Request::get_attribute(0x31, 1, 6);
/// assert_eq!(controller.dispatch(request, &mut response), Ok(2));
/// assert_eq!(i16::from_le_bytes(response), 500);
/// assert_eq!(controller.into_app().0, 500);
/// ```
///
/// Other sensor counts do not implement the constructor bound.
///
/// ```compile_fail
/// use cip_semiconductor_objects::{FlowController, SemiconductorDevice};
/// fn unsupported<D: SemiconductorDevice>(device: D) {
///     let _ = FlowController::<D, 2>::new(device);
/// }
/// ```
#[repr(transparent)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowController<A, const SENSORS: u16> {
    profile: FlowControllerProfile<A, SENSORS>,
}

impl<A, const SENSORS: u16> FlowController<A, SENSORS> {
    /// Wraps an already-constructed [`FlowControllerProfile`].
    #[must_use]
    pub const fn from_profile(profile: FlowControllerProfile<A, SENSORS>) -> Self {
        Self { profile }
    }

    /// Borrows the underlying shared [`FlowControllerProfile`].
    #[must_use]
    pub const fn profile(&self) -> &FlowControllerProfile<A, SENSORS> {
        &self.profile
    }

    /// Mutably borrows the underlying shared [`FlowControllerProfile`].
    #[must_use]
    pub fn profile_mut(&mut self) -> &mut FlowControllerProfile<A, SENSORS> {
        &mut self.profile
    }

    /// Unwraps and returns the underlying shared [`FlowControllerProfile`].
    #[must_use]
    pub fn into_profile(self) -> FlowControllerProfile<A, SENSORS> {
        self.profile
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

    /// Returns the immutable capability flags locked at construction.
    #[must_use]
    pub const fn capabilities(&self) -> DeviceCapabilities {
        self.profile.capabilities()
    }
}

impl<A: SemiconductorDevice, const SENSORS: u16> FlowController<A, SENSORS>
where
    Self: sealed::Supported,
{
    /// Wraps `app` with the defaults for the selected profile.
    #[inline]
    #[must_use]
    pub const fn new(app: A) -> Self {
        Self::with_capabilities(
            app,
            FlowControllerProfile::<A, SENSORS>::profile_kind().default_capabilities(),
        )
    }

    /// Wraps `app` with immutable capabilities. Explicitly reducing them can
    /// disable classes required by the standard controller profile.
    #[inline]
    #[must_use]
    pub const fn with_capabilities(app: A, capabilities: DeviceCapabilities) -> Self {
        Self {
            profile: FlowControllerProfile::new(app, capabilities),
        }
    }

    /// Initializes a controller profile directly in caller-owned [`MaybeUninit`] storage.
    ///
    /// The returned reference borrows the initialized slot. If the slot already
    /// contains a live value, [`MaybeUninit::write`] overwrites it without running
    /// its destructor. Use a fresh slot or drop its previous contents first.
    #[inline]
    #[must_use]
    pub fn init_in_place(
        slot: &mut MaybeUninit<Self>,
        app: A,
        capabilities: DeviceCapabilities,
    ) -> &mut Self {
        slot.write(Self::with_capabilities(app, capabilities))
    }
}

impl<A: SemiconductorDevice, const SENSORS: u16> FlowController<A, SENSORS> {
    /// Returns the format selected by [`FlowControllerProfile::active_representation`].
    ///
    /// # Errors
    ///
    /// Propagates any error encountered while probing per-instance `Data_Type` slots.
    pub fn active_representation(&mut self) -> Result<DataType, CipError> {
        self.profile.active_representation()
    }

    /// Resolves and validates a Poll `(produced, consumed)` assembly pair supported by this device.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidAttributeValue`] if either assembly is missing, unsupported,
    ///   has the wrong direction, or mixes `INT` and `REAL`.
    pub fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        self.profile.poll_mapping(pair)
    }

    /// Resolves and validates a predefined I/O `(produced, consumed)` assembly pair.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidParameter`] if `kind` is [`PredefinedConnection::Explicit`]
    ///   with a non-empty `pair`, or if sizes violate `kind` limits (e.g., Bit-Strobe `> 8`
    ///   produced bytes or `> 1` consumed byte).
    /// - Returns [`CipError::InvalidAttributeValue`] if either present assembly is unsupported,
    ///   has the wrong direction, or mixes `INT` and `REAL`.
    pub fn predefined_mapping(
        &self,
        kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        self.profile.predefined_mapping(kind, pair)
    }
}

impl<A: SemiconductorDevice + Default, const SENSORS: u16> Default for FlowController<A, SENSORS>
where
    Self: sealed::Supported,
{
    fn default() -> Self {
        Self::new(A::default())
    }
}

impl<A, const SENSORS: u16> From<FlowControllerProfile<A, SENSORS>> for FlowController<A, SENSORS> {
    fn from(profile: FlowControllerProfile<A, SENSORS>) -> Self {
        Self::from_profile(profile)
    }
}

impl<A, const SENSORS: u16> From<FlowController<A, SENSORS>> for FlowControllerProfile<A, SENSORS> {
    fn from(controller: FlowController<A, SENSORS>) -> Self {
        controller.into_profile()
    }
}

impl<A, const SENSORS: u16> AsRef<FlowControllerProfile<A, SENSORS>>
    for FlowController<A, SENSORS>
{
    fn as_ref(&self) -> &FlowControllerProfile<A, SENSORS> {
        self.profile()
    }
}

impl<A, const SENSORS: u16> AsMut<FlowControllerProfile<A, SENSORS>>
    for FlowController<A, SENSORS>
{
    fn as_mut(&mut self) -> &mut FlowControllerProfile<A, SENSORS> {
        self.profile_mut()
    }
}

impl<A: SemiconductorDevice, const SENSORS: u16> IoAssemblyMap for FlowController<A, SENSORS> {
    fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        self.profile.poll_mapping(pair)
    }
}

impl<A: SemiconductorDevice, const SENSORS: u16> ObjectDictionary for FlowController<A, SENSORS> {
    fn supports_io_path_config(&self) -> bool {
        self.profile.supports_io_path_config()
    }

    fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        self.profile.resolve_io_assembly_size(instance, direction)
    }

    fn validate_io_assemblies(&self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.profile.validate_io_assemblies(pair)
    }

    fn io_data_received(&mut self) {
        self.profile.io_data_received();
    }

    fn io_connection_opened(&mut self, pair: IoAssemblyPair) {
        self.profile.io_connection_opened(pair);
    }

    fn try_io_connection_opened(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.profile.try_io_connection_opened(pair)
    }

    fn connection_timed_out(&mut self, instance: u16, action: WatchdogTimeoutAction) {
        self.profile.connection_timed_out(instance, action);
    }

    fn io_connection_closed(&mut self, pair: IoAssemblyPair) {
        self.profile.io_connection_closed(pair);
    }

    fn product_name(&self) -> &str {
        self.profile.product_name()
    }

    fn identity_status(&self) -> IdentityStatus {
        self.profile.identity_status()
    }

    fn reset_application(&mut self, kind: ResetKind) {
        self.profile.reset_application(kind);
    }

    fn try_reset_application(&mut self, kind: ResetKind) -> Result<(), CipError> {
        self.profile.try_reset_application(kind)
    }

    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        self.profile.for_each_class_id(visit);
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        self.profile.claims_extension(path, service)
    }

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.profile.dispatch(request, output)
    }

    fn write_io_assembly(&mut self, instance: u16, data: &[u8]) -> Result<(), ExplicitError> {
        self.profile.write_io_assembly(instance, data)
    }
}

impl<A: SemiconductorDevice, const SENSORS: u16> RoutedDictionary for FlowController<A, SENSORS> {
    fn reserves_class(&self, id: u16) -> bool {
        self.profile.reserves_class(id)
    }

    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        self.profile.declares(path, service)
    }

    fn try_declares(&self, path: ObjectPath, service: u8) -> Result<bool, CipError> {
        self.profile.try_declares(path, service)
    }

    fn dispatch_if_declared(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Option<Result<usize, ExplicitError>> {
        self.profile.dispatch_if_declared(request, output)
    }
}
