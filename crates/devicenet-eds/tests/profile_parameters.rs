//! Cross-check EDS [Params] and CT31.5 calibration lists against real CIP
//! object dispatch (Vol. 1 §§5A-36.3.11, 5A-39.3.2, 6-39.8.1, 7-3.6.6).

use cip_semiconductor_objects::{
    DataType, DeviceCapabilities, FlowControllerProfile, GasCalibrationEntry, IntInputs,
    IntOutputCommand, RealInputs, RealOutputCommand, SemiconductorDevice, StandardValue,
    UpstreamReadings,
};
use devicenet_core::{CipError, Identity, IoAssemblyPair, ObjectDictionary, ObjectPath, Request};
use devicenet_eds::{
    DeviceDescriptor, Error, ParamAccess, VendorParam, write_eds, write_stc_baseline,
};

const fn gas(instance: u16, sensor: u16) -> GasCalibrationEntry {
    GasCalibrationEntry {
        instance,
        valid_sensor_instance: sensor,
        gas_standard_number: 13,
    }
}

const GASES: &[GasCalibrationEntry] = &[gas(9, 1), gas(42, 2), gas(2, 1), gas(7, 0), gas(512, 3)];

struct Application;

impl SemiconductorDevice for Application {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        Ok(IntInputs {
            upstream: Some(UpstreamReadings::default()),
            ..Default::default()
        })
    }

    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        Ok(RealInputs {
            upstream: Some(UpstreamReadings::default()),
            ..Default::default()
        })
    }

    fn apply_int_outputs(&mut self, _: IntOutputCommand) -> Result<(), CipError> {
        Ok(())
    }

    fn apply_real_outputs(&mut self, _: RealOutputCommand) -> Result<(), CipError> {
        Ok(())
    }

    fn visit_gas_calibrations(
        &self,
        visit: &mut dyn FnMut(GasCalibrationEntry),
    ) -> Result<bool, CipError> {
        GASES.iter().copied().for_each(visit);
        Ok(true)
    }

    fn write_standard(&mut self, path: ObjectPath, _: StandardValue) -> Result<(), CipError> {
        if path.class == 0x31 && path.attribute == Some(35) {
            Ok(())
        } else {
            Err(CipError::AttributeNotSupported)
        }
    }
}

fn descriptor() -> DeviceDescriptor<'static> {
    let identity = Identity {
        vendor_id: 123,
        device_type: 0x27,
        product_code: 1,
        major_revision: 1,
        minor_revision: 0,
        serial_number: 1,
    };
    DeviceDescriptor::emfc(identity, "EMFC", "Vendor", DeviceCapabilities::emfc())
        .with_gas_calibrations(GASES)
}

fn render(desc: &DeviceDescriptor<'_>) -> (String, String) {
    let mut eds = String::new();
    let mut stc = String::new();
    write_eds(desc, &mut eds).expect("valid profile EDS");
    write_stc_baseline(desc, &mut stc).expect("valid profile STC");
    (eds, stc)
}

