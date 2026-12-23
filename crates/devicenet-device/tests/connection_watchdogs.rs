//! Connection watchdog indications (CIP Vol. 1 Ed. 3.37 §3-4.6.2).
#![cfg(any(feature = "group2-only", feature = "ucmm"))]

use devicenet_core::protocol::WatchdogTimeoutAction as Action;
use devicenet_core::{
    CanFrame, CipError, ExplicitError, Identity, IoAssemblyPair, MacId, ObjectDictionary, Request,
    TxOutcome,
};
use devicenet_device::{Device, DeviceConfig, DeviceMode};

#[derive(Debug, Eq, PartialEq)]
enum Event {
    Timeout(u16, Action),
    Closed,
}

#[derive(Default)]
struct Recorder(Vec<Event>);

impl ObjectDictionary for Recorder {
    fn connection_timed_out(&mut self, instance: u16, action: Action) {
        self.0.push(Event::Timeout(instance, action));
    }

    fn io_connection_closed(&mut self, _: IoAssemblyPair) {
        self.0.push(Event::Closed);
    }

    fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
        Err(CipError::PathDestinationUnknown.into())
    }
}

fn online(mode: DeviceMode) -> Device<Recorder> {
    let identity = Identity {
        vendor_id: 1,
        device_type: 1,
        product_code: 2,
        major_revision: 1,
        minor_revision: 1,
        serial_number: 1,
    };
    let config = DeviceConfig::new(MacId::new(2).expect("valid MAC ID"), identity).with_mode(mode);
    let mut dev = Device::new(config, Recorder::default());
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    dev
}

fn exchange(dev: &mut Device<Recorder>, id: u16, bytes: &[u8], reply: &[u8]) {
    dev.on_frame(&CanFrame::from_raw(id, bytes).expect("valid request frame"))
        .expect("request accepted");
    assert_eq!(
        dev.pending_frame().expect("response").data(),
        reply,
        "request {bytes:?}"
    );
    dev.tx_result(TxOutcome::Sent);
}

