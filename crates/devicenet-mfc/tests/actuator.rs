//! CIP Volume 1 Ed. 3.37, Tables 5A-37.4 and 6-29.7/8.

use core::cell::Cell;
use devicenet_core::{CipError, ExplicitError, IoAssemblyPair, ObjectDictionary, Request};
use devicenet_mfc::cip_semiconductor_objects::{
    ExceptionStatus, IntInputs, IntOutputCommand, RealInputs, RealOutputCommand, ValveOverride,
};
use devicenet_mfc::{DEFAULT_POLL_MAPPING, DeviceCapabilities, Mfc, SemiconductorDevice};

struct Controller {
    mode: ValveOverride,
    setpoint: i16,
    valve: i16,
    samples: Cell<usize>,
    writes: Vec<IntOutputCommand>,
    reject: bool,
}

impl Controller {
    fn new() -> Self {
        Self {
            mode: ValveOverride::Open,
            setpoint: 0x1234,
            valve: -300,
            samples: Cell::new(0),
            writes: Vec::new(),
            reject: false,
        }
    }
}

impl SemiconductorDevice for Controller {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        self.samples.set(self.samples.get() + 1);
        Ok(IntInputs {
            status: ExceptionStatus::from_bits(1),
            flow: -0x1234,
            setpoint: self.setpoint,
            valve: self.valve,
            override_mode: self.mode,
            upstream: None,
        })
    }

    fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
        self.writes.push(command);
        if self.reject {
            return Err(CipError::ObjectStateConflict);
        }
        if let Some(sp) = command.setpoint() {
            self.setpoint = sp;
        }
        if let Some(v) = command.valve() {
            self.valve = v;
        }
        if let Some(mode) = command.override_mode() {
            self.mode = mode;
        }
        Ok(())
    }
}

struct MinimalNoActuator;

impl SemiconductorDevice for MinimalNoActuator {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        Ok(IntInputs::default())
    }

    fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
        Ok(())
    }
}

struct DualFormat(Controller);

impl SemiconductorDevice for DualFormat {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        self.0.int_inputs()
    }

    fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
        self.0.apply_int_outputs(command)
    }

    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        Ok(RealInputs {
            status: ExceptionStatus::from_bits(6),
            flow: 1.5,
            setpoint: 2.75,
            valve: 0.25,
            override_mode: ValveOverride::Normal,
            upstream: None,
        })
    }

    fn apply_real_outputs(&mut self, _command: RealOutputCommand) -> Result<(), CipError> {
        Err(CipError::ObjectStateConflict)
    }
}

fn pair(input: u16, output: u16) -> IoAssemblyPair {
    IoAssemblyPair::new(Some(input), Some(output))
}

#[test]
fn all_mfc_assemblies_preserve_the_numeric_lock_until_the_last_connection_closes() {
    // CIP Volume 1 Ed. 3.37 §6-29.4 and §6-29.6.
    let mut mfc = Mfc::with_capabilities(
        DualFormat(Controller::new()),
        DeviceCapabilities::mfc_with_actuator().with_real(),
    );
    for (input, output, len_in, len_out) in
        [(2, 7, 3, 2), (6, 8, 8, 3), (14, 19, 5, 4), (18, 20, 14, 5)]
    {
        let poll = mfc.poll_mapping(pair(input, output)).unwrap();
        assert_eq!(
            (
                poll.produced.map(devicenet_core::AssemblyEndpoint::size),
                poll.consumed.map(devicenet_core::AssemblyEndpoint::size),
            ),
            (Some(len_in), Some(len_out))
        );
    }
    assert!(
        mfc.poll_mapping(pair(23, 19)).is_err(),
        "EMFC assembly 23 rejected on MFC"
    );
    mfc.validate_io_assemblies(pair(14, 19)).unwrap();
    mfc.io_connection_opened(pair(14, 19));
    mfc.validate_io_assemblies(IoAssemblyPair::new(Some(18), None))
        .unwrap();
    mfc.io_connection_opened(IoAssemblyPair::new(Some(18), None));
    mfc.io_connection_closed(pair(14, 19));
    assert_eq!(
        mfc.validate_io_assemblies(pair(2, 7)),
        Err(CipError::ObjectStateConflict)
    );
    mfc.io_connection_closed(IoAssemblyPair::new(Some(18), None));
    assert!(
        mfc.poll_mapping(pair(2, 7)).is_ok(),
        "INT pair permitted once REAL connections close"
    );

    // After closing REAL I/O, setting Data_Type = REAL across all active S-series objects
    // selects REAL coherently for explicit 0x33/1/6 and 0x30/1/12.
    for class in [0x31, 0x32, 0x33] {
        assert_eq!(
            mfc.dispatch(Request::set_attribute(class, 1, 3, &[0xca]), &mut []),
            Ok(0)
        );
    }
    let mut value = [0; 4];
    assert_eq!(
        mfc.dispatch(Request::get_attribute(0x33, 1, 6), &mut value),
        Ok(4)
    );
    assert_eq!(value, 2.75f32.to_le_bytes());
    assert_eq!(
        mfc.dispatch(Request::get_attribute(0x30, 1, 12), &mut value),
        Ok(1)
    );
    assert_eq!(value[0], 6);
}

