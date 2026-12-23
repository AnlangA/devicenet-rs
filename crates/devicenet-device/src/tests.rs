use super::*;
use crate::persistence::BUS_OFF_INTERRUPT;
#[cfg(feature = "group2-only")]
use crate::persistence::{DEVICENET_BAUD, DEVICENET_MAC};
use core::mem::MaybeUninit;
#[cfg(all(feature = "group2-only", feature = "poll"))]
use devicenet_core::objects::write_value;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::protocol::service;
#[cfg(all(feature = "group2-only", feature = "poll"))]
use devicenet_core::protocol::{IdentityStatus, attr, class_id, connection};
use devicenet_core::{ExplicitError, ObjectPath, StaticDictionary};

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const GET: u8 = service::GET_ATTRIBUTE_SINGLE;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const SET: u8 = service::SET_ATTRIBUTE_SINGLE;

fn test_identity() -> Identity {
    Identity {
        vendor_id: 0x1234,
        device_type: 0x1a,
        product_code: 0x0042,
        major_revision: 2,
        minor_revision: 3,
        serial_number: 0x1122_3344,
    }
}

fn test_config(mode: DeviceMode) -> DeviceConfig {
    DeviceConfig::new(MacId::new(5).unwrap(), test_identity())
        .with_mode(mode)
        .with_baud_rate(BaudRate::Baud250k)
}

fn get_req(class: u16, instance: u16, attribute: u16) -> Request<'static> {
    Request::get_attribute(class, instance, attribute)
}

#[test]
fn mandatory_base_objects_and_init_in_place() {
    let mut slot = MaybeUninit::<Device<StaticDictionary, NoStorage, 64, 16>>::uninit();
    let dev = Device::init_in_place(
        &mut slot,
        test_config(DeviceMode::default()),
        StaticDictionary::new(),
    );

    // Class 0x01 Identity (Vol. 1 §5A-2)
    let mut out = [0u8; 32];
    assert_eq!(dev.dispatch(get_req(1, 0, 1), &mut out), Ok(2));
    assert_eq!(&out[..2], &1u16.to_le_bytes());
    assert_eq!(dev.dispatch(get_req(1, 1, 1), &mut out), Ok(2));
    assert_eq!(&out[..2], &0x1234u16.to_le_bytes());

    // Class 0x02 Message Router (Vol. 1 §5A-3): Instance 0 attrs 1..=3 & Instance 1 Object_list
    for attr_id in 1..=3 {
        assert_eq!(dev.dispatch(get_req(2, 0, attr_id), &mut out), Ok(2));
        assert_eq!(&out[..2], &1u16.to_le_bytes());
    }
    let n = dev.dispatch(get_req(2, 1, 1), &mut out).unwrap();
    let count = usize::from(u16::from_le_bytes([out[0], out[1]]));
    assert_eq!(n, 2 + count * 2);
    let expected: &[u16] = if cfg!(all(
        any(feature = "cos", feature = "cyclic"),
        any(feature = "group2-only", feature = "ucmm")
    )) && dev.mode() != DeviceMode::Local
    {
        &[0x01, 0x02, 0x03, 0x05, 0x2b]
    } else {
        &[0x01, 0x02, 0x03, 0x05]
    };
    assert_eq!(count, expected.len());
    for (i, &cls) in expected.iter().enumerate() {
        assert_eq!(u16::from_le_bytes([out[2 + i * 2], out[3 + i * 2]]), cls);
    }

    // Class 0x03 DeviceNet Object (Vol. 3 §5-4): Instance 0 + Attrs 1..=5
    assert_eq!(dev.dispatch(get_req(3, 0, 1), &mut out), Ok(2));
    assert_eq!(&out[..2], &2u16.to_le_bytes());
    assert_eq!(dev.dispatch(get_req(3, 0, 2), &mut out), Ok(2));
    assert_eq!(&out[..2], &1u16.to_le_bytes());
    assert_eq!(dev.dispatch(get_req(3, 0, 3), &mut out), Ok(2));
    assert_eq!(&out[..2], &1u16.to_le_bytes());

    assert_eq!(dev.dispatch(get_req(3, 1, 1), &mut out), Ok(1));
    assert_eq!(out[0], 5);
    assert_eq!(dev.dispatch(get_req(3, 1, 2), &mut out), Ok(1));
    assert_eq!(out[0], BaudRate::Baud250k.as_u8());
    // Attr 3 (BOI): GET returns 0 and marks boi_accessed; SET > 1 returns 0x09 even with NoStorage;
    // SET 0/1 returns 0x0E with NoStorage.
    assert!(!dev.boi_accessed());
    assert_eq!(dev.dispatch(get_req(3, 1, 3), &mut out), Ok(1));
    assert_eq!(out[0], 0);
    assert!(dev.boi_accessed());
    assert!(!dev.restart_on_bus_off());
    assert_eq!(
        dev.dispatch(Request::set_attribute(3, 1, 3, &[2]), &mut out),
        Err(CipError::InvalidAttributeValue.into())
    );
    assert_eq!(
        dev.dispatch(Request::set_attribute(3, 1, 3, &[1]), &mut out),
        Err(CipError::AttributeNotSettable.into())
    );
    // Attr 4 (Bus-Off Counter): saturates on bus_off().
    assert_eq!(dev.dispatch(get_req(3, 1, 4), &mut out), Ok(1));
    assert_eq!(out[0], 0);
    dev.bus_off();
    assert_eq!(dev.dispatch(get_req(3, 1, 4), &mut out), Ok(1));
    assert_eq!(out[0], 1);
}

#[cfg(all(feature = "ucmm", feature = "poll"))]
#[derive(Default)]
struct UcmmTestStore {
    boi: Option<u8>,
    cleared: bool,
}

#[cfg(all(feature = "ucmm", feature = "poll"))]
impl NonvolatileStore for UcmmTestStore {
    fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        if key == BUS_OFF_INTERRUPT {
            return Ok(self.boi.map(|v| {
                out[0] = v;
                1
            }));
        }
        Ok(None)
    }
    fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
        if key == BUS_OFF_INTERRUPT {
            self.boi = Some(data[0]);
        }
        Ok(())
    }
    fn clear_all(&mut self) -> Result<(), CipError> {
        self.boi = None;
        self.cleared = true;
        Ok(())
    }
}

#[cfg(all(feature = "ucmm", feature = "poll"))]
struct UcmmTestApp {
    last_reset: Option<ResetKind>,
    output: [u8; 2],
    input: [u8; 2],
}

#[cfg(all(feature = "ucmm", feature = "poll"))]
impl ObjectDictionary for UcmmTestApp {
    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        visit(0x04);
        visit(0x30);
    }
    fn reset_application(&mut self, kind: ResetKind) {
        self.last_reset = Some(kind);
    }
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        match (
            req.service,
            req.path.class,
            req.path.instance,
            req.path.attribute,
        ) {
            (GET, 4, 2, Some(3)) => {
                out[..2].copy_from_slice(&self.input);
                Ok(2)
            }
            (SET, 4, 7, Some(3)) => {
                self.output.copy_from_slice(req.data);
                Ok(0)
            }
            (GET, 0x30, 1, Some(1)) => {
                let data = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
                out[..10].copy_from_slice(&data);
                Ok(10)
            }
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

#[cfg(all(feature = "ucmm", feature = "poll"))]
fn setup_ucmm_poll_device() -> Device<UcmmTestApp, UcmmTestStore, 64, 16> {
    let mut dev = Device::<UcmmTestApp, UcmmTestStore, 64, 16>::new(
        test_config(DeviceMode::Ucmm),
        UcmmTestApp {
            last_reset: None,
            output: [0; 2],
            input: [0xaa, 0x55],
        },
    );
    dev.bind_storage(UcmmTestStore {
        boi: Some(1),
        cleared: false,
    })
    .unwrap();
    dev.configure_poll(IoMapping::new(
        AssemblyEndpoint::new(2, 2),
        AssemblyEndpoint::new(7, 2),
    ))
    .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    assert_eq!(dev.state(), NetworkState::Online);
    assert_eq!(
        dev.bind_storage(UcmmTestStore::default()).err(),
        Some(CipError::ObjectStateConflict)
    );
    dev.on_frame(&CanFrame::from_raw(0x781, &[0x05, 0x4b, 0x00, 0x30]).unwrap())
        .unwrap();
    assert_eq!(
        dev.pending_frame().unwrap().data(),
        &[0x01, 0xcb, 0, 0, 6, 0]
    );
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x601, &[0x05, 0x4b, 0x03, 0x01, 0x03, 0x01]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x01, 0xcb, 0]);
    dev.tx_result(TxOutcome::Sent);
    dev
}

#[cfg(all(feature = "ucmm", feature = "poll"))]
#[test]
fn ucmm_device_supports_concurrent_explicit_ports_and_poll_and_reset_type1() {
    let mut dev = setup_ucmm_poll_device();

    // Check Class 0x05 Attrs 7/8 report EXP_CAP (64) consistently on-wire & locally.
    let mut out = [0u8; 4];
    assert_eq!(dev.dispatch(get_req(5, 1, 7), &mut out), Ok(2));
    assert_eq!(&out[..2], &64u16.to_le_bytes());
    assert_eq!(dev.dispatch(get_req(5, 6, 7), &mut out), Ok(2));
    assert_eq!(&out[..2], &64u16.to_le_bytes());

    // Concurrent fragmented explicit exchanges on BOTH Predefined Port 1 AND UCMM Port 6!
    dev.on_frame(&CanFrame::from_raw(0x42c, &[0x81, 0x00, 0x0e, 0x30, 0x01, 0x01]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x81, 0xc0, 0]);
    dev.tx_result(TxOutcome::Sent);

    // Now Port 1 is mid-reception (`receiving() == true`). Send a complete request on Port 6!
    dev.on_frame(&CanFrame::from_raw(0x601, &[0x05, 0x0e, 0x05, 0x06, 0x07]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x01, 0x8e, 64, 0]);
    dev.tx_result(TxOutcome::Sent);

    // Finish Port 1's fragmented request; Port 1 returns fragmented 11-byte response!
    dev.on_frame(&CanFrame::from_raw(0x42c, &[0x81, 0x81]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x81, 0xc1, 0]); // Final ACK
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(
        dev.pending_frame().unwrap().data(),
        &[0x81, 0x00, 0x8e, 1, 2, 3, 4, 5]
    );
    dev.tx_result(TxOutcome::Sent);
    // While Port 1 is transmitting (awaiting peer ACK), Port 6 can still start a fragmented request!
    dev.on_frame(&CanFrame::from_raw(0x601, &[0x85, 0x00, 0x0e, 0x02, 0x01, 0x01]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x81, 0xc0, 0]);
    dev.tx_result(TxOutcome::Sent);

    // Complete Port 1 ACK -> sends second fragment of Port 1 response.
    dev.on_frame(&CanFrame::from_raw(0x42c, &[0x81, 0xc0, 0]).unwrap())
        .unwrap();
    assert_eq!(
        dev.pending_frame().unwrap().data(),
        &[0x81, 0x81, 6, 7, 8, 9, 10]
    );
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x42c, &[0x81, 0xc1, 0]).unwrap())
        .unwrap();

    // Complete Port 6's fragmented request -> gets Object_list (0x02/1/1) including 0x04, 0x30!
    dev.on_frame(&CanFrame::from_raw(0x601, &[0x85, 0x81]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x81, 0xc1, 0]);
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(dev.pending_frame().unwrap().data()[1], 0x00);
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x601, &[0x85, 0xc0, 0]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    if dev.pending_frame().is_some() {
        dev.tx_result(TxOutcome::Sent);
    }
    dev.on_frame(&CanFrame::from_raw(0x601, &[0x85, 0xc1, 0]).unwrap())
        .unwrap();
    if let Some(frame) = dev.pending_frame()
        && frame.data()[1] & 0xc0 == 0x80
    {
        dev.tx_result(TxOutcome::Sent);
        dev.on_frame(&CanFrame::from_raw(0x601, &[0x85, 0xc2, 0]).unwrap())
            .unwrap();
    }
    assert!(dev.pending_tx().is_none());

    // Set Poll EPR and verify Vol. 3 §3-11.2 0-byte Poll Idle stays Idle (Extended Status 7)!
    dev.on_frame(&CanFrame::from_raw(0x42c, &[0x01, 0x10, 0x05, 0x02, 0x09, 0x00, 0x00]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x42d, &[]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0xaa, 0x55]);
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(dev.core.identity_status_word().bits() & 0x00f0, 0x0070); // Idle (7)

    // Identity Reset Type 1 (RestoreDefaults) clears NV after confirmed 0x85 TX!
    dev.on_frame(&CanFrame::from_raw(0x601, &[0x05, 0x05, 0x01, 0x01, 0x01]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x01, 0x85]);
    // Before TX confirmation, still Online and BOI still true.
    assert_eq!(dev.state(), NetworkState::Online);
    assert!(dev.restart_on_bus_off());
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(dev.state(), NetworkState::Checking);
    assert_eq!(
        dev.dictionary().last_reset,
        Some(ResetKind::RestoreDefaults)
    );
    assert!(dev.storage().unwrap().cleared);
    assert!(!dev.restart_on_bus_off());
}

