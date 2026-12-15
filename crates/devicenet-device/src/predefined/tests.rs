use super::endpoint::DEFAULT_EPR_MS;
#[cfg(feature = "poll")]
use super::endpoint::WatchdogArm;
use super::*;
#[cfg(all(
    feature = "poll",
    feature = "bit-strobe",
    feature = "multicast-poll",
    feature = "cos",
    feature = "cyclic"
))]
use devicenet_core::IoAssemblyPair;
#[cfg(feature = "poll")]
use devicenet_core::ObjectPath;
#[cfg(all(
    feature = "poll",
    feature = "bit-strobe",
    feature = "multicast-poll",
    feature = "cos",
    feature = "cyclic"
))]
use devicenet_core::protocol::conn_status;
#[cfg(feature = "poll")]
use devicenet_core::protocol::service;
use devicenet_core::{ExplicitError, Request, StaticDictionary};

#[cfg(feature = "poll")]
const GET: u8 = service::GET_ATTRIBUTE_SINGLE;
#[cfg(feature = "poll")]
const SET: u8 = service::SET_ATTRIBUTE_SINGLE;
#[cfg(feature = "poll")]
const EXPLICIT: u8 = AllocationChoice::EXPLICIT.bits();
#[cfg(feature = "poll")]
const POLL: u8 = AllocationChoice::POLL.bits();
#[cfg(all(
    feature = "poll",
    feature = "bit-strobe",
    feature = "multicast-poll",
    feature = "cos",
    feature = "cyclic"
))]
const SUPPRESS_ACK: u8 = AllocationChoice::ACK_SUPPRESS.bits();

#[cfg(feature = "poll")]
const OWNER: u8 = 1;
const LOCAL: u8 = 2;
const EXP_CAP: u16 = 64;
#[cfg(feature = "poll")]
const MAP: IoMapping = IoMapping::new(AssemblyEndpoint::new(2, 3), AssemblyEndpoint::new(7, 1));

#[cfg(feature = "poll")]
struct Fixture {
    set: PredefinedSet<16>,
    dict: StaticDictionary,
}

#[cfg(feature = "poll")]
impl Fixture {
    fn new() -> Self {
        let mut set = PredefinedSet::new();
        set.configure(Kind::Poll, MAP).unwrap();
        #[cfg(feature = "bit-strobe")]
        set.configure(Kind::BitStrobe, MAP).unwrap();
        #[cfg(feature = "multicast-poll")]
        set.configure(Kind::MulticastPoll, MAP).unwrap();
        #[cfg(feature = "cos")]
        set.configure(Kind::ChangeOfState, MAP).unwrap();
        #[cfg(feature = "cyclic")]
        set.configure(Kind::Cyclic, MAP).unwrap();
        Self {
            set,
            dict: StaticDictionary::new(),
        }
    }

    fn allocate(&mut self, choice: u8, now: u64) -> Result<(), (u8, u8)> {
        self.set
            .allocation_request(&[choice, OWNER], now, AllocationParent::Predefined)
            .map_err(ExplicitError::codes)
    }

    fn release(&mut self, choice: u8) -> Result<(), (u8, u8)> {
        self.set
            .release_request(&[choice])
            .map_err(ExplicitError::codes)
    }

    fn access(
        &mut self,
        svc: u8,
        instance: u16,
        attribute: u16,
        value: &[u8],
        out: &mut [u8],
        now: u64,
    ) -> Result<usize, ExplicitError> {
        let req = Request::new(svc, ObjectPath::attribute(5, instance, attribute), value);
        self.set.dispatch(
            MacId::new(LOCAL).unwrap(),
            EXP_CAP,
            req,
            out,
            now,
            &mut self.dict,
        )
    }

    fn read(&mut self, instance: u16, attribute: u16, expected: &[u8]) {
        let mut reply = [0; 16];
        let len = self
            .access(GET, instance, attribute, &[], &mut reply, 0)
            .unwrap();
        assert_eq!(
            &reply[..len],
            expected,
            "instance {instance}, attribute {attribute}"
        );
    }

    fn set_epr(&mut self, instance: u16, rate: u16, now: u64) {
        let value = rate.to_le_bytes();
        let mut reply = [0; 2];
        assert_eq!(
            self.access(SET, instance, 9, &value, &mut reply, now),
            Ok(2)
        );
        assert_eq!(reply, value);
    }
}

// DeviceNet Vol. 3 Ed. 1.16 §§3-5.2, 3-5.4.
#[test]
fn allocation_and_release_are_atomic() {
    let mut set = PredefinedSet::<16>::new();
    assert_eq!(
        set.allocation_request(&[3, 4], 0, AllocationParent::Predefined)
            .map_err(ExplicitError::codes),
        Err((0x02, 2))
    );
    assert_eq!(
        set.allocation_request(&[0, 4], 0, AllocationParent::Predefined)
            .map_err(ExplicitError::codes),
        Err((0x09, 2))
    );
    assert_eq!(
        set.allocation_request(&[1, 64], 0, AllocationParent::Predefined)
            .map_err(ExplicitError::codes),
        Err((0x20, 0xff))
    );
    assert_eq!(set.owner(), None);
    set.allocation_request(&[1, 4], 18, AllocationParent::Predefined)
        .unwrap();
    assert_eq!(
        set.allocation_request(&[1, 5], 19, AllocationParent::Predefined)
            .map_err(ExplicitError::codes),
        Err((0x0c, 1))
    );
    assert_eq!(
        set.allocation_request(&[1, 4], 20, AllocationParent::Predefined)
            .map_err(ExplicitError::codes),
        Err((0x0b, 2))
    );
    assert_eq!(
        set.release_request(&[3]).map_err(ExplicitError::codes),
        Err((0x02, 2))
    );
    assert_eq!(set.next_deadline(), Some(10_018));
    assert_eq!(set.owner(), MacId::new(4));
    set.release_request(&[1]).unwrap();
    assert_eq!(
        set.release_request(&[1]).map_err(ExplicitError::codes),
        Err((0x0b, 2))
    );
    assert_eq!(set.next_deadline(), None);
}

