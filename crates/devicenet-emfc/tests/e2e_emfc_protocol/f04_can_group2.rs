//! Feature #4 — CAN 11-bit ID Groups & Group 2 Only Filtering.
//!
//! References:
//! - `DeviceNet` Vol. 3 Ed. 1.16 §2-2 (CAN 11-bit Identifier Groups 1, 2, 3)
//! - `DeviceNet` Vol. 3 Ed. 1.16 §3-5, §3-14, §3-15 (Predefined Master/Slave, Group 2 Only, Admission)
//! - `DeviceNet` PCTS §3.0 (Group 2 Only Server & Unconnected Explicit)

use devicenet_core::protocol::AllocationChoice;
use devicenet_core::{CipError, MessageBodyFormat, Node, Request, TxCompletion, TxOutcome};
use devicenet_device::{DeviceMode, PredefinedConnection};
use devicenet_emfc::cip_semiconductor_objects::{IntInputs, IntOutputCommand};
use devicenet_emfc::{
    DEFAULT_POLL_MAPPING, DeviceCapabilities, DeviceConfig, EmfcDevice, NoStorage, ProductIdentity,
    SemiconductorDevice, identity, new_device,
};
use devicenet_host::io::{AckPolicy, IoChannelConfig, TriggerDirection};
use devicenet_host::scanner::{PeerConfig, PeerStatus, Scanner};
use devicenet_host::{
    Group2Admission, Group2Client, Group2Outcome, Group2Prequalified, Group2State, LinkState,
    PollSizes,
};

use crate::harness::{
    ALT_MASTER_MAC, DEVICE_TYPE_EMFC, DUT_MAC, DutHarness, MASTER_MAC, VENDOR_ID, g1_cos_cyclic_id,
    g1_multicast_rsp_id, g1_poll_rsp_id, g1_strobe_rsp_id, g2_id, io_mapping, mac, ucmm_req_id,
};

#[test]
fn tier1_f04_group2_msgid_3_4_5_6_7_wire_routing_and_framing() {
    // Vol. 3 Ed. 1.16 §§2-2.2, 3-5, 3-14: Group 2 MsgIDs 3, 4, 5, 6, 7 for DUT MAC 2.
    let mut h = DutHarness::new(DUT_MAC);
    assert_eq!(h.dut.mode(), DeviceMode::Group2Only);

    // MsgID 7: Duplicate MAC ID Check (0x407 | (2 << 3) = 0x417)
    let dup = h.bring_online();
    assert_eq!(dup[0].id().raw(), g2_id(DUT_MAC, 7));
    assert_eq!(dup[0].id().raw(), 0x417);
    assert_eq!(dup[0].data().len(), 7);

    // MsgID 6: Unconnected Group 2 Explicit Allocate -> MsgID 3 response (0x416 -> 0x413)
    let alloc_rsp = h.exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, 0x03, MASTER_MAC]);
    assert_eq!(alloc_rsp.id().raw(), g2_id(DUT_MAC, 3));
    assert_eq!(alloc_rsp.id().raw(), 0x413);
    assert_eq!(alloc_rsp.data(), &[MASTER_MAC, 0xcb, 0x00]);

    // MsgID 4: Connected Explicit Request -> MsgID 3 response (0x414 -> 0x413)
    let get_vendor = h.exchange_explicit(MASTER_MAC, &[0x0e, 1, 1, 1]);
    assert_eq!(get_vendor.id().raw(), g2_id(DUT_MAC, 3));
    let [v_lo, v_hi] = VENDOR_ID.to_le_bytes();
    assert_eq!(get_vendor.data(), &[MASTER_MAC, 0x8e, v_lo, v_hi]);

    // Establish Poll (0x05/2/9 EPR = 100 ms) via MsgID 4
    h.set_poll_epr(MASTER_MAC, 100);

    // MsgID 5: Poll Command (0x415) -> Group 1 MsgID 15 Poll Response (0x3C2)
    h.inject(g2_id(DUT_MAC, 5), &[0x2a, 0x01])
        .expect("MsgID 5 Poll accepted");
    let poll_rsp = h.pop_tx().expect("Poll Response emitted on MsgID 15");
    assert_eq!(poll_rsp.id().raw(), g1_poll_rsp_id(DUT_MAC));
    assert_eq!(poll_rsp.id().raw(), 0x3c2);
    assert_eq!(poll_rsp.data().len(), 3);
}

