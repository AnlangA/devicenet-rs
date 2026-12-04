//! Feature #7 — Predefined I/O Connections (Poll + Selected Modes).
//!
//! References:
//! - DeviceNet Vol. 3 Ed. 1.16 §2-9.2 (I/O Fragmentation Protocol)
//! - DeviceNet Vol. 3 Ed. 1.16 §3-5.2, §3-8, §3-10..3-13 (Connection Object, Bit-Strobe, Poll, Multicast, COS/Cyclic)
//! - CIP Vol. 1 Ed. 3.37 §6-39 (EMFC Assemblies 2,6,7,8,14,18,19,20,21,23)
//! - DeviceNet PCTS §2.0.2, §2.0.5

use devicenet_core::{IoFragmenter, IoReassembly, Node};
use devicenet_device::{PollConfig, PredefinedConnection};
use devicenet_host::io::{IoChannelConfig, IoMode, IoScanner};

use crate::harness::{
    ASM_TEST_IN_12B, ASM_TEST_OUT_12B, DUT_MAC, DutHarness, MASTER_MAC, emfc_poll_asm_2_7,
    emfc_poll_asm_6_8, emfc_poll_asm_18_20, emfc_poll_asm_23_19, g1_cos_cyclic_id,
    g1_multicast_rsp_id, g1_poll_rsp_id, g1_strobe_rsp_id, g2_id, mac,
};

#[test]
fn tier1_f07_poll_configuring_to_established_on_epr_set() {
    // Vol. 3 Ed. 1.16 §3-5.2, §3-8: Allocate Poll places Connection Instance 2 in Configuring (1);
    // setting EPR (0x05/2/9) transitions Instance 2 to Established (3) and notifies plant.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);

    // State (0x05/2/1) == 1 (Configuring)
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x0e, 5, 2, 1]).data(),
        &[MASTER_MAC, 0x8e, 1]
    );
    // Produced/Consumed Sizes (0x05/2/7 = 3, 0x05/2/8 = 2 for Asm 2/7)
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x0e, 5, 2, 7]).data(),
        &[MASTER_MAC, 0x8e, 3, 0]
    );
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x0e, 5, 2, 8]).data(),
        &[MASTER_MAC, 0x8e, 2, 0]
    );
    // Produced/Consumed EPATHs (0x05/2/14 = Asm 2, 0x05/2/16 = Asm 7)
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x0e, 5, 2, 14]).data(),
        &[MASTER_MAC, 0x8e, 0x20, 0x04, 0x24, 0x02, 0x30, 0x03]
    );
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x0e, 5, 2, 16]).data(),
        &[MASTER_MAC, 0x8e, 0x20, 0x04, 0x24, 0x07, 0x30, 0x03]
    );
    assert!(h.plant.borrow().io_opened.is_empty());

    // Set EPR = 100 ms -> State == 3 (Established), io_connection_opened called
    h.set_poll_epr(MASTER_MAC, 100);
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x0e, 5, 2, 1]).data(),
        &[MASTER_MAC, 0x8e, 3]
    );
    assert_eq!(h.plant.borrow().io_opened, vec![(Some(2), Some(7))]);
}

