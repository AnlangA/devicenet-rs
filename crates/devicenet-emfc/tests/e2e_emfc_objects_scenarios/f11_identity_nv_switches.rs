//! Feature #11 E2E Tests: Wire Identity, NV Persistence, Switches & EMFC App Callbacks.

use cip_semiconductor_objects::{DataType, DeviceCapabilities, SupervisorState, ValveOverride};
use devicenet_core::{BaudRate, CipError, IoAssemblyPair, NetworkState, ResetKind};

use crate::harness::{
    CanBus, DUT_MAC, MAJOR_REVISION, MASTER_MAC, MINOR_REVISION, PRODUCT_CODE, PRODUCT_NAME,
    SERIAL_NUMBER, TestNvStore, VENDOR_ID, dup_mac_request, mac,
};

#[test]
fn tier1_f11_identity_wire_dupmac_and_explicit_fields() {
    // Vol. 3 Ed. 1.16 §2-3.2, §5-3 & Vol. 1 §5A-2.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.bring_dut_online();

    let dup_reqs: Vec<_> = bus
        .wire
        .iter()
        .filter(|(src, f)| *src == 0 && f.id().raw() == (0x407 | (u16::from(DUT_MAC) << 3)))
        .map(|(_, f)| *f)
        .collect();
    assert_eq!(dup_reqs.len(), 2, "expected 2 DupMAC requests");
    for req in dup_reqs {
        assert_eq!(req.data()[0], 0x00);
        assert_eq!(&req.data()[1..3], &VENDOR_ID.to_le_bytes());
        assert_eq!(&req.data()[3..7], &SERIAL_NUMBER.to_le_bytes());
    }

    // Probe Online DUT with foreign DupMAC request -> must reply with bit7=1 + VID + Serial.
    let replies = bus.send_raw_and_collect(dup_mac_request(DUT_MAC, 0x9999, 0xdead_beef), 5);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].data()[0], 0x80);
    assert_eq!(&replies[0].data()[1..3], &VENDOR_ID.to_le_bytes());
    assert_eq!(&replies[0].data()[3..7], &SERIAL_NUMBER.to_le_bytes());

    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    let (_, gaa) = bus.explicit(0x01, 0x01, 1, None, &[]).unwrap();
    assert_eq!(&gaa[0..2], &VENDOR_ID.to_le_bytes());
    assert_eq!(&gaa[2..4], &0x0027u16.to_le_bytes());
    assert_eq!(&gaa[4..6], &PRODUCT_CODE.to_le_bytes());
    assert_eq!(&gaa[6..8], &[MAJOR_REVISION, MINOR_REVISION]);
    assert_eq!(&gaa[10..14], &SERIAL_NUMBER.to_le_bytes());
    assert_eq!(usize::from(gaa[14]), PRODUCT_NAME.len());
    assert_eq!(&gaa[15..], PRODUCT_NAME.as_bytes());
}