#[cfg(all(feature = "group2-only", feature = "bit-strobe"))]
#[test]
fn ignored_bit_strobe_frame_does_not_clear_pending_reply() {
    struct StrobeApp {
        writes: u8,
    }
    impl ObjectDictionary for StrobeApp {
        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
            match (
                req.service,
                req.path.class,
                req.path.instance,
                req.path.attribute,
            ) {
                (GET, 4, 8, Some(3)) => {
                    out[..2].copy_from_slice(&[0xa5, 0xa5]);
                    Ok(2)
                }
                (SET, 4, 9, Some(3)) => {
                    self.writes += 1;
                    Ok(0)
                }
                _ => Err(CipError::PathDestinationUnknown.into()),
            }
        }
    }

    let mut dev = Device::<StrobeApp, NoStorage, 64, 16>::new(
        DeviceConfig::new(MacId::new(9).unwrap(), test_identity())
            .with_mode(DeviceMode::Group2Only),
        StrobeApp { writes: 0 },
    );
    dev.configure_predefined(
        PredefinedConnection::BitStrobe,
        IoMapping::new(AssemblyEndpoint::new(8, 2), AssemblyEndpoint::new(9, 1)),
    )
    .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    assert_eq!(dev.state(), NetworkState::Online);

    // Allocate Explicit + Bit-Strobe (0x05) from MAC 1, then set Bit-Strobe EPR = 0.
    dev.on_frame(&CanFrame::from_raw(0x44e, &[1, 0x4b, 3, 1, 5, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x44c, &[1, 0x10, 5, 3, 9, 0, 0]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);

    // Trigger valid 8-byte Bit-Strobe run frame -> queues 0x389 reply.
    let run = CanFrame::from_raw(0x408, &[0, 2, 0, 0, 0, 0, 0, 0]).unwrap();
    dev.on_frame(&run).unwrap();
    let expected_reply = CanFrame::from_raw(0x389, &[0xa5, 0xa5]).unwrap();
    assert_eq!(dev.pending_frame(), Some(&expected_reply));
    dev.tx_result(TxOutcome::Retry);

    // Invalid-length (7-byte) Bit-Strobe frame returns Ok(()) but MUST NOT clobber pending reply!
    dev.on_frame(&CanFrame::from_raw(0x408, &[9; 7]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame(), Some(&expected_reply));
    assert_eq!(dev.on_frame(&run), Err(ReceiveBusy));
    assert_eq!(dev.dictionary().writes, 1);
}

#[test]
fn base_objects_attribute_precedence_and_bus_off_counter_reset() {
    let mut dev: Device<_> = Device::new(test_config(DeviceMode::Local), StaticDictionary::new());
    let mut out = [0u8; 8];

    assert_eq!(
        dev.dispatch(Request::set_attribute(2, 1, 99, &[0]), &mut out),
        Err(CipError::ServiceNotSupported.into())
    );
    // Vol. 1 Ed. 3.37 §4-6, Vol. 3 Ed. 1.16 Table 5-4.7. Of these
    // targets, only DeviceNet instance 1 offers Set_Attribute_Single.
    for (class, instance) in [(1u16, 0u16), (2, 0), (3, 0), (3, 1), (5, 0)] {
        let expected = if instance == 0 {
            CipError::ServiceNotSupported
        } else {
            CipError::AttributeNotSupported
        };
        assert_eq!(
            dev.dispatch(Request::set_attribute(class, instance, 99, &[0]), &mut out),
            Err(expected.into())
        );
        assert_eq!(
            dev.dispatch(Request::get_attribute(class, instance, 99), &mut out),
            Err(CipError::AttributeNotSupported.into())
        );
        assert_eq!(
            dev.dispatch(
                Request::new(0x35, ObjectPath::attribute(class, instance, 99), &[]),
                &mut out,
            ),
            Err(CipError::ServiceNotSupported.into())
        );
    }

    // Bus-Off Counter (0x03/1/4): increments on bus_off, resets to 0 on 1-byte SET.
    dev.bus_off();
    assert_eq!(dev.dispatch(get_req(3, 1, 4), &mut out), Ok(1));
    assert_eq!(out[0], 1);
    assert_eq!(
        dev.dispatch(Request::set_attribute(3, 1, 4, &[]), &mut out),
        Err(CipError::NotEnoughData.into())
    );
    assert_eq!(
        dev.dispatch(Request::set_attribute(3, 1, 4, &[0x50]), &mut out),
        Ok(0)
    );
    assert_eq!(dev.dispatch(get_req(3, 1, 4), &mut out), Ok(1));
    assert_eq!(out[0], 0);
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
#[test]
fn active_assembly_conflict_only_applies_to_attribute_3() {
    struct IoApp {
        writes: u8,
    }
    impl ObjectDictionary for IoApp {
        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
            match (
                req.service,
                req.path.class,
                req.path.instance,
                req.path.attribute,
            ) {
                (GET, 4, 2, Some(3)) => {
                    out[..2].copy_from_slice(&[1, 2]);
                    Ok(2)
                }
                (SET, 4, 2, Some(3)) | (SET, 4, 7, Some(4)) => {
                    Err(CipError::AttributeNotSettable.into())
                }
                (SET, 4, 7, Some(3)) => {
                    self.writes += 1;
                    Ok(0)
                }
                (GET, 4, 7, Some(4)) => Ok(write_value(out, &2u16.to_le_bytes())?),
                (GET | SET, 4, 7, Some(_)) => Err(CipError::AttributeNotSupported.into()),
                _ => Err(CipError::PathDestinationUnknown.into()),
            }
        }
    }

    let mut dev = Device::<IoApp, NoStorage, 64, 16>::new(
        test_config(DeviceMode::Group2Only),
        IoApp { writes: 0 },
    );
    dev.configure_poll(IoMapping::new(
        AssemblyEndpoint::new(2, 2),
        AssemblyEndpoint::new(7, 2),
    ))
    .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    assert_eq!(dev.state(), NetworkState::Online);

    dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 3, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x42c, &[1, 0x10, 5, 2, 9, 100, 0]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);

    assert_eq!(
        dev.dispatch(Request::set_attribute(4, 7, 3, &[0, 0]), &mut []),
        Err(CipError::ObjectStateConflict.into())
    );
    assert_eq!(
        dev.dispatch(Request::set_attribute(4, 7, 4, &[2, 0]), &mut []),
        Err(CipError::AttributeNotSettable.into())
    );
    assert_eq!(
        dev.dispatch(Request::set_attribute(4, 7, 99, &[0]), &mut []),
        Err(CipError::AttributeNotSupported.into())
    );
    assert_eq!(
        dev.dispatch(Request::set_attribute(4, 2, 3, &[0, 0]), &mut []),
        Err(CipError::AttributeNotSettable.into())
    );
}

#[cfg(feature = "group2-only")]
#[derive(Default)]
struct MapStore {
    mac: Option<u8>,
    baud: Option<u8>,
    boi: Option<u8>,
    clears: u32,
}

#[cfg(feature = "group2-only")]
impl NonvolatileStore for MapStore {
    fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        let val = match (key.class, key.instance, key.attribute) {
            (3, 1, Some(1)) => self.mac,
            (3, 1, Some(2)) => self.baud,
            (3, 1, Some(3)) => self.boi,
            _ => None,
        };
        Ok(val.map(|v| {
            out[0] = v;
            1
        }))
    }
    fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
        match (key.class, key.instance, key.attribute) {
            (3, 1, Some(1)) => self.mac = Some(data[0]),
            (3, 1, Some(2)) => self.baud = Some(data[0]),
            (3, 1, Some(3)) => self.boi = Some(data[0]),
            _ => return Err(CipError::AttributeNotSupported),
        }
        Ok(())
    }
    fn clear_all(&mut self) -> Result<(), CipError> {
        self.mac = None;
        self.baud = None;
        self.boi = None;
        self.clears += 1;
        Ok(())
    }
}

