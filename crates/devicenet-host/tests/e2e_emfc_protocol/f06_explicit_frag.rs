//! Feature #6 — Explicit Messaging, Fragmentation & CT31.4 `>0x7F` Drop.
//!
//! References:
//! - DeviceNet Vol. 3 Ed. 1.16 §2-7 (Explicit Messaging, Request/Response Framing)
//! - DeviceNet Vol. 3 Ed. 1.16 §2-9.3 (Explicit Fragmentation Protocol)
//! - DeviceNet PCTS §2.0.2 & CT31.4-DN `GT-2000-D.log` L55-63 (ACK Error Retransmit & `>0x7F` Drop)
//! - CT31.3 (Concurrent Explicit + Poll Non-Interference)

use devicenet_core::Node;
use devicenet_device::NetworkState;

use crate::harness::{
    CLASS_TEST_BLOB, DEVICE_TYPE_EMFC, DUT_MAC, DutHarness, MASTER_MAC, VENDOR_ID,
    emfc_poll_asm_18_20, g1_poll_rsp_id, g2_id,
};

#[test]
fn tier1_f06_single_frame_explicit_get_set_reset() {
    // Vol. 3 Ed. 1.16 §2-7.3: Single-frame Explicit GET/SET/Reset on MsgID 4 -> MsgID 3.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);

    // GET Vendor ID (0x01/1/1) & Device Type (0x01/1/2)
    let r1 = h.exchange_explicit(MASTER_MAC, &[0x0e, 1, 1, 1]);
    assert_eq!(
        r1.data(),
        &[MASTER_MAC, 0x8e, VENDOR_ID as u8, (VENDOR_ID >> 8) as u8]
    );
    let r2 = h.exchange_explicit(MASTER_MAC, &[0x0e, 1, 1, 2]);
    assert_eq!(
        r2.data(),
        &[
            MASTER_MAC,
            0x8e,
            DEVICE_TYPE_EMFC as u8,
            (DEVICE_TYPE_EMFC >> 8) as u8
        ]
    );

    // SET BOI (0x03/1/3 = 1) -> GET BOI -> 1
    let set_boi = h.exchange_explicit(MASTER_MAC, &[0x10, 3, 1, 3, 1]);
    assert_eq!(set_boi.data(), &[MASTER_MAC, 0x90]);
    let get_boi = h.exchange_explicit(MASTER_MAC, &[0x0e, 3, 1, 3]);
    assert_eq!(get_boi.data(), &[MASTER_MAC, 0x8e, 1]);

    // Identity Reset Type 0 (0x01/1/0x05 [0]) -> [hdr, 0x85], then re-runs DupMAC
    let reset = h.exchange_explicit(MASTER_MAC, &[0x05, 1, 1, 0]);
    assert_eq!(reset.data(), &[MASTER_MAC, 0x85]);
    assert_eq!(h.dut.state(), NetworkState::Checking);
}

#[test]
fn tier1_f06_fragmented_explicit_production() {
    // Vol. 3 Ed. 1.16 §2-9.3: Multi-fragment Explicit production (First 0x00, Middle 0x4N, Final 0x8N).
    let mut h = DutHarness::with_poll(DUT_MAC, emfc_poll_asm_18_20());
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);

    // Read 20-byte blob from Class 0x64/1/3 -> reply body is [0x8e, 1..=20] = 21 bytes:
    // Frag 0 (0x00): 6 bytes [0x8e, 1, 2, 3, 4, 5]
    // Frag 1 (0x41): 6 bytes [6, 7, 8, 9, 10, 11]
    // Frag 2 (0x42): 6 bytes [12, 13, 14, 15, 16, 17]
    // Frag 3 (0x83): 3 bytes [18, 19, 20]
    let xid_hdr = MASTER_MAC | 0x40;
    h.inject(
        g2_id(DUT_MAC, 4),
        &[xid_hdr, 0x0e, CLASS_TEST_BLOB as u8, 1, 3],
    )
    .unwrap();

    let frag_hdr = xid_hdr | 0x80;
    let f0 = h.pop_tx().expect("frag 0");
    assert_eq!(f0.id(), g2_id(DUT_MAC, 3));
    assert_eq!(f0.data(), &[frag_hdr, 0x00, 0x8e, 1, 2, 3, 4, 5]);
    h.inject(g2_id(DUT_MAC, 4), &[frag_hdr, 0xc0, 0x00])
        .unwrap();

    let f1 = h.pop_tx().expect("frag 1");
    assert_eq!(f1.data(), &[frag_hdr, 0x41, 6, 7, 8, 9, 10, 11]);
    h.inject(g2_id(DUT_MAC, 4), &[frag_hdr, 0xc1, 0x00])
        .unwrap();

    let f2 = h.pop_tx().expect("frag 2");
    assert_eq!(f2.data(), &[frag_hdr, 0x42, 12, 13, 14, 15, 16, 17]);
    h.inject(g2_id(DUT_MAC, 4), &[frag_hdr, 0xc2, 0x00])
        .unwrap();

    let f3 = h.pop_tx().expect("frag 3");
    assert_eq!(f3.data(), &[frag_hdr, 0x83, 18, 19, 20]);
    h.inject(g2_id(DUT_MAC, 4), &[frag_hdr, 0xc3, 0x00])
        .unwrap();
    assert!(h.dut.pending_tx().is_none());
}

