//! Integration tests for MFC `INT` process data assemblies, explicit routing, and extensions.

use core::cell::Cell;
use devicenet_core::{
    CipError, ExplicitError, ExtendedDictionary, IoAssemblyMap, IoAssemblyPair, MacId,
    ObjectDictionary, ObjectPath, Request, RoutedDictionary, StaticDictionary,
};
use devicenet_mfc::cip_semiconductor_objects::{ExceptionStatus, IntInputs, IntOutputCommand};
use devicenet_mfc::{
    DEFAULT_POLL_MAPPING, DEFAULT_POLL_PAIR, Device, DeviceConfig, Mfc, ProductIdentity,
    SemiconductorDevice, identity,
};

#[derive(Default)]
struct Application {
    reads: Cell<usize>,
    writes: usize,
    setpoint: i16,
}

impl SemiconductorDevice for Application {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        self.reads.set(self.reads.get() + 1);
        Ok(IntInputs {
            status: ExceptionStatus::from_bits(0x01),
            flow: -300,
            setpoint: self.setpoint,
            ..IntInputs::default()
        })
    }

    fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
        self.writes += 1;
        if let Some(value) = command.setpoint() {
            if value == i16::MIN {
                return Err(CipError::InvalidAttributeValue);
            }
            self.setpoint = value;
        }
        Ok(())
    }
}

#[test]
fn explicit_flow_and_integer_assembly_use_one_sample_per_read() {
    // CIP Volume 1 Ed. 3.37 Tables 6-29.7 and 6-29.8.
    let mut mfc = Mfc::<Application>::default();
    let mut out = [0xee; 4];
    assert_eq!(
        mfc.dispatch(Request::get_attribute(0x31, 1, 6), &mut out),
        Ok(2)
    );
    assert_eq!(&out[..2], &[0xd4, 0xfe]);
    assert_eq!(
        mfc.dispatch(Request::get_attribute(4, 2, 3), &mut out),
        Ok(3)
    );
    assert_eq!(out, [0x01, 0xd4, 0xfe, 0xee]);
    assert_eq!(mfc.app().reads.get(), 2);
}

#[test]
fn setpoint_writes_commit_once_and_share_explicit_and_assembly_readback() {
    // CIP Volume 1 Ed. 3.37 §5A-38.2 and Tables 6-29.7/8.
    let mut mfc = Mfc::new(Application::default());
    for (write, read, value) in [
        ((0x33, 1, 6), (4, 7, 3), 0x3210_i16),
        ((4, 7, 3), (0x33, 1, 6), -111_i16),
    ] {
        let raw = value.to_le_bytes();
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(write.0, write.1, write.2, &raw),
                &mut [],
            ),
            Ok(0)
        );
        let mut out = [0; 2];
        assert_eq!(
            mfc.dispatch(Request::get_attribute(read.0, read.1, read.2), &mut out),
            Ok(2)
        );
        assert_eq!(out, raw);
    }
    assert_eq!(mfc.app().writes, 2);
    assert_eq!(
        mfc.dispatch(
            Request::set_attribute(4, 7, 3, &i16::MIN.to_le_bytes()),
            &mut [],
        ),
        Err(ExplicitError::from(CipError::InvalidAttributeValue))
    );
    assert_eq!(mfc.app().setpoint, -111);
}

#[test]
fn invalid_requests_do_not_call_the_application_or_partially_write_responses() {
    // CIP Volume 1 Ed. 3.37 §6-29, Appendix A and Table B-1.1.
    let mut mfc = Mfc::new(Application::default());
    let mut out = [0xaa];
    for (req, error) in [
        (
            Request::set_attribute(4, 7, 3, &[1]),
            CipError::NotEnoughData,
        ),
        (
            Request::set_attribute(4, 7, 3, &[1, 2, 3]),
            CipError::TooMuchData,
        ),
        (
            Request::new(0x0E, ObjectPath::attribute(4, 2, 3), &[0]),
            CipError::TooMuchData,
        ),
        (
            Request::set_attribute(0x31, 1, 6, &[1, 2]),
            CipError::AttributeNotSettable,
        ),
        (
            Request::get_attribute(0x31, 1, 90),
            CipError::AttributeNotSupported,
        ),
        (
            Request::get_attribute(0x31, 2, 6),
            CipError::ObjectDoesNotExist,
        ),
        (
            Request::get_attribute(0x31, 0, 90),
            CipError::AttributeNotSupported,
        ),
        // CIP Vol. 1 Ed. 3.37 Table 6-29.13 excludes Process Variable
        // from network access on an MFC, even when its sensor is readable.
        (
            Request::get_attribute(0x33, 1, 7),
            CipError::AttributeNotSupported,
        ),
        (
            Request::set_attribute(0x33, 1, 7, &[0, 0]),
            CipError::AttributeNotSupported,
        ),
        // Table B-1.1. Gas Calibration is optional (Table 6-29.1), so a
        // default MFC has no such class, just like an unknown class ID.
        (
            Request::get_attribute(0x34, 1, 3),
            CipError::PathDestinationUnknown,
        ),
        (
            Request::get_attribute(0x4321, 1, 6),
            CipError::PathDestinationUnknown,
        ),
        (
            Request::new(0x60, ObjectPath::attribute(0x31, 1, 6), &[]),
            CipError::ServiceNotSupported,
        ),
    ] {
        assert_eq!(mfc.dispatch(req, &mut out), Err(ExplicitError::from(error)));
    }
    assert_eq!(out, [0xaa]);
    assert_eq!(mfc.app().reads.get(), 0);
    assert_eq!(mfc.app().writes, 0);
    assert_eq!(
        mfc.dispatch(Request::get_attribute(4, 2, 3), &mut out),
        Err(ExplicitError::from(CipError::ReplyDataTooLarge))
    );
    assert_eq!(out, [0xaa]);

    // CIP Vol. 1 Ed. 3.37 Tables 5A-5.3 and 6-29.1. The controller exposes
    // both INT and REAL assemblies, including those requiring the actuator.
    let mut size_buf = [0u8; 2];
    assert_eq!(
        mfc.dispatch(Request::get_attribute(4, 0, 1), &mut size_buf),
        Ok(2)
    );
    assert_eq!(u16::from_le_bytes(size_buf), 3);
    assert_eq!(
        mfc.dispatch(Request::get_attribute(4, 0, 2), &mut size_buf),
        Ok(2)
    );
    assert_eq!(u16::from_le_bytes(size_buf), 20);
    assert_eq!(
        mfc.dispatch(Request::get_attribute(4, 0, 3), &mut size_buf),
        Ok(2)
    );
    assert_eq!(u16::from_le_bytes(size_buf), 8);
    assert_eq!(
        mfc.dispatch(Request::get_attribute(4, 2, 4), &mut size_buf),
        Ok(2)
    );
    assert_eq!(u16::from_le_bytes(size_buf), 3);
    assert_eq!(
        mfc.dispatch(Request::get_attribute(4, 7, 4), &mut size_buf),
        Ok(2)
    );
    assert_eq!(u16::from_le_bytes(size_buf), 2);
}

