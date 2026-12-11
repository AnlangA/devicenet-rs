//! Group 2 Only Server allocation, explicit routing, and Poll I/O integration tests.
#![cfg(feature = "group2-only")]

use devicenet_core::{
    BaudRate, CanFrame, CipClass, CipError, ExplicitError, MacId, ObjectDictionary, ObjectPath,
    Request, StaticDictionary, TxOutcome,
};
use devicenet_device::{Device, DeviceConfig, Identity, NetworkState, NoStorage, ReceiveBusy};

#[derive(Default)]
struct Application {
    value: u8,
    writes: u8,
}

impl ObjectDictionary for Application {
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        match (
            req.path.class,
            req.path.instance,
            req.path.attribute,
            req.service,
        ) {
            (0x64, 1, Some(1), 0x10) | (4, 9, Some(3), 0x10) => {
                let &[value] = req.data else {
                    return Err(CipError::PathDestinationUnknown.into());
                };
                self.value = value;
                self.writes += 1;
                Ok(0)
            }
            (4, 8, Some(3), 0x0e) => {
                *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = self.value;
                Ok(1)
            }
            // Exercise a hostile output length from a third-party dictionary.
            (0x64, 1, _, 0x32) => Ok(usize::MAX),
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

fn frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::from_raw(id, data).expect("valid test CAN frame")
}

fn online_with_cap<const EXP_CAP: usize>() -> Device<Application, NoStorage, EXP_CAP> {
    let identity = Identity {
        vendor_id: 0x1234,
        product_code: 4,
        device_type: 3,
        major_revision: 2,
        minor_revision: 1,
        serial_number: 0x0102_0304,
    };
    let mut device = Device::new(
        DeviceConfig::group2_only(MacId::new(2).expect("valid MAC ID"), identity)
            .with_baud_rate(BaudRate::Baud250k),
        Application::default(),
    );
    device.tx_result(TxOutcome::Sent);
    device.on_time(1000);
    device.tx_result(TxOutcome::Sent);
    device.on_time(2000);
    assert_eq!(
        device.state(),
        NetworkState::Online,
        "device must transition Online after 2s duplicate MAC check"
    );
    device
}

fn online() -> Device<Application> {
    online_with_cap::<64>()
}

fn exchange<const EXP_CAP: usize>(
    device: &mut Device<Application, NoStorage, EXP_CAP>,
    id: u16,
    req: &[u8],
    reply: &[u8],
) {
    device.on_frame(&frame(id, req)).expect("frame accepted");
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x413, reply)),
        "expected explicit response on 0x413"
    );
    device.tx_result(TxOutcome::Sent);
}

#[test]
fn predefined_capabilities_match_group2_allocation() {
    use devicenet_device::{PredefinedCapability, PredefinedConnection};

    let mut device = online();
    assert_eq!(
        device.predefined_capability(PredefinedConnection::Explicit),
        PredefinedCapability::Allocatable
    );
    for (connection, feature) in [
        (
            PredefinedConnection::BitStrobe,
            cfg!(feature = "bit-strobe"),
        ),
        (
            PredefinedConnection::MulticastPoll,
            cfg!(feature = "multicast-poll"),
        ),
        (PredefinedConnection::ChangeOfState, cfg!(feature = "cos")),
        (PredefinedConnection::Cyclic, cfg!(feature = "cyclic")),
    ] {
        assert_eq!(
            device.predefined_capability(connection),
            if feature {
                PredefinedCapability::Unavailable
            } else {
                PredefinedCapability::Disabled
            }
        );
        // Vol. 3 §3-5.2. A choice containing an unsupported type fails atomically.
        exchange(
            &mut device,
            0x416,
            &[1, 0x4b, 3, 1, 1 | connection as u8, 1],
            &[1, 0x94, 2, 2],
        );
    }
    if cfg!(feature = "poll") {
        assert_eq!(
            device.predefined_capability(PredefinedConnection::Poll),
            PredefinedCapability::Unavailable
        );
        device
            .configure_poll(devicenet_device::IoMapping::new(
                devicenet_device::AssemblyEndpoint::new(8, 1),
                devicenet_device::AssemblyEndpoint::new(9, 1),
            ))
            .unwrap();
        assert_eq!(
            device.predefined_capability(PredefinedConnection::Poll),
            PredefinedCapability::Allocatable
        );
        exchange(&mut device, 0x416, &[1, 0x4b, 3, 1, 3, 1], &[1, 0xcb, 0]);
    } else {
        assert_eq!(
            device.predefined_capability(PredefinedConnection::Poll),
            PredefinedCapability::Disabled
        );
        exchange(&mut device, 0x416, &[1, 0x4b, 3, 1, 3, 1], &[1, 0x94, 2, 2]);
    }
}

