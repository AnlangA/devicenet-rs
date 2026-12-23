//! Integration tests for [`devicenet_core::UcmmResponder`] and [`devicenet_core::UcmmBodyFormats`].

use devicenet_core::{
    CanFrame, CanId, CipError, ConnectedRoute, ExplicitError, ExplicitRoute, MacId,
    MessageBodyFormat, Request, UCMM_INSTANCE, UcmmBodyFormats, UcmmResponder,
};

#[test]
fn scanner_reserves_producer_four_and_protects_it_during_the_watchdog_reuse_delay() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-7.2.1, 2-7.2.7, 3-3. Local scanner policy
    // dedicates G3 ID 4 to its target role and the other IDs to client/proxy traffic.
    let mut server = UcmmResponder::for_scanner();
    let local = MacId::new(7).unwrap();
    let peer3 = MacId::new(3).unwrap();
    let peer4 = MacId::new(4).unwrap();
    let mut reply = [0; 4];
    assert_eq!(server.body_format(), None);
    assert_eq!(server.body_formats(), UcmmBodyFormats::EIGHT_EIGHT);
    server.set_body_formats(UcmmBodyFormats::ALL).unwrap();
    assert_eq!(server.body_formats(), UcmmBodyFormats::ALL);
    for (selection, error) in [(0x00, (2, 1)), (0x10, (2, 1)), (0xf0, (0x20, 1))] {
        assert_eq!(
            server
                .management(peer3, 0x4b, &[2, selection], &mut reply, 100)
                .map_err(ExplicitError::codes),
            Err(error)
        );
    }
    assert_eq!(
        server.management(peer3, 0x4b, &[2, 0x32], &mut reply, 100),
        Ok(4)
    );
    let [inst_lo, inst_hi] = UCMM_INSTANCE.to_le_bytes();
    assert_eq!(reply, [2, 4, inst_lo, inst_hi]);
    assert_eq!(
        server.body_format(),
        Some(MessageBodyFormat::SixteenSixteen)
    );
    let frame = CanFrame::from_raw(0x683, &[0x47, 0x0e]).unwrap();
    assert_eq!(
        server.connected_route(local, &frame, 0x47),
        Some(ConnectedRoute {
            route: ExplicitRoute::new(CanId::new(0x707).unwrap(), 0x43),
            format: MessageBodyFormat::SixteenSixteen,
        })
    );
    assert_eq!(server.connected_route(local, &frame, 0x46), None);
    // Vol. 3 §2-7.1.1. A cached header from a previous frame cannot validate
    // a missing header, a different destination or a different XID.
    for bytes in [&[][..], &[0x46, 0x0e], &[0x07, 0x0e]] {
        let other = CanFrame::new(frame.id(), bytes).unwrap();
        assert_eq!(server.connected_route(local, &other, 0x47), None);
    }
    assert_eq!(
        server.set_body_formats(UcmmBodyFormats::EIGHT_EIGHT),
        Err(CipError::ObjectStateConflict)
    );
    server.close(200);
    assert_eq!(server.body_format(), None);
    assert_eq!(
        server
            .management(peer4, 0x4b, &[0, 0x31], &mut reply, 10_199)
            .map_err(ExplicitError::codes),
        Err((2, 3))
    );
    assert_eq!(
        server.management(peer4, 0x4b, &[0, 0x31], &mut reply, 10_200),
        Ok(4)
    );
    assert_eq!(reply[1], 4);
}

#[test]
fn node_ping_returns_20_01_without_mutating_an_existing_connection() {
    // Vol. 3 Table 2-7.5 note 2. Selector F is a ping, even with an
    // unsupported format, an occupied slot and no success reply buffer.
    let peer = MacId::MIN;
    let mut server = UcmmResponder::new();
    server
        .management(peer, 0x4b, &[0, 0x30], &mut [0; 4], 0)
        .unwrap();
    let deadline = server.next_deadline();
    for first in [0, 4, 5, 0xff] {
        assert_eq!(
            server
                .management(peer, 0x4b, &[first, 0xff], &mut [], 5_000)
                .map_err(ExplicitError::codes),
            Err((0x20, 0x01))
        );
        assert_eq!(server.body_format(), Some(MessageBodyFormat::EightEight));
        assert_eq!(server.next_deadline(), deadline);
    }
}

