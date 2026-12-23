//! Composable CIP [`ObjectDictionary`] adapters and inline [`StaticDictionary`].

use crate::protocol::{IdentityStatus, WatchdogTimeoutAction, attr, class_id, service};
use crate::{
    CipClass, CipError, ExplicitError, IoAssemblyMap, IoAssemblyPair, IoDirection, IoMapping,
    ObjectDictionary, ObjectPath, PredefinedConnection, Request, ResetKind,
};
use core::error::Error;
use core::fmt;

/// Dictionary that can select a CIP operation before executing it.
///
/// A declaration establishes ownership, even for an operation that will fail
/// validation. For example, a read-only attribute must reserve both Get and
/// Set. [`ExtendedDictionary`] then returns the base error without executing
/// an extension's write handler.
///
/// Use [`Self::try_declares`] for a fallible lookup (for example, a sparse
/// calibration table). An I/O endpoint's owner must remain stable from
/// validation until the matching close notification.
pub trait RoutedDictionary: ObjectDictionary {
    /// Reserves a class code for this dictionary even if configuration disables
    /// the class. Extensions may add operations but cannot advertise that code.
    fn reserves_class(&self, _id: u16) -> bool {
        false
    }

    /// Reports whether this dictionary owns the `(path, service)` operation.
    ///
    /// Matches class, instance, attribute, and service independently of payload,
    /// access permissions, and current object state. Declare standard access to
    /// a known attribute even when that access is denied (for example, `Set` on
    /// a read-only attribute).
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        self.claims_extension(path, service)
    }

    /// Resolves ownership during dispatch, preserving a dynamic lookup failure.
    ///
    /// # Errors
    /// A missing instance or a backend failure stops routing before a vendor
    /// callback can handle the request or the lookup is retried.
    fn try_declares(&self, path: ObjectPath, service: u8) -> Result<bool, CipError> {
        Ok(self.declares(path, service))
    }

    /// Returns `None` only if another dictionary may try this operation.
    /// Both `Some(Ok(_))` and `Some(Err(_))` finish the request. On `None`,
    /// leave `output` and the application state unchanged.
    fn dispatch_if_declared(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Option<Result<usize, ExplicitError>> {
        match self.try_declares(request.path, request.service) {
            Ok(true) => Some(self.dispatch(request, output)),
            Ok(false) => None,
            Err(err) => Some(Err(err.into())),
        }
    }

    /// Handles a request after all routing candidates have declined it.
    ///
    /// A leaf uses its ordinary handler to produce the correct class-specific
    /// error. A composite forwards directly to its base without trying any
    /// extension matchers again.
    ///
    /// # Errors
    ///
    /// Returns the base handler's [`ExplicitError`] unchanged.
    fn dispatch_unclaimed(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.dispatch(request, output)
    }
}

/// Wrapper that supplies route metadata for an existing [`ObjectDictionary`].
///
/// The matcher inspects only `(path, service)` and must not trigger application
/// side effects. It controls selection by a parent router. A direct call to
/// [`ObjectDictionary::dispatch`] still invokes the wrapped dictionary.
///
/// # Examples
///
/// ```
/// use devicenet_core::{DeclaredDictionary, ObjectPath, RoutedDictionary, StaticDictionary};
/// use devicenet_core::protocol::{class_id, service};
///
/// let field = ObjectPath::attribute(class_id::IDENTITY, 1, 100);
/// let extension = DeclaredDictionary::new(StaticDictionary::new(), move |path, code| {
///     path == field && code == service::GET_ATTRIBUTE_SINGLE
/// });
/// assert!(extension.declares(field, service::GET_ATTRIBUTE_SINGLE));
/// assert!(!extension.declares(field, service::SET_ATTRIBUTE_SINGLE));
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DeclaredDictionary<D, M> {
    dictionary: D,
    matcher: M,
}

impl<D, M> DeclaredDictionary<D, M> {
    /// Wraps `dictionary` with a pure route-declaration `matcher`.
    #[must_use]
    pub const fn new(dictionary: D, matcher: M) -> Self {
        Self {
            dictionary,
            matcher,
        }
    }