// All standard parameter links in these fixtures have three 8-bit segments.
fn parameter(eds: &str, class: u16, instance: u16, attr: u16) -> (&str, Vec<&str>) {
    let path = format!(r#""20 {class:02X} 24 {instance:02X} 30 {attr:02X}""#);
    let (id, body) = eds
        .split("        Param")
        .filter_map(|part| part.split_once(" ="))
        .filter_map(|(id, values)| Some((id, values.split_once(';')?.0)))
        .find(|(_, values)| values.contains(&path))
        .expect("missing linked parameter");
    (id, body.split(',').map(str::trim).collect())
}

#[test]
fn process_parameters_track_io_format_across_close_and_reopen() {
    let desc = descriptor();
    let mut online = FlowControllerProfile::<_, 3>::new(Application, desc.capabilities());
    for (input, output, fmt) in [
        (Some(2), Some(7), DataType::Int),
        (Some(18), Some(20), DataType::Real),
        (Some(21), None, DataType::Int),
        (None, Some(19), DataType::Real),
    ] {
        let mapping = IoAssemblyPair::new(input, output);
        online.on_io_open(mapping).unwrap();
        let configured = desc.with_default_poll(input, output);
        let (eds, _) = render(&configured);
        assert_eq!(configured.parameter_data_type(), fmt);
        for (class, instance, attr) in [
            (0x31, 1, 6),
            (0x31, 2, 6),
            (0x31, 3, 6),
            (0x33, 1, 6),
            (0x33, 1, 7),
        ] {
            let (_, fields) = parameter(&eds, class, instance, attr);
            let mut buf = [0; 4];
            let read = Request::get_attribute(class, instance, attr);
            let len = online.dispatch(read, &mut buf).unwrap();
            assert_eq!(len, fmt.byte_len());
            assert_eq!(fields[4], format!("0x{:02X}", fmt.as_u8()));
            assert_eq!(fields[5], len.to_string());
            assert_eq!(
                &fields[9..12],
                match fmt {
                    DataType::Int => ["-32768", "32767", "0"],
                    DataType::Real => ["-3.4028235E+38", "3.4028235E+38", "0"],
                }
            );
            if (class, attr) == (0x33, 6) {
                let set = Request::set_attribute(0x33, 1, 6, &buf[..len]);
                assert_eq!(online.dispatch(set, &mut []), Ok(0));
            }
        }
        online.on_io_close(mapping);
    }
}

#[test]
fn sparse_gas_selectors_match_the_sensor_and_instance_table() {
    let desc = descriptor();
    let (eds, stc) = render(&desc);
    let mut online = FlowControllerProfile::<_, 3>::new(Application, desc.capabilities());
    assert_eq!(desc.gas_calibration_slots(), 5);
    for (sensor, expected) in [(1, &[0, 2, 9][..]), (2, &[0, 42]), (3, &[0, 512])] {
        let (id, fields) = parameter(&eds, 0x31, sensor, 35);
        assert_eq!(fields[3], "0x0000", "Descriptor bit 8 must not allow gaps");
        assert_eq!(&fields[9..12], &["", "", "0"]);
        let choices: Vec<u16> = eds
            .split_once(&format!("Enum{id} ="))
            .unwrap()
            .1
            .split_once(';')
            .unwrap()
            .0
            .split(',')
            .step_by(2)
            .map(|n| n.trim().parse().unwrap())
            .collect();
        assert_eq!(choices, expected);
        for id in [0u16, 1, 2, 7, 9, 42, 512] {
            let bytes = id.to_le_bytes();
            let set = Request::set_attribute(0x31, sensor, 35, &bytes);
            let result = if choices.contains(&id) {
                Ok(0)
            } else {
                Err(CipError::InvalidAttributeValue.into())
            };
            assert_eq!(
                online.dispatch(set, &mut []),
                result,
                "sensor {sensor} gas {id}"
            );
        }
    }

    let block = |name: &str| stc.split_once(name).unwrap().1.split('[').next().unwrap();
    assert!(block("[<52b>]").contains("OPT        |2,7,9,42,512|"));
    assert!(block("[<49b>]").contains("=(0,2,9)|"));
    assert_eq!(stc.matches("[<49a>]").count(), 1);
    assert!(block("[<49a>]").contains("=(0)|"));
    assert!(block("[<49a>]").contains("OPT        |2,3|"));

    let mut sorted = GASES.to_vec();
    sorted.sort_by_key(|entry| entry.instance);
    assert_eq!(render(&desc.with_gas_calibrations(&sorted)), (eds, stc));
    let compact = desc.with_gas_calibration_slots(2);
    assert_eq!(compact.gas_calibration_slots(), 2);
    assert!(render(&compact).1.contains("=(0,1,2)|"));
}

#[test]
fn invalid_gas_tables_fail_before_output() {
    for (entries, error) in [
        (&[][..], Error::InvalidGasCalibrationSlots(0)),
        (
            &[gas(0, 1)],
            Error::InvalidGasCalibration {
                instance: 0,
                sensor: 1,
            },
        ),
        (
            &[gas(10, 4)],
            Error::InvalidGasCalibration {
                instance: 10,
                sensor: 4,
            },
        ),
        (&[gas(1, 1), gas(1, 2)], Error::DuplicateGasCalibration(1)),
        (
            &[gas(9, 1), gas(2, 1), gas(9, 2)],
            Error::DuplicateGasCalibration(9),
        ),
    ] {
        let desc = descriptor().with_gas_calibrations(entries);
        let mut sink = String::new();
        assert_eq!(write_eds(&desc, &mut sink), Err(error));
        assert_eq!(write_stc_baseline(&desc, &mut sink), Err(error));
        assert!(sink.is_empty());
    }
}

#[test]
fn aliases_cannot_advertise_int_setpoints_for_real_io() {
    let alias = VendorParam {
        name: "Target",
        help: "",
        path: (0x33, 1, 6),
        cip_data_type: 0xc3,
        byte_len: 2,
        access: ParamAccess::ReadWrite,
        default_decimal: "0",
    };
    let desc = descriptor().with_default_poll(Some(14), Some(19));
    assert_eq!(
        desc.with_vendor_params(&[alias]).validate(),
        Err(Error::InvalidVendorParam {
            name: "cip_data_type"
        })
    );
    let real = VendorParam {
        cip_data_type: 0xca,
        byte_len: 4,
        ..alias
    };
    assert_eq!(desc.with_vendor_params(&[real]).validate(), Ok(()));
}