#[test]
fn writes_from_another_port_do_not_wake_or_delete_a_deferred_connection() {
    use devicenet_core::ChildConnections;
    use devicenet_core::protocol::{ConnectionState, attr::connection, class_id, service};

    // Vol. 1 Tables 3-4.25 and 3-4.28. A Set on another port changes the
    // attributes. Only traffic on this connection can resume its watchdog.
    let mut server = UcmmResponder::new();
    let mut out = [0; 4];
    let local = MacId::MAX;
    server
        .management_for(
            local,
            MacId::MIN,
            service::UCMM_OPEN,
            &[0, 0x30],
            &mut out,
            0,
        )
        .unwrap();
    let set = |server: &mut UcmmResponder, attr, value: &[u8], now| {
        let req = Request::set_attribute(class_id::CONNECTION, UCMM_INSTANCE, attr, value);
        server.object(local, 64, req, &mut [0; 2], now)
    };
    assert_eq!(
        set(&mut server, connection::WATCHDOG_TIMEOUT_ACTION, &[3], 1),
        Ok(0)
    );
    server.on_time_with_children(10_000, ChildConnections::Established);
    assert_eq!(server.state(), Some(ConnectionState::DeferredDelete));
    assert_eq!(
        set(
            &mut server,
            connection::EXPECTED_PACKET_RATE,
            &[25, 0],
            10_010
        ),
        Ok(2)
    );
    assert_eq!(server.state(), Some(ConnectionState::DeferredDelete));
    assert_eq!(server.next_deadline(), None);
    assert_eq!(
        set(
            &mut server,
            connection::WATCHDOG_TIMEOUT_ACTION,
            &[1],
            10_020
        ),
        Ok(0)
    );
    server.on_time_with_children(10_500, ChildConnections::Established);
    assert_eq!(server.state(), Some(ConnectionState::DeferredDelete));

    server.touch(10_600);
    assert_eq!(server.next_deadline(), Some(10_700));
    assert_eq!(server.state(), Some(ConnectionState::Established));
    server.on_time_with_children(10_700, ChildConnections::Established);
    assert!(!server.is_open(), "the next timeout must use Auto Delete");
}

#[test]
fn verifies_public_inputs_before_allocating_or_committing_an_object_write() {
    // DeviceNet Vol. 3 Ed. 1.16 §2-7.2.1; CIP Vol. 1 Ed. 3.37 §3-4.
    let mut server = UcmmResponder::new();
    let peer = MacId::new(1).unwrap();
    let mut reply = [0xee; 4];
    assert_eq!(MacId::new(64), None);
    assert_eq!(
        server
            .management(peer, 0x4b, &[0, 0x30], &mut reply[..3], 0)
            .map_err(ExplicitError::codes),
        Err((0x11, 0xff))
    );
    assert_eq!(reply, [0xee; 4]);
    assert!(!server.is_open());
    server
        .management(peer, 0x4b, &[0, 0x30], &mut reply, 0)
        .unwrap();
    let deadline = server.next_deadline();
    let req = Request::set_attribute(5, UCMM_INSTANCE, 9, &[25, 0]);
    assert_eq!(
        server.object(MacId::new(3).unwrap(), 64, req, &mut [0], 10),
        Err(CipError::ReplyDataTooLarge)
    );
    assert_eq!(server.next_deadline(), deadline);
    assert_eq!(
        server.object(MacId::new(3).unwrap(), 64, req, &mut reply, 10),
        Ok(2)
    );
    assert_eq!(server.next_deadline(), Some(110));
}