#[test]
fn tier1_f07_single_frame_poll_rx_tx_emfc_assemblies() {
    // Vol. 1 §6-39.7/8: EMFC INT single-frame Poll pairs (2/7: 3B/2B and 6/8: 8B/3B).
    // Pair 1: Asm 2 (3B in) / Asm 7 (2B out)
    let mut h1 = DutHarness::with_poll(DUT_MAC, emfc_poll_asm_2_7());
    h1.bring_online();
    h1.allocate_explicit_poll(MASTER_MAC);
    h1.set_poll_epr(MASTER_MAC, 100);

    h1.plant.borrow_mut().status = 0x5a;
    h1.plant.borrow_mut().flow_int = 0x1122;
    h1.inject(g2_id(DUT_MAC, 5), &[0x44, 0x33]).unwrap();
    let rsp1 = h1.pop_tx().expect("Poll rsp Asm 2");
    assert_eq!(rsp1.id(), g1_poll_rsp_id(DUT_MAC));
    assert_eq!(rsp1.data(), &[0x5a, 0x22, 0x11]);
    assert_eq!(h1.plant.borrow().setpoint_int, 0x3344);

    // Pair 2: Asm 6 (8B in) / Asm 8 (3B out)
    let mut h2 = DutHarness::with_poll(DUT_MAC, emfc_poll_asm_6_8());
    h2.bring_online();
    h2.allocate_explicit_poll(MASTER_MAC);
    h2.set_poll_epr(MASTER_MAC, 100);

    {
        let mut p = h2.plant.borrow_mut();
        p.status = 0x03;
        p.flow_int = 1000;
        p.setpoint_int = 2000;
        p.valve_int = 3000;
        p.override_mode = 2;
    }
    // Write Asm 8: [override=1 (Closed), setpoint=0x07d0]
    h2.inject(g2_id(DUT_MAC, 5), &[1, 0xd0, 0x07]).unwrap();
    let rsp2 = h2.pop_tx().expect("Poll rsp Asm 6");
    assert_eq!(rsp2.id(), g1_poll_rsp_id(DUT_MAC));
    assert_eq!(rsp2.data().len(), 8);
    assert_eq!(rsp2.data()[0], 0x03);
    assert_eq!(rsp2.data()[7], 1); // updated override_mode echoed in Asm 6
    assert_eq!(h2.plant.borrow().override_mode, 1);
    assert_eq!(h2.plant.borrow().setpoint_int, 2000);
}

#[test]
fn tier1_f07_multi_fragment_poll_input_gt_8b_asm18_and_asm23() {
    // Vol. 3 §2-9.2, Vol. 1 §6-39: Multi-fragment Poll Input (>8B) for Asm 18 (14B) & Asm 23 (13B).
    // Asm 18 (14B) / Asm 20 (5B)
    let mut h1 = DutHarness::with_poll(DUT_MAC, emfc_poll_asm_18_20());
    h1.bring_online();
    h1.allocate_explicit_poll(MASTER_MAC);
    h1.set_poll_epr(MASTER_MAC, 100);

    let mut out20 = [0u8; 5];
    out20[0] = 2; // Open
    out20[1..5].copy_from_slice(&3.5f32.to_le_bytes());
    h1.inject(g2_id(DUT_MAC, 5), &out20).unwrap();

    let frags18 = h1.drain_tx();
    assert_eq!(frags18.len(), 2, "14B Asm 18 needs 2 I/O fragments (7+7)");
    assert_eq!(frags18[0].data()[0], 0x00);
    assert_eq!(frags18[1].data()[0], 0x81);
    let mut reasm = IoReassembly::new();
    let mut buf18 = [0u8; 16];
    assert!(reasm.receive(&frags18[0], &mut buf18[..14]).is_none());
    let full18 = reasm
        .receive(&frags18[1], &mut buf18[..14])
        .expect("14B reassembled");
    assert_eq!(full18.len(), 14);
    assert_eq!(full18[13], 2);
    assert_eq!(h1.plant.borrow().setpoint_real, 3.5);

    // Asm 23 (13B) / Asm 19 (4B)
    let mut h2 = DutHarness::with_poll(DUT_MAC, emfc_poll_asm_23_19());
    h2.bring_online();
    h2.allocate_explicit_poll(MASTER_MAC);
    h2.set_poll_epr(MASTER_MAC, 100);

    h2.inject(g2_id(DUT_MAC, 5), &(-4.25f32).to_le_bytes())
        .unwrap();
    let frags23 = h2.drain_tx();
    assert_eq!(frags23.len(), 2, "13B Asm 23 needs 2 I/O fragments (7+6)");
    assert_eq!(frags23[0].data()[0], 0x00);
    assert_eq!(frags23[1].data()[0], 0x81);
    let mut reasm2 = IoReassembly::new();
    let mut buf23 = [0u8; 16];
    assert!(reasm2.receive(&frags23[0], &mut buf23[..13]).is_none());
    let full23 = reasm2
        .receive(&frags23[1], &mut buf23[..13])
        .expect("13B reassembled");
    assert_eq!(full23.len(), 13);
    assert_eq!(&full23[1..5], &1.25f32.to_le_bytes());
    assert_eq!(&full23[5..9], &9.25f32.to_le_bytes());
    assert_eq!(&full23[9..13], &(-18.5f32).to_le_bytes());
    assert_eq!(h2.plant.borrow().setpoint_real, -4.25);
}

