//! Static Assembly object (CIP Vol. 1 Ed. 3.37 §5A-5).

use core::marker::PhantomData;

use super::{ASSEMBLY, ClassDescriptor, ClassServer, InstanceStats};
use crate::objects::write_value;
use crate::protocol::{attr, service};
use crate::{CipError, ExplicitError, IoDirection, Request};

/// Application-specific layout and I/O for a static Assembly class.
///
/// Implement this on a marker type and register [`AssemblyClass<B>`](AssemblyClass)
/// with the other classes sharing `C`. The entry is resolved once per request so
/// the layout and data access always refer to the same instance. Entries are
/// owned by the request and need not borrow the mutable application context.
///
/// Keep [`Self::stats`] in sync with [`Self::resolve`]. The server asks for
/// statistics only when reading the maximum instance ID or instance count.
/// Instance IDs can have gaps. [`Self::size`] must agree with the byte length
/// returned by [`Self::read`] and accepted by [`Self::write`].
///
/// # Examples
///
/// A two-byte produced image at instance 100. The server answers metadata
/// requests without reading the sample and rejects writes to the input.
///
/// ```
/// use devicenet_core::{
///     CipError, ClassSet, ExplicitError, InstanceStats, IoDirection,
///     ObjectDictionary, Request, class_set, objects::write_value,
///     classes::{AssemblyBackend, AssemblyClass},
/// };
/// struct Input;
/// impl AssemblyBackend<u16> for Input {
///     type Entry = ();
///     fn stats(_: &u16) -> InstanceStats { InstanceStats { max: 100, count: 1 } }
///     fn resolve(_: &u16, id: u16) -> Option<()> { (id == 100).then_some(()) }
///     fn direction(_: &()) -> IoDirection { IoDirection::Produced }
///     fn size(_: &()) -> u16 { 2 }
///     fn read(sample: &u16, (): (), out: &mut [u8]) -> Result<usize, ExplicitError> {
///         Ok(write_value(out, &sample.to_le_bytes())?)
///     }
///     fn write(_: &mut u16, (): (), _: &[u8]) -> Result<(), ExplicitError> {
///         Err(CipError::ServiceNotSupported.into())
///     }
/// }
///
/// type Classes = class_set!(AssemblyClass<Input>);
/// let mut objects = Classes::bind(0x1234);
/// let mut out = [0; 2];
/// assert_eq!(objects.dispatch(Request::get_attribute(4, 100, 3), &mut out), Ok(2));
/// assert_eq!(out, [0x34, 0x12]);
/// assert_eq!(objects.dispatch(Request::get_attribute(4, 0, 2), &mut out), Ok(2));
/// assert_eq!(out, [100, 0]);
/// ```
pub trait AssemblyBackend<C: ?Sized> {
    /// A resolved standard layout or vendor descriptor.
    type Entry;

    /// Whether this configuration advertises the Assembly class.
    fn enabled(_ctx: &C) -> bool {
        true
    }

    /// Live highest instance ID and number of instances, excluding instance zero.
    fn stats(ctx: &C) -> InstanceStats;

    /// Selects a nonzero instance by ID, including any vendor-defined entries.
    fn resolve(ctx: &C, instance: u16) -> Option<Self::Entry>;

    /// Produced (input) or consumed (output) from the device's perspective.
    fn direction(entry: &Self::Entry) -> IoDirection;

    /// Number of octets encoded by the Data attribute.
    fn size(entry: &Self::Entry) -> u16;

    /// Encodes one coherent snapshot of the Data attribute.
    /// For a consumed image, return the current output state. The server provides
    /// exactly [`Self::size`] bytes and requires that length on success.
    ///
    /// # Errors
    /// Returns a buffer or application error if the image cannot be produced.
    fn read(ctx: &C, entry: Self::Entry, output: &mut [u8]) -> Result<usize, ExplicitError>;

    /// Validates length and contents before applying an output image.
    /// Called only on a consumed endpoint. Check the full payload before
    /// changing any output to avoid partially applying an invalid command.
    ///
    /// # Errors
    /// Returns a size, state or application error if the image cannot be applied.
    fn write(ctx: &mut C, entry: Self::Entry, data: &[u8]) -> Result<(), ExplicitError>;

    /// Returns `true` when `entry` is actively bound to a consuming I/O connection.
    fn is_output_active(_ctx: &C, _entry: &Self::Entry) -> bool {
        false
    }
}

