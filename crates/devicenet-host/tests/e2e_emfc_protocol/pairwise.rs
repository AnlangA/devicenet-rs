//! Tier 3 — Cross-Feature Protocol Pairs across {F4, F5, F6, F7}.
//!
//! References:
//! - DeviceNet Vol. 3 Ed. 1.16 §§2-3, 2-7, 2-9.2/3, 3-5, 3-14, 3-15, 5-4
//! - CIP Vol. 1 Ed. 3.37 §§5A-2.4, 6-39
//! - CT31.3 & CT31.4-DN

use devicenet_core::{IoReassembly, Node, ResetKind};
use devicenet_device::NetworkState;
use devicenet_host::scanner::{PeerConfig, PeerStatus, Scanner};
use devicenet_host::{Group2Admission, Group2Client, LinkState};

use crate::harness::{
    CLASS_TEST_BLOB, DUT_MAC, DutHarness, MASTER_MAC, SERIAL_NUMBER, VENDOR_ID, dup_mac_frame,
    emfc_poll_asm_18_20, g1_poll_rsp_id, g2_id, mac, ucmm_req_id,
};

#[test]
fn tier3_f04_f05_dup_mac_then_g2o_allocate_and_defense() {
    // F4 + F5: Power-up DupMAC -> Online -> G2O Admission & Allocate -> active Poll ->
    // external DupMAC probe triggers bit7=1 defense without dropping Poll or ownership.
    let mut h = DutHarness::new(DUT_MAC);
    let dup = h.bring_online();
    assert_eq!(dup[0].id(), g2_id(DUT_MAC, 7));

    let mut admission = Group2Admission::new(mac(MASTER_MAC), mac(DUT_MAC)).unwrap();
    h.run_with_peer_for(&mut admission, 2_100);
    assert_eq!(admission.take_result(), Some(Ok(())));

    let mut client =
        Group2Client::<64, 16>::allocate_prequalified(mac(MASTER_MAC), mac(DUT_MAC)).unwrap();
    h.pump_with_peer(&mut client);
    let mut buf = [0u8; 64];
    assert_eq!(
        client
            .take_result(&mut buf)
            .expect("no Group2Error on Allocate")
            .expect("Allocate response ready")
            .service,
        0xcb
    );

    client.configure_poll(100).unwrap();
    h.pump_with_peer(&mut client);
    assert_eq!(
        client
            .take_result(&mut buf)
            .expect("no Group2Error on EPR set")
            .expect("EPR set response ready")
            .service,
        0x90
    );
    client.set_poll_sizes(3, 2).unwrap();

    // External DupMAC probe on DUT_MAC while G2O Poll is active
    h.dut
        .on_frame(&dup_mac_frame(DUT_MAC, false, 0x4321, 0x9988_7766))
        .unwrap();
    let defense = h.pop_tx().expect("DupMAC defense emitted");
    assert_eq!(
        defense,
        dup_mac_frame(DUT_MAC, true, VENDOR_ID, SERIAL_NUMBER)
    );
    assert_eq!(h.dut.state(), NetworkState::Online);

    // Poll continues cleanly
    client.poll(&[0xab, 0x01]).unwrap();
    h.pump_with_peer(&mut client);
    assert_eq!(
        client
            .take_result(&mut buf)
            .expect("no Group2Error on Poll")
            .expect("Poll response ready")
            .service,
        0
    );
    assert_eq!(h.plant.borrow().setpoint_int, 0x01ab);
}