    /// Returns a shared reference to the wrapped inner dictionary.
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.dictionary
    }

    /// Returns a mutable reference to the wrapped inner dictionary.
    pub fn inner_mut(&mut self) -> &mut D {
        &mut self.dictionary
    }

    /// Consumes this wrapper and returns the inner dictionary.
    #[must_use]
    pub fn into_inner(self) -> D {
        self.dictionary
    }
}

impl<D: ObjectDictionary, M: Fn(ObjectPath, u8) -> bool> ObjectDictionary
    for DeclaredDictionary<D, M>
{
    fn supports_io_path_config(&self) -> bool {
        self.dictionary.supports_io_path_config()
    }
    fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        self.dictionary
            .resolve_io_assembly_size(instance, direction)
    }
    fn io_data_received(&mut self) {
        self.dictionary.io_data_received();
    }
    fn product_name(&self) -> &str {
        self.dictionary.product_name()
    }
    fn identity_status(&self) -> IdentityStatus {
        self.dictionary.identity_status()
    }
    fn reset_application(&mut self, kind: ResetKind) {
        self.dictionary.reset_application(kind);
    }
    fn try_reset_application(&mut self, kind: ResetKind) -> Result<(), CipError> {
        self.dictionary.try_reset_application(kind)
    }
    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        self.dictionary.for_each_class_id(visit);
    }

    fn validate_io_assemblies(&self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.dictionary.validate_io_assemblies(pair)
    }
    fn io_connection_opened(&mut self, pair: IoAssemblyPair) {
        self.dictionary.io_connection_opened(pair);
    }
    fn try_io_connection_opened(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.dictionary.try_io_connection_opened(pair)
    }
    fn io_connection_closed(&mut self, pair: IoAssemblyPair) {
        self.dictionary.io_connection_closed(pair);
    }

    fn connection_timed_out(&mut self, instance: u16, action: WatchdogTimeoutAction) {
        self.dictionary.connection_timed_out(instance, action);
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        (self.matcher)(path, service)
    }

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.dictionary.dispatch(request, output)
    }

    fn write_io_assembly(&mut self, instance: u16, data: &[u8]) -> Result<(), ExplicitError> {
        self.dictionary.write_io_assembly(instance, data)
    }
}

impl<D: ObjectDictionary, M: Fn(ObjectPath, u8) -> bool> RoutedDictionary
    for DeclaredDictionary<D, M>
{
}

impl<D: IoAssemblyMap, M: Fn(ObjectPath, u8) -> bool> IoAssemblyMap for DeclaredDictionary<D, M> {
    fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        self.dictionary.poll_mapping(pair)
    }

    fn predefined_mapping(
        &self,
        kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        self.dictionary.predefined_mapping(kind, pair)
    }
}

/// Composed dictionary that extends a base [`RoutedDictionary`] without overriding it.
///
/// Operations declared by `base` always take precedence, and `base` also handles
/// undeclared requests so its precise [`CipError`] codes are preserved. Both
/// dictionaries are stored inline and may be wrapped in another
/// [`ExtendedDictionary`].
///
/// Each I/O direction follows the owner of Assembly Data (attribute 3).
/// Validation and open/close notifications see only that owner's endpoints.
/// When the extension fails to open, an already opened base is closed once.
/// The base supplies the product name. Both status words contribute to
/// Identity and both reset hooks run even if the first returns an error.
///
/// # Examples
///
/// ```
/// use devicenet_core::{
///     CipClass, CipError, ExplicitError, ExtendedDictionary, ObjectDictionary, Request,
///     StaticDictionary,
/// };
///
/// struct ClassA;
/// impl CipClass for ClassA {
///     const CLASS_ID: u16 = 0x64;
///     fn dispatch(&mut self, _: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
///         *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = 0xAA;
///         Ok(1)
///     }
/// }
///
/// struct ClassB;
/// impl CipClass for ClassB {
///     const CLASS_ID: u16 = 0x65;
///     fn dispatch(&mut self, _: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
///         *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = 0xBB;
///         Ok(1)
///     }
/// }
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let base = StaticDictionary::new().with(ClassA)?;
/// let ext = StaticDictionary::new().with(ClassB)?;
/// let mut dict = ExtendedDictionary::new(base, ext);
/// let mut out = [0u8; 1];
/// assert_eq!(dict.dispatch(Request::get_attribute(0x64, 1, 1), &mut out)?, 1);
/// assert_eq!(out, [0xAA]);
/// assert_eq!(dict.dispatch(Request::get_attribute(0x65, 1, 1), &mut out)?, 1);
/// assert_eq!(out, [0xBB]);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ExtendedDictionary<Base, Extension> {
    /// Primary dictionary whose declared operations take precedence.
    pub base: Base,
    /// Extension dictionary handling operations it declares outside `base`.
    pub extension: Extension,
}