// CIP Vol. 1 Ed. 3.37 §§3-4.5.9, 3-4.6.2; DeviceNet Vol. 3 Ed. 1.16 table 3-8.7.
#[test]
fn zero_epr_disables_watchdog_and_new_allocation_restores_defaults() {
    let mut set = PredefinedSet::<16>::new();
    let mut dict = StaticDictionary::new();
    let mac = MacId::new(LOCAL).unwrap();
    let mut reply = [0; 2];
    set.allocation_request(&[1, 1], 10, AllocationParent::Predefined)
        .unwrap();
    set.touch_explicit(200);
    assert_eq!(set.next_deadline(), Some(10_200));
    for (rate, deadline) in [(0u16, None), (50, Some(700))] {
        let value = rate.to_le_bytes();
        let write = Request::set_attribute(5, 1, 9, &value);
        assert_eq!(
            set.dispatch(mac, EXP_CAP, write, &mut reply, 500, &mut dict)
                .unwrap(),
            2
        );
        assert_eq!(reply, value);
        assert_eq!(set.next_deadline(), deadline);
    }
    set.on_time(699);
    assert_eq!(set.allocation().bits(), 1);
    set.on_time(700);
    assert_eq!(set.allocation().bits(), 0);
    set.allocation_request(&[1, 9], 701, AllocationParent::Predefined)
        .unwrap();
    assert_eq!(set.next_deadline(), Some(10_701));
    let read = Request::get_attribute(5, 1, 9);
    assert_eq!(
        set.dispatch(mac, EXP_CAP, read, &mut reply, 701, &mut dict)
            .unwrap(),
        2
    );
    assert_eq!(u16::from_le_bytes(reply), DEFAULT_EPR_MS);
}

// CIP Vol. 1 Ed. 3.37 §§3-4.5.9, 3-4.5.12; Vol. 3 Ed. 1.16 table 3-8.7.
#[test]
fn rejected_writes_preserve_the_established_connection() {
    let mac = MacId::new(LOCAL).unwrap();
    let mut set = PredefinedSet::<16>::new();
    let mut dict = StaticDictionary::new();
    set.allocation_request(&[1, 7], 100, AllocationParent::Predefined)
        .unwrap();
    let mut write = Request::set_attribute(5, 1, 9, &[0, 0]);
    assert_eq!(
        set.dispatch(mac, EXP_CAP, write, &mut [], 400, &mut dict),
        Err(CipError::ReplyDataTooLarge.into())
    );
    assert_eq!(set.next_deadline(), Some(10_100));
    write.data = &[3];
    assert_eq!(
        set.dispatch(mac, EXP_CAP, write, &mut [], 400, &mut dict),
        Err(CipError::NotEnoughData.into())
    );
    write.path.attribute = Some(12);
    assert_eq!(
        set.dispatch(mac, EXP_CAP, write, &mut [], 400, &mut dict),
        Ok(0)
    );
    write.data = &[2];
    assert_eq!(
        set.dispatch(mac, EXP_CAP, write, &mut [], 400, &mut dict),
        Err(CipError::InvalidAttributeValue.into())
    );
    let mut value = [0];
    let read = Request::get_attribute(5, 1, 12);
    assert_eq!(
        set.dispatch(mac, EXP_CAP, read, &mut value, 400, &mut dict),
        Ok(1)
    );
    assert_eq!(value, [3]);
    set.on_time(10_100);
    assert_eq!(
        set.dispatch(mac, EXP_CAP, read, &mut value, 10_100, &mut dict),
        Err(CipError::ObjectDoesNotExist.into())
    );
}

#[cfg(feature = "poll")]
#[test]
fn poll_allocation_establishment_timeout_and_reallocation() {
    let mut f = Fixture::new();
    assert_eq!(f.allocate(2, 0), Err((0x09, 2)));
    f.allocate(3, 100).unwrap();
    assert_eq!(f.set.allocation().bits(), 3);
    assert!(!f.set.instance2.endpoint.is_established());
    f.set_epr(2, 100, 200);
    assert!(f.set.instance2.endpoint.is_established());
    assert_eq!(f.set.next_deadline(), Some(10_100));
    f.set
        .instance2
        .endpoint
        .connection
        .arm(220, WatchdogArm::Refresh);
    f.set.on_time(619);
    assert!(f.set.instance2.endpoint.is_established());
    f.set.on_time(620);
    assert!(!f.set.instance2.endpoint.is_established());
    assert_eq!(f.set.allocation().bits(), EXPLICIT);
    assert_eq!(
        f.set
            .allocation_request(&[2, 2], 621, AllocationParent::Predefined)
            .map_err(ExplicitError::codes),
        Err((0x0c, 1))
    );
    f.allocate(2, 622).unwrap();
    f.set_epr(2, 0, 625);
    f.release(1).unwrap();
    assert!(!f.set.explicit_available());
    assert!(f.set.instance2.endpoint.is_established());
    assert_eq!(f.set.next_deadline(), None);
    assert_eq!(f.set.owner(), MacId::new(OWNER));
    f.release(2).unwrap();
    assert_eq!(f.set.owner(), None);
    f.allocate(3, 702).unwrap();
    f.read(2, 16, &[0x20, 4, 0x24, 7, 0x30, 3]);
}

#[cfg(feature = "poll")]
#[test]
fn deferred_explicit_reopens_on_activity_and_expires_with_last_child() {
    let mut f = Fixture::new();
    f.allocate(3, 0).unwrap();
    f.set_epr(2, 0, 10);
    f.access(SET, 1, 12, &[3], &mut [], 10).unwrap();
    f.set.on_time(10_000);
    assert_eq!(f.set.allocation().bits(), POLL);
    assert!(f.set.explicit_available());
    f.set.touch_explicit(10_001);
    assert_eq!(f.set.allocation().bits(), EXPLICIT | POLL);
    f.set.on_time(20_001);
    f.release(POLL).unwrap();
    assert!(!f.set.explicit_available());
}