#[test]
fn tier1_f04_group1_msgid_15_and_12_13_14_when_configured() {
    // Vol. 3 Ed. 1.16 §§2-2.1, 3-5, 3-10..3-13: Group 1 MsgIDs 15, 14, 13, 12.
    let mut h = DutHarness::new(DUT_MAC);
    h.dut
        .configure_predefined(PredefinedConnection::BitStrobe, io_mapping(2, 3, 0, 0))
        .expect("configure Bit-Strobe");
    h.dut
        .configure_predefined(PredefinedConnection::MulticastPoll, io_mapping(2, 3, 7, 2))
        .expect("configure Multicast Poll");
    h.dut
        .configure_predefined(PredefinedConnection::ChangeOfState, io_mapping(2, 3, 0, 0))
        .expect("configure COS");

    h.bring_online();

    // Allocate Explicit (0x01) + Poll (0x02) + Bit-Strobe (0x04) + Multicast (0x08) + COS (0x10)
    let alloc = h.exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, 0x1f, MASTER_MAC]);
    assert_eq!(alloc.data(), &[MASTER_MAC, 0xcb, 0x00]);

    // Set Multicast Consumed ID (0x401 | (MASTER_MAC << 3) = 0x409) and EPR for instances 2,3,4,5
    let [cid_lo, cid_hi] = g2_id(MASTER_MAC, 1).to_le_bytes();
    assert_eq!(
        h.exchange_explicit(MASTER_MAC, &[0x10, 5, 5, 5, cid_lo, cid_hi])
            .data(),
        &[MASTER_MAC, 0x90]
    );
    for inst in [2u8, 3, 4, 5] {
        let rsp = h.exchange_explicit(MASTER_MAC, &[0x10, 5, inst, 9, 100, 0]);
        assert_eq!(rsp.data(), &[MASTER_MAC, 0x90, 100, 0]);
        // Setting EPR on COS instance 4 also queues an initial COS producer frame on MsgID 13.
        let extra = h.drain_tx();
        if inst == 4 {
            assert!(
                extra
                    .iter()
                    .any(|f| f.id().raw() == g1_cos_cyclic_id(DUT_MAC)),
                "expected initial COS production on MsgID 13 ({:#05x}), got {extra:?}",
                g1_cos_cyclic_id(DUT_MAC)
            );
        }
    }
    // ACK the COS frame so producer is clear.
    h.inject(g2_id(DUT_MAC, 2), &[]).expect("COS ACK accepted");

    // MsgID 15: Poll Response (0x3C0 | MAC)
    h.inject(g2_id(DUT_MAC, 5), &[0x10, 0x00]).expect("Poll RX");
    let poll_rsp = h.pop_tx().expect("Poll TX");
    assert_eq!(poll_rsp.id().raw(), g1_poll_rsp_id(DUT_MAC));
    assert_eq!(poll_rsp.data(), &[0x01, 0x34, 0x12]);
    assert_eq!(h.plant.borrow().setpoint_int, 0x0010);

    // MsgID 14: Bit-Strobe Response (0x380 | MAC)
    h.inject(g2_id(MASTER_MAC, 0), &[0u8; 8])
        .expect("Bit-Strobe RX");
    let strobe_rsp = h.pop_tx().expect("Bit-Strobe TX");
    assert_eq!(strobe_rsp.id().raw(), g1_strobe_rsp_id(DUT_MAC));
    assert_eq!(strobe_rsp.data(), &[0x01, 0x34, 0x12]);

    // MsgID 12: Multicast Poll Response (0x300 | MAC)
    h.inject(g2_id(MASTER_MAC, 1), &[0x20, 0x00])
        .expect("Multicast RX");
    let mcast_rsp = h.pop_tx().expect("Multicast TX");
    assert_eq!(mcast_rsp.id().raw(), g1_multicast_rsp_id(DUT_MAC));
    assert_eq!(mcast_rsp.data(), &[0x01, 0x34, 0x12]);
    assert_eq!(h.plant.borrow().setpoint_int, 0x0020);

    // MsgID 13: COS Producer on dirty notification (0x340 | MAC)
    h.plant.borrow_mut().flow_int = 0x5555;
    h.dut.notify_cos_dirty();
    let cos_tx = h.pop_tx().expect("COS dirty TX");
    assert_eq!(cos_tx.id().raw(), g1_cos_cyclic_id(DUT_MAC));
    assert_eq!(cos_tx.data(), &[0x01, 0x55, 0x55]);
}

