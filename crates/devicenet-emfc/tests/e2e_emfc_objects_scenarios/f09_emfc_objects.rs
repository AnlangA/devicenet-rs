//! Feature #9 E2E Tests: Semiconductor EMFC Objects (`0x30..=0x34`) & Profile (`0x27`).

use cip_semiconductor_objects::{DataType, DeviceCapabilities, SupervisorState, ValveOverride};

use crate::harness::{CanBus, DUT_MAC, MASTER_MAC};

#[test]
fn tier1_f09_supervisor_attrs_and_strict_services() {
    // CIP Vol. 1 Ed. 3.37 §5A-35 (S-Device Supervisor).
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(bus.get_attr(0x30, 0, 1), Ok(2u16.to_le_bytes().to_vec()));
    for attr in 3..=8 {
        let resp = bus.get_attr(0x30, 1, attr);
        assert!(resp.is_ok(), "0x30/1/{attr} GET failed: {resp:?}");
    }
    assert_eq!(
        bus.get_attr(0x30, 1, 11),
        Ok(vec![SupervisorState::Idle as u8])
    );
    assert_eq!(bus.get_attr(0x30, 1, 12), Ok(vec![0]));
    assert_eq!(bus.get_attr(0x30, 1, 13).unwrap().len(), 8);
    assert_eq!(bus.get_attr(0x30, 1, 14).unwrap().len(), 8);
    assert_eq!(bus.get_attr(0x30, 1, 15), Ok(vec![1]));
    assert_eq!(bus.get_attr(0x30, 1, 16), Ok(vec![1]));
    assert_eq!(bus.set_attr(0x30, 1, 15, &[0]), Ok(vec![]));
    assert_eq!(bus.get_attr(0x30, 1, 15), Ok(vec![0]));

    // Perform_Diagnostics (0x4E) with standard TestID 0 and manufacturer-specific TestID 128.
    // EMFC defines no 64..=127 TestIDs (CIP Vol. 1 Table 5A-35.10 / §6-39.9.1 / CIP PCTS §4.33 Step 5.2).
    assert_eq!(bus.explicit(0x4e, 0x30, 1, None, &[0]), Ok((0xce, vec![])));
    assert_eq!(bus.plant_state.borrow().last_diag_id, Some(0));
    assert_eq!(
        bus.explicit(0x4e, 0x30, 1, None, &[128]),
        Ok((0xce, vec![]))
    );
    assert_eq!(bus.plant_state.borrow().last_diag_id, Some(128));

    // Strict CIP Vol. 1 §5A-35.4 service codes: Start(0x06), Stop(0x07), Abort(0x4B), Recover(0x4C), Reset(0x05).
    assert_eq!(bus.explicit(0x06, 0x30, 1, None, &[]), Ok((0x86, vec![])));
    assert_eq!(
        bus.get_attr(0x30, 1, 11),
        Ok(vec![SupervisorState::Executing as u8])
    );
    assert_eq!(bus.explicit(0x07, 0x30, 1, None, &[]), Ok((0x87, vec![])));
    assert_eq!(
        bus.get_attr(0x30, 1, 11),
        Ok(vec![SupervisorState::Idle as u8])
    );
    assert_eq!(bus.explicit(0x06, 0x30, 1, None, &[]), Ok((0x86, vec![])));
    assert_eq!(bus.explicit(0x4b, 0x30, 1, None, &[]), Ok((0xcb, vec![])));
    assert_eq!(
        bus.get_attr(0x30, 1, 11),
        Ok(vec![SupervisorState::Abort as u8])
    );
    assert_eq!(bus.explicit(0x4c, 0x30, 1, None, &[]), Ok((0xcc, vec![])));
    assert_eq!(
        bus.get_attr(0x30, 1, 11),
        Ok(vec![SupervisorState::Idle as u8])
    );
    assert_eq!(bus.explicit(0x05, 0x30, 1, None, &[0]), Ok((0x85, vec![])));
}