#[test]
fn group2_ownership_routing_and_errors() {
    // Vol. 3 Ed. 1.16 §§2-4.1, 2-7.3, 2-9.3, 3-5, 3-14; DeviceNet PCTS §2.0.2 Step 15;
    // CT31.5 CXprtLyrTest 0x0ffab0 / 0x100960:
    // 7-byte capacity (< 8) does not support fragmented explicit consumption and immediately
    // NACKs fragment 0 with ACK_TOO_MUCH_DATA (status 1), while unfragmented <= 7B succeeds.
    let mut small = online_with_cap::<7>();
    exchange(&mut small, 0x416, &[1, 0x4b, 3, 1, 1, 1], &[1, 0xcb, 0]);
    exchange(&mut small, 0x414, &[1, 0x0e, 5, 1, 8], &[1, 0x8e, 7, 0]);
    exchange(
        &mut small,
        0x414,
        &[0xc1, 0, 0x0e, 1, 1, 1, 0, 0],
        &[0xc1, 0xc0, 1],
    );
    small.on_frame(&frame(0x414, &[0xc1, 0x81, 0, 0])).unwrap();
    assert!(
        small.pending_tx().is_none(),
        "follow-up fragment after non-fragmented Too_Much_Data NACK must be ignored"
    );

    // 8-byte capacity supports fragmented consumption up to 8B and NACKs the overflowing 2nd fragment.
    let mut cap8 = online_with_cap::<8>();
    exchange(&mut cap8, 0x416, &[1, 0x4b, 3, 1, 1, 1], &[1, 0xcb, 0]);
    exchange(
        &mut cap8,
        0x414,
        &[0xc1, 0, 0x0e, 1, 1, 1, 0, 0],
        &[0xc1, 0xc0, 0],
    );
    exchange(&mut cap8, 0x414, &[0xc1, 0x81, 0, 0, 0], &[0xc1, 0xc1, 1]);

    // Default 64-byte capacity supports fragmented explicit requests natively while preserving routing/errors.
    let mut device = online();
    exchange(&mut device, 0x416, &[1, 0x0e, 3, 1, 5], &[1, 0x94, 2, 3]);
    exchange(&mut device, 0x416, &[1, 0x4b, 3, 1, 1, 1], &[1, 0xcb, 0]);
    exchange(
        &mut device,
        0x416,
        &[0x43, 0x4b, 3, 1, 1, 3],
        &[0x43, 0x94, 0x0c, 1],
    );
    device.on_frame(&frame(0x414, &[3, 0x0e, 1, 1, 1])).unwrap();
    assert!(device.pending_tx().is_none()); // Other endpoint on a connected port.
    exchange(
        &mut device,
        0x414,
        &[0x41, 0x0e, 1, 1, 1],
        &[0x41, 0x8e, 0x34, 0x12],
    );
    exchange(&mut device, 0x414, &[1, 0x0e, 3, 1, 5], &[1, 0x8e, 1, 1]);
    exchange(&mut device, 0x414, &[1, 0x0e, 2, 1, 2], &[1, 0x8e, 1, 0]);
    exchange(
        &mut device,
        0x414,
        &[1, 0x32, 0x64, 1],
        &[1, 0x94, 0x11, 0xff],
    );
    exchange(&mut device, 0x416, &[3, 0x4c, 3, 1, 1], &[3, 0xcc]);
    device.on_frame(&frame(0x414, &[1, 0x0e, 1, 1, 1])).unwrap();
    assert!(device.pending_tx().is_none());
}

