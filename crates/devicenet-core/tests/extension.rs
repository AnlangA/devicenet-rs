use devicenet_core::{
    CipClass, CipError, DeclaredDictionary, ExtendedDictionary, ObjectDictionary, ObjectPath,
    Request, RoutedDictionary, StaticDictionary,
};

const SENSOR: u16 = 0x31;
const GET: u8 = 0x0e;
const SET: u8 = 0x10;
const CALIBRATE: u8 = 0x60;

struct Sensor {
    reads: usize,
}

struct RegisteredAttribute<const ATTRIBUTE: u16>;

impl<const ATTRIBUTE: u16> CipClass for RegisteredAttribute<ATTRIBUTE> {
    const CLASS_ID: u16 = SENSOR;

    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        path.instance == 1 && path.attribute == Some(ATTRIBUTE) && matches!(service, GET | SET)
    }

    fn dispatch(&mut self, request: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
        if !self.declares(request.path, request.service) {
            return Err(CipError::AttributeNotSupported);
        }
        if request.service == SET {
            return Err(CipError::AttributeNotSettable);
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
            Request {
                service,
                path: ObjectPath {
                    class: SENSOR,
                    instance: 1,
                    attribute: Some(attribute),
                },
                data: &[],
            },
            &mut out,
        )
    };
    assert_eq!(run(GET, 6), Ok(2));
    assert_eq!(run(SET, 6), Err(CipError::AttributeNotSettable));
    assert_eq!(run(GET, 128), Ok(2));
    assert_eq!(run(GET, 129), Ok(0));
    assert_eq!(run(GET, 130), Err(CipError::AttributeNotSupported));
    assert_eq!(out, 128u16.to_le_bytes());
    assert_eq!(dictionary.extension.dictionary.calls, 1);
}

impl RoutedDictionary for Sensor {
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        (path.class, path.instance, path.attribute) == (SENSOR, 1, Some(6))
            && matches!(service, GET | SET)
    }
}

impl ObjectDictionary for Sensor {
    fn dispatch(&mut self, request: Request<'_>, _: &mut [u8]) -> Result<usize, CipError> {
        match (
            request.path.class,
            request.path.instance,
            request.path.attribute,
            request.service,
        ) {
            (SENSOR, 1, Some(6), SET) => Err(CipError::AttributeNotSettable),
            (SENSOR, 1, Some(6), GET) => {
                self.reads += 1;
                Err(CipError::ObjectStateConflict)
            }
            (SENSOR, 1, _, GET | SET) => Err(CipError::AttributeNotSupported),
            (SENSOR, 1, _, _) => Err(CipError::ServiceNotSupported),
            (SENSOR, _, _, _) => Err(CipError::ObjectDoesNotExist),
            _ => Err(CipError::PathDestinationUnknown),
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
    fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, CipError> {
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
        Err(CipError::AttributeNotSettable)
    );
    assert_eq!(
        dispatch(1, Some(6), GET),
        Err(CipError::ObjectStateConflict)
    );
    assert_eq!(
        dispatch(1, Some(9), GET),
        Err(CipError::AttributeNotSupported)
    );
    assert_eq!(dispatch(9, Some(6), GET), Err(CipError::ObjectDoesNotExist));
    assert_eq!(dispatch(1, None, 0x61), Err(CipError::ServiceNotSupported));
    assert_eq!(dictionary.base.reads, 1);
    assert_eq!(dictionary.extension.calls, 3);
}

#[test]
fn extended_dictionary_class_ids_tight_capacity_with_overlap() {
    struct CounterClass<const ID: u16>;
    impl<const ID: u16> CipClass for CounterClass<ID> {
        const CLASS_ID: u16 = ID;
        fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, CipError> {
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
    let mut exact = [0u16; 3];
    let len = composed.class_ids(&mut exact);
    assert_eq!(len, 3);
    assert_eq!(exact, [0x04, 0x30, 0x70]);
}

#[test]
fn extended_dictionary_class_ids_clamps_oversized_extension_count() {
    struct OversizedExt;
    impl RoutedDictionary for OversizedExt {
        fn declares(&self, _: ObjectPath, _: u8) -> bool {
            false
        }
    }
    impl ObjectDictionary for OversizedExt {
        fn class_ids(&self, out: &mut [u16]) -> usize {
            for (idx, slot) in out.iter_mut().enumerate() {
                *slot = 0x100 + u16::try_from(idx).unwrap();
            }
            out.len().saturating_add(32)
        }

        fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, CipError> {
            Err(CipError::PathDestinationUnknown)
        }
    }

    struct BaseClass;
    impl CipClass for BaseClass {
        const CLASS_ID: u16 = 0x04;
        fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, CipError> {
            Ok(0)
        }
    }
    let composed = ExtendedDictionary::new(
        StaticDictionary::new().with(BaseClass).unwrap(),
        OversizedExt,
    );
    let mut out = [0u16; 4];
    let len = composed.class_ids(&mut out);
    assert_eq!(len, 4);
    assert_eq!(out, [0x04, 0x100, 0x101, 0x102]);
}