struct SensorExtension {
    calls: u8,
}

impl RoutedDictionary for SensorExtension {
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        matches!(
            (path.class, path.instance, path.attribute, service),
            (0x31, 1, Some(6), 0x10 | 0x60) | (0x64, 1, Some(0x80), 0x0e)
        )
    }
}

impl ObjectDictionary for SensorExtension {
    fn dispatch(&mut self, _: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        let byte = out.first_mut().ok_or(CipError::ReplyDataTooLarge)?;
        self.calls += 1;
        *byte = self.calls;
        Ok(1)
    }
}

#[test]
fn profile_extension_can_add_a_vendor_attribute_but_cannot_replace_flow_access() {
    // The base profile's sensor instance and read-only indicated value come from
    // CIP Volume 1 Ed. 3.37 Table 6-29.8 and §5A-36.2.
    let mut objects = ExtendedDictionary::new(
        Mfc::new(Application::default()),
        SensorExtension { calls: 0 },
    );
    let mut out = [0xff];
    assert_eq!(
        objects.dispatch(Request::set_attribute(0x31, 1, 6, &[0, 0]), &mut out),
        Err(ExplicitError::from(CipError::AttributeNotSettable))
    );
    assert_eq!(out, [0xff]);
    assert_eq!(objects.extension.calls, 0);
    assert_eq!(
        objects.dispatch(Request::get_attribute(0x64, 1, 0x80), &mut out),
        Ok(1)
    );
    assert_eq!(out, [1]);
    assert_eq!(
        objects.dispatch(
            Request::new(0x60, ObjectPath::attribute(0x31, 1, 6), &[]),
            &mut out,
        ),
        Err(ExplicitError::from(CipError::ServiceNotSupported))
    );
    assert_eq!(
        objects.dispatch(Request::get_attribute(0x31, 1, 0x81), &mut out),
        Err(ExplicitError::from(CipError::AttributeNotSupported))
    );
    assert_eq!(objects.base.app().reads.get(), 0);
}

#[test]
fn extended_profile_selects_poll_layout_without_sampling_process_data() {
    // CIP Volume 1 Ed. 3.37, Tables 6-29.6/7.
    let profile = ExtendedDictionary::new(
        Mfc::new(Application::default()),
        SensorExtension { calls: 0 },
    );
    assert_eq!(
        profile.poll_mapping(DEFAULT_POLL_PAIR),
        Ok(DEFAULT_POLL_MAPPING)
    );
    let cfg = DeviceConfig::group2_only(
        MacId::new(2).unwrap(),
        identity(ProductIdentity {
            vendor_id: 1,
            product_code: 1,
            major_revision: 1,
            minor_revision: 1,
            serial_number: 1,
        }),
    );
    let mut device: Device<_> = Device::new(cfg, profile);
    assert_eq!(
        device.select_poll(IoAssemblyPair::new(Some(7), Some(2))),
        Err(CipError::InvalidAttributeValue)
    );
    let mut manual: Device<_> = Device::new(cfg, StaticDictionary::new());
    assert_eq!(
        device.select_poll(DEFAULT_POLL_PAIR),
        manual.configure_poll(DEFAULT_POLL_MAPPING)
    );
    assert_eq!(device.dictionary().extension.calls, 0);
    assert_eq!(device.dictionary().base.app().reads.get(), 0);
    assert_eq!(device.dictionary().base.app().writes, 0);
}
