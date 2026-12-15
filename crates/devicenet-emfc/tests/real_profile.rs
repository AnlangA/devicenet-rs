//! CIP Volume 1 Ed. 3.37 §§5A-36.6.1, 5A-37.5.1, 5A-38.6.3 and 6-39.7/8.
//! These REAL arrays use engineering values with fractional parts, distinct
//! from the samples supplied by the integer backend.

use core::cell::Cell;
use devicenet_core::{
    AssemblyEndpoint, CanFrame, CanId, CipError, ExplicitError, IoAssemblyPair, IoReassembly,
    MacId, Node, ObjectDictionary, ObjectPath, PredefinedConnection, Request, ResetKind, TxOutcome,
};
use devicenet_emfc::cip_semiconductor_objects::{
    ExceptionStatus, IntInputs, IntOutputCommand, IntUpstream, RealInputs, RealOutputCommand,
    RealUpstream, StandardValue, SupervisorState, ValveOverride,
};
use devicenet_emfc::{
    DataType, Device, DeviceCapabilities, DeviceConfig, Emfc, EmfcDevice, ProductIdentity,
    SemiconductorDevice, identity, new_device,
};

#[derive(Default)]
struct Plant {
    real_reads: Cell<usize>,
    last_command: Option<RealOutputCommand>,
    stored: Option<u8>,
    fail_save: bool,
    executing: bool,
    custom_real: Option<RealInputs>,
}

impl SemiconductorDevice for Plant {
    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        Ok(if self.executing {
            SupervisorState::Executing
        } else {
            SupervisorState::Idle
        })
    }

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        if path.attribute == Some(3) {
            return Ok(StandardValue::Usint(
                self.stored.unwrap_or(DataType::Int.as_u8()),
            ));
        }
        Err(CipError::AttributeNotSupported)
    }

    fn write_standard(&mut self, path: ObjectPath, value: StandardValue) -> Result<(), CipError> {
        if path.attribute != Some(3) {
            return Err(CipError::AttributeNotSupported);
        }
        if self.fail_save {
            return Err(CipError::StoreOperationFailure);
        }
        let StandardValue::Usint(code) = value else {
            return Err(CipError::InvalidAttributeValue);
        };
        self.stored = Some(code);
        Ok(())
    }

    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        Ok(IntInputs {
            status: ExceptionStatus::from_bits(1),
            flow: 1024,
            setpoint: 2048,
            valve: 22,
            override_mode: ValveOverride::Normal,
            upstream: Some(IntUpstream {
                pressure: 12,
                temperature: 24,
            }),
        })
    }

    fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
        Ok(())
    }

    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        self.real_reads.set(self.real_reads.get() + 1);
        if let Some(custom) = self.custom_real {
            return Ok(custom);
        }
        Ok(RealInputs {
            status: ExceptionStatus::from_bits(5),
            flow: 1.25,
            setpoint: -2.5,
            valve: 0.125,
            override_mode: ValveOverride::Hold,
            upstream: Some(RealUpstream {
                pressure: 9.25,
                temperature: -18.5,
            }),
        })
    }

    fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
        self.last_command = Some(command);
        Ok(())
    }

    fn reset_application(&mut self, kind: ResetKind) {
        if kind == ResetKind::RestoreDefaults {
            self.stored = Some(DataType::Int.as_u8());
        }
    }
}

fn pair(input: u16, output: u16) -> IoAssemblyPair {
    IoAssemblyPair::new(Some(input), Some(output))
}

fn frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::new(CanId::try_from(id).expect("valid test CAN ID"), data)
        .expect("valid test CAN frame")
}