#[test]
fn tier1_f11_nv_persistence_across_reset_type_0_and_2() {
    let mut bus = CanBus::with_baud_and_store(
        DUT_MAC,
        BaudRate::Baud500k,
        DeviceCapabilities::emfc().with_real(),
        TestNvStore::new(),
    );
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Configure BOI=1, Gas Cal=3, Data_Type=REAL on 0x31..=0x33.
    assert_eq!(bus.set_attr(0x03, 1, 3, &[1]), Ok(vec![]));
    assert_eq!(bus.set_attr(0x31, 1, 35, &3u16.to_le_bytes()), Ok(vec![]));
    for (cls, inst) in [(0x31, 1), (0x31, 2), (0x31, 3), (0x32, 1), (0x33, 1)] {
        assert_eq!(
            bus.set_attr(cls, inst, 3, &[DataType::Real as u8]),
            Ok(vec![])
        );
    }

    // Reset Type 0 retains all NV parameters.
    assert_eq!(bus.explicit(0x05, 0x01, 1, None, &[0]), Ok((0x85, vec![])));
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.get_attr(0x03, 1, 1), Ok(vec![DUT_MAC]));
    assert_eq!(
        bus.get_attr(0x03, 1, 2),
        Ok(vec![BaudRate::Baud500k.as_u8()])
    );
    assert_eq!(bus.get_attr(0x03, 1, 3), Ok(vec![1]));
    assert_eq!(bus.get_attr(0x31, 1, 35), Ok(3u16.to_le_bytes().to_vec()));
    for (cls, inst) in [(0x31, 1), (0x31, 2), (0x31, 3), (0x32, 1), (0x33, 1)] {
        assert_eq!(bus.get_attr(cls, inst, 3), Ok(vec![DataType::Real as u8]));
    }

    // Reset Type 2 is Optional and unsupported here: must return 0x20 Invalid_Parameter
    // without resetting or clearing NV/comm parameters (CIP PCTS §4.1 Step 5.2).
    assert_eq!(
        bus.explicit(0x05, 0x01, 1, None, &[2]),
        Err((0x20, 0xff)),
        "unsupported Reset Type 2 must return 0x20 Invalid_Parameter"
    );
    assert_eq!(bus.dut.state(), NetworkState::Online);
    assert_eq!(bus.get_attr(0x03, 1, 1), Ok(vec![DUT_MAC]));
    assert_eq!(
        bus.get_attr(0x03, 1, 2),
        Ok(vec![BaudRate::Baud500k.as_u8()])
    );
    assert_eq!(bus.get_attr(0x03, 1, 3), Ok(vec![1]));
    assert_eq!(bus.get_attr(0x31, 1, 35), Ok(3u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x31, 1, 3), Ok(vec![DataType::Real as u8]));
    assert_eq!(bus.store.clear_count(), 0);
}

#[test]
fn tier1_f11_reset_type_1_out_of_box_factory_restore() {
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(bus.set_attr(0x03, 1, 3, &[1]), Ok(vec![]));
    for (cls, inst) in [(0x31, 1), (0x32, 1), (0x33, 1)] {
        assert_eq!(
            bus.set_attr(cls, inst, 3, &[DataType::Real as u8]),
            Ok(vec![])
        );
    }

    assert_eq!(bus.explicit(0x05, 0x01, 1, None, &[1]), Ok((0x85, vec![])));
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(bus.get_attr(0x03, 1, 3), Ok(vec![0]));
    assert_eq!(bus.get_attr(0x31, 1, 3), Ok(vec![DataType::Int as u8]));
    assert_eq!(bus.get_attr(0x32, 1, 3), Ok(vec![DataType::Int as u8]));
    assert_eq!(bus.get_attr(0x33, 1, 3), Ok(vec![DataType::Int as u8]));
    assert_eq!(bus.store.clear_count(), 1);
    assert!(
        bus.plant_state
            .borrow()
            .resets
            .contains(&ResetKind::RestoreDefaults)
    );
}

