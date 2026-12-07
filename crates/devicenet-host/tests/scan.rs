//! Integration tests for [`HostPing`] serialized UCMM Node Ping scanning.

use devicenet_core::{CanFrame, MacId, Node, TxCompletion, TxOutcome};
use devicenet_host::{HostPing, LinkState, ScanError, ScanState};

fn mac(id: u8) -> MacId {
    MacId::new(id).expect("valid test MAC ID")
}

fn reply(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::from_raw(id, data).expect("valid test CAN frame")
}

#[test]
fn fixed_list_and_link_admission() {
    let mut host = HostPing::<2>::new(mac(1));
    assert_eq!(host.add(mac(1)), Err(ScanError::LocalAddress));
    host.add(mac(2)).unwrap();
    assert_eq!(host.add(mac(2)), Err(ScanError::Duplicate));
    host.add(mac(3)).unwrap();
    assert_eq!(host.add(mac(4)), Err(ScanError::Full));
    assert_eq!(host.remove(mac(4)), Err(ScanError::Unknown));
    assert!(
        host.pending_tx().is_none(),
        "offline scanner must not queue frames"
    );

    host.set_link_state(LinkState::Online);
    assert_eq!(host.remove(mac(2)), Err(ScanError::ProbeInProgress));
    assert_eq!(host.rescan(mac(2)), Err(ScanError::ProbeInProgress));
    host.remove(mac(3)).unwrap();
    host.add(mac(4)).unwrap();
    host.set_link_state(LinkState::Offline);
    assert!(
        host.pending_tx().is_none(),
        "going offline must withdraw pending TX"
    );
    assert!(
        host.next_deadline().is_none(),
        "going offline must clear deadlines"
    );
    assert_eq!(host.status(mac(2)), Some(ScanState::Queued));
    host.remove(mac(2)).unwrap();
    host.set_link_state(LinkState::Online);
    assert_eq!(host.status(mac(4)), Some(ScanState::Sending));
    assert_eq!(HostPing::<0>::new(mac(1)).add(mac(2)), Err(ScanError::Full));
}

#[test]
fn matches_only_the_targeted_ucmm_node_ping_response() {
    // Vol. 3 Ed. 1.16 §2-7.1.1, Table 2-7.5 (ping), §2-7.3.4.
    let mut host = HostPing::<2>::new(mac(1));
    host.set_link_state(LinkState::Online);
    host.add(mac(2)).unwrap();
    host.add(mac(3)).unwrap();
    let pending = host.pending_tx().unwrap();
    let (token, frame) = (pending.token, *pending.frame);
    assert_eq!(frame.id().raw(), 0x781);
    assert_eq!(frame.data(), [0x02, 0x4b, 0, 0xf0]);

    let correct = reply(0x742, &[1, 0x94, 0x20, 1]);
    host.on_frame(&correct).unwrap();
    assert_eq!(host.status(mac(2)), Some(ScanState::Sending));
    assert_eq!(
        host.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied
    );
    for wrong in [
        reply(0x743, correct.data()),
        reply(0x742, &[2, 0x94, 0x20, 1]),
        reply(0x742, &[0x41, 0x94, 0x20, 1]),
        reply(0x742, &[1, 0x94, 0x20]),
        reply(0x742, &[1, 0x94, 0x20, 2]),
    ] {
        host.on_frame(&wrong).unwrap();
        assert_eq!(host.status(mac(2)), Some(ScanState::Waiting));
    }
    host.on_frame(&correct).unwrap();
    assert_eq!(host.status(mac(2)), Some(ScanState::UcmmResponded));
    assert_eq!(host.status(mac(3)), Some(ScanState::Sending));
}

#[test]
fn timeout_begins_at_confirmed_transmission_and_finishes_after_retry() {
    // Vol. 3 Ed. 1.16 §2-10.1. No response to ping does not prove absence.
    let mut host = HostPing::<1>::new(mac(63));
    host.add(mac(0)).unwrap();
    host.set_link_state(LinkState::Online);
    let pending = host.pending_tx().unwrap();
    let (token, first) = (pending.token, *pending.frame);
    assert_eq!(
        host.complete_tx(token, TxOutcome::Retry),
        TxCompletion::Applied
    );
    host.on_time(10_000);
    assert_eq!(host.pending_frame(), Some(&first));
    assert_eq!(host.next_deadline(), None);
    assert_eq!(
        host.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied
    );
    assert_eq!(host.next_deadline(), Some(11_000));
    host.on_time(10_999);
    assert!(
        host.pending_tx().is_none(),
        "no retry should be queued before timeout"
    );
    host.on_time(11_000);
    assert_eq!(host.pending_frame(), Some(&first));
    let retry_token = host.pending_tx().unwrap().token;
    assert_eq!(
        host.complete_tx(retry_token, TxOutcome::Sent),
        TxCompletion::Applied
    );
    host.on_time(12_000);
    assert_eq!(host.status(mac(0)), Some(ScanState::NoResponse));
    assert!(
        host.next_deadline().is_none(),
        "completed probe should have no remaining deadline"
    );

    host.rescan(mac(0)).unwrap();
    assert_eq!(host.pending_frame().unwrap().data(), [0x40, 0x4b, 0, 0xf0]);
    host.tx_result(TxOutcome::Sent);
    host.on_frame(&reply(0x740, &[63, 0x94, 0x20, 1])).unwrap();
    assert_eq!(host.status(mac(0)), Some(ScanState::Waiting));
    host.on_frame(&reply(0x740, &[0x7f, 0x94, 0x20, 1]))
        .unwrap();
    assert_eq!(host.status(mac(0)), Some(ScanState::UcmmResponded));
}

#[test]
fn late_response_does_not_replace_a_retry_in_the_driver_mailbox() {
    let mut host = HostPing::<2>::new(mac(1));
    host.set_link_state(LinkState::Online);
    host.add(mac(2)).unwrap();
    host.add(mac(3)).unwrap();
    host.tx_result(TxOutcome::Sent);
    host.on_time(1_000);
    host.on_frame(&reply(0x742, &[1, 0x94, 0x20, 1])).unwrap();
    assert_eq!(host.pending_frame().unwrap().data(), [2, 0x4b, 0, 0xf0]);
    let retry_token = host.pending_tx().unwrap().token;
    assert_eq!(
        host.complete_tx(retry_token, TxOutcome::Retry),
        TxCompletion::Applied
    );
    assert_eq!(host.status(mac(2)), Some(ScanState::UcmmResponded));
    assert_eq!(host.pending_frame().unwrap().data(), [3, 0x4b, 0, 0xf0]);
}
