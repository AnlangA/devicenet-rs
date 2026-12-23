//! Public routing and lifecycle checks for all six-bit `DeviceNet` addresses.

use devicenet_core::protocol::can_id::{Group1Message, Group2Message};
use devicenet_core::{CanFrame, MacId, Node, TxCompletion, TxOutcome};
use devicenet_host::io::{
    AckPolicy, AckSizes, IoChannelConfig, IoError, IoKind, IoScanner, IoStatus, TriggerDirection,
};
use devicenet_host::scanner::{PeerConfig, PeerStatus, Scanner, ScannerError};
use std::collections::VecDeque;

fn mac(raw: u8) -> MacId {
    MacId::new(raw).expect("six-bit MAC ID")
}

#[test]
fn sparse_peers_and_staged_channels_follow_registration_across_slot_reuse() {
    let local = mac(31);
    let mut scanner = Scanner::<5, 5, 8, 1, 1>::new(local);
    let mut registered = VecDeque::new();
    // A coprime stride visits each MAC twice while reusing only five slots.
    for raw in (0u8..128).map(|step| step.wrapping_mul(17) & 63) {
        let peer = mac(raw);
        if peer == local {
            assert_eq!(
                scanner.add(peer, PeerConfig::default()),
                Err(ScannerError::Invalid)
            );
            continue;
        }
        if registered.len() == 5 {
            assert_eq!(
                scanner.add(peer, PeerConfig::default()),
                Err(ScannerError::Full)
            );
            assert_eq!(scanner.status(peer), None);
            let retired = registered.pop_front().unwrap();
            scanner.remove(retired).unwrap();
            assert_eq!(scanner.remove(retired), Err(ScannerError::Unknown));
            assert_eq!(
                scanner.write_output(retired, IoKind::Poll, &[1]),
                Err(ScannerError::Io(IoError::Unknown))
            );
        }
        scanner.add(peer, PeerConfig::default()).unwrap();
        registered.push_back(peer);
        assert_eq!(
            scanner.add(peer, PeerConfig::default()),
            Err(ScannerError::Duplicate)
        );
        let poll = IoChannelConfig::poll(peer, 1, 1, 100, 20);
        scanner.configure_io(poll).unwrap();
        assert_eq!(scanner.configure_io(poll), Err(ScannerError::Duplicate));
        assert_eq!(scanner.len(), registered.len());
        for candidate in (0..=63).map(mac) {
            let expected = registered
                .contains(&candidate)
                .then_some(PeerStatus::Offline);
            assert_eq!(scanner.status(candidate), expected, "MAC {candidate}");
        }
        for &active in &registered {
            scanner
                .write_output(active, IoKind::Poll, &[active.get()])
                .unwrap();
            assert_eq!(scanner.io_status(active, IoKind::Poll), None);
        }
    }
    for peer in registered {
        scanner.remove(peer).unwrap();
    }
    assert!(scanner.is_empty());
    scanner.set_offline_address(MacId::MAX).unwrap();
    scanner.add(local, PeerConfig::default()).unwrap();
    assert_eq!(scanner.status(local), Some(PeerStatus::Offline));
}

