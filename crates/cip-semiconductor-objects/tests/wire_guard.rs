//! Verify that a permissive application cannot override the S-series wire rules.

use cip_semiconductor_objects::{
    DataType, DeviceCapabilities, ExceptionDetail, ExceptionStatus, FlowControllerProfile,
    GasCalibrationEntry, GasCalibrationSlot, IntInputs, IntOutputCommand, SemiconductorDevice,
    SensorCalibrationCommand, ShortText, StandardValue, encode_gas_calibration_list,
};
use devicenet_core::{CipError, ObjectDictionary, ObjectPath, Request};

#[derive(Default)]
struct Backend {
    writes: usize,
    status: u8,
    sensor_format: DataType,
    detail_failure: Option<CipError>,
    alarm: ExceptionDetail,
    warning: ExceptionDetail,
    gas_ids: Option<&'static [(u16, u16)]>,
    symbol: ShortText,
    delta_type: u8,
}

impl SemiconductorDevice for Backend {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        Ok(IntInputs {
            status: ExceptionStatus::from_bits(self.status),
            ..IntInputs::default()
        })
    }

    fn apply_int_outputs(&mut self, _: IntOutputCommand) -> Result<(), CipError> {
        self.writes += 1;
        Ok(())
    }

    fn calibrate_sensor(&mut self, _: SensorCalibrationCommand) -> Result<(), CipError> {
        self.writes += 1;
        Ok(())
    }

    fn visit_gas_calibrations(
        &self,
        visit: &mut dyn FnMut(GasCalibrationEntry),
    ) -> Result<bool, CipError> {
        let Some(slots) = self.gas_ids else {
            return Ok(false);
        };
        for &(instance, valid_sensor_instance) in slots {
            visit(GasCalibrationEntry {
                instance,
                valid_sensor_instance,
                gas_standard_number: 13,
            });
        }
        Ok(true)
    }

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        match (path.class, path.attribute) {
            (0x30, Some(11)) => Ok(StandardValue::Usint(2)),
            (0x30, Some(13 | 14)) => {
                if let Some(err) = self.detail_failure {
                    return Err(err);
                }
                Ok(StandardValue::ExceptionDetail(
                    if path.attribute == Some(13) {
                        self.alarm
                    } else {
                        self.warning
                    },
                ))
            }
            (0x31, Some(3)) => Ok(StandardValue::Usint(self.sensor_format.as_u8())),
            (0x31..=0x33, Some(3)) => Ok(StandardValue::Usint(0xc3)),
            (0x31, Some(36)) => Ok(StandardValue::Usint(self.delta_type)),
            (0x34, Some(5)) => Ok(StandardValue::ShortString(self.symbol.clone())),
            (0x32, Some(7)) => StandardValue::bytes(&[self.status]),
            _ => Ok(StandardValue::Usint(self.status)),
        }
    }

    fn write_standard(&mut self, _: ObjectPath, value: StandardValue) -> Result<(), CipError> {
        if let StandardValue::ShortString(text) = value {
            self.symbol = text;
        }
        self.writes += 1;
        Ok(())
    }
}

type Emfc = FlowControllerProfile<Backend, 3>;

fn emfc() -> Emfc {
    Emfc::new(Backend::default(), DeviceCapabilities::emfc())
}

#[test]
fn service_paths_cannot_target_an_attribute() {
    let mut dev = emfc();
    for (class, instance, service, data) in [
        (0x31, 1, 0x4b, &[][..]),
        (0x31, 1, 0x4c, &[42, 0]),
        (0x34, 0, 0x4b, &[]),
    ] {
        let req = Request::new(service, ObjectPath::attribute(class, instance, 1), data);
        assert_eq!(
            dev.dispatch(req, &mut [0; 16]),
            Err(CipError::PathSegmentError.into())
        );
    }
    assert_eq!(dev.device().writes, 0);
}

#[test]
fn status_bytes_mask_unassigned_bits_for_typed_and_raw_values() {
    let mut dev = emfc();
    for raw in 0..=u8::MAX {
        dev.device_mut().status = raw;
        for (class, inst, id, mask) in [
            (0x31, 1, 7, 15),
            (0x31, 2, 7, 15),
            (0x31, 3, 7, 15),
            (0x32, 1, 7, 15),
            (0x33, 1, 10, 3),
        ] {
            let mut out = [0; 2];
            assert_eq!(
                dev.dispatch(Request::get_attribute(class, inst, id), &mut out),
                Ok(1)
            );
            assert_eq!(out, [raw & mask, 0]);
        }
    }
}

