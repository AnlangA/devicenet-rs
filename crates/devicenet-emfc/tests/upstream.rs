//! Integration tests for EMFC upstream pressure/temperature Assembly `21` and Sensor instances `1`–`3`.

use core::cell::Cell;
use devicenet_core::{AssemblyEndpoint, CipError, IoAssemblyPair, ObjectDictionary, Request};
use devicenet_emfc::cip_semiconductor_objects::{
    ExceptionStatus, IntInputs, IntOutputCommand, IntUpstream, RealInputs, ValveOverride,
};
use devicenet_emfc::{DeviceCapabilities, Emfc, SemiconductorDevice};

struct Application {
    reads: Cell<usize>,
}

impl SemiconductorDevice for Application {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        self.reads.set(self.reads.get() + 1);
        Ok(IntInputs {
            status: ExceptionStatus::from_bits(1),
            flow: 1000,
            setpoint: 2000,
            valve: 0,
            override_mode: ValveOverride::Normal,
            upstream: Some(IntUpstream {
                pressure: 500,
                temperature: -10,
            }),
        })
    }

    fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
        Err(CipError::ObjectStateConflict)
    }
}

#[test]
fn missing_upstream_channels_never_appear_as_valid_zero_measurements() {
    struct FlowOnly;

    impl SemiconductorDevice for FlowOnly {
        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            Ok(IntInputs::default())
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            Ok(RealInputs::default())
        }

        fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
            Ok(())
        }
    }

    let mut device = Emfc::new(FlowOnly);
    for (data_type, assembly, flow_assembly, flow_len) in [(0xc3, 21, 2, 3), (0xca, 23, 14, 5)] {
        let mut output = [0xaa; 13];
        for sensor in 2..=3 {
            assert_eq!(
                device.dispatch(
                    Request::set_attribute(0x31, sensor, 3, &[data_type]),
                    &mut []
                ),
                Ok(0)
            );
            assert_eq!(
                device.dispatch(Request::get_attribute(0x31, sensor, 6), &mut output),
                Err(CipError::ResourceUnavailable.into())
            );
        }
        assert_eq!(
            device.dispatch(Request::get_attribute(4, assembly, 3), &mut output),
            Err(CipError::ResourceUnavailable.into())
        );
        assert_eq!(output, [0xaa; 13]);
        assert_eq!(
            device.dispatch(Request::get_attribute(4, flow_assembly, 3), &mut output),
            Ok(flow_len)
        );
    }
}

#[test]
fn enhanced_input_uses_one_sample_and_the_same_upstream_channels_as_explicit() {
    // CIP Volume 1 Ed. 3.37 Tables 6-39.7/8, Assembly 21 and sensor instances 1–3.
    let mut device = Emfc::with_capabilities(
        Application {
            reads: Cell::new(0),
        },
        DeviceCapabilities::emfc().without_actuator(),
    );
    let poll = device
        .poll_mapping(IoAssemblyPair::new(Some(21), Some(7)))
        .unwrap();
    assert_eq!(
        (
            poll.produced.map(AssemblyEndpoint::size),
            poll.consumed.map(AssemblyEndpoint::size),
        ),
        (Some(7), Some(2))
    );
    assert!(
        device
            .poll_mapping(IoAssemblyPair::new(Some(21), Some(8)))
            .is_err(),
        "output assembly 8 requires actuator capability"
    );
    assert_eq!(device.app().reads.get(), 0);
    let mut assembly = [0; 7];
    assert_eq!(
        device.dispatch(Request::get_attribute(4, 21, 3), &mut assembly),
        Ok(7)
    );
    assert_eq!(device.app().reads.get(), 1);
    assert_eq!(assembly, [1, 0xe8, 3, 0xf4, 1, 0xf6, 0xff]);
    for (instance, offset) in [(1, 1), (2, 3), (3, 5)] {
        let mut out = [0; 2];
        assert_eq!(
            device.dispatch(Request::get_attribute(0x31, instance, 6), &mut out),
            Ok(2)
        );
        assert_eq!(out, assembly[offset..offset + 2]);
    }
}

struct Actuated {
    acquisition: Application,
    mode: ValveOverride,
    setpoint: i16,
}

impl SemiconductorDevice for Actuated {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        let mut inputs = self.acquisition.int_inputs()?;
        inputs.setpoint = self.setpoint;
        inputs.valve = 0x4321;
        inputs.override_mode = self.mode;
        Ok(inputs)
    }

    fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
        let IntOutputCommand::OverrideAndSetpoint {
            override_mode,
            setpoint,
        } = command
        else {
            return Err(CipError::InvalidAttributeValue);
        };
        self.mode = override_mode;
        self.setpoint = setpoint;
        Ok(())
    }
}

#[test]
fn enhanced_controller_exposes_int_valve_assemblies_and_upstream_channels_together() {
    // CIP Volume 1 Ed. 3.37 Tables 6-39.7/8, Assemblies 6, 8 and 21.
    let mut device = Emfc::new(Actuated {
        acquisition: Application {
            reads: Cell::new(0),
        },
        mode: ValveOverride::Normal,
        setpoint: 0,
    });
    assert_eq!(
        device.dispatch(Request::set_attribute(4, 8, 3, &[4, 0x23, 0x81]), &mut [],),
        Ok(0)
    );
    let mut out = [0; 8];
    assert_eq!(
        device.dispatch(Request::get_attribute(4, 6, 3), &mut out),
        Ok(8)
    );
    // [status, flow(2), setpoint(2), override(1), valve(2)]
    assert_eq!(out, [1, 0xe8, 3, 0x23, 0x81, 4, 0x21, 0x43]);
    assert_eq!(
        device.dispatch(Request::get_attribute(0x32, 1, 5), &mut out),
        Ok(1)
    );
    assert_eq!(out[0], 4);
    assert_eq!(
        device.dispatch(Request::get_attribute(4, 21, 3), &mut out),
        Ok(7)
    );
    assert_eq!(out[..7], [1, 0xe8, 3, 0xf4, 1, 0xf6, 0xff]);
    assert_eq!(device.app().acquisition.reads.get(), 3);
}
