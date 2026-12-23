//! Declared object-dictionary extension routing over built-in CIP classes.

use devicenet_core::{
    CipError, DeclaredDictionary, ExplicitError, MacId, ObjectDictionary, ObjectPath, Request,
};
use devicenet_device::{Device, DeviceConfig, DeviceMode, Identity, NoStorage};

struct Vendor(u8);

impl ObjectDictionary for Vendor {
    fn dispatch(&mut self, _: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        let first = out.first_mut().ok_or(CipError::ReplyDataTooLarge)?;
        self.0 += 1;
        *first = 0xa5;
        Ok(1)
    }
}

fn request(class: u16, instance: u16, attribute: Option<u16>, service: u8) -> Request<'static> {
    Request {
        path: ObjectPath {
            class,
            instance,
            attribute,
        },
        service,
        data: &[],
    }
}

fn identity() -> Identity {
    Identity {
        vendor_id: 0x1234,
        device_type: 0x1a,
        product_code: 2,
        major_revision: 1,
        minor_revision: 1,
        serial_number: 123,
    }
}

fn claims(path: ObjectPath, service: u8) -> bool {
    // Intentional overlaps test that standard writes, malformed reads and
    // connection lifetime checks cannot be intercepted.
    matches!(
        (path.class, path.instance, path.attribute, service),
        (1, 1, Some(1), 0x0e | 0x10)
            | (1, 1, Some(0x80), 0x0e)
            | (2, 1 | 2, Some(9 | 100), 0x0e)
            | (3, 1, None, 0x32 | 0x60 | 0x4b)
            | (5, 1 | 2, Some(0x80), 0x0e)
    )
}

#[test]
fn declared_operations_extend_builtins_and_preserve_existing_checks() {
    // CIP Vol. 1 Ed. 3.37 Ch. 4, §§5A-2/3 and Appendix B; Vol. 3 Ed. 1.16 §5-4.
    let mac = MacId::new(2).unwrap();
    #[cfg(feature = "group2-only")]
    let cfg = DeviceConfig::group2_only(mac, identity());
    #[cfg(not(feature = "group2-only"))]
    let cfg = DeviceConfig::new(mac, identity());
    let mut device: Device<_, NoStorage> =
        Device::new(cfg, DeclaredDictionary::new(Vendor(0), claims));
    let mut out = [0; 2];
    for req in [
        request(1, 1, Some(0x80), 0x0e),
        request(2, 1, Some(100), 0x0e),
        request(3, 1, None, 0x32),
    ] {
        assert_eq!(device.dispatch(req, &mut out), Ok(1));
        assert_eq!(out[0], 0xa5);
    }
    assert_eq!(
        device.dispatch(request(1, 1, Some(1), 0x0e), &mut out),
        Ok(2)
    );
    assert_eq!(out, 0x1234u16.to_le_bytes());
    for (req, expected) in [
        (request(1, 1, Some(1), 0x10), CipError::ServiceNotSupported),
        (
            Request {
                data: &[1],
                ..request(1, 1, Some(1), 0x0e)
            },
            CipError::TooMuchData,
        ),
        // Vol. 1 Ed. 3.37 §4-10.2.1 and Tables 4-10.6, 4-10.8. Neither open
        // attribute 9 nor object-specific service 0x60 is a vendor extension.
        (
            request(2, 1, Some(9), 0x0e),
            CipError::AttributeNotSupported,
        ),
        (request(3, 1, None, 0x60), CipError::ServiceNotSupported),
        (request(2, 2, Some(100), 0x0e), CipError::ObjectDoesNotExist),
        #[cfg(feature = "group2-only")]
        (
            request(5, 1, Some(0x80), 0x0e),
            CipError::ObjectDoesNotExist,
        ),
        #[cfg(feature = "group2-only")]
        (
            request(5, 2, Some(0x80), 0x0e),
            CipError::ObjectDoesNotExist,
        ),
        (
            request(1, 1, Some(0x81), 0x0e),
            CipError::AttributeNotSupported,
        ),
        (request(3, 1, None, 0x4b), CipError::ServiceNotSupported),
    ] {
        assert_eq!(device.dispatch(req, &mut out), Err(expected.into()));
    }
    assert_eq!(device.dictionary().inner().0, 3);

    let mut legacy: Device<_, NoStorage> = Device::new(cfg, Vendor(0));
    assert_eq!(
        legacy.dispatch(request(1, 1, Some(0x80), 0x0e), &mut out),
        Err(ExplicitError::from(CipError::AttributeNotSupported))
    );
    assert_eq!(
        legacy.dispatch(request(0x64, 1, Some(1), 0x0e), &mut out),
        Ok(1)
    );
}

