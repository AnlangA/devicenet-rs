//! Feature #5 — Duplicate MAC ID State Machine & Bus-Off / BOI.
//!
//! References:
//! - `DeviceNet` Vol. 3 Ed. 1.16 §2-3 (Duplicate MAC ID Check Algorithm)
//! - `DeviceNet` Vol. 3 Ed. 1.16 §5-4.2.3/4 (`DeviceNet` Object BOI & Bus-Off Counter)
//! - `DeviceNet` PCTS §2.0.1 & CT31.3 (Network Power Cycle / MAC Change Re-Entry)

use core::cell::RefCell;
use std::rc::Rc;

use devicenet_core::{ResetKind, TxCompletion, TxOutcome};
use devicenet_device::NetworkState;

use crate::harness::{
    DUT_MAC, DupMacKind, DutHarness, MASTER_MAC, NvState, PlantState, SERIAL_NUMBER, VENDOR_ID,
    can_frame, dup_mac_frame, emfc_poll_asm_2_7, g2_id, ucmm_req_id,
};

#[test]
fn tier1_f05_power_up_dup_mac_requests_spaced_1000ms_apart() {
    // Vol. 3 Ed. 1.16 §2-3.3: Power-up emits 2x Dup MAC Req (MsgID 7, bit7=0, 7B Vendor+Serial LE)
    // spaced 1000 ms apart after TX confirmation.
    let mut h = DutHarness::new(DUT_MAC);
    assert_eq!(h.dut.state(), NetworkState::Checking);

    let first = *h.dut.pending_frame().expect("1st DupMAC Req queued at t=0");
    let expected = dup_mac_frame(DUT_MAC, DupMacKind::Request, VENDOR_ID, SERIAL_NUMBER);
    assert_eq!(first, expected);
    assert_eq!(first.id().raw(), g2_id(DUT_MAC, 7));
    assert_eq!(first.data()[0] & 0x80, 0);
    assert_eq!(&first.data()[1..3], &VENDOR_ID.to_le_bytes());
    assert_eq!(&first.data()[3..7], &SERIAL_NUMBER.to_le_bytes());

    h.dut.tx_result(TxOutcome::Sent);
    h.tx_wire.push((h.now_ms, first));
    assert_eq!(h.dut.next_deadline(), Some(1_000));

    // No 2nd DupMAC before 1000 ms elapses
    let pre = h.tick_to(999);
    assert!(pre.is_empty());
    assert_eq!(h.dut.state(), NetworkState::Checking);

    let at_1000 = h.tick_to(1_000);
    assert_eq!(at_1000, vec![expected]);
    assert_eq!(h.dut.state(), NetworkState::Checking);
    assert_eq!(h.dut.next_deadline(), Some(2_000));
}

#[test]
fn tier1_f05_transition_to_online_at_2000ms_accepts_msgid6() {
    // Vol. 3 Ed. 1.16 §2-3.3: Node transitions to Online at 2000 ms and begins accepting MsgID 6.
    let mut h = DutHarness::new(DUT_MAC);
    assert!(h.pop_tx().is_some()); // 1st DupMAC at t=0
    assert_eq!(h.tick_to(1_000).len(), 1); // 2nd DupMAC at t=1000

    // At t=1999: still Checking; MsgID 6 Allocate is silently ignored
    assert!(h.tick_to(1_999).is_empty());
    assert_eq!(h.dut.state(), NetworkState::Checking);
    h.inject(
        g2_id(DUT_MAC, 6),
        &[MASTER_MAC, 0x4b, 3, 1, 0x03, MASTER_MAC],
    )
    .unwrap();
    assert!(h.dut.pending_tx().is_none());

    // At t=2000: transitions to Online and accepts MsgID 6 Allocate
    assert!(h.tick_to(2_000).is_empty());
    assert_eq!(h.dut.state(), NetworkState::Online);
    h.allocate_explicit_poll(MASTER_MAC);
}

#[test]
fn tier1_f05_dup_mac_response_bit7_1_when_online_and_when_allocated() {
    // Vol. 3 Ed. 1.16 §2-3.2, Table 2-3.1: Online device defends its MAC with bit7=1
    // both when unallocated and when actively Allocated/Polled.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();

    let probe = dup_mac_frame(DUT_MAC, DupMacKind::Request, 0x9999, 0xdead_beef);
    let expected_defense = dup_mac_frame(DUT_MAC, DupMacKind::Response, VENDOR_ID, SERIAL_NUMBER);

    // Unallocated Online defense
    h.dut.on_frame(&probe).expect("DupMAC probe handled");
    assert_eq!(h.pop_tx(), Some(expected_defense));
    assert_eq!(h.dut.state(), NetworkState::Online);

    // Allocate + establish Poll, then defend against another probe without losing Poll
    h.allocate_explicit_poll(MASTER_MAC);
    h.set_poll_epr(MASTER_MAC, 100);
    h.dut
        .on_frame(&probe)
        .expect("DupMAC probe while allocated");
    assert_eq!(h.pop_tx(), Some(expected_defense));
    assert_eq!(h.dut.state(), NetworkState::Online);

    // Poll still works normally
    h.inject(g2_id(DUT_MAC, 5), &[0x11, 0x22]).unwrap();
    let poll_rsp = h.pop_tx().expect("Poll active after DupMAC defense");
    assert_eq!(poll_rsp.data().len(), 3);
    assert_eq!(h.plant.borrow().setpoint_int, 0x2211);
}

