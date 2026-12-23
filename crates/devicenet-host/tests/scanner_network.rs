//! Integration tests for [`Scanner`] built-in duplicate-MAC admission, Identity Reset, and fault recovery.

use devicenet_core::{
    CanFrame, Identity, MacId, NetworkState, Node, Request, TxCompletion, TxOutcome,
};
use devicenet_host::scanner::{PeerConfig, Scanner, ScannerError};
use devicenet_host::{LinkState, UcmmClient, UcmmOutcome};

#[test]
fn admission_has_priority_and_withdraws_stale_mailboxes_on_fault() {
    // Vol. 3 Ed. 1.16 §2-3 normal access and §3-16 controller filtering.
    let mut scanner = Scanner::<1, 0, 32, 1>::new(MacId::new(1).unwrap());
    scanner
        .add(MacId::new(2).unwrap(), PeerConfig::default())
        .unwrap();
    scanner.start_network(0x1234, 0x0102_0304);
    assert_eq!(
        scanner.set_link_state(LinkState::Online),
        Err(ScannerError::Busy)
    );
    assert_eq!(scanner.network_state(), Some(NetworkState::Checking));
    for now in [1_000, 2_000] {
        let pending = scanner.pending_tx().unwrap();
        let (token, frame) = (pending.token, *pending.frame);
        assert_eq!(frame.id().raw(), 0x40f);
        assert_eq!(frame.data(), [0, 0x34, 0x12, 4, 3, 2, 1]);
        assert_eq!(
            scanner.complete_tx(token, TxOutcome::Retry),
            TxCompletion::Applied
        );
        assert_eq!(scanner.next_deadline(), None);
        assert_eq!(
            scanner.complete_tx(token, TxOutcome::Sent),
            TxCompletion::Applied
        );
        assert_eq!(scanner.next_deadline(), Some(now));
        scanner.on_time(now);
    }
    assert_eq!(scanner.network_state(), Some(NetworkState::Online));
    let first = scanner.pending_tx().map(|p| (p.token, *p.frame)).unwrap();
    assert_eq!(first.1.id().raw(), 0x781);
    let duplicate = CanFrame::from_raw(0x40f, &[0, 0, 0, 2, 0, 0, 0]).unwrap();
    scanner.on_frame(&duplicate).unwrap();
    assert_eq!(scanner.pending_frame(), Some(&first.1));
    assert_eq!(
        scanner.complete_tx(first.0, TxOutcome::Sent),
        TxCompletion::Applied
    );
    let answer_pending = scanner.pending_tx().unwrap();
    let (ticket, answer) = (answer_pending.token, *answer_pending.frame);
    assert_eq!(answer.data(), [0x80, 0x34, 0x12, 4, 3, 2, 1]);
    scanner
        .on_frame(&CanFrame::from_raw(0x40f, &[0x80, 0, 0, 2, 0, 0, 0]).unwrap())
        .unwrap();
    assert_eq!(
        scanner.network_state(),
        Some(NetworkState::CommunicationFault)
    );
    assert!(
        scanner.pending_tx().is_none(),
        "communication fault must withdraw pending TX frames"
    );
    scanner.reset_network();
    assert_eq!(
        scanner.complete_tx(ticket, TxOutcome::Sent),
        TxCompletion::Stale
    );
    assert_eq!(scanner.pending_frame().unwrap().data()[0], 0);
    scanner.bus_off();
    assert_eq!(
        scanner.network_state(),
        Some(NetworkState::CommunicationFault)
    );
}