#[test]
fn tier1_f07_single_snapshot_atomicity_across_multi_fragment_poll() {
    // Vol. 3 Ed. 1.16 §2-9.2: Input image is snapshotted once per Poll response; mutating
    // plant data between fragment TXs does not tear the transmitted multi-fragment sequence.
    let mut h = DutHarness::with_poll(DUT_MAC, emfc_poll_asm_18_20());
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    h.set_poll_epr(MASTER_MAC, 100);

    {
        let mut p = h.plant.borrow_mut();
        p.status = 0x11;
        p.flow_real = 10.0;
        p.valve_real = 20.0;
    }
    let mut out20 = [0u8; 5];
    out20[0] = 1; // Closed
    out20[1..5].copy_from_slice(&5.0f32.to_le_bytes());
    h.inject(g2_id(DUT_MAC, 5), &out20).unwrap();

    // Pop ONLY fragment 0 (0x00)
    let frag0 = h.pop_tx().expect("frag 0");
    assert_eq!(frag0.data()[0], 0x00);

    // Mutate plant inputs BEFORE popping fragment 1
    {
        let mut p = h.plant.borrow_mut();
        p.status = 0x99;
        p.flow_real = 999.0;
        p.valve_real = 888.0;
        p.override_mode = 4;
    }

    let frag1 = h.pop_tx().expect("frag 1");
    assert_eq!(frag1.data()[0], 0x81);
    assert!(h.dut.pending_tx().is_none());

    let mut reasm = IoReassembly::new();
    let mut buf = [0u8; 14];
    assert!(reasm.receive(&frag0, &mut buf).is_none());
    let snap = reasm.receive(&frag1, &mut buf).expect("14B snapshot");
    // Must match pre-mutation snapshot: valve_real=20.0, override=1
    assert_eq!(snap[0], 0x11);
    assert_eq!(&snap[1..5], &10.0f32.to_le_bytes());
    assert_eq!(&snap[9..13], &20.0f32.to_le_bytes());
    assert_eq!(snap[13], 1);

    // Next Poll picks up the mutated inputs
    h.inject(g2_id(DUT_MAC, 5), &out20).unwrap();
    let next_frags = h.drain_tx();
    let mut reasm2 = IoReassembly::new();
    assert!(reasm2.receive(&next_frags[0], &mut buf).is_none());
    let next_snap = reasm2.receive(&next_frags[1], &mut buf).expect("next snap");
    assert_eq!(next_snap[0], 0x99);
    assert_eq!(&next_snap[9..13], &888.0f32.to_le_bytes());
}

