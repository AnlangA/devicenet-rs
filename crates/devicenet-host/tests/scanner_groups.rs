//! Integration tests for [`Scanner`] dynamic UCMM group fallback and source-ID pool allocation.

use devicenet_core::{CanFrame, MacId, Node, TxCompletion, TxOutcome};
use devicenet_host::io::{AckPolicy, IoChannelConfig, IoKind, IoStatus, TriggerDirection};
use devicenet_host::scanner::{PeerConfig, PeerStatus, Scanner};
use devicenet_host::{ClientError, LinkState};

fn mac(value: u8) -> MacId {
    MacId::new(value).expect("valid test MAC ID")
}

fn next(node: &mut impl Node) -> CanFrame {
    let pending = node.pending_tx().expect("expected pending TX frame");
    let (token, frame) = (pending.token, *pending.frame);
    assert_eq!(
        node.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied,
        "fresh TX token must apply"
    );
    frame
}

type TestScanner = Scanner<1, 1, 16, 8>;

fn begin_ucmm(cfg: IoChannelConfig) -> TestScanner {
    let mut scanner = TestScanner::new(mac(1));
    scanner
        .add(mac(2), PeerConfig::default())
        .expect("one peer");
    scanner.configure_io(cfg).expect("one channel");
    scanner
        .set_link_state(LinkState::Online)
        .expect("manual admission");
    assert_eq!(next(&mut scanner).id().raw(), 0x781, "expected UCMM Open");
    scanner
        .on_frame(&CanFrame::from_raw(0x742, &[1, 0xcb, 0, 4, 6, 0]).expect("valid Open reply"))
        .expect("Open reply accepted");
    scanner
}

fn control_reply(scanner: &mut TestScanner, service: u8, response: &[u8]) -> CanFrame {
    let request = next(scanner);
    let &[header, code, ..] = request.data() else {
        panic!("missing explicit service header");
    };
    assert_eq!(code, service, "expected control request");
    let mut data = vec![1 | (header & 0x40), service | 0x80];
    data.extend_from_slice(response);
    scanner
        .on_frame(&CanFrame::from_raw(0x702, &data).expect("valid response CAN frame"))
        .expect("unblocked response path");
    request
}

fn cyclic_config() -> IoChannelConfig {
    IoChannelConfig::cyclic(
        mac(2),
        AckPolicy::Unacknowledged,
        TriggerDirection::InputOnly,
        1,
        0,
        5,
    )
    .with_input_watchdog_ms(20)
}

#[test]
fn rounded_epr_respects_the_application_watchdog_before_attaching_io() {
    // Vol. 1 §3-4.5.9 and Vol. 3 §3-5.2. A server with coarse clock
    // resolution can legitimately round 5 ms up to 25 ms.
    for actual in [5u16, 10, 19, 20, 25, u16::MAX] {
        let mut scanner = begin_ucmm(cyclic_config());
        control_reply(&mut scanner, 0x4b, &[0xff]); // Format byte ignored on UCMM.
        control_reply(&mut scanner, 0x10, &1_010u16.to_le_bytes());
        let set = control_reply(&mut scanner, 0x10, &actual.to_le_bytes());
        assert_eq!(&set.data()[2..], &[5, 4, 9, 5, 0]);
        if actual >= 20 {
            assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Recovering));
            assert_eq!(scanner.io_status(mac(2), IoKind::Cyclic), None);
            assert_eq!(
                scanner.last_error(mac(2)),
                Some(ClientError::WatchdogConflict { epr_ms: actual })
            );
            assert_eq!(scanner.negotiated_epr_ms(mac(2), 4), None);
            assert_eq!(next(&mut scanner).data()[1], 0x4c);
            continue;
        }
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineUcmm));
        assert_eq!(
            scanner.io_status(mac(2), IoKind::Cyclic),
            Some(IoStatus::Active)
        );
        assert_eq!(scanner.negotiated_epr_ms(mac(2), 6), Some(1_010));
        assert_eq!(scanner.negotiated_epr_ms(mac(2), 4), Some(actual));
        assert_eq!(scanner.negotiated_epr_ms(mac(2), 2), None);
        assert_eq!(scanner.next_deadline(), Some(20));
        scanner.on_time(u64::from(actual));
        scanner
            .on_frame(&CanFrame::from_raw(0x342, &[7]).unwrap())
            .unwrap();
        assert_eq!(scanner.next_deadline(), Some(u64::from(actual) + 20));
        scanner.set_link_state(LinkState::Offline).unwrap();
        assert_eq!(scanner.negotiated_epr_ms(mac(2), 4), None);
    }
}