#[test]
fn tier1_f04_group2_explicit_and_poll_can_id_calculation_across_mac_boundaries() {
    // Vol. 3 Ed. 1.16 §2-2.1, §2-2.2: test full 0..=63 MAC range (0, 1, 21, 63).
    for (dut_mac, master_mac) in [(0u8, 1u8), (1, 2), (21, 1), (63, 1)] {
        let mut h = DutHarness::new(dut_mac);
        let dup = h.bring_online();
        assert_eq!(
            dup[0].id().raw(),
            0x400 | (u16::from(dut_mac) << 3) | 7,
            "DupMAC ID mismatch for MAC {dut_mac}"
        );

        let alloc = h.exchange_msg6(master_mac, 0x4b, &[3, 1, 0x03, master_mac]);
        assert_eq!(alloc.id().raw(), 0x400 | (u16::from(dut_mac) << 3) | 3);
        assert_eq!(alloc.data(), &[master_mac, 0xcb, 0x00]);

        let explicit = h.exchange_explicit(master_mac, &[0x0e, 1, 1, 2]);
        assert_eq!(explicit.id().raw(), 0x400 | (u16::from(dut_mac) << 3) | 3);
        let [dt_lo, dt_hi] = DEVICE_TYPE_EMFC.to_le_bytes();
        assert_eq!(explicit.data(), &[master_mac, 0x8e, dt_lo, dt_hi]);

        h.set_poll_epr(master_mac, 100);
        h.inject(0x400 | (u16::from(dut_mac) << 3) | 5, &[0x11, 0x22])
            .expect("Poll RX");
        let poll_rsp = h.pop_tx().expect("Poll TX");
        assert_eq!(
            poll_rsp.id().raw(),
            0x3c0 | u16::from(dut_mac),
            "Poll Rsp ID mismatch for MAC {dut_mac}"
        );
    }
}

#[test]
fn tier1_f04_msgid6_valid_allocate_and_release_routing_and_body_format() {
    // Vol. 3 Ed. 1.16 §3-5.1.3, §3-5.2, §3-14: Allocate 0x4B returns [hdr, 0xCB, format=0],
    // updates 0x03/1/5 Allocation Information, and Release 0x4C returns [hdr, 0xCC] and clears it.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();

    // Allocate Explicit + Poll (0x03)
    let alloc = h.exchange_msg6(MASTER_MAC | 0x40, 0x4b, &[3, 1, 0x03, MASTER_MAC]);
    assert_eq!(alloc.id().raw(), g2_id(DUT_MAC, 3));
    assert_eq!(alloc.data(), &[MASTER_MAC | 0x40, 0xcb, 0x00]);

    // Check DeviceNet Object Allocation Info (0x03/1/5): [choice=0x03, master_mac]
    let info = h.exchange_explicit(MASTER_MAC, &[0x0e, 3, 1, 5]);
    assert_eq!(info.data(), &[MASTER_MAC, 0x8e, 0x03, MASTER_MAC]);

    // Release Poll only (0x02) -> Explicit still works
    let rel_poll = h.exchange_msg6(MASTER_MAC, 0x4c, &[3, 1, 0x02]);
    assert_eq!(rel_poll.data(), &[MASTER_MAC, 0xcc]);

    let info_after = h.exchange_explicit(MASTER_MAC, &[0x0e, 3, 1, 5]);
    assert_eq!(info_after.data(), &[MASTER_MAC, 0x8e, 0x01, MASTER_MAC]);

    // Release Explicit (0x01) -> MsgID 4 is now closed and silently ignored
    let rel_exp = h.exchange_msg6(MASTER_MAC, 0x4c, &[3, 1, 0x01]);
    assert_eq!(rel_exp.data(), &[MASTER_MAC, 0xcc]);

    h.inject(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x0e, 1, 1, 1])
        .expect("unowned MsgID 4 does not fault");
    assert!(
        h.dut.pending_tx().is_none(),
        "MsgID 4 must be silent after Explicit release"
    );
}

