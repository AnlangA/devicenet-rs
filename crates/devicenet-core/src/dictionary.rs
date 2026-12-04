use crate::protocol::{attr, class_id, service};
use crate::{
    CipClass, CipError, ExplicitError, IoDirection, ObjectDictionary, ObjectPath, Request,
    ResetKind,
};
use core::error::Error;
use core::fmt;

/// Dictionary that declares which CIP operations it handles without executing them.
pub trait RoutedDictionary: ObjectDictionary {
    /// Reports whether this dictionary owns the `(path, service)` operation.
    ///
    /// Matches class, instance, attribute, and service independently of payload,
    /// access permissions, and current object state. Declare standard access to
    /// a known attribute even when that access is denied (for example, `Set` on
    /// a read-only attribute).
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        self.claims_extension(path, service)
    }
}

/// Wrapper that supplies route metadata for an existing [`ObjectDictionary`].
///
/// The matcher inspects only `(path, service)` and must not trigger application
/// side effects.
#[derive(Debug)]
pub struct DeclaredDictionary<D, M> {
    /// Wrapped inner dictionary.
    pub dictionary: D,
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
    fn identity_status(&self) -> u16 {
        self.dictionary.identity_status()
    }
    fn reset_application(&mut self, kind: ResetKind) {
        self.dictionary.reset_application(kind);
    }
    fn class_ids(&self, out: &mut [u16]) -> usize {
        self.dictionary.class_ids(out)
    }

    fn validate_io_assemblies(
        &self,
        input: Option<u16>,
        output: Option<u16>,
    ) -> Result<(), CipError> {
        self.dictionary.validate_io_assemblies(input, output)
    }
    fn io_connection_opened(&mut self, input: Option<u16>, output: Option<u16>) {
        self.dictionary.io_connection_opened(input, output);
    }
    fn io_connection_closed(&mut self, input: Option<u16>, output: Option<u16>) {
        self.dictionary.io_connection_closed(input, output);
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        (self.matcher)(path, service)
    }

    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
        self.dictionary.dispatch(request, output)
    }

    fn dispatch_explicit(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.dictionary.dispatch_explicit(request, output)
    }
}

impl<D: ObjectDictionary, M: Fn(ObjectPath, u8) -> bool> RoutedDictionary
    for DeclaredDictionary<D, M>
{
}

/// Composed dictionary that extends a base [`RoutedDictionary`] without overriding it.
///
/// Operations declared by `base` always take precedence, and `base` also handles
/// undeclared requests so its precise [`CipError`] codes are preserved. Both
/// dictionaries are stored inline and may be wrapped in another
/// [`ExtendedDictionary`].
#[derive(Debug)]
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

#[derive(Default)]
struct Endpoints {
    input: Option<u16>,
    output: Option<u16>,
}

impl Endpoints {
    fn used(&self) -> bool {
        self.input.is_some() || self.output.is_some()
    }
}

impl<Base: RoutedDictionary, Extension: RoutedDictionary> ExtendedDictionary<Base, Extension> {
    fn base_owns(&self, path: ObjectPath, service: u8) -> bool {
        self.base.declares(path, service) || !self.extension.declares(path, service)
    }

