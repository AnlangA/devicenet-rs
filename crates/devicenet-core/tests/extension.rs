//! Integration tests for composed CIP object dictionaries and unified explicit dispatch.

use devicenet_core::{
    CipClass, CipError, DeclaredDictionary, ExplicitError, ExtendedDictionary, ObjectDictionary,
    ObjectPath, Request, RoutedDictionary, StaticDictionary,
};

const SENSOR: u16 = 0x31;
const GET: u8 = 0x0e;
const SET: u8 = 0x10;
const CALIBRATE: u8 = 0x60;

#[test]
fn timeout_reaches_every_composed_class_with_the_original_action() {
    use core::cell::RefCell;
    use devicenet_core::protocol::WatchdogTimeoutAction;

    struct Recorder<'a, const ID: u16>(&'a RefCell<Vec<(u16, u16, WatchdogTimeoutAction)>>);
    impl<const ID: u16> CipClass for Recorder<'_, ID> {
        const CLASS_ID: u16 = ID;
        fn connection_timed_out(&mut self, instance: u16, action: WatchdogTimeoutAction) {
            self.0.borrow_mut().push((ID, instance, action));
        }
        fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::ServiceNotSupported.into())
        }
    }
    let events = RefCell::new(Vec::new());
    let base = StaticDictionary::new()
        .with(Recorder::<101>(&events))
        .unwrap()
        .with(Recorder::<102>(&events))
        .unwrap();
    let extra = StaticDictionary::new()
        .with(Recorder::<103>(&events))
        .unwrap();
    let mut dictionary = ExtendedDictionary::new(
        DeclaredDictionary::new(base, |_: ObjectPath, _| false),
        extra,
    );
    for (instance, action) in [
        (2, WatchdogTimeoutAction::AutoReset),
        (4, WatchdogTimeoutAction::TimedOut),
        (1, WatchdogTimeoutAction::AutoDelete),
        (6, WatchdogTimeoutAction::DeferredDelete),
    ] {
        dictionary.connection_timed_out(instance, action);
        assert_eq!(
            events.take(),
            [102, 101, 103].map(|id| (id, instance, action))
        );
    }
}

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

#[derive(Default)]
struct BaseIo {
    fail_nv: bool,
    opened: Option<devicenet_core::IoAssemblyPair>,
    reset_calls: usize,
}

impl ObjectDictionary for BaseIo {
    fn supports_io_path_config(&self) -> bool {
        true
    }
    fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: devicenet_core::IoDirection,
    ) -> Result<usize, CipError> {
        match (instance, direction) {
            (6, devicenet_core::IoDirection::Produced) => Ok(4),
            (8, devicenet_core::IoDirection::Consumed) => Ok(1),
            _ => Err(CipError::InvalidAttributeValue),
        }
    }
    fn try_io_connection_opened(
        &mut self,
        pair: devicenet_core::IoAssemblyPair,
    ) -> Result<(), CipError> {
        if self.fail_nv {
            return Err(CipError::StoreOperationFailure);
        }
        self.opened = Some(pair);
        Ok(())
    }
    fn io_connection_closed(&mut self, pair: devicenet_core::IoAssemblyPair) {
        assert_eq!(self.opened.take(), Some(pair), "unmatched base close");
    }
    fn try_reset_application(&mut self, _kind: devicenet_core::ResetKind) -> Result<(), CipError> {
        self.reset_calls += 1;
        if self.fail_nv {
            Err(CipError::StoreOperationFailure)
        } else {
            Ok(())
        }
    }
    fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
        Err(CipError::PathDestinationUnknown.into())
    }
}

impl RoutedDictionary for BaseIo {
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        path.class == 0x04
            && path.attribute == Some(3)
            && ((path.instance == 6 && service == GET) || (path.instance == 8 && service == SET))
    }
}

impl devicenet_core::IoAssemblyMap for BaseIo {
    fn poll_mapping(
        &self,
        pair: devicenet_core::IoAssemblyPair,
    ) -> Result<devicenet_core::IoMapping, CipError> {
        let produced = pair
            .produced
            .map(|id| {
                let sz =
                    self.resolve_io_assembly_size(id, devicenet_core::IoDirection::Produced)?;
                let sz_u16 = u16::try_from(sz).map_err(|_err| CipError::InvalidAttributeValue)?;
                devicenet_core::AssemblyEndpoint::new(id, sz_u16)
                    .ok_or(CipError::InvalidAttributeValue)
            })
            .transpose()?;
        let consumed = pair
            .consumed
            .map(|id| {
                let sz =
                    self.resolve_io_assembly_size(id, devicenet_core::IoDirection::Consumed)?;
                let sz_u16 = u16::try_from(sz).map_err(|_err| CipError::InvalidAttributeValue)?;
                devicenet_core::AssemblyEndpoint::new(id, sz_u16)
                    .ok_or(CipError::InvalidAttributeValue)
            })
            .transpose()?;
        Ok(devicenet_core::IoMapping::new(produced, consumed))
    }
}