#[test]
fn tier1_f07_selected_io_modes_bit_strobe_cos_cyclic_multicast() {
    // Vol. 3 Ed. 1.16 §§3-10..3-13: Verify Bit-Strobe, Multicast Poll, COS (unacked & acked),
    // and Cyclic modes interoperate with IoScanner over the virtual CAN bus.
    let modes: &[(IoMode, PredefinedConnection, u8)] = &[
        (IoMode::BitStrobe, PredefinedConnection::BitStrobe, 0x05),
        (
            IoMode::MulticastPoll {
                group: mac(MASTER_MAC),
            },
            PredefinedConnection::MulticastPoll,
            0x09,
        ),
        (
            IoMode::ChangeOfState {
                acknowledged: false,
                produce: false,
            },
            PredefinedConnection::ChangeOfState,
            0x51,
        ),
        (
            IoMode::ChangeOfState {
                acknowledged: true,
                produce: false,
            },
            PredefinedConnection::ChangeOfState,
            0x11,
        ),
        (
            IoMode::Cyclic {
                acknowledged: false,
                produce: false,
            },
            PredefinedConnection::Cyclic,
            0x61,
        ),
    ];

    for &(io_mode, conn_kind, alloc_choice) in modes {
        let mut h = DutHarness::new(DUT_MAC);
        let cfg_map = match conn_kind {
            PredefinedConnection::MulticastPoll => PollConfig {
                input_instance: 2,
                output_instance: 7,
                input_size: 3,
                output_size: 2,
            },
            _ => PollConfig {
                input_instance: 2,
                output_instance: 0,
                input_size: 3,
                output_size: 0,
            },
        };
        h.dut
            .configure_predefined(conn_kind, cfg_map)
            .expect("configure predefined");
        h.bring_online();

        let alloc = h.exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, alloc_choice, MASTER_MAC]);
        assert_eq!(alloc.data(), &[MASTER_MAC, 0xcb, 0x00]);

        if let Some(cid) = io_mode.multicast_consumed_id() {
            let [lo, hi] = cid.to_le_bytes();
            assert_eq!(
                h.exchange_explicit(MASTER_MAC, &[0x10, 5, 5, 5, lo, hi])
                    .data(),
                &[MASTER_MAC, 0x90]
            );
        }
        let inst = match conn_kind {
            PredefinedConnection::Explicit => 1,
            PredefinedConnection::BitStrobe => 3u8,
            PredefinedConnection::MulticastPoll => 5,
            PredefinedConnection::ChangeOfState | PredefinedConnection::Cyclic => 4,
            PredefinedConnection::Poll => 2,
        };
        assert_eq!(
            h.exchange_explicit(MASTER_MAC, &[0x10, 5, inst, 9, 100, 0])
                .data(),
            &[MASTER_MAC, 0x90, 100, 0]
        );

        let mut scan = IoScanner::<1, 16>::new(mac(MASTER_MAC));
        scan.on_time(h.now_ms);
        let scanner_out_size = match io_mode {
            IoMode::BitStrobe => 8,
            IoMode::MulticastPoll { .. } => 2,
            _ => 0,
        };
        scan.attach_established(IoChannelConfig {
            remote: mac(DUT_MAC),
            mode: io_mode,
            input_size: 3,
            output_size: scanner_out_size,
            interval_ms: 50,
            inhibit_ms: 0,
            reply_timeout_ms: 25,
            input_watchdog_ms: 0,
            ack_retries: 0,
        })
        .expect("attach IoScanner channel");
        if scanner_out_size > 0 {
            let out_data: &[u8] = if io_mode == IoMode::BitStrobe {
                &[1]
            } else {
                &[0x44, 0x33]
            };
            scan.write_output(mac(DUT_MAC), io_mode.kind(), out_data)
                .expect("write scanner output");
        }
        let frames = h.run_with_peer_for(&mut scan, 60);
        let expected_rsp_id = match io_mode {
            IoMode::BitStrobe => g1_strobe_rsp_id(DUT_MAC),
            IoMode::MulticastPoll { .. } => g1_multicast_rsp_id(DUT_MAC),
            IoMode::ChangeOfState { .. } | IoMode::Cyclic { .. } => g1_cos_cyclic_id(DUT_MAC),
            IoMode::Poll => g1_poll_rsp_id(DUT_MAC),
        };
        assert!(
            frames
                .iter()
                .any(|(from_dut, f)| *from_dut && f.id() == expected_rsp_id),
            "mode {io_mode:?} did not emit expected input ID {expected_rsp_id:#05x}"
        );
        assert_eq!(
            scan.input(mac(DUT_MAC), io_mode.kind()),
            Some(&[0x01, 0x34, 0x12][..]),
            "mode {io_mode:?} input payload mismatch on IoScanner"
        );
        if matches!(io_mode, IoMode::MulticastPoll { .. }) {
            assert_eq!(
                h.plant.borrow().setpoint_int,
                0x3344,
                "Multicast Poll must apply output setpoint 0x3344"
            );
        }
        if io_mode
            == (IoMode::ChangeOfState {
                acknowledged: true,
                produce: false,
            })
        {
            assert!(
                frames
                    .iter()
                    .any(|(from_dut, f)| !from_dut && f.id() == g2_id(DUT_MAC, 2)),
                "acked COS must trigger MsgID 2 ACK from IoScanner"
            );
        }
    }
}