#[test]
fn tier1_f11_hw_switch_mismatch_flags_0x03_attrs_6_to_9() {
    // DeviceNet Vol. 3 Ed. 1.16 §5-4.2.1/.2 & DNetCT.exe 7.1:
    // After power-up/reset, valid HW switches sync into NV and Attrs 6/7 start at 0;
    // runtime movement latches Attrs 6/7=1, sets 0x01/1/5 Bit 8 (0x0100), and dialing
    // back clears Bit 8 immediately while Attrs 6/7 stay latched until Reset.
    let store = TestNvStore::new();
    store.preseed(3, 1, Some(1), &[9]);
    store.preseed(3, 1, Some(2), &[2]);
    let mut bus = CanBus::with_baud_switches_and_store(
        DUT_MAC,
        BaudRate::Baud125k,
        Some(devicenet_device::SwitchConfig::hardware(
            mac(DUT_MAC),
            BaudRate::Baud125k,
        )),
        DeviceCapabilities::emfc(),
        store.clone(),
    );
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(
        bus.get_attr(0x03, 1, 6),
        Ok(vec![0]),
        "MACID_Switch_Changed must be 0 right after boot/reset"
    );
    assert_eq!(
        bus.get_attr(0x03, 1, 7),
        Ok(vec![0]),
        "BaudRate_Switch_Changed must be 0 right after boot/reset"
    );
    assert_eq!(
        bus.get_attr(0x03, 1, 8),
        Ok(vec![DUT_MAC]),
        "MACID_Switch_Value"
    );
    assert_eq!(
        bus.get_attr(0x03, 1, 9),
        Ok(vec![0]),
        "BaudRate_Switch_Value"
    );

    // Runtime switch movement latches Attrs 6/7 = 1 and sets Identity Bit 8 (0x0100).
    bus.dut.update_hardware_switches(9, 2);
    assert_eq!(bus.get_attr(0x03, 1, 6), Ok(vec![1]));
    assert_eq!(bus.get_attr(0x03, 1, 7), Ok(vec![1]));
    assert_eq!(bus.get_attr(0x03, 1, 8), Ok(vec![9]));
    assert_eq!(bus.get_attr(0x03, 1, 9), Ok(vec![2]));
    let st = bus.get_attr(0x01, 1, 5).expect("0x01/1/5");
    let word = u16::from_le_bytes([st[0], st[1]]);
    assert_eq!(word & 0x0100, 0x0100);
    assert_eq!(word & 0x0200, 0);

    // Dialing back immediately clears Identity Bit 8 while Attr 6/7 stay latched.
    bus.dut.update_hardware_switches(DUT_MAC, 0);
    let st2 = bus.get_attr(0x01, 1, 5).expect("0x01/1/5");
    assert_eq!(u16::from_le_bytes([st2[0], st2[1]]) & 0x0100, 0);
    assert_eq!(bus.get_attr(0x03, 1, 6), Ok(vec![1]));
    assert_eq!(bus.get_attr(0x03, 1, 7), Ok(vec![1]));
}

#[test]
fn tier1_f11_exception_status_and_details_coherence() {
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.connect_poll(6, 8, 100);

    // Inject warning + alarm in plant state.
    {
        let mut p = bus.plant_state.borrow_mut();
        p.inject_warning(0x04);
        p.inject_sensor_alarm(0x02);
    }

    // CIP Vol. 1 Table 5A-35.4: the plant supplies a deliberately stale
    // summary. Both common and device bits are active in both detail records.
    assert_eq!(bus.plant_state.borrow().computed_exception_status(), 0x83);
    let expected_status = 0xB3;
    assert_eq!(bus.get_attr(0x30, 1, 12), Ok(vec![expected_status]));
    assert_eq!(
        bus.get_attr(0x30, 1, 13),
        Ok(vec![2, 0x01, 0x00, 2, 0x02, 0x00, 1, 0x00])
    );
    assert_eq!(
        bus.get_attr(0x30, 1, 14),
        Ok(vec![2, 0x00, 0x01, 2, 0x00, 0x04, 1, 0x00])
    );
    assert_eq!(bus.get_attr(0x31, 1, 7), Ok(vec![2]));

    // Poll Input Assembly 6 byte 0 must match 0x30/1/12.
    let poll_in = bus.poll_once(&[0, 0xe8, 0x03]);
    assert_eq!(poll_in[0], expected_status);

    // Trigger Supervisor Abort -> Actuator Safe (4) + Alarm coherent on Poll.
    assert_eq!(bus.explicit(0x4b, 0x30, 1, None, &[]), Ok((0xcb, vec![])));
    assert_eq!(
        bus.get_attr(0x32, 1, 5),
        Ok(vec![ValveOverride::Safe as u8])
    );
    assert_eq!(bus.get_attr(0x32, 1, 7), Ok(vec![1]));
    let poll_after_abort = bus.poll_once(&[]);
    assert_eq!(poll_after_abort[0] & 0x82, 0x82);
    assert_eq!(poll_after_abort[5], ValveOverride::Safe as u8);
}

