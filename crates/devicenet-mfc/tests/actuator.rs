//! CIP Volume 1 Ed. 3.37, Tables 5A-37.4 and 6-29.7/8.

use core::cell::Cell;
use devicenet_core::{CipError, ObjectDictionary, ObjectPath, Request};
use devicenet_mfc::{
    DeviceCapabilities, IntInputs, Mfc, OutputUpdate, SemiconductorDevice, ValveOverride,
};

const GET: u8 = 0x0e;
const SET: u8 = 0x10;

struct Controller {
    mode: ValveOverride,
    setpoint: i16,
    valve: i16,
    samples: Cell<usize>,
    writes: Vec<OutputUpdate>,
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
    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities::mfc_with_actuator()
    }

    fn int_inputs(&self) -> IntInputs {
        self.samples.set(self.samples.get() + 1);
        IntInputs {
            status: 1,
            flow: -0x1234,
            setpoint: self.setpoint,
            valve: self.valve,
            override_mode: self.mode,
            upstream: None,
        }
    }

    fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
        self.writes.push(update);
        if self.reject {
            return Err(CipError::ObjectStateConflict);
        }
        if let Some(sp) = update.setpoint {
            self.setpoint = sp;
        }
        if let Some(v) = update.valve {
            self.valve = v;
        }
        if let Some(mode) = update.override_mode {
            self.mode = mode;
        }
        Ok(())
    }
}

struct MinimalNoActuator;

impl SemiconductorDevice for MinimalNoActuator {
    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities::mfc()
    }

    fn int_inputs(&self) -> IntInputs {
        IntInputs::default()
    }

    fn apply_int_outputs(&mut self, _update: OutputUpdate) -> Result<(), CipError> {
        Ok(())
    }
}

fn request(service: u8, class: u16, instance: u16, attribute: u16, data: &[u8]) -> Request<'_> {
    Request {
        service,
        path: ObjectPath {
            class,
            instance,
            attribute: Some(attribute),
        },
        data,
    }
}

struct DualFormat(Controller);

impl SemiconductorDevice for DualFormat {
    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities::mfc_with_actuator().with_real()
    }

    fn int_inputs(&self) -> IntInputs {
        self.0.int_inputs()
    }

    fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
        self.0.apply_int_outputs(update)
    }

    fn real_inputs(&self) -> Result<devicenet_mfc::RealInputs, CipError> {
        Ok(devicenet_mfc::RealInputs {
            status: 6,
            flow: 1.5,
            setpoint: 2.75,
            valve: 0.25,
            override_mode: ValveOverride::Normal,
            upstream: None,
        })
    }

    fn apply_real_outputs(&mut self, _: devicenet_mfc::RealOutputUpdate) -> Result<(), CipError> {
        Err(CipError::ObjectStateConflict)
    }
}

#[test]
fn all_mfc_assemblies_preserve_the_numeric_lock_until_the_last_connection_closes() {
    // CIP Volume 1 Ed. 3.37 §6-29.4 and §6-29.6.
    let mut mfc = Mfc::new(DualFormat(Controller::new()));
    for (input, output, len_in, len_out) in
        [(2, 7, 3, 2), (6, 8, 8, 3), (14, 19, 5, 4), (18, 20, 14, 5)]
    {
        let poll = mfc.poll_config(input, output).unwrap();
        assert_eq!((poll.input_size, poll.output_size), (len_in, len_out));
    }
    assert!(mfc.poll_config(23, 19).is_err());
    mfc.validate_io_assemblies(Some(14), Some(19)).unwrap();
    mfc.io_connection_opened(Some(14), Some(19));
    mfc.validate_io_assemblies(Some(18), None).unwrap();
    mfc.io_connection_opened(Some(18), None);
    mfc.io_connection_closed(Some(14), Some(19));
    assert_eq!(
        mfc.validate_io_assemblies(Some(2), Some(7)),
        Err(CipError::ObjectStateConflict)
    );
    mfc.io_connection_closed(Some(18), None);
    assert!(mfc.poll_config(2, 7).is_ok());

    // After closing REAL I/O, setting Data_Type = REAL across all active S-series objects
    // selects REAL coherently for explicit 0x33/1/6 and 0x30/1/12.
    for class in [0x31, 0x32, 0x33] {
        assert_eq!(
            mfc.dispatch(request(SET, class, 1, 3, &[0xca]), &mut []),
            Ok(0)
        );
    }
    let mut value = [0; 4];
    assert_eq!(
        mfc.dispatch(request(GET, 0x33, 1, 6, &[]), &mut value),
        Ok(4)
    );
    assert_eq!(value, 2.75f32.to_le_bytes());
    assert_eq!(
        mfc.dispatch(request(GET, 0x30, 1, 12, &[]), &mut value),
        Ok(1)
    );
    assert_eq!(value[0], 6);
}