#[test]
fn tier1_f05_identity_reset_type0_and_type1_confirm_0x85_before_reset() {
    // CIP Vol. 1 §5A-2.4.1, Vol. 3 §2-3: Identity Reset Type 0 & Type 1 must transmit 0x85
    // confirmation BEFORE resetting and re-running DupMAC; Type 1 clears NV store.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);

    // Enable BOI = 1 in NV storage
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x10, 3, 1, 3, 1]).data(),
        &[MASTER_MAC, 0x90]
    );
    assert_eq!(h.nv.borrow().boi, Some(1));

    // Send Identity Reset Type 0 (0x01/1/0x05 [0])
    h.inject(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x05, 1, 1, 0])
        .unwrap();
    assert_eq!(
        h.dut.pending_frame(),
        Some(&can_frame(g2_id(DUT_MAC, 3), &[MASTER_MAC, 0x85]))
    );
    // Before TX completion (or on tx_result(TxOutcome::Retry)), reset has NOT occurred yet!
    h.dut.tx_result(TxOutcome::Retry);
    assert_eq!(h.dut.state(), NetworkState::Online);
    assert!(h.plant.borrow().resets.is_empty());

    // Confirm TX of 0x85 -> immediate reset & 1st DupMAC Req queued
    h.dut.tx_result(TxOutcome::Sent);
    assert_eq!(h.dut.state(), NetworkState::Checking);
    assert_eq!(h.plant.borrow().resets, vec![ResetKind::PowerCycle]);
    assert_eq!(h.nv.borrow().boi, Some(1));

    // Re-enter Online via 2x DupMAC
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    // BOI=1 survived Type 0 reset
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x0e, 3, 1, 3]).data(),
        &[MASTER_MAC, 0x8e, 1]
    );

    // Send Identity Reset Type 1 (0x01/1/0x05 [1])
    h.inject(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x05, 1, 1, 1])
        .unwrap();
    assert_eq!(
        h.dut.pending_frame(),
        Some(&can_frame(g2_id(DUT_MAC, 3), &[MASTER_MAC, 0x85]))
    );
    assert_eq!(h.nv.borrow().clear_count, 0);
    h.dut.tx_result(TxOutcome::Sent);
    assert_eq!(h.dut.state(), NetworkState::Checking);
    assert_eq!(
        h.plant.borrow().resets,
        vec![ResetKind::PowerCycle, ResetKind::RestoreDefaults]
    );
    assert_eq!(h.nv.borrow().clear_count, 1);
    assert_eq!(h.nv.borrow().boi, None);

    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x0e, 3, 1, 3]).data(),
        &[MASTER_MAC, 0x8e, 0]
    );
}

#[test]
fn tier1_f05_boi_1_bus_off_auto_reset_and_counter_increment() {
    // Vol. 3 Ed. 1.16 §2-3.1, §5-4.2.3/4: With BOI=1, Bus-Off increments Bus-Off Counter
    // and automatically restarts DupMAC detection.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    h.set_poll_epr(MASTER_MAC, 100);

    // Set BOI = 1
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x10, 3, 1, 3, 1]).data(),
        &[MASTER_MAC, 0x90]
    );
    assert_eq!(h.dut.bus_off_counter(), 0);

    h.dut.bus_off();
    assert_eq!(h.dut.bus_off_counter(), 1);
    assert_eq!(h.dut.state(), NetworkState::Checking);
    assert_eq!(
        h.dut.pending_frame(),
        Some(&dup_mac_frame(
            DUT_MAC,
            DupMacKind::Request,
            VENDOR_ID,
            SERIAL_NUMBER
        ))
    );

    // Re-complete 2x DupMAC to recover Online
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    // Bus-Off Counter (0x03/1/4) reports 1 over Explicit wire
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x0e, 3, 1, 4]).data(),
        &[MASTER_MAC, 0x8e, 1]
    );
}