#[test]
fn tier3_f04_f06_ucmm_probe_fallback_to_g2o_frag_explicit() {
    // F4 + F6: Group 3 UCMM probe silently ignored -> fallback to Group 2 Only MsgID 6 Allocate ->
    // fragmented Explicit read of EMFC Assembly 18 (14B) & Identity Get_Attributes_All via Group2Client.
    let mut h = DutHarness::with_poll(DUT_MAC, emfc_poll_asm_18_20());
    h.bring_online();

    // UCMM probe ignored
    h.inject(ucmm_req_id(MASTER_MAC), &[DUT_MAC, 0x4b, 2, 0x30])
        .unwrap();
    assert!(h.dut.pending_tx().is_none());

    // Scanner falls back from UCMM Open (2x) to Group 2 Allocate
    let mut scanner = Scanner::<1, 0, 64, 1>::new(mac(MASTER_MAC));
    scanner
        .add(mac(DUT_MAC), PeerConfig::default())
        .expect("add peer");
    scanner.set_link_state(LinkState::Online);
    let frames = h.run_with_peer_for(&mut scanner, 2_200);
    assert!(
        frames
            .iter()
            .any(|(from_dut, f)| !from_dut && f.id() == g2_id(DUT_MAC, 6)),
        "Scanner must fall back to MsgID 6 Allocate"
    );
    assert_eq!(scanner.status(mac(DUT_MAC)), Some(PeerStatus::OnlineGroup2));

    // Read 14-byte EMFC Assembly 18 (0x04/18/3) over fragmented Explicit MsgID 4/3
    scanner
        .explicit(
            mac(DUT_MAC),
            devicenet_core::Request {
                service: 0x0e,
                path: devicenet_core::ObjectPath {
                    class: 4,
                    instance: 18,
                    attribute: Some(3),
                },
                data: &[],
            },
        )
        .unwrap();
    h.pump_with_peer(&mut scanner);
    let mut out = [0u8; 64];
    let len = scanner
        .take_response(mac(DUT_MAC), &mut out)
        .expect("explicit ok")
        .expect("response ready");
    assert_eq!(len, 14);
    assert_eq!(&out[1..5], &1.25f32.to_le_bytes());

    // Read Identity Get_Attributes_All (0x01/1) over fragmented Explicit
    scanner
        .explicit(
            mac(DUT_MAC),
            devicenet_core::Request {
                service: 0x01,
                path: devicenet_core::ObjectPath {
                    class: 1,
                    instance: 1,
                    attribute: None,
                },
                data: &[],
            },
        )
        .unwrap();
    h.pump_with_peer(&mut scanner);
    let gaa_len = scanner
        .take_response(mac(DUT_MAC), &mut out)
        .expect("Identity GAA explicit ok")
        .expect("Identity GAA response ready");
    assert_eq!(gaa_len, 15 + "H06-EMFC".len());
    assert_eq!(&out[..2], &VENDOR_ID.to_le_bytes());
}

#[test]
fn tier3_f04_f07_unalloc_io_ignored_then_allocate_and_poll() {
    // F4 + F7: Poll before Allocate ignored -> Allocate Explicit+Poll -> Poll ignored while Configuring ->
    // SET EPR -> Poll active -> Release Poll -> Poll ignored again.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();

    // Unallocated Poll ignored
    h.inject(g2_id(DUT_MAC, 5), &[0x10, 0x00]).unwrap();
    assert!(h.dut.pending_tx().is_none());

    // Allocate Explicit + Poll (Configuring) -> Poll still ignored
    h.allocate_explicit_poll(MASTER_MAC);
    h.inject(g2_id(DUT_MAC, 5), &[0x10, 0x00]).unwrap();
    assert!(h.dut.pending_tx().is_none());

    // Set EPR -> Established -> Poll succeeds
    h.set_poll_epr(MASTER_MAC, 100);
    h.inject(g2_id(DUT_MAC, 5), &[0x20, 0x00]).unwrap();
    assert_eq!(
        h.pop_tx().expect("Poll response on MsgID 15").id(),
        g1_poll_rsp_id(DUT_MAC)
    );
    assert_eq!(h.plant.borrow().setpoint_int, 0x0020);

    // Release Poll (0x02) -> Poll ignored again while Explicit remains open
    let rel = h.exchange_msg6(MASTER_MAC, 0x4c, &[3, 1, 0x02]);
    assert_eq!(rel.data(), &[MASTER_MAC, 0xcc]);
    h.inject(g2_id(DUT_MAC, 5), &[0x30, 0x00]).unwrap();
    assert!(h.dut.pending_tx().is_none());
    assert_eq!(h.plant.borrow().setpoint_int, 0x0020);
}

