//! CIP class servers and their statically checked message router.
//!
//! A server type describes one class. The context is borrowed for one request,
//! so related classes can use one connection table or application state without
//! sharing mutable references between entries. See CIP Vol. 1 Ed. 3.37 §§4-3..4-7.

mod assembly;

pub use assembly::{AssemblyBackend, AssemblyClass};

use crate::objects::read_class_attributes;
use crate::protocol::{class_id, service};
use crate::{CipError, ExplicitError, ObjectPath, Request};

/// Public class code and revision of the supported object definition.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ClassDescriptor {
    /// Class code used in the request path and Message Router object list.
    pub id: u16,
    /// Class attribute 1, independent of the product firmware revision.
    pub revision: u16,
}

impl ClassDescriptor {
    /// Describes a CIP object class.
    #[must_use]
    pub const fn new(id: u16, revision: u16) -> Self {
        Self { id, revision }
    }
}

/// Identity with the original required instance attributes (Vol. 1 Table 5A-2.1).
pub const IDENTITY: ClassDescriptor = ClassDescriptor::new(class_id::IDENTITY, 1);
/// Message Router (Vol. 1 §5A-3).
pub const MESSAGE_ROUTER: ClassDescriptor = ClassDescriptor::new(class_id::MESSAGE_ROUTER, 1);
/// `DeviceNet` (Vol. 3 Ed. 1.16 Table 5-4.2).
pub const DEVICENET: ClassDescriptor = ClassDescriptor::new(class_id::DEVICENET, 2);
/// Assembly (Vol. 1 Table 5A-5.3).
pub const ASSEMBLY: ClassDescriptor = ClassDescriptor::new(class_id::ASSEMBLY, 3);
/// Connection without concurrent connections (Vol. 1 Table 3-4.1).
pub const CONNECTION: ClassDescriptor = ClassDescriptor::new(class_id::CONNECTION, 1);
/// Acknowledge Handler (Vol. 1 §5A-31).
pub const ACK_HANDLER: ClassDescriptor = ClassDescriptor::new(class_id::ACK_HANDLER, 1);

/// Visits mandatory `DeviceNet` classes (Vol. 3 Ed. 1.16 Table 6-2.1).
/// The configuration adds the optional Acknowledge Handler and the profile classes.
pub fn visit_device_classes(visit: &mut dyn FnMut(u16)) {
    for class in [IDENTITY, MESSAGE_ROUTER, DEVICENET, CONNECTION] {
        visit(class.id);
    }
}

/// First short vendor class code.
pub const VENDOR_CLASS_MIN: u16 = 0x64;
/// Last short vendor class code.
pub const VENDOR_CLASS_MAX: u16 = 0xc7;
/// First extended vendor class code.
pub const VENDOR_CLASS_EXT_MIN: u16 = 0x300;
/// Last extended vendor class code.
pub const VENDOR_CLASS_EXT_MAX: u16 = 0x4ff;

/// CIP Vol. 1 Table 4-10.4 vendor class ranges.
#[must_use]
pub const fn is_valid_vendor_class(id: u16) -> bool {
    matches!(id, VENDOR_CLASS_MIN..=VENDOR_CLASS_MAX | VENDOR_CLASS_EXT_MIN..=VENDOR_CLASS_EXT_MAX)
}

/// Vendor attribute IDs extending an open class (Vol. 1 Tables 4-10.5 and 4-10.6).
#[must_use]
pub const fn is_vendor_attribute(id: u16) -> bool {
    matches!(id, 0x64..=0xc7 | 0x300..=0x4ff | 0x900..=0xcff)
}

/// Vendor services on open classes (Vol. 1 Table 4-10.8).
#[must_use]
pub const fn is_vendor_service(code: u8) -> bool {
    matches!(code, 0x32..=0x4a)
}

/// Whether an operation can be delegated to an extension of an open class.
#[must_use]
pub const fn is_vendor_operation(path: ObjectPath, code: u8) -> bool {
    is_vendor_service(code)
        || (matches!(
            code,
            service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE
        ) && matches!(path.attribute, Some(id) if is_vendor_attribute(id)))
}