#[test]
fn tier1_f06_fragmented_explicit_consumption() {
    // Vol. 3 Ed. 1.16 §2-9.3: Multi-fragment Explicit consumption with per-fragment ACK [hdr|0x80, 0xC0|cnt, 0].
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);

    // Write 14-byte custom payload to Class 0x64/1/3:
    // Full body = [0x10, 0x64, 1, 3, p0..p13] = 18 bytes -> 3 fragments of 6 bytes each (0x00, 0x41, 0x82).
    let frag_hdr = MASTER_MAC | 0x80;
    let payload: [u8; 14] = core::array::from_fn(|i| 0xa0 + i as u8);

    h.inject(
        g2_id(DUT_MAC, 4),
        &[
            frag_hdr,
            0x00,
            0x10,
            CLASS_TEST_BLOB as u8,
            1,
            3,
            payload[0],
            payload[1],
        ],
    )
    .unwrap();
    assert_eq!(h.pop_tx().expect("ACK 0").data(), &[frag_hdr, 0xc0, 0x00]);
    // Not applied until final fragment completes
    assert_ne!(h.plant.borrow().explicit_blob.as_slice(), &payload);

    h.inject(
        g2_id(DUT_MAC, 4),
        &[
            frag_hdr, 0x41, payload[2], payload[3], payload[4], payload[5], payload[6], payload[7],
        ],
    )
    .unwrap();
    assert_eq!(h.pop_tx().expect("ACK 1").data(), &[frag_hdr, 0xc1, 0x00]);
    assert_ne!(h.plant.borrow().explicit_blob.as_slice(), &payload);

    h.inject(
        g2_id(DUT_MAC, 4),
        &[
            frag_hdr,
            0x82,
            payload[8],
            payload[9],
            payload[10],
            payload[11],
            payload[12],
            payload[13],
        ],
    )
    .unwrap();
    assert_eq!(h.pop_tx().expect("ACK 2").data(), &[frag_hdr, 0xc2, 0x00]);
    // Single-frame CIP response [MASTER_MAC, 0x90] follows final ACK confirmation
    let set_rsp = h.pop_tx().expect("SET response");
    assert_eq!(set_rsp.id(), g2_id(DUT_MAC, 3));
    assert_eq!(set_rsp.data(), &[MASTER_MAC, 0x90]);
    assert_eq!(h.plant.borrow().explicit_blob.as_slice(), &payload);
}