impl<Base, Extension> ExtendedDictionary<Base, Extension> {
    /// Composes `base` with an `extension` dictionary.
    #[must_use]
    pub const fn new(base: Base, extension: Extension) -> Self {
        Self { base, extension }
    }
}

impl<Base: RoutedDictionary, Extension: RoutedDictionary> ExtendedDictionary<Base, Extension> {
    fn base_owns(&self, path: ObjectPath, service: u8) -> bool {
        self.base.declares(path, service) || !self.extension.declares(path, service)
    }

    /// Use the same class/instance ownership at I/O establishment as at data dispatch.
    fn io_owners(&self, pair: IoAssemblyPair) -> (IoAssemblyPair, IoAssemblyPair) {
        let mut base = IoAssemblyPair::EMPTY;
        let mut extension = IoAssemblyPair::EMPTY;
        if let Some(id) = pair.produced {
            let path = ObjectPath::attribute(class_id::ASSEMBLY, id, attr::assembly::DATA);
            if self.base_owns(path, service::GET_ATTRIBUTE_SINGLE) {
                base.produced = Some(id);
            } else {
                extension.produced = Some(id);
            }
        }
        if let Some(id) = pair.consumed {
            let path = ObjectPath::attribute(class_id::ASSEMBLY, id, attr::assembly::DATA);
            if self.base_owns(path, service::SET_ATTRIBUTE_SINGLE) {
                base.consumed = Some(id);
            } else {
                extension.consumed = Some(id);
            }
        }
        (base, extension)
    }
}

