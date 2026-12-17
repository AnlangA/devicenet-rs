//! Public class registry contracts, CIP Vol. 1 Ed. 3.37 §§4-3..4-10.

use core::cell::Cell;
use devicenet_core::classes::{
    is_valid_vendor_class, is_vendor_attribute, is_vendor_service, write_object_list_bounded,
};
use devicenet_core::objects::write_value;
use devicenet_core::{
    AttributeServer, CipClass, CipError, ClassDescriptor, ClassServer, ClassSet,
    DeclaredDictionary, ExplicitError, ExtendedDictionary, InstanceStats, IoAssemblyPair,
    ObjectDictionary, ObjectPath, Request, StaticDictionary, class_set,
};

#[derive(Debug, Default)]
struct Plant {
    sample: u8,
    lookups: Cell<u8>,
}

struct Sensor;
struct Diagnostic;
type Servers = class_set!(Sensor, Diagnostic);

impl ClassServer<Plant> for Sensor {
    const CLASS: ClassDescriptor = ClassDescriptor::new(0x31, 1);

    fn instance_exists(ctx: &Plant, instance: u16) -> bool {
        ctx.lookups.set(ctx.lookups.get() + 1);
        matches!(instance, 2 | 9)
    }

    fn instance_stats(_: &Plant) -> Result<InstanceStats, CipError> {
        Err(CipError::ResourceUnavailable)
    }

    fn instance_service(
        ctx: &mut Plant,
        req: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Self::check_instance(ctx, req.path.instance)?;
        Self::attribute_service(ctx, req, output)
    }
}

impl AttributeServer<Plant> for Sensor {
    fn get_attribute(
        ctx: &mut Plant,
        _: u16,
        attr: u16,
        out: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        if attr != 6 {
            return Err(CipError::AttributeNotSupported.into());
        }
        Ok(write_value(out, &[ctx.sample])?)
    }
}

impl ClassServer<Plant> for Diagnostic {
    const CLASS: ClassDescriptor = ClassDescriptor::new(0x300, 1);

    fn enabled(ctx: &Plant) -> bool {
        ctx.sample != 0
    }

    fn instance_service(
        ctx: &mut Plant,
        req: Request<'_>,
        out: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Self::check_instance(ctx, req.path.instance)?;
        if req.path.attribute != Some(100) {
            return Err(CipError::InvalidParameter.with_additional(0x42));
        }
        ctx.sample += 1;
        Ok(write_value(out, &[ctx.sample])?)
    }
}

#[test]
fn registry_uses_one_context_and_distinguishes_unknown_disabled_and_missing() {
    let mut dict = Servers::bind(Plant::default());
    let mut out = [0; 4];
    assert_eq!(<Servers as ClassSet<Plant>>::LEN, 2);
    let mut definitions = Vec::new();
    <Servers as ClassSet<Plant>>::descriptors(&mut |c| definitions.push(c));
    assert_eq!(definitions, [Sensor::CLASS, Diagnostic::CLASS]);
    assert!(Servers::registered(&dict.context, 0x300));
    assert!(!Servers::contains_instance(&dict.context, 0x300, 0));
    assert_eq!(
        write_object_list_bounded::<2>(&mut out, |v| dict.for_each_class_id(v)),
        Ok(4)
    );
    assert_eq!(out, [1, 0, 0x31, 0]);
    let diag = Request::get_attribute(0x300, 1, 100);
    assert_eq!(
        dict.dispatch(diag, &mut out),
        Err(CipError::PathDestinationUnknown.into())
    );
    assert_eq!(
        Servers::route(
            &mut dict.context,
            Request::get_attribute(0x301, 1, 1),
            &mut out
        ),
        None
    );

    dict.context.sample = 41;
    assert_eq!(dict.dispatch(diag, &mut out), Ok(1));
    assert_eq!(
        dict.dispatch(Request::get_attribute(0x31, 9, 6), &mut out),
        Ok(1)
    );
    assert_eq!(out[0], 42);
    assert_eq!(
        dict.dispatch(Request::get_attribute(0x31, 1, 6), &mut out),
        Err(CipError::ObjectDoesNotExist.into())
    );
    assert_eq!(
        dict.dispatch(Request::get_attribute(0x300, 1, 7), &mut out),
        Err(CipError::InvalidParameter.with_additional(0x42))
    );
}

#[test]
fn class_revision_and_invalid_requests_do_not_depend_on_dynamic_statistics() {
    let mut dict = Servers::bind(Plant::default());
    let mut out = [0; 2];
    let get = |id| Request::get_attribute(0x31, 0, id);
    assert_eq!(dict.dispatch(get(1), &mut out), Ok(2));
    assert_eq!(out, 1u16.to_le_bytes());
    assert_eq!(
        dict.dispatch(get(99), &mut out),
        Err(CipError::AttributeNotSupported.into())
    );
    assert_eq!(
        dict.dispatch(
            Request {
                data: &[0],
                ..get(2)
            },
            &mut out
        ),
        Err(CipError::TooMuchData.into())
    );
    assert_eq!(
        dict.dispatch(get(3), &mut out),
        Err(CipError::ResourceUnavailable.into())
    );
    assert_eq!(dict.context.lookups.get(), 0);
}

