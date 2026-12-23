//! Feature #14 Tier 4 E2E Tests: Real-World Semiconductor EMFC Scenarios.

use cip_semiconductor_objects::{DataType, DeviceCapabilities, SupervisorState, ValveOverride};
use devicenet_core::{BaudRate, NetworkState};
use devicenet_host::scanner::{PeerConfig, PeerStatus, Scanner};
use devicenet_host::{Group2Admission, LinkState};

use crate::harness::{
    ALT_MASTER_MAC, CanBus, DUT_MAC, MASTER_MAC, TestNvStore, can_frame, g2_id, mac,
};

#[test]
fn tier4_s01_etch_chamber_cold_boot_to_closed_loop_flow_control() {
    // Cold boot DupMAC -> G2O Allocate -> Gas Cal -> Start -> Poll Out8 / In6 closed-loop flow.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.connect_poll(6, 8, 100);

    // Select Gas Cal 1 (N2) & start Supervisor.
    assert_eq!(bus.set_attr(0x31, 1, 35, &1u16.to_le_bytes()), Ok(vec![]));
    assert_eq!(bus.explicit(0x06, 0x30, 1, None, &[]), Ok((0x86, vec![])));
    assert_eq!(
        bus.get_attr(0x30, 1, 11),
        Ok(vec![SupervisorState::Executing as u8])
    );

    // Drive setpoint ramp via Poll Assembly 8 & verify closed-loop Assembly 6 feedback.
    for sp in [500i16, 1500, 3000] {
        let mut out = vec![ValveOverride::Normal as u8];
        out.extend_from_slice(&sp.to_le_bytes());
        let resp = bus.poll_once(&out);
        assert_eq!(resp.len(), 8);
        assert_eq!(i16::from_le_bytes([resp[1], resp[2]]), sp);
        assert_eq!(i16::from_le_bytes([resp[3], resp[4]]), sp);
        assert_eq!(resp[5], ValveOverride::Normal as u8);
        assert_eq!(i16::from_le_bytes([resp[6], resp[7]]), sp / 2);
    }
}

#[test]
fn tier4_s02_real_multivariable_control_and_fragmented_poll() {
    // REAL Assemblies 19/20 + fragmented 18 (14B) & 23 (13B) single-snapshot Poll.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    {
        let mut p = bus.plant_state.borrow_mut();
        p.pressure_real = 24.5;
        p.temperature_real = 35.25;
    }
    bus.connect_poll(18, 20, 100);

    let mut out20 = vec![ValveOverride::Normal as u8];
    out20.extend_from_slice(&75.5f32.to_le_bytes());
    let in18 = bus.poll_once(&out20);
    assert_eq!(in18.len(), 14);
    assert_eq!(&in18[1..5], &75.5f32.to_le_bytes());
    assert_eq!(&in18[5..9], &75.5f32.to_le_bytes());
    assert_eq!(in18[9], ValveOverride::Normal as u8);
    assert_eq!(&in18[10..14], &37.75f32.to_le_bytes());

    // Reconfigure Poll to multivariable Assembly 23 (13B) / 19 (4B) after release.
    bus.release_group2();
    bus.dut
        .select_poll(devicenet_core::IoAssemblyPair::new(Some(23), Some(19)))
        .unwrap();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    bus.client
        .as_mut()
        .unwrap()
        .set_poll_sizes(devicenet_host::PollSizes {
            input: 13,
            output: 4,
        })
        .unwrap();
    bus.configure_poll(100);

    let in23 = bus.poll_once(&18.75f32.to_le_bytes());
    assert_eq!(in23.len(), 13);
    assert_eq!(&in23[1..5], &18.75f32.to_le_bytes());
    assert_eq!(&in23[5..9], &24.5f32.to_le_bytes());
    assert_eq!(&in23[9..13], &35.25f32.to_le_bytes());
}

#[test]
fn tier4_s03_zero_gain_calibration_and_multi_gas_switching() {
    // 0x30 Idle -> 0x31 Zero_Adjust (0x4B) / Gain_Adjust (0x4C) -> 0x34 Get_All_Instances >= 5 -> switch 0x31/1/35.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(
        bus.get_attr(0x30, 1, 11),
        Ok(vec![SupervisorState::Idle as u8])
    );
    assert_eq!(bus.explicit(0x4b, 0x31, 1, None, &[]), Ok((0xcb, vec![])));
    assert_eq!(
        bus.explicit(0x4c, 0x31, 1, None, &[0, 0]),
        Ok((0xcc, vec![]))
    );

    let (svc, gas_list) = bus.explicit(0x4b, 0x34, 0, None, &[]).unwrap();
    assert_eq!(svc, 0xcb);
    assert!(u16::from_le_bytes([gas_list[0], gas_list[1]]) >= 5);

    for inst in [2u16, 4, 5] {
        assert_eq!(bus.set_attr(0x31, 1, 35, &inst.to_le_bytes()), Ok(vec![]));
        assert_eq!(bus.get_attr(0x31, 1, 35), Ok(inst.to_le_bytes().to_vec()));
    }
    assert_eq!(bus.get_attr(0x34, 5, 5), Ok(vec![3, b'S', b'F', b'6']));
}