#[test]
fn tier2_f05_collision_during_checking_enters_communication_fault() {
    // Vol. 3 Ed. 1.16 §2-3.3: Receiving a DupMAC Req (bit7=0) or Rsp (bit7=1) on own MAC
    // while Checking immediately transitions to CommunicationFault and silences comms.
    for kind in [DupMacKind::Request, DupMacKind::Response] {
        let mut h = DutHarness::new(DUT_MAC);
        // Confirm 1st DupMAC TX -> now in Checking waiting window
        assert!(h.pop_tx().is_some());
        assert_eq!(h.dut.state(), NetworkState::Checking);

        let peer_frame = dup_mac_frame(DUT_MAC, kind, 0x4321, 0x8765_4321);
        h.dut.on_frame(&peer_frame).unwrap();
        assert_eq!(
            h.dut.state(),
            NetworkState::CommunicationFault,
            "kind={kind:?} must fault during Checking"
        );
        assert!(h.dut.pending_tx().is_none());

        // Advancing 3000 ms never brings it online or emits frames
        assert!(h.advance_ms(3_000).is_empty());
        assert_eq!(h.dut.state(), NetworkState::CommunicationFault);
        h.inject(
            g2_id(DUT_MAC, 6),
            &[MASTER_MAC, 0x4b, 3, 1, 0x03, MASTER_MAC],
        )
        .unwrap();
        assert!(h.dut.pending_tx().is_none());
    }
}

#[test]
fn tier2_f05_collision_while_online_enters_fault_and_clears_connections() {
    // Vol. 3 Ed. 1.16 §2-3.3: Receiving a DupMAC Response (bit7=1) on own MAC while Online
    // enters CommunicationFault, clears active connections, and silences Poll/Explicit.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    h.set_poll_epr(MASTER_MAC, 100);
    assert_eq!(h.plant.borrow().io_opened.len(), 1);

    let collision = dup_mac_frame(DUT_MAC, DupMacKind::Response, 0xaaaa, 0xbbbb_cccc);
    h.dut.on_frame(&collision).unwrap();
    assert_eq!(h.dut.state(), NetworkState::CommunicationFault);
    assert!(h.dut.pending_tx().is_none());
    assert_eq!(h.plant.borrow().io_closed.len(), 1);

    // Poll, Connected Explicit, Unconnected MsgID 6, and DupMAC probes are all ignored
    h.inject(g2_id(DUT_MAC, 5), &[0x11, 0x22]).unwrap();
    h.inject(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x0e, 1, 1, 1])
        .unwrap();
    h.inject(
        g2_id(DUT_MAC, 6),
        &[MASTER_MAC, 0x4b, 3, 1, 0x01, MASTER_MAC],
    )
    .unwrap();
    h.dut
        .on_frame(&dup_mac_frame(
            DUT_MAC,
            DupMacKind::Request,
            0x1111,
            0x2222_3333,
        ))
        .unwrap();
    assert!(h.dut.pending_tx().is_none());
}

#[test]
fn tier2_f05_ignores_non_dupmac_frames_during_waiting_window() {
    // Vol. 3 Ed. 1.16 §2-3.3: Non-DupMAC traffic during the 2000 ms Checking window is ignored.
    let mut h = DutHarness::new(DUT_MAC);
    assert!(h.pop_tx().is_some()); // t=0 1st DupMAC TX

    assert!(h.advance_ms(500).is_empty());
    h.inject(
        g2_id(DUT_MAC, 6),
        &[MASTER_MAC, 0x4b, 3, 1, 0x03, MASTER_MAC],
    )
    .unwrap();
    h.inject(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x0e, 1, 1, 1])
        .unwrap();
    h.inject(g2_id(DUT_MAC, 5), &[0x01, 0x02]).unwrap();
    h.inject(ucmm_req_id(MASTER_MAC), &[DUT_MAC, 0x4b, 2, 0x30])
        .unwrap();
    assert!(h.dut.pending_tx().is_none());

    // Complete remaining 1500 ms -> 2nd DupMAC at 1000 ms, Online at 2000 ms
    let tx_1000 = h.tick_to(1_000);
    assert_eq!(tx_1000.len(), 1);
    assert_eq!(tx_1000[0].id().raw(), g2_id(DUT_MAC, 7));
    assert!(h.tick_to(2_000).is_empty());
    assert_eq!(h.dut.state(), NetworkState::Online);
}