#[test]
fn reserved_and_unassigned_subclass_fields_never_reach_the_backend() {
    let mut dev = emfc();
    for (class, instance) in [
        (0x30, 1),
        (0x31, 1),
        (0x31, 2),
        (0x31, 3),
        (0x32, 1),
        (0x33, 1),
        (0x34, 1),
    ] {
        for id in [0, 97, 98, 200, 255, 0xd00, u16::MAX] {
            for target in [0, instance] {
                assert_eq!(
                    dev.dispatch(Request::get_attribute(class, target, id), &mut [0; 8]),
                    Err(CipError::AttributeNotSupported.into())
                );
            }
            assert_eq!(
                dev.dispatch(Request::set_attribute(class, instance, id, &[0]), &mut []),
                Err(CipError::AttributeNotSupported.into())
            );
        }
    }
    for inst in [2, 3] {
        for id in [95, 96] {
            assert_eq!(
                dev.dispatch(Request::set_attribute(0x31, inst, id, &[0; 8]), &mut []),
                Err(CipError::AttributeNotSupported.into())
            );
        }
    }
    assert_eq!(dev.device().writes, 0);
}

#[test]
fn optional_attributes_validate_lengths_and_values_before_writing() {
    let mut dev = emfc();
    for (class, attr, width) in [
        (0x30, 17, 6),
        (0x30, 22, 1),
        (0x30, 25, 2),
        (0x31, 16, 2),
        (0x31, 20, 2),
        (0x31, 24, 2),
        (0x31, 27, 1),
        (0x31, 29, 1),
        (0x31, 31, 2),
        (0x31, 34, 2),
        (0x31, 36, 1),
        (0x31, 95, 8),
        (0x31, 96, 4),
        (0x32, 10, 2),
        (0x32, 20, 2),
        (0x33, 13, 2),
        (0x33, 14, 2),
        (0x33, 15, 2),
        (0x33, 19, 4),
    ] {
        for (length, error) in [
            (width - 1, CipError::NotEnoughData),
            (width + 1, CipError::TooMuchData),
        ] {
            let req = Request::set_attribute(class, 1, attr, &[0; 9][..length]);
            assert_eq!(
                dev.dispatch(req, &mut []),
                Err(error.into()),
                "class {class:#x} attribute {attr}"
            );
        }
        let req = Request::set_attribute(class, 1, attr, &[0; 9][..width]);
        assert_eq!(dev.dispatch(req, &mut []), Ok(0));
    }
    let before = dev.device().writes;
    for (class, attr) in [(0x30, 22), (0x31, 27), (0x31, 29), (0x31, 36)] {
        assert_eq!(
            dev.dispatch(Request::set_attribute(class, 1, attr, &[2]), &mut []),
            Err(CipError::InvalidAttributeValue.into())
        );
    }
    for (data, error) in [
        (&[2, b'A'][..], CipError::NotEnoughData),
        (&[1, b'A', b'B'], CipError::TooMuchData),
        (&[1, 0xff], CipError::InvalidAttributeValue),
        (&[21; 22], CipError::InvalidAttributeValue),
    ] {
        assert_eq!(
            dev.dispatch(Request::set_attribute(0x31, 1, 37, data), &mut []),
            Err(error.into())
        );
    }
    assert_eq!(dev.device().writes, before);
}

#[test]
fn expanded_status_uses_the_same_normalized_details_as_the_wire() {
    let mut dev = emfc();
    dev.device_mut().status = 0xff;
    dev.device_mut().alarm = ExceptionDetail::emfc([0xa0, 0x82], [1, 0x30], 0xff);
    dev.device_mut().warning = ExceptionDetail::emfc([1, 0], [0, 0x20], 0xff);
    let get = Request::get_attribute(0x30, 1, 12);
    let mut out = [0; 8];
    assert_eq!(dev.dispatch(get, &mut out), Ok(1));
    assert_eq!(out[0], 0xb0);
    assert_eq!(
        dev.dispatch(Request::get_attribute(0x30, 1, 13), &mut out),
        Ok(8)
    );
    assert_eq!(out, [2, 0, 0, 2, 0, 0, 1, 0]);
    dev.device_mut().detail_failure = Some(CipError::ResourceUnavailable);
    assert_eq!(
        dev.dispatch(get, &mut out),
        Err(CipError::ResourceUnavailable.into())
    );
    dev.device_mut().status = 0x21;
    assert_eq!(dev.dispatch(get, &mut out), Ok(1));
    assert_eq!(out[0], 0x21);
    let mut mfc = FlowControllerProfile::<_, 1>::new(
        Backend {
            status: 0x80,
            alarm: ExceptionDetail::emfc([1, 0], [0, 0x02], 0x80),
            warning: ExceptionDetail::mfc([0, 0], 0x10, 0x20),
            ..Default::default()
        },
        DeviceCapabilities::mfc().with_extended_exception(),
    );
    assert_eq!(mfc.dispatch(get, &mut out), Ok(1));
    assert_eq!(out[0], 0xe5);
}

