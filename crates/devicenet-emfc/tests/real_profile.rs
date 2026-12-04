//! CIP Volume 1 Ed. 3.37 §§5A-36.6.1, 5A-37.5.1, 5A-38.6.3 and 6-39.7/8.
//! These REAL arrays use engineering values with fractional parts, distinct
//! from the samples supplied by the integer backend.

use core::cell::Cell;
use devicenet_core::{
    CanFrame, CipError, MacId, Node, ObjectDictionary, ObjectPath, Request, ResetKind, TxOutcome,
};
use devicenet_emfc::{
    DataType, Device, DeviceCapabilities, DeviceConfig, Emfc, EmfcDevice, IntInputs, IntUpstream,
    OutputUpdate, RealInputs, RealOutputUpdate, RealUpstream, SemiconductorDevice, StandardValue,
    SupervisorState, ValveOverride, new_device,
};

#[derive(Default)]
struct Plant {
    real_reads: Cell<usize>,
    last_command: Option<RealOutputUpdate>,
    stored: Option<u8>,
    fail_save: bool,
    executing: bool,
}

impl SemiconductorDevice for Plant {
    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities::emfc().with_real()
    }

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
                self.stored.unwrap_or(DataType::Int as u8),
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

    fn int_inputs(&self) -> IntInputs {
        IntInputs {
            status: 1,
            flow: 1024,
            setpoint: 2048,
            valve: 22,
            override_mode: ValveOverride::Normal,
            upstream: Some(IntUpstream {
                pressure: 12,
                temperature: 24,
            }),
        }
    }

    fn apply_int_outputs(&mut self, _: OutputUpdate) -> Result<(), CipError> {
        Ok(())
    }

    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        self.real_reads.set(self.real_reads.get() + 1);
        Ok(RealInputs {
            status: 5,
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

    fn apply_real_outputs(&mut self, update: RealOutputUpdate) -> Result<(), CipError> {
        self.last_command = Some(update);
        Ok(())
    }

    fn reset_application(&mut self, kind: ResetKind) {
        if kind == ResetKind::RestoreDefaults {
            self.stored = Some(DataType::Int as u8);
        }
    }
}

fn req(class: u16, instance: u16, attr: u16, service: u8, data: &[u8]) -> Request<'_> {
    Request {
        path: ObjectPath {
            class,
            instance,
            attribute: Some(attr),
        },
        service,
        data,
    }
}

#[test]
fn all_required_assemblies_have_the_specified_sizes_and_real_byte_layouts() {
    let mut profile = Emfc::new(Plant::default());
    for (i, o, il, ol) in [
        (2, 7, 3, 2),
        (6, 8, 8, 3),
        (21, 7, 7, 2),
        (14, 19, 5, 4),
        (18, 20, 14, 5),
        (23, 19, 13, 4),
    ] {
        let conf = profile.poll_config(i, o).unwrap();
        assert_eq!((conf.input_size, conf.output_size), (il, ol));
    }
    assert!(profile.poll_config(2, 19).is_err());
    assert!(profile.poll_config(23, 8).is_err());

    let mut out = [0xcc; 14];
    assert_eq!(profile.dispatch(req(4, 18, 3, 14, &[]), &mut out), Ok(14));
    // [status, flow(4), setpoint(4), valve(4), override(1)]
    assert_eq!(
        out,
        [5, 0, 0, 0xa0, 0x3f, 0, 0, 0x20, 0xc0, 0, 0, 0, 0x3e, 3]
    );
    assert_eq!(profile.app().real_reads.get(), 1);
    assert_eq!(profile.dispatch(req(4, 23, 3, 14, &[]), &mut out), Ok(13));
    assert_eq!(
        &out[..13],
        &[5, 0, 0, 0xa0, 0x3f, 0, 0, 0x14, 0x41, 0, 0, 0x94, 0xc1]
    );
    assert_eq!(
        profile.dispatch(req(4, 20, 3, 16, &[2, 0, 0, 0x20, 0x40]), &mut []),
        Ok(0)
    );
    assert_eq!(
        profile.app().last_command,
        Some(RealOutputUpdate {
            override_mode: Some(ValveOverride::Open),
            setpoint: Some(2.5),
            valve: None,
        })
    );
    assert_eq!(
        profile.dispatch(req(4, 20, 3, 16, &[5, 0, 0, 0, 0]), &mut []),
        Err(CipError::InvalidAttributeValue)
    );
    assert_eq!(
        profile.app().last_command,
        Some(RealOutputUpdate {
            override_mode: Some(ValveOverride::Open),
            setpoint: Some(2.5),
            valve: None,
        })
    );
}