#[test]
fn group_cooldowns_are_tracked_independently_across_groups_1_2_and_3() {
    // DeviceNet Vol. 3 Ed. 1.16 §2-2, §3-3: Groups 1, 2, and 3 occupy disjoint CAN ID spaces.
    let mut server = UcmmResponder::new();
    let peer = MacId::new(2).unwrap();
    let mut reply = [0u8; 4];

    // Open and close Group 2 dynamic connection -> starts Group 2 cooldown until 10_050.
    assert_eq!(
        server.management(peer, 0x4b, &[0, 0x10], &mut reply, 50),
        Ok(4)
    );
    assert_eq!(reply[1], 0x10); // client_id=1 (high nibble), server_id=0 (low nibble)
    assert!(server.dynamic_group2_in_use());
    server.close(50);

    // Group 2 cannot be reopened before cooldown expires.
    assert_eq!(
        server
            .management(peer, 0x4b, &[0, 0x10], &mut reply, 10_049)
            .map_err(ExplicitError::codes),
        Err((0x02, 0x03))
    );

    // Group 3 is unaffected by Group 2 cooldown and starts cleanly at server_id 0.
    assert_eq!(
        server.management(peer, 0x4b, &[0, 0x30], &mut reply, 100),
        Ok(4)
    );
    assert_eq!(reply[1], 0);
    server.close(100);

    // Group 1 is unaffected by Group 2 and Group 3 cooldowns and starts cleanly at server_id 0.
    assert_eq!(
        server.management(peer, 0x4b, &[0, 0x00], &mut reply, 150),
        Ok(4)
    );
    assert_eq!(reply[1], 0);
    server.close(150);

    // Opening Group 3 again during its cooldown picks server_id 1 (since 0 is cooling down).
    assert_eq!(
        server.management(peer, 0x4b, &[0, 0x30], &mut reply, 200),
        Ok(4)
    );
    assert_eq!(reply[1], 1);
    server.close(200);

    // Once Group 2's cooldown elapses at 10_050, Group 2 reopens even while Group 3 ID 1 cools.
    assert_eq!(
        server.management(peer, 0x4b, &[0, 0x10], &mut reply, 10_050),
        Ok(4)
    );
    assert_eq!(reply[1], 0x10);
}

#[test]
fn ucmm_body_formats_newtype_enforces_non_empty_valid_bitset() {
    assert_eq!(UcmmBodyFormats::default(), UcmmBodyFormats::EIGHT_EIGHT);
    assert_eq!(UcmmBodyFormats::from_bits(0), None);
    assert_eq!(UcmmBodyFormats::from_bits(0x10), None);
    assert_eq!(UcmmBodyFormats::from_bits(0xFF), None);

    let set = UcmmBodyFormats::single(MessageBodyFormat::SixteenSixteen)
        .with(MessageBodyFormat::EightSixteen);
    assert_eq!(set.bits(), 0x06);
    assert_eq!(u8::from(set), 0x06);
    assert_eq!(UcmmBodyFormats::from_bits(0x06), Some(set));
    assert!(!set.contains(MessageBodyFormat::EightEight));
    assert!(set.contains(MessageBodyFormat::EightSixteen));
    assert!(set.contains(MessageBodyFormat::SixteenSixteen));
    assert_eq!(set.lowest(), MessageBodyFormat::EightSixteen);
    assert_eq!(format!("{set}"), "8/16, 16/16");
    assert_eq!(
        format!("{}", UcmmBodyFormats::ALL),
        "8/8, 8/16, 16/16, 16/8"
    );

    let reduced = set.without(MessageBodyFormat::EightSixteen).unwrap();
    assert_eq!(reduced, UcmmBodyFormats::SIXTEEN_SIXTEEN);
    assert_eq!(reduced.lowest(), MessageBodyFormat::SixteenSixteen);
    assert_eq!(reduced.without(MessageBodyFormat::SixteenSixteen), None);

    // Responder selects lowest supported format when requested format isn't supported.
    let mut server = UcmmResponder::with_body_formats(reduced);
    let mut reply = [0u8; 4];
    server
        .management(MacId::new(5).unwrap(), 0x4b, &[0, 0x30], &mut reply, 0)
        .unwrap();
    assert_eq!(reply[0], MessageBodyFormat::SixteenSixteen.as_u8());
    assert_eq!(
        server.body_format(),
        Some(MessageBodyFormat::SixteenSixteen)
    );
}