#[cfg(feature = "group2-only")]
#[test]
fn switch_config_pgm_mode_tx_confirm_and_hw_oob_fault() {
    // 1. Rotary switch >= 64 (MAC) or >= 3 (Baud) enters Software (PGM) mode cleanly
    //    instead of CommunicationFault (Vol. 3 Ed. 1.16 §5-4.2.1/.2).
    let mut pgm_mac_dev: Device<_> = Device::new(
        DeviceConfig::new(MacId::new(63).unwrap(), test_identity())
            .with_mode(DeviceMode::Group2Only)
            .with_switches(SwitchConfig::from_rotary_switches(64, 0)),
        StaticDictionary::new(),
    );
    assert_eq!(pgm_mac_dev.state(), NetworkState::Checking);
    assert_eq!(pgm_mac_dev.mac().get(), 63);
    assert!(pgm_mac_dev.pending_tx().is_some());
    let mut out = [0u8; 4];
    assert_eq!(pgm_mac_dev.dispatch(get_req(3, 1, 8), &mut out), Ok(1));
    assert_eq!(out[0], 64);

    let mut pgm_baud_dev: Device<_> = Device::new(
        DeviceConfig::new(MacId::new(2).unwrap(), test_identity())
            .with_baud_rate(BaudRate::Baud250k)
            .with_mode(DeviceMode::Group2Only)
            .with_switches(SwitchConfig::from_rotary_switches(2, 3)),
        StaticDictionary::new(),
    );
    assert_eq!(pgm_baud_dev.state(), NetworkState::Checking);
    assert_eq!(pgm_baud_dev.baud_rate(), BaudRate::Baud250k);
    assert!(pgm_baud_dev.pending_tx().is_some());
    assert_eq!(pgm_baud_dev.dispatch(get_req(3, 1, 9), &mut out), Ok(1));
    assert_eq!(out[0], 3);

    // 2. Software (PGM) mode: Attrs 8/9 report raw PGM switch values, SET MAC waits for TX confirm,
    //    SET Baud updates pending_baud_rate and GET 0x03/1/2 immediately, applies to baud_rate on Reset.
    let cfg = DeviceConfig::new(MacId::new(63).unwrap(), test_identity())
        .with_mode(DeviceMode::Group2Only)
        .with_switches(SwitchConfig::software(99, 3));
    let mut dev: Device<_, MapStore, 64, 16> = Device::new(cfg, StaticDictionary::new());
    dev.bind_storage(MapStore::default()).unwrap();

    assert_eq!(dev.dispatch(get_req(3, 1, 8), &mut out), Ok(1));
    assert_eq!(out[0], 99);
    assert_eq!(dev.dispatch(get_req(3, 1, 9), &mut out), Ok(1));
    assert_eq!(out[0], 3);

    // Bring online on default PGM MAC 63 and allocate Group 2 Explicit from MAC 1.
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    assert_eq!(dev.state(), NetworkState::Online);
    dev.on_frame(&CanFrame::from_raw(0x400 | (63 << 3) | 6, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);

    // Invalid MAC > 63 rejected with 0x09.
    dev.on_frame(&CanFrame::from_raw(0x400 | (63 << 3) | 4, &[1, 0x10, 3, 1, 1, 64]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x94, 0x09, 0xff]);
    dev.tx_result(TxOutcome::Sent);

    // Valid PGM SET 0x03/1/1 = 12 sends 0x90 on old MAC 63 BEFORE adopting MAC 12 and DupMAC Checking.
    dev.on_frame(&CanFrame::from_raw(0x400 | (63 << 3) | 4, &[1, 0x10, 3, 1, 1, 12]).unwrap())
        .unwrap();
    let reply = dev.pending_frame().unwrap();
    assert_eq!(reply.id().raw(), 0x400 | (63 << 3) | 3);
    assert_eq!(reply.data(), &[1, 0x90]);
    assert_eq!(dev.mac().get(), 63);
    assert_eq!(dev.state(), NetworkState::Online);
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(dev.mac().get(), 12);
    assert_eq!(dev.state(), NetworkState::Checking);
    assert_eq!(dev.pending_frame().unwrap().id().raw(), 0x407 | (12 << 3));

    // Bring online at MAC 12, allocate, set Baud=500k (2), verify immediate GET and deferred bus baud.
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(3_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(4_000);
    assert_eq!(dev.state(), NetworkState::Online);
    dev.on_frame(&CanFrame::from_raw(0x400 | (12 << 3) | 6, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x400 | (12 << 3) | 4, &[1, 0x10, 3, 1, 2, 2]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x90]);
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(dev.baud_rate(), BaudRate::Baud125k);
    assert_eq!(dev.pending_baud_rate(), BaudRate::Baud500k);
    assert_eq!(dev.dispatch(get_req(3, 1, 2), &mut out), Ok(1));
    assert_eq!(out[0], 2);

    // Reset Type 0 applies pending baud rate and retains NV MAC 12.
    dev.reset_with(ResetKind::PowerCycle).unwrap();
    assert_eq!(dev.baud_rate(), BaudRate::Baud500k);
    assert_eq!(dev.mac().get(), 12);

    // Reset Type 1 clears NV and restores default MAC 63 and default baud 125k.
    dev.execute_wire_reset(ResetKind::RestoreDefaults);
    assert_eq!(dev.mac().get(), 63);
    assert_eq!(dev.baud_rate(), BaudRate::Baud125k);
    assert_eq!(dev.storage().unwrap().clears, 1);

    // Even when a PGM-baud device boots with a non-125k fallback baud (e.g. 500k),
    // Reset Type 1 must still restore 125k per Vol. 3 §5-4.2.2.
    let cfg_500k = DeviceConfig::group2_only(MacId::new(2).unwrap(), test_identity())
        .with_baud_rate(BaudRate::Baud500k)
        .with_switches(SwitchConfig::new(
            MacSwitchMode::Hardware(MacId::new(2).unwrap()),
            BaudSwitchMode::Software { switch_value: 3 },
        ));
    let mut dev_500k: Device<_, NoStorage, 64, 16> = Device::new(cfg_500k, StaticDictionary::new());
    assert_eq!(dev_500k.baud_rate(), BaudRate::Baud500k);
    dev_500k.execute_wire_reset(ResetKind::RestoreDefaults);
    assert_eq!(dev_500k.baud_rate(), BaudRate::Baud125k);
    assert_eq!(dev_500k.pending_baud_rate(), BaudRate::Baud125k);
}

#[test]
fn runtime_hardware_switch_change_latches_attrs_6_to_9_and_clears_minor_recoverable_on_dial_back() {
    // Vol. 3 Ed. 1.16 §5-4.2.1/.2, Vol. 1 Ed. 3.37 §5A-2.3.1.5.
    let mut dev: Device<_> = Device::new(
        test_config(DeviceMode::Local).with_switches(SwitchConfig::hardware(
            MacId::new(5).unwrap(),
            BaudRate::Baud250k,
        )),
        StaticDictionary::new(),
    );
    let mut out = [0u8; 4];
    assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
    assert_eq!(out[0], 0);
    assert_eq!(dev.core.identity_status_word().bits() & 0x0100, 0);
    assert_eq!(dev.core.identity_status_word().bits() & 0xF00A, 0);

    dev.update_hardware_switches(11, 2);
    assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
    assert_eq!(out[0], 1);
    assert_eq!(dev.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
    assert_eq!(out[0], 1);
    assert_eq!(dev.dispatch(get_req(3, 1, 8), &mut out), Ok(1));
    assert_eq!(out[0], 11);
    assert_eq!(dev.dispatch(get_req(3, 1, 9), &mut out), Ok(1));
    assert_eq!(out[0], 2);
    let status = dev.core.identity_status_word().bits();
    assert_eq!(status & 0x0100, 0x0100);
    assert_eq!(status & 0x0200, 0);
    assert_eq!(status & 0xF00A, 0);
    let ind = dev.indicator_status();
    assert!(ind.has_mac_switch_mismatch());
    assert!(ind.has_baud_switch_mismatch());
    assert!(ind.has_minor_recoverable_fault());

    // Dialing back to active boot values clears Bit 8 and live mismatches immediately,
    // while Attr 6 and Attr 7 stay latched until Reset.
    dev.update_hardware_switches(5, 1);
    assert_eq!(dev.core.identity_status_word().bits() & 0x0100, 0);
    let ind = dev.indicator_status();
    assert!(!ind.has_mac_switch_mismatch());
    assert!(!ind.has_baud_switch_mismatch());
    assert!(!ind.has_minor_recoverable_fault());
    assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
    assert_eq!(out[0], 1);
    assert_eq!(dev.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
    assert_eq!(out[0], 1);

    // Move again and verify Reset applies the new HW values and clears Attr 6/7.
    dev.update_hardware_switches(11, 2);
    assert_eq!(dev.core.identity_status_word().bits() & 0x0100, 0x0100);
    dev.reset();
    assert_eq!(dev.mac().get(), 11);
    assert_eq!(dev.baud_rate(), BaudRate::Baud500k);
    assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
    assert_eq!(out[0], 0);
    assert_eq!(dev.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
    assert_eq!(out[0], 0);
    assert_eq!(dev.core.identity_status_word().bits() & 0x0100, 0);
    assert!(!dev.indicator_status().has_minor_recoverable_fault());
}

#[cfg(feature = "group2-only")]
#[derive(Default)]
struct CountingStore {
    mac: Option<u8>,
    baud: Option<u8>,
    boi: Option<u8>,
    mac_saves: usize,
    baud_saves: usize,
    clears: usize,
}

#[cfg(feature = "group2-only")]
impl NonvolatileStore for CountingStore {
    fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        let v = match key {
            DEVICENET_MAC => self.mac,
            DEVICENET_BAUD => self.baud,
            BUS_OFF_INTERRUPT => self.boi,
            _ => None,
        };
        Ok(v.map(|b| {
            out[0] = b;
            1
        }))
    }
    fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
        match key {
            DEVICENET_MAC => {
                self.mac = Some(data[0]);
                self.mac_saves += 1;
            }
            DEVICENET_BAUD => {
                self.baud = Some(data[0]);
                self.baud_saves += 1;
            }
            BUS_OFF_INTERRUPT => self.boi = Some(data[0]),
            _ => {}
        }
        Ok(())
    }
    fn clear_all(&mut self) -> Result<(), CipError> {
        self.mac = None;
        self.baud = None;
        self.boi = None;
        self.clears += 1;
        Ok(())
    }
}

#[cfg(feature = "group2-only")]
fn verify_ct71_reboot_and_hw_resync(store: &mut CountingStore, hw_cfg: DeviceConfig) {
    let mut out = [0u8; 4];
    assert_eq!(store.mac_saves, 2, "boot HW MAC and out-of-box MAC");
    assert_eq!(store.baud_saves, 3, "boot HW baud, SET and out-of-box baud");
    assert_eq!((store.mac, store.baud), (Some(63), Some(0)));
    store.mac = Some(42);
    store.baud = Some(2);
    let saves_before = (store.mac_saves, store.baud_saves);
    {
        let mut dev2: Device<_, &mut CountingStore, 64, 16> =
            Device::new(hw_cfg, StaticDictionary::new());
        dev2.bind_storage(&mut *store).unwrap();
    }
    assert_eq!(
        (store.mac_saves, store.baud_saves),
        saves_before,
        "unchanged HW MAC/Baud must skip redundant EEPROM writes"
    );

    let pgm_cfg = DeviceConfig::group2_only(MacId::new(63).unwrap(), test_identity())
        .with_switches(SwitchConfig::from_rotary_switches(99, 3));
    {
        let mut dev3: Device<_, &mut CountingStore, 64, 16> =
            Device::new(pgm_cfg, StaticDictionary::new());
        dev3.bind_storage(&mut *store).unwrap();
        assert_eq!(dev3.mac().get(), 42);
        assert_eq!(dev3.baud_rate(), BaudRate::Baud500k);
        assert_eq!(dev3.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
        assert_eq!(out[0], 0);
        assert_eq!(dev3.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
        assert_eq!(out[0], 0);
        dev3.update_hardware_switches(20, 1);
        assert!(dev3.indicator_status().has_mac_switch_mismatch());
        assert!(dev3.indicator_status().has_baud_switch_mismatch());
        dev3.reset_with(ResetKind::RestoreDefaults).unwrap();
        assert_eq!(dev3.mac().get(), 20);
        assert_eq!(dev3.baud_rate(), BaudRate::Baud250k);
    }
    assert_eq!(store.mac, Some(20));
    assert_eq!(store.baud, Some(1));
}

#[cfg(feature = "group2-only")]
#[test]
fn runtime_baud_pgm_noop_nv_sync_and_ct71_hw_to_pgm_handoff() {
    // Vol. 3 Ed. 1.16 §5-4.2.1/.2 & DNetCT 7.1.
    let mut store = CountingStore {
        mac: Some(5),
        baud: Some(0),
        boi: Some(1),
        ..Default::default()
    };
    let hw_cfg = DeviceConfig::group2_only(MacId::new(63).unwrap(), test_identity()).with_switches(
        SwitchConfig::hardware(MacId::new(42).unwrap(), BaudRate::Baud500k),
    );
    let mut out = [0u8; 4];
    {
        let mut dev: Device<_, &mut CountingStore, 64, 16> =
            Device::new(hw_cfg, StaticDictionary::new());
        dev.bind_storage(&mut store).unwrap();
        assert_eq!(dev.mac().get(), 42);
        assert_eq!(dev.baud_rate(), BaudRate::Baud500k);
        assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
        assert_eq!(out[0], 0);
        assert_eq!(dev.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
        assert_eq!(out[0], 0);
        assert_eq!(dev.dispatch(get_req(3, 1, 8), &mut out), Ok(1));
        assert_eq!(out[0], 42);
        assert_eq!(dev.dispatch(get_req(3, 1, 9), &mut out), Ok(1));
        assert_eq!(out[0], 2);

        dev.tx_result(TxOutcome::Sent);
        dev.on_time(1_000);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(2_000);
        assert_eq!(dev.state(), NetworkState::Online);

        for pgm_baud in 3u8..=9 {
            dev.update_hardware_switches(42, pgm_baud);
            assert_eq!(dev.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
            assert_eq!(
                out[0], 1,
                "switching 2 -> PGM baud {pgm_baud} must latch Attr 7"
            );
            assert_eq!(dev.dispatch(get_req(3, 1, 9), &mut out), Ok(1));
            assert_eq!(out[0], pgm_baud);
            assert_eq!(dev.core.identity_status_word().bits() & 0x0100, 0);
            let ind = dev.indicator_status();
            assert!(!ind.has_baud_switch_mismatch());
            assert!(!ind.has_minor_recoverable_fault());
        }
        let set_baud_req = Request::set_attribute(3, 1, 2, &[1]);
        assert_eq!(
            dev.dispatch(set_baud_req, &mut out),
            Err(CipError::AttributeNotSettable.into())
        );
        dev.bus_off();
        assert_eq!(dev.state(), NetworkState::Checking);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(3_000);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(4_000);
        assert_eq!(dev.state(), NetworkState::Online);

        dev.update_hardware_switches(42, 1);
        assert!(dev.indicator_status().has_baud_switch_mismatch());
        assert_eq!(dev.core.identity_status_word().bits() & 0x0100, 0x0100);
        dev.update_hardware_switches(42, 3);
        assert!(!dev.indicator_status().has_baud_switch_mismatch());
        assert_eq!(dev.core.identity_status_word().bits() & 0x0100, 0);

        dev.update_hardware_switches(99, 3);
        assert!(!dev.indicator_status().has_mac_switch_mismatch());
        assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
        assert_eq!(out[0], 1);
        dev.reset_with(ResetKind::PowerCycle).unwrap();
        assert_eq!(dev.state(), NetworkState::Checking);
        assert_eq!(dev.mac().get(), 42);
        assert_eq!(dev.baud_rate(), BaudRate::Baud500k);
        assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
        assert_eq!(out[0], 0);
        assert_eq!(dev.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
        assert_eq!(out[0], 0);
        assert_eq!(dev.dispatch(set_baud_req, &mut out), Ok(0));
        assert_eq!(dev.pending_baud_rate(), BaudRate::Baud250k);

        dev.reset_with(ResetKind::RestoreDefaults).unwrap();
        assert_eq!(dev.mac().get(), 63);
        assert_eq!(dev.baud_rate(), BaudRate::Baud125k);
    }

    verify_ct71_reboot_and_hw_resync(&mut store, hw_cfg);
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
struct FaultyPollApp {
    app_status: IdentityStatus,
    input: [u8; 2],
    output: [u8; 2],
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
impl ObjectDictionary for FaultyPollApp {
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        match (
            req.service,
            req.path.class,
            req.path.instance,
            req.path.attribute,
        ) {
            (GET, class_id::ASSEMBLY, 1, Some(attr::assembly::DATA)) => {
                out[..2].copy_from_slice(&self.input);
                Ok(2)
            }
            (SET, class_id::ASSEMBLY, 2, Some(attr::assembly::DATA)) if req.data.len() == 2 => {
                self.output.copy_from_slice(req.data);
                Ok(0)
            }
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
    fn identity_status(&self) -> IdentityStatus {
        self.app_status
    }
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
impl IoAssemblyMap for FaultyPollApp {
    fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        Ok(IoMapping::new(
            pair.produced.and_then(|id| AssemblyEndpoint::new(id, 2)),
            pair.consumed.and_then(|id| AssemblyEndpoint::new(id, 2)),
        ))
    }
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
fn bring_poll_device_online(dev: &mut Device<FaultyPollApp, NoStorage, 64, 16>, t: &mut u64) {
    dev.tx_result(TxOutcome::Sent);
    *t += 1_000;
    dev.on_time(*t);
    dev.tx_result(TxOutcome::Sent);
    *t += 1_000;
    dev.on_time(*t);
    assert_eq!(dev.state(), NetworkState::Online);
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
fn alloc_em_and_poll(
    dev: &mut Device<FaultyPollApp, NoStorage, 64, 16>,
    em_wta: u8,
    poll_epr_ms: u16,
) {
    dev.on_frame(&CanFrame::from_raw(0x400 | (5 << 3) | 6, &[1, 0x4b, 3, 1, 3, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x400 | (5 << 3) | 4, &[1, 0x10, 5, 1, 12, em_wta]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    let epr = poll_epr_ms.to_le_bytes();
    dev.on_frame(
        &CanFrame::from_raw(0x400 | (5 << 3) | 4, &[1, 0x10, 5, 2, 9, epr[0], epr[1]]).unwrap(),
    )
    .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x400 | (5 << 3) | 5, &[0x12, 0x34]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
#[test]
fn indicator_status_matches_ct72_tests_1_to_6_and_fault_isolation() {
    // Vol. 3 Ed. 1.16 Ch. 9 & DNetCT.exe 7.2 Tests 1-6 + MS/NS fault isolation.
    let mut dev: Device<FaultyPollApp, NoStorage, 64, 16> = Device::new(
        DeviceConfig::group2_only(MacId::new(5).unwrap(), test_identity()),
        FaultyPollApp {
            app_status: IdentityStatus::EMPTY,
            input: [1, 2],
            output: [0, 0],
        },
    );
    dev.select_poll(IoAssemblyPair::new(Some(1), Some(2)))
        .unwrap();

    let mut t = 0u64;
    let st = dev.indicator_status();
    assert_eq!(st.net_state, NetworkState::Checking);
    assert!(!st.has_established_conn && !st.has_io_timed_out);
    bring_poll_device_online(&mut dev, &mut t);
    let st = dev.indicator_status();
    assert_eq!(st.net_state, NetworkState::Online);
    assert!(!st.has_established_conn && !st.has_io_timed_out);

    alloc_em_and_poll(&mut dev, connection::WTA_DEFERRED_DELETE, 500);
    let st = dev.indicator_status();
    assert!(st.has_established_conn && !st.has_io_timed_out);

    t += 2_000;
    dev.on_time(t);
    dev.dictionary_mut().app_status = IdentityStatus::MAJOR_RECOVERABLE_FAULT;
    let st = dev.indicator_status();
    assert!(st.has_io_timed_out, "Poll TimedOut must be reported");
    assert!(st.has_major_recoverable_fault());
    assert!(!st.has_unrecoverable_fault());
    dev.dictionary_mut().app_status = IdentityStatus::EMPTY;

    t += 8_000;
    dev.on_time(t);
    let st = dev.indicator_status();
    assert!(!st.has_io_timed_out);
    assert!(!st.has_established_conn);

    alloc_em_and_poll(&mut dev, connection::WTA_AUTO_DELETE, 500);
    t += 2_000;
    dev.on_time(t);
    assert!(dev.indicator_status().has_io_timed_out);
    dev.on_frame(&CanFrame::from_raw(0x400 | (5 << 3) | 6, &[1, 0x4c, 3, 1, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    let st = dev.indicator_status();
    assert!(!st.has_io_timed_out && !st.has_established_conn);

    alloc_em_and_poll(&mut dev, connection::WTA_AUTO_DELETE, 500);
    dev.on_frame(&CanFrame::from_raw(0x400 | (5 << 3) | 6, &[1, 0x4c, 3, 1, 2]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    let st = dev.indicator_status();
    assert!(st.has_established_conn && !st.has_io_timed_out);
    t += 10_000;
    dev.on_time(t);
    let st = dev.indicator_status();
    assert!(!st.has_established_conn && !st.has_io_timed_out);

    alloc_em_and_poll(&mut dev, connection::WTA_DEFERRED_DELETE, 3_000);
    t += 10_000;
    dev.on_time(t);
    let st = dev.indicator_status();
    assert!(
        st.has_established_conn && !st.has_io_timed_out,
        "Deferred EM + Established Poll must stay Solid Green"
    );
    dev.on_frame(&CanFrame::from_raw(0x400 | (5 << 3) | 6, &[1, 0x4c, 3, 1, 2]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    let st = dev.indicator_status();
    assert!(!st.has_established_conn && !st.has_io_timed_out);

    dev.bus_off();
    let st = dev.indicator_status();
    assert_eq!(st.net_state, NetworkState::CommunicationFault);
    assert!(!st.has_established_conn && !st.has_io_timed_out);
    assert!(st.module_faults.is_empty());
    dev.dictionary_mut().app_status = IdentityStatus::MAJOR_UNRECOVERABLE_FAULT;
    let st = dev.indicator_status();
    assert!(st.has_unrecoverable_fault());
    assert!(!st.has_major_recoverable_fault());
}

#[cfg(feature = "group2-only")]
#[test]
fn fragmented_gt7f_after_2byte_frag0_suppresses_frag1_ack_and_keeps_valid_high_payload() {
    struct FragApp {
        last_set: [u8; 4],
    }
    impl ObjectDictionary for FragApp {
        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
            match (
                req.service,
                req.path.class,
                req.path.instance,
                req.path.attribute,
            ) {
                (SET, 0x64, 1, Some(3)) if req.data.len() == 4 => {
                    self.last_set.copy_from_slice(req.data);
                    Ok(0)
                }
                (GET, 0x64, 1, Some(3)) => {
                    out[..4].copy_from_slice(&self.last_set);
                    Ok(4)
                }
                _ => Err(CipError::PathDestinationUnknown.into()),
            }
        }
    }

    let mut dev = Device::<FragApp, NoStorage, 64, 16>::new(
        test_config(DeviceMode::Group2Only),
        FragApp { last_set: [0; 4] },
    );
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    assert_eq!(dev.state(), NetworkState::Online);

    dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);

    dev.on_frame(&CanFrame::from_raw(0x42c, &[0x81, 0x00]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x81, 0xc0, 0]);
    dev.tx_result(TxOutcome::Sent);

    dev.on_frame(&CanFrame::from_raw(0x42c, &[0x81, 0x41, 0x80, 0x01, 0x01]).unwrap())
        .unwrap();
    assert!(dev.pending_tx().is_none());
    dev.on_frame(&CanFrame::from_raw(0x42c, &[0x81, 0x82, 0x01]).unwrap())
        .unwrap();
    assert!(dev.pending_tx().is_none());

    dev.on_frame(&CanFrame::from_raw(0x42c, &[0x81, 0x00, 0x10, 0x64, 1, 3, 0xa0, 0xa1]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x81, 0xc0, 0]);
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x42c, &[0x81, 0x81, 0xa2, 0xa3]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x81, 0xc1, 0]);
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x90]);
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(dev.dictionary().last_set, [0xa0, 0xa1, 0xa2, 0xa3]);
}

#[test]
fn write_object_list_dedups_and_sorts_visitor_classes() {
    struct DuplicateClassList;
    impl ObjectDictionary for DuplicateClassList {
        fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
            for cls in [0x30, 0x01, 0x04, 0x02, 0x30, 0x01] {
                visit(cls);
            }
        }
        fn dispatch(&mut self, _req: Request<'_>, _out: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::ObjectDoesNotExist.into())
        }
    }

    let mut dev: Device<_> = Device::new(test_config(DeviceMode::Local), DuplicateClassList);
    let mut out = [0u8; 32];
    let len = dev.dispatch(get_req(2, 1, 1), &mut out).unwrap();
    let count = usize::from(u16::from_le_bytes([out[0], out[1]]));
    assert_eq!(len, 2 + count * 2);
    let expected = [0x01u16, 0x02, 0x03, 0x04, 0x05, 0x30];
    assert_eq!(count, expected.len());
    for (idx, &cls) in expected.iter().enumerate() {
        assert_eq!(
            u16::from_le_bytes([out[2 + idx * 2], out[3 + idx * 2]]),
            cls
        );
    }
}

#[cfg(all(feature = "group2-only", feature = "poll", feature = "cos"))]
#[test]
fn set_poll_connection_path_rejected_when_instance2_owned_by_event_companion() {
    struct PathApp;
    impl ObjectDictionary for PathApp {
        fn supports_io_path_config(&self) -> bool {
            true
        }
        fn resolve_io_assembly_size(
            &self,
            instance: u16,
            _direction: IoDirection,
        ) -> Result<usize, CipError> {
            if matches!(instance, 2 | 7 | 8) {
                Ok(2)
            } else {
                Err(CipError::InvalidAttributeValue)
            }
        }
        fn dispatch(&mut self, _req: Request<'_>, _out: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::ObjectDoesNotExist.into())
        }
    }

    let mut dev =
        Device::<PathApp, NoStorage, 64, 16>::new(test_config(DeviceMode::Group2Only), PathApp);
    let initial_poll = IoMapping::new(AssemblyEndpoint::new(2, 2), AssemblyEndpoint::new(7, 2));
    dev.configure_poll(initial_poll).unwrap();
    dev.configure_predefined(PredefinedConnection::ChangeOfState, initial_poll)
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    assert_eq!(dev.state(), NetworkState::Online);

    dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 0x11, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);

    let epath_inst8 = [0x20, 0x04, 0x24, 0x08, 0x30, 0x03];
    for attr_id in [
        attr::connection::PRODUCED_CONN_PATH,
        attr::connection::CONSUMED_CONN_PATH,
    ] {
        let req = Request::set_attribute(
            class_id::CONNECTION,
            connection::INSTANCE_POLL,
            attr_id,
            &epath_inst8,
        );
        assert_eq!(
            dev.dispatch(req, &mut []),
            Err(CipError::AttributeNotSettable.into())
        );
    }

    dev.on_frame(&CanFrame::from_raw(0x42c, &[1, 0x4c, 3, 1, 0x10]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x42c, &[1, 0x4b, 3, 1, 0x02, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    let mut out = [0u8; 8];
    assert_eq!(dev.dispatch(get_req(5, 2, 14), &mut out), Ok(6));
    assert_eq!(&out[..6], &[0x20, 0x04, 0x24, 0x02, 0x30, 0x03]);
    assert_eq!(dev.dispatch(get_req(5, 2, 16), &mut out), Ok(6));
    assert_eq!(&out[..6], &[0x20, 0x04, 0x24, 0x07, 0x30, 0x03]);
}

#[test]
fn reset_with_restore_defaults_clears_nv_and_boi_and_propagates_error() {
    struct ToggleStore {
        boi: Option<u8>,
        clears: u32,
        fail_clear: bool,
    }
    impl NonvolatileStore for ToggleStore {
        fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
            if key == BUS_OFF_INTERRUPT {
                return Ok(self.boi.map(|v| {
                    out[0] = v;
                    1
                }));
            }
            Ok(None)
        }
        fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
            if key == BUS_OFF_INTERRUPT {
                self.boi = Some(data[0]);
            }
            Ok(())
        }
        fn clear_all(&mut self) -> Result<(), CipError> {
            if self.fail_clear {
                return Err(CipError::StoreOperationFailure);
            }
            self.boi = None;
            self.clears += 1;
            Ok(())
        }
    }

    let mut dev: Device<_, ToggleStore> =
        Device::new(test_config(DeviceMode::Local), StaticDictionary::new());
    dev.bind_storage(ToggleStore {
        boi: Some(1),
        clears: 0,
        fail_clear: true,
    })
    .unwrap();

    let mut out = [0u8; 4];
    assert_eq!(dev.dispatch(get_req(3, 1, 3), &mut out), Ok(1));
    assert_eq!(out[0], 1);

    assert_eq!(
        dev.reset_with(ResetKind::RestoreDefaults),
        Err(CipError::StoreOperationFailure)
    );
    assert_eq!(dev.dispatch(get_req(3, 1, 3), &mut out), Ok(1));
    assert_eq!(out[0], 1);

    dev.storage_mut().unwrap().fail_clear = false;
    assert_eq!(dev.reset_with(ResetKind::RestoreDefaults), Ok(()));
    assert_eq!(dev.storage().unwrap().clears, 1);
    assert_eq!(dev.dispatch(get_req(3, 1, 3), &mut out), Ok(1));
    assert_eq!(out[0], 0);
}

// --- Wave 2A Regression Tests (#11 #15 & #14) ---

#[cfg(feature = "group2-only")]
#[test]
fn bind_storage_is_atomic_on_save_failure_and_rejects_after_boi_access() {
    struct FailBaudSaveStore;
    impl NonvolatileStore for FailBaudSaveStore {
        fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
            match key {
                DEVICENET_MAC => {
                    out[0] = 10;
                    Ok(Some(1))
                }
                BUS_OFF_INTERRUPT => {
                    out[0] = 1;
                    Ok(Some(1))
                }
                _ => Ok(None),
            }
        }
        fn save(&mut self, key: ObjectPath, _data: &[u8]) -> Result<(), CipError> {
            if key == DEVICENET_BAUD {
                return Err(CipError::StoreOperationFailure);
            }
            Ok(())
        }
    }

    // Software MAC (would load MAC 10 from NV) + Hardware Baud (must save baud -> fails):
    // bind_storage MUST leave mac, switches, restart_on_bus_off, and store untouched!
    let cfg = DeviceConfig::group2_only(MacId::new(5).unwrap(), test_identity()).with_switches(
        SwitchConfig::new(
            MacSwitchMode::Software { switch_value: 99 },
            BaudSwitchMode::Hardware(BaudRate::Baud500k),
        ),
    );
    let mut dev: Device<_, FailBaudSaveStore> = Device::new(cfg, StaticDictionary::new());
    dev.update_hardware_switches(88, 2);
    assert_eq!(
        dev.bind_storage(FailBaudSaveStore),
        Err(CipError::StoreOperationFailure)
    );
    assert!(!dev.has_storage());
    assert_eq!(
        dev.mac().get(),
        5,
        "MAC must not mutate on failed bind_storage"
    );
    assert!(
        !dev.restart_on_bus_off(),
        "BOI must not mutate on failed bind_storage"
    );
    let mut out = [0u8; 4];
    assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
    assert_eq!(
        out[0], 1,
        "switch changed latch must stay intact on failed bind_storage"
    );

    // Accessing BOI before bind_storage rejects later bind_storage with ObjectStateConflict.
    let mut dev2: Device<_, MapStore> =
        Device::new(test_config(DeviceMode::Local), StaticDictionary::new());
    assert!(!dev2.boi_accessed());
    assert_eq!(dev2.dispatch(get_req(3, 1, 3), &mut out), Ok(1));
    assert!(dev2.boi_accessed());
    assert_eq!(
        dev2.bind_storage(MapStore::default()),
        Err(CipError::ObjectStateConflict)
    );
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
fn configuring_poll_with_path_overrides() -> (Device<impl ObjectDictionary>, IoMapping) {
    struct DynamicPathApp;
    impl ObjectDictionary for DynamicPathApp {
        fn supports_io_path_config(&self) -> bool {
            true
        }
        fn resolve_io_assembly_size(
            &self,
            instance: u16,
            direction: IoDirection,
        ) -> Result<usize, CipError> {
            match (direction, instance) {
                (IoDirection::Produced, 6) | (IoDirection::Consumed, 8) => Ok(4),
                (IoDirection::Produced, 101) => Ok(12),
                (IoDirection::Consumed, 106) => Ok(8),
                (IoDirection::Produced, 0x0105) => Ok(6),
                (IoDirection::Produced, 200) => Ok(32), // exceeds IO_CAP=16
                (IoDirection::Produced, 201) => Ok(0),  // invalid fixed Assembly
                _ => Err(CipError::InvalidAttributeValue),
            }
        }
        fn dispatch(&mut self, _req: Request<'_>, _out: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::ObjectDoesNotExist.into())
        }
    }

    let mut dev = Device::<DynamicPathApp, NoStorage, 64, 16>::new(
        test_config(DeviceMode::Group2Only),
        DynamicPathApp,
    );
    let factory_poll = IoMapping::new(AssemblyEndpoint::new(6, 4), AssemblyEndpoint::new(8, 4));
    dev.configure_poll(factory_poll).unwrap();
    assert_eq!(dev.poll_mapping(), Some(factory_poll));

    // Boot-time NV override to REAL Poll (101/106) before allocation.
    let real_poll = IoMapping::new(
        AssemblyEndpoint::new(101, 12),
        AssemblyEndpoint::new(106, 8),
    );
    dev.configure_poll(real_poll).unwrap();
    assert_eq!(dev.poll_mapping(), Some(real_poll));

    // PowerCycle (Type 0) keeps current poll_mapping (101/106).
    dev.reset_with(ResetKind::PowerCycle).unwrap();
    assert_eq!(dev.poll_mapping(), Some(real_poll));

    // Bring online and allocate Explicit + Poll (Configuring).
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 3, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);

    (dev, factory_poll)
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
#[test]
fn poll_paths_accept_assembly_connection_points_and_return_packed_paths() {
    // Vol. 1 Ed. 3.37 §§3-4.5.13..16, 5A-5.3 and C-1.4.2. Both a Connection
    // Point and an explicit instance/Data path select the same endpoint.
    let (mut dev, _) = configuring_poll_with_path_overrides();
    for (attr_id, point, canonical) in [
        (
            14,
            &[0x20, 4, 0x2d, 5, 1][..],
            &[0x20, 4, 0x25, 5, 1, 0x30, 3][..],
        ),
        (16, &[0x20, 4, 0x2c, 8], &[0x20, 4, 0x24, 8, 0x30, 3]),
    ] {
        let mut out = [0; 8];
        for path in [point, canonical] {
            assert_eq!(
                dev.dispatch(Request::set_attribute(5, 2, attr_id, path), &mut []),
                Ok(0)
            );
            assert_eq!(dev.dispatch(get_req(5, 2, attr_id - 1), &mut out), Ok(2));
            assert_eq!(
                usize::from(u16::from_le_bytes([out[0], out[1]])),
                canonical.len()
            );
            let len = dev.dispatch(get_req(5, 2, attr_id), &mut out).unwrap();
            assert_eq!(&out[..len], canonical);
        }
    }
    let expected = IoMapping::new(
        AssemblyEndpoint::new(0x0105, 6),
        AssemblyEndpoint::new(8, 4),
    );
    assert_eq!(dev.poll_mapping(), Some(expected));
    for invalid in [
        &[0x20, 4, 0x2c, 0][..],
        &[0x20, 4, 0x2c, 8, 0x30, 3],
        &[0x20, 4, 0x2d, 1, 8, 0],
    ] {
        assert_eq!(
            dev.dispatch(Request::set_attribute(5, 2, 16, invalid), &mut []),
            Err(CipError::InvalidAttributeValue.into())
        );
        assert_eq!(dev.poll_mapping(), Some(expected));
    }
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
#[test]
fn poll_path_config_matrix_and_restore_defaults_recovers_factory_poll_mapping() {
    let (mut dev, factory_poll) = configuring_poll_with_path_overrides();

    // Vol. 1 §§3-4.5.14/16 require packed paths on both attributes.
    let before = dev.poll_mapping();
    for (attr, padded) in [
        (14, &[0x20, 4, 0x25, 0, 5, 1][..]),
        (14, &[0x20, 4, 0x2d, 0, 5, 1]),
        (16, &[0x20, 4, 0x25, 0, 8, 0, 0x30, 3]),
    ] {
        assert_eq!(
            dev.dispatch(Request::set_attribute(5, 2, attr, padded), &mut []),
            Err(CipError::InvalidAttributeValue.into())
        );
        assert_eq!(dev.poll_mapping(), before);
    }
    let epath_16bit = [0x20, 0x04, 0x25, 0x05, 0x01];
    assert_eq!(
        dev.dispatch(Request::set_attribute(5, 2, 14, &epath_16bit), &mut []),
        Ok(0)
    );
    assert_eq!(
        dev.poll_mapping().unwrap().produced,
        AssemblyEndpoint::new(0x0105, 6)
    );

    // Error matrix: empty, wrong class, instance 0, wrong attr, trailing bytes, size > IO_CAP.
    for (epath, expected) in [
        (&[][..], CipError::NotEnoughData),
        (&[0x20, 0x01, 0x24, 0x06], CipError::InvalidAttributeValue),
        (&[0x20, 0x04, 0x24, 0x00], CipError::InvalidAttributeValue),
        (
            &[0x20, 0x04, 0x24, 0x06, 0x30, 0x04],
            CipError::InvalidAttributeValue,
        ),
        (
            &[0x20, 0x04, 0x24, 0x06, 0x30, 0x03, 0xFF],
            CipError::TooMuchData,
        ),
        (&[0x20, 0x04, 0x24, 200], CipError::InvalidAttributeValue),
        (&[0x20, 0x04, 0x24, 201], CipError::InvalidAttributeValue),
    ] {
        assert_eq!(
            dev.dispatch(Request::set_attribute(5, 2, 14, epath), &mut []),
            Err(expected.into())
        );
        assert_eq!(
            dev.poll_mapping().unwrap().produced,
            AssemblyEndpoint::new(0x0105, 6)
        );
    }

    // Once Poll is Established (SET EPR), changing paths returns ObjectStateConflict.
    assert_eq!(
        dev.dispatch(Request::set_attribute(5, 2, 9, &[100, 0]), &mut [0; 2]),
        Ok(2)
    );
    assert_eq!(
        dev.dispatch(
            Request::set_attribute(5, 2, 14, &[0x20, 0x04, 0x24, 0x06, 0x30, 0x03]),
            &mut []
        ),
        Err(CipError::ObjectStateConflict.into())
    );

    // RestoreDefaults (Type 1) restores initial factory-default Poll mapping (6/8)!
    dev.reset_with(ResetKind::RestoreDefaults).unwrap();
    assert_eq!(dev.poll_mapping(), Some(factory_poll));
}

#[cfg(all(feature = "group2-only", feature = "cos"))]
#[test]
fn cos_ack_immediately_sends_pending_dirty_change_without_waiting_for_on_time() {
    // Vol. 1 §3-4.6.1, Vol. 3 §3-13: Regression test for Must-fix #1.
    struct CosApp(u8);
    impl ObjectDictionary for CosApp {
        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
            if req.service == GET && req.path == ObjectPath::attribute(4, 1, 3) {
                out[0] = self.0;
                return Ok(1);
            }
            Err(CipError::PathDestinationUnknown.into())
        }
    }

    let mut dev = Device::<CosApp, NoStorage, 64, 16>::new(
        test_config(DeviceMode::Group2Only).with_cos_sample_period_ms(0),
        CosApp(0x11),
    );
    dev.configure_predefined(
        PredefinedConnection::ChangeOfState,
        IoMapping::new(AssemblyEndpoint::new(1, 1), None),
    )
    .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);

    // Allocate Explicit + COS (0x11) and establish COS with EPR = 1000, PIT = 0.
    dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 0x11, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x42c, &[1, 0x10, 5, 4, 9, 0xe8, 0x03]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent); // Reply to SET EPR
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x11]); // Initial COS production
    dev.tx_result(TxOutcome::Sent); // Sent initial COS; now waiting on peer ACK!

    // Change data & mark dirty while awaiting ACK.
    dev.dictionary_mut().0 = 0x22;
    dev.notify_cos_dirty();
    assert!(dev.pending_tx().is_none(), "blocked waiting for peer ACK");

    // Peer sends COS ACK (Group 2 Msg 2 for MAC 5 = 0x42A) -> must immediately queue 0x22!
    dev.on_frame(&CanFrame::from_raw(0x42a, &[]).unwrap())
        .unwrap();
    assert_eq!(
        dev.pending_frame().map(CanFrame::data),
        Some(&[0x22][..]),
        "COS ACK must immediately trigger synchronize_io for pending change"
    );
}

#[cfg(all(feature = "group2-only", feature = "cos", feature = "cyclic"))]
#[test]
fn select_ack_picks_cyclic_on_cyclic_only_application_when_cos_feature_is_also_enabled() {
    // Regression test for Must-fix #4.
    struct CyclicOnlyApp;
    impl ObjectDictionary for CyclicOnlyApp {
        fn dispatch(&mut self, _req: Request<'_>, _out: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::ObjectDoesNotExist.into())
        }
    }
    impl IoAssemblyMap for CyclicOnlyApp {
        fn poll_mapping(&self, _pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
            Err(CipError::ServiceNotSupported)
        }
        fn predefined_mapping(
            &self,
            kind: PredefinedConnection,
            pair: IoAssemblyPair,
        ) -> Result<IoMapping, CipError> {
            if kind != PredefinedConnection::Cyclic {
                return Err(CipError::ServiceNotSupported);
            }
            Ok(IoMapping::new(
                pair.produced.and_then(|id| AssemblyEndpoint::new(id, 2)),
                pair.consumed.and_then(|id| AssemblyEndpoint::new(id, 2)),
            ))
        }
    }

    let mut dev = Device::<CyclicOnlyApp, NoStorage, 64, 16>::new(
        test_config(DeviceMode::Group2Only),
        CyclicOnlyApp,
    );
    dev.select_predefined(
        PredefinedConnection::Cyclic,
        IoAssemblyPair::new(Some(10), None),
    )
    .unwrap();
    assert_eq!(
        dev.select_ack(IoAssemblyPair::new(Some(11), Some(12))),
        Ok(())
    );
    // Clearing ACK mapping via IoAssemblyPair::EMPTY also works.
    assert_eq!(dev.select_ack(IoAssemblyPair::EMPTY), Ok(()));
}

#[cfg(feature = "group2-only")]
#[test]
fn explicit_overflow_response_emits_reply_data_too_large_instead_of_dropping() {
    // Regression test for Must-fix #3: misreporting `Ok(len >= EXP_CAP)` must emit 0x94/0x11/0xFF.
    struct BogusLengthApp;
    impl ObjectDictionary for BogusLengthApp {
        fn dispatch(&mut self, _req: Request<'_>, _out: &mut [u8]) -> Result<usize, ExplicitError> {
            Ok(128)
        }
    }

    let mut dev = Device::<BogusLengthApp, NoStorage, 16, 16>::new(
        test_config(DeviceMode::Group2Only),
        BogusLengthApp,
    );
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);

    dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);

    dev.on_frame(&CanFrame::from_raw(0x42c, &[1, 0x0e, 0x64, 1, 1]).unwrap())
        .unwrap();
    assert_eq!(
        dev.pending_frame().unwrap().data(),
        &[1, service::ERROR_RESPONSE, 0x11, 0xFF]
    );
}

#[cfg(feature = "ucmm")]
#[test]
fn pending_reply_action_is_scoped_to_originating_port_and_cleared_on_port_close() {
    // Regression test for Should-fix #11: a deferred wire Reset/ChangeMac queued on one
    // explicit port must not fire when the other explicit port transmits a frame, and
    // closing the originating port before TX completes cancels the deferred action.
    let mut dev = Device::<StaticDictionary, NoStorage, 64, 16>::new(
        test_config(DeviceMode::Ucmm),
        StaticDictionary::new(),
    );
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);

    // Open UCMM dynamic explicit (Instance 6) and Predefined explicit (Instance 1).
    dev.on_frame(&CanFrame::from_raw(0x781, &[5, 0x4b, 0, 0x34]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x701, &[5, 0x4b, 3, 1, 1, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);

    // Send a fragmented Identity Reset Type 0 on UCMM (Instance 6):
    // frag 0 => ACK 0, frag 1 => queues ACK 1 followed by Reset reply [1, 0x85].
    dev.on_frame(&CanFrame::from_raw(0x701, &[0x85, 0x00, 0x05, 0x01]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x81, 0xc0, 0x00]);
    dev.tx_result(TxOutcome::Sent);

    dev.on_frame(&CanFrame::from_raw(0x701, &[0x85, 0x81, 0x01]).unwrap())
        .unwrap();
    // Completing ACK 1 must NOT trigger the deferred reset prematurely.
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x81, 0xc1, 0x00]);
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(dev.state(), NetworkState::Online);
    assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x85]);

    // Expiring the UCMM connection (4 * 2500 = 10_000 ms) while the Reset reply is still unsent
    // clears the UCMM-scoped pending action so draining the buffered frame does not reset.
    dev.on_time(12_001);
    assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x85]);
    dev.tx_result(TxOutcome::Sent);
    assert!(dev.pending_frame().is_none());
    assert_eq!(dev.state(), NetworkState::Online);

    // Reopen UCMM and verify a live fragmented Reset fires ONLY when [1, 0x85] completes,
    // not when ACK 1 completes.
    dev.on_frame(&CanFrame::from_raw(0x781, &[5, 0x4b, 0, 0x34]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x701, &[0x85, 0x00, 0x05, 0x01]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x701, &[0x85, 0x81, 0x01]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[0x81, 0xc1, 0x00]);
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(dev.state(), NetworkState::Online);
    assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x85]);
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(dev.state(), NetworkState::Checking);
}

#[test]
fn device_size_fits_within_4096_bytes_with_ffi_capacities() {
    assert!(
        core::mem::size_of::<Device<StaticDictionary, NoStorage, 64, 255>>() <= 4096,
        "Device<_, _, 64, 255> must stay within 4096 B FFI storage budget"
    );
}

#[test]
fn write_object_list_returns_reply_data_too_large_above_64_classes() {
    struct ManyClasses(u16);
    impl ObjectDictionary for ManyClasses {
        fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
            for i in 0..self.0 {
                visit(0x100 + i);
            }
            // Visiting duplicates of already-recorded classes must not trigger overflow.
            visit(0x01);
            visit(0x100);
        }
        fn dispatch(&mut self, _req: Request<'_>, _out: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::ObjectDoesNotExist.into())
        }
    }

    // 4 built-in classes (Local mode) + 60 vendor classes == 64 -> succeeds.
    let mut ok_dev: Device<_> = Device::new(test_config(DeviceMode::Local), ManyClasses(60));
    let mut out = [0u8; 2 + 64 * 2];
    assert_eq!(ok_dev.dispatch(get_req(2, 1, 1), &mut out), Ok(2 + 64 * 2));

    // 4 built-in classes + 61 vendor classes == 65 -> ReplyDataTooLarge instead of silent truncation.
    let mut overflow_dev: Device<_> = Device::new(test_config(DeviceMode::Local), ManyClasses(61));
    assert_eq!(
        overflow_dev.dispatch(get_req(2, 1, 1), &mut out),
        Err(CipError::ReplyDataTooLarge.into())
    );
}

#[test]
fn select_ack_checks_availability_before_dictionary_lookup() {
    use core::cell::Cell;

    struct CountingMap<'a>(&'a Cell<usize>);
    impl ObjectDictionary for CountingMap<'_> {
        fn dispatch(&mut self, _req: Request<'_>, _out: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::ObjectDoesNotExist.into())
        }
    }
    impl IoAssemblyMap for CountingMap<'_> {
        fn poll_mapping(&self, _pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
            Err(CipError::ObjectDoesNotExist)
        }
        fn predefined_mapping(
            &self,
            _kind: PredefinedConnection,
            _pair: IoAssemblyPair,
        ) -> Result<IoMapping, CipError> {
            self.0.set(self.0.get() + 1);
            Err(CipError::ObjectDoesNotExist)
        }
    }

    let calls = Cell::new(0);
    let mut local_dev: Device<_> = Device::new(test_config(DeviceMode::Local), CountingMap(&calls));
    assert_eq!(
        local_dev.select_ack(IoAssemblyPair::new(Some(10), Some(11))),
        Err(CipError::ServiceNotSupported)
    );
    assert_eq!(
        local_dev.select_ack(IoAssemblyPair::EMPTY),
        Err(CipError::ServiceNotSupported)
    );
    assert_eq!(calls.get(), 0);

    #[cfg(all(feature = "group2-only", not(any(feature = "cos", feature = "cyclic"))))]
    {
        let mut poll_only: Device<_> =
            Device::new(test_config(DeviceMode::Group2Only), CountingMap(&calls));
        assert_eq!(
            poll_only.select_ack(IoAssemblyPair::new(Some(10), Some(11))),
            Err(CipError::ServiceNotSupported)
        );
        assert_eq!(calls.get(), 0);
    }
}

#[test]
fn bind_storage_recomputes_switch_mismatch_flags() {
    struct SwitchNvStore {
        mac: Option<u8>,
        baud: Option<u8>,
    }
    impl NonvolatileStore for SwitchNvStore {
        fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
            let val = match (key.class, key.instance, key.attribute) {
                (3, 1, Some(1)) => self.mac,
                (3, 1, Some(2)) => self.baud,
                _ => None,
            };
            Ok(val.map(|v| {
                out[0] = v;
                1
            }))
        }
        fn save(&mut self, _key: ObjectPath, _data: &[u8]) -> Result<(), CipError> {
            Ok(())
        }
    }

    // Case 1: update_hardware_switches sets mismatch against default (63, 125k),
    // then bind_storage loads NV (10, 250k) matching the live switches -> mismatches clear.
    let cfg = DeviceConfig::new(MacId::new(63).unwrap(), test_identity())
        .with_switches(SwitchConfig::software(99, 3));
    let mut dev: Device<_, SwitchNvStore> = Device::new(cfg, StaticDictionary::new());
    dev.update_hardware_switches(10, 1);
    assert_eq!(
        dev.indicator_status().switch_mismatches,
        SwitchMismatches::MAC | SwitchMismatches::BAUD
    );
    dev.bind_storage(SwitchNvStore {
        mac: Some(10),
        baud: Some(1),
    })
    .unwrap();
    assert_eq!(
        dev.indicator_status().switch_mismatches,
        SwitchMismatches::NONE
    );

    // Case 2: live switches match default (63, 125k) initially, then bind_storage loads
    // NV (10, 250k) -> mismatches become active immediately.
    let mut dev2: Device<_, SwitchNvStore> = Device::new(cfg, StaticDictionary::new());
    dev2.update_hardware_switches(63, 0);
    assert_eq!(
        dev2.indicator_status().switch_mismatches,
        SwitchMismatches::NONE
    );
    dev2.bind_storage(SwitchNvStore {
        mac: Some(10),
        baud: Some(1),
    })
    .unwrap();
    assert_eq!(
        dev2.indicator_status().switch_mismatches,
        SwitchMismatches::MAC | SwitchMismatches::BAUD
    );
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[test]
fn boot_time_ms_and_reset_with_at_preserve_full_dupmac_wait() {
    #[cfg(feature = "group2-only")]
    let mode = DeviceMode::Group2Only;
    #[cfg(all(not(feature = "group2-only"), feature = "ucmm"))]
    let mode = DeviceMode::Ucmm;

    let mut dev: Device<_> = Device::new(
        test_config(mode).with_boot_time_ms(5_000),
        StaticDictionary::new(),
    );
    // Complete TX before any on_time() call: deadline must be 5_000 + 1_000 = 6_000.
    let tx1 = dev.pending_tx().unwrap();
    assert_eq!(
        dev.complete_tx(tx1.token, TxOutcome::Sent),
        TxCompletion::Applied
    );
    assert_eq!(dev.next_deadline(), Some(6_000));
    dev.on_time(5_999);
    assert_eq!(dev.state(), NetworkState::Checking);
    dev.on_time(6_000);
    let tx2 = dev.pending_tx().unwrap();
    assert_eq!(
        dev.complete_tx(tx2.token, TxOutcome::Sent),
        TxCompletion::Applied
    );
    assert_eq!(dev.next_deadline(), Some(7_000));
    dev.on_time(7_000);
    assert_eq!(dev.state(), NetworkState::Online);

    // reset_with_at anchors at 20_000 ms so complete_tx before on_time waits until 21_000 ms.
    dev.reset_with_at(ResetKind::PowerCycle, 20_000).unwrap();
    let tx3 = dev.pending_tx().unwrap();
    assert_eq!(
        dev.complete_tx(tx3.token, TxOutcome::Sent),
        TxCompletion::Applied
    );
    assert_eq!(dev.next_deadline(), Some(21_000));
    dev.on_time(20_999);
    assert_eq!(dev.state(), NetworkState::Checking);
    dev.on_time(21_000);
    let tx4 = dev.pending_tx().unwrap();
    assert_eq!(
        dev.complete_tx(tx4.token, TxOutcome::Sent),
        TxCompletion::Applied
    );
    dev.on_time(22_000);
    assert_eq!(dev.state(), NetworkState::Online);
}

#[cfg(feature = "group2-only")]
#[test]
fn local_reset_and_set_mac_reset_explicit_ports() {
    use crate::transport::ExplicitOrigin::Predefined;
    struct LargeApp;
    impl ObjectDictionary for LargeApp {
        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
            if req.service == GET && req.path == ObjectPath::attribute(0x64, 1, 1) {
                out[..10].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
                return Ok(10);
            }
            Err(CipError::ObjectDoesNotExist.into())
        }
    }

    // 1. Local Reset while port has pending().is_some().
    let mut dev = Device::<LargeApp, MapStore, 64, 16>::new(
        test_config(DeviceMode::Group2Only).with_switches(SwitchConfig::software(99, 3)),
        LargeApp,
    );
    dev.bind_storage(MapStore::default()).unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);

    // Queue an unfragmented explicit reply on Predefined port (pending().is_some()).
    dev.on_frame(&CanFrame::from_raw(0x42c, &[1, 0x0e, 1, 1, 1]).unwrap())
        .unwrap();
    let old_tok = dev.pending_tx().unwrap().token;
    assert_eq!(
        dev.dispatch(Request::service(service::RESET, 1, 1, &[0]), &mut []),
        Ok(0)
    );
    assert_eq!(dev.state(), NetworkState::Checking);
    assert_eq!(
        dev.complete_tx(old_tok, TxOutcome::Sent),
        TxCompletion::Stale
    );
    assert_eq!(dev.pending_frame().unwrap().id().raw(), 0x42f);
    assert!(
        dev.ports
            .port(Predefined)
            .unwrap()
            .engine
            .pending()
            .is_none()
    );

    // 2. Local Set MAC_ID while port has transmitting() == true && pending().is_none().
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(3_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(4_000);
    dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x42c, &[1, 0x0e, 0x64, 1, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent); // Sent frag 0 -> now transmitting() == true && pending().is_none()!
    assert!(dev.ports.port(Predefined).unwrap().engine.transmitting());
    assert!(
        dev.ports
            .port(Predefined)
            .unwrap()
            .engine
            .pending()
            .is_none()
    );

    assert_eq!(
        dev.dispatch(Request::set_attribute(3, 1, 1, &[12]), &mut []),
        Ok(0)
    );
    assert_eq!(dev.mac().get(), 12);
    assert_eq!(dev.state(), NetworkState::Checking);
    assert!(!dev.ports.port(Predefined).unwrap().engine.transmitting());
}

