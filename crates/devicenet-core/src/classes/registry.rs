//! Static server selection, duplicate checks and shared-context binding.

use self::schema::NonEmpty as _;
use super::{ClassDescriptor, ClassServer};
use crate::{CipError, ExplicitError, ObjectDictionary, ObjectPath, Request, RoutedDictionary};
use core::fmt;

/// Defines a type-level list of [`ClassServer`] implementations sharing a context.
///
/// Use [`ClassSet::bind`] to store the context in a dictionary, or
/// [`ClassSet::route`] to borrow a context that already lives in a device.
/// Registration does not allocate storage for the server types.
///
/// # Examples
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
/// use devicenet_core::{class_set, ClassDescriptor, ClassServer, ExplicitError, Request};
/// struct Vendor<const ID: u16>;
/// impl<const ID: u16> ClassServer<()> for Vendor<ID> {
///     const CLASS: ClassDescriptor = ClassDescriptor::new(ID, 1);
///     fn instance_service(_: &mut (), _: Request<'_>, _: &mut [u8])
///         -> Result<usize, ExplicitError> { Ok(0) }
/// }
/// type Bad = class_set!(Vendor<100>, Vendor<101>, Vendor<100>);
/// const _: devicenet_core::ClassDictionary<(), Bad> = devicenet_core::ClassDictionary::new(());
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
        pub(super) class: ClassDescriptor,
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
    }

    // Only a nonempty tuple has a head. This keeps the empty registry valid
    // for every operation, including compile-time enumeration.
    pub(super) trait NonEmpty<C: ?Sized> {
        const FIRST: Entry;
    }

    impl<C: ?Sized, S: ClassServer<C>, Tail: Schema<C>> NonEmpty<C> for (S, Tail) {
        const FIRST: Entry = Entry::prepend(S::CLASS, Tail::ENTRIES);
    }

    impl<C: ?Sized> Schema<C> for () {
        const ENTRIES: Option<&'static Entry> = None;
    }
    impl<C: ?Sized, S: ClassServer<C>, Tail: Schema<C>> Schema<C> for (S, Tail) {
        const ENTRIES: Option<&'static Entry> = Some(&<Self as NonEmpty<C>>::FIRST);
    }
}

/// Statically routed classes with a shared, borrowed context.
///
/// An unregistered class yields `None`. A disabled class is reserved and
/// returns [`CipError::PathDestinationUnknown`] (Vol. 1 Table B-1.1). A class that handled
/// the operation always returns `Some`, including when a service failed.
/// This prevents a second handler from retrying a failed write. Construct
/// the set with [`crate::class_set!`]. The empty set is valid.
pub trait ClassSet<C: ?Sized>: schema::Schema<C> {
    /// Number of registered classes, including disabled classes. This bounds
    /// the space needed by [`super::write_object_list_bounded`].
    const LEN: usize = Self::COUNT;
    /// Binds explicit-message servers to one context for use as an
    /// [`ObjectDictionary`] or extension dictionary. For a static initializer
    /// use [`ClassDictionary::new`].
    #[must_use]
    fn bind(context: C) -> ClassDictionary<C, Self>
    where
        C: Sized,
        Self: Sized,
    {
        ClassDictionary::new(context)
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
    /// Whether a class or instance exists at this instant. Backend errors
    /// also produce `false`. Use [`Self::check_instance`] to retain them.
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
    /// Routes a request, yielding `None` for an unregistered class or a
    /// claimed extension on an existing object.
    ///
    /// The matcher must be free of side effects. It runs only for extensible
    /// operations, before the dynamic instance check. A failed lookup returns
    /// `Some(Err(_))` so the caller cannot accidentally create the instance
    /// by invoking the extension.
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
        Self::FIRST.class.id == class || Tail::registered(ctx, class)
    }
    fn descriptors(visit: &mut dyn FnMut(ClassDescriptor)) {
        visit(Self::FIRST.class);
        Tail::descriptors(visit);
    }
    fn visit(ctx: &C, visit: &mut dyn FnMut(u16)) {
        if S::enabled(ctx) {
            visit(Self::FIRST.class.id);
        }
        Tail::visit(ctx, visit);
    }
    fn try_owns(ctx: &C, path: ObjectPath, service: u8) -> Result<bool, CipError> {
        if path.class != Self::FIRST.class.id {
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
        if class != Self::FIRST.class.id {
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
        if path.class != Self::FIRST.class.id {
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

/// A [`ClassSet`] bound to application state via [`ClassSet::bind`].
///
/// Suitable for explicit-only classes. Profiles with I/O or identity hooks
/// implement [`ObjectDictionary`] directly and call [`ClassSet::route`].
/// Only the context occupies space. Marker types need no constructor and
/// need not implement [`Debug`](core::fmt::Debug).
#[repr(transparent)]
pub struct ClassDictionary<C, Servers> {
    /// Application state shared by all classes.
    pub context: C,
    servers: core::marker::PhantomData<fn() -> Servers>,
}

impl<C, Servers: ClassSet<C>> ClassDictionary<C, Servers> {
    /// Binds a class set to its context, checking for duplicate class IDs
    /// during constant evaluation, even before the first dispatch.
    ///
    /// # Examples
    ///
    /// ```
    /// use devicenet_core::{ClassDictionary, ObjectDictionary, class_set};
    /// type Empty = class_set!();
    /// const EMPTY: ClassDictionary<u16, Empty> = ClassDictionary::new(7);
    /// assert_eq!(EMPTY.context, 7);
    /// assert_eq!(core::mem::size_of_val(&EMPTY), core::mem::size_of::<u16>());
    /// EMPTY.for_each_class_id(&mut |_| unreachable!());
    /// ```
    #[must_use]
    pub const fn new(context: C) -> Self {
        const {
            let _ = Servers::LEN;
        }
        Self {
            context,
            servers: core::marker::PhantomData,
        }
    }
}

impl<C, Servers: ClassSet<C>> ObjectDictionary for ClassDictionary<C, Servers> {
    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        Servers::visit(&self.context, visit);
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        self.try_declares(path, service).unwrap_or(true)
    }

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Servers::route(&mut self.context, request, output)
            .ok_or(CipError::PathDestinationUnknown)?
    }
}

impl<C, Servers: ClassSet<C>> RoutedDictionary for ClassDictionary<C, Servers> {
    fn reserves_class(&self, id: u16) -> bool {
        Servers::registered(&self.context, id)
    }

    fn try_declares(&self, path: ObjectPath, service: u8) -> Result<bool, CipError> {
        Servers::try_owns(&self.context, path, service)
    }

    fn dispatch_if_declared(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Option<Result<usize, ExplicitError>> {
        Servers::route_or_extend(&mut self.context, request, output, |_, _, _| true)
    }
}

// A registry stores only its context. Requiring the type-level server
// markers to implement Debug would unnecessarily constrain applications.
impl<C: fmt::Debug, Servers> fmt::Debug for ClassDictionary<C, Servers> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClassDictionary")
            .field("context", &self.context)
            .finish()
    }
}
