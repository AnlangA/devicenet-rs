//! The C handle stores exactly one profile. Its classes borrow that profile for
//! each request. Generic devices without extensions have an empty, zero-sized
//! dictionary so the same dispatch code works in every feature combination.

use super::ProductInfo;
#[cfg(feature = "custom-objects")]
use super::custom::{self, AssemblyTableMut, GenericAssemblies};
#[cfg(feature = "emfc")]
use super::emfc;
#[cfg(feature = "mfc")]
use super::mfc;
use devicenet_core::protocol::{IdentityStatus, WatchdogTimeoutAction};
use devicenet_core::{
    CipError, ExplicitError, IoAssemblyMap, IoAssemblyPair, IoDirection, IoMapping,
    ObjectDictionary, PredefinedConnection, Request, ResetKind,
};
#[cfg(feature = "custom-objects")]
use devicenet_core::{ObjectPath, protocol::class_id};

#[cfg(not(feature = "custom-objects"))]
pub(crate) struct EmptyProfile;

#[cfg(not(feature = "custom-objects"))]
impl ObjectDictionary for EmptyProfile {
    fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
        Err(CipError::PathDestinationUnknown.into())
    }
}

#[cfg(not(feature = "custom-objects"))]
impl IoAssemblyMap for EmptyProfile {
    fn poll_mapping(&self, _: IoAssemblyPair) -> Result<IoMapping, CipError> {
        Err(CipError::ServiceNotSupported)
    }

    // A device without the custom-objects feature has no Assembly class.
    fn predefined_mapping(
        &self,
        _: PredefinedConnection,
        _: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        Err(CipError::ServiceNotSupported)
    }
}

pub(crate) enum ProfileDictionary {
    #[cfg(feature = "custom-objects")]
    Generic(GenericAssemblies),
    #[cfg(not(feature = "custom-objects"))]
    Generic(EmptyProfile),
    #[cfg(feature = "mfc")]
    Mfc(devicenet_mfc::Mfc<mfc::MfcBackend>),
    #[cfg(feature = "emfc")]
    Emfc(devicenet_emfc::Emfc<emfc::EmfcBackend>),
}

// One exhaustive match, statically dispatched. A profile may borrow its own
// state for the call (e.g. product_name); no separate vtable or heap is needed.
macro_rules! delegate {
    ($receiver:expr, $method:ident($($arg:expr),*)) => {
        match $receiver {
            ProfileDictionary::Generic(profile) => profile.$method($($arg),*),
            #[cfg(feature = "mfc")]
            ProfileDictionary::Mfc(profile) => profile.$method($($arg),*),
            #[cfg(feature = "emfc")]
            ProfileDictionary::Emfc(profile) => profile.$method($($arg),*),
        }
    };
}

impl ProfileDictionary {
    pub(super) const fn generic() -> Self {
        #[cfg(feature = "custom-objects")]
        let table = GenericAssemblies::empty();
        #[cfg(not(feature = "custom-objects"))]
        let table = EmptyProfile;
        Self::Generic(table)
    }

    #[cfg(feature = "custom-objects")]
    pub(super) fn assemblies_mut(&mut self) -> AssemblyTableMut<'_> {
        match self {
            Self::Generic(table) => AssemblyTableMut::Generic(table),
            #[cfg(feature = "mfc")]
            Self::Mfc(profile) => AssemblyTableMut::Vendor(profile.app_mut().vendor_table_mut()),
            #[cfg(feature = "emfc")]
            Self::Emfc(profile) => AssemblyTableMut::Vendor(profile.app_mut().vendor_table_mut()),
        }
    }
}

pub(crate) struct FfiDictionary {
    pub(super) product: ProductInfo,
    // One latch for each predefined or dynamic instance. Zero is a valid action.
    pub(super) timeouts: [Option<WatchdogTimeoutAction>; devicenet_core::UCMM_INSTANCE as usize],
    pub(super) inner: ProfileDictionary,
    #[cfg(feature = "custom-objects")]
    pub(super) custom_classes: custom::CustomClasses,
    #[cfg(feature = "custom-objects")]
    pub(super) custom_attrs: custom::CustomAttributes,
}

impl FfiDictionary {
    pub(crate) const fn new(inner: ProfileDictionary) -> Self {
        Self {
            product: ProductInfo::empty(),
            timeouts: [None; devicenet_core::UCMM_INSTANCE as usize],
            inner,
            #[cfg(feature = "custom-objects")]
            custom_classes: custom::CustomClasses::empty(),
            #[cfg(feature = "custom-objects")]
            custom_attrs: custom::CustomAttributes::empty(),
        }
    }