impl<Base: RoutedDictionary, Extension: RoutedDictionary> ObjectDictionary
    for ExtendedDictionary<Base, Extension>
{
    fn supports_io_path_config(&self) -> bool {
        self.base.supports_io_path_config() || self.extension.supports_io_path_config()
    }

    fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        let svc = match direction {
            IoDirection::Produced => service::GET_ATTRIBUTE_SINGLE,
            IoDirection::Consumed => service::SET_ATTRIBUTE_SINGLE,
        };
        let path = ObjectPath::attribute(class_id::ASSEMBLY, instance, attr::assembly::DATA);
        if self.base_owns(path, svc) {
            self.base.resolve_io_assembly_size(instance, direction)
        } else {
            self.extension.resolve_io_assembly_size(instance, direction)
        }
    }

    fn io_data_received(&mut self) {
        self.base.io_data_received();
        self.extension.io_data_received();
    }

    fn connection_timed_out(&mut self, instance: u16, action: WatchdogTimeoutAction) {
        // A watchdog belongs to the Connection Object. An explicit connection
        // has no Assembly owner, so forward the indication to both dictionaries.
        self.base.connection_timed_out(instance, action);
        self.extension.connection_timed_out(instance, action);
    }

    fn product_name(&self) -> &str {
        self.base.product_name()
    }

    fn identity_status(&self) -> IdentityStatus {
        self.base.identity_status() | self.extension.identity_status()
    }

    fn reset_application(&mut self, kind: ResetKind) {
        self.base.reset_application(kind);
        self.extension.reset_application(kind);
    }

    fn try_reset_application(&mut self, kind: ResetKind) -> Result<(), CipError> {
        let base_res = self.base.try_reset_application(kind);
        let ext_res = self.extension.try_reset_application(kind);
        base_res.and(ext_res)
    }

    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        self.base.for_each_class_id(visit);
        self.extension.for_each_class_id(&mut |id| {
            if !self.base.reserves_class(id) {
                visit(id);
            }
        });
    }

    fn validate_io_assemblies(&self, pair: IoAssemblyPair) -> Result<(), CipError> {
        let (base, ext) = self.io_owners(pair);
        if !base.is_empty() {
            self.base.validate_io_assemblies(base)?;
        }
        if !ext.is_empty() {
            self.extension.validate_io_assemblies(ext)?;
        }
        Ok(())
    }

    fn io_connection_opened(&mut self, pair: IoAssemblyPair) {
        let (base, ext) = self.io_owners(pair);
        if !base.is_empty() {
            self.base.io_connection_opened(base);
        }
        if !ext.is_empty() {
            self.extension.io_connection_opened(ext);
        }
    }

    fn try_io_connection_opened(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        let (base, ext) = self.io_owners(pair);
        if !base.is_empty() {
            self.base.try_io_connection_opened(base)?;
        }
        if !ext.is_empty()
            && let Err(err) = self.extension.try_io_connection_opened(ext)
        {
            // No established connection will deliver a close for this attempt.
            if !base.is_empty() {
                self.base.io_connection_closed(base);
            }
            return Err(err);
        }
        Ok(())
    }

    fn io_connection_closed(&mut self, pair: IoAssemblyPair) {
        let (base, ext) = self.io_owners(pair);
        if !base.is_empty() {
            self.base.io_connection_closed(base);
        }
        if !ext.is_empty() {
            self.extension.io_connection_closed(ext);
        }
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        self.base.declares(path, service) || self.extension.declares(path, service)
    }

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        // Only preflight a potential vendor override of an existing class.
        // With no interested extension, the ordinary instance handler can
        // use its first (possibly fallible) lookup to read the value too.
        let path = request.path;
        if crate::classes::is_vendor_operation(path, request.service)
            && self.base.reserves_class(path.class)
        {
            let candidate = self.extension.try_declares(path, request.service);
            if matches!(candidate, Ok(false)) {
                return self.base.dispatch(request, output);
            }
            if let Some(result) = self.base.dispatch_if_declared(request, output) {
                return result;
            }
            // A base rejection takes precedence over an extension lookup error.
            candidate?;
            return self.extension.dispatch(request, output);
        }
        self.dispatch_if_declared(request, output)
            .unwrap_or_else(|| self.dispatch_unclaimed(request, output))
    }

    fn write_io_assembly(&mut self, instance: u16, data: &[u8]) -> Result<(), ExplicitError> {
        let path = ObjectPath::attribute(class_id::ASSEMBLY, instance, attr::assembly::DATA);
        if self.base_owns(path, service::SET_ATTRIBUTE_SINGLE) {
            self.base.write_io_assembly(instance, data)
        } else {
            self.extension.write_io_assembly(instance, data)
        }
    }
}

impl<Base: RoutedDictionary, Extension: RoutedDictionary> RoutedDictionary
    for ExtendedDictionary<Base, Extension>
{
    fn reserves_class(&self, id: u16) -> bool {
        self.base.reserves_class(id) || self.extension.reserves_class(id)
    }

    fn try_declares(&self, path: ObjectPath, service: u8) -> Result<bool, CipError> {
        Ok(self.base.try_declares(path, service)? || self.extension.try_declares(path, service)?)
    }

    fn dispatch_if_declared(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Option<Result<usize, ExplicitError>> {
        self.base
            .dispatch_if_declared(request, output)
            .or_else(|| self.extension.dispatch_if_declared(request, output))
    }

    fn dispatch_unclaimed(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.base.dispatch_unclaimed(request, output)
    }
}

impl<B: IoAssemblyMap + RoutedDictionary, E: RoutedDictionary> ExtendedDictionary<B, E> {
    // The base may implement connection-specific layouts. An extension needs
    // only the size lookup in ObjectDictionary, so a vendor attribute provider
    // need not implement IoAssemblyMap just to coexist with the base profile.
    fn resolve_mapping(
        &self,
        pair: IoAssemblyPair,
        resolve_base: impl FnOnce(&B, IoAssemblyPair) -> Result<IoMapping, CipError>,
    ) -> Result<IoMapping, CipError> {
        let (base, extension) = self.io_owners(pair);
        if extension.is_empty() {
            return resolve_base(&self.base, pair);
        }
        let primary = if base.is_empty() {
            IoMapping::EMPTY
        } else {
            resolve_base(&self.base, base)?
        };
        self.extension.validate_io_assemblies(extension)?;
        let extra = extension
            .try_resolve(|id, direction| self.extension.resolve_io_assembly_size(id, direction))?;
        Ok(IoMapping::new(
            primary.produced.or(extra.produced),
            primary.consumed.or(extra.consumed),
        ))
    }
}

impl<B: IoAssemblyMap + RoutedDictionary, E: RoutedDictionary> IoAssemblyMap
    for ExtendedDictionary<B, E>
{
    fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        self.resolve_mapping(pair, B::poll_mapping)
    }

    fn predefined_mapping(
        &self,
        kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        // An empty pair has no extension endpoints. Preserve a base that
        // explicitly rejects a connection kind, including explicit messaging.
        if pair.is_empty() {
            return self.base.predefined_mapping(kind, pair);
        }
        kind.resolve_mapping(pair, |pair| {
            self.resolve_mapping(pair, |base, endpoints| {
                base.predefined_mapping(kind, endpoints)
            })
        })
    }
}