/// Class attributes 2 and 3 (Vol. 1 Table 4-4.2). Sparse instances may have
/// a maximum ID greater than the number of instances.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct InstanceStats {
    /// Highest existing instance ID, or zero when empty.
    pub max: u16,
    /// Number of nonzero instances.
    pub count: u16,
}

impl InstanceStats {
    /// Instances numbered consecutively from 1 through `count`.
    #[must_use]
    pub const fn contiguous(count: u16) -> Self {
        Self { max: count, count }
    }
}

/// A CIP class whose services borrow their context for the duration of a request.
///
/// Use the narrowest context bound the implementation needs. A class can provide
/// different implementations for a scanner and an adapter. Calls through
/// [`ClassSet`] select only an enabled class matching the request path.
pub trait ClassServer<C: ?Sized> {
    /// Class code and public object revision.
    const CLASS: ClassDescriptor;

    /// Whether the current device configuration exposes this class.
    fn enabled(_ctx: &C) -> bool {
        true
    }

    /// Tests a nonzero instance ID. The default represents a singleton.
    fn instance_exists(_ctx: &C, instance: u16) -> bool {
        instance == 1
    }

    /// Validates a nonzero instance, allowing sparse backends to propagate errors.
    ///
    /// # Errors
    /// Returns the class-specific lookup error or an absent-instance status.
    fn check_instance(ctx: &C, instance: u16) -> Result<(), CipError> {
        if Self::instance_exists(ctx, instance) {
            Ok(())
        } else {
            Err(CipError::ObjectDoesNotExist)
        }
    }

    /// Reads live instance statistics for class attributes.
    ///
    /// # Errors
    /// Returns a backend error when enumeration fails.
    fn instance_stats(_ctx: &C) -> Result<InstanceStats, CipError> {
        Ok(InstanceStats::contiguous(1))
    }

    /// Reserves standard operations, including those currently unsupported.
    /// Only extensions of an existing object may claim other operations.
    fn owns(_ctx: &C, path: ObjectPath, service: u8) -> bool {
        is_valid_vendor_class(Self::CLASS.id) || !is_vendor_operation(path, service)
    }

    /// Handles class-level services (instance 0, Vol. 1 §4-4.1).
    ///
    /// # Errors
    /// Returns the status of the service, attribute, backend or reply buffer.
    fn class_service(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Ok(read_class_attributes(
            Self::CLASS.revision,
            || Self::instance_stats(ctx),
            request,
            output,
        )?)
    }

    /// Handles nonzero instances, including class-specific validation order.
    /// Invoke [`Self::check_instance`] before accessing a specific instance.
    ///
    /// # Errors
    /// Returns the exact CIP error including any additional status.
    fn instance_service(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError>;

    /// Dispatches a request already routed to this class (Vol. 1 §4-6).
    ///
    /// # Errors
    /// Preserves the result of the class or instance service.
    fn dispatch(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        if request.path.instance == 0 {
            Self::class_service(ctx, request, output)
        } else {
            Self::instance_service(ctx, request, output)
        }
    }
}

/// Common Get/Set Attribute Single server (Vol. 1 Appendix A).
///
/// The class checks its instance and handles specialized services before
/// invoking [`Self::attribute_service`]. A Get handler sees no request data,
/// and a Set handler can return response data, e.g. an accepted packet rate.
pub trait AttributeServer<C: ?Sized>: ClassServer<C> {
    /// Status for a Single request with no Attribute ID in the decoded path.
    const MISSING_ATTRIBUTE: CipError = CipError::AttributeNotSupported;

    /// Whether this attribute exists, independently of its access rights.
    fn supports_attribute(_ctx: &C, _instance: u16, _attribute: u16) -> bool {
        true
    }