#[cfg(feature = "group2-only")]
#[test]
fn restore_defaults_resets_explicit_ports_even_when_switch_sync_fails() {
    use crate::transport::ExplicitOrigin::Predefined;

    struct FailSyncAfterClearStore {
        fail_save: bool,
    }
    impl NonvolatileStore for FailSyncAfterClearStore {
        fn load(&mut self, _key: ObjectPath, _out: &mut [u8]) -> Result<Option<usize>, CipError> {
            Ok(None)
        }
        fn save(&mut self, key: ObjectPath, _data: &[u8]) -> Result<(), CipError> {
            if self.fail_save && key == DEVICENET_MAC {
                return Err(CipError::StoreOperationFailure);
            }
            Ok(())
        }
        fn clear_all(&mut self) -> Result<(), CipError> {
            Ok(())
        }
    }

    let hw_cfg = test_config(DeviceMode::Group2Only).with_switches(SwitchConfig::hardware(
        MacId::new(7).unwrap(),
        BaudRate::Baud250k,
    ));
    let mut dev =
        Device::<_, FailSyncAfterClearStore, 64, 16>::new(hw_cfg, StaticDictionary::new());
    dev.bind_storage(FailSyncAfterClearStore { fail_save: false })
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    dev.on_frame(&CanFrame::from_raw(0x43e, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x43c, &[1, 0x0e, 1, 1, 1]).unwrap())
        .unwrap();
    let stale_tok = dev.pending_tx().unwrap().token;
    dev.storage_mut().unwrap().fail_save = true;
    assert_eq!(
        dev.reset_with(ResetKind::RestoreDefaults),
        Err(CipError::StoreOperationFailure)
    );
    assert_eq!(
        dev.complete_tx(stale_tok, TxOutcome::Sent),
        TxCompletion::Stale
    );
    assert!(
        dev.ports
            .port(Predefined)
            .unwrap()
            .engine
            .pending()
            .is_none()
    );
    assert_eq!(dev.pending_frame().unwrap().id().raw(), 0x43f);
}