#[test]
fn assembly_six_encodes_one_sample_in_little_endian_field_order() {
    let mut device =
        Mfc::with_capabilities(Controller::new(), DeviceCapabilities::mfc_with_actuator());
    let poll = device.poll_mapping(pair(6, 8)).unwrap();
    assert_eq!(
        (
            poll.produced.map(devicenet_core::AssemblyEndpoint::size),
            poll.consumed.map(devicenet_core::AssemblyEndpoint::size),
        ),
        (Some(8), Some(3))
    );
    assert_eq!(
        device.poll_mapping(pair(8, 6)),
        Err(CipError::InvalidAttributeValue)
    );
    assert_eq!(
        device.poll_mapping(pair(2, 7)).unwrap(),
        DEFAULT_POLL_MAPPING
    );
    assert_eq!(device.app().samples.get(), 0);
    let mut bytes = [0xee; 9];
    assert_eq!(
        device.dispatch(Request::get_attribute(4, 6, 3), &mut bytes),
        Ok(8)
    );
    // [status, flow_lo, flow_hi, sp_lo, sp_hi, override, valve_lo, valve_hi]
    assert_eq!(bytes, [1, 0xcc, 0xed, 0x34, 0x12, 2, 0xd4, 0xfe, 0xee]);
    assert_eq!(device.app().samples.get(), 1);

    for (class, attribute, expected) in [
        (0x32, 6, &bytes[6..8]),
        (0x32, 5, &bytes[5..6]),
        (0x33, 6, &bytes[3..5]),
    ] {
        let mut explicit = [0; 2];
        assert_eq!(
            device.dispatch(Request::get_attribute(class, 1, attribute), &mut explicit),
            Ok(expected.len())
        );
        assert_eq!(&explicit[..expected.len()], expected);
    }
    assert_eq!(device.app().samples.get(), 4);
    assert!(
        device.app().writes.is_empty(),
        "read operations never write"
    );
}

#[test]
fn assembly_eight_and_single_attribute_writes_preserve_which_fields_changed() {
    let mut device =
        Mfc::with_capabilities(Controller::new(), DeviceCapabilities::mfc_with_actuator());
    assert_eq!(
        device.dispatch(Request::set_attribute(4, 8, 3, &[3, 0xef, 0xbe]), &mut []),
        Ok(0)
    );
    assert_eq!(
        (device.app().mode, device.app().setpoint),
        (ValveOverride::Hold, -16657)
    );
    assert_eq!(
        device.dispatch(Request::set_attribute(0x32, 1, 5, &[1]), &mut []),
        Ok(0)
    );
    assert_eq!(
        (device.app().mode, device.app().setpoint),
        (ValveOverride::Closed, -16657)
    );
    assert_eq!(
        device.dispatch(Request::set_attribute(0x33, 1, 6, &[0x12, 0x34]), &mut []),
        Ok(0)
    );
    assert_eq!(
        (device.app().mode, device.app().setpoint),
        (ValveOverride::Closed, 0x3412)
    );

    assert_eq!(device.app().valve, -300);
    assert_eq!(
        device.dispatch(Request::set_attribute(0x32, 1, 6, &[0x67, 0x45]), &mut []),
        Ok(0)
    );
    assert_eq!(
        (device.app().mode, device.app().setpoint, device.app().valve),
        (ValveOverride::Closed, 0x3412, 0x4567)
    );
    assert_eq!(device.app().samples.get(), 0);
    assert_eq!(
        device.app().writes,
        [
            IntOutputCommand::OverrideAndSetpoint {
                override_mode: ValveOverride::Hold,
                setpoint: -16657,
            },
            IntOutputCommand::Override(ValveOverride::Closed),
            IntOutputCommand::Setpoint(0x3412),
            IntOutputCommand::Valve(0x4567),
        ]
    );
    let mut out = [0; 3];
    assert_eq!(
        device.dispatch(Request::get_attribute(4, 8, 3), &mut out),
        Ok(3)
    );
    assert_eq!(out, [1, 0x12, 0x34]);
    assert_eq!(device.app().samples.get(), 1);
}