#[test]
fn every_remote_can_route_all_four_group_one_responses() {
    let local = mac(11);
    let remotes = (0..=63).map(mac).filter(|&peer| peer != local);
    // Each of the 63 remotes can simultaneously use one channel per Group 1 ID.
    let mut io = IoScanner::<{ 63 * 4 }, 8>::new(local);
    for peer in remotes.clone() {
        let event = if peer.get() % 2 == 0 {
            IoChannelConfig::cyclic
        } else {
            IoChannelConfig::change_of_state
        };
        for cfg in [
            IoChannelConfig::poll(peer, 2, 1, 100, 20),
            IoChannelConfig::multicast_poll(peer, local, 2, 1, 100, 20),
            IoChannelConfig::bit_strobe(peer, 2, 100, 20),
            event(
                peer,
                AckPolicy::Unacknowledged,
                TriggerDirection::InputOnly,
                2,
                0,
                100,
            ),
        ] {
            io.attach_established(cfg).unwrap();
        }
    }
    assert_eq!(io.len(), 63 * 4);
    io.on_time(0);
    // 63 directed Poll commands and one shared command for each other producer.
    for _ in 0..(63 + 2) {
        let token = io.pending_tx().unwrap().token;
        assert_eq!(
            io.complete_tx(token, TxOutcome::Sent),
            TxCompletion::Applied
        );
    }
    assert!(io.pending_tx().is_none());
    // Deliver all frames before checking any image, so aliases cannot pass.
    for peer in remotes.clone() {
        for message in [
            Group1Message::Poll,
            Group1Message::BitStrobe,
            Group1Message::MulticastPoll,
            Group1Message::CosCyclic,
        ] {
            let data = [peer.get(), message.as_u8()];
            io.on_frame(&CanFrame::new(message.can_id(peer), &data).unwrap())
                .unwrap();
        }
    }
    for peer in remotes.clone() {
        let (event, absent) = if peer.get() % 2 == 0 {
            (IoKind::Cyclic, IoKind::ChangeOfState)
        } else {
            (IoKind::ChangeOfState, IoKind::Cyclic)
        };
        assert_eq!(io.status(peer, absent), None);
        for (kind, id) in [
            (IoKind::Poll, 15),
            (IoKind::BitStrobe, 14),
            (IoKind::MulticastPoll, 12),
            (event, 13),
        ] {
            assert_eq!(
                io.input(peer, kind),
                Some(&[peer.get(), id][..]),
                "MAC {peer} {kind:?}"
            );
        }
    }
    io.suspend_remote(MacId::MAX);
    assert_eq!(io.status(MacId::MIN, IoKind::Poll), Some(IoStatus::Active));
    for kind in [
        IoKind::Poll,
        IoKind::BitStrobe,
        IoKind::MulticastPoll,
        IoKind::ChangeOfState,
    ] {
        assert_eq!(io.status(MacId::MAX, kind), Some(IoStatus::Suspended));
        io.resume_established(MacId::MAX, kind).unwrap();
        assert_eq!(io.status(MacId::MAX, kind), Some(IoStatus::Active));
        assert_eq!(io.input(MacId::MAX, kind), None);
    }
    io.link_lost();
    assert!(io.is_empty());
    for peer in remotes {
        io.attach_established(IoChannelConfig::poll(peer, 2, 1, 100, 20))
            .unwrap();
        assert_eq!(io.input(peer, IoKind::Poll), None);
        assert_eq!(io.status(peer, IoKind::Cyclic), None);
        assert_eq!(io.status(peer, IoKind::ChangeOfState), None);
    }
}

#[test]
fn poll_identifier_changes_from_ack_to_data_only_after_successful_detach() {
    let peer = MacId::MAX;
    let mut io = IoScanner::<1, 8, 1>::new(MacId::MIN);
    let poll = IoChannelConfig::poll(peer, 1, 1, 100, 20);
    let cyclic = IoChannelConfig::cyclic(
        peer,
        AckPolicy::Acknowledged { retries: 1 },
        TriggerDirection::Bidirectional,
        1,
        1,
        100,
    )
    .with_reply_timeout_ms(20);
    io.attach_established(cyclic).unwrap();
    io.configure_ack_sizes(
        peer,
        IoKind::Cyclic,
        AckSizes {
            produced: 0,
            consumed: 1,
        },
    )
    .unwrap();
    assert_eq!(io.attach_established(poll), Err(IoError::Conflict));
    assert_eq!(
        io.attach_established(IoChannelConfig::poll(mac(2), 1, 1, 100, 20)),
        Err(IoError::Full)
    );
    assert_eq!(io.status(mac(2), IoKind::Poll), None);
    io.on_time(0);
    let token = io.pending_tx().unwrap().token;
    assert_eq!(io.detach(peer, IoKind::Cyclic), Err(IoError::Busy));
    assert_eq!(
        io.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied
    );
    let reply = Group1Message::Poll.can_id(peer);
    io.on_frame(&CanFrame::new(reply, &[3]).unwrap()).unwrap();
    assert_eq!(io.ack_input(peer, IoKind::Cyclic), Some(&[3][..]));
    io.detach(peer, IoKind::Cyclic).unwrap();
    io.attach_established(poll).unwrap();
    io.write_output(peer, IoKind::Poll, &[4]).unwrap();
    io.on_time(1);
    assert_eq!(
        io.pending_tx().unwrap().frame.id(),
        Group2Message::IoCommand.can_id(peer)
    );
    io.tx_result(TxOutcome::Sent);
    io.on_frame(&CanFrame::new(reply, &[5]).unwrap()).unwrap();
    assert_eq!(io.input(peer, IoKind::Poll), Some(&[5][..]));
    assert_eq!(io.ack_input(peer, IoKind::Cyclic), None);
    assert_eq!(io.detach(peer, IoKind::Cyclic), Err(IoError::Unknown));
    assert_eq!(io.status(peer, IoKind::Poll), Some(IoStatus::Active));
}

