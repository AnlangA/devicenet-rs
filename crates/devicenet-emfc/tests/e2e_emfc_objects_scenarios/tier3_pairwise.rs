//! Feature #14 Tier 3 E2E Tests: Pairwise Cross-Feature CAN-Wire Interactions.

use cip_semiconductor_objects::{DataType, DeviceCapabilities, SupervisorState, ValveOverride};
use devicenet_core::NetworkState;

use crate::harness::{CanBus, DUT_MAC, MASTER_MAC, TestNvStore};

#[test]
fn tier3_f09_f07_gas_cal_to_sensor_attr35_and_poll_input() {
    // Pairwise: 0x34 S-Gas Calibration -> 0x31/1/35 UINT -> Poll Input Assembly 6/2.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.connect_poll(6, 8, 100);

    let (svc, gas_list) = bus.explicit(0x4b, 0x34, 0, None, &[]).unwrap();
    assert_eq!(svc, 0xcb);
    assert!(u16::from_le_bytes([gas_list[0], gas_list[1]]) >= 5);

    // Select Gas Calibration Instance 2 (Ar) via 0x31/1/35 (UINT).
    assert_eq!(bus.set_attr(0x31, 1, 35, &2u16.to_le_bytes()), Ok(vec![]));
    assert_eq!(bus.get_attr(0x31, 1, 35), Ok(2u16.to_le_bytes().to_vec()));

    // Poll Output Assembly 8 drives setpoint=500 -> Poll Input Assembly 6 reflects flow=500.
    let mut out = vec![ValveOverride::Normal as u8];
    out.extend_from_slice(&500i16.to_le_bytes());
    let poll_in = bus.poll_once(&out);
    assert_eq!(poll_in.len(), 8);
    assert_eq!(i16::from_le_bytes([poll_in[1], poll_in[2]]), 500);
}

#[test]
fn tier3_f09_f08_supervisor_abort_recover_actuator_override_asm6() {
    // Pairwise: 0x30 Abort/Recover <-> 0x32 Override Safe State <-> Assembly 6 & 0x04/8/3.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.connect_poll(6, 8, 100);

    assert_eq!(bus.explicit(0x06, 0x30, 1, None, &[]), Ok((0x86, vec![])));
    let _ = bus.poll_once(&[0, 0xd0, 0x07]); // 2000

    assert_eq!(bus.explicit(0x4b, 0x30, 1, None, &[]), Ok((0xcb, vec![])));
    assert_eq!(
        bus.get_attr(0x30, 1, 11),
        Ok(vec![SupervisorState::Abort as u8])
    );
    assert_eq!(
        bus.get_attr(0x32, 1, 5),
        Ok(vec![ValveOverride::Safe as u8])
    );

    let asm6 = bus.get_attr(0x04, 6, 3).unwrap();
    assert_eq!(asm6[0] & 0x82, 0x82);
    assert_eq!(asm6[7], ValveOverride::Safe as u8);

    assert_eq!(bus.explicit(0x4c, 0x30, 1, None, &[]), Ok((0xcc, vec![])));
    assert_eq!(
        bus.get_attr(0x30, 1, 11),
        Ok(vec![SupervisorState::Idle as u8])
    );
    assert_eq!(
        bus.get_attr(0x32, 1, 5),
        Ok(vec![ValveOverride::Normal as u8])
    );
}

#[test]
fn tier3_f08_f09_real_assembly_lock_datatype_sync() {
    // Pairwise: REAL Assembly 18/20 lock <-> 0x31/0x32/0x33 Data_Type sync & conflict.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.connect_poll(18, 20, 100);

    for (cls, inst) in [(0x31, 1), (0x31, 2), (0x31, 3), (0x32, 1), (0x33, 1)] {
        assert_eq!(bus.get_attr(cls, inst, 3), Ok(vec![DataType::Real as u8]));
        assert_eq!(
            bus.set_attr(cls, inst, 3, &[DataType::Int as u8]),
            Err((0x0c, 0xff))
        );
    }

    let mut out20 = vec![ValveOverride::Normal as u8];
    out20.extend_from_slice(&42.25f32.to_le_bytes());
    let poll_in = bus.poll_once(&out20);
    assert_eq!(poll_in.len(), 14);
    assert_eq!(&poll_in[1..5], &42.25f32.to_le_bytes());
    assert_eq!(
        bus.get_attr(0x31, 1, 6),
        Ok(42.25f32.to_le_bytes().to_vec())
    );

    bus.release_group2();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.set_attr(0x31, 1, 3, &[DataType::Int as u8]), Ok(vec![]));
}

#[test]
fn tier3_f11_f05_reset_type1_tx_confirm_dupmac_nv_restore() {
    // Pairwise: 0x01 Reset Type 1 -> 0x85 TX confirm -> DupMAC -> NV factory restore.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(bus.set_attr(0x03, 1, 3, &[1]), Ok(vec![]));
    assert_eq!(
        bus.set_attr(0x31, 1, 3, &[DataType::Real as u8]),
        Ok(vec![])
    );

    bus.reset_reply_arb_losses = 3;
    assert_eq!(bus.explicit(0x05, 0x01, 1, None, &[1]), Ok((0x85, vec![])));
    assert_eq!(bus.dut.state(), NetworkState::Checking);

    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.get_attr(0x03, 1, 3), Ok(vec![0]));
    assert_eq!(bus.get_attr(0x31, 1, 3), Ok(vec![DataType::Int as u8]));
}