#[test]
fn tier2_f11_nv_corruption_and_graceful_fallback_defaults() {
    // Corrupted BOI NV value -> explicit StoreOperationFailure on bind_storage.
    let corrupt_boi = TestNvStore::new();
    corrupt_boi.preseed(3, 1, Some(3), &[0xfe]);
    let mut bus_bad_boi = CanBus::with_baud_and_store(
        DUT_MAC,
        BaudRate::Baud125k,
        DeviceCapabilities::emfc(),
        corrupt_boi,
    );
    assert_eq!(
        bus_bad_boi.bind_store(),
        Err(CipError::StoreOperationFailure)
    );

    // Power cycling cannot convert corrupt stored data to a valid INT.
    // The on-wire reset was acknowledged before the NV read, so a GET
    // exposes the error until the application resets the store on Type 1.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.plant_state
        .borrow_mut()
        .nv_data_types
        .insert((0x31, 1), 0x55);
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.get_attr(0x31, 1, 3), Err((0x09, 0xff)));
    assert_eq!(bus.explicit(0x05, 0x01, 1, None, &[0]), Ok((0x85, vec![])));
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.get_attr(0x31, 1, 3), Err((0x09, 0xff)));
    assert_eq!(bus.explicit(0x05, 0x01, 1, None, &[1]), Ok((0x85, vec![])));
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);
    assert_eq!(bus.get_attr(0x31, 1, 3), Ok(vec![DataType::Int as u8]));
}

#[test]
fn tier2_f11_out_of_range_mac_switch_and_baud_switch_pgm_mode() {
    // Out-of-range/PGM switch mode (Vol. 3 §5-4.2.1/2: default MAC=63 when NV empty).
    let store = TestNvStore::new();
    let mut bus = CanBus::with_baud_switches_and_store(
        63,
        BaudRate::Baud125k,
        Some(devicenet_device::SwitchConfig::software(64, 3)),
        DeviceCapabilities::emfc(),
        store,
    );
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, 63);

    // Switch attributes 8/9 must report switch state (cleanly fails on missing 0x03/1/6..=9 & switch config API).
    let sw_mac = bus.get_attr(0x03, 1, 8);
    let sw_baud = bus.get_attr(0x03, 1, 9);
    assert!(
        matches!(&sw_mac, Ok(bytes) if bytes.len() == 1),
        "0x03/1/8 MACID_Switch_Value missing: {sw_mac:?}"
    );
    assert!(
        matches!(&sw_baud, Ok(bytes) if bytes.len() == 1),
        "0x03/1/9 BaudRate_Switch_Value missing: {sw_baud:?}"
    );

    // In PGM mode, SET 0x03/1/1 = [12] deletes connections and re-runs DupMAC on MAC 12 (Vol. 3 §5-4.2.1).
    assert_eq!(bus.set_attr(0x03, 1, 1, &[12]), Ok(vec![]));
    bus.client = None;
    assert_eq!(bus.dut.state(), NetworkState::Checking);
    bus.bring_dut_online();
    assert!(
        bus.wire
            .iter()
            .any(|(src, f)| *src == 0 && f.id().raw() == (0x407 | (12 << 3))),
        "expected DupMAC frames on new MAC 12 after SET 0x03/1/1"
    );
    bus.allocate_group2(MASTER_MAC, 12);
    assert_eq!(bus.get_attr(0x03, 1, 1), Ok(vec![12]));

    // Software-settable (PGM) Baud checks on MAC 12: invalid Baud > 2 -> 0x09, valid 250k -> Ok, Reset Type 0 applies.
    assert_eq!(
        bus.set_attr(0x03, 1, 2, &[3]),
        Err((0x09, 0xff)),
        "invalid Baud > 2 in PGM mode must return 0x09 (Invalid_Attribute_Value)"
    );
    assert_eq!(bus.set_attr(0x03, 1, 2, &[1]), Ok(vec![]));
    assert_eq!(bus.explicit(0x05, 0x01, 1, None, &[0]), Ok((0x85, vec![])));
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, 12);
    assert_eq!(
        bus.get_attr(0x03, 1, 2),
        Ok(vec![BaudRate::Baud250k.as_u8()])
    );
}