#[cfg(feature = "poll")]
#[test]
fn set_epr_on_timed_out_connection_skips_validate_assemblies_for_start() {
    use core::cell::Cell;
    use devicenet_core::IoAssemblyPair;

    struct ValidateToggleDict {
        calls: Cell<usize>,
        reject: bool,
    }
    impl ObjectDictionary for ValidateToggleDict {
        fn validate_io_assemblies(&self, _pair: IoAssemblyPair) -> Result<(), CipError> {
            self.calls.set(self.calls.get() + 1);
            if self.reject {
                Err(CipError::InvalidAttributeValue)
            } else {
                Ok(())
            }
        }
        fn dispatch(&mut self, _req: Request<'_>, _out: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::PathDestinationUnknown.into())
        }
    }

    let mut set = PredefinedSet::<16>::new();
    set.configure(Kind::Poll, MAP).unwrap();
    let mut dict = ValidateToggleDict {
        calls: Cell::new(0),
        reject: false,
    };
    let mac = MacId::new(LOCAL).unwrap();

    set.allocation_request(&[EXPLICIT | POLL, OWNER], 0, AllocationParent::Predefined)
        .unwrap();
    let mut reply = [0u8; 2];
    // Disable Explicit watchdog so Poll stays present in TimedOut.
    set.dispatch(
        mac,
        EXP_CAP,
        Request::set_attribute(5, 1, 9, &0u16.to_le_bytes()),
        &mut reply,
        0,
        &mut dict,
    )
    .unwrap();
    // Establish Poll from Configuring -> validates assemblies once.
    set.dispatch(
        mac,
        EXP_CAP,
        Request::set_attribute(5, 2, 9, &100u16.to_le_bytes()),
        &mut reply,
        0,
        &mut dict,
    )
    .unwrap();
    assert_eq!(
        dict.calls.get(),
        1,
        "transitioning from Configuring must call validate_io_assemblies once"
    );
    set.on_time(10_000);
    assert!(
        set.instance2.endpoint.is_timed_out(),
        "Poll must transition to TimedOut"
    );

    // Rejecting validation now must NOT affect SET EPR on an already TimedOut connection.
    dict.reject = true;
    assert_eq!(
        set.dispatch(
            mac,
            EXP_CAP,
            Request::set_attribute(5, 2, 9, &200u16.to_le_bytes()),
            &mut reply,
            10_001,
            &mut dict,
        ),
        Ok(2),
        "SET EPR on TimedOut connection must skip validate_assemblies_for_start"
    );
    assert_eq!(
        reply,
        200u16.to_le_bytes(),
        "SET EPR reply must echo updated rate"
    );
    assert_eq!(
        dict.calls.get(),
        1,
        "SET EPR on TimedOut connection must not invoke validate_io_assemblies"
    );
    assert!(
        set.instance2.endpoint.is_timed_out(),
        "SET EPR on TimedOut connection must keep TimedOut state"
    );
}

#[cfg(all(
    feature = "poll",
    feature = "bit-strobe",
    feature = "multicast-poll",
    feature = "cos",
    feature = "cyclic"
))]
mod full_predefined_tests {
    use super::*;

    #[test]
    fn deleting_one_cos_instance_leaves_its_established_peer_owned_and_usable() {
        for (deleted, remaining) in [(2, 4), (4, 2)] {
            let mut f = Fixture::new();
            f.allocate(0x11, 0).unwrap();
            f.set_epr(2, 0, 1);
            f.set_epr(4, 0, 1);
            f.set.delete_instance(1).unwrap();
            assert_eq!(f.set.owner(), MacId::new(OWNER));
            f.set.delete_instance(deleted).unwrap();
            assert!(f.set.mapping_for_instance(deleted).is_none());
            assert!(f.set.mapping_for_instance(remaining).is_some());
            assert_eq!(
                f.set.delete_instance(deleted),
                Err(CipError::ObjectDoesNotExist)
            );
            assert_eq!(f.set.owner(), MacId::new(OWNER));
            f.set.delete_instance(remaining).unwrap();
            assert_eq!(f.set.owner(), None);
            assert_eq!(f.set.allocation().bits(), 0);
        }
    }

    #[test]
    fn deleting_individual_poll_strobe_and_multicast_instances_preserves_the_others() {
        let mut f = Fixture::new();
        f.allocate(0x0f, 0).unwrap();
        for (instance, mask) in [(5, 7), (2, 5), (3, 1), (1, 0)] {
            f.set.delete_instance(instance).unwrap();
            assert_eq!(f.set.allocation().bits(), mask);
            assert_eq!(
                f.set.delete_instance(instance),
                Err(CipError::ObjectDoesNotExist)
            );
        }
        assert_eq!(
            f.set.delete_instance(u16::MAX),
            Err(CipError::ObjectDoesNotExist)
        );
    }

    #[cfg(feature = "ucmm")]
    #[test]
    fn deleting_the_final_dynamic_parents_child_releases_predefined_ownership() {
        let mut f = Fixture::new();
        f.set
            .allocation_request(&[0x0c, OWNER], 0, AllocationParent::Dynamic)
            .unwrap();
        f.set.delete_instance(3).unwrap();
        assert_eq!(f.set.owner(), MacId::new(OWNER));
        assert_eq!(f.set.allocation().bits(), 8);
        f.set.delete_instance(5).unwrap();
        assert_eq!(f.set.owner(), None);
        assert_eq!(f.set.allocation().bits(), 0);
    }