fn read_identity_u16(h: &mut DutHarness, client: &mut Group2Client<64, 16>, attr: u16) -> [u8; 2] {
    client
        .explicit(Request::get_attribute(1, 1, attr))
        .expect("queue explicit");
    h.pump_with_peer(client);
    let mut buf = [0u8; 64];
    let rsp = client
        .take_result(&mut buf)
        .expect("no Group2Error on Identity read")
        .expect("Identity response ready");
    assert_eq!(
        rsp,
        Group2Outcome::Explicit {
            service: 0x8e,
            len: 2,
        },
        "Identity GET must return 2-byte explicit reply"
    );
    [buf[0], buf[1]]
}

#[test]
fn tier1_f04_group2_admission_and_client_interoperable_over_virtual_bus() {
    // Vol. 3 Ed. 1.16 §3-15.1: Group2Admission probes UCMM twice -> Group2Only ignores ->
    // Group2Client allocates Explicit+Poll, reads EMFC Identity, sets EPR, polls, and releases.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();

    let mut admission =
        Group2Admission::new(mac(MASTER_MAC), mac(DUT_MAC)).expect("create Group2Admission");
    let frames = h.run_with_peer_for(&mut admission, 2_100);
    // Only the master should have transmitted (2x UCMM Open on 0x781); DUT stays silent.
    let open_tx_count = frames
        .iter()
        .filter(|(from_dut, f)| !from_dut && f.id().raw() == ucmm_req_id(MASTER_MAC))
        .count();
    assert_eq!(open_tx_count, 2);
    assert!(
        frames.iter().all(|(from_dut, _)| !from_dut),
        "Group 2 Only DUT must never reply to Group 3 UCMM Open"
    );
    let proof = admission
        .take_result()
        .expect("admission completed")
        .expect("Group 2 Only admission succeeded");

    let mut client = Group2Client::<64, 16>::allocate(proof);
    h.pump_with_peer(&mut client);
    let mut buf = [0u8; 64];
    let alloc_rsp = client
        .take_result(&mut buf)
        .expect("no Group2Error")
        .expect("Allocate response");
    assert_eq!(
        alloc_rsp,
        Group2Outcome::Allocated {
            format: MessageBodyFormat::EightEight,
            raw_format: 0x00,
        }
    );

    // Explicit GET Identity Vendor ID (0x01/1/1) & Device Type (0x01/1/2)
    assert_eq!(
        read_identity_u16(&mut h, &mut client, 1),
        VENDOR_ID.to_le_bytes()
    );
    assert_eq!(
        read_identity_u16(&mut h, &mut client, 2),
        DEVICE_TYPE_EMFC.to_le_bytes()
    );

    // Configure Poll EPR & exchange Poll I/O
    client.configure_poll(100).expect("queue EPR set");
    h.pump_with_peer(&mut client);
    assert_eq!(
        client
            .take_result(&mut buf)
            .expect("no Group2Error on EPR set")
            .expect("EPR set response ready"),
        Group2Outcome::Explicit {
            service: 0x90,
            len: 2,
        }
    );

    client
        .set_poll_sizes(PollSizes {
            input: 3,
            output: 2,
        })
        .expect("set poll sizes");
    client.poll(&[0x34, 0x12]).expect("queue Poll");
    h.pump_with_peer(&mut client);
    let poll_rsp = client
        .take_result(&mut buf)
        .expect("no Group2Error on Poll")
        .expect("Poll response ready");
    assert_eq!(poll_rsp, Group2Outcome::Poll { len: 3 });
    assert_eq!(h.plant.borrow().setpoint_int, 0x1234);

    // Release
    client.release().expect("queue release");
    h.pump_with_peer(&mut client);
    assert_eq!(
        client
            .take_result(&mut buf)
            .expect("no Group2Error on release")
            .expect("release response ready"),
        Group2Outcome::Released
    );
    assert_eq!(client.state(), Group2State::Closed);
}