struct Extension;
impl ObjectDictionary for Extension {
    fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
        Ok(0)
    }
}

#[test]
fn unclaimed_operation_falls_back_once_without_repeating_matchers() {
    // A composed base should not re-enter its routing tree on a miss.
    let probes = Cell::new(0);
    let decline = |_: ObjectPath, _: u8| {
        probes.set(probes.get() + 1);
        false
    };
    let dict = Servers::bind(Plant::default());
    // Only the context implements Debug. Class marker traits are immaterial.
    assert!(format!("{dict:?}").contains("sample"));
    let mut nested = ExtendedDictionary::new(
        ExtendedDictionary::new(dict, DeclaredDictionary::new(Extension, decline)),
        DeclaredDictionary::new(Extension, decline),
    );
    let req = Request::get_attribute(0x80, 1, 1);
    assert_eq!(
        nested.dispatch(req, &mut []),
        Err(CipError::PathDestinationUnknown.into())
    );
    assert_eq!(probes.get(), 2);
}

#[test]
fn nested_extensions_probe_each_dynamic_instance_once() {
    let primary = Servers::bind(Plant::default());
    let extend = |attr| {
        DeclaredDictionary::new(Extension, move |path: ObjectPath, _: u8| {
            path.attribute == Some(attr)
        })
    };
    let mut dict =
        ExtendedDictionary::new(ExtendedDictionary::new(primary, extend(100)), extend(101));
    for (idx, attribute) in [100, 101].into_iter().enumerate() {
        assert_eq!(
            dict.dispatch(Request::get_attribute(0x31, 9, attribute), &mut []),
            Ok(0)
        );
        assert_eq!(usize::from(dict.base.base.context.lookups.get()), idx + 1);
    }
    assert_eq!(
        dict.dispatch(Request::get_attribute(0x31, 8, 100), &mut []),
        Err(CipError::ObjectDoesNotExist.into())
    );
    assert_eq!(dict.base.base.context.lookups.get(), 3);
}

#[test]
fn object_list_is_sorted_deduplicated_and_atomic_on_overflow() {
    let enumerate = |v: &mut dyn FnMut(u16)| [0x300, 0x30, 0x30, 4, 0x300].into_iter().for_each(v);
    let mut out = [0xcc; 8];
    assert_eq!(
        write_object_list_bounded::<2>(&mut out, enumerate),
        Err(CipError::ReplyDataTooLarge)
    );
    assert_eq!(
        write_object_list_bounded::<3>(&mut out[..7], enumerate),
        Err(CipError::ReplyDataTooLarge)
    );
    assert_eq!(out, [0xcc; 8]);
    assert_eq!(write_object_list_bounded::<3>(&mut out, enumerate), Ok(8));
    assert_eq!(out, [3, 0, 4, 0, 48, 0, 0, 3]);
}

#[test]
fn vendor_ranges_follow_tables_4_10_4_through_4_10_8() {
    for id in 0..=u16::MAX {
        let class = matches!(id, 100..=199 | 768..=1279);
        assert_eq!(is_valid_vendor_class(id), class);
        assert_eq!(
            is_vendor_attribute(id),
            class || (2304..=3327).contains(&id)
        );
    }
    for code in 0..=u8::MAX {
        assert_eq!(is_vendor_service(code), (50..=74).contains(&code));
    }
}

#[test]
fn static_classes_roll_back_successful_io_opens_in_reverse_order() {
    use core::cell::RefCell;
    struct Binding<'a, const ID: u16>(&'a RefCell<Vec<(u16, bool)>>);
    impl<const ID: u16> CipClass for Binding<'_, ID> {
        const CLASS_ID: u16 = ID;
        fn try_io_connection_opened(&mut self, _: IoAssemblyPair) -> Result<(), CipError> {
            self.0.borrow_mut().push((ID, true));
            if ID == 100 {
                return Err(CipError::StoreOperationFailure);
            }
            Ok(())
        }
        fn io_connection_closed(&mut self, _: IoAssemblyPair) {
            self.0.borrow_mut().push((ID, false));
        }
        fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::ServiceNotSupported.into())
        }
    }
    let events = RefCell::new(Vec::new());
    let mut dict = StaticDictionary::new()
        .with(Binding::<100>(&events))
        .unwrap()
        .with(Binding::<101>(&events))
        .unwrap()
        .with(Binding::<102>(&events))
        .unwrap();
    assert_eq!(
        dict.try_io_connection_opened(IoAssemblyPair::new(Some(2), Some(7))),
        Err(CipError::StoreOperationFailure)
    );
    assert_eq!(
        *events.borrow(),
        [
            (102, true),
            (101, true),
            (100, true),
            (101, false),
            (102, false)
        ]
    );
}