    // Only the enabled device classes can forward an extension after verifying
    // the actual live instance (including allocated and dynamic Connections).
    // DeviceCore rejects a disabled Ack Handler before forwarding anything.
    // Profile classes own their own instance checks, including sparse gas slots.
    #[cfg(feature = "custom-objects")]
    fn check_extension_target(&self, path: ObjectPath) -> Result<(), CipError> {
        match path.class {
            class_id::IDENTITY
            | class_id::MESSAGE_ROUTER
            | class_id::DEVICENET
            | class_id::CONNECTION
            | class_id::ACK_HANDLER => Ok(()),
            _ => match &self.inner {
                ProfileDictionary::Generic(assemblies) => {
                    assemblies.check_instance(path.class, path.instance)
                }
                #[cfg(feature = "mfc")]
                ProfileDictionary::Mfc(profile) => {
                    profile.profile().check_instance(path.class, path.instance)
                }
                #[cfg(feature = "emfc")]
                ProfileDictionary::Emfc(profile) => {
                    profile.profile().check_instance(path.class, path.instance)
                }
            },
        }
    }
}

impl ObjectDictionary for FfiDictionary {
    fn supports_io_path_config(&self) -> bool {
        delegate!(&self.inner, supports_io_path_config())
    }

    fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        delegate!(&self.inner, resolve_io_assembly_size(instance, direction))
    }

    fn validate_io_assemblies(&self, pair: IoAssemblyPair) -> Result<(), CipError> {
        delegate!(&self.inner, validate_io_assemblies(pair))
    }

    fn connection_timed_out(&mut self, instance: u16, action: WatchdogTimeoutAction) {
        if let Some(index) = instance.checked_sub(1)
            && let Some(slot) = self.timeouts.get_mut(usize::from(index))
        {
            *slot = Some(action);
        }
        delegate!(&mut self.inner, connection_timed_out(instance, action));
    }

    fn io_data_received(&mut self) {
        delegate!(&mut self.inner, io_data_received());
    }

    fn io_connection_opened(&mut self, pair: IoAssemblyPair) {
        delegate!(&mut self.inner, io_connection_opened(pair));
    }

    fn try_io_connection_opened(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        delegate!(&mut self.inner, try_io_connection_opened(pair))
    }

    fn io_connection_closed(&mut self, pair: IoAssemblyPair) {
        delegate!(&mut self.inner, io_connection_closed(pair));
    }

    fn product_name(&self) -> &str {
        self.product
            .name()
            .unwrap_or_else(|| delegate!(&self.inner, product_name()))
    }

    fn identity_status(&self) -> IdentityStatus {
        delegate!(&self.inner, identity_status())
            .union(self.product.status())
            .intersection(IdentityStatus::APPLICATION_MASK)
    }

    fn reset_application(&mut self, kind: ResetKind) {
        self.try_reset_application(kind).ok();
    }

    fn try_reset_application(&mut self, kind: ResetKind) -> Result<(), CipError> {
        self.timeouts.fill(None);
        let res = delegate!(&mut self.inner, try_reset_application(kind));
        self.product.notify_reset(kind);
        res
    }

    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        delegate!(&self.inner, for_each_class_id(visit));
        #[cfg(feature = "custom-objects")]
        self.custom_classes.for_each_class_id(visit);
    }

    #[cfg(feature = "custom-objects")]
    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        // DeviceCore queries only extensions of its built-ins. Keep this
        // declaration independent of mutable hardware and C callbacks.
        self.custom_attrs.find_for_request(path, service).is_some()
    }

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        #[cfg(feature = "custom-objects")]
        if self.custom_classes.contains_class(request.path.class) {
            // A registered vendor class owns all its services and attributes.
            return self.custom_classes.dispatch(request, output);
        }
        #[cfg(feature = "custom-objects")]
        if let Some(entry) = self
            .custom_attrs
            .find_for_request(request.path, request.service)
        {
            self.check_extension_target(request.path)?;
            return self.custom_attrs.dispatch(entry, request, output);
        }
        delegate!(&mut self.inner, dispatch(request, output))
    }

    fn write_io_assembly(&mut self, instance: u16, data: &[u8]) -> Result<(), ExplicitError> {
        #[cfg(feature = "custom-objects")]
        if self.custom_classes.contains_class(class_id::ASSEMBLY)
            || self
                .custom_attrs
                .find_for_request(
                    ObjectPath::attribute(
                        class_id::ASSEMBLY,
                        instance,
                        devicenet_core::protocol::attr::assembly::DATA,
                    ),
                    devicenet_core::protocol::service::SET_ATTRIBUTE_SINGLE,
                )
                .is_some()
        {
            return self
                .dispatch(
                    Request::set_attribute(
                        class_id::ASSEMBLY,
                        instance,
                        devicenet_core::protocol::attr::assembly::DATA,
                        data,
                    ),
                    &mut [],
                )
                .map(|_| ());
        }
        delegate!(&mut self.inner, write_io_assembly(instance, data))
    }
}

impl IoAssemblyMap for FfiDictionary {
    fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        delegate!(&self.inner, poll_mapping(pair))
    }

    fn predefined_mapping(
        &self,
        kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        delegate!(&self.inner, predefined_mapping(kind, pair))
    }
}
