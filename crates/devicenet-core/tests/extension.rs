//! Integration tests for composed CIP object dictionaries and unified explicit dispatch.

use devicenet_core::{
    CipClass, CipError, DeclaredDictionary, ExplicitError, ExtendedDictionary, ObjectDictionary,
    ObjectPath, Request, RoutedDictionary, StaticDictionary,
};

const SENSOR: u16 = 0x31;
const GET: u8 = 0x0e;
const SET: u8 = 0x10;
const CALIBRATE: u8 = 0x60;

fn collect_unique_sorted(dict: &impl ObjectDictionary) -> Vec<u16> {
    let mut ids = Vec::new();
    dict.for_each_class_id(&mut |id| {
        if !ids.contains(&id) {
            ids.push(id);
        }
    });
    ids
}

struct Sensor {
    reads: usize,
}

struct RegisteredAttribute<const ATTRIBUTE: u16>;

impl<const ATTRIBUTE: u16> CipClass for RegisteredAttribute<ATTRIBUTE> {
    const CLASS_ID: u16 = SENSOR;

    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        path.instance == 1 && path.attribute == Some(ATTRIBUTE) && matches!(service, GET | SET)
    }

    fn dispatch(&mut self, request: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        if !self.declares(request.path, request.service) {
            return Err(CipError::AttributeNotSupported.into());
        }
        if request.service == SET {
            return Err(CipError::AttributeNotSettable.into());
        }
        let data = out.get_mut(..2).ok_or(CipError::ReplyDataTooLarge)?;
        data.copy_from_slice(&ATTRIBUTE.to_le_bytes());
        Ok(2)
    }
}

#[test]
fn nested_registered_classes_and_an_opaque_dictionary_select_one_operation() {
    let base = StaticDictionary::new()
        .with(RegisteredAttribute::<6>)
        .unwrap();
    let extra = StaticDictionary::new()
        .with(RegisteredAttribute::<128>)
        .unwrap();
    let overlap = DeclaredDictionary::new(Extra { calls: 0 }, |path: ObjectPath, _| {
        path.class == SENSOR && matches!(path.attribute, Some(6 | 129))
    });
    let mut dictionary = ExtendedDictionary::new(ExtendedDictionary::new(base, extra), overlap);
    let mut out = [0; 2];
    let mut run = |service, attribute| {
        dictionary.dispatch(
            Request::new(service, ObjectPath::attribute(SENSOR, 1, attribute), &[]),
            &mut out,
        )
    };
    assert_eq!(run(GET, 6), Ok(2));
    assert_eq!(
        run(SET, 6),
        Err(ExplicitError::from(CipError::AttributeNotSettable))
    );
    assert_eq!(run(GET, 128), Ok(2));
    assert_eq!(run(GET, 129), Ok(0));
    assert_eq!(
        run(GET, 130),
        Err(ExplicitError::from(CipError::AttributeNotSupported))
    );
    assert_eq!(out, 128u16.to_le_bytes());
    assert_eq!(dictionary.extension.inner().calls, 1);
}

impl RoutedDictionary for Sensor {
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        (path.class, path.instance, path.attribute) == (SENSOR, 1, Some(6))
            && matches!(service, GET | SET)
    }
}