    #[test]
    fn mixed_allocations_preserve_owner_and_validate_all_choices_before_committing() {
        let mut f = Fixture::new();
        assert_eq!(f.allocate(0x0c, 0), Err((0x09, 2)));
        assert_eq!(f.allocate(0x31, 0), Err((0x09, 2)));
        assert_eq!(f.allocate(0x41, 0), Err((0x09, 2)));
        assert_eq!(f.set.owner(), None);
        f.allocate(0x0d, 0).unwrap();
        assert_eq!(f.set.allocation().bits(), 0x0d);
        assert_eq!(
            f.set
                .allocation_request(&[0x10, 3], 0, AllocationParent::Predefined)
                .map_err(ExplicitError::codes),
            Err((0x0c, 1))
        );
        assert_eq!(f.allocate(0x0a, 0), Err((0x0b, 2)));
        assert_eq!(f.release(0x0a), Err((0x0b, 2)));
        assert_eq!(f.set.allocation().bits(), 0x0d);
        f.release(0x0c).unwrap();
        assert_eq!(f.set.allocation().bits(), 1);
        f.release(1).unwrap();
        assert_eq!(f.set.owner(), None);
    }

    #[test]
    fn configured_ack_images_use_separate_directions_and_survive_release() {
        let mut f = Fixture::new();
        let ack = IoMapping::new(
            AssemblyEndpoint::new(0x0109, 9),
            AssemblyEndpoint::new(18, 13),
        );
        f.set.configure_ack(ack).unwrap();
        f.allocate(0x11, 0).unwrap();
        assert_eq!(f.set.configure_ack(ack), Err(CipError::ObjectStateConflict));
        f.read(2, 7, &[9, 0]);
        f.read(2, 8, &[1, 0]);
        f.read(2, 13, &[8, 0]);
        f.read(2, 14, &[0x20, 4, 0x25, 0, 9, 1, 0x30, 3]);
        f.read(4, 7, &[3, 0]);
        f.read(4, 8, &[13, 0]);
        f.read(4, 15, &[4, 0]);
        f.read(4, 16, &[0x20, 0x2b, 0x24, 1]);
        f.set_epr(2, 0, 1);
        f.set_epr(4, 0, 1);
        let bindings = f.set.io_bindings();
        assert_eq!(
            bindings.poll,
            Some(IoAssemblyPair::new(Some(0x0109), Some(7)))
        );
        assert_eq!(bindings.cos, Some(IoAssemblyPair::new(Some(2), Some(18))));
        f.release(0x11).unwrap();
        assert_eq!(f.set.ack_config, Some(ack));
        f.allocate(0x61, 3).unwrap();
        f.read(2, 7, &[0, 0]);
        f.read(2, 13, &[0, 0]);
        f.read(2, 14, &[]);
        f.read(4, 8, &[0, 0]);
        f.read(4, 5, &[0xff, 0xff]);
        f.read(4, 15, &[0, 0]);
        f.read(4, 16, &[]);
        assert_eq!(f.set.mapping_for_instance(4).unwrap().consumed, None);
        f.release(0x21).unwrap();
        f.allocate(0x13, 4).unwrap();
        f.read(2, 7, &[3, 0]);
        f.read(4, 8, &[13, 0]);
    }

    #[test]
    fn symmetric_poll_and_event_allocation_conflict_and_compatibility() {
        // 1. COS/Cyclic with companion == true conflicts with Poll in BOTH orders with (0x02, 4).
        for (event, suppress) in [
            (Kind::ChangeOfState, 0),
            (Kind::ChangeOfState, SUPPRESS_ACK),
            (Kind::Cyclic, 0),
            (Kind::Cyclic, SUPPRESS_ACK),
        ] {
            let mut f = Fixture::new();
            let bit = event.as_u8();

            // Order A: Event (with consumed != None -> companion) first, then Poll.
            f.allocate(EXPLICIT | bit | suppress, 0).unwrap();
            f.read(2, 7, &[0, 0]);
            f.read(4, 7, &[3, 0]);
            assert_eq!(f.allocate(POLL, 0), Err((0x02, 4)));
            f.release(bit).unwrap();

            // Order B: Poll first, then Event (with consumed != None -> companion).
            f.allocate(POLL, 0).unwrap();
            assert_eq!(f.allocate(bit | suppress, 0), Err((0x02, 4)));
            f.release(POLL).unwrap();

            // Simultaneous Poll | Event in same request succeeds!
            f.allocate(POLL | bit | suppress, 0).unwrap();
            f.read(2, 7, &[3, 0]);
            f.release(EXPLICIT | POLL | bit).unwrap();
            assert_eq!(f.set.owner(), None);
        }

        // 2. COS/Cyclic with companion == false (input-only / no ACK consumer) is
        //    compatible with Poll in BOTH orders!
        let input_only = IoMapping::new(AssemblyEndpoint::new(2, 3), None);
        for (event, suppress) in [
            (Kind::ChangeOfState, 0),
            (Kind::ChangeOfState, SUPPRESS_ACK),
            (Kind::Cyclic, 0),
            (Kind::Cyclic, SUPPRESS_ACK),
        ] {
            let mut set = PredefinedSet::<16>::new();
            set.configure(Kind::Poll, MAP).unwrap();
            set.configure(event, input_only).unwrap();
            let bit = event.as_u8();

            // Order A: input-only Event first, then Poll.
            set.allocation_request(
                &[EXPLICIT | bit | suppress, OWNER],
                0,
                AllocationParent::Predefined,
            )
            .unwrap();
            assert!(!set.instance_present(2));
            assert!(set.instance_present(4));
            set.allocation_request(&[POLL, OWNER], 0, AllocationParent::Predefined)
                .unwrap();
            assert!(set.instance_present(2));
            assert_eq!(set.allocation().bits(), EXPLICIT | POLL | bit | suppress);
            set.release_request(&[EXPLICIT | POLL | bit]).unwrap();
            assert_eq!(set.owner(), None);

            // Order B: Poll first, then input-only Event.
            set.allocation_request(&[EXPLICIT | POLL, OWNER], 0, AllocationParent::Predefined)
                .unwrap();
            set.allocation_request(&[bit | suppress, OWNER], 0, AllocationParent::Predefined)
                .unwrap();
            assert_eq!(set.allocation().bits(), EXPLICIT | POLL | bit | suppress);
            set.release_request(&[bit]).unwrap();
            assert_eq!(set.allocation().bits(), EXPLICIT | POLL);
            set.release_request(&[EXPLICIT | POLL]).unwrap();
            assert_eq!(set.owner(), None);
        }
    }