#[test]
fn tier2_f07_poll_command_ignored_while_configuring() {
    // Vol. 3 Ed. 1.16 §3-5.2: Poll RX is ignored while Connection Instance 2 is Configuring (1).
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);

    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x0e, 5, 2, 1]).data(),
        &[MASTER_MAC, 0x8e, 1]
    );
    h.inject(g2_id(DUT_MAC, 5), &[0x12, 0x34]).unwrap();
    assert!(h.dut.pending_tx().is_none());
    assert_eq!(h.plant.borrow().output_writes, 0);
}

#[test]
fn tier2_f07_poll_wdt_expiration_timed_out_and_identity_extended_status() {
    // Vol. 3 Ed. 1.16 §3-5.2, Vol. 1 §5A-2.3.5:
    // Initial pre-consumption WDT is max(4*EPR, 10_000) ms; subsequent WDT is 4*EPR.
    // Expiry -> Connection State 4 (Timed_Out) and Identity Extended Status = 2.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    h.set_poll_epr(MASTER_MAC, 100);

    // Pre-consumption WDT: 9,999 ms -> still Established (3)
    h.advance_ms(9_999);
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x0e, 5, 2, 1]).data(),
        &[MASTER_MAC, 0x8e, 3]
    );
    // 1 more ms -> 10,000 ms -> TimedOut (4), Identity status bits 7..4 == 2
    h.advance_ms(1);
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x0e, 5, 2, 1]).data(),
        &[MASTER_MAC, 0x8e, 4]
    );
    let id_status = h.exchange_explicit(MASTER_MAC, &[0x0e, 1, 1, 5]);
    let status_word = u16::from_le_bytes([id_status.data()[2], id_status.data()[3]]);
    assert_eq!(
        (status_word >> 4) & 0x0f,
        2,
        "Identity Extended Status must be 2"
    );

    // Active Poll WDT = 4 * EPR = 400 ms on fresh harness
    let mut h2 = DutHarness::new(DUT_MAC);
    h2.bring_online();
    h2.allocate_explicit_poll(MASTER_MAC);
    h2.set_poll_epr(MASTER_MAC, 100);
    h2.inject(g2_id(DUT_MAC, 5), &[0x11, 0x22]).unwrap();
    assert!(h2.pop_tx().is_some());

    h2.advance_ms(399);
    assert_eq!(
        h2.exchange_explicit(MASTER_MAC, &[0x0e, 5, 2, 1]).data(),
        &[MASTER_MAC, 0x8e, 3]
    );
    h2.advance_ms(1);
    assert_eq!(
        h2.exchange_explicit(MASTER_MAC, &[0x0e, 5, 2, 1]).data(),
        &[MASTER_MAC, 0x8e, 4]
    );
    assert_eq!(h2.plant.borrow().io_closed.len(), 1);
    h2.inject(g2_id(DUT_MAC, 5), &[0x33, 0x44]).unwrap();
    assert!(
        h2.dut.pending_tx().is_none(),
        "TimedOut Poll ignores further Poll RX"
    );
}

