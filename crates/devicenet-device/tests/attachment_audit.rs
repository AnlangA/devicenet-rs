//! Attachment, nonvolatile configuration and identity invariants.
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::NetworkState;
use devicenet_core::{BaudRate, CipError, Identity, MacId, Request, ResetKind, StaticDictionary};
use devicenet_device::{Device, DeviceConfig, SwitchConfig};

fn config() -> DeviceConfig {
    DeviceConfig::new(
        MacId::new(7).expect("valid address"),
        Identity {
            vendor_id: 1,
            device_type: 0x1a,
            product_code: 7,
            major_revision: 1,
            minor_revision: 1,
            serial_number: 42,
        },
    )
}

#[path = "support/settings.rs"]
mod settings;
use settings::Store;

#[test]
fn factory_reset_clears_boi_even_without_bulk_erase() {
    // Vol. 3 Table 5-4.3, §5-4.2.3 and Vol. 1 Table 5A-2.15.
    let mut store = Store::default();
    {
        let mut dev: Device<_, &mut Store> = Device::new(config(), StaticDictionary::new());
        dev.bind_storage(&mut store).unwrap();
        dev.dispatch(Request::set_attribute(3, 1, 3, &[1]), &mut [])
            .unwrap();
        dev.reset_with(ResetKind::PowerCycle).unwrap();
        assert!(dev.restart_on_bus_off());
        dev.reset_with(ResetKind::RestoreDefaults).unwrap();
        assert!(!dev.restart_on_bus_off());
        dev.reset_with(ResetKind::RestoreDefaults).unwrap();
    }
    let mut rebooted: Device<_, &mut Store> = Device::new(config(), StaticDictionary::new());
    rebooted.bind_storage(&mut store).unwrap();
    assert!(!rebooted.restart_on_bus_off());
    assert_eq!(rebooted.storage().unwrap().writes, 2);
}

#[test]
fn attaching_storage_is_not_a_switch_reset() {
    // Vol. 3 Table 5-4.3: since power-up or last Reset.
    let mut dev: Device<_, Store> = Device::new(
        config().with_switches(SwitchConfig::software(99, 9)),
        StaticDictionary::new(),
    );
    dev.update_hardware_switches(63, 2);
    dev.update_hardware_switches(99, 9);
    dev.bind_storage(Store::default()).unwrap();
    for id in [6, 7] {
        let mut out = [0];
        assert_eq!(
            dev.dispatch(Request::get_attribute(3, 1, id), &mut out),
            Ok(1)
        );
        assert_eq!(out, [1]);
    }
    dev.reset_with(ResetKind::PowerCycle).unwrap();
    for id in [6, 7] {
        let mut out = [1];
        dev.dispatch(Request::get_attribute(3, 1, id), &mut out)
            .unwrap();
        assert_eq!(out, [0]);
    }
}

