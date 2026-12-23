//! Feature #8 E2E Tests: Base CIP & `DeviceNet` Objects (`0x01..=0x05`, `0x2B`).

use cip_semiconductor_objects::{DataType, DeviceCapabilities};
use devicenet_core::{BaudRate, NetworkState};
use devicenet_device::DeviceConfig;
use devicenet_emfc::EmfcDevice;

use crate::harness::{
    CanBus, DEVICE_TYPE_EMFC, DUT_MAC, MAJOR_REVISION, MASTER_MAC, MINOR_REVISION, PRODUCT_CODE,
    PRODUCT_NAME, SERIAL_NUMBER, VENDOR_ID, can_frame, default_emfc_identity, g2_id, mac,
};

#[test]
fn tier1_f08_identity_attrs_gaa_and_reset_0_1_2_after_tx_confirm() {
    // CIP Vol. 1 Ed. 3.37 §5A-2.3, §5A-2.4.1, Table 5A-2.15 & 5A-2.17.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    for attr in 1..=3 {
        assert_eq!(bus.get_attr(0x01, 0, attr), Ok(1u16.to_le_bytes().to_vec()));
    }
    assert_eq!(
        bus.get_attr(0x01, 1, 1),
        Ok(VENDOR_ID.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.get_attr(0x01, 1, 2),
        Ok(DEVICE_TYPE_EMFC.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.get_attr(0x01, 1, 3),
        Ok(PRODUCT_CODE.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.get_attr(0x01, 1, 4),
        Ok(vec![MAJOR_REVISION, MINOR_REVISION])
    );
    assert_eq!(bus.get_attr(0x01, 1, 5).unwrap().len(), 2);
    assert_eq!(
        bus.get_attr(0x01, 1, 6),
        Ok(SERIAL_NUMBER.to_le_bytes().to_vec())
    );
    let mut expected_name = vec![u8::try_from(PRODUCT_NAME.len()).unwrap()];
    expected_name.extend_from_slice(PRODUCT_NAME.as_bytes());
    assert_eq!(bus.get_attr(0x01, 1, 7), Ok(expected_name.clone()));

    // Get_Attributes_All (0x01)
    let (svc, gaa) = bus.explicit(0x01, 0x01, 1, None, &[]).unwrap();
    assert_eq!(svc, 0x81);
    assert_eq!(gaa.len(), 15 + PRODUCT_NAME.len());
    assert_eq!(&gaa[0..2], &VENDOR_ID.to_le_bytes());
    assert_eq!(&gaa[2..4], &DEVICE_TYPE_EMFC.to_le_bytes());
    assert_eq!(&gaa[4..6], &PRODUCT_CODE.to_le_bytes());
    assert_eq!(&gaa[6..8], &[MAJOR_REVISION, MINOR_REVISION]);
    assert_eq!(&gaa[10..14], &SERIAL_NUMBER.to_le_bytes());
    assert_eq!(&gaa[14..], expected_name.as_slice());

    // Persist BOI=1 before testing Reset 0, Reset 2, and Reset 1.
    assert_eq!(bus.set_attr(0x03, 1, 3, &[1]), Ok(vec![]));

    // Reset Type 0 with 2 arbitration losses on 0x85 TX before confirmation.
    bus.reset_reply_arb_losses = 2;
    let (svc, body) = bus.explicit(0x05, 0x01, 1, None, &[0]).unwrap();
    assert_eq!((svc, body), (0x85, vec![]));
    assert_eq!(bus.dut.state(), NetworkState::Checking);
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.get_attr(0x03, 1, 3), Ok(vec![1]));

    // Reset Type 2 (Optional; unsupported Type 2 must return 0x20 Invalid_Parameter without resetting/clearing NV per Vol. 1 Table 5A-2.15 & CIP PCTS §4.1 Step 5.2).
    let reset2 = bus.explicit(0x05, 0x01, 1, None, &[2]);
    assert_eq!(
        reset2,
        Err((0x20, 0xff)),
        "unsupported Identity Reset Type 2 must return 0x20 Invalid_Parameter"
    );
    assert_eq!(bus.dut.state(), NetworkState::Online);
    assert_eq!(bus.get_attr(0x03, 1, 3), Ok(vec![1]));
    assert_eq!(bus.store.clear_count(), 0);

    // Reset Type 1 (out-of-box factory restore) clears NV store after TX confirm.
    bus.reset_reply_arb_losses = 1;
    let (svc, body) = bus.explicit(0x05, 0x01, 1, None, &[1]).unwrap();
    assert_eq!((svc, body), (0x85, vec![]));
    assert_eq!(bus.dut.state(), NetworkState::Checking);
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.get_attr(0x03, 1, 3), Ok(vec![0]));
    assert!(bus.store.clear_count() >= 1);
}