#[cfg(all(feature = "group2-only", feature = "multiple-service-packet"))]
#[test]
fn pending_reply_action_cleared_on_ack_rejected_and_fragment_abort() {
    let setup = || {
        let mut dev = Device::<StaticDictionary, NoStorage, 64, 16>::new(
            test_config(DeviceMode::Group2Only).with_switches(SwitchConfig::software(99, 3)),
            StaticDictionary::new(),
        );
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(1_000);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(2_000);
        dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);
        // Send fragmented MSP: [Get Identity Vendor, Identity Reset(0)] -> fragmented 0x8A reply.
        let msp_wire: &[u8] = &[
            0x0A, 0x02, 0x01, 0x02, 0x00, 0x06, 0x00, 0x0E, 0x00, 0x0E, 0x03, 0x20, 0x01, 0x24,
            0x01, 0x30, 0x01, 0x05, 0x02, 0x20, 0x01, 0x24, 0x01, 0x00,
        ];
        let mut off = 0usize;
        let mut idx = 0u8;
        while off < msp_wire.len() {
            let end = (off + 6).min(msp_wire.len());
            let kind = if off == 0 {
                0x00
            } else if end == msp_wire.len() {
                0x80
            } else {
                0x40
            };
            let mut buf = [0u8; 8];
            buf[0] = 0x81;
            buf[1] = kind | idx;
            let chunk = &msp_wire[off..end];
            buf[2..2 + chunk.len()].copy_from_slice(chunk);
            dev.on_frame(&CanFrame::from_raw(0x42c, &buf[..2 + chunk.len()]).unwrap())
                .unwrap();
            dev.tx_result(TxOutcome::Sent);
            off = end;
            idx += 1;
        }
        assert_eq!(dev.pending_frame().unwrap().data()[1], 0x00);
        dev.tx_result(TxOutcome::Sent);
        assert!(
            dev.core
                .pending_reply_actions
                .get(crate::transport::ExplicitOrigin::Predefined)
                .action
                .is_some()
        );
        dev
    };

    // 1. AckRejected clears pending_reply_actions for that port.
    let mut dev1 = setup();
    dev1.on_frame(&CanFrame::from_raw(0x42c, &[0x81, 0xc0, 0x01]).unwrap())
        .unwrap();
    assert!(
        dev1.core
            .pending_reply_actions
            .get(crate::transport::ExplicitOrigin::Predefined)
            .action
            .is_none()
    );
    assert_eq!(dev1.state(), NetworkState::Online);

    // 2. FragmentTimerEvent::Aborted clears pending_reply_actions for that port.
    let mut dev2 = setup();
    dev2.on_time(3_000); // First timeout -> retry queued
    assert_eq!(dev2.pending_frame().unwrap().data()[1], 0x00);
    dev2.tx_result(TxOutcome::Sent);
    dev2.on_time(4_000); // Second timeout -> Aborted!
    assert!(
        dev2.core
            .pending_reply_actions
            .get(crate::transport::ExplicitOrigin::Predefined)
            .action
            .is_none()
    );
    assert_eq!(dev2.state(), NetworkState::Online);
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
struct FailingIoResetApp {
    fail_open: bool,
    fail_reset: bool,
    reset_calls: usize,
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
impl ObjectDictionary for FailingIoResetApp {
    fn try_io_connection_opened(&mut self, _pair: IoAssemblyPair) -> Result<(), CipError> {
        if self.fail_open {
            Err(CipError::StoreOperationFailure)
        } else {
            Ok(())
        }
    }
    fn try_reset_application(&mut self, _kind: ResetKind) -> Result<(), CipError> {
        self.reset_calls += 1;
        if self.fail_reset {
            Err(CipError::StoreOperationFailure)
        } else {
            Ok(())
        }
    }
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        if req.service == GET && req.path == ObjectPath::attribute(4, 1, 3) {
            out[0] = 0x55;
            return Ok(1);
        }
        Err(CipError::PathDestinationUnknown.into())
    }
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
#[test]
fn dictionary_try_io_open_and_try_reset_propagate_store_operation_failure() {
    let mut dev = Device::<FailingIoResetApp, NoStorage, 64, 16>::new(
        test_config(DeviceMode::Group2Only),
        FailingIoResetApp {
            fail_open: true,
            fail_reset: true,
            reset_calls: 0,
        },
    );
    dev.configure_poll(IoMapping::new(AssemblyEndpoint::new(1, 1), None))
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);

    dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 3, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);

    // SET EPR fails with StoreOperationFailure (0x19) and rolls back Poll state to Configuring (1).
    dev.on_frame(&CanFrame::from_raw(0x42c, &[1, 0x10, 5, 2, 9, 100, 0]).unwrap())
        .unwrap();
    assert_eq!(
        dev.pending_frame().unwrap().data(),
        &[1, 0x94, CipError::StoreOperationFailure.as_u8(), 0xff]
    );
    dev.tx_result(TxOutcome::Sent);
    let mut out = [0u8; 4];
    assert_eq!(dev.dispatch(get_req(5, 2, 1), &mut out), Ok(1));
    assert_eq!(out[0], 1); // Configuring (not Established!)
    assert_eq!(dev.dispatch(get_req(5, 2, 9), &mut out), Ok(2));
    assert_eq!(&out[..2], &0u16.to_le_bytes());

    // Local reset_with propagates StoreOperationFailure while resetting connections/network.
    assert_eq!(
        dev.reset_with(ResetKind::PowerCycle),
        Err(CipError::StoreOperationFailure)
    );
    assert_eq!(dev.state(), NetworkState::Checking);
    assert_eq!(
        dev.dictionary().reset_calls,
        1,
        "local reset_with must invoke try_reset_application once"
    );

    // Wire Reset(1) with failing try_reset_application must invoke try_reset_application
    // exactly once (not twice) and still complete the reset into Checking.
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(3_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(4_000);
    assert_eq!(
        dev.state(),
        NetworkState::Online,
        "device must return Online"
    );
    dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x42c, &[1, 0x05, 1, 1, 1]).unwrap())
        .unwrap();
    assert_eq!(
        dev.pending_frame().unwrap().data(),
        &[1, 0x85],
        "wire Reset(1) must queue positive reply before resetting"
    );
    assert_eq!(
        dev.dictionary().reset_calls,
        1,
        "wire Reset(1) must wait for TX confirmation before calling try_reset_application"
    );
    dev.tx_result(TxOutcome::Sent);
    assert_eq!(
        dev.state(),
        NetworkState::Checking,
        "wire Reset(1) must still complete into Checking when try_reset_application fails"
    );
    assert_eq!(
        dev.dictionary().reset_calls,
        2,
        "wire Reset(1) must invoke try_reset_application exactly once"
    );
}