#[test]
fn tier4_s04_emergency_abort_valve_safe_state_override_and_recovery() {
    // 0x30 Abort -> 0x32 Safe State -> Exception Alarm/Detail -> Recover -> Start -> Poll.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.connect_poll(6, 8, 100);

    assert_eq!(bus.explicit(0x06, 0x30, 1, None, &[]), Ok((0x86, vec![])));
    let _ = bus.poll_once(&[0, 0x88, 0x13]); // 5000

    assert_eq!(bus.explicit(0x4b, 0x30, 1, None, &[]), Ok((0xcb, vec![])));
    assert_eq!(
        bus.get_attr(0x32, 1, 5),
        Ok(vec![ValveOverride::Safe as u8])
    );
    // Table 5A-35.4: Abort injects a common alarm and a flow-control alarm.
    assert_eq!(bus.get_attr(0x30, 1, 12), Ok(vec![0x83]));
    assert_eq!(bus.get_attr(0x30, 1, 13), Ok(vec![2, 1, 0, 2, 8, 0, 1, 0]));

    // Output writes blocked while Aborted (0x10 Device_State_Conflict).
    assert_eq!(
        bus.set_attr(0x33, 1, 6, &100i16.to_le_bytes()),
        Err((0x10, 0xff))
    );

    // Recover -> Start -> Poll resumes normal control.
    assert_eq!(bus.explicit(0x4c, 0x30, 1, None, &[]), Ok((0xcc, vec![])));
    assert_eq!(bus.explicit(0x06, 0x30, 1, None, &[]), Ok((0x86, vec![])));
    let resumed = bus.poll_once(&[0, 0xe8, 0x03]);
    assert_eq!(resumed[0], 0);
    assert_eq!(i16::from_le_bytes([resumed[1], resumed[2]]), 1000);
}

#[test]
fn tier4_s05_concurrent_poll_fragmented_explicit_and_gt7f_malformed_resilience() {
    // Concurrent live Poll + fragmented Explicit inspection + >0x7F malformed frame silent drop.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.connect_poll(18, 20, 100);

    let mut out20 = vec![0u8];
    out20.extend_from_slice(&12.5f32.to_le_bytes());
    let p1 = bus.poll_once(&out20);
    assert_eq!(&p1[1..5], &12.5f32.to_le_bytes());

    // Fragmented explicit 0x34/0/0x4B & >0x7F drop & malformed MsgID 6 from alt master.
    let (_, gas_list) = bus.explicit(0x4b, 0x34, 0, None, &[]).unwrap();
    assert_eq!(gas_list.len(), 32);

    let drop_rsp = bus.send_raw_and_collect(
        can_frame(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x99, 1, 1, 1]),
        20,
    );
    assert!(drop_rsp.is_empty());

    let bad_msg6 = bus.send_raw_and_collect(
        can_frame(
            g2_id(DUT_MAC, 6),
            &[ALT_MASTER_MAC, 0x4b, 1, 1, 3, ALT_MASTER_MAC],
        ),
        10,
    );
    assert_eq!(bad_msg6.len(), 1);
    assert_eq!(bad_msg6[0].data(), &[ALT_MASTER_MAC, 0x94, 0x02, 0x03]);

    // Poll still intact after malformed noise.
    let p2 = bus.poll_once(&[]);
    assert_eq!(&p2[1..5], &12.5f32.to_le_bytes());
}

#[test]
fn tier4_s06_busoff_fault_storm_boi1_recovery_and_counters() {
    // Repeated Bus-Off with BOI=1 auto-recovers and increments 0x03/1/4; BOI=0 holds CommunicationFault.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.set_attr(0x03, 1, 3, &[1]), Ok(vec![]));

    for expected_cnt in 1u8..=3 {
        bus.dut.bus_off();
        assert_eq!(bus.dut.state(), NetworkState::Checking);
        assert_eq!(bus.dut.bus_off_counter(), expected_cnt);
        bus.bring_dut_online();
    }
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.get_attr(0x03, 1, 4), Ok(vec![3]));

    // Disable BOI -> Bus-Off holds CommunicationFault.
    assert_eq!(bus.set_attr(0x03, 1, 3, &[0]), Ok(vec![]));
    bus.dut.bus_off();
    assert_eq!(bus.dut.state(), NetworkState::CommunicationFault);
}

