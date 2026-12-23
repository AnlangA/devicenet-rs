//! Predefined Bit-Strobe and Multicast Poll command tests (`DeviceNet` Vol. 3 Ed. 1.16 §§2-9.2, 3-8.2, 3-10, 3-12, 3-16).
#![cfg(any(
    all(
        feature = "group2-only",
        any(feature = "bit-strobe", feature = "multicast-poll")
    ),
    all(feature = "ucmm", feature = "bit-strobe")
))]

use devicenet_core::{
    AssemblyEndpoint, CanFrame, CipError, ExplicitError, IoMapping, MacId, ObjectDictionary,
    Request, TxOutcome,
};
#[cfg(feature = "group2-only")]
use devicenet_device::ReceiveBusy;
use devicenet_device::{
    Device, DeviceConfig, DeviceMode, Identity, NoStorage, PredefinedConnection,
};

#[derive(Default)]
struct Process {
    last: [u8; 16],
    reported_len: Option<usize>,
    writes: usize,
    sample: u8,
    reads: usize,
    runs: usize,
}

impl ObjectDictionary for Process {
    fn io_data_received(&mut self) {
        self.runs += 1;
    }

    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        match (
            req.path.class,
            req.path.instance,
            req.path.attribute,
            req.service,
        ) {
            (4, 9, Some(3), 0x10) => {
                self.last
                    .get_mut(..req.data.len())
                    .ok_or(CipError::TooMuchData)?
                    .copy_from_slice(req.data);
                self.writes += 1;
                Ok(0)
            }
            (4, 8, Some(3), 0x0e) => {
                self.reads += 1;
                out.fill(self.sample);
                Ok(self.reported_len.unwrap_or(out.len()))
            }
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

type TestDevice = Device<Process, NoStorage, 64, 16>;

fn online_mode(mode: DeviceMode) -> TestDevice {
    online_at(mode, 9)
}

fn online_at(mode: DeviceMode, mac: u8) -> TestDevice {
    let mut device = TestDevice::new(
        DeviceConfig::new(
            MacId::new(mac).expect("valid MAC ID"),
            Identity {
                vendor_id: 1,
                device_type: 1,
                serial_number: 3,
                major_revision: 1,
                minor_revision: 1,
                product_code: 2,
            },
        )
        .with_mode(mode),
        Process::default(),
    );
    device.tx_result(TxOutcome::Sent);
    device.on_time(1000);
    device.tx_result(TxOutcome::Sent);
    device.on_time(2000);
    device
}

#[cfg(feature = "group2-only")]
fn online() -> TestDevice {
    online_mode(DeviceMode::Group2Only)
}

fn config(input_size: u8, output_size: u8) -> IoMapping {
    IoMapping::new(
        AssemblyEndpoint::new(8, u16::from(input_size)),
        AssemblyEndpoint::new(9, u16::from(output_size)),
    )
}

fn frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::from_raw(id, data).expect("valid test CAN frame")
}

#[cfg(feature = "group2-only")]
fn explicit(device: &mut TestDevice, id: u16, request: &[u8], response: &[u8]) {
    device
        .on_frame(&frame(id, request))
        .expect("frame accepted");
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x44b, response)),
        "expected explicit response on 0x44b"
    );
    device.tx_result(TxOutcome::Sent);
}

#[cfg(all(feature = "ucmm", feature = "bit-strobe"))]
fn allocate_ucmm_strobe() -> TestDevice {
    // Vol. 3 Ed. 1.16 figures 3-5.3 and 3-15.2. The open Group 3 connection is the parent.
    let mut device = online_mode(DeviceMode::Ucmm);
    device
        .configure_predefined(PredefinedConnection::BitStrobe, config(1, 1))
        .expect("bit-strobe config succeeds");
    for (id, request, response) in [
        (
            0x781,
            &[9, 0x4b, 0, 0x34][..],
            frame(0x749, &[1, 0xcb, 0, 0, 6, 0]),
        ),
        (0x701, &[9, 0x4b, 3, 1, 4, 1], frame(0x609, &[1, 0xcb, 0])),
    ] {
        device
            .on_frame(&frame(id, request))
            .expect("frame accepted");
        assert_eq!(
            device.pending_frame(),
            Some(&response),
            "expected UCMM response frame"
        );
        device.tx_result(TxOutcome::Sent);
    }
    device
}

