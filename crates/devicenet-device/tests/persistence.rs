//! Nonvolatile BOI persistence, reset behavior, and TX generation token tests.

use devicenet_core::{
    CipError, ExplicitError, MacId, ObjectPath, Request, ResetKind, StaticDictionary,
};
use devicenet_device::{Device, DeviceConfig, DeviceMode, NoStorage, NonvolatileStore};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use {
    devicenet_core::{CanFrame, TxCompletion, TxOutcome},
    devicenet_device::NetworkState,
};

const BOI: ObjectPath = ObjectPath {
    class: 3,
    instance: 1,
    attribute: Some(3),
};

struct Store<'a> {
    value: &'a mut Option<u8>,
    writable: bool,
    clears: &'a mut usize,
}

impl NonvolatileStore for Store<'_> {
    fn load(&mut self, path: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        if path != BOI {
            return Ok(None);
        }
        let Some(value) = *self.value else {
            return Ok(None);
        };
        *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = value;
        Ok(Some(1))
    }
    fn save(&mut self, path: ObjectPath, data: &[u8]) -> Result<(), CipError> {
        if path != BOI {
            return Err(CipError::PathDestinationUnknown);
        }
        if !self.writable {
            return Err(CipError::StoreOperationFailure);
        }
        let &byte = data.first().ok_or(CipError::NotEnoughData)?;
        *self.value = Some(byte);
        Ok(())
    }
    fn clear_all(&mut self) -> Result<(), CipError> {
        *self.value = None;
        *self.clears += 1;
        Ok(())
    }
}

fn set(value: &[u8]) -> Request<'_> {
    Request {
        service: 0x10,
        path: BOI,
        data: value,
    }
}
fn get() -> Request<'static> {
    Request {
        service: 0x0e,
        path: BOI,
        data: &[],
    }
}
fn default_identity() -> devicenet_device::Identity {
    devicenet_device::Identity {
        vendor_id: 1,
        device_type: 1,
        product_code: 1,
        major_revision: 1,
        minor_revision: 0,
        serial_number: 2,
    }
}

// Vol. 3 Ed. 1.16 table 5-4.3 and §5-4.2.3. A failed store must preserve
// both the live attribute and the value restored by the next instance.
#[test]
fn boi_validates_before_saving_and_restores_across_instances() {
    let mac = MacId::new(2).unwrap();
    let cfg = DeviceConfig::new(mac, default_identity());
    let mut saved = None;
    let mut clears = 0;
    let mut out = [0xff];
    {
        let mut device: Device<_, Store<'_>> = Device::new(cfg, StaticDictionary::new());
        device
            .bind_storage(Store {
                value: &mut saved,
                writable: true,
                clears: &mut clears,
            })
            .unwrap();
        assert_eq!(device.dispatch(get(), &mut out), Ok(1));
        assert_eq!(out, [0]);
        assert_eq!(
            device.dispatch(set(&[2]), &mut []),
            Err(ExplicitError::from(CipError::InvalidAttributeValue))
        );
        assert_eq!(device.dispatch(set(&[1]), &mut []), Ok(0));
    }
    assert_eq!(saved, Some(1));
    let mut device: Device<_, Store<'_>> = Device::new(cfg, StaticDictionary::new());
    device
        .bind_storage(Store {
            value: &mut saved,
            writable: false,
            clears: &mut clears,
        })
        .unwrap();
    assert_eq!(
        device.dispatch(set(&[0]), &mut []),
        Err(ExplicitError::from(CipError::StoreOperationFailure))
    );
    assert_eq!(device.dispatch(get(), &mut out), Ok(1));
    assert_eq!(out, [1]);
}

#[test]
fn boi_without_storage_validates_value_before_returning_not_settable() {
    // DeviceNet PCTS BOI invalid-value case: SET > 1 => 0x09 even with NoStorage;
    // valid SET [0|1] with NoStorage => 0x0E AttributeNotSettable.
    let cfg =
        DeviceConfig::new(MacId::new(2).unwrap(), default_identity()).with_mode(DeviceMode::Local);
    let mut device: Device<_, NoStorage> = Device::new(cfg, StaticDictionary::new());
    let mut out = [0xff];
    assert_eq!(device.dispatch(get(), &mut out), Ok(1));
    assert_eq!(out, [0]);
    assert_eq!(
        device.dispatch(set(&[2]), &mut []),
        Err(ExplicitError::from(CipError::InvalidAttributeValue))
    );
    assert_eq!(
        device.dispatch(set(&[]), &mut []),
        Err(ExplicitError::from(CipError::NotEnoughData))
    );
    assert_eq!(
        device.dispatch(set(&[0, 1]), &mut []),
        Err(ExplicitError::from(CipError::TooMuchData))
    );
    assert_eq!(
        device.dispatch(set(&[1]), &mut []),
        Err(ExplicitError::from(CipError::AttributeNotSettable))
    );
}