/// Static Assembly (`0x04`) with Data and Size, backed by [`AssemblyBackend`].
#[derive(Debug)]
pub struct AssemblyClass<B>(PhantomData<fn() -> B>);

impl<C: ?Sized, B: AssemblyBackend<C>> ClassServer<C> for AssemblyClass<B> {
    const CLASS: ClassDescriptor = ASSEMBLY;

    fn enabled(ctx: &C) -> bool {
        B::enabled(ctx)
    }

    fn instance_exists(ctx: &C, instance: u16) -> bool {
        B::resolve(ctx, instance).is_some()
    }

    fn instance_stats(ctx: &C) -> Result<InstanceStats, CipError> {
        Ok(B::stats(ctx))
    }

    fn instance_service(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let entry = B::resolve(ctx, request.path.instance).ok_or(CipError::ObjectDoesNotExist)?;
        // Tables 5A-5.4 and 5A-5.5. Only consumed images implement Set.
        if request.service != service::GET_ATTRIBUTE_SINGLE
            && !(request.service == service::SET_ATTRIBUTE_SINGLE
                && B::direction(&entry) == IoDirection::Consumed)
        {
            return Err(CipError::ServiceNotSupported.into());
        }
        let attribute = request
            .path
            .attribute
            .ok_or(CipError::AttributeNotSupported)?;
        if request.service == service::SET_ATTRIBUTE_SINGLE {
            return match attribute {
                attr::assembly::DATA => {
                    // Table 5A-5.10: Data is Read Only while an I/O connection
                    // is actively consuming this output assembly.
                    if B::is_output_active(ctx, &entry) {
                        return Err(CipError::ObjectStateConflict.into());
                    }
                    // Table 5A-5.4: Size is the byte length of Data. Reject an
                    // incomplete or oversized image before invoking the actuator.
                    match request.data.len().cmp(&usize::from(B::size(&entry))) {
                        core::cmp::Ordering::Less => return Err(CipError::NotEnoughData.into()),
                        core::cmp::Ordering::Greater => return Err(CipError::TooMuchData.into()),
                        core::cmp::Ordering::Equal => B::write(ctx, entry, request.data)?,
                    }
                    Ok(0)
                }
                attr::assembly::SIZE => Err(CipError::AttributeNotSettable.into()),
                _ => Err(CipError::AttributeNotSupported.into()),
            };
        }
        match attribute {
            attr::assembly::DATA | attr::assembly::SIZE if !request.data.is_empty() => {
                Err(CipError::TooMuchData.into())
            }
            attr::assembly::DATA => {
                let size = usize::from(B::size(&entry));
                let image = output.get_mut(..size).ok_or(CipError::ReplyDataTooLarge)?;
                if B::read(ctx, entry, image)? != size {
                    return Err(CipError::ResourceUnavailable.into());
                }
                Ok(size)
            }
            attr::assembly::SIZE => Ok(write_value(output, &B::size(&entry).to_le_bytes())?),
            _ => Err(CipError::AttributeNotSupported.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ClassSet;
    use core::cell::Cell;

    #[derive(Default)]
    struct Images {
        lookups: Cell<usize>,
        output: u8,
        output_active: bool,
        reported_len: Option<usize>,
        read_capacity: Cell<usize>,
    }

    struct Layout;
    type Classes = crate::class_set!(AssemblyClass<Layout>);

    impl AssemblyBackend<Images> for Layout {
        type Entry = IoDirection;

        fn stats(_: &Images) -> InstanceStats {
            InstanceStats { max: 101, count: 2 }
        }

        fn resolve(ctx: &Images, instance: u16) -> Option<Self::Entry> {
            ctx.lookups.set(ctx.lookups.get() + 1);
            match instance {
                2 => Some(IoDirection::Produced),
                101 => Some(IoDirection::Consumed),
                _ => None,
            }
        }

        fn direction(entry: &IoDirection) -> IoDirection {
            *entry
        }

        fn size(_: &IoDirection) -> u16 {
            1
        }

        fn read(ctx: &Images, _: IoDirection, output: &mut [u8]) -> Result<usize, ExplicitError> {
            ctx.read_capacity.set(output.len());
            let len = write_value(output, &[ctx.output])?;
            Ok(ctx.reported_len.unwrap_or(len))
        }

        fn write(ctx: &mut Images, _: IoDirection, data: &[u8]) -> Result<(), ExplicitError> {
            let [byte] = *data else {
                return Err(CipError::InvalidAttributeValue.into());
            };
            ctx.output = byte;
            Ok(())
        }

        fn is_output_active(ctx: &Images, entry: &IoDirection) -> bool {
            *entry == IoDirection::Consumed && ctx.output_active
        }
    }

    #[test]
    fn class_queries_use_sparse_statistics_without_resolving_an_instance() {
        let mut images = Images::default();
        let mut out = [0; 2];
        for (id, expected) in [(1, 3), (2, 101), (3, 2)] {
            let get = Request::get_attribute(4, 0, id);
            assert_eq!(Classes::route(&mut images, get, &mut out), Some(Ok(2)));
            assert_eq!(u16::from_le_bytes(out), expected);
        }
        let set = Request::set_attribute(4, 0, 1, &[1, 0]);
        assert_eq!(
            Classes::route(&mut images, set, &mut out),
            Some(Err(CipError::ServiceNotSupported.into()))
        );
        assert_eq!(images.lookups.get(), 0);
    }

    #[test]
    fn static_data_matches_size_before_and_after_backend_access() {
        let mut images = Images::default();
        let get = Request::get_attribute(4, 2, 3);
        assert_eq!(
            Classes::route(&mut images, get, &mut []),
            Some(Err(CipError::ReplyDataTooLarge.into()))
        );
        for len in [0, 2, usize::MAX] {
            images.reported_len = Some(len);
            assert_eq!(
                Classes::route(&mut images, get, &mut [0; 4]),
                Some(Err(CipError::ResourceUnavailable.into()))
            );
        }
        assert_eq!(images.read_capacity.get(), 1);
        for (data, error) in [
            (&[][..], CipError::NotEnoughData),
            (&[1, 2], CipError::TooMuchData),
        ] {
            let set = Request::set_attribute(4, 101, 3, data);
            assert_eq!(
                Classes::route(&mut images, set, &mut []),
                Some(Err(error.into()))
            );
        }
        assert_eq!(images.output, 0);
    }

    #[test]
    fn static_services_resolve_once_and_only_write_consumed_data() {
        let mut images = Images::default();
        let mut out = [0; 2];
        for (instance, attribute, error) in [
            (100, 3, CipError::ObjectDoesNotExist),
            (2, 3, CipError::ServiceNotSupported),
            (101, 4, CipError::AttributeNotSettable),
            (101, 5, CipError::AttributeNotSupported),
        ] {
            let set = Request::set_attribute(4, instance, attribute, &[42]);
            assert_eq!(
                Classes::route(&mut images, set, &mut out),
                Some(Err(error.into()))
            );
            assert_eq!(images.output, 0);
            assert_eq!(images.lookups.take(), 1);
        }
        let set = Request::set_attribute(4, 101, 3, &[42]);
        assert_eq!(Classes::route(&mut images, set, &mut out), Some(Ok(0)));
        assert_eq!(images.lookups.take(), 1);
        let get = Request::get_attribute(4, 101, 3);
        assert_eq!(Classes::route(&mut images, get, &mut out), Some(Ok(1)));
        assert_eq!(out, [42, 0]);
        assert_eq!(images.lookups.take(), 1);
    }

    #[test]
    fn error_precedence_and_active_output_conflict() {
        let mut images = Images::default();
        let mut out = [0; 2];

        // Attribute validation precedes payload-length check on Get_Attribute_Single.
        for instance in [0, 101] {
            let get_bad_attr = Request::get_attribute(4, instance, 99);
            let with_data = Request {
                data: &[1],
                ..get_bad_attr
            };
            assert_eq!(
                Classes::route(&mut images, with_data, &mut out),
                Some(Err(CipError::AttributeNotSupported.into()))
            );
            let missing_attr = Request::service(service::GET_ATTRIBUTE_SINGLE, 4, instance, &[1]);
            assert_eq!(
                Classes::route(&mut images, missing_attr, &mut out),
                Some(Err(CipError::AttributeNotSupported.into()))
            );
        }

        // Active consumed assembly rejects Set_Attribute_Single on Data with ObjectStateConflict.
        images.output_active = true;
        let set_active = Request::set_attribute(4, 101, 3, &[]);
        assert_eq!(
            Classes::route(&mut images, set_active, &mut out),
            Some(Err(CipError::ObjectStateConflict.into()))
        );
        let get_active = Request::get_attribute(4, 101, 3);
        assert_eq!(
            Classes::route(&mut images, get_active, &mut out),
            Some(Ok(1))
        );
    }
}