/// Inline CIP dispatch table built by chaining [`StaticDictionary::with`] at startup.
///
/// Each registered [`CipClass`] is stored inline alongside its application state.
///
/// # Examples
///
/// ```
/// use devicenet_core::{
///     CipClass, CipError, ExplicitError, ObjectDictionary, Request, StaticDictionary,
/// };
///
/// struct VendorObject(u8);
///
/// impl CipClass for VendorObject {
///     const CLASS_ID: u16 = 0x64;
///
///     fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
///         if req.path.instance != 1 {
///             return Err(CipError::ObjectDoesNotExist.into());
///         }
///         let slot = out.first_mut().ok_or(CipError::ReplyDataTooLarge)?;
///         *slot = self.0;
///         Ok(1)
///     }
/// }
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut dict = StaticDictionary::new().with(VendorObject(0x2A))?;
/// let req = Request::get_attribute(0x64, 1, 1);
/// let mut buf = [0u8; 4];
/// let len = dict.dispatch(req, &mut buf)?;
/// assert_eq!(&buf[..len], &[0x2A]);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StaticDictionary<Classes = ()> {
    classes: Classes,
}

impl StaticDictionary {
    /// Creates an empty static object dictionary.
    #[must_use]
    pub const fn new() -> Self {
        Self { classes: () }
    }
}

/// Error returned by [`StaticDictionary::with`] when a CIP class ID is already registered.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DuplicateClass(u16);

impl DuplicateClass {
    /// Returns the colliding 16-bit CIP class ID.
    #[must_use]
    pub const fn class_id(self) -> u16 {
        self.0
    }
}

impl fmt::Display for DuplicateClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "duplicate CIP class 0x{:04x}", self.0)
    }
}

impl Error for DuplicateClass {}

mod sealed {
    pub trait Sealed {}
    impl Sealed for () {}
    impl<C: crate::CipClass, Rest: super::ClassList> Sealed for (C, Rest) {}
}

/// Sealed type-level list of [`CipClass`] entries stored inline inside [`StaticDictionary`].
#[doc(hidden)]
pub trait ClassList: sealed::Sealed {
    /// Forwards a connection watchdog indication to all registered classes.
    fn connection_timed_out(&mut self, _instance: u16, _action: WatchdogTimeoutAction) {}
    /// Notifies all registered classes that a valid consumed I/O image was delivered.
    fn io_data_received(&mut self) {}
    /// Validates both I/O assembly endpoint IDs across all registered classes.
    ///
    /// # Errors
    ///
    /// Returns the first [`CipError`] produced by any class rejecting the pairing.
    fn validate_io_assemblies(&self, _pair: IoAssemblyPair) -> Result<(), CipError> {
        Ok(())
    }
    /// Notifies all registered classes once after an I/O connection becomes established.
    fn io_connection_opened(&mut self, _pair: IoAssemblyPair) {}
    /// Commits a binding or rolls back any successfully opened classes.
    ///
    /// # Errors
    /// Returns the first class error.
    fn try_io_connection_opened(&mut self, _pair: IoAssemblyPair) -> Result<(), CipError> {
        Ok(())
    }
    /// Notifies all registered classes once when an I/O connection closes or times out.
    fn io_connection_closed(&mut self, _pair: IoAssemblyPair) {}