    /// Reads a supported attribute.
    ///
    /// # Errors
    /// Returns an access, application or buffer error.
    fn get_attribute(
        ctx: &mut C,
        instance: u16,
        attribute: u16,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError>;

    /// Writes a supported attribute. Classes without this service reject Set.
    ///
    /// # Errors
    /// Returns a service, access, validation or application error.
    fn set_attribute(
        _ctx: &mut C,
        _instance: u16,
        _attribute: u16,
        _data: &[u8],
        _output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Err(CipError::ServiceNotSupported.into())
    }

    /// Decodes the common service and passes the validated attribute ID to the handler.
    ///
    /// # Errors
    /// Preserves unsupported service, unknown attribute and payload errors in that order.
    fn attribute_service(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        if !matches!(
            request.service,
            service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE
        ) {
            return Err(CipError::ServiceNotSupported.into());
        }
        let instance = request.path.instance;
        let attribute = request.path.attribute.ok_or(Self::MISSING_ATTRIBUTE)?;
        if !Self::supports_attribute(ctx, instance, attribute) {
            return Err(CipError::AttributeNotSupported.into());
        }
        if request.service == service::SET_ATTRIBUTE_SINGLE {
            Self::set_attribute(ctx, instance, attribute, request.data, output)
        } else if request.data.is_empty() {
            Self::get_attribute(ctx, instance, attribute, output)
        } else {
            Err(CipError::TooMuchData.into())
        }
    }
}

/// Defines a type-level list of [`ClassServer`] implementations sharing a context.
///
/// ```
/// use devicenet_core::{class_set, ClassDescriptor, ClassServer, ClassSet, ObjectDictionary,
///                      CipError, ExplicitError, Request};
/// struct Meter;
/// impl ClassServer<u32> for Meter {
///     const CLASS: ClassDescriptor = ClassDescriptor::new(0x64, 1);
///     fn instance_service(value: &mut u32, req: Request<'_>, out: &mut [u8])
///         -> Result<usize, ExplicitError>
///     {
///         Self::check_instance(value, req.path.instance)?;
///         if req.path.attribute != Some(1) {
///             return Err(CipError::AttributeNotSupported.into());
///         }
///         devicenet_core::objects::read_only(req)?;
///         Ok(devicenet_core::objects::write_value(out, &value.to_le_bytes())?)
///     }
/// }
/// type Objects = class_set!(Meter);
/// let mut out = [0; 4];
/// let req = Request::get_attribute(0x64, 1, 1);
/// let mut dictionary = Objects::bind(42);
/// assert_eq!(dictionary.dispatch(req, &mut out), Ok(4));
/// assert_eq!(u32::from_le_bytes(out), 42);
/// ```
///
/// Class codes are unique (Vol. 1 §4-3). Even a non-adjacent duplicate
/// fails during constant evaluation, before any requests are handled.
///
/// ```compile_fail,E0080
/// use devicenet_core::{class_set, ClassDescriptor, ClassServer, ClassSet, ExplicitError, Request};
/// struct Vendor<const ID: u16>;
/// impl<const ID: u16> ClassServer<()> for Vendor<ID> {
///     const CLASS: ClassDescriptor = ClassDescriptor::new(ID, 1);
///     fn instance_service(_: &mut (), _: Request<'_>, _: &mut [u8])
///         -> Result<usize, ExplicitError> { Ok(0) }
/// }
/// type Bad = class_set!(Vendor<100>, Vendor<101>, Vendor<100>);
/// const _: usize = <Bad as ClassSet<()>>::LEN;
/// ```
#[macro_export]
macro_rules! class_set {
    () => { () };
    ($first:ty $(, $rest:ty)* $(,)?) => {
        ($first, $crate::class_set!($($rest),*))
    };
}

// The linked list exists only during constant evaluation. The service path
// compares immediate class IDs, with no heap, lookup table or function pointers.
mod schema {
    use super::{ClassDescriptor, ClassServer};

    #[derive(Debug)]
    pub struct Entry {
        class: ClassDescriptor,
        next: Option<&'static Self>,
        len: usize,
    }

    impl Entry {
        const fn prepend(class: ClassDescriptor, next: Option<&'static Self>) -> Self {
            let mut cursor = next;
            let mut len = 1;
            while let Some(other) = cursor {
                assert!(other.class.id != class.id, "duplicate CIP class code");
                len += 1;
                cursor = other.next;
            }
            Self { class, next, len }
        }
    }

    pub trait Schema<C: ?Sized> {
        const ENTRIES: Option<&'static Entry>;
        const COUNT: usize = match Self::ENTRIES {
            Some(head) => head.len,
            None => 0,
        };
        const FIRST: ClassDescriptor = Self::ENTRIES.expect("nonempty class set").class;
    }