#[test]
fn tier1_f06_fragmented_ack_error_retransmit_gt2000d_l55_63() {
    // Vol. 3 Ed. 1.16 §2-9.3 & CT31.4-DN GT-2000-D.log records 55-63:
    // After 1st fragment (cnt=0), ACK with wrong count [0x81, 0xC3, 0x00] does NOT advance;
    // DUT retransmits 1st fragment after ACK timeout; ACK [0x81, 0xC0, 0x00] advances to frag 1.
    let mut h = DutHarness::with_poll(DUT_MAC, emfc_poll_asm_18_20());
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);

    // Read EMFC Assembly 21 (7B): reply body [0x8e, status, flow(2), press(2), temp(2)] = 8 bytes -> 2 frags
    h.inject(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x0e, 4, 21, 3])
        .unwrap();
    let f0 = h.pop_tx().expect("frag 0");
    assert_eq!(f0.data()[..3], [0x81, 0x00, 0x8e]);

    // Wrong ACK count 3 (GT-2000-D L55-63: 0x414 [81 C3 00])
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc3, 0x00]).unwrap();
    assert!(
        h.dut.pending_tx().is_none(),
        "must not advance on wrong ACK count"
    );

    // Advance up to 1 ms before ACK timeout -> still waiting; at timeout -> retransmit frag 0
    let timeout = h
        .dut
        .next_deadline()
        .expect("ACK retransmit deadline armed");
    assert!(h.tick_to(timeout - 1).is_empty());
    let retried = h.tick_to(timeout);
    assert_eq!(retried, vec![f0]);

    // Correct ACK count 0 ([0x81, 0xC0, 0x00]) -> advances to final frag 1 ([0x81, 0x81, ...])
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc0, 0x00]).unwrap();
    let f1 = h.pop_tx().expect("frag 1 after valid ACK");
    assert_eq!(f1.data()[..2], [0x81, 0x81]);
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc1, 0x00]).unwrap();
    assert!(h.dut.pending_tx().is_none());
}

#[test]
fn tier1_f06_concurrent_explicit_and_poll_non_interference() {
    // CT31.3 concurrent Explicit + Poll: Poll commands interleaved between multi-fragment
    // Explicit fragments do not corrupt Explicit reassembly/production or Poll process data.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    h.set_poll_epr(MASTER_MAC, 500);

    // Start fragmented Explicit GET 0x64/1/3 (20B blob -> 4 fragments)
    h.inject(
        g2_id(DUT_MAC, 4),
        &[MASTER_MAC, 0x0e, CLASS_TEST_BLOB as u8, 1, 3],
    )
    .unwrap();
    let f0 = h.pop_tx().expect("explicit frag 0");
    assert_eq!(f0.data(), &[0x81, 0x00, 0x8e, 1, 2, 3, 4, 5]);

    // Interleave Poll 1 while Explicit awaits ACK 0
    h.inject(g2_id(DUT_MAC, 5), &[0x34, 0x12]).unwrap();
    let p1 = h.pop_tx().expect("poll rsp 1");
    assert_eq!(p1.id(), g1_poll_rsp_id(DUT_MAC));
    assert_eq!(h.plant.borrow().setpoint_int, 0x1234);

    // Advance Explicit to frag 1
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc0, 0x00]).unwrap();
    let f1 = h.pop_tx().expect("explicit frag 1");
    assert_eq!(f1.data(), &[0x81, 0x41, 6, 7, 8, 9, 10, 11]);

    // Interleave Poll 2 while Explicit awaits ACK 1
    h.inject(g2_id(DUT_MAC, 5), &[0x78, 0x56]).unwrap();
    let p2 = h.pop_tx().expect("poll rsp 2");
    assert_eq!(p2.id(), g1_poll_rsp_id(DUT_MAC));
    assert_eq!(h.plant.borrow().setpoint_int, 0x5678);

    // Complete remaining Explicit fragments
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc1, 0x00]).unwrap();
    assert_eq!(
        h.pop_tx().unwrap().data(),
        &[0x81, 0x42, 12, 13, 14, 15, 16, 17]
    );
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc2, 0x00]).unwrap();
    assert_eq!(h.pop_tx().unwrap().data(), &[0x81, 0x83, 18, 19, 20]);
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc3, 0x00]).unwrap();
    assert!(h.dut.pending_tx().is_none());
}