#[test]
fn tier3_f05_f06_reset_type0_after_explicit_reply_during_frag() {
    // F5 + F6: Active fragmented Explicit interrupted by Identity Reset Type 0;
    // 0x85 TX confirm occurs BEFORE DupMAC re-entry, stale pre-reset Explicit ACKs are ignored,
    // and new fragmented Explicit succeeds after re-admission.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);

    // Start fragmented consumption (frag 0 ACKed)
    h.inject(
        g2_id(DUT_MAC, 4),
        &[0x81, 0x00, 0x10, CLASS_TEST_BLOB as u8, 1, 3, 0xaa, 0xbb],
    )
    .unwrap();
    assert_eq!(
        h.pop_tx().expect("pre-reset frag 0 ACK").data(),
        &[0x81, 0xc0, 0x00]
    );

    // Send unfragmented Identity Reset Type 0 -> clears partial frag, queues 0x85
    h.inject(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x05, 1, 1, 0])
        .unwrap();
    assert_eq!(h.dut.state(), NetworkState::Online);
    assert_eq!(
        h.pop_tx().expect("Identity Reset 0x85 reply").data(),
        &[MASTER_MAC, 0x85]
    );
    assert_eq!(h.dut.state(), NetworkState::Checking);
    assert_eq!(h.plant.borrow().resets, vec![ResetKind::PowerCycle]);

    // Re-enter Online and re-allocate
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);

    // Stale final fragment from pre-reset consumption must be ignored (no ACK, blob untouched)
    let before = h.plant.borrow().explicit_blob.clone();
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x81, 0xcc, 0xdd])
        .unwrap();
    assert!(h.dut.pending_tx().is_none());
    assert_eq!(h.plant.borrow().explicit_blob, before);

    // Perform a fresh fragmented Explicit SET (8B -> 2 fragments) after re-admission
    let post_reset_blob = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];
    h.inject(
        g2_id(DUT_MAC, 4),
        &[
            0x81,
            0x00,
            0x10,
            CLASS_TEST_BLOB as u8,
            1,
            3,
            post_reset_blob[0],
            post_reset_blob[1],
        ],
    )
    .expect("post-reset frag 0 accepted");
    assert_eq!(
        h.pop_tx().expect("post-reset frag 0 ACK").data(),
        &[0x81, 0xc0, 0x00]
    );
    h.inject(
        g2_id(DUT_MAC, 4),
        &[
            0x81,
            0x81,
            post_reset_blob[2],
            post_reset_blob[3],
            post_reset_blob[4],
            post_reset_blob[5],
            post_reset_blob[6],
            post_reset_blob[7],
        ],
    )
    .expect("post-reset final frag accepted");
    assert_eq!(
        h.pop_tx().expect("post-reset final frag ACK").data(),
        &[0x81, 0xc1, 0x00]
    );
    assert_eq!(
        h.pop_tx().expect("post-reset SET response").data(),
        &[MASTER_MAC, 0x90]
    );
    assert_eq!(h.plant.borrow().explicit_blob, post_reset_blob);
}

#[test]
fn tier3_f05_f07_bus_off_boi1_recovery_reallocate_resume_poll() {
    // F5 + F7: Active Poll -> Bus-Off (BOI=1) -> Counter increments & Poll closed ->
    // DupMAC re-entry -> Re-allocate -> Set EPR -> Resume Poll.
    let mut h = DutHarness::with_poll(DUT_MAC, emfc_poll_asm_18_20());
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x10, 3, 1, 3, 1]).data(),
        &[MASTER_MAC, 0x90]
    );
    h.set_poll_epr(MASTER_MAC, 100);

    // Confirm Poll works before Bus-Off
    h.inject(g2_id(DUT_MAC, 5), &[0, 0, 0, 0, 0x40]).unwrap();
    assert_eq!(h.drain_tx().len(), 2);
    assert_eq!(h.plant.borrow().io_opened.len(), 1);

    // Trigger Bus-Off with BOI=1
    h.dut.bus_off();
    assert_eq!(h.dut.bus_off_counter(), 1);
    assert_eq!(h.dut.state(), NetworkState::Checking);
    assert_eq!(h.plant.borrow().io_closed.len(), 1);

    // Poll ignored while Checking
    h.inject(g2_id(DUT_MAC, 5), &[1, 0, 0, 0, 0]).unwrap();
    assert_eq!(h.dut.pending_tx().unwrap().id(), g2_id(DUT_MAC, 7));

    // Recover Online, re-allocate, re-establish Poll, and resume I/O
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    h.set_poll_epr(MASTER_MAC, 100);
    h.inject(g2_id(DUT_MAC, 5), &[2, 0, 0, 0x80, 0x3f]).unwrap();
    let frags = h.drain_tx();
    assert_eq!(frags.len(), 2);
    assert_eq!(h.plant.borrow().override_mode, 2);
    assert!((h.plant.borrow().setpoint_real - 1.0).abs() < f32::EPSILON);
}