#[test]
fn configuration_checks_timer_responses_and_the_multicast_set_ack() {
    let cos = IoChannelConfig::change_of_state(
        mac(2),
        AckPolicy::Unacknowledged,
        TriggerDirection::InputOnly,
        1,
        0,
        10,
    )
    .with_inhibit_ms(5);
    for invalid in [&[][..], &[5], &[4, 0], &[5, 0, 0]] {
        let mut scanner = begin_ucmm(cos);
        control_reply(&mut scanner, 0x4b, &[0]);
        control_reply(&mut scanner, 0x10, &1_000u16.to_le_bytes());
        let set = control_reply(&mut scanner, 0x10, invalid);
        assert_eq!(&set.data()[2..], &[5, 4, 17, 5, 0]);
        assert_eq!(
            scanner.last_error(mac(2)),
            Some(ClientError::MalformedResponse)
        );
    }
    let mut scanner = begin_ucmm(cos);
    control_reply(&mut scanner, 0x4b, &[0]);
    control_reply(&mut scanner, 0x10, &1_000u16.to_le_bytes());
    control_reply(&mut scanner, 0x10, &[12, 0]); // Rounded PIT.
    control_reply(&mut scanner, 0x10, &[10, 0]); // Smaller than actual PIT.
    assert_eq!(
        scanner.last_error(mac(2)),
        Some(ClientError::MalformedResponse)
    );

    let mut scanner = begin_ucmm(IoChannelConfig::multicast_poll(
        mac(2),
        mac(2),
        2,
        2,
        50,
        50,
    ));
    control_reply(&mut scanner, 0x4b, &[0]);
    control_reply(&mut scanner, 0x10, &1_000u16.to_le_bytes());
    let set = control_reply(&mut scanner, 0x10, &[0, 0]);
    assert_eq!(&set.data()[2..5], &[5, 5, 5]);
    assert_eq!(
        scanner.last_error(mac(2)),
        Some(ClientError::MalformedResponse)
    );
}

#[test]
fn invalid_allocate_and_release_success_lengths_never_advance_to_configuration() {
    for payload in [&[][..], &[0, 0]] {
        let mut scanner = begin_ucmm(cyclic_config());
        control_reply(&mut scanner, 0x4b, payload);
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Recovering));
        assert_eq!(
            scanner.last_error(mac(2)),
            Some(ClientError::MalformedResponse)
        );
        assert_eq!(
            next(&mut scanner).id().raw(),
            0x781,
            "close instead of configuring"
        );
    }
    let mut scanner = begin_ucmm(cyclic_config());
    let alloc = next(&mut scanner);
    let xid = 1 | (alloc.data()[0] & 0x40);
    // Force reconciliation of an existing allocation. Release success
    // has no data (Vol. 3 §3-5.3.4), so no new allocation should follow.
    scanner
        .on_frame(&CanFrame::from_raw(0x702, &[xid, 0x94, 0x0b, 2]).unwrap())
        .unwrap();
    control_reply(&mut scanner, 0x4c, &[0]);
    assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Recovering));
    assert_eq!(
        scanner.last_error(mac(2)),
        Some(ClientError::MalformedResponse)
    );
}

#[test]
fn vendor_id_heartbeat_requires_a_uint_on_both_routes() {
    for dynamic in [true, false] {
        let mut scanner = TestScanner::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();
        let open = next(&mut scanner);
        let (rx, start) = if dynamic {
            scanner
                .on_frame(&CanFrame::from_raw(0x742, &[1, 0xcb, 0, 4, 6, 0]).unwrap())
                .unwrap();
            (0x702, 0)
        } else {
            scanner.on_time(1_000);
            assert_eq!(next(&mut scanner), open);
            scanner.on_time(2_000);
            assert_eq!(next(&mut scanner).id().raw(), 0x416);
            scanner
                .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
                .unwrap();
            (0x413, 2_000)
        };
        let request = next(&mut scanner);
        let hdr = 1 | (request.data()[0] & 0x40);
        scanner
            .on_frame(&CanFrame::from_raw(rx, &[hdr, 0x90, 0xe8, 3]).unwrap())
            .unwrap();
        scanner.on_time(start + 1_000);
        let heartbeat = next(&mut scanner);
        assert_eq!(&heartbeat.data()[1..], &[0x0e, 1, 1, 1]);
        let hdr = 1 | (heartbeat.data()[0] & 0x40);
        scanner
            .on_frame(&CanFrame::from_raw(rx, &[hdr, 0x8e, 1]).unwrap())
            .unwrap();
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Recovering));
        assert_eq!(
            scanner.last_error(mac(2)),
            Some(ClientError::MalformedResponse)
        );
    }
}