#[test]
fn tier2_f11_set_mac_via_0x03_rejected_when_hw_switch_active() {
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.bind_store().unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(bus.get_attr(0x03, 1, 8), Ok(vec![DUT_MAC]));
    assert_eq!(bus.set_attr(0x03, 1, 1, &[15]), Err((0x0e, 0xff)));
}

#[test]
fn tier2_f11_corrupted_gas_cal_nv_selection_rejected_or_recovered() {
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.plant_state.borrow_mut().raw_corrupt_gas_cal = Some(999);
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    let res = bus.get_attr(0x31, 1, 35);
    assert!(
        matches!(res, Err((0x09 | 0x0c, _)))
            || matches!(&res, Ok(b) if b == &0u16.to_le_bytes() || b == &1u16.to_le_bytes()),
        "corrupted gas cal NV selection (999) must not pass unvalidated on wire, got {res:?}"
    );
}

#[test]
fn tier2_f11_identity_status_bits_across_emfc_and_network_states() {
    // CIP Vol. 1 Table 5A-2.6 Extended Device Status & Fault bits.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc());
    bus.dut
        .select_poll(IoAssemblyPair::new(Some(6), Some(8)))
        .unwrap();
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Online, no established I/O yet -> Owned (1) + ExtStatus 3 (0x0031)
    assert_eq!(
        bus.get_attr(0x01, 1, 5),
        Ok(0x0031u16.to_le_bytes().to_vec())
    );

    // Establish Poll -> Idle I/O (ExtStatus 7 -> 0x0071)
    bus.configure_poll(50);
    assert_eq!(
        bus.get_attr(0x01, 1, 5),
        Ok(0x0071u16.to_le_bytes().to_vec())
    );

    // Send non-empty Poll -> Run (ExtStatus 6 -> 0x0061)
    let _ = bus.poll_once(&[0, 100, 0]);
    assert_eq!(
        bus.get_attr(0x01, 1, 5),
        Ok(0x0061u16.to_le_bytes().to_vec())
    );

    // Abort state -> Major Recoverable Fault (0x0400) + ExtStatus 5 -> 0x0451
    bus.plant_state.borrow_mut().supervisor_state = SupervisorState::Abort;
    assert_eq!(
        bus.get_attr(0x01, 1, 5),
        Ok(0x0451u16.to_le_bytes().to_vec())
    );

    // CriticalFault state -> Major Unrecoverable Fault (0x0800) + ExtStatus 5 -> 0x0851
    bus.plant_state.borrow_mut().supervisor_state = SupervisorState::CriticalFault;
    assert_eq!(
        bus.get_attr(0x01, 1, 5),
        Ok(0x0851u16.to_le_bytes().to_vec())
    );

    // Clear fault & let Poll time out (4 * 50 + 10ms) -> TimedOut (ExtStatus 2 -> 0x0021)
    bus.plant_state.borrow_mut().supervisor_state = SupervisorState::Idle;
    bus.advance(220);
    assert_eq!(
        bus.get_attr(0x01, 1, 5),
        Ok(0x0021u16.to_le_bytes().to_vec())
    );

    // Bus-Off with BOI=0 -> CommunicationFault
    bus.dut.bus_off();
    assert_eq!(bus.dut.state(), NetworkState::CommunicationFault);
}