#[cfg(all(feature = "ucmm", feature = "bit-strobe"))]
#[test]
fn dynamic_parent_close_reaps_configuring_strobe_and_preserves_established_strobe() {
    for establish in [false, true] {
        let mut device = allocate_ucmm_strobe();
        if establish {
            device
                .on_frame(&frame(0x701, &[9, 0x10, 5, 3, 9, 0, 0]))
                .unwrap();
            assert_eq!(
                device.pending_frame(),
                Some(&frame(0x609, &[1, 0x90, 0, 0]))
            );
            device.tx_result(TxOutcome::Sent);
        }
        device.on_frame(&frame(0x781, &[9, 0x4c, 6, 0])).unwrap();
        assert_eq!(device.pending_frame(), Some(&frame(0x749, &[1, 0xcc])));
        device.tx_result(TxOutcome::Sent);
        let mut owner = [0; 2];
        let allocation = Request {
            service: 0x0e,
            path: devicenet_core::ObjectPath {
                class: 3,
                instance: 1,
                attribute: Some(5),
            },
            data: &[],
        };
        assert_eq!(device.dispatch(allocation, &mut owner), Ok(2));
        device.on_frame(&frame(0x408, &[0xff; 8])).unwrap();
        if establish {
            assert_eq!(owner, [4, 1]);
            assert_eq!(device.pending_frame(), Some(&frame(0x389, &[0])));
            assert_eq!(device.dictionary().last[0], 1);
        } else {
            assert_eq!(owner, [0, 0xff]);
            assert!(device.pending_tx().is_none());
        }
    }
}

#[cfg(all(feature = "ucmm", feature = "bit-strobe"))]
#[test]
fn ucmm_close_or_connected_delete_can_address_a_predefined_io_instance() {
    // Vol. 3 Ed. 1.16 §§2-7.2.4, 3-8.3, table 3-8.8.
    for close in [true, false] {
        let mut device = allocate_ucmm_strobe();
        let (id, request, reply_id, response) = if close {
            (0x782, &[9, 0x4c, 3, 0][..], 0x749, &[2, 0xcc][..])
        } else {
            (0x701, &[9, 0x09, 5, 3][..], 0x609, &[1, 0x89][..])
        };
        device.on_frame(&frame(id, request)).unwrap();
        assert_eq!(device.pending_frame(), Some(&frame(reply_id, response)));
        device.tx_result(TxOutcome::Sent);
        device.on_frame(&frame(id, request)).unwrap();
        assert_eq!(
            device.pending_frame(),
            Some(&frame(reply_id, &[response[0], 0x94, 0x16, 0xff]))
        );
        device.tx_result(TxOutcome::Sent);
        device.on_frame(&frame(0x701, &[9, 0x0e, 1, 1, 1])).unwrap();
        assert_eq!(
            device.pending_frame(),
            Some(&frame(0x609, &[1, 0x8e, 1, 0]))
        );
    }
}