#[test]
fn assembly_six_encodes_one_sample_in_little_endian_field_order() {
    let mut device = Mfc::new(Controller::new());
    let poll = device.poll_config(6, 8).unwrap();
    assert_eq!((poll.input_size, poll.output_size), (8, 3));
    assert_eq!(
        device.poll_config(8, 6),
        Err(CipError::InvalidAttributeValue)
    );
    assert_eq!(
        device.poll_config(2, 7).unwrap(),
        devicenet_mfc::DEFAULT_POLL
    );
    assert_eq!(device.app().samples.get(), 0);
    let mut bytes = [0xee; 9];
    assert_eq!(
        device.dispatch(request(GET, 4, 6, 3, &[]), &mut bytes),
        Ok(8)
    );
    // [status, flow_lo, flow_hi, sp_lo, sp_hi, valve_lo, valve_hi, override]
    assert_eq!(bytes, [1, 0xcc, 0xed, 0x34, 0x12, 0xd4, 0xfe, 2, 0xee]);
    assert_eq!(device.app().samples.get(), 1);

    for (class, attribute, expected) in [
        (0x32, 6, &bytes[5..7]),
        (0x32, 5, &bytes[7..8]),
        (0x33, 6, &bytes[3..5]),
    ] {
        let mut explicit = [0; 2];
        assert_eq!(
            device.dispatch(request(GET, class, 1, attribute, &[]), &mut explicit),
            Ok(expected.len())
        );
        assert_eq!(&explicit[..expected.len()], expected);
    }
    assert_eq!(device.app().samples.get(), 4);
    assert!(device.app().writes.is_empty());
}

#[test]
fn assembly_eight_and_single_attribute_writes_preserve_which_fields_changed() {
    let mut device = Mfc::new(Controller::new());
    assert_eq!(
        device.dispatch(request(SET, 4, 8, 3, &[3, 0xef, 0xbe]), &mut []),
        Ok(0)
    );
    assert_eq!(
        (device.app().mode, device.app().setpoint),
        (ValveOverride::Hold, -16657)
    );
    assert_eq!(
        device.dispatch(request(SET, 0x32, 1, 5, &[1]), &mut []),
        Ok(0)
    );
    assert_eq!(
        (device.app().mode, device.app().setpoint),
        (ValveOverride::Closed, -16657)
    );
    assert_eq!(
        device.dispatch(request(SET, 0x33, 1, 6, &[0x12, 0x34]), &mut []),
        Ok(0)
    );
    assert_eq!(
        (device.app().mode, device.app().setpoint),
        (ValveOverride::Closed, 0x3412)
    );

    assert_eq!(device.app().valve, -300);
    assert_eq!(
        device.dispatch(request(SET, 0x32, 1, 6, &[0x67, 0x45]), &mut []),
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
            OutputUpdate {
                override_mode: Some(ValveOverride::Hold),
                setpoint: Some(-16657),
                valve: None,
            },
            OutputUpdate {
                override_mode: Some(ValveOverride::Closed),
                setpoint: None,
                valve: None,
            },
            OutputUpdate {
                override_mode: None,
                setpoint: Some(0x3412),
                valve: None,
            },
            OutputUpdate {
                override_mode: None,
                setpoint: None,
                valve: Some(0x4567),
            },
        ]
    );
    let mut out = [0; 3];
    assert_eq!(device.dispatch(request(GET, 4, 8, 3, &[]), &mut out), Ok(3));
    assert_eq!(out, [1, 0x12, 0x34]);
    assert_eq!(device.app().samples.get(), 1);
}

#[test]
fn invalid_lengths_and_reserved_modes_are_rejected_before_callback() {
    let mut device = Mfc::new(Controller::new());
    for (req, error) in [
        (request(SET, 4, 8, 3, &[3, 0]), CipError::NotEnoughData),
        (request(SET, 4, 8, 3, &[3, 0, 0, 0]), CipError::TooMuchData),
        (request(SET, 0x32, 1, 5, &[]), CipError::NotEnoughData),
        (request(SET, 0x32, 1, 5, &[0, 1]), CipError::TooMuchData),
        (request(GET, 4, 6, 3, &[0]), CipError::TooMuchData),
    ] {
        assert_eq!(device.dispatch(req, &mut []), Err(error));
    }
    for mode in 5..=255 {
        assert_eq!(
            device.dispatch(request(SET, 4, 8, 3, &[mode, 0, 0]), &mut []),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            device.dispatch(request(SET, 0x32, 1, 5, &[mode]), &mut []),
            Err(CipError::InvalidAttributeValue)
        );
    }
    assert_eq!(
        (device.app().mode, device.app().setpoint),
        (ValveOverride::Open, 0x1234)
    );
    assert_eq!(device.app().samples.get(), 0);
    assert!(device.app().writes.is_empty());
}

#[test]
fn application_can_reject_an_entire_update_and_hide_actuator_when_unsupported() {
    let mut device = Mfc::new(Controller::new());
    device.app_mut().reject = true;
    assert_eq!(
        device.dispatch(request(SET, 4, 8, 3, &[4, 0xcc, 0xed]), &mut []),
        Err(CipError::ObjectStateConflict)
    );
    assert_eq!(
        device.app().writes,
        [OutputUpdate {
            override_mode: Some(ValveOverride::Safe),
            setpoint: Some(-0x1234),
            valve: None,
        }]
    );
    assert_eq!(
        (device.app().mode, device.app().setpoint),
        (ValveOverride::Open, 0x1234)
    );

    let mut minimal = Mfc::new(MinimalNoActuator);
    let mut out = [0xaa; 8];
    for req in [
        request(GET, 4, 6, 3, &[]),
        request(GET, 0x32, 1, 5, &[]),
        request(GET, 0x32, 1, 6, &[]),
        request(SET, 4, 8, 3, &[0, 0, 0]),
        request(SET, 0x32, 1, 5, &[0]),
    ] {
        assert_eq!(
            minimal.dispatch(req, &mut out),
            Err(CipError::ObjectDoesNotExist)
        );
        assert_eq!(out, [0xaa; 8]);
    }
}
