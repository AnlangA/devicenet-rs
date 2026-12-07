//! Integration tests for EMFC S-series (`0x30`, `0x31`, `0x34`) routing through `Device::dispatch`.

use core::cell::Cell;
use devicenet_core::{CipError, MacId, ObjectPath, Request};
use devicenet_device::DeviceMode;
use devicenet_emfc::cip_semiconductor_objects::{
    GasCalibrationEntry, IntInputs, IntOutputCommand, ShortText, StandardValue, SupervisorState,
};
use devicenet_emfc::{Device, DeviceConfig, Emfc, ProductIdentity, SemiconductorDevice, identity};

#[derive(Default)]
struct Hardware {
    reads: Cell<usize>,
    writes: usize,
}

impl SemiconductorDevice for Hardware {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        self.reads.set(self.reads.get() + 1);
        Err(CipError::ObjectStateConflict)
    }

    fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
        self.writes += 1;
        Err(CipError::ObjectStateConflict)
    }

    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        Ok(SupervisorState::Idle)
    }

    fn visit_gas_calibrations(
        &self,
        visit: &mut dyn FnMut(GasCalibrationEntry),
    ) -> Result<bool, CipError> {
        visit(GasCalibrationEntry {
            instance: 1,
            gas_standard_number: 13,
            valid_sensor_instance: 1,
        });
        Ok(true)
    }

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        match (path.class, path.instance, path.attribute) {
            (0x30, 1, Some(3)) => Ok(StandardValue::ShortString(ShortText::try_new("EMFC")?)),
            (0x34, 1, Some(3)) => Ok(StandardValue::Uint(13)),
            (0x34, 1, Some(4)) => Ok(StandardValue::Uint(1)),
            (0x31, 1..=3, Some(5)) => Ok(StandardValue::Bool(true)),
            _ => Err(CipError::AttributeNotSupported),
        }
    }
}

#[test]
fn enhanced_dictionary_routes_supervisor_flow_diagnostics_and_calibration() {
    // CIP Vol. 1 Ed. 3.37 §§6-39.2/4 and 5A-35/36/39, especially Table 5A-39.5.
    let mut device: Device<_> = Device::new(
        DeviceConfig::new(
            MacId::new(6).unwrap(),
            identity(ProductIdentity {
                vendor_id: 1,
                product_code: 1,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 1,
            }),
        )
        .with_mode(DeviceMode::Local),
        Emfc::new(Hardware::default()),
    );
    let mut out = [0u8; 12];
    for (request, expected) in [
        (Request::get_attribute(0x30, 0, 1), &[2, 0][..]),
        (Request::get_attribute(0x30, 1, 3), &b"\x04EMFC"[..]),
        (Request::get_attribute(0x30, 1, 11), &[2][..]),
        (Request::get_attribute(0x31, 1, 99), &[1, 0][..]),
        (Request::get_attribute(0x31, 2, 5), &[1][..]),
        (Request::get_attribute(0x31, 3, 5), &[1][..]),
        (
            Request::service(0x4b, 0x34, 0, &[]),
            &[1, 0, 1, 0, 13, 0, 1, 0][..],
        ),
    ] {
        let n = device.dispatch(request, &mut out).unwrap();
        assert_eq!(&out[..n], expected);
    }
    assert_eq!(device.dictionary().app().reads.get(), 0);
    assert_eq!(device.dictionary().app().writes, 0);
}
