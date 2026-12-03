use devicenet_core::{CipError, MacId, ObjectPath, Request};
use devicenet_emfc::{
    Device, DeviceCapabilities, DeviceConfig, DeviceMode, Emfc, IntInputs, OutputUpdate,
    SemiconductorDevice, ShortText, StandardValue, SupervisorState,
};

struct Hardware;

impl SemiconductorDevice for Hardware {
    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities::emfc()
    }

    fn int_inputs(&self) -> IntInputs {
        panic!("no sampling on configuration reads")
    }

    fn apply_int_outputs(&mut self, _: OutputUpdate) -> Result<(), CipError> {
        panic!("no process write on configuration reads")
    }

    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        Ok(SupervisorState::Idle)
    }

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        match (path.class, path.instance, path.attribute) {
            (0x30, 1, Some(3)) => Ok(StandardValue::ShortString(ShortText::new("EMFC")?)),
            (0x34, 0, Some(0x4b)) => StandardValue::bytes(&[1, 0, 1, 0, 13, 0, 1, 0]),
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
            devicenet_emfc::identity(1, 1, 1, 0, 1),
        )
        .with_mode(DeviceMode::Local),
        Emfc::new(Hardware),
    );
    let mut out = [0u8; 12];
    for (class, instance, attribute, service, expected) in [
        (0x30, 0, Some(1), 14, &[2, 0][..]),
        (0x30, 1, Some(3), 14, &b"\x04EMFC"[..]),
        (0x30, 1, Some(11), 14, &[2][..]),
        (0x31, 1, Some(99), 14, &[1, 0][..]),
        (0x31, 2, Some(5), 14, &[1][..]),
        (0x31, 3, Some(5), 14, &[1][..]),
        (0x34, 0, None, 0x4b, &[1, 0, 1, 0, 13, 0, 1, 0][..]),
    ] {
        let request = Request {
            service,
            path: ObjectPath {
                class,
                instance,
                attribute,
            },
            data: &[],
        };
        let n = device.dispatch(request, &mut out).unwrap();
        assert_eq!(&out[..n], expected);
    }
}