#[cfg(feature = "group2-only")]
#[test]
fn connected_explicit_port_routes_existing_class_extension() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-7.3, 3-14. The same extension is reachable on the wire.
    use devicenet_core::{CanFrame, TxOutcome};
    let mut device: Device<_, NoStorage> = Device::new(
        DeviceConfig::group2_only(MacId::new(2).unwrap(), identity()),
        DeclaredDictionary::new(Vendor(0), claims),
    );
    for time in [0, 1_000] {
        device.on_time(time);
        device.tx_result(TxOutcome::Sent);
    }
    device.on_time(2_000);
    device
        .on_frame(&CanFrame::from_raw(0x416, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
        .unwrap();
    assert_eq!(device.pending_frame().unwrap().data(), [1, 0xcb, 0]);
    device.tx_result(TxOutcome::Sent);
    device
        .on_frame(&CanFrame::from_raw(0x414, &[1, 0x0e, 1, 1, 0x80]).unwrap())
        .unwrap();
    assert_eq!(device.pending_frame().unwrap().data(), [1, 0x8e, 0xa5]);
    assert_eq!(device.dictionary().inner().0, 1);
}

#[test]
fn builtin_boi_validates_before_storage_and_routes_to_store_when_bound() {
    // Vol. 3 Ed. 1.16 §5-4.2.3: Class 0x03 Attr 3 (BOI) is always handled natively
    // by Device (returning 0 and AttributeNotSettable until storage is bound, while still
    // validating [0|1] first). Binding FailingStore persists/fails through the store.
    use devicenet_device::NonvolatileStore;
    struct FailingStore;
    impl NonvolatileStore for FailingStore {
        fn load(&mut self, _: ObjectPath, _: &mut [u8]) -> Result<Option<usize>, CipError> {
            Ok(None)
        }
        fn save(&mut self, _: ObjectPath, _: &[u8]) -> Result<(), CipError> {
            Err(CipError::StoreOperationFailure)
        }
    }
    let boi = request(3, 1, Some(3), 0x0e);
    let dict = DeclaredDictionary::new(Vendor(0), |path, _| path == boi.path);
    let mut device: Device<_, FailingStore> = Device::new(
        DeviceConfig::new(MacId::new(2).unwrap(), identity()).with_mode(DeviceMode::Local),
        dict,
    );
    let mut output = [0; 1];
    assert_eq!(device.dispatch(boi, &mut output), Ok(1));
    assert_eq!(output, [0]);
    let save = Request {
        service: 0x10,
        data: &[1],
        ..boi
    };
    // Note: bind_storage must run BEFORE any BOI access (bind_storage rejects after BOI access).
    // Test unbound BOI validation on a separate device first, then test bound FailingStore.
    assert_eq!(
        device.dispatch(save, &mut output),
        Err(ExplicitError::from(CipError::AttributeNotSettable))
    );
    assert_eq!(
        device.bind_storage(FailingStore),
        Err(CipError::ObjectStateConflict)
    );

    let dict = DeclaredDictionary::new(Vendor(0), |path, _| path == boi.path);
    let mut bound: Device<_, FailingStore> = Device::new(
        DeviceConfig::new(MacId::new(2).unwrap(), identity()).with_mode(DeviceMode::Local),
        dict,
    );
    bound.bind_storage(FailingStore).unwrap();
    assert_eq!(bound.dispatch(boi, &mut output), Ok(1));
    assert_eq!(output, [0]);
    assert_eq!(
        bound.dispatch(save, &mut output),
        Err(ExplicitError::from(CipError::StoreOperationFailure))
    );
    assert_eq!(bound.dictionary().inner().0, 0);
}

#[cfg(feature = "ucmm")]
#[test]
fn ucmm_owns_connection_lifetime_but_exposes_vendor_attributes_when_open() {
    // Vol. 3 Ed. 1.16 §2-7.2.1, CIP Vol. 1 Ed. 3.37 §3-4.
    use devicenet_core::{CanFrame, TxOutcome};
    let dict = DeclaredDictionary::new(Vendor(0), |path: ObjectPath, _| {
        path.class == 5 && path.instance == 6
    });
    let mut device: Device<_, NoStorage> =
        Device::new(DeviceConfig::ucmm(MacId::new(5).unwrap(), identity()), dict);
    let mut output = [0; 1];
    let vendor_attr = request(5, 6, Some(0x80), 0x0e);
    assert_eq!(
        device.dispatch(vendor_attr, &mut output),
        Err(ExplicitError::from(CipError::ObjectDoesNotExist))
    );
    for time in [0, 1_000] {
        device.on_time(time);
        device.tx_result(TxOutcome::Sent);
    }
    device.on_time(2_000);
    device
        .on_frame(&CanFrame::from_raw(0x780, &[0x45, 0x4b, 2, 0x34]).unwrap())
        .unwrap();
    device.tx_result(TxOutcome::Sent);
    assert_eq!(device.dispatch(vendor_attr, &mut output), Ok(1));
    assert_eq!(output, [0xa5]);
    assert_eq!(
        device.dispatch(request(5, 6, Some(1), 0x10), &mut output),
        Err(ExplicitError::from(CipError::AttributeNotSettable))
    );
    assert_eq!(
        device.dispatch(request(5, 6, None, 0x09), &mut output),
        Ok(0)
    );
    assert_eq!(
        device.dispatch(vendor_attr, &mut output),
        Err(ExplicitError::from(CipError::ObjectDoesNotExist))
    );
    assert_eq!(device.dictionary().inner().0, 1);
}

#[test]
fn custom_vendor_attributes_on_builtin_classes_preserve_mandatory_attributes() {
    // CIP Vol. 1 Ed. 3.37 Table 4-10.6 (vendor attribute 100 on built-in classes).
    let mac = MacId::new(2).unwrap();
    #[cfg(feature = "group2-only")]
    let cfg = DeviceConfig::group2_only(mac, identity());
    #[cfg(not(feature = "group2-only"))]
    let cfg = DeviceConfig::new(mac, identity());

    let dict = DeclaredDictionary::new(Vendor(0), |path: ObjectPath, service: u8| {
        matches!(service, 0x0E | 0x10)
            && matches!(path.class, 0x01..=0x05 | 0x2B)
            && path
                .attribute
                .is_some_and(devicenet_core::classes::is_vendor_attribute)
    });
    let mut device: Device<_, NoStorage> = Device::new(cfg, dict);
    let mut out = [0u8; 4];

    for class in [0x01u16, 0x02, 0x03, 0x04] {
        out[0] = 0;
        assert_eq!(
            device.dispatch(request(class, 1, Some(100), 0x0E), &mut out),
            Ok(1),
            "vendor attr 100 on built-in class 0x{class:02X} must route to dictionary"
        );
        assert_eq!(out[0], 0xA5);
    }

    // Vol. 1 Ed. 3.37 Table B-1.1. A disabled class is unknown (0x05), even
    // when the application claims a vendor attribute within it.
    let ack_result = if device.mode().has_ack_handler() {
        Ok(1)
    } else {
        Err(CipError::PathDestinationUnknown.into())
    };
    assert_eq!(
        device.dispatch(request(0x2B, 1, Some(100), 0x0E), &mut out),
        ack_result
    );

    // Standard mandatory attributes remain strictly owned by built-in objects.
    assert_eq!(
        device.dispatch(request(0x01, 1, Some(1), 0x0E), &mut out),
        Ok(2)
    );
    assert_eq!(&out[..2], &0x1234u16.to_le_bytes());
    assert_eq!(
        device.dispatch(request(0x03, 1, Some(1), 0x0E), &mut out),
        Ok(1)
    );
    assert_eq!(out[0], 2);

    // When Group 2 Explicit (0x05/1) and COS Ack Handler (0x2B/1) are active, vendor attr 100
    // routes cleanly while standard Connection/Ack Handler attributes stay built-in.
    #[cfg(feature = "group2-only")]
    {
        use devicenet_core::{CanFrame, TxOutcome};

        #[cfg(feature = "cos")]
        {
            use devicenet_core::{AssemblyEndpoint, IoMapping};
            device
                .configure_predefined(
                    devicenet_device::PredefinedConnection::ChangeOfState,
                    IoMapping::new(AssemblyEndpoint::new(8, 2), None),
                )
                .unwrap();
        }
        for time in [0, 1_000] {
            device.on_time(time);
            device.tx_result(TxOutcome::Sent);
        }
        device.on_time(2_000);
        let choice = if cfg!(feature = "cos") { 0x11 } else { 0x01 };
        device
            .on_frame(&CanFrame::from_raw(0x416, &[1, 0x4B, 3, 1, choice, 1]).unwrap())
            .unwrap();
        device.tx_result(TxOutcome::Sent);

        out[0] = 0;
        assert_eq!(
            device.dispatch(request(0x05, 1, Some(100), 0x0E), &mut out),
            Ok(1),
            "allocated Connection 0x05/1 must route vendor attr 100"
        );
        assert_eq!(out[0], 0xA5);
        assert_eq!(
            device.dispatch(request(0x05, 1, Some(1), 0x0E), &mut out),
            Ok(1),
            "Connection 0x05/1 standard State attr remains built-in"
        );
        assert_eq!(out[0], 3); // Established
        assert_eq!(
            device.dispatch(request(0x05, 6, Some(100), 0x0E), &mut out),
            Err(ExplicitError::from(CipError::ObjectDoesNotExist)),
            "Group2Only must reject vendor attr on non-existent UCMM Connection 0x05/6 even when ucmm feature is enabled"
        );

        #[cfg(feature = "cos")]
        {
            out[0] = 0;
            assert_eq!(
                device.dispatch(request(0x2B, 1, Some(100), 0x0E), &mut out),
                Ok(1),
                "active Ack Handler 0x2B/1 must route vendor attr 100"
            );
            assert_eq!(out[0], 0xA5);
            assert_eq!(
                device.dispatch(request(0x2B, 1, Some(2), 0x0E), &mut out),
                Ok(1),
                "Ack Handler 0x2B/1 standard Retry Limit attr remains built-in"
            );
        }
    }
}

#[test]
fn nonexistent_builtin_instances_never_route_to_extension_dictionary() {
    let mac = MacId::new(2).expect("valid MAC");
    #[cfg(feature = "group2-only")]
    let cfg = DeviceConfig::group2_only(mac, identity());
    #[cfg(not(feature = "group2-only"))]
    let cfg = DeviceConfig::new(mac, identity());

    let mut device: Device<_, NoStorage> =
        Device::new(cfg, DeclaredDictionary::new(Vendor(0), |_, _| true));
    let mut out = [0u8; 4];

    for (class, inst) in [(0x01u16, 2u16), (0x02, 2), (0x03, 2), (0x05, 7), (0x05, 99)] {
        assert_eq!(
            device.dispatch(request(class, inst, Some(100), 0x0E), &mut out),
            Err(ExplicitError::from(CipError::ObjectDoesNotExist)),
            "non-existent built-in instance 0x{class:02X}/{inst}/100 must return ObjectDoesNotExist"
        );
    }
    #[cfg(all(feature = "group2-only", any(feature = "cos", feature = "cyclic")))]
    assert_eq!(
        device.dispatch(request(0x2B, 2, Some(100), 0x0E), &mut out),
        Err(ExplicitError::from(CipError::ObjectDoesNotExist)),
        "non-existent Ack Handler instance 0x2B/2/100 must return ObjectDoesNotExist"
    );
    assert_eq!(
        device.dictionary().inner().0,
        0,
        "extension dictionary must never be called for non-existent built-in instances"
    );

    // Local mode has no Connection instances (1..=6), so 0x05/1/100 must return ObjectDoesNotExist.
    let mut local_dev: Device<_, NoStorage> = Device::new(
        DeviceConfig::new(mac, identity()).with_mode(DeviceMode::Local),
        DeclaredDictionary::new(Vendor(0), |_, _| true),
    );
    assert_eq!(
        local_dev.dispatch(request(0x05, 1, Some(100), 0x0E), &mut out),
        Err(ExplicitError::from(CipError::ObjectDoesNotExist)),
        "Local mode Connection 0x05/1/100 must return ObjectDoesNotExist"
    );
    assert_eq!(
        local_dev.dictionary().inner().0,
        0,
        "Local mode must not dispatch 0x05/1/100 to extension dictionary"
    );
}

#[cfg(feature = "ucmm")]
#[test]
fn unallocated_multicast_poll_set_consumed_id_returns_object_does_not_exist() {
    use devicenet_core::{CanFrame, StaticDictionary, TxOutcome};

    let mac = MacId::new(5).expect("valid MAC");
    let mut dev: Device<_, NoStorage> =
        Device::new(DeviceConfig::ucmm(mac, identity()), StaticDictionary::new());
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);

    // Open dynamic Group 2 UCMM link (group select nibble 1 = ExplicitGroup::Two).
    dev.on_frame(&CanFrame::from_raw(0x781, &[5, 0x4b, 0, 0x10]).expect("valid UCMM open"))
        .expect("UCMM Group 2 open accepted");
    assert_eq!(
        dev.pending_frame().expect("UCMM open reply").data()[1],
        0xcb,
        "UCMM Group 2 open must succeed"
    );
    dev.tx_result(TxOutcome::Sent);

    // Instance 5 (Multicast Poll) is unallocated -> SET 0x05/5/5 must return ObjectDoesNotExist
    // rather than ResourceUnavailable even while dynamic Group 2 UCMM is open.
    let multicast_cmd_id = (0x400u16 | (5 << 3) | 1).to_le_bytes();
    assert_eq!(
        dev.dispatch(Request::set_attribute(5, 5, 5, &multicast_cmd_id), &mut []),
        Err(ExplicitError::from(CipError::ObjectDoesNotExist)),
        "unallocated SET 0x05/5/5 must return ObjectDoesNotExist"
    );
}