#[test]
fn mandatory_devicenet_and_message_router_attributes_are_accessible() {
    // Vol. 3 §5-4 (Class 0x03 Inst 0 & Inst 1 Attrs 1..=5) and Vol. 1 §5A-3 (Class 0x02 Inst 0 & Object_list).
    struct CustomClass;
    impl CipClass for CustomClass {
        const CLASS_ID: u16 = 0x64;
        fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::AttributeNotSupported.into())
        }
    }
    let identity = Identity {
        vendor_id: 0x1234,
        product_code: 4,
        device_type: 3,
        major_revision: 2,
        minor_revision: 1,
        serial_number: 0x0102_0304,
    };
    let dict = StaticDictionary::new().with(CustomClass).unwrap();
    let mut device: Device<_> = Device::new(
        DeviceConfig::group2_only(MacId::new(7).unwrap(), identity)
            .with_baud_rate(BaudRate::Baud500k),
        dict,
    );
    let mut out = [0u8; 32];
    let get = |d: &mut Device<_>, class, inst, attr, out: &mut [u8]| {
        d.dispatch(
            Request {
                service: 0x0e,
                path: ObjectPath {
                    class,
                    instance: inst,
                    attribute: Some(attr),
                },
                data: &[],
            },
            out,
        )
    };

    // Class 0x03 Inst 0 (Revision=2, Max=1, Count=1) and Inst 1 Attrs 1..=5
    assert_eq!(get(&mut device, 3, 0, 1, &mut out), Ok(2));
    assert_eq!(&out[..2], &2u16.to_le_bytes());
    assert_eq!(get(&mut device, 3, 0, 2, &mut out), Ok(2));
    assert_eq!(&out[..2], &1u16.to_le_bytes());
    assert_eq!(get(&mut device, 3, 0, 3, &mut out), Ok(2));
    assert_eq!(&out[..2], &1u16.to_le_bytes());
    assert_eq!(get(&mut device, 3, 1, 1, &mut out), Ok(1));
    assert_eq!(out[0], 7);
    assert_eq!(get(&mut device, 3, 1, 2, &mut out), Ok(1));
    assert_eq!(out[0], 2); // Baud500k
    assert_eq!(get(&mut device, 3, 1, 4, &mut out), Ok(1));
    assert_eq!(out[0], 0);
    assert_eq!(get(&mut device, 3, 1, 5, &mut out), Ok(2));
    assert_eq!(&out[..2], &[0, 0xff]);

    // Class 0x02 Inst 0 Attrs 1..=3 & Inst 1 Attr 1 Object_list (sorted & deduplicated)
    for attr in 1..=3 {
        assert_eq!(get(&mut device, 2, 0, attr, &mut out), Ok(2));
        assert_eq!(&out[..2], &1u16.to_le_bytes());
    }
    let list_len = get(&mut device, 2, 1, 1, &mut out).unwrap();
    let count = usize::from(u16::from_le_bytes([out[0], out[1]]));
    assert_eq!(list_len, 2 + count * 2);
    let mut ids = [0u16; 16];
    for i in 0..count {
        ids[i] = u16::from_le_bytes([out[2 + i * 2], out[3 + i * 2]]);
    }
    assert!(ids[..count].windows(2).all(|w| w[0] < w[1]));
    for required in [0x01, 0x02, 0x03, 0x05, 0x64] {
        assert!(ids[..count].contains(&required));
    }
}