#[test]
fn tier2_f04_group3_ucmm_frames_silently_ignored() {
    // Vol. 3 Ed. 1.16 §3-14: Group 2 Only devices have no UCMM port and ignore 0x780..=0x7FF.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();

    for id in [
        ucmm_req_id(MASTER_MAC),
        ucmm_req_id(0),
        ucmm_req_id(63),
        0x7bf,
        0x7ff,
    ] {
        h.inject(id, &[DUT_MAC, 0x4b, 2, 0x30])
            .expect("UCMM Open probe ignored");
        assert!(
            h.dut.pending_tx().is_none(),
            "Group 3 frame {id:#05x} must not elicit a response"
        );
    }
    h.inject(ucmm_req_id(MASTER_MAC), &[DUT_MAC, 0x4c, 1, 0])
        .expect("UCMM Close probe ignored");
    assert!(h.dut.pending_tx().is_none());
}

#[test]
fn tier2_f04_msgid6_wrong_service_class_instance_bad_format_returns_94_02_03() {
    // Vol. 3 Ed. 1.16 §3-14, DeviceNet PCTS §3.0: Group 2 MsgID 6 only allows
    // services 0x4B/0x4C on Class 0x03 Instance 0x01 in 8/8 format; else 0x94 02 03.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();

    let cases: &[&[u8]] = &[
        // Wrong service on 0x03/1
        &[MASTER_MAC, 0x0e, 3, 1, 1],
        &[MASTER_MAC, 0x10, 3, 1, 3, 1],
        &[MASTER_MAC, 0x01, 3, 1],
        // Wrong class (!= 0x03) with 0x4B or 0x4C
        &[MASTER_MAC, 0x4b, 1, 1, 0x03, MASTER_MAC],
        &[MASTER_MAC, 0x4c, 5, 1, 0x03],
        // Wrong instance (!= 0x01) with 0x4B or 0x4C
        &[MASTER_MAC, 0x4b, 3, 2, 0x03, MASTER_MAC],
        &[MASTER_MAC, 0x4c, 3, 0, 0x03],
        // Bad format (16/16 encoded path `[0x03, 0x00, 0x01, 0x00]` decoded as 8/8 -> inst=0)
        &[MASTER_MAC, 0x4b, 0x03, 0x00, 0x01, 0x00, 0x03, MASTER_MAC],
    ];

    for payload in cases {
        h.inject(g2_id(DUT_MAC, 6), payload)
            .expect("MsgID 6 negative frame handled");
        let rsp = h
            .pop_tx()
            .unwrap_or_else(|| panic!("expected 0x94 02 03 for {payload:02x?}"));
        assert_eq!(rsp.id().raw(), g2_id(DUT_MAC, 3));
        assert_eq!(
            rsp.data(),
            &[MASTER_MAC, 0x94, 0x02, 0x03],
            "payload {payload:02x?} produced unexpected error {:?}",
            rsp.data()
        );
    }

    // Truncated MsgID 6 path (missing class/instance) -> 0x94 0x13 0xff (NotEnoughData)
    for trunc in [&[MASTER_MAC, 0x4b][..], &[MASTER_MAC, 0x4b, 3][..]] {
        h.inject(g2_id(DUT_MAC, 6), trunc)
            .expect("MsgID 6 truncated frame handled");
        let rsp = h
            .pop_tx()
            .unwrap_or_else(|| panic!("expected 0x94 13 ff for {trunc:02x?}"));
        assert_eq!(rsp.id().raw(), g2_id(DUT_MAC, 3));
        assert_eq!(rsp.data(), &[MASTER_MAC, 0x94, 0x13, 0xff]);
    }

    // MsgID 6 with Frag bit 0x80 set -> silently ignored (No_Response)
    h.inject(
        g2_id(DUT_MAC, 6),
        &[0x80 | MASTER_MAC, 0x00, 0x4b, 0x03, 0x01, 0x01, MASTER_MAC],
    )
    .expect("MsgID 6 frag-bit frame handled");
    assert!(
        h.dut.pending_tx().is_none(),
        "MsgID 6 with Frag bit 0x80 must be silently ignored"
    );
}