#[derive(Default)]
struct ExtIo {
    opened: Option<devicenet_core::IoAssemblyPair>,
    fail_nv: bool,
    reset_calls: usize,
}

impl ObjectDictionary for ExtIo {
    fn supports_io_path_config(&self) -> bool {
        true
    }
    fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: devicenet_core::IoDirection,
    ) -> Result<usize, CipError> {
        match (instance, direction) {
            (100, devicenet_core::IoDirection::Produced) => Ok(12),
            (101, devicenet_core::IoDirection::Consumed) => Ok(6),
            _ => Err(CipError::InvalidAttributeValue),
        }
    }
    fn validate_io_assemblies(&self, pair: devicenet_core::IoAssemblyPair) -> Result<(), CipError> {
        if (pair.produced == Some(100) && pair.consumed == Some(101))
            || (pair.produced == Some(100) && pair.consumed.is_none())
            || (pair.consumed == Some(101) && pair.produced.is_none())
        {
            return Ok(());
        }
        Err(CipError::InvalidAttributeValue)
    }
    fn try_io_connection_opened(
        &mut self,
        pair: devicenet_core::IoAssemblyPair,
    ) -> Result<(), CipError> {
        if self.fail_nv {
            return Err(CipError::StoreOperationFailure);
        }
        self.opened = Some(pair);
        Ok(())
    }
    fn io_connection_closed(&mut self, pair: devicenet_core::IoAssemblyPair) {
        assert_eq!(self.opened.take(), Some(pair), "unmatched extension close");
    }
    fn try_reset_application(&mut self, _kind: devicenet_core::ResetKind) -> Result<(), CipError> {
        self.reset_calls += 1;
        if self.fail_nv {
            Err(CipError::StoreOperationFailure)
        } else {
            Ok(())
        }
    }
    fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
        Err(CipError::PathDestinationUnknown.into())
    }
}

impl RoutedDictionary for ExtIo {
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        path.class == 0x04
            && path.attribute == Some(3)
            && ((path.instance == 100 && service == GET)
                || (path.instance == 101 && service == SET))
    }
}

#[test]
fn an_attribute_extension_preserves_base_rejection_of_empty_explicit_mapping() {
    use devicenet_core::{IoAssemblyMap, IoAssemblyPair, IoMapping, PredefinedConnection};
    struct NoExplicit;
    impl ObjectDictionary for NoExplicit {
        fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::PathDestinationUnknown.into())
        }
    }
    impl RoutedDictionary for NoExplicit {}
    impl IoAssemblyMap for NoExplicit {
        fn poll_mapping(&self, _: IoAssemblyPair) -> Result<IoMapping, CipError> {
            Ok(IoMapping::EMPTY)
        }
        fn predefined_mapping(
            &self,
            kind: PredefinedConnection,
            pair: IoAssemblyPair,
        ) -> Result<IoMapping, CipError> {
            if kind == PredefinedConnection::Explicit {
                return Err(CipError::ServiceNotSupported);
            }
            self.poll_mapping(pair)
        }
    }
    let dictionary = ExtendedDictionary::new(NoExplicit, Extra { calls: 0 });
    assert_eq!(
        dictionary.predefined_mapping(PredefinedConnection::Explicit, IoAssemblyPair::EMPTY),
        Err(CipError::ServiceNotSupported)
    );
    assert_eq!(
        dictionary.predefined_mapping(
            PredefinedConnection::Explicit,
            IoAssemblyPair::new(Some(6), None)
        ),
        Err(CipError::InvalidParameter)
    );
}