#[test]
fn tier1_f08_message_router_object_list_and_routing() {
    // CIP Vol. 1 Ed. 3.37 §5A-3.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    for attr in 1..=3 {
        assert_eq!(bus.get_attr(0x02, 0, attr), Ok(1u16.to_le_bytes().to_vec()));
    }
    let obj_list = bus.get_attr(0x02, 1, 1).unwrap();
    let count = usize::from(u16::from_le_bytes([obj_list[0], obj_list[1]]));
    assert_eq!(obj_list.len(), 2 + count * 2);
    let classes: Vec<u16> = obj_list[2..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
        .collect();
    for required in [0x01, 0x02, 0x03, 0x04, 0x05, 0x30, 0x31, 0x32, 0x33, 0x34] {
        assert!(
            classes.contains(&required),
            "Object_list missing class 0x{required:02x}: {classes:02x?}"
        );
    }
    assert!(
        classes.windows(2).all(|w| w[0] < w[1]),
        "Object_list not strictly sorted unique"
    );

    let max_conn = bus.get_attr(0x02, 1, 2).unwrap();
    assert_eq!(max_conn.len(), 2);
    assert!(u16::from_le_bytes([max_conn[0], max_conn[1]]) >= 2);

    // Route live explicit reads across base + EMFC objects and verify decoded attribute values.
    assert_eq!(
        bus.get_attr(0x01, 1, 1),
        Ok(VENDOR_ID.to_le_bytes().to_vec())
    );
    assert_eq!(bus.get_attr(0x02, 1, 2), Ok(max_conn));
    assert_eq!(bus.get_attr(0x03, 1, 1), Ok(vec![DUT_MAC]));
    assert_eq!(bus.get_attr(0x04, 2, 4), Ok(3u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x05, 1, 1), Ok(vec![3]));
    assert_eq!(bus.get_attr(0x30, 1, 11), Ok(vec![2]));
    assert_eq!(bus.get_attr(0x31, 1, 6), Ok(0i16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x32, 1, 5), Ok(vec![0]));
    assert_eq!(bus.get_attr(0x33, 1, 6), Ok(0i16.to_le_bytes().to_vec()));
    assert_eq!(
        bus.get_attr(0x34, 1, 3),
        Ok(13u16.to_le_bytes().to_vec()),
        "0x34/1/3 must return Gas_Standard_Number (13: u16 LE)"
    );
}