#[test]
fn all_required_assemblies_have_the_specified_sizes_and_real_byte_layouts() {
    let mut profile =
        Emfc::with_capabilities(Plant::default(), DeviceCapabilities::emfc().with_real());
    for (i, o, il, ol) in [
        (2, 7, 3, 2),
        (6, 8, 8, 3),
        (21, 7, 7, 2),
        (14, 19, 5, 4),
        (18, 20, 14, 5),
        (23, 19, 13, 4),
    ] {
        let conf = profile.poll_mapping(pair(i, o)).unwrap();
        assert_eq!(
            (
                conf.produced.map(AssemblyEndpoint::size),
                conf.consumed.map(AssemblyEndpoint::size),
            ),
            (Some(il), Some(ol))
        );
    }
    assert!(
        profile.poll_mapping(pair(2, 19)).is_err(),
        "mixed INT input and REAL output rejected"
    );
    assert!(
        profile.poll_mapping(pair(23, 8)).is_err(),
        "mixed REAL input and INT output rejected"
    );

    let mut out = [0xcc; 14];
    assert_eq!(
        profile.dispatch(Request::get_attribute(4, 18, 3), &mut out),
        Ok(14)
    );
    // [status, flow(4), setpoint(4), override(1), valve(4)]
    assert_eq!(
        out,
        [5, 0, 0, 0xa0, 0x3f, 0, 0, 0x20, 0xc0, 3, 0, 0, 0, 0x3e]
    );
    assert_eq!(profile.app().real_reads.get(), 1);
    assert_eq!(
        profile.dispatch(Request::get_attribute(4, 23, 3), &mut out),
        Ok(13)
    );
    assert_eq!(
        &out[..13],
        &[5, 0, 0, 0xa0, 0x3f, 0, 0, 0x14, 0x41, 0, 0, 0x94, 0xc1]
    );
    assert_eq!(
        profile.dispatch(
            Request::set_attribute(4, 20, 3, &[2, 0, 0, 0x20, 0x40]),
            &mut [],
        ),
        Ok(0)
    );
    assert_eq!(
        profile.app().last_command,
        Some(RealOutputCommand::OverrideAndSetpoint {
            override_mode: ValveOverride::Open,
            setpoint: 2.5,
        })
    );
    assert_eq!(
        profile.dispatch(Request::set_attribute(4, 20, 3, &[5, 0, 0, 0, 0]), &mut [],),
        Err(ExplicitError::from(CipError::InvalidAttributeValue))
    );
    assert_eq!(
        profile.app().last_command,
        Some(RealOutputCommand::OverrideAndSetpoint {
            override_mode: ValveOverride::Open,
            setpoint: 2.5,
        })
    );
}

fn exchange(node: &mut impl Node, id: u16, payload: &[u8], reply: &[u8]) {
    node.on_frame(&frame(id, payload))
        .expect("node accepts test request frame");
    assert_eq!(
        node.pending_frame(),
        Some(&frame(0x413, reply)),
        "expected explicit reply frame on 0x413"
    );
    node.tx_result(TxOutcome::Sent);
}