#[test]
fn tier2_f04_wrong_mac_id_frames_silently_ignored() {
    // Vol. 3 Ed. 1.16 §2-2, §3-5: Frames addressed to other MACs or from wrong master MAC are ignored.
    let mut h = DutHarness::new(DUT_MAC);
    h.bring_online();
    h.allocate_explicit_poll(MASTER_MAC);
    h.set_poll_epr(MASTER_MAC, 100);

    // Group 2 MsgID 6, 4, 5 for other DUT MACs (0, 1, 3, 63)
    for other_mac in [0u8, 1, 3, 63] {
        h.inject(
            g2_id(other_mac, 6),
            &[MASTER_MAC, 0x4b, 3, 1, 0x03, MASTER_MAC],
        )
        .unwrap();
        h.inject(g2_id(other_mac, 4), &[MASTER_MAC, 0x0e, 1, 1, 1])
            .unwrap();
        h.inject(g2_id(other_mac, 5), &[0x01, 0x02]).unwrap();
        assert!(
            h.dut.pending_tx().is_none(),
            "other MAC {other_mac} must be ignored"
        );
    }

    // Group 1 frames targeting other devices or our own TX IDs
    h.inject(g1_poll_rsp_id(DUT_MAC), &[1, 2, 3]).unwrap();
    h.inject(g1_poll_rsp_id(MASTER_MAC), &[1, 2, 3]).unwrap();
    assert!(h.dut.pending_tx().is_none());

    // MsgID 4 to DUT_MAC but with wrong source MAC in header byte (ALT_MASTER_MAC instead of MASTER_MAC)
    h.inject(g2_id(DUT_MAC, 4), &[ALT_MASTER_MAC, 0x0e, 1, 1, 1])
        .unwrap();
    assert!(
        h.dut.pending_tx().is_none(),
        "MsgID 4 from non-owner master MAC must be silently ignored"
    );
}

#[test]
fn tier2_f04_invalid_allocation_choices_and_master_conflicts() {
    // Vol. 3 Ed. 1.16 §3-5.2, Table 3-5.5: allocation validation and master conflict codes.
    let mut h = DutHarness::new(DUT_MAC);
    // Enable COS & Cyclic endpoints so bit-level COS+Cyclic conflict (0x31 -> 0x09 02) is tested
    // rather than unsupported-feature rejection (0x02 02).
    h.dut
        .configure_predefined(PredefinedConnection::ChangeOfState, io_mapping(2, 3, 0, 0))
        .expect("configure COS");
    h.dut
        .configure_predefined(PredefinedConnection::Cyclic, io_mapping(2, 3, 0, 0))
        .expect("configure Cyclic");
    h.bring_online();

    let unallocated_cases: &[(u8, [u8; 2], &str)] = &[
        (0x00, [0x09, 0x02], "zero allocation choice"),
        (0x81, [0x02, 0x02], "unsupported bit 7"),
        (0x31, [0x09, 0x02], "COS + Cyclic conflict"),
        (0x02, [0x09, 0x02], "I/O Poll without Explicit"),
        (0x43, [0x09, 0x02], "SUPPRESS_ACK without COS/Cyclic"),
    ];
    for &(choice, expected_err, label) in unallocated_cases {
        let rsp = h.exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, choice, MASTER_MAC]);
        assert_eq!(
            rsp.data(),
            &[MASTER_MAC, 0x94, expected_err[0], expected_err[1]],
            "{label}"
        );
    }

    // Allocate Explicit + Poll to MASTER_MAC
    h.allocate_explicit_poll(MASTER_MAC);

    // Already allocated (0x03 again from same master) -> 0x0B 02
    let dup_alloc = h.exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, 0x03, MASTER_MAC]);
    assert_eq!(dup_alloc.data(), &[MASTER_MAC, 0x94, 0x0b, 0x02]);

    // Second master conflict (ALT_MASTER_MAC tries to allocate) -> 0x0C 01
    let conflict = h.exchange_msg6(ALT_MASTER_MAC, 0x4b, &[3, 1, 0x01, ALT_MASTER_MAC]);
    assert_eq!(conflict.data(), &[ALT_MASTER_MAC, 0x94, 0x0c, 0x01]);

    // Non-owner Release (ALT_MASTER_MAC sends 0x4C while MASTER_MAC owns 0x03) ->
    // Success_Response [ALT_MASTER_MAC, 0xCC] per DeviceNet_PCTS §3.0 Step 6.9 (p. 35)
    let non_owner_rel = h.exchange_msg6(ALT_MASTER_MAC, 0x4c, &[3, 1, 0x03]);
    assert_eq!(non_owner_rel.id().raw(), g2_id(DUT_MAC, 3));
    assert_eq!(non_owner_rel.data(), &[ALT_MASTER_MAC, 0xcc]);

    // Subsequent Release is now unallocated -> 0x94 0B 02
    let after_rel = h.exchange_msg6(MASTER_MAC, 0x4c, &[3, 1, 0x03]);
    assert_eq!(after_rel.data(), &[MASTER_MAC, 0x94, 0x0b, 0x02]);
}