#[test]
fn tier1_f08_devicenet_object_attrs_1_to_9() {
    // DeviceNet Vol. 3 Ed. 1.16 §5-4.2.
    let mut bus = CanBus::with_baud_and_store(
        DUT_MAC,
        BaudRate::Baud250k,
        DeviceCapabilities::emfc(),
        crate::harness::TestNvStore::default(),
    );
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(bus.get_attr(0x03, 0, 1), Ok(2u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x03, 0, 2), Ok(1u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x03, 0, 3), Ok(1u16.to_le_bytes().to_vec()));

    assert_eq!(bus.get_attr(0x03, 1, 1), Ok(vec![DUT_MAC]));
    assert_eq!(
        bus.get_attr(0x03, 1, 2),
        Ok(vec![BaudRate::Baud250k.as_u8()])
    );
    assert_eq!(bus.get_attr(0x03, 1, 3), Ok(vec![0]));
    assert_eq!(bus.set_attr(0x03, 1, 3, &[1]), Ok(vec![]));
    assert_eq!(bus.get_attr(0x03, 1, 3), Ok(vec![1]));
    assert_eq!(bus.get_attr(0x03, 1, 4), Ok(vec![0]));
    assert_eq!(bus.get_attr(0x03, 1, 5), Ok(vec![0x03, MASTER_MAC]));

    // Attrs 6..=9: MACID_Switch_Changed, BaudRate_Switch_Changed, MACID_Switch_Value, BaudRate_Switch_Value
    for attr in 6..=9 {
        let val = bus.get_attr(0x03, 1, attr);
        assert!(
            matches!(&val, Ok(bytes) if bytes.len() == 1),
            "DeviceNet Attr {attr} must return 1-byte switch state/value, got {val:?}"
        );
    }
}

#[test]
fn tier1_f08_assembly_class_and_int_real_mandatory_mappings() {
    // CIP Vol. 1 Ed. 3.37 §5A-5, §6-39.7.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Assembly revision, CIP Vol. 1 Ed. 3.37 Table 5A-5.3.
    assert_eq!(bus.get_attr(0x04, 0, 1), Ok(3u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x04, 0, 2), Ok(23u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x04, 0, 3), Ok(10u16.to_le_bytes().to_vec()));

    for (inst, expected_size) in [
        (2u16, 3u16),
        (6, 8),
        (7, 2),
        (8, 3),
        (14, 5),
        (18, 14),
        (19, 4),
        (20, 5),
        (21, 7),
        (23, 13),
    ] {
        assert_eq!(
            bus.get_attr(0x04, inst, 4),
            Ok(expected_size.to_le_bytes().to_vec()),
            "Assembly {inst} size mismatch"
        );
    }

    // Write INT Output Assembly 8 ([override=Normal(0), setpoint=1000]) and read INT Input Assemblies.
    let mut out8 = vec![0u8];
    out8.extend_from_slice(&1000i16.to_le_bytes());
    assert_eq!(bus.set_attr(0x04, 8, 3, &out8), Ok(vec![]));
    assert_eq!(bus.get_attr(0x04, 8, 3), Ok(out8));
    let in2 = bus.get_attr(0x04, 2, 3).unwrap();
    assert_eq!(i16::from_le_bytes([in2[1], in2[2]]), 1000);
    let in6 = bus.get_attr(0x04, 6, 3).unwrap();
    assert_eq!(in6.len(), 8);
    assert_eq!(in6[0], 0);
    assert_eq!(i16::from_le_bytes([in6[1], in6[2]]), 1000);
    assert_eq!(i16::from_le_bytes([in6[3], in6[4]]), 1000);
    assert_eq!(in6[5], 0);
    assert_eq!(i16::from_le_bytes([in6[6], in6[7]]), 500);
    let in21 = bus.get_attr(0x04, 21, 3).unwrap();
    assert_eq!(in21.len(), 7);
    assert_eq!(in21[0], 0);
    assert_eq!(i16::from_le_bytes([in21[1], in21[2]]), 1000);
    assert_eq!(i16::from_le_bytes([in21[3], in21[4]]), 1013);
    assert_eq!(i16::from_le_bytes([in21[5], in21[6]]), 250);

    // Switch S-series to REAL and verify REAL Assemblies 14/18/19/20/23.
    for (cls, inst) in [(0x31, 1), (0x31, 2), (0x31, 3), (0x32, 1), (0x33, 1)] {
        assert_eq!(
            bus.set_attr(cls, inst, 3, &[DataType::Real as u8]),
            Ok(vec![])
        );
    }
    let mut out20 = vec![0u8];
    out20.extend_from_slice(&12.5f32.to_le_bytes());
    assert_eq!(bus.set_attr(0x04, 20, 3, &out20), Ok(vec![]));
    assert_eq!(bus.get_attr(0x04, 20, 3), Ok(out20));
    let in18 = bus.get_attr(0x04, 18, 3).unwrap();
    assert_eq!(in18.len(), 14);
    assert_eq!(in18[0], 0);
    assert_eq!(&in18[1..5], &12.5f32.to_le_bytes());
    assert_eq!(&in18[5..9], &12.5f32.to_le_bytes());
    assert_eq!(in18[9], 0);
    assert_eq!(&in18[10..14], &6.25f32.to_le_bytes());
    let in14 = bus.get_attr(0x04, 14, 3).unwrap();
    assert_eq!(in14.len(), 5);
    assert_eq!(in14[0], 0);
    assert_eq!(&in14[1..5], &12.5f32.to_le_bytes());
    let in23 = bus.get_attr(0x04, 23, 3).unwrap();
    assert_eq!(in23.len(), 13);
    assert_eq!(in23[0], 0);
    assert_eq!(&in23[1..5], &12.5f32.to_le_bytes());
    assert_eq!(&in23[5..9], &14.7f32.to_le_bytes());
    assert_eq!(&in23[9..13], &25.0f32.to_le_bytes());
}