    /// Use the same class/instance ownership at I/O establishment as at data dispatch.
    fn io_owners(&self, input: Option<u16>, output: Option<u16>) -> (Endpoints, Endpoints) {
        let mut base = Endpoints::default();
        let mut extension = Endpoints::default();
        for (instance, svc) in [
            (input, service::GET_ATTRIBUTE_SINGLE),
            (output, service::SET_ATTRIBUTE_SINGLE),
        ] {
            let Some(id) = instance else { continue };
            let path = ObjectPath {
                class: class_id::ASSEMBLY,
                instance: id,
                attribute: Some(attr::assembly::DATA),
            };
            let owner = if self.base_owns(path, svc) {
                &mut base
            } else {
                &mut extension
            };
            if svc == service::GET_ATTRIBUTE_SINGLE {
                owner.input = Some(id);
            } else {
                owner.output = Some(id);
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
        let path = ObjectPath {
            class: class_id::ASSEMBLY,
            instance,
            attribute: Some(attr::assembly::DATA),
        };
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
    fn product_name(&self) -> &str {
        self.base.product_name()
    }
    fn identity_status(&self) -> u16 {
        self.base.identity_status() | self.extension.identity_status()
    }
    fn reset_application(&mut self, kind: ResetKind) {
        self.base.reset_application(kind);
        self.extension.reset_application(kind);
    }
    fn class_ids(&self, out: &mut [u16]) -> usize {
        const EXT_CLASS_ID_CAP: usize = 64;
        let base_len = self.base.class_ids(out);
        if base_len >= out.len() {
            return out.len();
        }
        let mut ext_buf = [0u16; EXT_CLASS_ID_CAP];
        let ext_len = self.extension.class_ids(&mut ext_buf);
        let mut total = base_len;
        for &class_id in &ext_buf[..ext_len.min(EXT_CLASS_ID_CAP)] {
            if total == out.len() {
                break;
            }
            if !out[..total].contains(&class_id) {
                out[total] = class_id;
                total += 1;
            }
        }
        total
    }

    fn validate_io_assemblies(
        &self,
        input: Option<u16>,
        output: Option<u16>,
    ) -> Result<(), CipError> {
        let (base, ext) = self.io_owners(input, output);
        if base.used() {
            self.base.validate_io_assemblies(base.input, base.output)?;
        }
        if ext.used() {
            self.extension
                .validate_io_assemblies(ext.input, ext.output)?;
        }
        Ok(())
    }
    fn io_connection_opened(&mut self, input: Option<u16>, output: Option<u16>) {
        let (base, ext) = self.io_owners(input, output);
        if base.used() {
            self.base.io_connection_opened(base.input, base.output);
        }
        if ext.used() {
            self.extension.io_connection_opened(ext.input, ext.output);
        }
    }
    fn io_connection_closed(&mut self, input: Option<u16>, output: Option<u16>) {
        let (base, ext) = self.io_owners(input, output);
        if base.used() {
            self.base.io_connection_closed(base.input, base.output);
        }
        if ext.used() {
            self.extension.io_connection_closed(ext.input, ext.output);
        }
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        self.base.declares(path, service) || self.extension.declares(path, service)
    }

    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
        if self.base_owns(request.path, request.service) {
            self.base.dispatch(request, output)
        } else {
            self.extension.dispatch(request, output)
        }
    }

    fn dispatch_explicit(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        if self.base_owns(request.path, request.service) {
            self.base.dispatch_explicit(request, output)
        } else {
            self.extension.dispatch_explicit(request, output)
        }
    }
}

impl<Base: RoutedDictionary, Extension: RoutedDictionary> RoutedDictionary
    for ExtendedDictionary<Base, Extension>
{
}

/// Inline CIP dispatch table built by chaining [`StaticDictionary::with`] at startup.
///
/// Each registered [`CipClass`] is stored inline alongside its application state.
///
/// # Examples
///
/// ```
/// use devicenet_core::{
///     CipClass, CipError, ObjectDictionary, ObjectPath, Request, StaticDictionary,
/// };
/// use devicenet_core::protocol::service;
///
/// struct VendorObject(u8);
///
/// impl CipClass for VendorObject {
///     const CLASS_ID: u16 = 0x64;
///
///     fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
///         if req.path.instance != 1 {
///             return Err(CipError::ObjectDoesNotExist);
///         }
///         let slot = out.first_mut().ok_or(CipError::ReplyDataTooLarge)?;
///         *slot = self.0;
///         Ok(1)
///     }
/// }
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut dict = StaticDictionary::new().with(VendorObject(0x2A))?;
/// let req = Request {
///     service: service::GET_ATTRIBUTE_SINGLE,
///     path: ObjectPath { class: 0x64, instance: 1, attribute: Some(1) },
///     data: &[],
/// };
/// let mut buf = [0u8; 4];
/// let len = dict.dispatch(req, &mut buf)?;
/// assert_eq!(&buf[..len], &[0x2A]);
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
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

impl Default for StaticDictionary {
    fn default() -> Self {
        Self::new()
    }
}

/// Error returned by [`StaticDictionary::with`] when a CIP class ID is already registered.
///
/// Contains the colliding 16-bit CIP class ID.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DuplicateClass(
    /// Duplicate CIP class identifier.
    pub u16,
);

impl fmt::Display for DuplicateClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "duplicate CIP class 0x{:04x}", self.0)
    }
}

impl Error for DuplicateClass {}

/// Type-level list of [`CipClass`] entries stored inline inside [`StaticDictionary`].
pub trait ClassList {
    /// Notifies all registered classes that a valid consumed I/O image was delivered.
    fn io_data_received(&mut self) {}
    /// Validates both I/O assembly endpoint IDs across all registered classes.
    ///
    /// # Errors
    ///
    /// Returns the first [`CipError`] produced by any class rejecting the pairing.
    fn validate_io_assemblies(
        &self,
        _input: Option<u16>,
        _output: Option<u16>,
    ) -> Result<(), CipError> {
        Ok(())
    }
    /// Notifies all registered classes once after an I/O connection becomes established.
    fn io_connection_opened(&mut self, _input: Option<u16>, _output: Option<u16>) {}
    /// Notifies all registered classes once when an I/O connection closes or times out.
    fn io_connection_closed(&mut self, _input: Option<u16>, _output: Option<u16>) {}

    /// Reports whether `class` is already present in this type-level list.
    fn contains(class: u16) -> bool;
    /// Writes all registered CIP class IDs into `out` and returns the count written.
    fn class_ids(&self, out: &mut [u16]) -> usize;
    /// Reports whether any registered class declares ownership of `(path, service)`.
    fn declares(&self, path: ObjectPath, service: u8) -> bool;
    /// Routes a CIP request to the matching registered class.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::PathDestinationUnknown`] if no class matches, or
    /// propagates any [`CipError`] returned by the target class.
    fn route(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError>;
    /// Routes an explicit CIP request to the matching registered class.
    ///
    /// # Errors
    ///
    /// Returns an [`ExplicitError`] if no class matches or the target class rejects
    /// the request.
    fn route_explicit(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.route(request, output).map_err(ExplicitError::from)
    }
}

impl ClassList for () {
    fn declares(&self, _: ObjectPath, _: u8) -> bool {
        false
    }