#[test]
fn tier2_f07_bad_io_frag_sequence_and_oversized_poll_ignored() {
    // Vol. 3 Ed. 1.16 §2-9.2: Oversized Poll RX (> output_size) and bad I/O fragment
    // sequences (middle without first, wrong count) are silently ignored.
    // Part A: Oversized unfragmented Poll RX (> 2B on Asm 7)
    let mut h1 = DutHarness::with_poll(DUT_MAC, emfc_poll_asm_2_7());
    h1.bring_online();
    h1.allocate_explicit_poll(MASTER_MAC);
    h1.set_poll_epr(MASTER_MAC, 100);
    h1.inject(g2_id(DUT_MAC, 5), &[1, 2, 3]).unwrap();
    assert!(h1.dut.pending_tx().is_none());
    assert_eq!(h1.plant.borrow().output_writes, 0);

    // Part B: >8B Poll RX fragmentation (12B Asm 100/101) bad sequences
    let mut h2 = DutHarness::with_poll(
        DUT_MAC,
        PollConfig {
            input_instance: ASM_TEST_IN_12B,
            output_instance: ASM_TEST_OUT_12B,
            input_size: 12,
            output_size: 12,
        },
    );
    h2.bring_online();
    h2.allocate_explicit_poll(MASTER_MAC);
    h2.set_poll_epr(MASTER_MAC, 100);

    // Middle fragment 0x41 without first 0x00 -> ignored
    h2.inject(g2_id(DUT_MAC, 5), &[0x41, 1, 2, 3, 4, 5, 6, 7])
        .unwrap();
    assert!(h2.dut.pending_tx().is_none());

    // Start 0x00 then wrong count 0x82 (expects 1) -> ignored and reassembly reset
    h2.inject(g2_id(DUT_MAC, 5), &[0x00, 1, 2, 3, 4, 5, 6, 7])
        .unwrap();
    h2.inject(g2_id(DUT_MAC, 5), &[0x82, 8, 9, 10, 11, 12])
        .unwrap();
    assert!(h2.dut.pending_tx().is_none());
    assert_eq!(h2.plant.borrow().output_writes, 0);
}

#[test]
fn tier2_f07_invalid_epr_and_attribute_set_returns_0x09() {
    // Vol. 3 Ed. 1.16 §3-5.2: Invalid EPR / attribute set returns 0x09 (InvalidAttributeValue):
    // 1) COS/Cyclic 0x05/4/9 < PIT (0x05/4/17) -> 0x94 0x09 0x11
    // 2) Multicast 0x05/5/9 before consumed_id (0x05/5/5) set -> 0x94 0x09 0x05
    // 3) Poll 0x05/2/9 when validate_io_assemblies rejects -> 0x94 0x09 0x0e|0x10
    let mut h = DutHarness::new(DUT_MAC);
    h.dut
        .configure_predefined(
            PredefinedConnection::ChangeOfState,
            PollConfig {
                input_instance: 2,
                output_instance: 0,
                input_size: 3,
                output_size: 0,
            },
        )
        .unwrap();
    h.dut
        .configure_predefined(
            PredefinedConnection::MulticastPoll,
            PollConfig {
                input_instance: 2,
                output_instance: 7,
                input_size: 3,
                output_size: 2,
            },
        )
        .unwrap();
    h.bring_online();

    // Allocate Explicit + COS (0x11) + Multicast (0x08) = 0x19 (or Poll separately)
    assert_eq!(
        h.exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, 0x1b, MASTER_MAC])
            .data(),
        &[MASTER_MAC, 0xcb, 0x00]
    );

    // 1) Set PIT (0x05/4/17) = 100 ms, then set EPR (0x05/4/9) = 50 ms < PIT -> 0x94 09 11
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x10, 5, 4, 17, 100, 0])
            .data(),
        &[MASTER_MAC, 0x90, 100, 0]
    );
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x10, 5, 4, 9, 50, 0])
            .data(),
        &[MASTER_MAC, 0x94, 0x09, 17]
    );

    // 2) Set Multicast EPR (0x05/5/9) without consumed_id -> 0x94 09 05
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x10, 5, 5, 9, 100, 0])
            .data(),
        &[MASTER_MAC, 0x94, 0x09, 5]
    );

    // 3) Set Poll EPR (0x05/2/9) when dictionary.validate_io_assemblies rejects -> 0x94 09 ..
    h.plant.borrow_mut().reject_io_validation = true;
    let poll_err = h.exchange_explicit(MASTER_MAC, &[0x10, 5, 2, 9, 100, 0]);
    assert_eq!(poll_err.data()[1], 0x94);
    assert_eq!(poll_err.data()[2], 0x09);
}