#[test]
fn multicast_anchor_conflicts_leave_staged_references_intact() {
    let mut scanner = Scanner::<2, 2, 8, 1, 1>::new(mac(17));
    for peer in [MacId::MAX, MacId::MIN] {
        scanner.add(peer, PeerConfig::default()).unwrap();
        scanner
            .configure_io(IoChannelConfig::multicast_poll(
                peer,
                MacId::MAX,
                1,
                1,
                100,
                20,
            ))
            .unwrap();
    }
    assert_eq!(
        scanner.remove(MacId::MAX),
        Err(ScannerError::Io(IoError::Conflict))
    );
    scanner
        .write_output(MacId::MAX, IoKind::MulticastPoll, &[42])
        .unwrap();
    scanner.remove(MacId::MIN).unwrap();
    scanner.remove(MacId::MAX).unwrap();
    assert!(scanner.is_empty());
}

#[test]
fn zero_capacity_has_no_addressable_slot() {
    let mut scanner = Scanner::<0, 0, 8, 1, 1>::new(MacId::MIN);
    let mut io = IoScanner::<0, 1>::new(MacId::MIN);
    let remote = MacId::MAX;
    assert_eq!(
        scanner.add(remote, PeerConfig::default()),
        Err(ScannerError::Full)
    );
    assert_eq!(scanner.status(remote), None);
    assert_eq!(
        io.attach_established(IoChannelConfig::poll(remote, 1, 1, 100, 20)),
        Err(IoError::Full)
    );
    assert_eq!(io.detach(remote, IoKind::Poll), Err(IoError::Unknown));
    io.on_frame(&CanFrame::new(Group1Message::Poll.can_id(remote), &[1]).unwrap())
        .unwrap();
    assert!(io.is_empty());
}

#[test]
fn ping_slots_keep_probe_order_and_xid_history_across_reuse() {
    use devicenet_host::{HostPing, LinkState, ScanError, ScanState};
    let mut host = HostPing::<2>::new(mac(31));
    host.add(mac(63)).unwrap();
    host.add(mac(0)).unwrap();
    assert_eq!(host.add(mac(1)), Err(ScanError::Full));
    host.set_link_state(LinkState::Online);
    assert_eq!(host.remove(mac(63)), Err(ScanError::ProbeInProgress));
    assert_eq!(host.pending_frame().unwrap().data()[0], 63);
    host.tx_result(TxOutcome::Sent);
    host.on_frame(&CanFrame::from_raw(0x77F, &[31, 0x94, 0x20, 1]).unwrap())
        .unwrap();
    assert_eq!(host.status(mac(63)), Some(ScanState::UcmmResponded));
    assert_eq!(host.status(mac(0)), Some(ScanState::Sending));
    host.remove(mac(63)).unwrap();
    host.add(mac(1)).unwrap();
    assert_eq!(host.status(mac(63)), None);
    assert_eq!(host.rescan(mac(63)), Err(ScanError::Unknown));
    assert_eq!(host.status(mac(1)), Some(ScanState::Queued));
    host.remove(mac(1)).unwrap();
    host.add(mac(63)).unwrap();
    assert_eq!(host.pending_frame().unwrap().data()[0], 0);
    host.tx_result(TxOutcome::Sent);
    host.on_frame(&CanFrame::from_raw(0x740, &[31, 0x94, 0x20, 1]).unwrap())
        .unwrap();
    assert_eq!(host.pending_frame().unwrap().data()[0], 63 | 0x40);
    assert_eq!(host.status(mac(0)), Some(ScanState::UcmmResponded));
}

#[test]
fn a_changed_cos_output_wakes_an_idle_scheduler_without_a_timer_tick() {
    let peer = mac(0);
    let mut io = IoScanner::<2, 8>::new(mac(63));
    let cfg = IoChannelConfig::change_of_state(
        peer,
        AckPolicy::Unacknowledged,
        TriggerDirection::Bidirectional,
        1,
        1,
        0,
    );
    io.attach_established(cfg).unwrap();
    io.on_time(0);
    io.tx_result(TxOutcome::Sent);
    let other = CanFrame::new(Group1Message::Poll.can_id(mac(9)), &[1]).unwrap();
    io.on_frame(&other).unwrap();
    assert!(io.pending_frame().is_none());
    io.write_output(peer, IoKind::ChangeOfState, &[42]).unwrap();
    io.on_frame(&other).unwrap();
    let pending = *io.pending_frame().unwrap();
    assert_eq!(pending.data(), &[42]);
    io.write_output(peer, IoKind::ChangeOfState, &[43]).unwrap();
    io.on_frame(&other).unwrap();
    assert_eq!(io.pending_frame(), Some(&pending));
    io.tx_result(TxOutcome::Sent);
    assert_eq!(io.pending_frame().unwrap().data(), &[43]);
    io.tx_result(TxOutcome::Sent);
    io.write_output(peer, IoKind::ChangeOfState, &[43]).unwrap();
    io.on_frame(&other).unwrap();
    assert!(io.pending_frame().is_none());
}
