use core::cell::Cell;
use devicenet_core::{CipError, ObjectDictionary, ObjectPath, Request};
use devicenet_emfc::{
    DeviceCapabilities, Emfc, IntInputs, IntUpstream, OutputUpdate, SemiconductorDevice,
    ValveOverride,
};

struct Application {
    reads: Cell<usize>,
}

impl SemiconductorDevice for Application {
    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities {
            actuator: false,
            ..DeviceCapabilities::emfc()
        }
    }

    fn int_inputs(&self) -> IntInputs {
        self.reads.set(self.reads.get() + 1);
        IntInputs {
            status: 1,
            flow: 1000,
            setpoint: 2000,
            valve: 0,
            override_mode: ValveOverride::Normal,
            upstream: Some(IntUpstream {
                pressure: 500,
                temperature: -10,
            }),
        }
    }

    fn apply_int_outputs(&mut self, _: OutputUpdate) -> Result<(), CipError> {
        Err(CipError::ObjectStateConflict)
    }
}

fn read(class: u16, instance: u16, attribute: u16) -> Request<'static> {
    Request {
        service: 0x0e,
        path: ObjectPath {
            class,
            instance,
            attribute: Some(attribute),
        },
        data: &[],
    }
}

#[test]
fn enhanced_input_uses_one_sample_and_the_same_upstream_channels_as_explicit() {
    // CIP Volume 1 Ed. 3.37 Tables 6-39.7/8, Assembly 21 and sensor instances 1–3.
    let mut device = Emfc::new(Application {
        reads: Cell::new(0),
    });
    let poll = device.poll_config(21, 7).unwrap();
    assert_eq!((poll.input_size, poll.output_size), (7, 2));
    assert!(device.poll_config(21, 8).is_err());
    assert_eq!(device.app().reads.get(), 0);
    let mut assembly = [0; 7];
    assert_eq!(device.dispatch(read(4, 21, 3), &mut assembly), Ok(7));
    assert_eq!(device.app().reads.get(), 1);
    assert_eq!(assembly, [1, 0xe8, 3, 0xf4, 1, 0xf6, 0xff]);
    for (instance, offset) in [(1, 1), (2, 3), (3, 5)] {
        let mut out = [0; 2];
        assert_eq!(device.dispatch(read(0x31, instance, 6), &mut out), Ok(2));
        assert_eq!(out, assembly[offset..offset + 2]);
    }
}

struct Actuated {
    acquisition: Application,
    mode: ValveOverride,
    setpoint: i16,
}

impl SemiconductorDevice for Actuated {
    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities::emfc()
    }

    fn int_inputs(&self) -> IntInputs {
        let mut inputs = self.acquisition.int_inputs();
        inputs.setpoint = self.setpoint;
        inputs.valve = 0x4321;
        inputs.override_mode = self.mode;
        inputs
    }

    fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
        let (Some(mode), Some(sp)) = (update.override_mode, update.setpoint) else {
            panic!("assembly 8 must submit both fields together");
        };
        self.mode = mode;
        self.setpoint = sp;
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
    let update = Request {
        service: 0x10,
        data: &[4, 0x23, 0x81],
        ..read(4, 8, 3)
    };
    assert_eq!(device.dispatch(update, &mut []), Ok(0));
    let mut out = [0; 8];
    assert_eq!(device.dispatch(read(4, 6, 3), &mut out), Ok(8));
    // [status, flow(2), setpoint(2), valve(2), override(1)]
    assert_eq!(out, [1, 0xe8, 3, 0x23, 0x81, 0x21, 0x43, 4]);
    assert_eq!(device.dispatch(read(0x32, 1, 5), &mut out), Ok(1));
    assert_eq!(out[0], 4);
    assert_eq!(device.dispatch(read(4, 21, 3), &mut out), Ok(7));
    assert_eq!(out[..7], [1, 0xe8, 3, 0xf4, 1, 0xf6, 0xff]);
    assert_eq!(device.app().acquisition.reads.get(), 3);
}