#[test]
fn tier2_f05_boi_0_holds_fault_on_bus_off_and_second_bus_off_while_checking_faults() {
    // Vol. 3 Ed. 1.16 §5-4.2.3: BOI=0 holds in CommunicationFault on Bus-Off;
    // with BOI=1, a 2nd Bus-Off during Checking also holds in CommunicationFault.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    // Default BOI = 0
    h.dut.bus_off();
    assert_eq!(h.dut.bus_off_counter(), 1);
    assert_eq!(h.dut.state(), NetworkState::CommunicationFault);
    assert!(h.dut.pending_tx().is_none());
    assert!(h.advance_ms(3_000).is_empty());
    assert_eq!(h.dut.state(), NetworkState::CommunicationFault);

    // Now test BOI=1: 1st bus_off enters Checking; 2nd bus_off while Checking -> Fault
    let mut h2 = DutHarness::new(DUT_MAC);
    h2.bring_online();
    h2.allocate_explicit_poll(MASTER_MAC);
    assert_eq!(
        h2.exchange_explicit(MASTER_MAC, &[0x10, 3, 1, 3, 1]).data(),
        &[MASTER_MAC, 0x90]
    );
    h2.dut.bus_off();
    assert_eq!(h2.dut.bus_off_counter(), 1);
    assert_eq!(h2.dut.state(), NetworkState::Checking);
    assert!(h2.dut.pending_tx().is_some());

    h2.dut.bus_off();
    assert_eq!(h2.dut.bus_off_counter(), 2);
    assert_eq!(h2.dut.state(), NetworkState::CommunicationFault);
    assert!(h2.dut.pending_tx().is_none());
}

#[test]
fn tier2_f05_power_cycle_mac_change_nv_retry_and_tagged_stale_token() {
    // CT31.3 network power cycle / MAC change across reboot sharing NV store +
    // tx_result(false) retry during DupMAC + TaggedNode stale token rejection.
    let nv = Rc::new(RefCell::new(NvState::default()));
    let plant = Rc::new(RefCell::new(PlantState::default()));

    // Boot 1 at MAC 2: enable BOI=1
    let mut h1 = DutHarness::with_shared(
        DUT_MAC,
        emfc_poll_asm_2_7(),
        Rc::clone(&nv),
        Rc::clone(&plant),
    );
    h1.bring_online();
    h1.allocate_explicit_poll(MASTER_MAC);
    assert_eq!(
        h1.exchange_explicit(MASTER_MAC, &[0x10, 3, 1, 3, 1]).data(),
        &[MASTER_MAC, 0x90]
    );
    assert_eq!(nv.borrow().boi, Some(1));

    // Power-cycle reset on same node re-runs DupMAC and retains BOI=1
    h1.dut.reset();
    let tx_before_reset = h1.dut.pending_tx().expect("DupMAC queued after reset");
    let tok_before_reset = tx_before_reset.token;
    let frame_before_reset = *tx_before_reset.frame;
    h1.dut.reset();
    let tx_after_reset = h1.dut.pending_tx().expect("DupMAC queued after 2nd reset");
    let tok_after_reset = tx_after_reset.token;
    let frame_after_reset = *tx_after_reset.frame;
    assert_ne!(tok_before_reset, tok_after_reset);
    assert_eq!(frame_before_reset, frame_after_reset);
    // Stale token completion is rejected and does NOT start the 1000ms timer
    assert_eq!(
        h1.dut.complete_tx(tok_before_reset, TxOutcome::Sent),
        TxCompletion::Stale
    );
    assert_eq!(h1.dut.next_deadline(), None);

    // CAN TX failure (tx_result(TxOutcome::Retry)) keeps DupMAC frame queued and deadline None
    assert_eq!(
        h1.dut.complete_tx(tok_after_reset, TxOutcome::Retry),
        TxCompletion::Applied
    );
    h1.dut.on_time(5_000);
    assert_eq!(h1.dut.next_deadline(), None);
    let retry_tok = h1.dut.pending_tx().expect("still pending").token;
    assert_eq!(
        h1.dut.complete_tx(retry_tok, TxOutcome::Sent),
        TxCompletion::Applied
    );
    assert_eq!(h1.dut.next_deadline(), Some(6_000));

    // Reboot at new MAC 15 sharing same NV store (models rotary switch MAC change + power cycle)
    let new_mac = 15u8;
    let mut h2 = DutHarness::with_shared(
        new_mac,
        emfc_poll_asm_2_7(),
        Rc::clone(&nv),
        Rc::clone(&plant),
    );
    let dup2 = h2.bring_online();
    assert_eq!(dup2[0].id().raw(), g2_id(new_mac, 7));
    assert_eq!(dup2[0].id().raw(), 0x47f);

    // Old MAC 2 frames ignored; new MAC 15 works and retained BOI=1
    h2.inject(
        g2_id(DUT_MAC, 6),
        &[MASTER_MAC, 0x4b, 3, 1, 0x01, MASTER_MAC],
    )
    .unwrap();
    assert!(h2.dut.pending_tx().is_none());
    h2.allocate_explicit_poll(MASTER_MAC);
    assert_eq!(
        h2.exchange_explicit(MASTER_MAC, &[0x0e, 3, 1, 3]).data(),
        &[MASTER_MAC, 0x8e, 1]
    );
}