#[test]
fn wire_establishment_and_release_control_the_device_wide_format() {
    // Volume 3 Ed. 1.16 §§3-5 and 3-11: Allocation configures the Poll
    // connection. Setting its EPR establishes it and selects its representations.
    let mut dut: EmfcDevice<Plant> = new_device(
        DeviceConfig::group2_only(
            MacId::new(2).unwrap(),
            identity(ProductIdentity {
                vendor_id: 1,
                product_code: 1,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 1,
            }),
        ),
        Plant::default(),
        DeviceCapabilities::emfc().with_real(),
    );
    dut.select_poll(pair(18, 20)).unwrap();
    let mut out = [0; 8];
    let flow = Request::get_attribute(0x31, 1, 6);
    assert_eq!(dut.dispatch(flow, &mut out), Ok(2));
    dut.tx_result(TxOutcome::Sent);
    dut.on_time(1000);
    dut.tx_result(TxOutcome::Sent);
    dut.on_time(2000);
    exchange(&mut dut, 0x416, &[1, 0x4b, 3, 1, 3, 1], &[1, 0xcb, 0]);
    assert_eq!(dut.dispatch(flow, &mut out), Ok(2));
    exchange(
        &mut dut,
        0x414,
        &[1, 0x10, 5, 2, 9, 10, 0],
        &[1, 0x90, 10, 0],
    );
    for (class, inst) in [(0x31, 1), (0x31, 2), (0x31, 3), (0x32, 1), (0x33, 1)] {
        assert_eq!(
            dut.dispatch(Request::get_attribute(class, inst, 3), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], DataType::Real.as_u8());
    }
    assert_eq!(dut.dispatch(flow, &mut out), Ok(4));
    assert_eq!(&out[..4], &1.25f32.to_le_bytes());
    // ExceptionStatus (0x30/1/12) follows REAL active representation
    assert_eq!(
        dut.dispatch(Request::get_attribute(0x30, 1, 12), &mut out),
        Ok(1)
    );
    assert_eq!(out[0], 5);
    assert_eq!(
        dut.dictionary()
            .validate_io_assemblies(IoAssemblyPair::new(Some(2), None)),
        Err(CipError::ObjectStateConflict)
    );
    assert_eq!(
        dut.dispatch(Request::set_attribute(0x31, 1, 3, &[0xc3]), &mut []),
        Err(ExplicitError::from(CipError::ObjectStateConflict))
    );
    exchange(&mut dut, 0x416, &[1, 0x4c, 3, 1, 3], &[1, 0xcc]);
    assert_eq!(dut.dispatch(flow, &mut out), Ok(4));
    dut.select_poll(pair(2, 7)).unwrap();
    assert_eq!(dut.dispatch(flow, &mut out), Ok(4));
    exchange(&mut dut, 0x416, &[1, 0x4b, 3, 1, 3, 1], &[1, 0xcb, 0]);
    exchange(
        &mut dut,
        0x414,
        &[1, 0x10, 5, 2, 9, 10, 0],
        &[1, 0x90, 10, 0],
    );
    assert_eq!(dut.dispatch(flow, &mut out), Ok(2));
    assert_eq!(&out[..2], &1024_i16.to_le_bytes());
    assert_eq!(
        dut.dispatch(Request::get_attribute(0x30, 1, 12), &mut out),
        Ok(1)
    );
    assert_eq!(out[0], 1);
}

#[test]
fn manual_data_type_changes_commit_only_after_idle_and_nv_validation() {
    let mut profile =
        Emfc::with_capabilities(Plant::default(), DeviceCapabilities::emfc().with_real());
    let mut out = [0; 4];
    let kind = Request::get_attribute(0x31, 2, 3);
    assert_eq!(profile.dispatch(kind, &mut out), Ok(1));
    assert_eq!(out[0], 0xc3);
    let set = Request::set_attribute(0x31, 2, 3, &[0xca]);
    profile.app_mut().executing = true;
    assert_eq!(
        profile.dispatch(set, &mut []),
        Err(ExplicitError::from(CipError::ObjectStateConflict))
    );
    assert_eq!(profile.app().stored, None);
    profile.app_mut().executing = false;
    profile.app_mut().fail_save = true;
    assert_eq!(
        profile.dispatch(set, &mut []),
        Err(ExplicitError::from(CipError::StoreOperationFailure))
    );
    assert_eq!(profile.dispatch(kind, &mut out), Ok(1));
    assert_eq!(out[0], 0xc3);
    profile.app_mut().fail_save = false;
    assert_eq!(profile.dispatch(set, &mut []), Ok(0));
    assert_eq!(
        profile.dispatch(Request::get_attribute(0x31, 2, 6), &mut out),
        Ok(4)
    );
    assert_eq!(out, 9.25f32.to_le_bytes());
    profile.reset_application(ResetKind::PowerCycle);
    assert_eq!(profile.dispatch(kind, &mut out), Ok(1));
    assert_eq!(out[0], 0xca);
    profile.reset_application(ResetKind::RestoreDefaults);
    assert_eq!(profile.dispatch(kind, &mut out), Ok(1));
    assert_eq!(out[0], 0xc3);
    assert!(
        core::mem::size_of::<Device<Emfc<Plant>>>() > 0,
        "Device<Emfc<Plant>> is sized"
    );
}

fn drain_cos_reassembly(
    dut: &mut EmfcDevice<Plant, devicenet_emfc::NoStorage, 64, 32>,
    reasm: &mut IoReassembly,
) -> Vec<u8> {
    let mut image = [0u8; 32];
    let mut completed = None;
    for _ in 0..4 {
        let Some(tx) = dut.pending_frame().copied() else {
            break;
        };
        assert_eq!(tx.id().raw(), 0x342, "COS frame must use Group 1 MsgID 13");
        if let Some(done) = reasm.receive(&tx, &mut image) {
            completed = Some(done.to_vec());
        }
        dut.tx_result(TxOutcome::Sent);
    }
    completed.expect("fragmented 14-byte COS production completed")
}