#[test]
fn identity_reset_type0_retains_nv_boi_while_type1_clears_nv_boi() {
    fn reset_req(arg: &[u8]) -> Request<'_> {
        Request {
            service: 0x05,
            path: ObjectPath {
                class: 1,
                instance: 1,
                attribute: None,
            },
            data: arg,
        }
    }
    let cfg =
        DeviceConfig::new(MacId::new(2).unwrap(), default_identity()).with_mode(DeviceMode::Local);
    let mut saved = None;
    let mut clears = 0;
    let mut device: Device<_, Store<'_>> = Device::new(cfg, StaticDictionary::new());
    device
        .bind_storage(Store {
            value: &mut saved,
            writable: true,
            clears: &mut clears,
        })
        .unwrap();
    assert_eq!(device.dispatch(set(&[1]), &mut []), Ok(0));

    let mut out = [0u8; 4];
    assert_eq!(
        device.dispatch(reset_req(&[2]), &mut out),
        Err(ExplicitError::from(CipError::InvalidParameter))
    );

    // Type 0 (PowerCycle): retains BOI = 1
    assert_eq!(device.dispatch(reset_req(&[0]), &mut out), Ok(0));
    assert_eq!(device.dispatch(get(), &mut out), Ok(1));
    assert_eq!(out[0], 1);

    // Type 1 (RestoreDefaults): calls clear_all() and resets BOI = 0
    assert_eq!(device.dispatch(reset_req(&[1]), &mut out), Ok(0));
    assert_eq!(device.dispatch(get(), &mut out), Ok(1));
    assert_eq!(out[0], 0);
    assert_eq!(clears, 1);
    assert_eq!(saved, None);
    let _ = ResetKind::PowerCycle;
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
fn network_config(mac: MacId) -> DeviceConfig {
    #[cfg(feature = "group2-only")]
    {
        DeviceConfig::group2_only(mac, default_identity())
    }
    #[cfg(all(not(feature = "group2-only"), feature = "ucmm"))]
    {
        DeviceConfig::ucmm(mac, default_identity())
    }
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[test]
fn stale_mailbox_confirmations_do_not_advance_restarted_admission() {
    let mac = MacId::new(2).unwrap();
    let mut device: Device<_> = Device::new(network_config(mac), StaticDictionary::new());
    let (old, old_frame) = device.pending_tx().map(|tx| (tx.token, *tx.frame)).unwrap();
    device.reset();
    let pending = device.pending_tx().unwrap();
    let current = pending.token;
    assert_eq!(*pending.frame, old_frame);
    assert_ne!(current, old);
    assert_eq!(
        device.complete_tx(old, TxOutcome::Sent),
        TxCompletion::Stale
    );
    assert_eq!(device.next_deadline(), None);
    assert_eq!(
        device.complete_tx(current, TxOutcome::Sent),
        TxCompletion::Applied
    );
    assert_eq!(device.next_deadline(), Some(1000));
    assert_eq!(
        device.complete_tx(current, TxOutcome::Sent),
        TxCompletion::Stale
    );
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
struct MacStore {
    mac: u8,
    fail_baud_load: bool,
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
impl NonvolatileStore for MacStore {
    fn load(&mut self, path: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        if path == ObjectPath::attribute(3, 1, 1) {
            *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = self.mac;
            return Ok(Some(1));
        }
        if self.fail_baud_load && path == ObjectPath::attribute(3, 1, 2) {
            return Err(CipError::StoreOperationFailure);
        }
        Ok(None)
    }

    fn save(&mut self, _: ObjectPath, _: &[u8]) -> Result<(), CipError> {
        Err(CipError::StoreOperationFailure)
    }
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[test]
fn bind_storage_retires_the_previous_mac_check_only_after_commit() {
    let cfg = network_config(MacId::new(63).unwrap())
        .with_switches(devicenet_device::SwitchConfig::software(99, 3));
    let mut device: Device<_, MacStore> = Device::new(cfg, StaticDictionary::new());
    let old = device.pending_tx().unwrap().token;
    device
        .bind_storage(MacStore {
            mac: 10,
            fail_baud_load: false,
        })
        .unwrap();

    // DeviceNet Vol. 3 Ed. 1.16 §2-3.3: start the wait on successful transmission
    // of the new address check, even if the previous mailbox completes late.
    assert_eq!(
        device.complete_tx(old, TxOutcome::Sent),
        TxCompletion::Stale
    );
    assert_eq!(device.next_deadline(), None);
    let pending = device.pending_tx().unwrap();
    assert_eq!(pending.frame.id().raw(), 0x457);
    let current = pending.token;
    assert_ne!(current, old);
    device.on_time(50);
    assert_eq!(
        device.complete_tx(current, TxOutcome::Sent),
        TxCompletion::Applied
    );
    assert_eq!(device.next_deadline(), Some(1050));
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[test]
fn bind_storage_preserves_admission_for_same_mac_or_failed_load() {
    let cfg = network_config(MacId::new(63).unwrap())
        .with_switches(devicenet_device::SwitchConfig::software(99, 3));
    for (mac, fail_baud_load, expected) in [
        (63, false, Ok(())),
        (10, true, Err(CipError::StoreOperationFailure)),
    ] {
        let mut device: Device<_, MacStore> = Device::new(cfg, StaticDictionary::new());
        let old = device.pending_tx().unwrap().token;
        assert_eq!(
            device.bind_storage(MacStore {
                mac,
                fail_baud_load
            }),
            expected
        );
        assert_eq!(device.mac().get(), 63);
        assert_eq!(
            device.complete_tx(old, TxOutcome::Sent),
            TxCompletion::Applied
        );
        assert_eq!(device.next_deadline(), Some(1000));
    }

    // Binding the same address during a running wait must not restart stage one.
    let mut device: Device<_, MacStore> = Device::new(cfg, StaticDictionary::new());
    device.tx_result(TxOutcome::Sent);
    device.on_time(500);
    device
        .bind_storage(MacStore {
            mac: 63,
            fail_baud_load: false,
        })
        .unwrap();
    assert!(device.pending_tx().is_none(), "no replacement MAC check");
    assert_eq!(device.next_deadline(), Some(1000));
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[test]
fn recovered_port_rechecks_address_and_second_bus_off_holds_in_reset() {
    let mut saved = Some(1);
    let mut clears = 0;
    let mut device: Device<_, Store<'_>> = Device::new(
        network_config(MacId::new(2).unwrap()),
        StaticDictionary::new(),
    );
    device
        .bind_storage(Store {
            value: &mut saved,
            writable: true,
            clears: &mut clears,
        })
        .unwrap();
    device.tx_result(TxOutcome::Sent);
    device.on_time(1000);
    device.tx_result(TxOutcome::Sent);
    device.on_time(2000);
    assert_eq!(device.state(), NetworkState::Online);
    device.bus_off();
    assert_eq!(device.state(), NetworkState::Checking);
    assert!(device.pending_tx().is_some());
    assert_eq!(device.bus_off_counter(), 1);
    device.bus_off();
    assert_eq!(device.state(), NetworkState::CommunicationFault);
    assert!(device.pending_tx().is_none());
    assert_eq!(device.bus_off_counter(), 2);
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[test]
fn duplicate_mac_probe_while_defense_pending_returns_receive_busy() {
    let mut device: Device<_> = Device::new(
        network_config(MacId::new(2).unwrap()),
        StaticDictionary::new(),
    );
    device.tx_result(TxOutcome::Sent);
    device.on_time(1000);
    device.tx_result(TxOutcome::Sent);
    device.on_time(2000);
    assert_eq!(device.state(), NetworkState::Online);

    let probe = CanFrame::from_raw(0x417, &[0, 0x01, 0, 0x99, 0x88, 0x77, 0x66]).unwrap();
    device.on_frame(&probe).unwrap();
    assert_eq!(device.on_frame(&probe), Err(devicenet_device::ReceiveBusy));
    assert!(device.pending_tx().is_some());
    device.tx_result(TxOutcome::Sent);
    assert!(device.pending_tx().is_none());
}

#[test]
fn device_bind_storage_propagates_mac_and_baud_errors() {
    struct FailingLoadStore {
        fail_path: ObjectPath,
    }

    impl NonvolatileStore for FailingLoadStore {
        fn load(&mut self, path: ObjectPath, _out: &mut [u8]) -> Result<Option<usize>, CipError> {
            if path == self.fail_path {
                Err(CipError::StoreOperationFailure)
            } else {
                Ok(None)
            }
        }
        fn save(&mut self, _path: ObjectPath, _data: &[u8]) -> Result<(), CipError> {
            Ok(())
        }
        fn clear_all(&mut self) -> Result<(), CipError> {
            Ok(())
        }
    }

    let cfg =
        DeviceConfig::new(MacId::new(2).unwrap(), default_identity()).with_mode(DeviceMode::Local);
    for attr in [1u16, 2, 3] {
        let mut device: Device<_, FailingLoadStore> = Device::new(cfg, StaticDictionary::new());
        let fail_path = ObjectPath {
            class: 3,
            instance: 1,
            attribute: Some(attr),
        };
        assert_eq!(
            device.bind_storage(FailingLoadStore { fail_path }),
            Err(CipError::StoreOperationFailure)
        );
        assert!(!device.has_storage());
    }
}

// Vol. 3 Ed. 1.16 §§5-4.2.1–2: only valid settings may replace the
// active MAC/baud. A failed read must not be treated as an absent key.
#[derive(Default)]
struct FaultStore {
    read_fault: Option<(u16, Result<Option<usize>, CipError>)>,
    writes: Vec<ObjectPath>,
}

impl NonvolatileStore for FaultStore {
    fn load(&mut self, key: ObjectPath, _: &mut [u8]) -> Result<Option<usize>, CipError> {
        if let Some((id, result)) = self.read_fault
            && key == ObjectPath::attribute(3, 1, id)
        {
            return result;
        }
        Ok(None)
    }

    fn save(&mut self, key: ObjectPath, _: &[u8]) -> Result<(), CipError> {
        self.writes.push(key);
        Ok(())
    }
}

#[test]
fn reset_reports_storage_read_errors_and_keeps_software_settings() {
    use devicenet_device::{BaudRate, SwitchConfig};

    let cfg = DeviceConfig::new(MacId::new(17).unwrap(), default_identity())
        .with_baud_rate(BaudRate::Baud500k)
        .with_switches(SwitchConfig::from_rotary_switches(99, 9));
    for (id, fault, expected) in [
        (
            1,
            Err(CipError::ResourceUnavailable),
            CipError::ResourceUnavailable,
        ),
        (
            2,
            Err(CipError::ResourceUnavailable),
            CipError::ResourceUnavailable,
        ),
        (2, Ok(Some(0)), CipError::StoreOperationFailure),
        (2, Ok(Some(2)), CipError::StoreOperationFailure),
    ] {
        let mut device: Device<_, FaultStore> = Device::new(cfg, StaticDictionary::new());
        device.bind_storage(FaultStore::default()).unwrap();
        device.storage_mut().unwrap().read_fault = Some((id, fault));
        assert_eq!(device.reset_with(ResetKind::PowerCycle), Err(expected));
        assert_eq!(device.mac(), cfg.mac);
        if id == 2 {
            assert_eq!(device.baud_rate(), cfg.baud_rate);
            assert_eq!(device.pending_baud_rate(), cfg.baud_rate);
        }
        assert!(device.storage().unwrap().writes.is_empty());
        let reset = Request::service(5, 1, 1, &[]);
        assert_eq!(device.dispatch(reset, &mut []), Err(expected.into()));
    }
}

#[test]
fn hardware_reset_does_not_write_an_unreadable_key() {
    use devicenet_device::{BaudRate, SwitchConfig};

    let cfg = DeviceConfig::new(MacId::new(2).unwrap(), default_identity())
        .with_switches(SwitchConfig::from_rotary_switches(2, 0));
    for id in [1, 2] {
        let mut device: Device<_, FaultStore> = Device::new(cfg, StaticDictionary::new());
        device.bind_storage(FaultStore::default()).unwrap();
        let store = device.storage_mut().unwrap();
        store.writes.clear();
        store.read_fault = Some((id, Err(CipError::ResourceUnavailable)));
        device.update_hardware_switches(21, 2);
        assert_eq!(
            device.reset_with(ResetKind::PowerCycle),
            Err(CipError::ResourceUnavailable)
        );
        // Both switches latch even on failure. Only the readable key is synchronized.
        assert_eq!(device.mac().get(), 21);
        assert_eq!(device.baud_rate(), BaudRate::Baud500k);
        assert_eq!(
            device.storage().unwrap().writes,
            [ObjectPath::attribute(3, 1, 3 - id)]
        );
    }
}