#[cfg(all(feature = "group2-only", feature = "bit-strobe"))]
#[test]
fn strobe_consumes_only_its_bit_and_retries_without_repeating_a_write() {
    let mut device = online();
    device
        .configure_predefined(PredefinedConnection::BitStrobe, config(2, 1))
        .unwrap();
    device.dictionary_mut().sample = 0xa5;
    let run = frame(0x408, &[0xff, 2, 0, 0, 0, 0, 0, 0]);
    device.on_frame(&run).unwrap();
    assert!(device.pending_tx().is_none());
    explicit(&mut device, 0x44e, &[1, 0x4b, 3, 1, 5, 1], &[1, 0xcb, 0]);
    explicit(&mut device, 0x44c, &[1, 0x0e, 5, 3, 8], &[1, 0x8e, 8, 0]);
    device.on_frame(&run).unwrap();
    assert!(device.pending_tx().is_none());
    explicit(
        &mut device,
        0x44c,
        &[1, 0x10, 5, 3, 9, 25, 0],
        &[1, 0x90, 25, 0],
    );
    // Vol. 3 tables 3-8.5 and 3-16.2. The scanner has MAC 1 and this device has MAC 9.
    device.on_frame(&frame(0x448, run.data())).unwrap();
    device.on_frame(&frame(0x408, &[0; 7])).unwrap();
    assert!(device.pending_tx().is_none());
    device.on_frame(&run).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x389, &[0xa5; 2])));
    device.tx_result(TxOutcome::Retry);
    device.on_frame(&frame(0x408, &[9; 7])).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x389, &[0xa5; 2])));
    assert_eq!(device.on_frame(&run), Err(ReceiveBusy));
    assert_eq!(device.dictionary().last[0], 1);
    assert_eq!(device.dictionary().writes, 1);
    assert_eq!(device.dictionary().runs, 1);
    device.tx_result(TxOutcome::Sent);
    // Idle holds outputs and still samples input. A cleared bit is a new run command.
    device.on_frame(&frame(0x408, &[])).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x389, &[0xa5; 2])));
    assert_eq!(device.dictionary().runs, 1);
    assert_eq!(
        (device.dictionary().reads, device.dictionary().writes),
        (2, 1)
    );
    device.tx_result(TxOutcome::Sent);
    device
        .on_frame(&frame(0x408, &[0xff, 0xfd, 0, 0, 0, 0, 0, 0]))
        .unwrap();
    assert_eq!(device.dictionary().last[0], 0);
    assert_eq!(device.dictionary().writes, 2);
    assert_eq!(device.dictionary().runs, 2);
    device.tx_result(TxOutcome::Sent);
    explicit(&mut device, 0x44e, &[1, 0x4c, 3, 1, 4], &[1, 0xcc]);
    device.on_frame(&run).unwrap();
    assert!(device.pending_tx().is_none());
}

#[cfg(all(feature = "group2-only", feature = "bit-strobe"))]
#[test]
fn strobe_can_trigger_a_sample_without_consuming_the_bit() {
    let mut device = online();
    assert!(
        device
            .configure_predefined(PredefinedConnection::BitStrobe, config(9, 1))
            .is_err()
    );
    assert!(
        device
            .configure_predefined(PredefinedConnection::BitStrobe, config(8, 2))
            .is_err()
    );
    device
        .configure_predefined(PredefinedConnection::BitStrobe, config(8, 0))
        .unwrap();
    explicit(&mut device, 0x44e, &[1, 0x4b, 3, 1, 5, 1], &[1, 0xcb, 0]);
    explicit(
        &mut device,
        0x44c,
        &[1, 0x10, 5, 3, 9, 0, 0],
        &[1, 0x90, 0, 0],
    );
    device.on_frame(&frame(0x408, &[0xff; 8])).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x389, &[0; 8])));
    assert_eq!(
        (device.dictionary().reads, device.dictionary().writes),
        (1, 0)
    );
}

