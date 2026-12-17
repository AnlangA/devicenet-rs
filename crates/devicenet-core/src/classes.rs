//! CIP class servers and their statically checked message router.
//!
//! A server type describes one class. The context is borrowed for one request,
//! so related classes can use one connection table or application state without
//! sharing mutable references between entries. See CIP Vol. 1 Ed. 3.37 §§4-3..4-7.
//!
//! # Implementing a server
//!
//! 1. Implement [`ClassServer`] on a marker type. The default metadata describes
//!    one instance, numbered 1. For sparse or dynamic IDs, keep
//!    [`ClassServer::check_instance`] and [`ClassServer::instance_stats`] consistent.
//! 2. Handle class-specific services, then use [`AttributeServer`] for single
//!    attribute reads and writes. Static Assembly servers can implement
//!    [`AssemblyBackend`] instead and register [`AssemblyClass`].
//! 3. List the markers in [`crate::class_set!`]. [`ClassSet::visit`] reports the
//!    enabled classes for [`write_object_list`]. [`ClassSet::registered`] also
//!    includes reserved classes disabled in this configuration.
//!
//! An [`ObjectPath`] with instance zero addresses the class itself. Each
//! server owns the decision to allow a service at class or instance level.
//! Keep node timers, transaction completion and persistence in the context.

mod assembly;
mod registry;

pub use registry::{ClassDictionary, ClassSet};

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
///
/// # Examples
///
/// ```
/// use devicenet_core::classes::{is_valid_vendor_class, is_vendor_attribute};
///
/// assert!(is_vendor_attribute(100));
/// assert!(!is_vendor_attribute(200));
/// assert!(is_vendor_attribute(0x900));
/// assert!(!is_valid_vendor_class(0x900));
/// ```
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
///
/// # Service contract
///
/// [`Self::class_service`] receives instance zero. [`Self::instance_service`]
/// receives a nonzero ID, which can still be missing. Validate the ID before
/// application access. A backend that resolves a row for an operation may
/// reuse that row instead of performing a second lookup.
///
/// Write only the response service data. On success, return the number of
/// bytes initialized in the caller's buffer, including zero for an empty
/// reply. Check capacity before committing a mutation that requires a reply.
/// Preserve additional status bytes in [`ExplicitError`] on failure.
///
/// See [`AttributeServer`] for a complete read/write example.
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
    /// A vendor class owns every operation by default. An open class allows
    /// [vendor operations](is_vendor_operation) on existing objects.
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
///
/// # Examples
///
/// A writable USINT on a vendor class. The context is updated only after
/// validating the complete Set payload.
///
/// ```
/// use devicenet_core::{
///     AttributeServer, CipError, ClassDescriptor, ClassServer, ClassSet,
///     ExplicitError, ObjectDictionary, Request, class_set, objects::write_value,
/// };
///
/// struct Threshold;
///
/// impl ClassServer<u8> for Threshold {
///     const CLASS: ClassDescriptor = ClassDescriptor::new(0x64, 1);
///
///     fn instance_service(ctx: &mut u8, req: Request<'_>, out: &mut [u8])
///         -> Result<usize, ExplicitError>
///     {
///         Self::check_instance(ctx, req.path.instance)?;
///         Self::attribute_service(ctx, req, out)
///     }
/// }
///
/// impl AttributeServer<u8> for Threshold {
///     fn supports_attribute(_: &u8, _: u16, id: u16) -> bool { id == 1 }
///
///     fn get_attribute(ctx: &mut u8, _: u16, _: u16, out: &mut [u8])
///         -> Result<usize, ExplicitError>
///     {
///         Ok(write_value(out, &[*ctx])?)
///     }
///
///     fn set_attribute(ctx: &mut u8, _: u16, _: u16, data: &[u8], _: &mut [u8])
///         -> Result<usize, ExplicitError>
///     {
///         *ctx = match data {
///             [value] => *value,
///             [] => return Err(CipError::NotEnoughData.into()),
///             _ => return Err(CipError::TooMuchData.into()),
///         };
///         Ok(0)
///     }
/// }
///
/// type Classes = class_set!(Threshold);
/// let mut dictionary = Classes::bind(0);
/// let set = Request::set_attribute(0x64, 1, 1, &[42]);
/// assert_eq!(dictionary.dispatch(set, &mut []), Ok(0));
/// let bad = Request::set_attribute(0x64, 1, 1, &[1, 2]);
/// assert_eq!(dictionary.dispatch(bad, &mut []), Err(CipError::TooMuchData.into()));
/// let mut out = [0];
/// assert_eq!(dictionary.dispatch(Request::get_attribute(0x64, 1, 1), &mut out), Ok(1));
/// assert_eq!(out, [42]);
/// ```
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
    /// Use this after the class checks its instance and service set. A class
    /// supporting only Get can reject Set before attribute lookup to retain
    /// service-level error precedence.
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
/// The temporary array takes `2 * N` bytes. The encoded list also needs two
/// bytes for the count. Duplicate IDs consume no additional capacity.
///
/// # Errors
/// Returns [`CipError::ReplyDataTooLarge`] on capacity overflow. The caller's
/// output remains unchanged on failure.
///
/// # Examples
///
/// ```
/// use devicenet_core::classes::write_object_list_bounded;
/// let mut bytes = [0; 6];
/// let size = write_object_list_bounded::<2>(&mut bytes, |visit| {
///     for id in [0x300, 1, 1] { visit(id); }
/// });
/// assert_eq!(size, Ok(6));
/// assert_eq!(bytes, [2, 0, 1, 0, 0, 3]);
/// ```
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