    #[test]
    fn invalid_ack_image_preserves_previous_configuration_and_empty_ack_is_the_default() {
        let mut f = Fixture::new();
        assert_eq!(f.set.ack_config, None);
        f.set.configure_ack(MAP).unwrap();
        let oversized = IoMapping::new(AssemblyEndpoint::new(2, 255), MAP.consumed);
        assert_eq!(
            f.set.configure_ack(oversized),
            Err(CipError::InvalidParameter)
        );
        assert_eq!(f.set.ack_config, Some(MAP));
        f.set.configure_ack(IoMapping::EMPTY).unwrap();
        assert_eq!(f.set.ack_config, None);
        f.allocate(0x11, 0).unwrap();
        f.read(2, 7, &[0, 0]);
        f.read(4, 8, &[0, 0]);
        f.read(4, 16, &[0x20, 0x2b, 0x24, 1]);
    }

    #[test]
    fn multicast_requires_a_group_two_message_one_identifier_before_establishment() {
        let mut f = Fixture::new();
        f.allocate(0x0d, 0).unwrap();
        f.read(3, 4, &(0x380u16 | u16::from(LOCAL)).to_le_bytes());
        f.read(3, 5, &(0x400u16 | u16::from(OWNER) << 3).to_le_bytes());
        f.read(3, 6, &[2]);
        f.read(3, 7, &[3, 0]);
        f.read(3, 8, &[8, 0]);
        f.read(5, 1, &[1]);
        f.read(5, 4, &(0x300u16 | u16::from(LOCAL)).to_le_bytes());
        f.read(5, 5, &[0xff, 0xff]);
        assert_eq!(
            f.access(SET, 5, 9, &[50, 0], &mut [0; 2], 1),
            Err(CipError::InvalidAttributeValue
                .with_additional(conn_status::MULTICAST_NO_CONSUMED_ID))
        );
        f.read(5, 9, &[0, 0]);
        assert_eq!(
            f.access(SET, 5, 5, &[0x0a, 4], &mut [], 1),
            Err(CipError::InvalidAttributeValue.into())
        );
        assert_eq!(f.access(SET, 5, 5, &[0x19, 4], &mut [], 1), Ok(0));
        f.set_epr(5, 50, 2);
        f.read(5, 1, &[3]);
        assert!(f.set.multicast.is_established());
        assert_eq!(f.access(SET, 5, 5, &[0x21, 4], &mut [], 3), Ok(0));
        f.read(5, 5, &[0x21, 4]);
    }

    #[test]
    fn suppressed_producer_keeps_its_established_state_without_consumer_acknowledgments() {
        let mut f = Fixture::new();
        f.allocate(0x61, 0).unwrap();
        f.set_epr(4, 100, 0);
        f.set.on_time(15_000);
        f.read(4, 1, &[3]);
        assert!(f.set.producer_ep.is_established());
    }

    #[test]
    #[cfg(feature = "ucmm")]
    fn dynamic_parent_releases_only_children_that_have_not_established() {
        let mut f = Fixture::new();
        f.set
            .allocation_request(&[4, OWNER], 10, AllocationParent::Dynamic)
            .unwrap();
        assert_eq!(f.set.allocation().bits(), 4);
        assert_eq!(f.set.owner(), MacId::new(OWNER));
        f.set.dynamic_parent_closed();
        assert_eq!(f.set.allocation().bits(), 0);
        assert_eq!(f.set.owner(), None);

        f.set
            .allocation_request(&[4, OWNER], 20, AllocationParent::Dynamic)
            .unwrap();
        f.set_epr(3, 100, 20);
        f.set.dynamic_parent_closed();
        assert_eq!(f.set.allocation().bits(), 4);
        assert!(f.set.strobe.is_established());
        f.set.on_time(10_020);
        assert_eq!(f.set.allocation().bits(), 0);
        assert_eq!(f.set.owner(), None);
    }

    #[test]
    fn deferred_explicit_is_deleted_when_the_last_extended_child_times_out() {
        let mut f = Fixture::new();
        f.allocate(5, 0).unwrap();
        f.access(SET, 1, 12, &[3], &mut [], 0).unwrap();
        f.set_epr(3, 3000, 0);
        f.set.on_time(10_000);
        assert!(f.set.explicit_available());
        assert_eq!(f.set.allocation().bits(), 4);
        f.set.on_time(12_000);
        assert!(!f.set.explicit_available());
        assert_eq!(f.set.owner(), None);
    }

    #[test]
    fn timed_out_child_can_be_reallocated_and_returns_to_its_default_attributes() {
        let mut f = Fixture::new();
        f.allocate(5, 0).unwrap();
        f.access(SET, 1, 9, &[0, 0], &mut [0; 2], 0).unwrap();
        f.set_epr(3, 500, 0);
        f.set.on_time(10_000);
        f.read(3, 1, &[4]);
        assert_eq!(f.set.allocation().bits(), 1);
        assert_eq!(f.set.owner(), MacId::new(OWNER));
        f.allocate(4, 10_001).unwrap();
        f.read(3, 1, &[1]);
        f.read(3, 9, &[0, 0]);
        assert_eq!(f.set.allocation().bits(), 5);
        assert_eq!(f.allocate(4, 10_002), Err((0x0b, 2)));
    }