#[cfg(all(feature = "group2-only", feature = "bit-strobe"))]
#[test]
fn strobe_maps_each_address_to_its_own_little_endian_bit() {
    // Vol. 3 Fig. 3-10.2. Send one-hot data, then its complement, so an
    // incorrect bit position cannot accidentally produce the expected result.
    for local in 0..=63u8 {
        let owner = (local + 1) & 0x3f;
        let mut device = online_at(DeviceMode::Group2Only, local);
        device
            .configure_predefined(PredefinedConnection::BitStrobe, config(1, 1))
            .unwrap();
        let base = 0x400 | (u16::from(local) << 3);
        for (port, request, response) in [
            (6, &[owner, 0x4b, 3, 1, 5, owner][..], &[owner, 0xcb, 0][..]),
            (4, &[owner, 0x10, 5, 3, 9, 0, 0], &[owner, 0x90, 0, 0]),
        ] {
            device.on_frame(&frame(base | port, request)).unwrap();
            assert_eq!(device.pending_frame(), Some(&frame(base | 3, response)));
            device.tx_result(TxOutcome::Sent);
        }
        let mask = 1u64 << local;
        for (bits, expected) in [(mask, 1), (!mask, 0)] {
            device
                .on_frame(&frame(0x400 | (u16::from(owner) << 3), &bits.to_le_bytes()))
                .unwrap();
            assert_eq!(device.dictionary().last[0], expected, "MAC {local}");
            assert_eq!(
                device.pending_frame(),
                Some(&frame(0x380 | u16::from(local), &[0]))
            );
            device.tx_result(TxOutcome::Sent);
        }
        assert_eq!(device.dictionary().writes, 2, "MAC {local}");
    }
}

#[cfg(all(feature = "group2-only", feature = "bit-strobe"))]
#[test]
fn strobe_returns_only_the_valid_sample_prefix() {
    let mut device = online();
    device
        .configure_predefined(PredefinedConnection::BitStrobe, config(8, 0))
        .unwrap();
    explicit(&mut device, 0x44e, &[1, 0x4b, 3, 1, 5, 1], &[1, 0xcb, 0]);
    explicit(
        &mut device,
        0x44c,
        &[1, 0x10, 5, 3, 9, 0, 0],
        &[1, 0x90, 0, 0],
    );
    device.dictionary_mut().sample = 0x5a;
    for (reported, expected) in [(3, &[0x5a; 3][..]), (0, &[]), (usize::MAX, &[])] {
        device.dictionary_mut().reported_len = Some(reported);
        device.on_frame(&frame(0x408, &[0; 8])).unwrap();
        assert_eq!(device.pending_frame(), Some(&frame(0x389, expected)));
        device.tx_result(TxOutcome::Sent);
    }
}

#[cfg(all(feature = "group2-only", feature = "multicast-poll"))]
#[test]
fn multicast_short_response_keeps_the_fragment_header() {
    let mut device = multicast_device(9, 1);
    device.dictionary_mut().sample = 0x5a;
    device.dictionary_mut().reported_len = Some(2);
    device.on_frame(&frame(0x461, &[42])).unwrap();
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x309, &[0x3f, 0x5a, 0x5a]))
    );
}

#[cfg(all(feature = "group2-only", feature = "multicast-poll"))]
fn multicast_device(input: u8, output: u8) -> TestDevice {
    let mut device = online();
    device
        .configure_predefined(PredefinedConnection::MulticastPoll, config(input, output))
        .expect("multicast config succeeds");
    explicit(&mut device, 0x44e, &[1, 0x4b, 3, 1, 9, 1], &[1, 0xcb, 0]);
    explicit(
        &mut device,
        0x44c,
        &[1, 0x0e, 5, 5, 5],
        &[1, 0x8e, 0xff, 0xff],
    );
    // §3-12.3: initial 0xffff cannot establish. The controller must assign a group first.
    // Both local dispatch and on-wire explicit messaging report the exact same (0x09, 0x05) status.
    assert_eq!(
        device.dispatch(
            Request {
                service: 0x10,
                path: devicenet_core::ObjectPath {
                    class: 5,
                    instance: 5,
                    attribute: Some(9),
                },
                data: &[0, 0],
            },
            &mut [0; 2],
        ),
        Err(CipError::InvalidAttributeValue.with_additional(5)),
        "establishing multicast with 0xffff group ID must return (0x09, 0x05)"
    );
    device
        .on_frame(&frame(0x44c, &[1, 0x10, 5, 5, 9, 0, 0]))
        .expect("frame accepted");
    assert_eq!(
        device.pending_frame().expect("error reply queued").data(),
        &[1, 0x94, 9, 5],
        "wire multicast establish before group assignment must return (0x09, 0x05)"
    );
    device.tx_result(TxOutcome::Sent);
    explicit(&mut device, 0x44c, &[1, 0x10, 5, 5, 5, 0x61, 4], &[1, 0x90]);
    explicit(
        &mut device,
        0x44c,
        &[1, 0x10, 5, 5, 9, 0, 0],
        &[1, 0x90, 0, 0],
    );
    device
}