#[test]
fn tx_backpressure_and_duplicate_mac_response_keep_their_own_acknowledgements() {
    // Vol. 3 Ed. 1.16 §§2-3, 2-7.1.1 and §3-14.
    let mut device = online();
    exchange(&mut device, 0x416, &[1, 0x4b, 3, 1, 1, 1], &[1, 0xcb, 0]);
    let write = frame(0x414, &[1, 0x10, 0x64, 1, 1, 42]);
    device.on_frame(&write).unwrap();
    device.tx_result(TxOutcome::Retry);
    assert_eq!(device.on_frame(&write), Err(ReceiveBusy));
    assert_eq!(device.dictionary().writes, 1);
    device
        .on_frame(&frame(0x417, &[0, 0, 1, 2, 3, 4, 5]))
        .unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x413, &[1, 0x90])));
    device.tx_result(TxOutcome::Sent);
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x417, &[0x80, 0x34, 0x12, 4, 3, 2, 1]))
    );
    device.tx_result(TxOutcome::Sent);
    assert!(device.pending_tx().is_none());
}

#[test]
fn repeated_duplicate_requests_each_get_a_response_and_faults_interrupt_immediately() {
    // Vol. 3 Ed. 1.16 table 2-3.1. Each accepted request generates its own response.
    let mut device = online();
    let request = frame(0x417, &[0, 0, 1, 2, 3, 4, 5]);
    let response = frame(0x417, &[0x80, 0x34, 0x12, 4, 3, 2, 1]);
    device.on_frame(&request).unwrap();
    assert_eq!(device.on_frame(&request), Err(ReceiveBusy));
    assert_eq!(device.pending_frame(), Some(&response));
    device.tx_result(TxOutcome::Sent);
    device.on_frame(&request).unwrap();
    assert_eq!(device.pending_frame(), Some(&response));
    device
        .on_frame(&frame(0x417, &[0x80, 0, 1, 2, 3, 4, 5]))
        .unwrap();
    assert_eq!(device.state(), NetworkState::CommunicationFault);
    assert!(device.pending_tx().is_none());
}

#[cfg(feature = "poll")]
#[test]
fn allocated_poll_applies_one_output_and_snapshots_one_response() {
    // Vol. 3 Ed. 1.16 §§3-5, 3-8, 3-11. Alternate assembly IDs are application-defined.
    use devicenet_device::{AssemblyEndpoint, IoMapping};
    let mut device = online();
    device
        .configure_poll(IoMapping::new(
            AssemblyEndpoint::new(8, 1),
            AssemblyEndpoint::new(9, 1),
        ))
        .unwrap();
    exchange(&mut device, 0x416, &[1, 0x4b, 3, 1, 3, 1], &[1, 0xcb, 0]);
    let poll = frame(0x415, &[21]);
    device.on_frame(&poll).unwrap();
    assert!(device.pending_tx().is_none());
    exchange(
        &mut device,
        0x414,
        &[1, 0x10, 5, 2, 9, 0, 0],
        &[1, 0x90, 0, 0],
    );
    // Vol. 1 Ed. 3.37 §5A-5.6.1: explicit writes cannot replace active I/O data.
    exchange(
        &mut device,
        0x414,
        &[1, 0x10, 4, 9, 3, 99],
        &[1, 0x94, 0x0c, 0xff],
    );
    assert_eq!(device.dictionary().writes, 0);
    device.on_frame(&poll).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x3c2, &[21])));
    device.tx_result(TxOutcome::Retry);
    assert_eq!(device.on_frame(&poll), Err(ReceiveBusy));
    assert_eq!(device.dictionary().writes, 1);
    device.tx_result(TxOutcome::Sent);
    device.on_frame(&frame(0x415, &[])).unwrap(); // Idle, hold application output.
    assert_eq!(device.pending_frame(), Some(&frame(0x3c2, &[21])));
    assert_eq!(device.dictionary().writes, 1);
}

