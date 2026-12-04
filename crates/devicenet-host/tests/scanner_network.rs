use devicenet_core::{CanFrame, MacId, NetworkState, Node, TxOutcome};
use devicenet_host::LinkState;
use devicenet_host::scanner::{PeerConfig, Scanner};

#[test]
fn admission_has_priority_and_withdraws_stale_mailboxes_on_fault() {
    // Vol. 3 Ed. 1.16 §2-3 normal access and §3-16 controller filtering.
    let mut scanner = Scanner::<1, 0, 32, 1>::new(MacId::new(1).unwrap());
    scanner
        .add(MacId::new(2).unwrap(), PeerConfig::default())
        .unwrap();
    scanner.start_network(0x1234, 0x01020304);
    scanner.set_link_state(LinkState::Online);
    assert_eq!(scanner.network_state(), Some(NetworkState::Checking));
    for now in [1000, 2000] {
        let (ticket, frame) = scanner.pending_transmission().unwrap();
        assert_eq!(frame.id(), 0x40f);
        assert_eq!(frame.data(), [0, 0x34, 0x12, 4, 3, 2, 1]);
        assert!(scanner.complete_transmission(ticket, TxOutcome::Retry));
        assert_eq!(scanner.next_deadline(), None);
        assert!(scanner.complete_transmission(ticket, TxOutcome::Sent));
        assert_eq!(scanner.next_deadline(), Some(now));
        scanner.on_time(now);
    }
    assert_eq!(scanner.network_state(), Some(NetworkState::Online));
    let first = scanner
        .pending_transmission()
        .map(|(t, f)| (t, *f))
        .unwrap();
    assert_eq!(first.1.id(), 0x781);
    let duplicate = CanFrame::new(0x40f, &[0, 0, 0, 2, 0, 0, 0]).unwrap();
    scanner.on_frame(&duplicate).unwrap();
    assert_eq!(scanner.pending_tx(), Some(&first.1));
    assert!(scanner.complete_transmission(first.0, TxOutcome::Sent));
    let (ticket, answer) = scanner.pending_transmission().unwrap();
    assert_eq!(answer.data(), [0x80, 0x34, 0x12, 4, 3, 2, 1]);
    scanner
        .on_frame(&CanFrame::new(0x40f, &[0x80, 0, 0, 2, 0, 0, 0]).unwrap())
        .unwrap();
    assert_eq!(
        scanner.network_state(),
        Some(NetworkState::CommunicationFault)
    );
    assert!(scanner.pending_tx().is_none());
    scanner.reset_network();
    assert!(!scanner.complete_transmission(ticket, TxOutcome::Sent));
    assert_eq!(scanner.pending_tx().unwrap().data()[0], 0);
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
    for time in [1000, 2000] {
        scanner.tx_result(TxOutcome::Sent);
        scanner.on_time(time);
    }
    let mut tool =
        devicenet_host::UcmmClient::<64>::open(MacId::new(9).unwrap(), local, 2).unwrap();
    let open = *tool.pending_tx().unwrap();
    tool.tx_result(TxOutcome::Sent);
    scanner.on_frame(&open).unwrap();
    let opened = *scanner.pending_tx().unwrap();
    scanner.tx_result(TxOutcome::Sent);
    tool.on_frame(&opened).unwrap();
    let mut buf = [0u8; 64];
    tool.take_result(&mut buf).unwrap().unwrap();
    let path = devicenet_core::ObjectPath {
        class: 1,
        instance: 1,
        attribute: None,
    };
    tool.explicit(devicenet_core::Request {
        service: 5,
        path,
        data: &[0],
    })
    .unwrap();
    let request = *tool.pending_tx().unwrap();
    tool.tx_result(TxOutcome::Sent);
    scanner.on_frame(&request).unwrap();
    let (ticket, reply) = scanner
        .pending_transmission()
        .map(|(t, f)| (t, *f))
        .unwrap();
    assert_eq!(reply.data()[1], 0x85);
    assert!(scanner.complete_transmission(ticket, TxOutcome::Retry));
    assert_eq!(scanner.pending_tx(), Some(&reply));
    assert_eq!(scanner.network_state(), Some(NetworkState::Online));
    assert!(scanner.complete_transmission(ticket, TxOutcome::Sent));
    tool.on_frame(&reply).unwrap();
    assert_eq!(tool.take_result(&mut buf).unwrap().unwrap().service, 0x85);
    assert_eq!(scanner.network_state(), Some(NetworkState::Checking));
    assert!(!scanner.complete_transmission(ticket, TxOutcome::Sent));
    assert_eq!(scanner.pending_tx().unwrap().id(), 0x41f);
}