#[cfg(all(feature = "group2-only", feature = "multicast-poll"))]
#[test]
fn multicast_checks_its_assigned_group_and_holds_output_on_idle() {
    let mut device = multicast_device(1, 1);
    // Vol. 3 Fig. 3-12.3: group MAC 12, device MAC 9.
    device
        .on_frame(&frame(0x44c, &[1, 0x10, 5, 5, 5, 0x62, 4]))
        .unwrap();
    assert_eq!(&device.pending_frame().unwrap().data()[..3], &[1, 0x94, 9]);
    device.tx_result(TxOutcome::Sent);
    explicit(&mut device, 0x44c, &[1, 0x0e, 5, 5, 5], &[1, 0x8e, 0x61, 4]);
    device.on_frame(&frame(0x449, &[88])).unwrap();
    assert!(device.pending_tx().is_none());
    device.on_frame(&frame(0x461, &[42])).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x309, &[0])));
    assert_eq!(device.dictionary().last[0], 42);
    assert_eq!(device.on_frame(&frame(0x461, &[44])), Err(ReceiveBusy));
    assert_eq!(device.dictionary().writes, 1);
    device.tx_result(TxOutcome::Sent);
    explicit(&mut device, 0x44c, &[1, 0x10, 5, 5, 5, 0xf1, 5], &[1, 0x90]);
    device.on_frame(&frame(0x461, &[88])).unwrap();
    assert!(device.pending_tx().is_none());
    device.dictionary_mut().sample = 7;
    device.on_frame(&frame(0x5f1, &[])).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x309, &[7])));
    assert_eq!(
        (device.dictionary().reads, device.dictionary().writes),
        (2, 1)
    );
}

#[cfg(all(feature = "group2-only", feature = "multicast-poll"))]
#[test]
fn multicast_freezes_one_sample_and_reassembles_only_within_the_same_group() {
    let mut device = multicast_device(10, 9);
    device
        .on_frame(&frame(0x461, &[0, 1, 2, 3, 4, 5, 6, 7]))
        .unwrap();
    explicit(&mut device, 0x44c, &[1, 0x10, 5, 5, 5, 0xf1, 5], &[1, 0x90]);
    device.on_frame(&frame(0x5f1, &[0x81, 8, 9])).unwrap();
    assert!(device.pending_tx().is_none());
    assert_eq!(device.dictionary().writes, 0);
    device
        .on_frame(&frame(0x5f1, &[0, 1, 2, 3, 4, 5, 6, 7]))
        .unwrap();
    device.dictionary_mut().sample = 77;
    device.on_frame(&frame(0x5f1, &[0x81, 8, 9])).unwrap();
    assert_eq!(&device.dictionary().last[..9], &[1, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x309, &[0, 77, 77, 77, 77, 77, 77, 77]))
    );
    device.dictionary_mut().sample = 91;
    device.tx_result(TxOutcome::Sent);
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x309, &[0x81, 77, 77, 77]))
    );
    device.tx_result(TxOutcome::Sent);
    assert!(device.pending_tx().is_none());
    assert_eq!(
        (device.dictionary().reads, device.dictionary().writes),
        (1, 1)
    );
}