    /// Reports whether `class` is already present in this type-level list.
    fn contains(class: u16) -> bool;
    /// Invokes `visit` for every registered CIP class ID.
    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16));
    /// Reports whether any registered class declares ownership of `(path, service)`.
    fn declares(&self, path: ObjectPath, service: u8) -> bool;
    /// Routes an explicit CIP request to the matching registered class.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::PathDestinationUnknown`] wrapped in [`ExplicitError`]
    /// if no class matches, or propagates any [`ExplicitError`] returned by the
    /// target class.
    fn route(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, ExplicitError>;
}

impl ClassList for () {
    fn declares(&self, _: ObjectPath, _: u8) -> bool {
        false
    }

    fn contains(_: u16) -> bool {
        false
    }

    fn for_each_class_id(&self, _visit: &mut dyn FnMut(u16)) {}

    fn route(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
        Err(CipError::PathDestinationUnknown.into())
    }
}

impl<C: CipClass, Rest: ClassList> ClassList for (C, Rest) {
    fn connection_timed_out(&mut self, instance: u16, action: WatchdogTimeoutAction) {
        self.0.connection_timed_out(instance, action);
        self.1.connection_timed_out(instance, action);
    }
    fn io_data_received(&mut self) {
        self.0.io_data_received();
        self.1.io_data_received();
    }
    fn validate_io_assemblies(&self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.0.validate_io_assemblies(pair)?;
        self.1.validate_io_assemblies(pair)
    }
    fn io_connection_opened(&mut self, pair: IoAssemblyPair) {
        self.0.io_connection_opened(pair);
        self.1.io_connection_opened(pair);
    }
    fn try_io_connection_opened(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.0.try_io_connection_opened(pair)?;
        if let Err(error) = self.1.try_io_connection_opened(pair) {
            self.0.io_connection_closed(pair);
            return Err(error);
        }
        Ok(())
    }
    fn io_connection_closed(&mut self, pair: IoAssemblyPair) {
        self.0.io_connection_closed(pair);
        self.1.io_connection_closed(pair);
    }

    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        if path.class == C::CLASS_ID {
            self.0.declares(path, service)
        } else {
            self.1.declares(path, service)
        }
    }

    fn contains(class: u16) -> bool {
        class == C::CLASS_ID || Rest::contains(class)
    }

    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        self.1.for_each_class_id(visit);
        visit(C::CLASS_ID);
    }

    fn route(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, ExplicitError> {
        if request.path.class == C::CLASS_ID {
            self.0.dispatch(request, output)
        } else {
            self.1.route(request, output)
        }
    }
}

impl<Classes: ClassList> StaticDictionary<Classes> {
    /// Registers an additional CIP class in this dictionary.
    ///
    /// # Errors
    ///
    /// Returns [`DuplicateClass`] if a class with `C::CLASS_ID` is already present.
    pub fn with<C: CipClass>(
        self,
        class: C,
    ) -> Result<StaticDictionary<(C, Classes)>, DuplicateClass> {
        if Classes::contains(C::CLASS_ID) {
            return Err(DuplicateClass(C::CLASS_ID));
        }
        Ok(StaticDictionary {
            classes: (class, self.classes),
        })
    }
}

impl<Classes: ClassList> ObjectDictionary for StaticDictionary<Classes> {
    fn connection_timed_out(&mut self, instance: u16, action: WatchdogTimeoutAction) {
        self.classes.connection_timed_out(instance, action);
    }
    fn io_data_received(&mut self) {
        self.classes.io_data_received();
    }
    fn validate_io_assemblies(&self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.classes.validate_io_assemblies(pair)
    }
    fn io_connection_opened(&mut self, pair: IoAssemblyPair) {
        self.classes.io_connection_opened(pair);
    }
    fn try_io_connection_opened(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.classes.try_io_connection_opened(pair)
    }
    fn io_connection_closed(&mut self, pair: IoAssemblyPair) {
        self.classes.io_connection_closed(pair);
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        self.classes.declares(path, service)
    }

    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        self.classes.for_each_class_id(visit);
    }

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.classes.route(request, output)
    }
}