#[test]
fn wide_configuration_fragments_on_both_dynamic_and_predefined_connections() {
    // Vol. 3 §§2-7.3, 2-9.3 and 3-5.2. A 16/16 Set EPR requires
    // 8 body bytes even with the minimum application buffer.
    for dynamic in [true, false] {
        let mut scanner = Scanner::<1, 0, 7, 0>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();
        let open = next(&mut scanner);
        let (id, rx, header, instance, expected) = if dynamic {
            scanner
                .on_frame(&CanFrame::from_raw(0x742, &[1, 0xcb, 2, 4, 6, 0]).unwrap())
                .unwrap();
            (0x601, 0x702, 0xc2, 6, PeerStatus::OnlineUcmm)
        } else {
            scanner.on_time(1_000);
            assert_eq!(next(&mut scanner), open);
            scanner.on_time(2_000);
            assert_eq!(next(&mut scanner).id().raw(), 0x416);
            scanner
                .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 2]).unwrap())
                .unwrap();
            (0x414, 0x413, 0xc1, 1, PeerStatus::OnlineGroup2)
        };
        assert_eq!(
            next(&mut scanner),
            CanFrame::from_raw(id, &[header, 0, 0x10, 5, 0, instance, 0, 9]).unwrap()
        );
        scanner
            .on_frame(&CanFrame::from_raw(rx, &[0xc1, 0xc0, 0]).unwrap())
            .unwrap();
        assert_eq!(
            next(&mut scanner),
            CanFrame::from_raw(id, &[header, 0x81, 0xe8, 3]).unwrap()
        );
        scanner
            .on_frame(&CanFrame::from_raw(rx, &[0xc1, 0xc1, 0]).unwrap())
            .unwrap();
        scanner
            .on_frame(&CanFrame::from_raw(rx, &[0x41, 0x90, 0xe8, 3]).unwrap())
            .unwrap();
        assert_eq!(scanner.status(mac(2)), Some(expected));
        assert_eq!(scanner.peek_response_len(mac(2)), None);
        assert_eq!(scanner.take_response(mac(2), &mut []), Ok(None));
    }
}

#[test]
fn missing_actual_epr_prevents_configuration_from_succeeding() {
    let mut scanner = Scanner::<1, 0, 16, 0>::new(mac(1));
    scanner.add(mac(2), PeerConfig::default()).unwrap();
    scanner.set_link_state(LinkState::Online).unwrap();
    next(&mut scanner);
    scanner
        .on_frame(&CanFrame::from_raw(0x742, &[1, 0xcb, 0, 4, 6, 0]).unwrap())
        .unwrap();
    assert_eq!(next(&mut scanner).data()[1], 0x10);
    scanner
        .on_frame(&CanFrame::from_raw(0x702, &[0x41, 0x90]).unwrap())
        .unwrap();
    assert_eq!(
        scanner.last_error(mac(2)),
        Some(ClientError::MalformedResponse)
    );
    assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Recovering));
    assert_eq!(next(&mut scanner).data()[1], 0x4c);
}

#[test]
fn discover_uses_distinct_group_one_sources_when_group_three_pool_is_reserved() {
    // Vol. 3 Ed. 1.16 §3-3. Group 3 source 4 is reserved for the scanner's local server.
    let mut scanner = Scanner::<13, 0, 16, 0>::new(mac(1));
    for peer in 2..15 {
        scanner.add(mac(peer), PeerConfig::default()).unwrap();
    }
    scanner.set_link_state(LinkState::Online).unwrap();
    let mut selected = [0u8; 13];
    for _ in 0..13 {
        let frame = next(&mut scanner);
        assert_eq!(frame.id().raw(), 0x781);
        selected[usize::from(frame.data()[0] - 2)] = frame.data()[3];
    }
    assert_eq!(
        selected,
        [0x30, 0x31, 0x32, 0x33, 0, 1, 2, 3, 4, 5, 6, 7, 0x10]
    );
}

#[test]
fn known_ucmm_target_is_never_allocated_as_group2_only_when_an_alternate_open_times_out() {
    // §2-7.2.7 status 02/01 rejects only the Group Select. Try a supported
    // alternative; silence after this response cannot qualify a Group 2 Only node.
    let mut scanner = Scanner::<1, 0, 16, 0>::new(mac(1));
    scanner.add(mac(2), PeerConfig::default()).unwrap();
    scanner.set_link_state(LinkState::Online).unwrap();
    assert_eq!(next(&mut scanner).data()[3], 0x30);
    scanner
        .on_frame(&CanFrame::from_raw(0x742, &[1, 0x94, 2, 1]).unwrap())
        .unwrap();
    let first = next(&mut scanner);
    assert_eq!(first.data()[3], 0);
    scanner.on_time(1_000);
    assert_eq!(next(&mut scanner), first);
    scanner.on_time(2_000);
    assert!(
        scanner.pending_tx().is_none(),
        "known UCMM peer must not trigger Group 2 Only allocation on timeout"
    );
    assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Recovering));
}