#[test]
fn tier2_f06_ct31_4_service_gt_7f_silent_drop() {
    // CT31.4-DN: Service codes > 0x7F (0x80, 0xFF) on both unfragmented & fragmented
    // MsgID 4 and MsgID 6 must be silently dropped with zero reply.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);

    for svc in [0x80u8, 0x8e, 0xff] {
        // MsgID 6 unfragmented & fragmented-bit header
        h.inject(
            g2_id(DUT_MAC, 6),
            &[MASTER_MAC, svc, 3, 1, 0x01, MASTER_MAC],
        )
        .unwrap();
        h.inject(
            g2_id(DUT_MAC, 6),
            &[MASTER_MAC | 0x80, 0x00, svc, 3, 1, 1, 0, 0],
        )
        .unwrap();
        // MsgID 4 unfragmented & fragmented first fragment
        h.inject(g2_id(DUT_MAC, 4), &[MASTER_MAC, svc, 1, 1, 1])
            .unwrap();
        h.inject(
            g2_id(DUT_MAC, 4),
            &[MASTER_MAC | 0x80, 0x00, svc, 1, 1, 1, 0, 0],
        )
        .unwrap();
        assert!(
            h.dut.pending_tx().is_none(),
            "service {svc:#04x} > 0x7F must be silently dropped"
        );
    }

    // Subsequent valid Explicit request works cleanly
    let ok = h.exchange_explicit(MASTER_MAC, &[0x0e, 1, 1, 1]);
    assert_eq!(ok.data()[1], 0x8e);
}

#[test]
fn tier2_f06_fragmented_consumption_overflow_returns_ack_01() {
    // Vol. 3 Ed. 1.16 §2-9.3: Consuming > EXP_CAP (64B) triggers ACK status 0x01 (Too_Much_Data).
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);

    let frag_hdr = MASTER_MAC | 0x80;
    // Frag 0: 6 bytes [0x10, 0x64, 1, 3, 0, 0]
    h.inject(
        g2_id(DUT_MAC, 4),
        &[frag_hdr, 0x00, 0x10, CLASS_TEST_BLOB as u8, 1, 3, 0, 0],
    )
    .unwrap();
    assert_eq!(h.pop_tx().expect("ACK 0").data(), &[frag_hdr, 0xc0, 0x00]);

    // Frags 1..=9: 9 * 6 = 54 bytes (cumulative = 60 bytes <= 64)
    for cnt in 1u8..=9 {
        h.inject(g2_id(DUT_MAC, 4), &[frag_hdr, 0x40 | cnt, 1, 2, 3, 4, 5, 6])
            .unwrap();
        assert_eq!(
            h.pop_tx().expect("mid ACK").data(),
            &[frag_hdr, 0xc0 | cnt, 0x00]
        );
    }

    // Frag 10 (final): 5 bytes -> cumulative = 65 bytes > 64 -> ACK status 0x01
    h.inject(g2_id(DUT_MAC, 4), &[frag_hdr, 0x8a, 9, 9, 9, 9, 9])
        .unwrap();
    let overflow_ack = h.pop_tx().expect("overflow ACK");
    assert_eq!(overflow_ack.id(), g2_id(DUT_MAC, 3));
    assert_eq!(overflow_ack.data(), &[frag_hdr, 0xca, 0x01]);
    assert!(
        h.dut.pending_tx().is_none(),
        "no CIP response after overflow ACK"
    );
}

#[test]
fn tier2_f06_fragmented_production_ack_invalid_status_aborts() {
    // Vol. 3 Ed. 1.16 §2-9.3: Non-zero ACK status (e.g. 0x01, 0x0F) during fragmented production
    // aborts transmission immediately (No_Response, no retries).
    for bad_status in [0x01u8, 0x0f] {
        let mut h = DutHarness::new(DUT_MAC);
        h.bring_online();
        h.allocate_explicit_poll(MASTER_MAC);

        h.inject(
            g2_id(DUT_MAC, 4),
            &[MASTER_MAC, 0x0e, CLASS_TEST_BLOB as u8, 1, 3],
        )
        .unwrap();
        let f0 = h.pop_tx().expect("frag 0");
        assert_eq!(f0.data()[..2], [0x81, 0x00]);

        h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc0, bad_status])
            .unwrap();
        assert!(h.dut.pending_tx().is_none());
        assert!(
            h.advance_ms(2_500).is_empty(),
            "aborted production (ACK status {bad_status:#04x}) must not retry"
        );
    }
}