impl<Classes: ClassList> RoutedDictionary for StaticDictionary<Classes> {
    fn reserves_class(&self, id: u16) -> bool {
        Classes::contains(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
    struct Counter<const ID: u16>(u8);

    impl<const ID: u16> CipClass for Counter<ID> {
        const CLASS_ID: u16 = ID;

        fn dispatch(
            &mut self,
            request: Request<'_>,
            output: &mut [u8],
        ) -> Result<usize, ExplicitError> {
            if request.path.instance != 1 {
                return Err(CipError::ObjectDoesNotExist.into());
            }
            let result = output.first_mut().ok_or(CipError::ReplyDataTooLarge)?;
            *result = self.0;
            self.0 += 1;
            Ok(1)
        }
    }

    #[test]
    fn routes_to_inline_instances_and_preserves_class_errors() {
        // CIP Vol. 1 Ed. 3.37 §2-4, Ch. 4 and Table B-1.1.
        let mut classes = StaticDictionary::new()
            .with(Counter::<1>(10))
            .unwrap()
            .with(Counter::<0x1234>(20))
            .unwrap();
        let mut out = [0; 1];
        for (id, expected) in [(1, 10), (0x1234, 20), (1, 11)] {
            assert_eq!(
                classes.dispatch(Request::get_attribute(id, 1, 1), &mut out),
                Ok(1)
            );
            assert_eq!(out, [expected]);
        }
        assert_eq!(
            classes.dispatch(Request::get_attribute(2, 1, 1), &mut out),
            Err(ExplicitError::from(CipError::PathDestinationUnknown))
        );
        assert_eq!(
            classes.dispatch(Request::get_attribute(1, 9, 1), &mut out),
            Err(ExplicitError::from(CipError::ObjectDoesNotExist))
        );
        assert_eq!(
            classes.dispatch(Request::get_attribute(1, 1, 1), &mut []),
            Err(ExplicitError::from(CipError::ReplyDataTooLarge))
        );
        assert_eq!(CipError::PathDestinationUnknown.as_u8(), 0x05);
        assert_eq!(CipError::ObjectDoesNotExist.as_u8(), 0x16);
    }

    #[test]
    fn rejects_duplicate_class_even_when_separated_by_another_entry() {
        let classes = StaticDictionary::new()
            .with(Counter::<1>(0))
            .unwrap()
            .with(Counter::<2>(0))
            .unwrap();
        let err = classes.with(Counter::<1>(0)).unwrap_err();
        assert_eq!(err, DuplicateClass(1));
        assert_eq!(err.class_id(), 1);
    }

    #[test]
    fn visits_all_class_ids_across_composed_dictionaries() {
        let base = StaticDictionary::new()
            .with(Counter::<0x04>(0))
            .unwrap()
            .with(Counter::<0x30>(0))
            .unwrap();
        let ext = StaticDictionary::new()
            .with(Counter::<0x30>(0))
            .unwrap()
            .with(Counter::<0x70>(0))
            .unwrap();
        let wrapped = DeclaredDictionary::new(ext, |path: ObjectPath, _| path.class == 0x70);
        let composed = ExtendedDictionary::new(base, wrapped);

        let mut ids = [0u16; 8];
        let mut count = 0;
        composed.for_each_class_id(&mut |id| {
            if !ids[..count].contains(&id) {
                ids[count] = id;
                count += 1;
            }
        });
        assert_eq!(count, 3);
        assert_eq!(&ids[..count], &[0x04, 0x30, 0x70]);
    }

    #[test]
    fn static_dictionary_reserves_class_deduplicates_extended_visit() {
        let base = StaticDictionary::new()
            .with(Counter::<0x04>(0))
            .unwrap()
            .with(Counter::<0x30>(0))
            .unwrap();
        let ext = StaticDictionary::new()
            .with(Counter::<0x30>(0))
            .unwrap()
            .with(Counter::<0x70>(0))
            .unwrap();
        let wrapped = DeclaredDictionary::new(ext, |path: ObjectPath, _| path.class == 0x70);
        let composed = ExtendedDictionary::new(base, wrapped);

        assert!(composed.base.reserves_class(0x04));
        assert!(composed.base.reserves_class(0x30));
        assert!(!composed.base.reserves_class(0x70));

        let mut ids = [0u16; 8];
        let mut count = 0;
        composed.for_each_class_id(&mut |id| {
            if let Some(slot) = ids.get_mut(count) {
                *slot = id;
            }
            count += 1;
        });
        assert_eq!(count, 3);
        assert_eq!(ids.get(..count), Some(&[0x04, 0x30, 0x70][..]));
    }

    #[test]
    fn declared_and_extended_dictionaries_forward_io_path_config() {
        const _: () = {
            const fn assert_error_bounds<T: Error + Send + Sync + 'static>() {}
            assert_error_bounds::<DuplicateClass>();
        };

        struct PathDict {
            input_inst: u16,
            input_size: usize,
            output_inst: u16,
            output_size: usize,
        }

        impl ObjectDictionary for PathDict {
            fn supports_io_path_config(&self) -> bool {
                true
            }
            fn resolve_io_assembly_size(
                &self,
                instance: u16,
                direction: IoDirection,
            ) -> Result<usize, CipError> {
                match direction {
                    IoDirection::Produced if instance == self.input_inst => Ok(self.input_size),
                    IoDirection::Consumed if instance == self.output_inst => Ok(self.output_size),
                    _ => Err(CipError::InvalidAttributeValue),
                }
            }
            fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
                Err(CipError::PathDestinationUnknown.into())
            }
        }

        let base = DeclaredDictionary::new(
            PathDict {
                input_inst: 6,
                input_size: 4,
                output_inst: 8,
                output_size: 2,
            },
            |path: ObjectPath, svc| {
                path.class == class_id::ASSEMBLY
                    && path.attribute == Some(attr::assembly::DATA)
                    && ((svc == service::GET_ATTRIBUTE_SINGLE && path.instance == 6)
                        || (svc == service::SET_ATTRIBUTE_SINGLE && path.instance == 8))
            },
        );
        assert!(base.supports_io_path_config());
        assert_eq!(
            base.resolve_io_assembly_size(6, IoDirection::Produced),
            Ok(4)
        );
        assert_eq!(
            base.resolve_io_assembly_size(8, IoDirection::Consumed),
            Ok(2)
        );
        assert_eq!(
            base.resolve_io_assembly_size(99, IoDirection::Produced),
            Err(CipError::InvalidAttributeValue)
        );

        let ext = DeclaredDictionary::new(
            PathDict {
                input_inst: 100,
                input_size: 12,
                output_inst: 101,
                output_size: 8,
            },
            |path: ObjectPath, svc| {
                path.class == class_id::ASSEMBLY
                    && path.attribute == Some(attr::assembly::DATA)
                    && ((svc == service::GET_ATTRIBUTE_SINGLE && path.instance == 100)
                        || (svc == service::SET_ATTRIBUTE_SINGLE && path.instance == 101))
            },
        );
        let composed = ExtendedDictionary::new(base, ext);
        assert!(composed.supports_io_path_config());
        assert_eq!(
            composed.resolve_io_assembly_size(6, IoDirection::Produced),
            Ok(4)
        );
        assert_eq!(
            composed.resolve_io_assembly_size(8, IoDirection::Consumed),
            Ok(2)
        );
        assert_eq!(
            composed.resolve_io_assembly_size(100, IoDirection::Produced),
            Ok(12)
        );
        assert_eq!(
            composed.resolve_io_assembly_size(101, IoDirection::Consumed),
            Ok(8)
        );
        assert_eq!(
            composed.resolve_io_assembly_size(100, IoDirection::Consumed),
            Err(CipError::InvalidAttributeValue)
        );

        assert!(DuplicateClass(0x30).source().is_none());
    }
}