#[test]
fn tier2_f04_unallocated_release_and_io_before_allocation() {
    // Vol. 3 Ed. 1.16 §3-5.2: Release on unallocated connection returns 0x94 0B 02;
    // I/O commands before allocation are silently ignored.
    let mut h = DutHarness::new(DUT_MAC);
    h.dut
        .configure_predefined(PredefinedConnection::BitStrobe, io_mapping(2, 3, 0, 0))
        .expect("configure Bit-Strobe");
    h.dut
        .configure_predefined(PredefinedConnection::MulticastPoll, io_mapping(2, 3, 7, 2))
        .expect("configure Multicast");
    h.bring_online();

    // Release before any allocation -> 0x94 0B 02
    let rel_none = h.exchange_msg6(MASTER_MAC, 0x4c, &[3, 1, 0x01]);
    assert_eq!(rel_none.data(), &[MASTER_MAC, 0x94, 0x0b, 0x02]);

    // All I/O command frames before allocation are silently ignored
    h.inject(g2_id(DUT_MAC, 5), &[0x11, 0x22]).unwrap();
    h.inject(g2_id(MASTER_MAC, 0), &[0u8; 8]).unwrap();
    h.inject(g2_id(MASTER_MAC, 1), &[0x11, 0x22]).unwrap();
    h.inject(g2_id(DUT_MAC, 2), &[]).unwrap();
    assert!(h.dut.pending_tx().is_none());
    assert_eq!(h.plant.borrow().io_data_events, 0);

    // Allocate Explicit only (0x01), then attempt to Release Poll (0x02) -> 0x94 0B 02
    let alloc_exp = h.exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, 0x01, MASTER_MAC]);
    assert_eq!(alloc_exp.data(), &[MASTER_MAC, 0xcb, 0x00]);
    let rel_poll = h.exchange_msg6(MASTER_MAC, 0x4c, &[3, 1, 0x02]);
    assert_eq!(rel_poll.data(), &[MASTER_MAC, 0x94, 0x0b, 0x02]);
}

struct MinimalEmfc;

impl SemiconductorDevice for MinimalEmfc {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        Ok(IntInputs::default())
    }

    fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
        Ok(())
    }
}

fn new_online_emfc() -> EmfcDevice<MinimalEmfc, NoStorage, 64, 32> {
    let mut dev: EmfcDevice<MinimalEmfc, NoStorage, 64, 32> = new_device(
        DeviceConfig::group2_only(
            mac(DUT_MAC),
            identity(ProductIdentity {
                vendor_id: VENDOR_ID,
                product_code: 0x0027,
                major_revision: 1,
                minor_revision: 1,
                serial_number: 0x1234,
            }),
        ),
        MinimalEmfc,
        DeviceCapabilities::emfc(),
    );
    dev.configure_predefined(PredefinedConnection::ChangeOfState, DEFAULT_POLL_MAPPING)
        .expect("configure COS");
    dev.configure_predefined(PredefinedConnection::Cyclic, DEFAULT_POLL_MAPPING)
        .expect("configure Cyclic");
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    dev
}