#[test]
fn tier2_f06_bad_fragment_type_count_and_missing_proto_ignored() {
    // Vol. 3 Ed. 1.16 §2-9.3 Table 2-9.6 & DeviceNet PCTS §2.0.2 (Steps 16-26):
    // - kind=0 with cnt!=0 -> No_Response (Step 17)
    // - kind=1 or kind=2 without prior start -> No_Response (Steps 16, 18)
    // - out-of-order middle count after start -> No_Response & aborts (Steps 19-20)
    // - missing fragmentation protocol byte (len < 2) -> No_Response
    // - duplicate middle fragment -> re-ACKs same count without advancing (Step 21)
    // - wrong XID bit mid-series -> No_Response
    // - invalid final count (== previous or skipped) -> No_Response & aborts (Steps 23-26)
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    let initial_blob = h.plant.borrow().explicit_blob.clone();

    // 1. kind=0, cnt!=0 -> No_Response
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x01, 0x0e, 1, 1, 1, 0, 0])
        .expect("bad first count ignored");
    assert!(h.dut.pending_tx().is_none());

    // 2. kind=1 and kind=2 without prior start -> No_Response
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x41, 1, 2, 3, 4, 5, 6])
        .expect("orphan middle ignored");
    assert!(h.dut.pending_tx().is_none());
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x80, 1, 2, 3, 4])
        .expect("orphan final ignored");
    assert!(h.dut.pending_tx().is_none());

    // 3. Out-of-order middle count after valid start (0x00 -> 0x42, then 0x41) -> No_Response
    h.inject(
        g2_id(DUT_MAC, 4),
        &[0x81, 0x00, 0x10, CLASS_TEST_BLOB as u8, 1, 3, 0xaa, 0xbb],
    )
    .expect("first fragment accepted");
    assert_eq!(
        h.pop_tx().expect("ACK 0").data(),
        &[0x81, 0xc0, 0x00],
        "first fragment must be ACKed"
    );
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x42, 1, 2, 3, 4, 5, 6])
        .expect("out-of-order middle ignored");
    assert!(h.dut.pending_tx().is_none());
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x41, 1, 2, 3, 4, 5, 6])
        .expect("subsequent middle after abort ignored");
    assert!(h.dut.pending_tx().is_none());

    // 4. Missing fragmentation protocol byte (len < 2) -> No_Response
    h.inject(g2_id(DUT_MAC, 4), &[0x81])
        .expect("missing fragmentation protocol byte ignored");
    assert!(h.dut.pending_tx().is_none());

    // 5. Duplicate middle fragment (Step 21 re-ACKs) + wrong XID mid-series + invalid final count
    //    equal to previous (Steps 23-24: 0x00 -> 0x41 -> 0x41(ACK) -> wrong XID -> 0x81 -> 0x82)
    h.inject(
        g2_id(DUT_MAC, 4),
        &[0x81, 0x00, 0x10, CLASS_TEST_BLOB as u8, 1, 3, 1, 2],
    )
    .expect("first fragment accepted");
    assert_eq!(h.pop_tx().expect("ACK 0").data(), &[0x81, 0xc0, 0x00]);

    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x41, 3, 4, 5, 6, 7, 8])
        .expect("middle fragment 1 accepted");
    assert_eq!(h.pop_tx().expect("ACK 1").data(), &[0x81, 0xc1, 0x00]);

    // Duplicate middle fragment 1 -> re-ACKs count 1 without advancing state (PCTS §2.0.2 Step 21)
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x41, 3, 4, 5, 6, 7, 8])
        .expect("duplicate middle fragment handled");
    assert_eq!(
        h.pop_tx().expect("re-ACK 1").data(),
        &[0x81, 0xc1, 0x00],
        "PCTS §2.0.2 Step 21: duplicate middle fragment must re-ACK count 1"
    );

    // Wrong XID bit mid-series ([0xc1, 0x42, ...]) -> No_Response
    h.inject(g2_id(DUT_MAC, 4), &[0xc1, 0x42, 9, 10, 11, 12, 13, 14])
        .expect("wrong XID mid-series ignored");
    assert!(
        h.dut.pending_tx().is_none(),
        "wrong XID bit mid-series must be ignored (No_Response)"
    );

    // Invalid final count equal to previous middle count (0x81) -> No_Response & aborts
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x81, 9, 10])
        .expect("invalid final count 1 ignored");
    assert!(
        h.dut.pending_tx().is_none(),
        "PCTS §2.0.2 Step 23: final count == previous middle count must produce No_Response"
    );
    // Subsequent correct final count (0x82) is also ignored because reception was aborted (Step 24)
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x82, 9, 10])
        .expect("trailing final after abort ignored");
    assert!(h.dut.pending_tx().is_none());

    // 6. Invalid final count skipped ahead (0x00 -> 0x41 -> 0x83, Steps 25-26) -> No_Response
    h.inject(
        g2_id(DUT_MAC, 4),
        &[0x81, 0x00, 0x10, CLASS_TEST_BLOB as u8, 1, 3, 1, 2],
    )
    .expect("first fragment accepted");
    assert_eq!(h.pop_tx().expect("ACK 0").data(), &[0x81, 0xc0, 0x00]);
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x41, 3, 4, 5, 6, 7, 8])
        .expect("middle fragment 1 accepted");
    assert_eq!(h.pop_tx().expect("ACK 1").data(), &[0x81, 0xc1, 0x00]);
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x83, 9, 10])
        .expect("invalid final count 3 ignored");
    assert!(
        h.dut.pending_tx().is_none(),
        "PCTS §2.0.2 Step 25: out-of-sequence final count 3 must produce No_Response"
    );
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0x82, 9, 10])
        .expect("trailing final after abort ignored");
    assert!(h.dut.pending_tx().is_none());
    assert_eq!(h.plant.borrow().explicit_blob, initial_blob);
}