#[test]
fn tier2_f07_duplicate_io_frag_ignored_and_zero_len_poll_idle() {
    // Vol. 3 Ed. 1.16 §§2-9.2, 3-8:
    // - Zero-length Poll ([] for <=8B, [0x3f] for >8B) acts as Idle: retains prior output & responds.
    // - Duplicate final/middle I/O fragments on >8B Poll output are silently ignored.
    // Part A: <=8B zero-length Poll idle
    let mut h1 = DutHarness::with_poll(DUT_MAC, emfc_poll_asm_2_7());
    h1.bring_online();
    h1.allocate_explicit_poll(MASTER_MAC);
    h1.set_poll_epr(MASTER_MAC, 100);
    h1.inject(g2_id(DUT_MAC, 5), &[0x78, 0x56]).unwrap();
    assert!(h1.pop_tx().is_some());
    assert_eq!(h1.plant.borrow().setpoint_int, 0x5678);
    assert_eq!(h1.plant.borrow().output_writes, 1);

    h1.inject(g2_id(DUT_MAC, 5), &[]).unwrap();
    let idle_rsp = h1.pop_tx().expect("idle Poll still produces input");
    assert_eq!(idle_rsp.data().len(), 3);
    assert_eq!(h1.plant.borrow().setpoint_int, 0x5678);
    assert_eq!(
        h1.plant.borrow().output_writes,
        1,
        "idle must not write output"
    );

    // Part B: >8B Poll (12B) idle [0x3f] + duplicate final/middle I/O fragments ignored
    let mut h2 = DutHarness::with_poll(
        DUT_MAC,
        PollConfig {
            input_instance: ASM_TEST_IN_12B,
            output_instance: ASM_TEST_OUT_12B,
            input_size: 12,
            output_size: 12,
        },
    );
    h2.bring_online();
    h2.allocate_explicit_poll(MASTER_MAC);
    h2.set_poll_epr(MASTER_MAC, 100);

    let mut frag = IoFragmenter::new();
    let f0 = frag
        .next_frame(g2_id(DUT_MAC, 5), &[0x42; 12])
        .unwrap()
        .unwrap();
    let f1 = frag
        .next_frame(g2_id(DUT_MAC, 5), &[0x42; 12])
        .unwrap()
        .unwrap();
    h2.dut.on_frame(&f0).unwrap();
    h2.dut.on_frame(&f1).unwrap();
    assert_eq!(h2.drain_tx().len(), 2);
    assert_eq!(h2.plant.borrow().output_writes, 1);
    assert_eq!(h2.plant.borrow().asm100_out, [0x42; 12]);

    // Duplicate final fragment ignored
    h2.dut.on_frame(&f1).unwrap();
    assert!(h2.dut.pending_tx().is_none());
    assert_eq!(h2.plant.borrow().output_writes, 1);

    // Zero-length >8B Poll idle ([0x3f]) produces 12B input without modifying outputs
    h2.inject(g2_id(DUT_MAC, 5), &[0x3f]).unwrap();
    assert_eq!(h2.drain_tx().len(), 2);
    assert_eq!(h2.plant.borrow().output_writes, 1);
    assert_eq!(h2.plant.borrow().asm100_out, [0x42; 12]);

    // Duplicate middle fragment sequence without prior overflow:
    // 0x00 (4B) + 0x41 (4B) = 8B <= 12B keeps reassembly active, then duplicate 0x41 hits
    // duplicate-middle-fragment check and resets, so trailing 0x82 (4B) is also ignored.
    h2.inject(g2_id(DUT_MAC, 5), &[0x00, 1, 2, 3, 4])
        .expect("first 4B fragment accepted");
    h2.inject(g2_id(DUT_MAC, 5), &[0x41, 5, 6, 7, 8])
        .expect("middle 4B fragment accepted");
    h2.inject(g2_id(DUT_MAC, 5), &[0x41, 5, 6, 7, 8])
        .expect("duplicate middle fragment ignored");
    h2.inject(g2_id(DUT_MAC, 5), &[0x82, 9, 10, 11, 12])
        .expect("trailing final fragment after reset ignored");
    assert!(h2.dut.pending_tx().is_none());
    assert_eq!(h2.plant.borrow().output_writes, 1);
    assert_eq!(h2.plant.borrow().asm100_out, [0x42; 12]);
}
