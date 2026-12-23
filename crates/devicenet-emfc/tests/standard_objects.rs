//! Integration tests for EMFC S-series (`0x30`, `0x31`, `0x34`) routing through `Device::dispatch`.

use core::cell::Cell;
use devicenet_core::{
    CipError, DeclaredDictionary, ExplicitError, ExtendedDictionary, MacId, ObjectDictionary,
    ObjectPath, Request,
};
use devicenet_device::DeviceMode;
use devicenet_emfc::cip_semiconductor_objects::{
    GasCalibrationEntry, IntInputs, IntOutputCommand, ShortText, StandardValue, SupervisorState,
};
use devicenet_emfc::{Device, DeviceConfig, Emfc, ProductIdentity, SemiconductorDevice, identity};

#[derive(Default)]
struct Hardware {
    reads: Cell<usize>,
    writes: usize,
    gas_lookups: Cell<usize>,
    gas_error: Option<CipError>,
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
        self.gas_lookups.set(self.gas_lookups.get() + 1);
        if let Some(err) = self.gas_error {
            return Err(err);
        }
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
        (Request::get_attribute(0x30, 1, 4), &b"\x08E54-0997"[..]),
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

struct VendorExt {
    value: u8,
    calls: usize,
}

impl ObjectDictionary for VendorExt {
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        self.calls += 1;
        match req.service {
            0x0E => {
                *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = self.value;
                Ok(1)
            }
            0x10 => {
                let &[v] = req.data else {
                    return Err(CipError::InvalidAttributeValue.into());
                };
                self.value = v;
                Ok(0)
            }
            _ => Err(CipError::ServiceNotSupported.into()),
        }
    }
}

fn ext_matcher(path: ObjectPath, svc: u8) -> bool {
    matches!(svc, 0x0E | 0x10)
        && matches!(path.class, 0x01..=0x05 | 0x2B | 0x30..=0x34)
        && path
            .attribute
            .is_some_and(devicenet_core::classes::is_vendor_attribute)
}

#[test]
fn vendor_attributes_check_the_live_gas_slot_once_and_preserve_backend_errors() {
    // CIP Vol. 1 Ed. 3.37 §§4-10.2.1 and 5A-39. An extension applies only to an
    // existing instance. The facade must preserve a failed instance lookup.
    let mut dict = ExtendedDictionary::new(
        Emfc::new(Hardware::default()),
        DeclaredDictionary::new(
            VendorExt {
                value: 42,
                calls: 0,
            },
            ext_matcher,
        ),
    );
    let mut out = [0];
    let read = Request::get_attribute(0x34, 1, 100);
    assert_eq!(dict.dispatch(read, &mut out), Ok(1));
    assert_eq!(out, [42]);
    assert_eq!(dict.base.app().gas_lookups.get(), 1);

    assert_eq!(
        dict.dispatch(Request::get_attribute(0x34, 9, 100), &mut out),
        Err(CipError::ObjectDoesNotExist.into())
    );
    assert_eq!(dict.base.app().gas_lookups.get(), 2);
    dict.base.app_mut().gas_error = Some(CipError::StoreOperationFailure);
    assert_eq!(
        dict.dispatch(read, &mut out),
        Err(CipError::StoreOperationFailure.into())
    );
    assert_eq!(dict.base.app().gas_lookups.get(), 3);
    assert_eq!(dict.extension.inner().calls, 1);
}

#[test]
fn device_with_extended_emfc_routes_custom_attrs_across_builtin_and_s_series() {
    // CIP Vol. 1 Ed. 3.37 Tables 4-10.5/6: a composed ExtendedDictionary(Emfc, VendorExt)
    // inside Device routes vendor attributes across built-in classes
    // 0x01..=0x05 and semiconductor classes 0x30..=0x34 without shadowing mandatory attrs.
    let dict = ExtendedDictionary::new(
        Emfc::new(Hardware::default()),
        DeclaredDictionary::new(
            VendorExt {
                value: 0x42,
                calls: 0,
            },
            ext_matcher,
        ),
    );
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
        dict,
    );

    let mut out = [0u8; 8];
    // Write via Sensor 1 attr 110, then verify readback across built-in and S-series classes.
    assert_eq!(
        device.dispatch(Request::set_attribute(0x31, 1, 110, &[0x7E]), &mut out),
        Ok(0)
    );
    for (class, inst, attr) in [
        (0x01u16, 1u16, 100u16),
        (0x02, 1, 100),
        (0x03, 1, 100),
        (0x04, 2, 100),
        (0x05, 0, 100),
        (0x30, 1, 100),
        (0x31, 1, 110),
        (0x31, 2, 110),
        (0x31, 3, 110),
        (0x32, 1, 100),
        (0x33, 1, 100),
        (0x34, 1, 100),
    ] {
        out[0] = 0;
        assert_eq!(
            device.dispatch(Request::get_attribute(class, inst, attr), &mut out),
            Ok(1),
            "custom attr {attr} on class 0x{class:02X}/inst {inst} must route to extension"
        );
        assert_eq!(out[0], 0x7E);
    }

    // CIP Vol. 1 Ed. 3.37 Table B-1.1. Local mode has no Acknowledge
    // Handler class. The wildcard extension cannot publish it.
    let calls_before = device.dictionary().extension.inner().calls;
    assert_eq!(
        device.dispatch(Request::get_attribute(0x2b, 1, 100), &mut out),
        Err(CipError::PathDestinationUnknown.into())
    );
    for (class, inst, attr) in [
        (0x04u16, 1u16, 100u16),
        (0x01, 2, 100),
        (0x05, 1, 100),
        (0x30, 2, 100),
        (0x31, 4, 110),
        (0x34, 99, 100),
    ] {
        assert_eq!(
            device.dispatch(Request::get_attribute(class, inst, attr), &mut out),
            Err(ExplicitError::from(CipError::ObjectDoesNotExist)),
            "custom attr {attr} on missing 0x{class:02X}/{inst} must return ObjectDoesNotExist"
        );
    }
    assert_eq!(
        device.dictionary().extension.inner().calls,
        calls_before,
        "extension must not be invoked for non-existent instances"
    );

    // Standard mandatory attributes on both built-in and S-series objects remain intact.
    assert_eq!(
        device.dispatch(Request::get_attribute(0x01, 1, 1), &mut out),
        Ok(2)
    );
    assert_eq!(&out[..2], &1u16.to_le_bytes());
    assert_eq!(
        device.dispatch(Request::get_attribute(0x30, 1, 3), &mut out),
        Ok(5)
    );
    assert_eq!(&out[..5], b"\x04EMFC");
    assert_eq!(
        device.dispatch(Request::get_attribute(0x31, 1, 99), &mut out),
        Ok(2)
    );
    assert_eq!(&out[..2], &1u16.to_le_bytes());
}
