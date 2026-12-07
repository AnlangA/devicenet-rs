//! Integration tests for [`Scanner`] dynamic UCMM group fallback and source-ID pool allocation.

use devicenet_core::{CanFrame, MacId, Node, TxCompletion, TxOutcome};
use devicenet_host::LinkState;
use devicenet_host::scanner::{PeerConfig, PeerStatus, Scanner};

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