    fn contains(_: u16) -> bool {
        false
    }

    fn class_ids(&self, _out: &mut [u16]) -> usize {
        0
    }

    fn route(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, CipError> {
        Err(CipError::PathDestinationUnknown)
    }
}

impl<C: CipClass, Rest: ClassList> ClassList for (C, Rest) {
    fn io_data_received(&mut self) {
        self.0.io_data_received();
        self.1.io_data_received();
    }
    fn validate_io_assemblies(
        &self,
        input: Option<u16>,
        output: Option<u16>,
    ) -> Result<(), CipError> {
        self.0.validate_io_assemblies(input, output)?;
        self.1.validate_io_assemblies(input, output)
    }
    fn io_connection_opened(&mut self, input: Option<u16>, output: Option<u16>) {
        self.0.io_connection_opened(input, output);
        self.1.io_connection_opened(input, output);
    }
    fn io_connection_closed(&mut self, input: Option<u16>, output: Option<u16>) {
        self.0.io_connection_closed(input, output);
        self.1.io_connection_closed(input, output);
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

    fn class_ids(&self, out: &mut [u16]) -> usize {
        let written = self.1.class_ids(out);
        if let Some(slot) = out.get_mut(written) {
            *slot = C::CLASS_ID;
            written + 1
        } else {
            written
        }
    }

    fn route(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
        if request.path.class == C::CLASS_ID {
            self.0.dispatch(request, output)
        } else {
            self.1.route(request, output)
        }
    }

    fn route_explicit(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        if request.path.class == C::CLASS_ID {
            self.0.dispatch_explicit(request, output)
        } else {
            self.1.route_explicit(request, output)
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
    fn io_data_received(&mut self) {
        self.classes.io_data_received();
    }
    fn validate_io_assemblies(
        &self,
        input: Option<u16>,
        output: Option<u16>,
    ) -> Result<(), CipError> {
        self.classes.validate_io_assemblies(input, output)
    }
    fn io_connection_opened(&mut self, input: Option<u16>, output: Option<u16>) {
        self.classes.io_connection_opened(input, output);
    }
    fn io_connection_closed(&mut self, input: Option<u16>, output: Option<u16>) {
        self.classes.io_connection_closed(input, output);
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        self.classes.declares(path, service)
    }

    fn class_ids(&self, out: &mut [u16]) -> usize {
        self.classes.class_ids(out)
    }

    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
        self.classes.route(request, output)
    }

    fn dispatch_explicit(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.classes.route_explicit(request, output)
    }
}

impl<Classes: ClassList> RoutedDictionary for StaticDictionary<Classes> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ObjectPath;

    #[derive(Debug)]
    struct Counter<const ID: u16>(u8);

    impl<const ID: u16> CipClass for Counter<ID> {
        const CLASS_ID: u16 = ID;

        fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
            if request.path.instance != 1 {
                return Err(CipError::ObjectDoesNotExist);
            }
            let result = output.first_mut().ok_or(CipError::ReplyDataTooLarge)?;
            *result = self.0;
            self.0 += 1;
            Ok(1)
        }
    }

    fn request(class: u16, instance: u16) -> Request<'static> {
        Request {
            service: 0x0e,
            path: ObjectPath {
                class,
                instance,
                attribute: Some(1),
            },
            data: &[],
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
            assert_eq!(classes.dispatch(request(id, 1), &mut out), Ok(1));
            assert_eq!(out, [expected]);
        }
        assert_eq!(
            classes.dispatch(request(2, 1), &mut out),
            Err(CipError::PathDestinationUnknown)
        );
        assert_eq!(
            classes.dispatch(request(1, 9), &mut out),
            Err(CipError::ObjectDoesNotExist)
        );
        assert_eq!(
            classes.dispatch(request(1, 1), &mut []),
            Err(CipError::ReplyDataTooLarge)
        );
        assert_eq!(CipError::PathDestinationUnknown.code(), 0x05);
        assert_eq!(CipError::ObjectDoesNotExist.code(), 0x16);
    }

    #[test]
    fn rejects_duplicate_class_even_when_separated_by_another_entry() {
        let classes = StaticDictionary::new()
            .with(Counter::<1>(0))
            .unwrap()
            .with(Counter::<2>(0))
            .unwrap();
        assert_eq!(
            classes.with(Counter::<1>(0)).unwrap_err(),
            DuplicateClass(1)
        );
    }

    #[test]
    fn enumerates_unique_class_ids_across_composed_dictionaries() {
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
        let count = composed.class_ids(&mut ids);
        assert_eq!(count, 3);
        assert_eq!(&ids[..count], &[0x04, 0x30, 0x70]);

        let mut tiny = [0u16; 2];
        assert_eq!(composed.class_ids(&mut tiny), 2);
        assert_eq!(tiny, [0x04, 0x30]);
        assert_eq!(composed.class_ids(&mut []), 0);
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
            fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, CipError> {
                Err(CipError::PathDestinationUnknown)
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