#[test]
fn real_cos_negative_zero_oscillation_produces_no_spurious_cos_frames() {
    let mut plant = Plant::default();
    let neg_zero = RealInputs {
        status: ExceptionStatus::from_bits(0),
        flow: -0.0,
        setpoint: -0.0,
        valve: -0.0,
        override_mode: ValveOverride::Normal,
        upstream: Some(RealUpstream {
            pressure: -0.0,
            temperature: -0.0,
        }),
    };
    plant.custom_real = Some(neg_zero);

    let mut dut: EmfcDevice<Plant, devicenet_emfc::NoStorage, 64, 32> = new_device(
        DeviceConfig::group2_only(
            MacId::new(2).unwrap(),
            identity(ProductIdentity {
                vendor_id: 1,
                product_code: 0x27,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 1,
            }),
        )
        .with_cos_sample_period_ms(10),
        plant,
        DeviceCapabilities::emfc().with_real(),
    );
    let cos_map = dut
        .dictionary()
        .predefined_mapping(PredefinedConnection::ChangeOfState, pair(18, 20))
        .unwrap();
    dut.configure_predefined(PredefinedConnection::ChangeOfState, cos_map)
        .unwrap();

    dut.tx_result(TxOutcome::Sent);
    dut.on_time(1_000);
    dut.tx_result(TxOutcome::Sent);
    dut.on_time(2_000);

    // Allocate Explicit | COS | ACK_SUPPRESS (0x51), then set COS EPR = 1000 ms (0x05/4/9).
    exchange(&mut dut, 0x416, &[1, 0x4b, 3, 1, 0x51, 1], &[1, 0xcb, 0]);
    dut.on_frame(&frame(0x414, &[1, 0x10, 5, 4, 9, 0xe8, 0x03]))
        .unwrap();
    assert_eq!(
        dut.pending_frame(),
        Some(&frame(0x413, &[1, 0x90, 0xe8, 0x03]))
    );
    dut.tx_result(TxOutcome::Sent);

    // Drain initial 14-byte fragmented COS production (2 frames on 0x342) and verify canonical +0.0f32.
    let mut reasm = IoReassembly::new();
    let initial = drain_cos_reassembly(&mut dut, &mut reasm);
    assert_eq!(initial.len(), 14);
    assert_eq!(&initial[1..5], &0.0f32.to_le_bytes());
    assert_eq!(&initial[5..9], &0.0f32.to_le_bytes());
    assert_eq!(initial[9], ValveOverride::Normal.as_u8());
    assert_eq!(&initial[10..14], &0.0f32.to_le_bytes());
    assert!(dut.pending_frame().is_none());

    // Oscillate all REAL inputs between -0.0f32 and +0.0f32 across 10 sample periods (before 1000ms EPR).
    let pos_zero = RealInputs {
        status: ExceptionStatus::from_bits(0),
        flow: 0.0,
        setpoint: 0.0,
        valve: 0.0,
        override_mode: ValveOverride::Normal,
        upstream: Some(RealUpstream {
            pressure: 0.0,
            temperature: 0.0,
        }),
    };
    let mut now = 2_000u64;
    for step in 0..10u64 {
        dut.dictionary_mut().app_mut().custom_real =
            Some(if step % 2 == 0 { pos_zero } else { neg_zero });
        now += 10;
        dut.on_time(now);
        assert!(
            dut.pending_frame().is_none(),
            "oscillating -0.0f32/+0.0f32 at step {step} must not emit spurious COS frame"
        );
    }

    // Real change to 3.5f32 triggers COS on next sample tick.
    dut.dictionary_mut().app_mut().custom_real = Some(RealInputs {
        flow: 3.5,
        ..pos_zero
    });
    now += 10;
    dut.on_time(now);
    let changed = drain_cos_reassembly(&mut dut, &mut reasm);
    assert_eq!(&changed[1..5], &3.5f32.to_le_bytes());
}