    #[test]
    fn invalid_epr_rolls_back_and_companion_survives_producer_auto_delete() {
        let mut f = Fixture::new();
        f.allocate(0x11, 0).unwrap();
        f.access(SET, 4, 17, &[20, 0], &mut [0; 2], 0).unwrap();
        assert_eq!(
            f.access(SET, 4, 9, &[10, 0], &mut [0; 2], 0),
            Err(CipError::InvalidAttributeValue.with_additional(conn_status::PIT_EXCEEDS_EPR))
        );
        assert!(!f.set.producer_ep.is_established());
        f.access(SET, 4, 12, &[1], &mut [], 0).unwrap();
        f.set_epr(4, 100, 0);
        // CIP Vol. 1 §3-4 / CIP PCTS §4.4 (2.16, 2.20): WTA (0..=2) remains settable in Established.
        assert_eq!(f.access(SET, 4, 12, &[0], &mut [], 0), Ok(0));
        assert_eq!(
            f.access(SET, 4, 12, &[0xff], &mut [], 0),
            Err(CipError::InvalidAttributeValue.into())
        );
        assert_eq!(f.access(SET, 4, 12, &[1], &mut [], 0), Ok(0));
        f.set_epr(2, 0, 0);
        f.set.on_time(10_000);
        assert_eq!(f.set.owner(), MacId::new(OWNER));
        assert!(!f.set.producer_ep.is_established());
        assert!(f.set.instance2.endpoint.is_established());
        assert!(f.set.mapping_for_instance(2).is_some());
        assert!(f.set.mapping_for_instance(4).is_none());
        assert_eq!(f.set.present().bits(), Kind::ChangeOfState.as_u8());
        assert_eq!(f.set.allocation().bits(), 0);
        f.release(Kind::ChangeOfState.as_u8()).unwrap();
        assert_eq!(f.set.present().bits(), 0);
        assert!(f.set.mapping_for_instance(2).is_none());
        assert_eq!(f.set.owner(), None);
    }

    #[test]
    fn wta_configuring_guard_pit_le_epr_and_service_first_on_missing_attr() {
        let mut f = Fixture::new();
        f.allocate(0x11, 0).unwrap();
        let mac = MacId::new(LOCAL).unwrap();

        // Reset(0x05) and Apply(0x0D) without attribute must return ServiceNotSupported (0x08).
        for inst in [1u16, 2, 4] {
            for svc in [0x05u8, 0x0d] {
                let req = Request::service(svc, 5, inst, &[]);
                assert_eq!(
                    f.set.dispatch(mac, 64, req, &mut [], 0, &mut f.dict),
                    Err(CipError::ServiceNotSupported.into())
                );
            }
        }

        // Configuring state with EPR=0 allows setting PIT, then rejects EPR < PIT.
        assert_eq!(
            f.access(SET, 4, 17, &3000u16.to_le_bytes(), &mut [0; 2], 0),
            Ok(2)
        );
        assert_eq!(
            f.access(SET, 4, 9, &100u16.to_le_bytes(), &mut [0; 2], 0),
            Err(CipError::InvalidAttributeValue.with_additional(conn_status::PIT_EXCEEDS_EPR))
        );
        assert_eq!(
            f.access(SET, 4, 17, &50u16.to_le_bytes(), &mut [0; 2], 0),
            Ok(2)
        );

        // WTA (Attr 12) accepts 0..=2 in Configuring, Established, and TimedOut (CIP PCTS §4.4 2.6/2.16/2.22).
        assert_eq!(f.access(SET, 2, 12, &[1], &mut [], 0), Ok(0));
        f.set_epr(2, 100, 0);
        assert_eq!(f.access(SET, 2, 12, &[0], &mut [], 0), Ok(0));
        assert_eq!(
            f.access(SET, 2, 12, &[3], &mut [], 0),
            Err(CipError::InvalidAttributeValue.into())
        );
        // TimedOut (action=0) on Instance 4 allows WTA and still enforces PIT <= EPR.
        f.set_epr(1, 0, 0);
        f.access(SET, 4, 12, &[0], &mut [], 0).unwrap();
        f.set_epr(4, 100, 0);
        assert_eq!(
            f.access(SET, 4, 17, &101u16.to_le_bytes(), &mut [0; 2], 0),
            Err(CipError::InvalidAttributeValue.into())
        );
        f.set.on_time(10_000);
        assert!(f.set.producer_ep.is_timed_out());
        assert_eq!(f.access(SET, 4, 12, &[1], &mut [], 0), Ok(0));
        assert_eq!(
            f.access(SET, 4, 12, &[0xff], &mut [], 0),
            Err(CipError::InvalidAttributeValue.into())
        );
        assert_eq!(
            f.access(SET, 4, 17, &101u16.to_le_bytes(), &mut [0; 2], 0),
            Err(CipError::InvalidAttributeValue.into())
        );
    }

    #[test]
    #[cfg(feature = "poll")]
    fn reap_preserves_configuring_and_timed_out_io_siblings_with_parent_and_reaps_orphans() {
        // 1. Predefined allocation: releasing Explicit while Poll is only Configuring reaps the set
        //    (CT31.5 g2srvr_01).
        let mut f = Fixture::new();
        f.allocate(EXPLICIT | POLL, 0).unwrap();
        f.read(2, 1, &[ConnectionState::Configuring.as_u8()]);
        f.release(EXPLICIT).unwrap();
        assert_eq!(f.set.owner(), None);
        assert_eq!(f.set.present().bits(), 0);

        // 2. Dynamic UCMM parent preserves both Configuring and TimedOut I/O siblings across
        //    on_time ticks until dynamic_parent_closed().
        #[cfg(all(feature = "ucmm", feature = "bit-strobe"))]
        {
            let strobe_bit = AllocationChoice::BIT_STROBE.bits();
            f.set
                .allocation_request(&[POLL | strobe_bit, OWNER], 0, AllocationParent::Dynamic)
                .unwrap();
            f.set_epr(3, 100, 0);
            f.set.on_time(10_000);
            // Poll is Configuring and Strobe is TimedOut; dynamic_parent keeps both alive.
            f.read(2, 1, &[ConnectionState::Configuring.as_u8()]);
            f.read(3, 1, &[ConnectionState::TimedOut.as_u8()]);
            assert_eq!(f.set.owner(), MacId::new(OWNER));
            assert_eq!(f.set.present().bits(), POLL | strobe_bit);

            // Once dynamic parent closes with no Established I/O, reap() resets the set.
            f.set.dynamic_parent_closed();
            assert_eq!(f.set.owner(), None);
            assert_eq!(f.set.present().bits(), 0);
        }
    }