#[test]
fn tier2_f06_non_fragmented_interrupts_frag_and_truncated_unfragmented() {
    // Vol. 3 Ed. 1.16 §§2-7.3, 2-9.3:
    // - Non-fragmented Explicit request aborts partial fragmented production/consumption and executes.
    // - Truncated unfragmented MsgID 4: 0-1B ignored, 2-3B returns 0x94 13 FF (NotEnoughData).
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);

    // Start fragmented production (20B blob) -> send frag 0 -> interrupt with single-frame GET
    h.inject(
        g2_id(DUT_MAC, 4),
        &[MASTER_MAC, 0x0e, CLASS_TEST_BLOB as u8, 1, 3],
    )
    .unwrap();
    assert_eq!(h.pop_tx().unwrap().data()[..2], [0x81, 0x00]);
    let interrupt1 = h.exchange_explicit(MASTER_MAC, &[0x0e, 1, 1, 1]);
    assert_eq!(
        interrupt1.data(),
        &[MASTER_MAC, 0x8e, VENDOR_ID as u8, (VENDOR_ID >> 8) as u8]
    );
    // Late ACK for interrupted production does nothing
    h.inject(g2_id(DUT_MAC, 4), &[0x81, 0xc0, 0x00]).unwrap();
    assert!(h.dut.pending_tx().is_none());

    // Start fragmented consumption -> ACK 0 -> interrupt with single-frame GET
    h.inject(
        g2_id(DUT_MAC, 4),
        &[0x81, 0x00, 0x10, CLASS_TEST_BLOB as u8, 1, 3, 0xde, 0xad],
    )
    .unwrap();
    assert_eq!(h.pop_tx().unwrap().data(), &[0x81, 0xc0, 0x00]);
    let interrupt2 = h.exchange_explicit(MASTER_MAC, &[0x0e, 1, 1, 2]);
    assert_eq!(interrupt2.data()[1], 0x8e);

    // Truncated unfragmented MsgID 4 frames:
    // 0 bytes & 1 byte -> silently ignored
    h.inject(g2_id(DUT_MAC, 4), &[]).unwrap();
    assert!(h.dut.pending_tx().is_none());
    h.inject(g2_id(DUT_MAC, 4), &[MASTER_MAC]).unwrap();
    assert!(h.dut.pending_tx().is_none());

    // 2 bytes & 3 bytes (missing path) -> 0x94 13 FF (NotEnoughData)
    for trunc in [&[MASTER_MAC, 0x0e][..], &[MASTER_MAC, 0x0e, 1][..]] {
        h.inject(g2_id(DUT_MAC, 4), trunc).unwrap();
        let err = h.pop_tx().expect("NotEnoughData reply");
        assert_eq!(err.data(), &[MASTER_MAC, 0x94, 0x13, 0xff]);
    }
}