#[cfg(feature = "ucmm")]
#[test]
fn ucmm_device_ignores_group2_unconnected_port_msg6_and_supports_explicit_get_set() {
    // DeviceNet PCTS §3.0 Step 5.4: UCMM-capable device ignores Group 2 Only unconnected Msg 6.
    struct RegApp(u8);
    impl ObjectDictionary for RegApp {
        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
            match (
                req.service,
                req.path.class,
                req.path.instance,
                req.path.attribute,
            ) {
                (GET, 0x64, 1, Some(1)) => {
                    out[0] = self.0;
                    Ok(1)
                }
                (SET, 0x64, 1, Some(1)) if req.data.len() == 1 => {
                    self.0 = req.data[0];
                    Ok(0)
                }
                _ => Err(CipError::PathDestinationUnknown.into()),
            }
        }
    }

    let mut dev =
        Device::<RegApp, NoStorage, 64, 16>::new(test_config(DeviceMode::Ucmm), RegApp(0x42));
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    assert_eq!(dev.state(), NetworkState::Online);

    if dev.mode() == DeviceMode::Ucmm {
        // Group 2 Msg 6 (0x400 | (5 << 3) | 6 = 0x42E) must yield No_Response in UCMM mode.
        dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
            .unwrap();
        assert!(dev.pending_tx().is_none());
    }

    // Open UCMM dynamic connection and verify GET / SET works cleanly.
    dev.on_frame(&CanFrame::from_raw(0x781, &[5, 0x4b, 0, 0x30]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0xcb, 0, 0, 6, 0]);
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x601, &[5, SET, 0x64, 1, 1, 0x99]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x90]);
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x601, &[5, GET, 0x64, 1, 1]).unwrap())
        .unwrap();
    assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x8e, 0x99]);
}

#[test]
fn pgm_baud_without_valid_nv_defaults_to_125k_on_reset0() {
    let modes = [
        DeviceMode::Local,
        #[cfg(feature = "group2-only")]
        DeviceMode::Group2Only,
        #[cfg(feature = "ucmm")]
        DeviceMode::Ucmm,
    ];
    for mode in modes {
        let cfg = test_config(mode).with_switches(SwitchConfig::from_rotary_switches(5, 2));
        let mut dev = Device::<_, NoStorage, 64, 16>::new(cfg, StaticDictionary::new());
        assert_eq!(dev.baud_rate(), BaudRate::Baud500k);

        // Dial baud switch to PGM (3) and execute Type 0 Reset with no valid NV baud.
        dev.update_hardware_switches(5, 3);
        dev.reset_with(ResetKind::PowerCycle).unwrap();
        assert_eq!(dev.baud_rate(), BaudRate::Baud125k);
        assert_eq!(dev.pending_baud_rate(), BaudRate::Baud125k);
    }
}

#[cfg(feature = "group2-only")]
#[test]
fn bus_off_in_communication_fault_and_after_dupmac_conflict_is_ignored() {
    // Vol. 3 Table 2-3.1 & §5-4.2.4: Bus-Off Counter must not increment once already in
    // CommunicationFault (whether from a prior bus-off or Duplicate MAC conflict).
    let mut dev = Device::<StaticDictionary, NoStorage, 64, 16>::new(
        test_config(DeviceMode::Group2Only),
        StaticDictionary::new(),
    );
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    assert_eq!(dev.state(), NetworkState::Online, "device must be Online");

    dev.bus_off();
    assert_eq!(
        dev.state(),
        NetworkState::CommunicationFault,
        "first bus_off enters CommunicationFault"
    );
    assert_eq!(
        dev.bus_off_counter(),
        1,
        "first bus_off increments 0x03/1/4"
    );

    // Subsequent bus_off calls while in CommunicationFault must be ignored.
    dev.bus_off();
    dev.bus_off();
    let mut out = [0u8; 4];
    assert_eq!(
        dev.dispatch(get_req(3, 1, 4), &mut out),
        Ok(1),
        "GET 0x03/1/4 must succeed"
    );
    assert_eq!(out[0], 1, "0x03/1/4 must stay 1 during CommunicationFault");
    #[cfg(feature = "diagnostics")]
    assert_eq!(
        dev.diagnostics().bus_off_events,
        1,
        "diagnostics.bus_off_events must stay 1 during CommunicationFault"
    );

    // Dup-MAC conflict enters CommunicationFault; subsequent bus_off must not increment.
    let mut conflict_dev = Device::<StaticDictionary, NoStorage, 64, 16>::new(
        test_config(DeviceMode::Group2Only),
        StaticDictionary::new(),
    );
    conflict_dev
        .on_frame(&CanFrame::from_raw(0x42f, &[0x80, 0x99, 0x00, 1, 2, 3, 4]).unwrap())
        .unwrap();
    assert_eq!(
        conflict_dev.state(),
        NetworkState::CommunicationFault,
        "Dup-MAC conflict must enter CommunicationFault"
    );
    conflict_dev.bus_off();
    assert_eq!(
        conflict_dev.bus_off_counter(),
        0,
        "bus_off after Dup-MAC conflict must not increment 0x03/1/4"
    );
    assert_eq!(
        conflict_dev.dispatch(get_req(3, 1, 4), &mut out),
        Ok(1),
        "GET 0x03/1/4 after Dup-MAC conflict must succeed"
    );
    assert_eq!(
        out[0], 0,
        "0x03/1/4 must remain 0 after Dup-MAC conflict + bus_off"
    );
    #[cfg(feature = "diagnostics")]
    assert_eq!(
        conflict_dev.diagnostics().bus_off_events,
        0,
        "diagnostics.bus_off_events must remain 0 after Dup-MAC conflict + bus_off"
    );
}