#[test]
fn tier3_f06_f07_concurrent_multifrag_poll_explicit_and_gt7f_drop() {
    // F6 + F7: Active multi-frag Poll (Asm 18: 14B) interleaved with multi-frag Explicit
    // (including [81 C3 00] wrong-count retry) and CT31.4 >0x7F silent drop.
    let mut h = DutHarness::with_poll(DUT_MAC, emfc_poll_asm_18_20());
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    h.set_poll_epr(MASTER_MAC, 2_000);

    // Start fragmented Explicit read (20B blob -> 4 fragments)
    h.inject(
        g2_id(DUT_MAC, 4),
        &[MASTER_MAC, 0x0e, CLASS_TEST_BLOB as u8, 1, 3],
    )
    .unwrap();
    let e0 = h.pop_tx().expect("Explicit frag 0");
    assert_eq!(e0.data(), &[0x81, 0x00, 0x8e, 1, 2, 3, 4, 5]);

    // Wrong ACK [81 C3 00]
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc3, 0x00]).unwrap();

    // CT31.4 >0x7F silent drop on MsgID 4 and MsgID 6 while both Explicit retry & Poll are active
    h.inject(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x80, 1, 1, 1])
        .unwrap();
    h.inject(g2_id(DUT_MAC, 6), &[MASTER_MAC, 0xff, 3, 1, 1, 1])
        .unwrap();
    assert!(h.dut.pending_tx().is_none());

    // Multi-frag Poll during Explicit ACK retry window
    {
        let mut p = h.plant.borrow_mut();
        p.status = 0x77;
        p.flow_real = 4.5;
    }
    h.inject(g2_id(DUT_MAC, 5), &[0, 0, 0, 0x40, 0x40]).unwrap();
    let p_frag0 = h.pop_tx().expect("Poll frag 0");
    // Mutate plant between Poll frag 0 and frag 1 to verify snapshot atomicity
    h.plant.borrow_mut().status = 0x88;
    let p_frag1 = h.pop_tx().expect("Poll frag 1");

    let mut reasm = IoReassembly::new();
    let mut buf18 = [0u8; 14];
    assert!(reasm.receive(&p_frag0, &mut buf18).is_none());
    let snap = reasm
        .receive(&p_frag1, &mut buf18)
        .expect("14B Poll snapshot");
    assert_eq!(snap[0], 0x77);
    assert_eq!(&snap[1..5], &4.5f32.to_le_bytes());

    // Advance to Explicit ACK timeout -> retransmits e0 cleanly
    let ack_deadline = h.dut.next_deadline().expect("Explicit retry deadline");
    let retried = h.tick_to(ack_deadline);
    assert_eq!(retried, vec![e0]);

    // Complete Explicit sequence with valid ACKs
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc0, 0x00]).unwrap();
    assert_eq!(
        h.pop_tx().expect("Explicit frag 1").data(),
        &[0x81, 0x41, 6, 7, 8, 9, 10, 11]
    );
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc1, 0x00]).unwrap();
    assert_eq!(
        h.pop_tx().expect("Explicit frag 2").data(),
        &[0x81, 0x42, 12, 13, 14, 15, 16, 17]
    );
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc2, 0x00]).unwrap();
    assert_eq!(
        h.pop_tx().expect("Explicit frag 3").data(),
        &[0x81, 0x83, 18, 19, 20]
    );
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc3, 0x00]).unwrap();
    assert!(h.dut.pending_tx().is_none());
}