#[cfg(feature = "ucmm")]
#[test]
fn ucmm_discovery_and_predefined_group2_are_distinct_ports() {
    // Vol. 3 Ed. 1.16 §§2-7.2.1 and 3-14.
    use devicenet_device::DeviceMode;
    let mut group2 = online();
    let ping = frame(0x781, &[0x42, 0x4b, 0, 0xf0]);
    group2.on_frame(&ping).unwrap();
    assert!(group2.pending_tx().is_none());
    let mut device: Device<Application> = Device::new(
        DeviceConfig::new(
            MacId::new(2).unwrap(),
            Identity {
                vendor_id: 1,
                device_type: 2,
                product_code: 3,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 4,
            },
        )
        .with_mode(DeviceMode::Ucmm),
        Application::default(),
    );
    device.tx_result(TxOutcome::Sent);
    device.on_time(1_000);
    device.tx_result(TxOutcome::Sent);
    device.on_time(2_000);
    device
        .on_frame(&frame(0x416, &[1, 0x4b, 3, 1, 1, 1]))
        .unwrap();
    assert!(device.pending_tx().is_none());
    device.on_frame(&ping).unwrap();
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x742, &[0x41, 0x94, 0x20, 1]))
    );
    assert_eq!(device.on_frame(&ping), Err(ReceiveBusy));
}

#[cfg(feature = "ucmm")]
#[test]
fn ucmm_device_supports_predefined_explicit_allocation_and_use() {
    // Vol. 3 Ed. 1.16 §3-5.2; CT31.5 CDNObjTest 0x04c236 & CG2SrvrTest 0x062626:
    // UCMM-capable devices supporting the Predefined M/S Connection Set must support
    // allocating (0x4B choice 0x01), using (Group 2 MsgID 4/3), and releasing (0x4C)
    // the Predefined Explicit Messaging connection.
    use devicenet_device::DeviceMode;
    let mut device: Device<Application> = Device::new(
        DeviceConfig::new(
            MacId::new(2).unwrap(),
            Identity {
                vendor_id: 0x1234,
                device_type: 2,
                product_code: 3,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 4,
            },
        )
        .with_mode(DeviceMode::Ucmm),
        Application::default(),
    );
    device.tx_result(TxOutcome::Sent);
    device.on_time(1_000);
    device.tx_result(TxOutcome::Sent);
    device.on_time(2_000);
    assert_eq!(device.state(), NetworkState::Online);

    // Open dynamic UCMM Group 3 link from controller MAC 1 (source ID 0 -> req 0x601, rsp 0x602).
    device.on_frame(&frame(0x781, &[2, 0x4b, 0, 0x30])).unwrap();
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x742, &[1, 0xcb, 0, 0, 6, 0]))
    );
    device.tx_result(TxOutcome::Sent);

    // Allocate Predefined Explicit Messaging (0x4B, choice = 0x01) over UCMM.
    device
        .on_frame(&frame(0x601, &[2, 0x4b, 3, 1, 1, 1]))
        .unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x602, &[1, 0xcb, 0])));
    device.tx_result(TxOutcome::Sent);

    // Use the allocated Predefined Explicit connection (Group 2 MsgID 4 -> MsgID 3).
    exchange(
        &mut device,
        0x414,
        &[1, 0x0e, 1, 1, 1],
        &[1, 0x8e, 0x34, 0x12],
    );

    // Release Predefined Explicit (0x4C, choice = 0x01) over UCMM and confirm MsgID 4 closes.
    device.on_frame(&frame(0x601, &[2, 0x4c, 3, 1, 1])).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x602, &[1, 0xcc])));
    device.tx_result(TxOutcome::Sent);

    device.on_frame(&frame(0x414, &[1, 0x0e, 1, 1, 1])).unwrap();
    assert!(
        device.pending_tx().is_none(),
        "released Predefined Explicit port must stop replying"
    );
}