    #[test]
    #[cfg(feature = "cyclic")]
    fn cyclic_rejects_zero_epr_while_cos_allows_zero_epr() {
        let mut f = Fixture::new();
        f.allocate(EXPLICIT | Kind::Cyclic.as_u8(), 0).unwrap();
        assert_eq!(
            f.access(SET, 4, 9, &[0, 0], &mut [0; 2], 0),
            Err(CipError::InvalidAttributeValue.into())
        );
        f.read(4, 1, &[ConnectionState::Configuring.as_u8()]);
        f.set_epr(4, 50, 0);
        f.read(4, 1, &[ConnectionState::Established.as_u8()]);
        f.release(EXPLICIT | Kind::Cyclic.as_u8()).unwrap();

        // COS still permits EPR == 0.
        f.allocate(EXPLICIT | Kind::ChangeOfState.as_u8(), 100)
            .unwrap();
        assert_eq!(f.access(SET, 4, 9, &[0, 0], &mut [0; 2], 100), Ok(2));
        f.read(4, 1, &[ConnectionState::Established.as_u8()]);
    }

    #[test]
    fn auto_delete_cleans_all_io_endpoint_fields_on_instances_2_3_5() {
        let mut f = Fixture::new();
        f.allocate(0x0f, 0).unwrap();
        f.set_epr(1, 0, 0);
        assert_eq!(
            f.access(SET, 5, 5, &[0x19, 4], &mut [], 0),
            Ok(0),
            "assign Multicast consumed CAN ID"
        );
        for inst in [2u16, 3, 5] {
            assert_eq!(
                f.access(SET, inst, 17, &25u16.to_le_bytes(), &mut [0; 2], 0),
                Ok(2),
                "set PIT on instance {inst}"
            );
            assert_eq!(
                f.access(SET, inst, 12, &[1], &mut [], 0),
                Ok(0),
                "set AutoDelete WTA on instance {inst}"
            );
            f.set_epr(inst, 100, 0);
        }
        assert!(
            f.set.multicast.consumed_id.is_some(),
            "Multicast consumed_id must be set before expiry"
        );
        f.set.on_time(10_000);
        for (label, ep) in [
            ("instance 2", &f.set.instance2.endpoint),
            ("instance 3", &f.set.strobe),
            ("instance 5", &f.set.multicast),
        ] {
            assert!(!ep.is_present(), "{label} must be deleted on AutoDelete");
            assert_eq!(ep.trigger, 0, "{label} trigger must be cleared");
            assert_eq!(ep.pit, 0, "{label} pit must be cleared");
            assert_eq!(ep.consumed_id, None, "{label} consumed_id must be cleared");
        }
        assert_eq!(
            f.set.instance2.owner, None,
            "instance 2 owner must be cleared on AutoDelete"
        );
    }

    #[test]
    fn auto_delete_cleans_instance_4_and_resets_producer() {
        let mut set = PredefinedSet::<16>::new();
        set.configure(
            Kind::ChangeOfState,
            IoMapping::new(AssemblyEndpoint::new(2, 3), None),
        )
        .unwrap();
        let mut dict = StaticDictionary::new();
        let mac = MacId::new(LOCAL).unwrap();
        let mut reply = [0u8; 4];

        set.allocation_request(&[0x11, OWNER], 0, AllocationParent::Predefined)
            .unwrap();
        set.dispatch(
            mac,
            EXP_CAP,
            Request::set_attribute(5, 1, 9, &[0, 0]),
            &mut reply[..2],
            0,
            &mut dict,
        )
        .unwrap();
        set.ack_object_dispatch(
            Request::set_attribute(0x2b, 1, 1, &50u16.to_le_bytes()),
            &mut reply[..2],
        )
        .unwrap();
        set.ack_object_dispatch(Request::set_attribute(0x2b, 1, 2, &[3]), &mut [])
            .unwrap();
        set.dispatch(
            mac,
            EXP_CAP,
            Request::set_attribute(5, 4, 17, &20u16.to_le_bytes()),
            &mut reply[..2],
            0,
            &mut dict,
        )
        .unwrap();
        set.dispatch(
            mac,
            EXP_CAP,
            Request::set_attribute(5, 4, 12, &[1]),
            &mut [],
            0,
            &mut dict,
        )
        .unwrap();
        set.dispatch(
            mac,
            EXP_CAP,
            Request::set_attribute(5, 4, 9, &100u16.to_le_bytes()),
            &mut reply[..2],
            0,
            &mut dict,
        )
        .unwrap();
        set.synchronize_io(mac, 0, &mut dict);
        assert!(
            set.producer_frame().is_some(),
            "COS producer frame must be queued before AutoDelete"
        );

        set.on_time(10_000);
        assert!(!set.producer_ep.is_present(), "instance 4 must be deleted");
        assert_eq!(set.producer_ep.trigger, 0, "instance 4 trigger cleared");
        assert_eq!(set.producer_ep.pit, 0, "instance 4 pit cleared");
        assert_eq!(
            set.producer_ep.consumed_id, None,
            "instance 4 consumed_id cleared"
        );
        assert!(
            set.producer_frame().is_none(),
            "AutoDelete must clear pending producer frame"
        );
        let n = set
            .ack_object_dispatch(Request::get_attribute(0x2b, 1, 1), &mut reply)
            .unwrap();
        assert_eq!(
            &reply[..n],
            &16u16.to_le_bytes(),
            "AutoDelete must reset ack_ms to 16"
        );
        let n = set
            .ack_object_dispatch(Request::get_attribute(0x2b, 1, 2), &mut reply)
            .unwrap();
        assert_eq!(&reply[..n], &[1], "AutoDelete must reset retry_limit to 1");
    }