#[test]
fn tier1_f09_analog_sensor_three_instances_cal_and_attr35() {
    // CIP Vol. 1 Ed. 3.37 §5A-36, §6-39.4 Table 6-39.2; CIP PCTS §4.34 p.272/281.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.plant_state.borrow_mut().flow_int = 250;
    bus.plant_state.borrow_mut().pressure_int = 1020;
    bus.plant_state.borrow_mut().temperature_int = 298;
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(bus.get_attr(0x31, 0, 2), Ok(3u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x31, 0, 3), Ok(3u16.to_le_bytes().to_vec()));

    // Instance 1 (Flow) has Subclass 01 (Attr 99 = UINT 1); Instances 2 & 3 do not.
    assert_eq!(bus.get_attr(0x31, 1, 99), Ok(1u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x31, 2, 99), Err((0x14, 0xff)));
    assert_eq!(bus.get_attr(0x31, 3, 99), Err((0x14, 0xff)));

    for (inst, expected) in [(1u16, 250i16), (2, 1020), (3, 298)] {
        assert_eq!(bus.get_attr(0x31, inst, 3), Ok(vec![DataType::Int as u8]));
        assert_eq!(bus.get_attr(0x31, inst, 5), Ok(vec![1]));
        assert_eq!(
            bus.get_attr(0x31, inst, 6),
            Ok(expected.to_le_bytes().to_vec())
        );
        assert_eq!(bus.get_attr(0x31, inst, 7), Ok(vec![0]));
    }

    // Attr 35 Calibration_Instance is UINT (2 bytes) per CIP PCTS p.272.
    assert_eq!(
        bus.get_attr(0x31, 1, 35),
        Ok(1u16.to_le_bytes().to_vec()),
        "0x31/1/35 must encode UINT (2 bytes)"
    );
    assert_eq!(bus.set_attr(0x31, 1, 35, &2u16.to_le_bytes()), Ok(vec![]));
    assert_eq!(bus.get_attr(0x31, 1, 35), Ok(2u16.to_le_bytes().to_vec()));

    // Zero_Adjust (0x4B) & Gain_Adjust (0x4C) per CIP PCTS §4.34 p.281.
    assert_eq!(bus.explicit(0x4b, 0x31, 1, None, &[]), Ok((0xcb, vec![])));
    assert_eq!(
        bus.explicit(0x4c, 0x31, 1, None, &[0, 0]),
        Ok((0xcc, vec![]))
    );
}

#[test]
fn tier1_f09_analog_actuator_override_value_status_datatype() {
    // CIP Vol. 1 Ed. 3.37 §5A-37.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(bus.get_attr(0x32, 1, 3), Ok(vec![DataType::Int as u8]));
    assert_eq!(bus.get_attr(0x32, 1, 7), Ok(vec![0]));

    for mode in [
        ValveOverride::Normal,
        ValveOverride::Closed,
        ValveOverride::Open,
        ValveOverride::Hold,
        ValveOverride::Safe,
    ] {
        assert_eq!(bus.set_attr(0x32, 1, 5, &[mode as u8]), Ok(vec![]));
        assert_eq!(bus.get_attr(0x32, 1, 5), Ok(vec![mode as u8]));
    }

    assert_eq!(
        bus.set_attr(0x32, 1, 5, &[ValveOverride::Hold as u8]),
        Ok(vec![])
    );
    assert_eq!(bus.set_attr(0x32, 1, 6, &1234i16.to_le_bytes()), Ok(vec![]));
    assert_eq!(bus.get_attr(0x32, 1, 6), Ok(1234i16.to_le_bytes().to_vec()));
}

#[test]
fn tier1_f09_single_stage_controller_setpoint_and_no_attr8_9() {
    // CIP Vol. 1 Ed. 3.37 §5A-38 & §6-39.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.plant_state
        .borrow_mut()
        .expose_forbidden_controller_attrs = true;
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(bus.get_attr(0x33, 1, 3), Ok(vec![DataType::Int as u8]));
    assert_eq!(bus.set_attr(0x33, 1, 6, &4321i16.to_le_bytes()), Ok(vec![]));
    assert_eq!(bus.get_attr(0x33, 1, 6), Ok(4321i16.to_le_bytes().to_vec()));
    assert_eq!(
        bus.get_attr(0x33, 1, 7),
        Ok(4321i16.to_le_bytes().to_vec()),
        "0x33/1/7 Process_Variable must report current flow matching Data_Type"
    );
    assert_eq!(bus.get_attr(0x33, 1, 10), Ok(vec![0]));

    // Attrs 8 and 9 must be blocked by the EMFC profile itself even if backing device exposes them.
    assert_eq!(bus.get_attr(0x33, 1, 8), Err((0x14, 0xff)));
    assert_eq!(bus.get_attr(0x33, 1, 9), Err((0x14, 0xff)));
}