#[cfg(feature = "group2-only")]
#[test]
fn explicit_timeout_notifies_once_and_manual_release_is_silent() {
    let mut dev = online(DeviceMode::Group2Only);
    exchange(&mut dev, 0x416, &[1, 0x4b, 3, 1, 1, 1], &[1, 0xcb, 0]);
    dev.on_time(11_999);
    assert!(dev.dictionary().0.is_empty());
    dev.on_time(12_000);
    dev.on_time(12_000);
    exchange(&mut dev, 0x416, &[1, 0x4b, 3, 1, 1, 1], &[1, 0xcb, 0]);
    exchange(&mut dev, 0x416, &[1, 0x4c, 3, 1, 1], &[1, 0xcc]);
    dev.on_time(30_000);
    assert_eq!(dev.dictionary().0, [Event::Timeout(1, Action::AutoDelete)]);
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
#[test]
fn io_watchdog_notifies_before_close_and_auto_reset_rearms_without_closing() {
    use devicenet_core::IoMapping;
    for action in [Action::TimedOut, Action::AutoDelete, Action::AutoReset] {
        let mut dev = online(DeviceMode::Group2Only);
        dev.configure_poll(IoMapping::EMPTY).unwrap();
        exchange(&mut dev, 0x416, &[1, 0x4b, 3, 1, 3, 1], &[1, 0xcb, 0]);
        exchange(&mut dev, 0x414, &[1, 0x10, 5, 1, 9, 0, 0], &[1, 0x90, 0, 0]);
        exchange(
            &mut dev,
            0x414,
            &[1, 0x10, 5, 2, 12, action.as_u8()],
            &[1, 0x90],
        );
        exchange(
            &mut dev,
            0x414,
            &[1, 0x10, 5, 2, 9, 50, 0],
            &[1, 0x90, 50, 0],
        );
        dev.on_time(11_999);
        assert!(dev.dictionary().0.is_empty());
        dev.on_time(12_000);
        dev.on_time(12_000);
        dev.on_time(12_199);
        if action == Action::AutoReset {
            assert_eq!(dev.dictionary().0, [Event::Timeout(2, action)]);
            assert_eq!(dev.next_deadline(), Some(12_200));
            dev.on_time(12_200);
            assert_eq!(
                dev.dictionary().0,
                [Event::Timeout(2, action), Event::Timeout(2, action)]
            );
            dev.on_time(u64::MAX);
            dev.on_time(u64::MAX);
            assert_eq!(dev.dictionary().0.len(), 3);
            assert_eq!(dev.next_deadline(), None);
        } else {
            assert_eq!(
                dev.dictionary().0,
                [Event::Timeout(2, action), Event::Closed]
            );
        }
    }
}

#[cfg(feature = "ucmm")]
#[test]
fn dynamic_timeout_notifies_once_even_when_transport_is_reaped() {
    let mut dev = online(DeviceMode::Ucmm);
    exchange(&mut dev, 0x781, &[2, 0x4b, 0, 0x34], &[1, 0xcb, 0, 0, 6, 0]);
    dev.on_time(11_999);
    assert!(dev.dictionary().0.is_empty());
    dev.on_time(12_000);
    dev.on_time(12_001);
    assert_eq!(dev.dictionary().0, [Event::Timeout(6, Action::AutoDelete)]);
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
#[test]
fn deferred_parent_reports_expiry_once_and_not_again_on_child_deletion() {
    use devicenet_core::IoMapping;
    let mut dev = online(DeviceMode::Group2Only);
    dev.configure_poll(IoMapping::EMPTY).unwrap();
    exchange(&mut dev, 0x416, &[1, 0x4b, 3, 1, 3, 1], &[1, 0xcb, 0]);
    exchange(&mut dev, 0x414, &[1, 0x10, 5, 1, 12, 3], &[1, 0x90]);
    exchange(&mut dev, 0x414, &[1, 0x10, 5, 2, 9, 0, 0], &[1, 0x90, 0, 0]);
    dev.on_time(12_000);
    dev.on_time(15_000);
    assert_eq!(
        dev.dictionary().0,
        [Event::Timeout(1, Action::DeferredDelete)]
    );
    dev.dispatch(Request::service(9, 5, 2, &[]), &mut [])
        .unwrap();
    assert_eq!(
        dev.dictionary().0,
        [Event::Timeout(1, Action::DeferredDelete), Event::Closed]
    );
    let mut allocation = [0; 2];
    assert_eq!(
        dev.dispatch(Request::get_attribute(3, 1, 5), &mut allocation),
        Ok(2)
    );
    assert_eq!(allocation, [0, 0xff]);
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "bit-strobe",
    feature = "multicast-poll",
    feature = "cos",
    feature = "cyclic"
))]
#[test]
fn simultaneous_watchdogs_report_each_instance_before_io_closes() {
    use devicenet_core::{IoMapping, PredefinedConnection as Kind};
    for event in [Kind::ChangeOfState, Kind::Cyclic] {
        let mut dev = online(DeviceMode::Group2Only);
        for kind in [Kind::Poll, Kind::BitStrobe, Kind::MulticastPoll, event] {
            dev.configure_predefined(kind, IoMapping::EMPTY).unwrap();
        }
        exchange(
            &mut dev,
            0x416,
            &[1, 0x4b, 3, 1, 0x0f | event.as_u8(), 1],
            &[1, 0xcb, 0],
        );
        dev.dispatch(Request::set_attribute(5, 5, 5, &[0x09, 4]), &mut [])
            .unwrap();
        for instance in 2..=5 {
            dev.dispatch(
                Request::set_attribute(5, instance, 9, &[100, 0]),
                &mut [0; 2],
            )
            .unwrap();
        }
        dev.on_time(12_000);
        dev.on_time(12_000);
        let log = &dev.dictionary().0;
        assert_eq!(log.len(), 9);
        // The relative order among timers at the same instant is unspecified.
        for instance in 1..=5 {
            let action = if instance == 1 {
                Action::AutoDelete
            } else {
                Action::TimedOut
            };
            assert!(log[..5].contains(&Event::Timeout(instance, action)));
        }
        assert!(log[5..].iter().all(|event| *event == Event::Closed));
    }
}