    #[test]
    fn timed_out_stops_instance_4_producer_preserving_ack_handler() {
        let mut set = PredefinedSet::<16>::new();
        set.configure(
            Kind::ChangeOfState,
            IoMapping::new(AssemblyEndpoint::new(2, 3), None),
        )
        .unwrap();
        let mut dict = StaticDictionary::new();
        let mac = MacId::new(LOCAL).unwrap();
        let mut reply = [0u8; 4];

        set.allocation_request(&[0x11, OWNER], 0, AllocationParent::Predefined)
            .unwrap();
        set.dispatch(
            mac,
            EXP_CAP,
            Request::set_attribute(5, 1, 9, &[0, 0]),
            &mut reply[..2],
            0,
            &mut dict,
        )
        .unwrap();
        set.ack_object_dispatch(
            Request::set_attribute(0x2b, 1, 1, &50u16.to_le_bytes()),
            &mut reply[..2],
        )
        .unwrap();
        set.ack_object_dispatch(Request::set_attribute(0x2b, 1, 2, &[3]), &mut [])
            .unwrap();
        set.dispatch(
            mac,
            EXP_CAP,
            Request::set_attribute(5, 4, 9, &100u16.to_le_bytes()),
            &mut reply[..2],
            0,
            &mut dict,
        )
        .unwrap();
        set.synchronize_io(mac, 0, &mut dict);
        assert!(
            set.producer_frame().is_some(),
            "COS producer frame must be queued before TimedOut"
        );

        set.on_time(10_000);
        assert!(
            set.producer_ep.is_timed_out(),
            "instance 4 must be TimedOut"
        );
        assert!(
            set.producer_frame().is_none(),
            "TimedOut must stop pending producer frame immediately"
        );
        let n = set
            .ack_object_dispatch(Request::get_attribute(0x2b, 1, 1), &mut reply)
            .unwrap();
        assert_eq!(
            &reply[..n],
            &50u16.to_le_bytes(),
            "TimedOut must preserve ack_ms"
        );
        let n = set
            .ack_object_dispatch(Request::get_attribute(0x2b, 1, 2), &mut reply)
            .unwrap();
        assert_eq!(&reply[..n], &[3], "TimedOut must preserve retry_limit");
    }

    #[test]
    fn timed_out_bidirectional_event_can_reallocate_while_active_companion_rejects() {
        for event in [Kind::ChangeOfState, Kind::Cyclic] {
            let bit = event.as_u8();
            let mut f = Fixture::new();
            f.allocate(EXPLICIT | bit, 0).unwrap();
            f.set_epr(1, 0, 0);
            f.set_epr(2, 100, 0);
            f.set_epr(4, 100, 0);
            f.set.on_time(10_000);
            f.read(2, 1, &[ConnectionState::TimedOut.as_u8()]);
            f.read(4, 1, &[ConnectionState::TimedOut.as_u8()]);

            assert_eq!(
                f.allocate(bit, 10_001),
                Ok(()),
                "re-allocating timed-out bidirectional {event:?} must succeed"
            );
            f.read(2, 1, &[ConnectionState::Configuring.as_u8()]);
            f.read(4, 1, &[ConnectionState::Configuring.as_u8()]);
            assert_eq!(
                f.allocate(bit, 10_002),
                Err((0x0b, 2)),
                "duplicate allocation while Configuring must fail with AlreadyInRequestedMode"
            );
        }

        // Active (Established) companion blocks EVENT_MASK re-allocation after Instance 4 expires.
        let mut f = Fixture::new();
        f.allocate(EXPLICIT | Kind::ChangeOfState.as_u8(), 0)
            .unwrap();
        f.set_epr(1, 0, 0);
        f.set_epr(2, 0, 0);
        f.set_epr(4, 100, 0);
        f.set.on_time(10_000);
        assert!(f.set.producer_ep.is_timed_out(), "instance 4 timed out");
        assert!(
            f.set.instance2.endpoint.is_established(),
            "companion still established"
        );
        assert_eq!(
            f.allocate(Kind::ChangeOfState.as_u8(), 10_001),
            Err((0x0b, 2)),
            "active companion must reject COS re-allocation"
        );
        assert_eq!(
            f.allocate(Kind::ChangeOfState.as_u8() | SUPPRESS_ACK, 10_001),
            Err((0x0b, 2)),
            "active companion must reject COS | ACK_SUPPRESS re-allocation"
        );
    }

    #[test]
    fn ack_suppress_reallocation_clears_timed_out_companion() {
        let mut set = PredefinedSet::<16>::new();
        set.configure(
            Kind::ChangeOfState,
            IoMapping::new(AssemblyEndpoint::new(2, 3), None),
        )
        .unwrap();
        set.configure_ack(IoMapping::new(AssemblyEndpoint::new(11, 2), None))
            .unwrap();
        let mut dict = StaticDictionary::new();
        let mac = MacId::new(LOCAL).unwrap();
        let mut reply = [0u8; 2];

        set.allocation_request(
            &[EXPLICIT | Kind::ChangeOfState.as_u8(), OWNER],
            0,
            AllocationParent::Predefined,
        )
        .unwrap();
        assert!(
            set.instance_present(2),
            "acknowledged COS with ACK produced needs companion"
        );
        for (inst, epr) in [(1u16, 0u16), (2, 100), (4, 100)] {
            let epr_bytes = epr.to_le_bytes();
            let req = Request::set_attribute(5, inst, 9, &epr_bytes);
            set.dispatch(mac, EXP_CAP, req, &mut reply, 0, &mut dict)
                .unwrap();
        }
        set.on_time(10_000);
        assert!(
            set.instance2.endpoint.is_timed_out(),
            "companion must be TimedOut"
        );
        assert!(set.producer_ep.is_timed_out(), "producer must be TimedOut");

        set.allocation_request(
            &[Kind::ChangeOfState.as_u8() | SUPPRESS_ACK, OWNER],
            10_001,
            AllocationParent::Predefined,
        )
        .unwrap();
        assert!(
            !set.instance_present(2),
            "ACK_SUPPRESS re-allocation must clear timed-out companion instance 2"
        );
        assert!(
            set.instance_present(4),
            "ACK_SUPPRESS re-allocation must recreate producer instance 4"
        );
        assert_eq!(
            set.allocation().bits(),
            EXPLICIT | Kind::ChangeOfState.as_u8() | SUPPRESS_ACK,
            "allocation mask must reflect ACK_SUPPRESS"
        );
    }
}