#[test]
fn tier1_f09_gas_calibration_get_all_instances_and_attrs() {
    // CIP Vol. 1 Ed. 3.37 §5A-39 Tables 5A-39.2 / 5A-39.5; CIP PCTS §4.37.
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Class 0x4B Get_All_Instances returns >= 5 slots (2 + 6*N bytes = 32B).
    let (svc, gas_list) = bus.explicit(0x4b, 0x34, 0, None, &[]).unwrap();
    assert_eq!(svc, 0xcb);
    let count = u16::from_le_bytes([gas_list[0], gas_list[1]]);
    assert!(
        count >= 5,
        "expected >= 5 gas calibration slots, got {count}"
    );
    assert_eq!(gas_list.len(), 2 + usize::from(count) * 6);

    // Class attrs 2/3 must reflect >= 5 instances.
    let max_inst = u16::from_le_bytes(bus.get_attr(0x34, 0, 2).unwrap().try_into().unwrap());
    let num_inst = u16::from_le_bytes(bus.get_attr(0x34, 0, 3).unwrap().try_into().unwrap());
    assert!(
        max_inst >= 5 && num_inst >= 5,
        "0x34 max={max_inst}, num={num_inst}"
    );

    // Instance 1..=5 attributes: 3=Gas_Standard_Number (UINT), 4=Valid_Sensor_Instance (UINT), 5=Gas_Symbol (SHORT_STRING)
    assert_eq!(bus.get_attr(0x34, 1, 3), Ok(13u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x34, 1, 4), Ok(1u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x34, 1, 5), Ok(vec![2, b'N', b'2']));
    assert_eq!(bus.get_attr(0x34, 2, 3), Ok(4u16.to_le_bytes().to_vec()));
    assert_eq!(bus.get_attr(0x34, 2, 5), Ok(vec![2, b'A', b'r']));
}

#[test]
fn tier1_f09_cprofiletest_full_class_scan_0x01_to_0xff() {
    // CT31.4-DN CProfileTest: query 0x01..=0xFF Instance 1 Attr 1 (or 3 for 0x04/0x30..0x34).
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    let supported = [
        0x01u16, 0x02, 0x03, 0x04, 0x05, 0x2b, 0x30, 0x31, 0x32, 0x33, 0x34,
    ];
    for cls in 0x01u16..=0xff {
        let (inst, attr) = match cls {
            0x04 => (2, 4),
            0x30..=0x34 => (1, 3),
            _ => (1, 1),
        };
        let res = bus.get_attr(cls, inst, attr);
        if supported.contains(&cls) {
            assert!(
                res.is_ok(),
                "declared EMFC class 0x{cls:02x}/{inst}/{attr} failed: {res:?}"
            );
        } else {
            // CIP Vol. 1 Ed. 3.37 Table B-1.1, unknown class in path.
            assert_eq!(
                res,
                Err((0x05, 0xff)),
                "undeclared class 0x{cls:02x} must return 0x05 Path_Destination_Unknown"
            );
        }
    }
}

#[test]
fn tier2_f09_supervisor_wrong_state_invalid_diag_and_ro_set() {
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Idle state: Stop (0x07) -> 0x0B/0x0C, Recover (0x4C) -> 0x0B/0x0C
    assert!(matches!(
        bus.explicit(0x07, 0x30, 1, None, &[]),
        Err((0x0b | 0x0c, _))
    ));
    assert!(matches!(
        bus.explicit(0x4c, 0x30, 1, None, &[]),
        Err((0x0b | 0x0c, _))
    ));

    // Abort state: Start (0x06) -> 0x0C
    assert_eq!(bus.explicit(0x4b, 0x30, 1, None, &[]), Ok((0xcb, vec![])));
    assert_eq!(bus.explicit(0x06, 0x30, 1, None, &[]), Err((0x0c, 0xff)));
    assert_eq!(bus.explicit(0x4c, 0x30, 1, None, &[]), Ok((0xcc, vec![])));

    // Perform_Diagnostics reserved/undefined IDs 1..=127 -> 0x20 (CIP PCTS §4.33 Step 5.2)
    for bad_id in [1u8, 32, 63, 64, 127] {
        assert_eq!(
            bus.explicit(0x4e, 0x30, 1, None, &[bad_id]),
            Err((0x20, 0xff)),
            "0x30 Perform_Diagnostics TestID={bad_id} must return 0x20 Invalid_Parameter"
        );
    }

    // RO attrs 3..=8, 11..=14 SET -> 0x0E
    for attr in [3u16, 4, 5, 6, 7, 8, 11, 12, 13, 14] {
        assert_eq!(
            bus.set_attr(0x30, 1, attr, &[0]),
            Err((0x0e, 0xff)),
            "0x30/1/{attr} SET must return 0x0E"
        );
    }
}