impl ObjectDictionary for Sensor {
    fn dispatch(&mut self, request: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
        match (
            request.path.class,
            request.path.instance,
            request.path.attribute,
            request.service,
        ) {
            (SENSOR, 1, Some(6), SET) => Err(CipError::AttributeNotSettable.into()),
            (SENSOR, 1, Some(6), GET) => {
                self.reads += 1;
                Err(CipError::ObjectStateConflict.into())
            }
            (SENSOR, 1, _, GET | SET) => Err(CipError::AttributeNotSupported.into()),
            (SENSOR, 1, _, _) => Err(CipError::ServiceNotSupported.into()),
            (SENSOR, _, _, _) => Err(CipError::ObjectDoesNotExist.into()),
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

struct Extra {
    calls: usize,
}

impl RoutedDictionary for Extra {
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        // Claim the base's read-only attribute as well to exercise overlap.
        path.class == SENSOR
            && matches!(
                (path.instance, path.attribute, service),
                (2, Some(6), GET)
                    | (1, Some(0x80), GET)
                    | (1, None, CALIBRATE)
                    | (1, Some(6), GET | SET)
            )
    }
}

impl ObjectDictionary for Extra {
    fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
        self.calls += 1;
        Ok(0)
    }
}

#[test]
fn adds_instance_attribute_and_service_and_preserves_base_access_and_errors() {
    // CIP Vol. 1 Ed. 3.37 Ch. 4, Table B-1.1.
    let mut dictionary = ExtendedDictionary::new(Sensor { reads: 0 }, Extra { calls: 0 });
    let mut dispatch = |instance, attribute, service| {
        dictionary.dispatch(
            Request {
                path: ObjectPath {
                    class: SENSOR,
                    instance,
                    attribute,
                },
                service,
                data: &[],
            },
            &mut [],
        )
    };
    assert_eq!(dispatch(2, Some(6), GET), Ok(0));
    assert_eq!(dispatch(1, Some(0x80), GET), Ok(0));
    assert_eq!(dispatch(1, None, CALIBRATE), Ok(0));
    assert_eq!(
        dispatch(1, Some(6), SET),
        Err(ExplicitError::from(CipError::AttributeNotSettable))
    );
    assert_eq!(
        dispatch(1, Some(6), GET),
        Err(ExplicitError::from(CipError::ObjectStateConflict))
    );
    assert_eq!(
        dispatch(1, Some(9), GET),
        Err(ExplicitError::from(CipError::AttributeNotSupported))
    );
    assert_eq!(
        dispatch(9, Some(6), GET),
        Err(ExplicitError::from(CipError::ObjectDoesNotExist))
    );
    assert_eq!(
        dispatch(1, None, 0x61),
        Err(ExplicitError::from(CipError::ServiceNotSupported))
    );
    assert_eq!(dictionary.base.reads, 1);
    assert_eq!(dictionary.extension.calls, 3);
}

#[test]
fn extended_dictionary_for_each_class_id_visits_base_and_extension_without_truncation() {
    struct CounterClass<const ID: u16>;
    impl<const ID: u16> CipClass for CounterClass<ID> {
        const CLASS_ID: u16 = ID;
        fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
            Ok(0)
        }
    }

    let base_dict = StaticDictionary::new()
        .with(CounterClass::<0x04>)
        .unwrap()
        .with(CounterClass::<0x30>)
        .unwrap();
    let ext_dict = StaticDictionary::new()
        .with(CounterClass::<0x30>)
        .unwrap()
        .with(CounterClass::<0x70>)
        .unwrap();
    let composed = ExtendedDictionary::new(base_dict, ext_dict);
    assert_eq!(collect_unique_sorted(&composed), vec![0x04, 0x30, 0x70]);
}

#[test]
fn extended_dictionary_for_each_class_id_handles_over_64_classes_and_multi_overlap_order() {
    struct ListDict<const N: usize>([u16; N]);

    impl<const N: usize> RoutedDictionary for ListDict<N> {
        fn declares(&self, _: ObjectPath, _: u8) -> bool {
            false
        }
    }

    impl<const N: usize> ObjectDictionary for ListDict<N> {
        fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
            for &id in &self.0 {
                visit(id);
            }
        }

        fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::PathDestinationUnknown.into())
        }
    }

    // More than 64 classes in extension with overlap and zero stack truncation.
    let base = ListDict([0x01, 0x02, 0x03, 0x04]);
    let mut ext_ids = [0u16; 70];
    ext_ids[0] = 0x02;
    ext_ids[1] = 0x04;
    for (idx, slot) in ext_ids[2..].iter_mut().enumerate() {
        *slot = 0x100 + u16::try_from(idx).expect("index fits in u16");
    }
    let composed = ExtendedDictionary::new(base, ListDict(ext_ids));

    let unique = collect_unique_sorted(&composed);
    assert_eq!(unique.len(), 72);
    assert_eq!(&unique[..4], &[0x01, 0x02, 0x03, 0x04]);
    assert_eq!(unique[4], 0x100);
    assert_eq!(unique[71], 0x100 + 67);

    let base_small = ListDict([0x04, 0x30]);
    let ext_overlap = ListDict([0x04, 0x70, 0x30, 0x71, 0x72]);
    let composed_small = ExtendedDictionary::new(base_small, ext_overlap);
    assert_eq!(
        collect_unique_sorted(&composed_small),
        vec![0x04, 0x30, 0x70, 0x71, 0x72]
    );
}

#[test]
fn unified_dispatch_preserves_detailed_explicit_errors_through_composition() {
    struct DetailedClass;

    impl CipClass for DetailedClass {
        const CLASS_ID: u16 = 0x65;

        fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::ObjectStateConflict.with_additional(0x11))
        }
    }

    let base = StaticDictionary::new().with(DetailedClass).unwrap();
    let wrapped =
        DeclaredDictionary::new(Extra { calls: 0 }, |path: ObjectPath, _| path.class == 0x66);
    let mut composed = ExtendedDictionary::new(base, wrapped);
    let req = Request::get_attribute(0x65, 1, 1);
    let err = composed.dispatch(req, &mut [0; 4]).unwrap_err();
    assert_eq!(err.codes(), (0x0c, 0x11));
}