#[cfg(feature = "group2-only")]
#[test]
fn bind_storage_baud_change_restarts_dupmac_and_invalidates_old_tx_token() {
    let cfg = DeviceConfig::group2_only(MacId::new(5).unwrap(), test_identity())
        .with_baud_rate(BaudRate::Baud125k)
        .with_switches(SwitchConfig::software(99, 3));

    // Case 1: baud changes in NV while first Dup-MAC probe is pending.
    let mut dev: Device<StaticDictionary, MapStore, 64, 16> =
        Device::new(cfg, StaticDictionary::new());
    let old_tok = dev.pending_tx().unwrap().token;
    dev.bind_storage(MapStore {
        mac: Some(5),
        baud: Some(BaudRate::Baud500k.as_u8()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        dev.baud_rate(),
        BaudRate::Baud500k,
        "bind_storage must adopt NV baud rate"
    );
    assert_eq!(
        dev.complete_tx(old_tok, TxOutcome::Sent),
        TxCompletion::Stale,
        "old tx_token from pre-baud-change probe must be Stale"
    );
    assert_eq!(
        dev.next_deadline(),
        None,
        "restarted Dup-MAC must await fresh probe TX completion"
    );
    let fresh_tx = dev.pending_tx().unwrap();
    assert_ne!(
        fresh_tx.token, old_tok,
        "fresh probe must carry a new tx_token"
    );
    assert_eq!(
        dev.complete_tx(fresh_tx.token, TxOutcome::Sent),
        TxCompletion::Applied,
        "fresh probe token must apply"
    );
    assert_eq!(
        dev.next_deadline(),
        Some(1_000),
        "first wait deadline starts after fresh probe completion"
    );

    // Case 2: baud changes in NV mid-wait (after stage-1 probe already sent at t = 0).
    let mut dev_wait: Device<StaticDictionary, MapStore, 64, 16> =
        Device::new(cfg, StaticDictionary::new());
    dev_wait.tx_result(TxOutcome::Sent);
    dev_wait.on_time(500);
    assert!(
        dev_wait.pending_tx().is_none(),
        "mid-wait device has no pending probe"
    );
    assert_eq!(
        dev_wait.next_deadline(),
        Some(1_000),
        "stage-1 wait expires at 1000 ms"
    );
    dev_wait
        .bind_storage(MapStore {
            baud: Some(BaudRate::Baud250k.as_u8()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        dev_wait.baud_rate(),
        BaudRate::Baud250k,
        "mid-wait bind_storage must adopt NV baud rate"
    );
    assert_eq!(
        dev_wait.next_deadline(),
        None,
        "baud change must cancel prior wait and restart stage 1"
    );
    let restarted_tx = dev_wait.pending_tx().unwrap();
    assert_eq!(
        dev_wait.complete_tx(restarted_tx.token, TxOutcome::Sent),
        TxCompletion::Applied,
        "restarted stage-1 probe must apply"
    );
    assert_eq!(
        dev_wait.next_deadline(),
        Some(1_500),
        "restarted wait must anchor at current clock (500 + 1000)"
    );
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
#[test]
fn queued_poll_reply_is_withdrawn_on_poll_timeout_and_rejects_stale_token() {
    let mut dev: Device<FaultyPollApp, NoStorage, 64, 16> = Device::new(
        DeviceConfig::group2_only(MacId::new(5).unwrap(), test_identity()),
        FaultyPollApp {
            app_status: IdentityStatus::EMPTY,
            input: [0x11, 0x22],
            output: [0, 0],
        },
    );
    dev.select_poll(IoAssemblyPair::new(Some(1), Some(2)))
        .unwrap();
    let mut t = 0u64;
    bring_poll_device_online(&mut dev, &mut t);

    // Allocate Explicit + Poll and establish Poll with EPR = 100 ms (watchdog = 400 ms).
    dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 3, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x42c, &[1, 0x10, 5, 2, 9, 100, 0]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);

    // Receive Poll command at t = 2_000 -> queues Group 1 Poll reply (0x3c5) and sets deadline 2_400.
    dev.on_frame(&CanFrame::from_raw(0x42d, &[0xaa, 0xbb]).unwrap())
        .unwrap();
    let pending = dev.pending_tx().unwrap();
    let stale_tok = pending.token;
    assert_eq!(
        pending.frame.id().raw(),
        0x3c5,
        "Group 1 Poll response must be queued"
    );

    // Poll times out at t = 2_400 while Explicit stays alive (12_000 ms) -> Poll reply withdrawn.
    dev.on_time(2_400);
    assert!(
        dev.pending_tx().is_none(),
        "queued Poll reply must be withdrawn when Poll times out"
    );
    assert_eq!(
        dev.complete_tx(stale_tok, TxOutcome::Sent),
        TxCompletion::Stale,
        "stale token for withdrawn Poll reply must be rejected"
    );
}

#[cfg(all(feature = "group2-only", feature = "cos"))]
#[test]
fn local_delete_instance4_bumps_tx_token_for_queued_producer_frame() {
    struct CosDeleteApp;
    impl ObjectDictionary for CosDeleteApp {
        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
            if req.service == GET && req.path == ObjectPath::attribute(4, 1, 3) {
                out[0] = 0x42;
                return Ok(1);
            }
            Err(CipError::PathDestinationUnknown.into())
        }
    }

    let mut dev = Device::<CosDeleteApp, NoStorage, 64, 16>::new(
        test_config(DeviceMode::Group2Only).with_cos_sample_period_ms(0),
        CosDeleteApp,
    );
    dev.configure_predefined(
        PredefinedConnection::ChangeOfState,
        IoMapping::new(AssemblyEndpoint::new(1, 1), None),
    )
    .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);

    dev.on_frame(&CanFrame::from_raw(0x42e, &[1, 0x4b, 3, 1, 0x11, 1]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&CanFrame::from_raw(0x42c, &[1, 0x10, 5, 4, 9, 100, 0]).unwrap())
        .unwrap();
    dev.tx_result(TxOutcome::Sent); // SET EPR reply sent -> initial COS frame (0x345) now pending.

    let prod_tx = dev.pending_tx().unwrap();
    let old_tok = prod_tx.token;
    assert_eq!(
        prod_tx.frame.id().raw(),
        0x345,
        "initial COS producer frame must be pending"
    );

    // Local DELETE 0x05/4 withdraws the Producer frame and bumps tx_token.
    assert_eq!(
        dev.dispatch(Request::service(service::DELETE, 5, 4, &[]), &mut []),
        Ok(0),
        "local DELETE 0x05/4 must succeed"
    );
    assert!(
        dev.pending_tx().is_none(),
        "Producer frame must be cleared after local DELETE 0x05/4"
    );
    assert_ne!(
        dev.core.tx_token, old_tok,
        "local DELETE 0x05/4 must bump tx_token"
    );
    assert_eq!(
        dev.complete_tx(old_tok, TxOutcome::Sent),
        TxCompletion::Stale,
        "old Producer tx_token must be Stale"
    );

    // Even after a new frame is queued on Explicit, old_tok must remain Stale.
    dev.on_frame(&CanFrame::from_raw(0x42c, &[1, 0x0e, 1, 1, 1]).unwrap())
        .unwrap();
    let next_tok = dev.pending_tx().unwrap().token;
    assert_ne!(
        next_tok, old_tok,
        "subsequent pending frame must not reuse invalidated Producer token"
    );
    assert_eq!(
        dev.complete_tx(old_tok, TxOutcome::Sent),
        TxCompletion::Stale,
        "stale Producer token must not complete subsequent Explicit reply"
    );
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "multiple-service-packet"
))]
#[test]
fn msp_allocate_without_payload_space_reports_embedded_failure_without_leaking_owner() {
    use crate::builtin_objects::DispatchOrigin;
    use crate::explicit::ExplicitPort;

    let mut dev = Device::<StaticDictionary, NoStorage, 64, 16>::new(
        test_config(DeviceMode::Group2Only),
        StaticDictionary::new(),
    );
    dev.configure_poll(IoMapping::new(AssemblyEndpoint::new(1, 1), None))
        .unwrap();

    // 1-subrequest MSP containing 0x4B Allocate(Explicit | Poll, MAC 1).
    // With an 8-byte output buffer (4-byte MSP header + 4-byte embedded reply header),
    // `sub_output.len() == 0`, so 0x4B must fail before mutating PredefinedSet!
    let msp_payload = [1u8, 0, 4, 0, 0x4b, 0x02, 0x20, 0x03, 0x24, 0x01, 0x03, 0x01];
    let req = Request::service(
        service::MULTIPLE_SERVICE_PACKET,
        class_id::MESSAGE_ROUTER,
        1,
        &msp_payload,
    );
    let mut exact_header_out = [0u8; 8];
    assert_eq!(
        dev.core.dispatch_request(
            64,
            req,
            &mut exact_header_out,
            DispatchOrigin::Wire(ExplicitPort::Predefined),
        ),
        Err(CipError::EmbeddedServiceError.into()),
        "the embedded Allocate must fail while its status header still fits"
    );
    assert_eq!(exact_header_out, [1, 0, 4, 0, 0xCB, 0, 0x11, 0]);

    let predefined = dev.core.transport.predefined().unwrap();
    assert_eq!(
        predefined.owner(),
        None,
        "failed MSP 0x4B must not leak PredefinedSet owner"
    );
    assert_eq!(
        predefined.allocation().bits(),
        0,
        "failed MSP 0x4B must not leak allocated connections"
    );
    let mut alloc_info = [0u8; 4];
    assert_eq!(
        dev.dispatch(get_req(3, 1, 5), &mut alloc_info),
        Ok(2),
        "GET 0x03/1/5 must succeed"
    );
    assert_eq!(
        &alloc_info[..2],
        &[0, 0xff],
        "Allocation_Info must remain unallocated with owner 0xFF"
    );
}

#[test]
fn constructors_agree_on_transport_switches_and_first_token() {
    let modes = [
        DeviceMode::Local,
        #[cfg(feature = "group2-only")]
        DeviceMode::Group2Only,
        #[cfg(feature = "ucmm")]
        DeviceMode::Ucmm,
    ];
    for mode in modes {
        // Construction and transport inspection do not require an application
        // implementation or a storage driver.
        type Unbound = Device<(), (), 128, 32>;
        let config = test_config(mode)
            .with_boot_time_ms(10_000)
            .with_switches(SwitchConfig::from_rotary_switches(23, 2));
        let server = Unbound::new(config, ());
        let mut slot = MaybeUninit::uninit();
        let in_place = Unbound::init_in_place(&mut slot, config, ());
        assert_eq!(in_place.mode(), mode);
        assert_eq!(in_place.mac().get(), 23);
        assert_eq!(in_place.baud_rate(), BaudRate::Baud500k);
        assert_eq!(in_place.pending_tx(), server.pending_tx());
        assert_eq!(in_place.next_deadline(), server.next_deadline());
        assert_eq!(in_place.ucmm_body_formats(), server.ucmm_body_formats());
        assert_eq!(in_place.poll_mapping(), server.poll_mapping());
        assert_eq!(in_place.state(), server.state());
        in_place.update_hardware_switches(13, 0);
        assert_eq!(in_place.mac(), server.mac());
        assert_eq!(in_place.baud_rate(), server.baud_rate());
        assert_eq!(
            in_place.pending_frame().is_some(),
            mode != DeviceMode::Local
        );
    }
}

#[test]
fn software_settings_without_a_store_survive_soft_reset_only() {
    let cfg = test_config(DeviceMode::Local).with_switches(SwitchConfig::software(99, 9));
    let mut dev: Device<_> = Device::new(cfg, StaticDictionary::new());
    dev.dispatch(Request::set_attribute(3, 1, 2, &[2]), &mut [])
        .unwrap();
    assert_eq!(dev.baud_rate(), BaudRate::Baud250k);
    assert_eq!(dev.pending_baud_rate(), BaudRate::Baud500k);
    dev.reset_with(ResetKind::PowerCycle).unwrap();
    assert_eq!(dev.baud_rate(), BaudRate::Baud500k);
    assert_eq!(dev.mac(), cfg.mac);
    dev.reset_with(ResetKind::RestoreDefaults).unwrap();
    assert_eq!(dev.mac(), MacId::OUT_OF_BOX);
    assert_eq!(dev.baud_rate(), BaudRate::Baud125k);
}

#[test]
fn local_dispatch_rejects_reply_codes_before_routing() {
    let mut dev: Device<_> = Device::new(test_config(DeviceMode::Local), StaticDictionary::new());
    for reply in 0x80..=0xFF {
        assert_eq!(
            dev.dispatch(Request::service(reply, 0x64, 1, &[]), &mut []),
            Err(CipError::InvalidParameter.into())
        );
    }
}

#[test]
fn switch_samples_must_fit_the_devicenet_object_ranges() {
    let cfg =
        test_config(DeviceMode::Local).with_switches(SwitchConfig::from_rotary_switches(100, 10));
    let mut dev: Device<_> = Device::new(cfg, StaticDictionary::new());
    let mut value = [0];
    for attr in [8, 9] {
        assert_eq!(
            dev.dispatch(get_req(3, 1, attr), &mut value),
            Err(CipError::ObjectStateConflict.into())
        );
    }
    dev.update_hardware_switches(99, 9);
    dev.reset_with(ResetKind::PowerCycle).unwrap();
    for (mac, baud) in [(100, 0), (0, 10), (255, 255)] {
        assert!(!SwitchConfig::valid_readings(mac, baud));
        dev.update_hardware_switches(mac, baud);
        for (attr, expected) in [(6, 0), (7, 0), (8, 99), (9, 9)] {
            assert_eq!(dev.dispatch(get_req(3, 1, attr), &mut value), Ok(1));
            assert_eq!(value, [expected]);
        }
    }
}

#[cfg(feature = "group2-only")]
#[test]
fn repeated_network_settings_do_not_drop_the_connection_or_rewrite_nv() {
    let cfg = test_config(DeviceMode::Group2Only).with_switches(SwitchConfig::software(99, 9));
    let mut device: Device<_, CountingStore> = Device::new(cfg, StaticDictionary::new());
    device.bind_storage(CountingStore::default()).unwrap();
    device.tx_result(TxOutcome::Sent);
    device.on_time(1000);
    device.tx_result(TxOutcome::Sent);
    device.on_time(2000);
    device
        .on_frame(&CanFrame::from_raw(0x42E, &[1, 0x4B, 3, 1, 1, 1]).unwrap())
        .unwrap();
    device.tx_result(TxOutcome::Sent);
    // The first write must still persist a startup value if the key was absent.
    for _ in 0..3 {
        for (attr, value) in [(1, 5), (2, 1)] {
            let req = CanFrame::from_raw(0x42C, &[1, 0x10, 3, 1, attr, value]).unwrap();
            device.on_frame(&req).unwrap();
            assert_eq!(device.pending_frame().unwrap().data(), &[1, 0x90]);
            device.tx_result(TxOutcome::Sent);
            assert_eq!(device.state(), NetworkState::Online);
            assert!(device.indicator_status().has_established_conn);
        }
    }
    let store = device.storage().unwrap();
    assert_eq!((store.mac_saves, store.baud_saves), (1, 1));
    assert_eq!((store.mac, store.baud), (Some(5), Some(1)));
}

#[cfg(feature = "group2-only")]
#[test]
fn software_factory_settings_survive_a_cold_boot_after_wire_and_local_reset() {
    for mode in [DeviceMode::Local, DeviceMode::Group2Only] {
        let cfg = test_config(mode).with_switches(SwitchConfig::software(99, 9));
        let mut store = CountingStore {
            mac: Some(2),
            baud: Some(2),
            boi: Some(1),
            ..Default::default()
        };
        {
            let mut dev: Device<_, &mut CountingStore> = Device::new(cfg, StaticDictionary::new());
            dev.bind_storage(&mut store).unwrap();
            assert_eq!(dev.mac().get(), 2);
            assert_eq!(dev.baud_rate(), BaudRate::Baud500k);
            if mode == DeviceMode::Local {
                dev.reset_with(ResetKind::RestoreDefaults).unwrap();
            } else {
                dev.tx_result(TxOutcome::Sent);
                dev.on_time(1000);
                dev.tx_result(TxOutcome::Sent);
                dev.on_time(2000);
                dev.on_frame(&CanFrame::from_raw(0x416, &[1, 0x4B, 3, 1, 1, 1]).unwrap())
                    .unwrap();
                dev.tx_result(TxOutcome::Sent);
                dev.on_frame(&CanFrame::from_raw(0x414, &[1, 5, 1, 1, 1]).unwrap())
                    .unwrap();
                assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x85]);
                dev.tx_result(TxOutcome::Retry);
                assert_eq!(dev.storage().unwrap().clears, 0);
                dev.tx_result(TxOutcome::Sent);
                assert_eq!(dev.pending_frame().unwrap().id().raw(), 0x5FF);
            }
            assert_eq!(
                (dev.mac(), dev.baud_rate()),
                (MacId::OUT_OF_BOX, BaudRate::Baud125k)
            );
        }
        assert_eq!(
            (store.mac, store.baud, store.boi),
            (Some(63), Some(0), None)
        );
        let mut fresh: Device<_, &mut CountingStore> = Device::new(cfg, StaticDictionary::new());
        fresh.bind_storage(&mut store).unwrap();
        assert_eq!(
            (fresh.mac(), fresh.baud_rate()),
            (MacId::OUT_OF_BOX, BaudRate::Baud125k)
        );
        fresh.reset_with(ResetKind::PowerCycle).unwrap();
        assert_eq!(
            (fresh.mac(), fresh.baud_rate()),
            (MacId::OUT_OF_BOX, BaudRate::Baud125k)
        );
        assert_eq!(fresh.storage().unwrap().clears, 1);
    }
}