#[test]
fn tier2_f09_sensor_invalid_attr35_and_datatype_assembly_conflict() {
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Attr 35 UINT (2B): out-of-range (e.g. 99) -> 0x09, wrong byte length (1B) -> 0x13
    assert_eq!(
        bus.set_attr(0x31, 1, 35, &99u16.to_le_bytes()),
        Err((0x09, 0xff))
    );
    assert_eq!(bus.set_attr(0x31, 1, 35, &[1]), Err((0x13, 0xff)));

    // Zero_Adjust (0x4B) & Gain_Adjust (0x4C) oversized 5B args -> 0x15 Too_Much_Data (CIP PCTS §4.34)
    assert_eq!(
        bus.explicit(0x4b, 0x31, 1, None, &[0; 5]),
        Err((0x15, 0xff))
    );
    assert_eq!(
        bus.explicit(0x4c, 0x31, 1, None, &[0; 5]),
        Err((0x15, 0xff))
    );

    // Data_Type change rejected while Supervisor is Executing -> 0x0C (Object_State_Conflict)
    assert_eq!(bus.explicit(0x06, 0x30, 1, None, &[]), Ok((0x86, vec![])));
    assert_eq!(
        bus.set_attr(0x31, 1, 3, &[DataType::Real as u8]),
        Err((0x0c, 0xff))
    );
    assert_eq!(bus.explicit(0x07, 0x30, 1, None, &[]), Ok((0x87, vec![])));

    // Data_Type vs active Poll Assembly conflict -> 0x0C
    bus.release_group2();
    let mut active_bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    active_bus.connect_poll(2, 7, 100);
    assert_eq!(
        active_bus.set_attr(0x31, 1, 3, &[DataType::Real as u8]),
        Err((0x0c, 0xff))
    );
    assert_eq!(active_bus.set_attr(0x31, 2, 6, &[0, 0]), Err((0x0e, 0xff)));
}

#[test]
fn tier2_f09_actuator_invalid_override_datatype_nonfinite_and_ro_status() {
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    assert_eq!(bus.set_attr(0x32, 1, 5, &[5]), Err((0x09, 0xff)));
    assert_eq!(bus.set_attr(0x32, 1, 3, &[0x99]), Err((0x09, 0xff)));

    // Switch to REAL and reject NaN / +Inf
    assert_eq!(
        bus.set_attr(0x32, 1, 3, &[DataType::Real as u8]),
        Ok(vec![])
    );
    assert_eq!(
        bus.set_attr(0x32, 1, 6, &f32::NAN.to_le_bytes()),
        Err((0x09, 0xff))
    );
    assert_eq!(
        bus.set_attr(0x32, 1, 6, &f32::INFINITY.to_le_bytes()),
        Err((0x09, 0xff))
    );

    // RO Status Attr 7 SET -> 0x0E
    assert_eq!(bus.set_attr(0x32, 1, 7, &[0]), Err((0x0e, 0xff)));
}

#[test]
fn tier2_f09_controller_attr8_9_rejected_ro_status_and_state_conflict() {
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.plant_state
        .borrow_mut()
        .expose_forbidden_controller_attrs = true;
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Attr 8/9 rejected on both GET and SET by EMFC profile even when backing device exposes them
    for attr in [8u16, 9] {
        assert_eq!(bus.get_attr(0x33, 1, attr), Err((0x14, 0xff)));
        assert_eq!(bus.set_attr(0x33, 1, attr, &[0]), Err((0x14, 0xff)));
    }

    // RO Process_Variable Attr 7 & Status Attr 10 SET -> 0x0E
    assert_eq!(bus.set_attr(0x33, 1, 7, &[0, 0]), Err((0x0e, 0xff)));
    assert_eq!(bus.set_attr(0x33, 1, 10, &[0]), Err((0x0e, 0xff)));

    // Executing Supervisor blocks Data_Type Attr 3 change -> 0x0C (Object_State_Conflict)
    bus.plant_state.borrow_mut().supervisor_state = SupervisorState::Executing;
    assert_eq!(
        bus.set_attr(0x33, 1, 3, &[DataType::Real as u8]),
        Err((0x0c, 0xff))
    );

    // Non-Idle/Executing (Abort) Setpoint write -> 0x10 (Device_State_Conflict)
    bus.plant_state.borrow_mut().supervisor_state = SupervisorState::Abort;
    assert_eq!(
        bus.set_attr(0x33, 1, 6, &100i16.to_le_bytes()),
        Err((0x10, 0xff))
    );
}

#[test]
fn tier2_f09_gas_calibration_ro_attrs_invalid_sensor_and_absent_instance() {
    let mut bus = CanBus::new(DUT_MAC, DeviceCapabilities::emfc().with_real());
    bus.bring_dut_online();
    bus.allocate_group2(MASTER_MAC, DUT_MAC);

    // Absent instance -> 0x16
    assert_eq!(bus.get_attr(0x34, 99, 3), Err((0x16, 0xff)));

    // RO attrs 3 and 4 per CIP PCTS §4.37 p.301 -> 0x0E (or 0x09 on invalid sensor)
    assert_eq!(
        bus.set_attr(0x34, 1, 4, &99u16.to_le_bytes()),
        Err((0x0e, 0xff))
    );
    assert_eq!(
        bus.set_attr(0x34, 1, 3, &13u16.to_le_bytes()),
        Err((0x0e, 0xff))
    );
}