#[test]
fn overridden_dials_are_readable_without_activating_hardware_mode() {
    // Vol. 3 §§5-4.2.1–2: a valid dial can be disabled by another setting.
    let mut dev: Device<_, Store> = Device::new(
        config().with_switches(SwitchConfig::software(11, 1)),
        StaticDictionary::new(),
    );
    dev.bind_storage(Store::default()).unwrap();
    assert!(!dev.indicator_status().has_minor_recoverable_fault());
    dev.update_hardware_switches(12, 2);
    assert!(!dev.indicator_status().has_minor_recoverable_fault());
    dev.reset_with(ResetKind::PowerCycle).unwrap();
    assert_eq!(dev.mac().get(), 7);
    assert_eq!(dev.baud_rate(), BaudRate::Baud125k);
    assert_eq!(dev.storage().unwrap().writes, 0);
    for (id, expected) in [(8, 12), (9, 2)] {
        let mut value = [0];
        dev.dispatch(Request::get_attribute(3, 1, id), &mut value)
            .unwrap();
        assert_eq!(value, [expected]);
    }
    dev.dispatch(Request::set_attribute(3, 1, 1, &[15]), &mut [])
        .unwrap();
    assert_eq!(dev.mac().get(), 15);
    assert!(!dev.indicator_status().has_minor_recoverable_fault());
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
fn network_config() -> DeviceConfig {
    #[cfg(feature = "group2-only")]
    let mode = devicenet_device::DeviceMode::Group2Only;
    #[cfg(not(feature = "group2-only"))]
    let mode = devicenet_device::DeviceMode::Ucmm;
    config().with_mode(mode)
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[test]
fn invalid_identity_never_starts_network_admission() {
    let cfg = network_config();
    let valid = cfg.identity;
    for id in [
        Identity {
            vendor_id: 0,
            ..valid
        },
        Identity {
            product_code: 0,
            ..valid
        },
        Identity {
            major_revision: 128,
            ..valid
        },
        Identity {
            minor_revision: 0,
            ..valid
        },
        Identity {
            serial_number: 0,
            ..valid
        },
        Identity {
            device_type: 0xc8,
            ..valid
        },
    ] {
        let mut invalid = cfg;
        invalid.identity = id;
        assert!(matches!(
            Device::<StaticDictionary>::try_new(invalid, StaticDictionary::new()),
            Err(CipError::InvalidAttributeValue)
        ));
        let mut dev: Device<_> = Device::new(invalid, StaticDictionary::new());
        assert_eq!(dev.state(), NetworkState::AwaitingIdentity);
        assert!(dev.pending_tx().is_none());
        dev.reset();
        assert!(dev.pending_tx().is_none());
    }
}

#[cfg(feature = "group2-only")]
#[test]
fn software_wire_writes_require_persistence() {
    use devicenet_core::{CanFrame, TxOutcome};
    let mut dev: Device<_> = Device::new(
        network_config().with_switches(SwitchConfig::software(99, 9)),
        StaticDictionary::new(),
    );
    for now in [1000, 2000] {
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(now);
    }
    dev.on_frame(&CanFrame::from_raw(0x43e, &[1, 0x4B, 3, 1, 1, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    for (attr, data) in [(1, 22), (2, 1), (3, 1)] {
        dev.on_frame(&CanFrame::from_raw(0x43c, &[1, 0x10, 3, 1, attr, data]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x94, 0x0e, 0xff]);
        dev.tx_result(TxOutcome::Sent);
    }
    assert_eq!(dev.mac().get(), 7);
    assert_eq!(dev.pending_baud_rate(), BaudRate::Baud125k);
}

#[test]
fn fixed_axis_is_not_a_second_physical_dial() {
    use devicenet_device::{BaudSwitchMode, MacSwitchMode};
    let cfg = config().with_switches(SwitchConfig::new(
        MacSwitchMode::Fixed(MacId::MAX),
        BaudSwitchMode::Hardware(BaudRate::Baud250k),
    ));
    let mut dev: Device<_, Store> = Device::new(cfg, StaticDictionary::new());
    dev.bind_storage(Store::default()).unwrap();
    dev.update_hardware_switches(5, 2);
    assert!(!dev.indicator_status().has_mac_switch_mismatch());
    assert!(dev.indicator_status().has_baud_switch_mismatch());
    dev.reset_with(ResetKind::PowerCycle).unwrap();
    assert_eq!(dev.mac(), MacId::MAX);
    assert_eq!(dev.baud_rate(), BaudRate::Baud500k);
    assert_eq!(dev.storage().unwrap().values, [None, Some(2), None]);
}

#[test]
fn major_unrecoverable_fault_cannot_be_cleared_by_identity_reset() {
    use devicenet_core::{ExplicitError, ObjectDictionary, protocol::IdentityStatus};
    struct Faulted;
    impl ObjectDictionary for Faulted {
        fn identity_status(&self) -> IdentityStatus {
            IdentityStatus::MAJOR_UNRECOVERABLE_FAULT
        }
        fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::PathDestinationUnknown.into())
        }
        fn reset_application(&mut self, _: ResetKind) {
            panic!("the application must never receive Reset in this state");
        }
    }
    let mut dev: Device<_> = Device::new(config(), Faulted);
    for data in [&[][..], &[0], &[1]] {
        assert_eq!(
            dev.dispatch(Request::service(5, 1, 1, data), &mut []),
            Err(CipError::DeviceStateConflict.into())
        );
    }
}

#[test]
fn all_short_attribute_ids_match_the_base_object_matrix() {
    // DeviceNet Vol. 3 Table 5-4.3; CIP Vol. 1 Tables 5A-2.3 and 5A-3.2.
    // Local, fixed configuration with no vendor extensions.
    let mut dev: Device<_> = Device::try_new(config(), StaticDictionary::new()).unwrap();
    for class in [1, 2, 3] {
        for instance in [0, 1] {
            for attr in 0..=255 {
                let expected = match (class, instance, attr) {
                    (_, 0, 1..=3) | (1, 1, 1..=5) | (2, 1, 2) | (3, 1, 5) => Ok(2),
                    (1, 1, 6) => Ok(4),
                    (1, 1, 7) => Ok(1 + "DeviceNet Device".len()),
                    (2, 1, 1) => Ok(10),
                    (3, 1, 1..=4 | 6..=9) => Ok(1),
                    _ => Err(CipError::AttributeNotSupported.into()),
                };
                let mut out = [0xA5; 64];
                let result = dev.dispatch(Request::get_attribute(class, instance, attr), &mut out);
                assert_eq!(result, expected, "GET {class}/{instance}/{attr}");
                if let Ok(len) = expected {
                    assert_eq!(out[len], 0xA5);
                    assert_eq!(
                        dev.dispatch(
                            Request::get_attribute(class, instance, attr),
                            &mut out[..len - 1]
                        ),
                        Err(CipError::ReplyDataTooLarge.into()),
                        "short GET {class}/{instance}/{attr}"
                    );
                }
                let write = match (class, instance, attr) {
                    (3, 1, 4) => Ok(0),
                    (3, 1, 1..=3 | 5..=9) => Err(CipError::AttributeNotSettable.into()),
                    (3, 1, _) => Err(CipError::AttributeNotSupported.into()),
                    _ => Err(CipError::ServiceNotSupported.into()),
                };
                assert_eq!(
                    dev.dispatch(Request::set_attribute(class, instance, attr, &[1]), &mut []),
                    write,
                    "SET {class}/{instance}/{attr}"
                );
            }
        }
    }
}

#[test]
fn all_mac_baud_and_boi_bytes_validate_before_saving() {
    let mut dev: Device<_, Store> = Device::new(
        config().with_switches(SwitchConfig::software(99, 9)),
        StaticDictionary::new(),
    );
    dev.bind_storage(Store::default()).unwrap();
    for (id, max) in [(1, 63), (2, 2), (3, 1)] {
        for raw in 0..=u8::MAX {
            let before = dev.storage().unwrap().writes;
            let result = dev.dispatch(Request::set_attribute(3, 1, id, &[raw]), &mut []);
            if raw <= max {
                assert_eq!(result, Ok(0));
                assert_eq!(dev.storage().unwrap().writes, before + 1);
            } else {
                assert_eq!(result, Err(CipError::InvalidAttributeValue.into()));
                assert_eq!(dev.storage().unwrap().writes, before);
            }
            let mut buf = [0xff];
            assert_eq!(
                dev.dispatch(Request::get_attribute(3, 1, id), &mut buf),
                Ok(1)
            );
            assert_eq!(buf, [raw.min(max)]);
        }
    }
    assert_eq!(dev.baud_rate(), BaudRate::Baud125k);
    assert_eq!(dev.pending_baud_rate(), BaudRate::Baud500k);
}

#[test]
fn bus_off_counter_saturates_and_any_usint_clears_it() {
    let mut dev: Device<_> = Device::new(config(), StaticDictionary::new());
    for _ in 0..300 {
        dev.bus_off();
    }
    assert_eq!(dev.bus_off_counter(), 255);
    for raw in 0..=u8::MAX {
        dev.bus_off();
        assert_ne!(dev.bus_off_counter(), 0);
        assert_eq!(
            dev.dispatch(Request::set_attribute(3, 1, 4, &[raw]), &mut []),
            Ok(0)
        );
        assert_eq!(dev.bus_off_counter(), 0);
    }
}