#[test]
fn tier1_f08_connection_explicit_poll_and_ack_handler() {
    // CIP Vol. 1 Ed. 3.37 §3-4, §5A-31 & Vol. 3 Ed. 1.16 §3-5.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.dut
        .select_poll(devicenet_core::IoAssemblyPair::new(Some(6), Some(8)))
        .unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(bus.get_attr(0x05, 0, 1), Ok(1u16.to_le_bytes().to_vec()));
    assert!(u16::from_le_bytes(bus.get_attr(0x05, 0, 2).unwrap().try_into().unwrap()) >= 2);
    assert!(u16::from_le_bytes(bus.get_attr(0x05, 0, 3).unwrap().try_into().unwrap()) >= 2);

    // Instance 1 (Explicit): Established (3), EPR=2500.
    assert_eq!(bus.get_attr(0x05, 1, 1), Ok(vec![3]));
    assert_eq!(bus.get_attr(0x05, 1, 9), Ok(2500u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x05, 1, 12), Ok(vec![1]));

    // Instance 2 (Poll): Configuring (1) -> Established (3) on EPR set.
    assert_eq!(bus.get_attr(0x05, 2, 1), Ok(vec![1]));
    assert_eq!(
        bus.get_attr(0x05, 2, 4),
        Ok(0x3c2u16.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.get_attr(0x05, 2, 5),
        Ok(g2_id(DUT_MAC, 5).to_le_bytes().to_vec())
    );
    assert_eq!(bus.get_attr(0x05, 2, 7), Ok(8u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x05, 2, 8), Ok(3u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x05, 2, 13), Ok(6u16.to_le_bytes().to_vec()));
    assert_eq!(
        bus.get_attr(0x05, 2, 14),
        Ok(vec![0x20, 0x04, 0x24, 0x06, 0x30, 0x03])
    );
    assert_eq!(bus.get_attr(0x05, 2, 15), Ok(6u16.to_le_bytes().to_vec()));
    assert_eq!(
        bus.get_attr(0x05, 2, 16),
        Ok(vec![0x20, 0x04, 0x24, 0x08, 0x30, 0x03])
    );

    bus.configure_poll(100);
    assert_eq!(bus.get_attr(0x05, 2, 1), Ok(vec![3]));
    assert_eq!(bus.get_attr(0x05, 2, 9), Ok(100u16.to_le_bytes().to_vec()));

    // 0x2B Ack Handler (compiled under devicenet-host dev-dep cos/cyclic features).
    let obj_list = bus.get_attr(0x02, 1, 1).unwrap();
    let has_2b = obj_list[2..]
        .as_chunks::<2>()
        .0
        .iter()
        .any(|&[lo, hi]| u16::from_le_bytes([lo, hi]) == 0x2b);
    assert!(
        has_2b,
        "0x2B must appear in Object_list when cos/cyclic enabled"
    );
    for attr in 1..=3 {
        assert_eq!(bus.get_attr(0x2b, 0, attr), Ok(1u16.to_le_bytes().to_vec()));
    }
    assert_eq!(bus.get_attr(0x2b, 1, 1), Ok(16u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x2b, 1, 2), Ok(vec![1]));
    assert_eq!(bus.get_attr(0x2b, 1, 3), Ok(4u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x2b, 1, 6), Ok(vec![1]));
    assert_eq!(bus.get_attr(0x2b, 1, 7), Ok(vec![0]));
}

#[test]
fn tier2_f08_identity_invalid_reset_and_ro_set_boundaries() {
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Invalid Reset types -> 0x20 (Invalid_Parameter), multi-byte -> 0x15 (Too_Much_Data)
    assert_eq!(
        bus.explicit(0x05, 0x01, 1, None, &[0x09]),
        Err((0x20, 0xff))
    );
    assert_eq!(
        bus.explicit(0x05, 0x01, 1, None, &[0x20]),
        Err((0x20, 0xff))
    );
    assert_eq!(
        bus.explicit(0x05, 0x01, 1, None, &[0, 1]),
        Err((0x15, 0xff))
    );

    // CIP Vol. 1 §5A-2.4 / CIP PCTS §4.0: Identity Instance 1 does not support SET (0x10) -> 0x08
    for attr in [1u16, 2, 3, 4, 5, 6, 7, 99] {
        assert_eq!(
            bus.set_attr(0x01, 1, attr, &[0, 0]),
            Err((0x08, 0xff)),
            "0x01/1/{attr} must reject SET with 0x08 (Service_Not_Supported)"
        );
    }
    assert_eq!(bus.get_attr(0x01, 2, 1), Err((0x16, 0xff)));
}

#[test]
fn tier2_f08_message_router_errors_and_gt7f_silent_drop() {
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Vol. 1 Ed. 3.37 Table B-1.1: unknown class 0x05, missing instance 0x16.
    assert_eq!(bus.get_attr(0x66, 1, 1), Err((0x05, 0xff)));
    assert_eq!(bus.explicit(0x35, 0x01, 1, None, &[]), Err((0x08, 0xff)));
    assert_eq!(bus.get_attr(0x02, 1, 99), Err((0x14, 0xff)));
    assert_eq!(bus.get_attr(0x02, 2, 1), Err((0x16, 0xff)));

    // Service > 0x7F on Group 2 explicit request (MsgID 4) -> silent drop (CT31.4-DN).
    for svc in [0x80u8, 0x8e, 0xff] {
        let frames = bus.send_raw_and_collect(
            can_frame(g2_id(DUT_MAC, 4), &[MASTER_MAC, svc, 1, 1, 1]),
            50,
        );
        assert!(
            frames.is_empty(),
            "service 0x{svc:02x} (>0x7F) must be silently dropped on wire, got {frames:?}"
        );
    }
}

#[test]
fn tier2_f08_devicenet_invalid_baud_boi_hw_switch_and_busoff_counter() {
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Invalid BOI > 1 -> 0x09, empty -> 0x13, >1B -> 0x15
    assert_eq!(bus.set_attr(0x03, 1, 3, &[2]), Err((0x09, 0xff)));
    assert_eq!(bus.set_attr(0x03, 1, 3, &[]), Err((0x13, 0xff)));
    assert_eq!(bus.set_attr(0x03, 1, 3, &[0, 1]), Err((0x15, 0xff)));

    // MAC Set when HW switch active (DUT_MAC <= 63) -> 0x0E
    assert_eq!(bus.set_attr(0x03, 1, 1, &[10]), Err((0x0e, 0xff)));

    // Baud Set when HW baud switch active -> 0x0E (Attribute_Not_Settable) per Vol. 3 §5-4.2.2 & DeviceNet PCTS §3.0 Step 5.2
    assert_eq!(
        bus.set_attr(0x03, 1, 2, &[3]),
        Err((0x0e, 0xff)),
        "HW-switch-locked Baud SET must return 0x0E (Attribute_Not_Settable)"
    );

    // Bus-Off Counter SET: trigger Bus-Off with BOI=1 so counter=1, then SET 0x03/1/4 = [0x50] resets counter to 0 per Vol. 3 §5-4.2.4 & DeviceNet PCTS §3.0 Step 6.3
    bus.dut.bus_off();
    assert_eq!(bus.dut.state(), NetworkState::CommunicationFault);
    let mut bus2 = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus2.bind_store().unwrap();
    bus2.bring_dut_online();
    bus2.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus2.set_attr(0x03, 1, 3, &[1]), Ok(vec![]));
    bus2.dut.bus_off();
    assert_eq!(bus2.dut.state(), NetworkState::Checking);
    bus2.bring_dut_online();
    bus2.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus2.get_attr(0x03, 1, 4), Ok(vec![1]));
    assert_eq!(bus2.set_attr(0x03, 1, 4, &[0x50]), Ok(vec![]));
    assert_eq!(bus2.get_attr(0x03, 1, 4), Ok(vec![0]));
}