#[test]
fn deferred_delete_honors_child_io_lifetime_and_rejects_self_peer() {
    use devicenet_core::ChildConnections;
    use devicenet_core::protocol::ConnectionState;

    let mut server = UcmmResponder::new();
    let local = MacId::new(7).unwrap();
    let peer = MacId::new(1).unwrap();
    let mut reply = [0u8; 4];

    // Vol. 3 §2-7.2.1: peer == local must be rejected on management_for.
    assert_eq!(
        server.management_for(local, local, 0x4b, &[0, 0x30], &mut reply, 0),
        Err(ExplicitError::from(CipError::InvalidParameter))
    );
    assert!(!server.is_open());

    server
        .management_for(local, peer, 0x4b, &[0, 0x30], &mut reply, 0)
        .unwrap();
    assert_eq!(server.state(), Some(ConnectionState::Established));

    // Closing self-peer via management_for is also rejected while connection stays open.
    let [inst_lo, inst_hi] = UCMM_INSTANCE.to_le_bytes();
    assert_eq!(
        server.management_for(local, local, 0x4c, &[inst_lo, inst_hi], &mut reply, 1),
        Err(ExplicitError::from(CipError::InvalidParameter))
    );
    assert!(server.is_open());

    // Set Watchdog_Timeout_Action = DeferredDelete (3) and EPR = 100 (400ms watchdog).
    assert_eq!(
        server.object(
            local,
            64,
            Request::set_attribute(5, UCMM_INSTANCE, 12, &[3]),
            &mut reply,
            10
        ),
        Ok(0)
    );
    assert_eq!(
        server.object(
            local,
            64,
            Request::set_attribute(5, UCMM_INSTANCE, 9, &100u16.to_le_bytes()),
            &mut reply,
            10
        ),
        Ok(2)
    );
    assert_eq!(server.next_deadline(), Some(410));

    // Expire at 410ms with established child I/O -> transitions to DeferredDelete (5).
    server.on_time_with_children(410, ChildConnections::Established);
    assert!(server.is_open());
    assert_eq!(server.state(), Some(ConnectionState::DeferredDelete));
    assert_eq!(server.next_deadline(), None);
    assert_eq!(
        server.object(
            local,
            64,
            Request::get_attribute(5, UCMM_INSTANCE, 1),
            &mut reply,
            420
        ),
        Ok(1)
    );
    assert_eq!(reply[0], ConnectionState::DeferredDelete.as_u8());

    // Valid Explicit traffic (touch) reopens DeferredDelete -> Established and restarts watchdog.
    server.touch(430);
    assert_eq!(server.state(), Some(ConnectionState::Established));
    assert_eq!(server.next_deadline(), Some(830));

    // Expire again with children, then close last child -> UCMM closes immediately.
    server.on_time_with_children(830, ChildConnections::Established);
    assert_eq!(server.state(), Some(ConnectionState::DeferredDelete));
    server.reconcile_children(900, ChildConnections::None);
    assert!(!server.is_open());
    assert_eq!(server.state(), None);

    // Without established children, DeferredDelete closes immediately on expiry.
    server
        .management_for(local, peer, 0x4b, &[0, 0x30], &mut reply, 2_000)
        .unwrap();
    assert_eq!(
        server.object(
            local,
            64,
            Request::set_attribute(5, UCMM_INSTANCE, 12, &[3]),
            &mut reply,
            2_000
        ),
        Ok(0)
    );
    server.on_time_with_children(12_000, ChildConnections::None);
    assert!(!server.is_open());
}