#[test]
fn extended_dictionary_resolves_io_assembly_map_for_base_extension_and_mixed_pairs() {
    use devicenet_core::{
        AssemblyEndpoint, IoAssemblyMap, IoAssemblyPair, IoMapping, PredefinedConnection, ResetKind,
    };

    // Notice ExtIo intentionally does NOT implement IoAssemblyMap, matching SensorExtension!
    let composed = ExtendedDictionary::new(
        BaseIo {
            fail_nv: false,
            opened: None,
            reset_calls: 0,
        },
        ExtIo {
            opened: None,
            fail_nv: false,
            reset_calls: 0,
        },
    );

    // Base-only pair
    assert_eq!(
        composed.poll_mapping(IoAssemblyPair::new(Some(6), Some(8))),
        Ok(IoMapping::new(
            AssemblyEndpoint::new(6, 4),
            AssemblyEndpoint::new(8, 1)
        ))
    );
    // Extension-only pair
    assert_eq!(
        composed.poll_mapping(IoAssemblyPair::new(Some(100), Some(101))),
        Ok(IoMapping::new(
            AssemblyEndpoint::new(100, 12),
            AssemblyEndpoint::new(101, 6)
        ))
    );
    // Mixed base + extension pair
    assert_eq!(
        composed.poll_mapping(IoAssemblyPair::new(Some(6), Some(101))),
        Ok(IoMapping::new(
            AssemblyEndpoint::new(6, 4),
            AssemblyEndpoint::new(101, 6)
        ))
    );
    // BitStrobe enforces <= 8 produced and <= 1 consumed across extension/mixed pairs
    assert_eq!(
        composed.predefined_mapping(
            PredefinedConnection::BitStrobe,
            IoAssemblyPair::new(Some(100), Some(8))
        ),
        Err(CipError::InvalidParameter)
    );
    assert_eq!(
        composed.predefined_mapping(
            PredefinedConnection::Explicit,
            IoAssemblyPair::new(Some(100), None)
        ),
        Err(CipError::InvalidParameter)
    );

    // Non-IoAssemblyMap extension without io_path_config continues compiling and delegating base.
    let non_io_ext = ExtendedDictionary::new(
        BaseIo {
            fail_nv: false,
            opened: None,
            reset_calls: 0,
        },
        Extra { calls: 0 },
    );
    assert_eq!(
        non_io_ext.poll_mapping(IoAssemblyPair::new(Some(6), Some(8))),
        Ok(IoMapping::new(
            AssemblyEndpoint::new(6, 4),
            AssemblyEndpoint::new(8, 1)
        ))
    );

    // try_io_connection_opened / try_reset_application forwarding and NV error propagation.
    let mut wrapped = DeclaredDictionary::new(composed, |_, _| false);
    assert_eq!(
        wrapped.try_io_connection_opened(IoAssemblyPair::new(Some(6), Some(101))),
        Ok(())
    );
    assert_eq!(
        wrapped.inner().base.opened,
        Some(IoAssemblyPair::new(Some(6), None))
    );
    assert_eq!(
        wrapped.inner().extension.opened,
        Some(IoAssemblyPair::new(None, Some(101)))
    );
    wrapped.io_connection_closed(IoAssemblyPair::new(Some(6), Some(101)));

    wrapped.inner_mut().extension.fail_nv = true;
    assert_eq!(
        wrapped.try_io_connection_opened(IoAssemblyPair::new(Some(6), Some(101))),
        Err(CipError::StoreOperationFailure)
    );
    assert_eq!(
        wrapped.try_reset_application(ResetKind::RestoreDefaults),
        Err(CipError::StoreOperationFailure)
    );
}

#[test]
fn extended_dictionary_rolls_back_only_the_owner_opened_by_this_attempt() {
    use devicenet_core::IoAssemblyPair;

    // DeviceNet Vol. 3 Ed. 1.16 Table 3-8.8 and CIP Vol. 1 Ed. 3.37 Table 3-4.23.
    // A failed Apply_Attributes leaves the connection in Configuring, ready for retry.
    let mut dict = ExtendedDictionary::new(BaseIo::default(), ExtIo::default());
    let base = IoAssemblyPair::new(Some(6), Some(8));
    let ext = IoAssemblyPair::new(Some(100), Some(101));
    let mixed = IoAssemblyPair::new(Some(6), Some(101));
    let failure = Err(CipError::StoreOperationFailure);

    dict.extension.fail_nv = true;
    assert_eq!(dict.try_io_connection_opened(base), Ok(()));
    assert_eq!(dict.try_io_connection_opened(ext), failure);
    assert_eq!(dict.base.opened, Some(base));
    dict.io_connection_closed(base);

    for _ in 0..2 {
        assert_eq!(dict.try_io_connection_opened(mixed), failure);
        assert_eq!(dict.base.opened, None);
        assert_eq!(dict.extension.opened, None);
    }
    dict.extension.fail_nv = false;
    assert_eq!(dict.try_io_connection_opened(mixed), Ok(()));
    dict.io_connection_closed(mixed);
    assert_eq!(dict.base.opened, None);
    assert_eq!(dict.extension.opened, None);

    dict.base.fail_nv = true;
    assert_eq!(dict.try_io_connection_opened(mixed), failure);
    assert_eq!(dict.extension.opened, None);
    assert_eq!(dict.try_io_connection_opened(ext), Ok(()));
    dict.io_connection_closed(ext);
}

#[test]
fn extended_dictionary_try_reset_application_resets_extension_even_when_base_errors() {
    use devicenet_core::ResetKind;

    let mut composed = ExtendedDictionary::new(
        BaseIo {
            fail_nv: true,
            opened: None,
            reset_calls: 0,
        },
        ExtIo {
            opened: None,
            fail_nv: false,
            reset_calls: 0,
        },
    );
    assert_eq!(
        composed.try_reset_application(ResetKind::RestoreDefaults),
        Err(CipError::StoreOperationFailure)
    );
    assert_eq!(composed.base.reset_calls, 1);
    assert_eq!(composed.extension.reset_calls, 1);
}