#[test]
fn tier2_f08_assembly_int_real_lock_conflict_lengths_and_ro() {
    // INT vs REAL lock conflict, active output assembly conflict, bad lengths, RO inputs.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Before I/O established: bad write lengths and RO Input Assembly SET.
    assert_eq!(bus.set_attr(0x04, 8, 3, &[0, 1]), Err((0x13, 0xff)));
    assert_eq!(bus.set_attr(0x04, 8, 3, &[0, 1, 2, 3]), Err((0x15, 0xff)));
    for ro_asm in [2u16, 6, 14, 18, 21, 23] {
        assert_eq!(bus.set_attr(0x04, ro_asm, 3, &[0, 1, 2]), Err((0x08, 0xff)));
    }
    bus.release_group2();

    // Establish Poll on INT (6, 8): opposite REAL output (19, 20) & Data_Type=0xCA & active Out8 rejected with 0x0C.
    let mut int_bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    int_bus.connect_poll(6, 8, 100);
    assert_eq!(int_bus.set_attr(0x04, 8, 3, &[0, 10, 0]), Err((0x0c, 0xff)));
    assert_eq!(
        int_bus.set_attr(0x04, 19, 3, &1.0f32.to_le_bytes()),
        Err((0x0c, 0xff))
    );
    assert_eq!(
        int_bus.set_attr(0x31, 1, 3, &[DataType::Real as u8]),
        Err((0x0c, 0xff))
    );

    // Establish Poll on REAL (18, 20): opposite INT output (7, 8) & Data_Type=0xC3 rejected with 0x0C.
    let mut real_bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    real_bus.connect_poll(18, 20, 100);
    assert_eq!(real_bus.set_attr(0x04, 7, 3, &[10, 0]), Err((0x0c, 0xff)));
    assert_eq!(
        real_bus.set_attr(0x04, 8, 3, &[0, 10, 0]),
        Err((0x0c, 0xff))
    );
    assert_eq!(
        real_bus.set_attr(0x31, 1, 3, &[DataType::Int as u8]),
        Err((0x0c, 0xff))
    );
}