fn pump_pair(a: &mut impl Node, b: &mut impl Node) {
    for _ in 0..128 {
        let mut progressed = false;
        while let Some(tx) = a.pending_tx() {
            let (tok, frame) = (tx.token, *tx.frame);
            assert_eq!(
                a.complete_tx(tok, TxOutcome::Sent),
                TxCompletion::Applied,
                "tx completion on node A must apply"
            );
            b.on_frame(&frame).expect("node B accepts frame");
            progressed = true;
        }
        while let Some(tx) = b.pending_tx() {
            let (tok, frame) = (tx.token, *tx.frame);
            assert_eq!(
                b.complete_tx(tok, TxOutcome::Sent),
                TxCompletion::Applied,
                "tx completion on node B must apply"
            );
            a.on_frame(&frame).expect("node A accepts frame");
            progressed = true;
        }
        if !progressed {
            break;
        }
    }
}

#[test]
fn tier1_f04_release_master_slave_strips_ack_suppress_with_group2_client_and_scanner() {
    // Vol. 3 Ed. 1.16 §3-5.3.1 Table 3-5.5: RELEASE_MASTER_SLAVE (0x4C) must clear
    // reserved bit 6 (ACK_SUPPRESS = 0x40) for COS | ACK_SUPPRESS and Cyclic | ACK_SUPPRESS.

    // 1. Group2Client with EXPLICIT | COS | ACK_SUPPRESS and EXPLICIT | CYCLIC | ACK_SUPPRESS.
    for event_choice in [AllocationChoice::COS, AllocationChoice::CYCLIC] {
        let mut dev = new_online_emfc();
        let proof = Group2Prequalified::assume(mac(MASTER_MAC), mac(DUT_MAC)).unwrap();
        let mut client = Group2Client::<64, 32>::allocate_set(
            proof,
            AllocationChoice::EXPLICIT | event_choice | AllocationChoice::ACK_SUPPRESS,
        )
        .unwrap();
        let mut out = [0u8; 32];
        pump_pair(&mut client, &mut dev);
        assert!(matches!(
            client.take_result(&mut out),
            Ok(Some(Group2Outcome::Allocated { .. }))
        ));

        client.release().unwrap();
        pump_pair(&mut client, &mut dev);
        assert_eq!(
            client.take_result(&mut out),
            Ok(Some(Group2Outcome::Released))
        );
    }

    // 2. Scanner with COS | ACK_SUPPRESS and Cyclic | ACK_SUPPRESS against EmfcDevice.
    for io_cfg in [
        IoChannelConfig::change_of_state(
            mac(DUT_MAC),
            AckPolicy::Unacknowledged,
            TriggerDirection::InputOnly,
            0,
            0,
            100,
        ),
        IoChannelConfig::cyclic(
            mac(DUT_MAC),
            AckPolicy::Unacknowledged,
            TriggerDirection::InputOnly,
            0,
            0,
            100,
        ),
    ] {
        let mut dev = new_online_emfc();
        let mut scanner = Scanner::<1, 1, 64, 32, 1, 0>::new(mac(MASTER_MAC));
        scanner.add(mac(DUT_MAC), PeerConfig::default()).unwrap();
        scanner.configure_io(io_cfg).unwrap();
        scanner.on_time(2_000);
        scanner.set_link_state(LinkState::Online).unwrap();

        let mut now = 2_000u64;
        for _ in 0..40 {
            pump_pair(&mut scanner, &mut dev);
            if scanner.status(mac(DUT_MAC)) == Some(PeerStatus::OnlineGroup2) {
                break;
            }
            now = scanner.next_deadline().unwrap().max(now + 1);
            scanner.on_time(now);
            dev.on_time(now);
        }
        assert_eq!(scanner.status(mac(DUT_MAC)), Some(PeerStatus::OnlineGroup2));

        scanner.remove(mac(DUT_MAC)).unwrap();
        pump_pair(&mut scanner, &mut dev);
        assert_eq!(scanner.status(mac(DUT_MAC)), None);
    }
}