#[test]
fn gas_ids_and_sensor_associations_are_checked_before_publication() {
    let mut dev = emfc();
    let list = Request::service(0x4b, 0x34, 0, &[]);
    let mut out = [0; 32];
    for ids in [&[(0, 1)][..], &[(4, 1), (3, 1), (4, 2)], &[(1, 4)]] {
        dev.device_mut().gas_ids = Some(ids);
        assert_eq!(
            dev.dispatch(list, &mut out),
            Err(CipError::InvalidAttributeValue.into())
        );
    }
    dev.device_mut().gas_ids = Some(&[(9, 1), (2, 0), (521, 3)]);
    assert_eq!(dev.dispatch(list, &mut out), Ok(20));
    assert_eq!(
        &out[..20],
        &[
            3, 0, 9, 0, 13, 0, 1, 0, 2, 0, 13, 0, 0, 0, 9, 2, 13, 0, 3, 0
        ]
    );
    assert_eq!(
        dev.dispatch(Request::set_attribute(0x31, 1, 35, &[2, 0]), &mut []),
        Err(CipError::InvalidAttributeValue.into())
    );
    dev.device_mut().gas_ids = Some(&[(9, 1), (2, 0), (9, 3)]);
    assert_eq!(
        dev.dispatch(Request::get_attribute(0x34, 9, 4), &mut out),
        Err(CipError::InvalidAttributeValue.into())
    );
    assert_eq!(
        encode_gas_calibration_list(
            &[
                GasCalibrationSlot::new(1, 13, 1),
                GasCalibrationSlot::new(1, 4, 2)
            ],
            &mut out
        ),
        Err(CipError::InvalidAttributeValue)
    );
}

#[test]
fn gas_symbols_round_trip_latin1_and_keep_utf8_in_the_application() {
    let mut dev = emfc();
    let symbol = [3, 0xb5, b'g', 0xff];
    assert_eq!(
        dev.dispatch(Request::set_attribute(0x34, 1, 5, &symbol), &mut []),
        Ok(0)
    );
    assert_eq!(dev.device().symbol.as_str(), "\u{b5}g\u{ff}");
    let mut out = [0; 4];
    assert_eq!(
        dev.dispatch(Request::get_attribute(0x34, 1, 5), &mut out),
        Ok(4)
    );
    assert_eq!(out, symbol);
    assert_eq!(
        ShortText::try_new("\u{100}"),
        Err(CipError::InvalidAttributeValue)
    );
    for raw in 0..=u8::MAX {
        let mut encoded = [0; 2];
        let text = ShortText::try_new(&char::from(raw).to_string()).unwrap();
        assert_eq!(text.encode(&mut encoded), Ok(2));
        assert_eq!(encoded, [1, raw]);
    }
}

#[test]
fn trigger_delta_uses_percent_uint_only_when_selected() {
    let mut dev = emfc();
    dev.device_mut().sensor_format = DataType::Real;
    let write = |dev: &mut Emfc, bytes: &[u8]| {
        dev.dispatch(Request::set_attribute(0x31, 1, 34, bytes), &mut [])
    };
    assert_eq!(
        write(&mut dev, &200u16.to_le_bytes()),
        Err(CipError::NotEnoughData.into())
    );
    assert_eq!(
        write(&mut dev, &f32::NAN.to_le_bytes()),
        Err(CipError::InvalidAttributeValue.into())
    );
    assert_eq!(write(&mut dev, &1.5f32.to_le_bytes()), Ok(0));
    dev.device_mut().delta_type = 1;
    assert_eq!(write(&mut dev, &200u16.to_le_bytes()), Ok(0));
    assert_eq!(
        write(&mut dev, &1.5f32.to_le_bytes()),
        Err(CipError::TooMuchData.into())
    );
    dev.device_mut().delta_type = 2;
    assert_eq!(
        write(&mut dev, &1.5f32.to_le_bytes()),
        Err(CipError::InvalidAttributeValue.into())
    );
    assert_eq!(dev.device().writes, 2);
}