#[test]
fn identity_reset_rechecks_the_local_mac_only_after_its_response_wins_arbitration() {
    // Vol. 1 Ed. 3.37 §5A-2 (Reset); Vol. 3 Ed. 1.16 §§2-3, 2-7.2.
    let local = MacId::new(3).unwrap();
    let mut scanner = Scanner::<0, 0, 16, 0>::new(local);
    scanner.start_network(0x2001, 10);
    for time in [1_000, 2_000] {
        scanner.tx_result(TxOutcome::Sent);
        scanner.on_time(time);
    }
    let mut tool = UcmmClient::<64>::open_group3(MacId::new(9).unwrap(), local, 2).unwrap();
    let open = *tool.pending_frame().unwrap();
    tool.tx_result(TxOutcome::Sent);
    scanner.on_frame(&open).unwrap();
    let opened = *scanner.pending_frame().unwrap();
    scanner.tx_result(TxOutcome::Sent);
    tool.on_frame(&opened).unwrap();
    let mut buf = [0u8; 64];
    assert!(
        matches!(
            tool.take_result(&mut buf),
            Ok(Some(UcmmOutcome::Opened { .. }))
        ),
        "tool open against local server must succeed"
    );
    tool.explicit(Request::service(5, 1, 1, &[0])).unwrap();
    let request = *tool.pending_frame().unwrap();
    tool.tx_result(TxOutcome::Sent);
    scanner.on_frame(&request).unwrap();
    let (ticket, reply) = scanner.pending_tx().map(|p| (p.token, *p.frame)).unwrap();
    assert_eq!(reply.data()[1], 0x85);
    assert_eq!(
        scanner.complete_tx(ticket, TxOutcome::Retry),
        TxCompletion::Applied
    );
    assert_eq!(scanner.pending_frame(), Some(&reply));
    assert_eq!(scanner.network_state(), Some(NetworkState::Online));
    assert_eq!(
        scanner.complete_tx(ticket, TxOutcome::Sent),
        TxCompletion::Applied
    );
    tool.on_frame(&reply).unwrap();
    assert!(
        matches!(
            tool.take_result(&mut buf),
            Ok(Some(UcmmOutcome::Explicit {
                service: 0x85,
                len: 0,
                ..
            }))
        ),
        "tool must observe 0x85 Reset reply"
    );
    assert!(
        scanner.take_reset(),
        "scanner must latch CIP Identity Reset notification"
    );
    assert_eq!(scanner.network_state(), Some(NetworkState::Checking));
    assert_eq!(
        scanner.complete_tx(ticket, TxOutcome::Sent),
        TxCompletion::Stale
    );
    assert_eq!(scanner.pending_frame().unwrap().id().raw(), 0x41f);
}

#[test]
fn manual_mode_local_identity_reset_notifies_application_via_take_reset() {
    // Vol. 1 Ed. 3.37 §5A-2.4.1: manual-mode scanner drops offline and latches take_reset()
    // after delivering the 0x85 Reset reply to an external UCMM tool.
    let local = MacId::new(3).unwrap();
    let mut scanner = Scanner::<1, 0, 32, 0>::new(local);
    scanner
        .configure_local(
            Identity {
                vendor_id: 0x2001,
                device_type: 12,
                product_code: 1,
                major_revision: 1,
                minor_revision: 1,
                serial_number: 10,
            },
            "ManualScanner",
        )
        .unwrap();
    scanner.set_link_state(LinkState::Online).unwrap();

    let mut tool = UcmmClient::<64>::open_group3(MacId::new(9).unwrap(), local, 1).unwrap();
    let open = *tool.pending_frame().unwrap();
    tool.tx_result(TxOutcome::Sent);
    scanner.on_frame(&open).unwrap();
    let opened = *scanner.pending_frame().unwrap();
    scanner.tx_result(TxOutcome::Sent);
    tool.on_frame(&opened).unwrap();
    let mut buf = [0u8; 64];
    assert!(
        tool.take_result(&mut buf).unwrap().is_some(),
        "tool open must succeed"
    );

    tool.explicit(Request::service(5, 1, 1, &[0])).unwrap();
    let req = *tool.pending_frame().unwrap();
    tool.tx_result(TxOutcome::Sent);
    scanner.on_frame(&req).unwrap();
    assert!(
        !scanner.take_reset(),
        "reset must not trigger before 0x85 reply is transmitted"
    );
    let pending = scanner.pending_tx().unwrap();
    let (token, reply) = (pending.token, *pending.frame);
    assert_eq!(reply.data()[1], 0x85);
    assert_eq!(
        scanner.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied
    );
    tool.on_frame(&reply).unwrap();
    assert!(
        matches!(
            tool.take_result(&mut buf),
            Ok(Some(UcmmOutcome::Explicit {
                service: 0x85,
                len: 0,
                ..
            }))
        ),
        "tool must receive successful Reset reply"
    );
    assert!(
        scanner.take_reset(),
        "manual-mode scanner must report Identity Reset via take_reset()"
    );
    assert!(
        !scanner.take_reset(),
        "take_reset() must clear after consumption"
    );
}

#[test]
fn invalid_admission_fields_do_not_replace_a_live_mailbox() {
    let mut scanner = Scanner::<0, 0>::new(MacId::MIN);
    scanner.try_start_network(1, 42).unwrap();
    let before = scanner.pending_tx().map(|tx| (tx.token, *tx.frame));
    for (vendor, serial) in [(0, 1), (1, 0), (0xff00, 1), (0xffff, 1)] {
        assert_eq!(
            scanner.try_start_network(vendor, serial),
            Err(ScannerError::Invalid)
        );
        assert_eq!(scanner.pending_tx().map(|tx| (tx.token, *tx.frame)), before);
    }
}