#[test]
fn tier2_f08_connection_and_ack_handler_invalid_params() {
    // CIP Vol. 1 §3-4, §5A-31, CIP PCTS §4.5.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.dut
        .select_poll(devicenet_core::IoAssemblyPair::new(Some(2), Some(7)))
        .unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Unallocated connection instances -> 0x16
    assert_eq!(bus.get_attr(0x05, 6, 1), Err((0x16, 0xff)));
    assert_eq!(bus.get_attr(0x05, 99, 1), Err((0x16, 0xff)));

    // Invalid Poll Connection sizes / watchdog actions / EPR lengths
    assert_eq!(bus.set_attr(0x05, 1, 12, &[0]), Err((0x09, 0xff)));
    assert_eq!(bus.set_attr(0x05, 2, 7, &[99, 0]), Err((0x09, 0xff)));
    assert_eq!(bus.set_attr(0x05, 2, 7, &[3, 0]), Ok(vec![]));
    assert_eq!(bus.set_attr(0x05, 2, 17, &[10, 0]), Ok(vec![10, 0]));
    assert_eq!(bus.get_attr(0x05, 2, 17), Ok(vec![10, 0]));
    assert_eq!(bus.set_attr(0x05, 2, 9, &[5, 0]), Err((0x09, 17)));
    assert_eq!(bus.set_attr(0x05, 2, 17, &[0, 0]), Ok(vec![0, 0]));
    assert_eq!(bus.set_attr(0x05, 2, 12, &[3]), Err((0x09, 0xff)));
    assert_eq!(bus.set_attr(0x05, 2, 12, &[0xff]), Err((0x09, 0xff)));
    assert_eq!(bus.set_attr(0x05, 2, 9, &[10]), Err((0x13, 0xff)));
    assert_eq!(bus.set_attr(0x05, 2, 9, &[10, 0, 0]), Err((0x15, 0xff)));

    // 0x05/2/12 WTA SET succeeds in Configuring (1) and Established (3); >2 returns 0x09 (CIP PCTS §4.4).
    assert_eq!(bus.set_attr(0x05, 2, 12, &[1]), Ok(vec![]));
    bus.configure_poll(100);
    assert_eq!(bus.set_attr(0x05, 2, 12, &[0]), Ok(vec![]));
    assert_eq!(bus.set_attr(0x05, 2, 12, &[0xff]), Err((0x09, 0xff)));
    // Poll Connection paths (14/16) reject modification once Established (0x0C), and accept INT/REAL paths in Configuring.
    let path_asm18 = [0x20u8, 0x04, 0x24, 18, 0x30, 0x03];
    let path_asm19 = [0x20u8, 0x04, 0x24, 19, 0x30, 0x03];
    assert_eq!(bus.set_attr(0x05, 2, 14, &path_asm18), Err((0x0c, 0xff)));
    assert_eq!(bus.set_attr(0x05, 2, 16, &path_asm19), Err((0x0c, 0xff)));

    let mut bus_cfg = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus_cfg
        .dut
        .select_poll(devicenet_core::IoAssemblyPair::new(Some(2), Some(7)))
        .unwrap();
    bus_cfg.bring_dut_online();
    bus_cfg.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(
        bus_cfg.set_attr(0x05, 2, 14, &[0x20, 0x00, 0x24, 0x02, 0x30, 0x03]),
        Err((0x09, 0xff))
    );
    assert_eq!(bus_cfg.set_attr(0x05, 2, 14, &path_asm18), Ok(vec![]));
    assert_eq!(bus_cfg.set_attr(0x05, 2, 16, &path_asm19), Ok(vec![]));
    assert_eq!(
        bus_cfg.get_attr(0x05, 2, 7),
        Ok(14u16.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus_cfg.get_attr(0x05, 2, 8),
        Ok(4u16.to_le_bytes().to_vec())
    );
    bus_cfg.configure_poll(100);
    assert_eq!(bus_cfg.get_attr(0x32, 1, 3), Ok(vec![0xCA]));

    // 0x2B Ack Handler Ack_Time = 0 -> 0x09
    assert_eq!(bus.set_attr(0x2b, 1, 1, &[0, 0]), Err((0x09, 0xff)));

    // Verify devicenet_emfc::new_device builds cleanly in Group2Only mode.
    let _standalone: EmfcDevice<crate::harness::EmfcPlant> = devicenet_emfc::new_device(
        DeviceConfig::group2_only(mac(3), default_emfc_identity()),
        crate::harness::EmfcPlant::new(DeviceCapabilities::emfc()),
        DeviceCapabilities::emfc(),
    );
}