fn exchange(node: &mut impl Node, id: u16, payload: &[u8], reply: &[u8]) {
    node.on_frame(&CanFrame::new(id, payload).unwrap()).unwrap();
    assert_eq!(
        node.pending_tx(),
        Some(&CanFrame::new(0x413, reply).unwrap())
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
            devicenet_emfc::identity(1, 1, 1, 0, 1),
        ),
        Plant::default(),
    );
    dut.select_poll(18, 20).unwrap();
    let mut out = [0; 8];
    let flow = req(0x31, 1, 6, 14, &[]);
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
        assert_eq!(dut.dispatch(req(class, inst, 3, 14, &[]), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Real as u8);
    }
    assert_eq!(dut.dispatch(flow, &mut out), Ok(4));
    assert_eq!(&out[..4], &1.25f32.to_le_bytes());
    // ExceptionStatus (0x30/1/12) follows REAL active representation
    assert_eq!(dut.dispatch(req(0x30, 1, 12, 14, &[]), &mut out), Ok(1));
    assert_eq!(out[0], 5);
    assert_eq!(
        dut.dictionary().validate_io_assemblies(Some(2), None),
        Err(CipError::ObjectStateConflict)
    );
    assert_eq!(
        dut.dispatch(req(0x31, 1, 3, 16, &[0xc3]), &mut []),
        Err(CipError::ObjectStateConflict)
    );
    exchange(&mut dut, 0x416, &[1, 0x4c, 3, 1, 3], &[1, 0xcc]);
    assert_eq!(dut.dispatch(flow, &mut out), Ok(4));
    dut.select_poll(2, 7).unwrap();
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
    assert_eq!(dut.dispatch(req(0x30, 1, 12, 14, &[]), &mut out), Ok(1));
    assert_eq!(out[0], 1);
}

#[test]
fn manual_data_type_changes_commit_only_after_idle_and_nv_validation() {
    let mut profile = Emfc::new(Plant::default());
    let mut out = [0; 4];
    let kind = req(0x31, 2, 3, 14, &[]);
    assert_eq!(profile.dispatch(kind, &mut out), Ok(1));
    assert_eq!(out[0], 0xc3);
    let set = req(0x31, 2, 3, 16, &[0xca]);
    profile.app_mut().executing = true;
    assert_eq!(
        profile.dispatch(set, &mut []),
        Err(CipError::ObjectStateConflict)
    );
    assert_eq!(profile.app().stored, None);
    profile.app_mut().executing = false;
    profile.app_mut().fail_save = true;
    assert_eq!(
        profile.dispatch(set, &mut []),
        Err(CipError::StoreOperationFailure)
    );
    assert_eq!(profile.dispatch(kind, &mut out), Ok(1));
    assert_eq!(out[0], 0xc3);
    profile.app_mut().fail_save = false;
    assert_eq!(profile.dispatch(set, &mut []), Ok(0));
    assert_eq!(profile.dispatch(req(0x31, 2, 6, 14, &[]), &mut out), Ok(4));
    assert_eq!(out, 9.25f32.to_le_bytes());
    profile.reset_application(ResetKind::PowerCycle);
    assert_eq!(profile.dispatch(kind, &mut out), Ok(1));
    assert_eq!(out[0], 0xca);
    profile.reset_application(ResetKind::RestoreDefaults);
    assert_eq!(profile.dispatch(kind, &mut out), Ok(1));
    assert_eq!(out[0], 0xc3);
    let _ = core::mem::size_of::<Device<Emfc<Plant>>>();
}
