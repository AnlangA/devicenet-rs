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