#[test]
fn tier3_f11_f05_switch_change_reset_dupmac_new_mac() {
    // Pairwise (Vol. 3 Ed. 1.16 §5-4.2.1): boot at HW MAC 9 (Attr 6 == 0) -> runtime dial to 11
    // (Attr 6 == 1, Attr 8 == 11) -> 0x01 Reset(0) -> DupMAC on new MAC 11 with Attr 6 == 0.
    let store = TestNvStore::new();
    store.preseed(3, 1, Some(1), &[2]);
    let mut bus = CanBus::with_baud_switches_and_store(
        9,
        devicenet_core::BaudRate::Baud125k,
        Some(devicenet_device::SwitchConfig::hardware(
            crate::harness::mac(9),
            devicenet_core::BaudRate::Baud125k,
        )),
        DeviceCapabilities::emfc(),
        store,
    );
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, 9);

    assert_eq!(bus.get_attr(0x03, 1, 6), Ok(vec![0]));
    assert_eq!(bus.get_attr(0x03, 1, 8), Ok(vec![9]));
    bus.dut.update_hardware_switches(11, 0);
    assert_eq!(bus.get_attr(0x03, 1, 6), Ok(vec![1]));
    assert_eq!(bus.get_attr(0x03, 1, 8), Ok(vec![11]));
    assert_eq!(bus.explicit(0x05, 0x01, 1, None, &[0]), Ok((0x85, vec![])));
    bus.bring_dut_online();
    assert_eq!(bus.dut.mac().get(), 11);
    assert!(
        bus.wire
            .iter()
            .any(|(src, f)| *src == 0 && f.id().raw() == (0x407 | (11 << 3)))
    );
}

#[test]
fn tier3_f07_f09_concurrent_poll_and_explicit_objects() {
    // Pairwise: Concurrent Poll I/O + Explicit 0x30/0x31/0x34 non-interference.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.connect_poll(6, 8, 200);

    for step in 1i16..=5 {
        let mut out = vec![0u8];
        out.extend_from_slice(&(step * 100).to_le_bytes());
        let poll_in = bus.poll_once(&out);
        assert_eq!(i16::from_le_bytes([poll_in[1], poll_in[2]]), step * 100);

        assert_eq!(
            bus.get_attr(0x30, 1, 11),
            Ok(vec![SupervisorState::Idle as u8])
        );
        assert_eq!(
            bus.get_attr(0x31, 1, 6),
            Ok((step * 100).to_le_bytes().to_vec())
        );
        let (_, gas_list) = bus.explicit(0x4b, 0x34, 0, None, &[]).unwrap();
        assert_eq!(u16::from_le_bytes([gas_list[0], gas_list[1]]), 5);
    }
}

#[test]
fn tier3_f06_f09_fragmented_explicit_gas_cal_and_details() {
    // Pairwise: Multi-fragment Explicit 0x34/0/0x4B (32B) + 0x30/1/13..=14 (8B) + 0x02/1/1 (>=22B).
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    {
        let mut p = bus.plant_state.borrow_mut();
        p.inject_warning(0x04);
        p.inject_sensor_alarm(0x02);
    }
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    let (svc, gas_list) = bus.explicit(0x4b, 0x34, 0, None, &[]).unwrap();
    assert_eq!(svc, 0xcb);
    assert_eq!(gas_list.len(), 32);
    let slot_count = u16::from_le_bytes([gas_list[0], gas_list[1]]);
    assert_eq!(slot_count, 5);
    let (slots, rem) = gas_list[2..].as_chunks::<6>();
    assert!(rem.is_empty());
    let decoded_slots: Vec<(u16, u16, u16)> = slots
        .iter()
        .map(|s| {
            (
                u16::from_le_bytes([s[0], s[1]]),
                u16::from_le_bytes([s[2], s[3]]),
                u16::from_le_bytes([s[4], s[5]]),
            )
        })
        .collect();
    assert_eq!(
        decoded_slots,
        vec![(1, 13, 1), (2, 4, 1), (3, 14, 1), (4, 21, 1), (5, 28, 1)]
    );

    assert_eq!(
        bus.get_attr(0x30, 1, 13),
        Ok(vec![2, 0x01, 0x00, 2, 0x02, 0x00, 1, 0x00])
    );
    assert_eq!(
        bus.get_attr(0x30, 1, 14),
        Ok(vec![2, 0x00, 0x01, 2, 0x00, 0x04, 1, 0x00])
    );

    let obj_list = bus.get_attr(0x02, 1, 1).unwrap();
    let count = usize::from(u16::from_le_bytes([obj_list[0], obj_list[1]]));
    assert_eq!(obj_list.len(), 2 + count * 2);
    assert!(obj_list.len() >= 22);
    let (pairs, rem) = obj_list[2..].as_chunks::<2>();
    assert!(rem.is_empty());
    let classes: Vec<u16> = pairs.iter().map(|&p| u16::from_le_bytes(p)).collect();
    assert!(classes.windows(2).all(|w| w[0] < w[1]));
    for required in [
        0x01u16, 0x02, 0x03, 0x04, 0x05, 0x2b, 0x30, 0x31, 0x32, 0x33, 0x34,
    ] {
        assert!(
            classes.contains(&required),
            "missing class 0x{required:02x}"
        );
    }
}

#[test]
fn tier3_f05_f11_busoff_boi1_recovery_counters_and_identity_status() {
    // Pairwise: Bus-Off with BOI=1 -> DupMAC re-entry -> 0x03/1/4 counter & 0x01/1/5 status.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.set_attr(0x03, 1, 3, &[1]), Ok(vec![]));

    bus.dut.bus_off();
    assert_eq!(bus.dut.state(), NetworkState::Checking);
    assert_eq!(bus.dut.bus_off_counter(), 1);

    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.get_attr(0x03, 1, 4), Ok(vec![1]));
    assert_eq!(
        bus.get_attr(0x01, 1, 5),
        Ok(0x0031u16.to_le_bytes().to_vec())
    );
}