    impl<C: ?Sized> Schema<C> for () {
        const ENTRIES: Option<&'static Entry> = None;
    }
    impl<C: ?Sized, S: ClassServer<C>, Tail: Schema<C>> Schema<C> for (S, Tail) {
        const ENTRIES: Option<&'static Entry> = Some(&Entry::prepend(S::CLASS, Tail::ENTRIES));
    }
}

/// Statically routed classes with a shared, borrowed context.
///
/// An unregistered class yields `None`. A disabled class is reserved and
/// returns `PathDestinationUnknown` (Vol. 1 Table B-1.1). A class that handled
/// the operation always returns `Some`, including when a service failed.
/// This prevents a second handler from retrying a failed write.
pub trait ClassSet<C: ?Sized>: schema::Schema<C> {
    /// Upper bound on enabled classes, usable for fixed-capacity storage.
    const LEN: usize = Self::COUNT;
    /// Binds explicit-message servers to one context for use as an
    /// [`ObjectDictionary`](crate::ObjectDictionary) or extension dictionary.
    fn bind(context: C) -> crate::ClassDictionary<C, Self>
    where
        C: Sized,
        Self: Sized,
    {
        crate::ClassDictionary {
            context,
            servers: core::marker::PhantomData,
        }
    }
    /// Whether the registry reserves this code, even for a disabled class.
    fn registered(ctx: &C, class: u16) -> bool;
    /// Enumerates the public definitions, including optional classes.
    fn descriptors(visit: &mut dyn FnMut(ClassDescriptor));
    /// Enumerates enabled classes, in registration order.
    fn visit(ctx: &C, visit: &mut dyn FnMut(u16));
    /// Reserves standard operations and prevents extensions from making a
    /// disabled class or a missing instance visible. Unregistered IDs pass through.
    ///
    /// # Errors
    /// Returns the instance lookup error on an otherwise extensible path.
    fn try_owns(ctx: &C, path: ObjectPath, service: u8) -> Result<bool, CipError>;
    /// Looks up a class (instance zero) or validates an instance.
    ///
    /// # Errors
    /// Returns the lookup error if the class or instance is unavailable.
    fn check_instance(ctx: &C, class: u16, instance: u16) -> Result<(), CipError>;
    /// Whether a class or instance exists at this instant.
    fn contains_instance(ctx: &C, class: u16, instance: u16) -> bool {
        Self::check_instance(ctx, class, instance).is_ok()
    }
    /// Routes a service to the class selected by the request path.
    fn route(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Option<Result<usize, ExplicitError>> {
        Self::route_or_extend(ctx, request, output, |_, _, _| false)
    }
    /// Also yields `None` for a declared extension on an existing object.
    /// The matcher is evaluated only for operations the class allows extending.
    fn route_or_extend(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
        claims: impl FnOnce(&C, ObjectPath, u8) -> bool,
    ) -> Option<Result<usize, ExplicitError>>;
}

impl<C: ?Sized> ClassSet<C> for () {
    fn registered(_: &C, _: u16) -> bool {
        false
    }
    fn descriptors(_: &mut dyn FnMut(ClassDescriptor)) {}
    fn visit(_: &C, _: &mut dyn FnMut(u16)) {}
    fn try_owns(_: &C, _: ObjectPath, _: u8) -> Result<bool, CipError> {
        Ok(false)
    }
    fn check_instance(_: &C, _: u16, _: u16) -> Result<(), CipError> {
        Err(CipError::PathDestinationUnknown)
    }
    fn route_or_extend(
        _: &mut C,
        _: Request<'_>,
        _: &mut [u8],
        _: impl FnOnce(&C, ObjectPath, u8) -> bool,
    ) -> Option<Result<usize, ExplicitError>> {
        None
    }
}

impl<C: ?Sized, S: ClassServer<C>, Tail: ClassSet<C>> ClassSet<C> for (S, Tail) {
    fn registered(ctx: &C, class: u16) -> bool {
        <Self as schema::Schema<C>>::FIRST.id == class || Tail::registered(ctx, class)
    }
    fn descriptors(visit: &mut dyn FnMut(ClassDescriptor)) {
        visit(<Self as schema::Schema<C>>::FIRST);
        Tail::descriptors(visit);
    }
    fn visit(ctx: &C, visit: &mut dyn FnMut(u16)) {
        if S::enabled(ctx) {
            visit(<Self as schema::Schema<C>>::FIRST.id);
        }
        Tail::visit(ctx, visit);
    }
    fn try_owns(ctx: &C, path: ObjectPath, service: u8) -> Result<bool, CipError> {
        if path.class != <Self as schema::Schema<C>>::FIRST.id {
            return Tail::try_owns(ctx, path, service);
        }
        if !S::enabled(ctx) || S::owns(ctx, path, service) {
            return Ok(true);
        }
        if path.instance != 0 {
            S::check_instance(ctx, path.instance)?;
        }
        Ok(false)
    }
    fn check_instance(ctx: &C, class: u16, instance: u16) -> Result<(), CipError> {
        if class != <Self as schema::Schema<C>>::FIRST.id {
            return Tail::check_instance(ctx, class, instance);
        }
        if !S::enabled(ctx) {
            return Err(CipError::PathDestinationUnknown);
        }
        if instance == 0 {
            Ok(())
        } else {
            S::check_instance(ctx, instance)
        }
    }
    fn route_or_extend(
        ctx: &mut C,
        req: Request<'_>,
        output: &mut [u8],
        claims: impl FnOnce(&C, ObjectPath, u8) -> bool,
    ) -> Option<Result<usize, ExplicitError>> {
        let path = req.path;
        if path.class != <Self as schema::Schema<C>>::FIRST.id {
            return Tail::route_or_extend(ctx, req, output, claims);
        }
        if !S::enabled(ctx) {
            return Some(Err(CipError::PathDestinationUnknown.into()));
        }
        if !S::owns(ctx, path, req.service) && claims(ctx, path, req.service) {
            if path.instance != 0
                && let Err(err) = S::check_instance(ctx, path.instance)
            {
                return Some(Err(err.into()));
            }
            return None;
        }
        Some(S::dispatch(ctx, req, output))
    }
}

/// Writes Message Router `Object_list` (Vol. 1 Table 5A-3.2) as a UINT count
/// followed by unique, ascending class IDs. A 64-class limit bounds stack use.
///
/// # Errors
/// Returns [`CipError::ReplyDataTooLarge`] without writing a partial list if the
/// class limit or the output capacity would be exceeded.
pub fn write_object_list(
    output: &mut [u8],
    enumerate: impl FnOnce(&mut dyn FnMut(u16)),
) -> Result<usize, CipError> {
    write_object_list_bounded::<64>(output, enumerate)
}

/// Encodes [`write_object_list`] with a caller-supplied bound on distinct classes.
/// For a closed set of servers, [`ClassSet::LEN`] suffices.
///
/// # Errors
/// Returns [`CipError::ReplyDataTooLarge`] on capacity overflow.
pub fn write_object_list_bounded<const N: usize>(
    output: &mut [u8],
    enumerate: impl FnOnce(&mut dyn FnMut(u16)),
) -> Result<usize, CipError> {
    let mut classes = [0u16; N];
    let mut count = 0usize;
    let mut overflow = false;
    enumerate(&mut |id| {
        let Some(active) = classes.get(..count) else {
            return;
        };
        let Err(at) = active.binary_search(&id) else {
            return;
        };
        let Some(tail) = classes.get_mut(at..=count) else {
            overflow = true;
            return;
        };
        // Carry a single displaced UINT. A slice rotation links the full
        // compiler-builtins memmove even on small Cortex-M0 configurations.
        let mut carry = id;
        for slot in tail {
            core::mem::swap(slot, &mut carry);
        }
        count += 1;
    });
    if overflow {
        return Err(CipError::ReplyDataTooLarge);
    }
    let bytes = (count + 1) * 2;
    let dest = output.get_mut(..bytes).ok_or(CipError::ReplyDataTooLarge)?;
    let n = u16::try_from(count).map_err(|_overflow| CipError::ReplyDataTooLarge)?;
    for (word, id) in dest
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(core::iter::once(n).chain(classes.iter().copied()))
    {
        *word = id.to_le_bytes();
    }
    Ok(bytes)
}