#[test]
fn invalid_lengths_and_reserved_modes_are_rejected_before_callback() {
    let mut device =
        Mfc::with_capabilities(Controller::new(), DeviceCapabilities::mfc_with_actuator());
    for (req, error) in [
        (
            Request::set_attribute(4, 8, 3, &[3, 0]),
            CipError::NotEnoughData,
        ),
        (
            Request::set_attribute(4, 8, 3, &[3, 0, 0, 0]),
            CipError::TooMuchData,
        ),
        (
            Request::set_attribute(0x32, 1, 5, &[]),
            CipError::NotEnoughData,
        ),
        (
            Request::set_attribute(0x32, 1, 5, &[0, 1]),
            CipError::TooMuchData,
        ),
        (
            Request::new(0x0E, devicenet_core::ObjectPath::attribute(4, 6, 3), &[0]),
            CipError::TooMuchData,
        ),
    ] {
        assert_eq!(
            device.dispatch(req, &mut []),
            Err(ExplicitError::from(error))
        );
    }
    for mode in 5..=255 {
        assert_eq!(
            device.dispatch(Request::set_attribute(4, 8, 3, &[mode, 0, 0]), &mut []),
            Err(ExplicitError::from(CipError::InvalidAttributeValue))
        );
        assert_eq!(
            device.dispatch(Request::set_attribute(0x32, 1, 5, &[mode]), &mut []),
            Err(ExplicitError::from(CipError::InvalidAttributeValue))
        );
    }
    assert_eq!(
        (device.app().mode, device.app().setpoint),
        (ValveOverride::Open, 0x1234)
    );
    assert_eq!(device.app().samples.get(), 0);
    assert!(
        device.app().writes.is_empty(),
        "malformed writes never reach callback"
    );
}

#[test]
fn application_can_reject_an_entire_update_and_hide_actuator_when_unsupported() {
    let mut device =
        Mfc::with_capabilities(Controller::new(), DeviceCapabilities::mfc_with_actuator());
    device.app_mut().reject = true;
    assert_eq!(
        device.dispatch(Request::set_attribute(4, 8, 3, &[4, 0xcc, 0xed]), &mut [],),
        Err(ExplicitError::from(CipError::ObjectStateConflict))
    );
    assert_eq!(
        device.app().writes,
        [IntOutputCommand::OverrideAndSetpoint {
            override_mode: ValveOverride::Safe,
            setpoint: -0x1234,
        }]
    );
    assert_eq!(
        (device.app().mode, device.app().setpoint),
        (ValveOverride::Open, 0x1234)
    );

    let mut minimal = Mfc::with_capabilities(
        MinimalNoActuator,
        DeviceCapabilities::mfc().without_actuator(),
    );
    let mut out = [0xaa; 8];
    for req in [
        Request::get_attribute(4, 6, 3),
        Request::get_attribute(0x32, 1, 5),
        Request::get_attribute(0x32, 1, 6),
        Request::set_attribute(4, 8, 3, &[0, 0, 0]),
        Request::set_attribute(0x32, 1, 5, &[0]),
    ] {
        // Vol. 1 Ed. 3.37 Table B-1.1. The whole actuator class is disabled,
        // while the Assembly class exists with only a subset of instances.
        let expected = if req.path.class == 0x32 {
            CipError::PathDestinationUnknown
        } else {
            CipError::ObjectDoesNotExist
        };
        assert_eq!(minimal.dispatch(req, &mut out), Err(expected.into()));
        assert_eq!(out, [0xaa; 8]);
    }
}