#[test]
fn tier4_s07_field_maintenance_reset_0_1_2_nv_lifecycle_and_tx_confirm() {
    // Reset 0/1/2 lifecycle, 0x85 arbitration-loss retry + TX confirm, DupMAC re-entry, NV persistence vs restore.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(bus.set_attr(0x03, 1, 3, &[1]), Ok(vec![]));
    assert_eq!(
        bus.set_attr(0x31, 1, 3, &[DataType::Real as u8]),
        Ok(vec![])
    );

    // Reset 0 retains NV.
    bus.reset_reply_arb_losses = 2;
    assert_eq!(bus.explicit(0x05, 0x01, 1, None, &[0]), Ok((0x85, vec![])));
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.get_attr(0x03, 1, 3), Ok(vec![1]));
    assert_eq!(bus.get_attr(0x31, 1, 3), Ok(vec![DataType::Real as u8]));

    // Reset 2 is Optional and unsupported here: must return 0x20 Invalid_Parameter
    // without resetting or clearing NV/comm parameters (CIP PCTS §4.1 Step 5.2).
    assert_eq!(
        bus.explicit(0x05, 0x01, 1, None, &[2]),
        Err((0x20, 0xff)),
        "unsupported Reset Type 2 must return 0x20 Invalid_Parameter"
    );
    assert_eq!(bus.dut.state(), NetworkState::Online);
    assert_eq!(bus.get_attr(0x03, 1, 3), Ok(vec![1]));
    assert_eq!(bus.get_attr(0x31, 1, 3), Ok(vec![DataType::Real as u8]));
    assert_eq!(bus.store.clear_count(), 0);

    // Reset 1 clears NV store completely after 0x85 TX confirm + DupMAC.
    bus.reset_reply_arb_losses = 1;
    assert_eq!(bus.explicit(0x05, 0x01, 1, None, &[1]), Ok((0x85, vec![])));
    assert_eq!(bus.dut.state(), NetworkState::Checking);
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.get_attr(0x03, 1, 3), Ok(vec![0]));
    assert_eq!(bus.get_attr(0x31, 1, 3), Ok(vec![DataType::Int as u8]));
    assert!(bus.store.clear_count() >= 1);
}

#[test]
fn tier4_s08_ct31_4_conformance_discovery_and_profile_audit_gauntlet() {
    // UCMM Group 3 (0x781) probe timeout -> Group 2 fallback -> MsgID 6 Allocate -> CProfileTest 0x01..=0xFF -> Poll -> Release.
    let mut bus = CanBus::with_baud_and_store(
        DUT_MAC,
        BaudRate::Baud500k,
        DeviceCapabilities::emfc().with_real(),
        TestNvStore::new(),
    );
    bus.dut
        .select_poll(devicenet_core::IoAssemblyPair::new(Some(2), Some(7)))
        .unwrap();
    bus.bring_dut_online();

    // 1. Group2Admission probes Group 3 UCMM (0x781) twice and qualifies Group 2 fallback.
    bus.admission = Some(Group2Admission::new(mac(MASTER_MAC), mac(DUT_MAC)).unwrap());
    bus.pump();
    bus.advance(1_000);
    bus.advance(1_000);
    let proof = bus
        .admission
        .as_mut()
        .unwrap()
        .take_result()
        .expect("admission finished")
        .expect("Group 2 fallback qualified");
    assert_eq!(
        (proof.local(), proof.remote()),
        (mac(MASTER_MAC), mac(DUT_MAC))
    );
    bus.admission = None;

    // 2. Scanner or Group2Client allocates on MsgID 6, configures Poll, scans profile, polls, and releases.
    let mut scanner = Scanner::<4, 2, 64, 16>::new(mac(MASTER_MAC));
    scanner.add(mac(DUT_MAC), PeerConfig::default()).unwrap();
    scanner.set_link_state(LinkState::Online).unwrap();
    bus.scanner = Some(scanner);
    bus.advance(2_001);
    assert_eq!(
        bus.scanner.as_ref().unwrap().status(mac(DUT_MAC)),
        Some(PeerStatus::OnlineGroup2)
    );
    bus.scanner = None;

    // Fresh Group2Client audit after releasing scanner's Explicit-only allocation via raw MsgID 6 Release.
    let rel = bus.send_raw_and_collect(
        can_frame(g2_id(DUT_MAC, 6), &[MASTER_MAC, 0x4c, 3, 1, 1]),
        5,
    );
    assert_eq!(rel.len(), 1);
    assert_eq!(rel[0].data(), &[MASTER_MAC, 0xcc]);

    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    bus.configure_poll(100);
    for (cls, expected_rev) in [
        (0x01u16, 1u16),
        (0x02, 1),
        (0x03, 2),
        (0x04, 3), // CIP Vol. 1 Ed. 3.37 Table 5A-5.3.
        (0x05, 1),
        (0x2b, 1),
        (0x30, 2),
        (0x31, 1),
        (0x32, 1),
        (0x33, 1),
        (0x34, 1),
    ] {
        assert_eq!(
            bus.get_attr(cls, 0, 1),
            Ok(expected_rev.to_le_bytes().to_vec()),
            "class 0x{cls:02x}/0/1 revision mismatch"
        );
    }
    let poll_in = bus.poll_once(&123i16.to_le_bytes());
    assert_eq!(poll_in.len(), 3);
    assert_eq!(i16::from_le_bytes([poll_in[1], poll_in[2]]), 123);
    bus.release_group2();
}
