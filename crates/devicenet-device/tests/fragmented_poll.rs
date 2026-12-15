//! Fragmented Polled I/O integration tests (`DeviceNet` Vol. 3 Ed. 1.16 §§2-9.2, 3-8.2, 3-11.1/2).
#![cfg(all(feature = "poll", feature = "group2-only"))]

use devicenet_core::{
    AssemblyEndpoint, CanFrame, CipError, ExplicitError, IoMapping, MacId, ObjectDictionary,
    ObjectPath, Request, TxOutcome,
};
use devicenet_device::{Device, DeviceConfig, Identity, NoStorage, ReceiveBusy};

#[derive(Default)]
struct Process {
    sample: u8,
    reads: usize,
    writes: usize,
    fail_write: bool,
    fail_read: bool,
    output: [u8; 15],
}

impl ObjectDictionary for Process {
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        match (
            req.path.class,
            req.path.instance,
            req.path.attribute,
            req.service,
        ) {
            (4, 9, Some(3), 0x10) => {
                let Some(dst) = self.output.get_mut(..req.data.len()) else {
                    return Err(CipError::TooMuchData.into());
                };
                if self.fail_write {
                    return Err(CipError::InvalidAttributeValue.into());
                }
                self.writes += 1;
                dst.copy_from_slice(req.data);
                Ok(0)
            }
            (4, 8, Some(3), 0x0e) => {
                if self.fail_read {
                    return Err(CipError::DeviceStateConflict.into());
                }
                self.reads += 1;
                out.fill(self.sample);
                Ok(out.len())
            }
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

fn frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::from_raw(id, data).expect("valid test CAN frame")
}

fn online(input_size: u8, output_size: u8) -> Device<Process> {
    let mut device = Device::new(
        DeviceConfig::group2_only(
            MacId::new(2).expect("valid MAC ID"),
            Identity {
                vendor_id: 1,
                device_type: 1,
                serial_number: 1,
                major_revision: 1,
                minor_revision: 0,
                product_code: 0,
            },
        ),
        Process::default(),
    );
    device
        .configure_poll(IoMapping::new(
            AssemblyEndpoint::new(8, u16::from(input_size)),
            AssemblyEndpoint::new(9, u16::from(output_size)),
        ))
        .expect("poll configuration succeeds");
    device.tx_result(TxOutcome::Sent);
    device.on_time(1_000);
    device.tx_result(TxOutcome::Sent);
    device.on_time(2_000);
    exchange(&mut device, 0x416, &[1, 0x4b, 3, 1, 3, 1], &[1, 0xcb, 0]);
    exchange(
        &mut device,
        0x414,
        &[1, 0x10, 5, 2, 9, 10, 0],
        &[1, 0x90, 10, 0],
    );
    device
}

fn exchange(device: &mut Device<Process>, id: u16, data: &[u8], expected: &[u8]) {
    device.on_frame(&frame(id, data)).expect("frame accepted");
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x413, expected)),
        "expected explicit response frame on 0x413"
    );
    device.tx_result(TxOutcome::Sent);
}

#[test]
fn fragmented_poll_freezes_one_snapshot_and_commits_one_complete_output() {
    let mut device = online(15, 15);
    device.dictionary_mut().sample = 0xaa;
    let first = frame(0x415, &[0, 1, 2, 3, 4, 5, 6, 7]);
    let middle = frame(0x415, &[0x41, 8, 9, 10, 11, 12, 13, 14]);
    let last = frame(0x415, &[0x82, 15]);

    device.on_frame(&first).unwrap();
    device.on_frame(&last).unwrap();
    assert!(device.pending_tx().is_none());
    device.on_frame(&first).unwrap();
    device.on_frame(&middle).unwrap();
    assert_eq!(
        (device.dictionary().reads, device.dictionary().writes),
        (0, 0)
    );
    device.on_frame(&last).unwrap();
    assert_eq!(
        device.dictionary().output,
        [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]
    );
    device.dictionary_mut().sample = 99;
    device.tx_result(TxOutcome::Retry);
    assert_eq!(device.on_frame(&last), Err(ReceiveBusy));
    for expect in [
        &[0, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa][..],
        &[0x41, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa],
        &[0x82, 0xaa],
    ] {
        assert_eq!(device.pending_frame(), Some(&frame(0x3c2, expect)));
        device.tx_result(TxOutcome::Sent);
    }
    device.on_frame(&last).unwrap();
    assert!(device.pending_tx().is_none());
    assert_eq!(
        (device.dictionary().reads, device.dictionary().writes),
        (1, 1)
    );
}

#[test]
fn idle_and_short_polls_follow_the_negotiated_image_length() {
    let mut device = online(15, 15);
    device.on_frame(&frame(0x415, &[])).unwrap();
    assert!(device.pending_tx().is_none()); // Missing fragment header.
    device.on_frame(&frame(0x415, &[0x3f, 1])).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x3c2, &[0x3f]))); // No valid Poll data.
    device.tx_result(TxOutcome::Sent);
    device.on_frame(&frame(0x415, &[0x3f])).unwrap(); // Idle, retain output and sample input.
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x3c2, &[0, 0, 0, 0, 0, 0, 0, 0]))
    );
    assert_eq!(
        (device.dictionary().reads, device.dictionary().writes),
        (1, 0)
    );
}

#[test]
fn zero_output_poll_treats_zero_byte_frame_as_idle_while_sampling_inputs() {
    // Vol. 3 §3-11.2 & CIP Vol. 1 Table 5A-2.6: 0-byte Poll command is Idle (Extended Status 7),
    // yet touches the Poll watchdog and samples input Assembly.
    let mut device = online(3, 0);
    device.dictionary_mut().sample = 0x55;
    device.on_frame(&frame(0x415, &[])).unwrap();
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x3c2, &[0x55, 0x55, 0x55]))
    );
    device.tx_result(TxOutcome::Sent);
    assert_eq!(device.dictionary().reads, 1);

    let mut status = [0u8; 2];
    let status_req = Request {
        service: 0x0e,
        path: ObjectPath {
            class: 1,
            instance: 1,
            attribute: Some(5),
        },
        data: &[],
    };
    assert_eq!(device.dispatch(status_req, &mut status), Ok(2));
    let word = u16::from_le_bytes(status);
    assert_eq!((word >> 4) & 0x0f, 7);

    // Watchdog still refreshed past initial 40 ms deadline.
    device.on_time(2035);
    device.dictionary_mut().sample = 0x66;
    device.on_frame(&frame(0x415, &[])).unwrap();
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x3c2, &[0x66, 0x66, 0x66]))
    );
    device.tx_result(TxOutcome::Sent);

    // Custom compile-time IO_CAP > 16 works cleanly.
    let mut wide: Device<Process, NoStorage, 64, 32> = Device::new(
        DeviceConfig::group2_only(
            MacId::new(2).unwrap(),
            Identity {
                vendor_id: 1,
                device_type: 1,
                serial_number: 1,
                major_revision: 1,
                minor_revision: 0,
                product_code: 0,
            },
        ),
        Process::default(),
    );
    wide.configure_poll(IoMapping::new(AssemblyEndpoint::new(8, 24), None))
        .unwrap();
}

#[test]
fn reallocation_discards_a_previous_owners_partial_output() {
    let mut device = online(15, 15);
    let part = frame(0x415, &[0, 1, 2, 3, 4, 5, 6, 7]);
    device.on_frame(&part).unwrap();
    exchange(&mut device, 0x416, &[1, 0x4c, 3, 1, 3], &[1, 0xcc]);
    exchange(&mut device, 0x416, &[2, 0x4b, 3, 1, 3, 2], &[2, 0xcb, 0]);
    exchange(
        &mut device,
        0x414,
        &[2, 0x10, 5, 2, 9, 10, 0],
        &[2, 0x90, 10, 0],
    );
    device
        .on_frame(&frame(0x415, &[0x41, 8, 9, 10, 11, 12, 13, 14]))
        .unwrap();
    device.on_frame(&frame(0x415, &[0x82, 15])).unwrap();
    assert!(device.pending_tx().is_none());
    assert_eq!(device.dictionary().writes, 0);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "sequentially exercises fragmented, unfragmented, and GET-failure poll error cases in one test"
)]
fn poll_dispatch_errors_follow_vol3_empty_reply_and_keep_fragmentation_clean() {
    let mut device = online(15, 15);

    // 1. Output SET fails on fragmented produced image (> 8B): emits [0x3f] empty Poll Response,
    //    skips GET, refreshes Poll EPR, and keeps Sequence clean for the next Poll command.
    device.dictionary_mut().fail_write = true;
    device.on_time(2_020); // Refresh Poll watchdog past initial 2000ms mark via empty reply.
    device
        .on_frame(&frame(0x415, &[0x00, 1, 2, 3, 4, 5, 6, 7]))
        .unwrap();
    device
        .on_frame(&frame(0x415, &[0x41, 8, 9, 10, 11, 12, 13, 14]))
        .unwrap();
    device.on_frame(&frame(0x415, &[0x82, 15])).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x3c2, &[0x3f])));
    device.tx_result(TxOutcome::Sent);
    assert_eq!(device.pending_frame(), None);
    assert_eq!(device.dictionary().writes, 0);
    assert_eq!(device.dictionary().reads, 0);
    // Watchdog was refreshed at 2020ms (new deadline 2060ms), so 2045ms remains Established.
    device.on_time(2_045);

    // 2. Subsequent valid Poll command still produces a complete fragmented reply.
    device.dictionary_mut().fail_write = false;
    device.dictionary_mut().sample = 0x55;
    device
        .on_frame(&frame(0x415, &[0x00, 1, 2, 3, 4, 5, 6, 7]))
        .unwrap();
    device
        .on_frame(&frame(0x415, &[0x41, 8, 9, 10, 11, 12, 13, 14]))
        .unwrap();
    device.on_frame(&frame(0x415, &[0x82, 15])).unwrap();
    assert_eq!(
        device.pending_frame(),
        Some(&frame(
            0x3c2,
            &[0x00, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55]
        ))
    );
    device.tx_result(TxOutcome::Sent);
    assert_eq!(
        device.pending_frame(),
        Some(&frame(
            0x3c2,
            &[0x41, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55]
        ))
    );
    device.tx_result(TxOutcome::Sent);
    assert_eq!(device.pending_frame(), Some(&frame(0x3c2, &[0x82, 0x55])));
    device.tx_result(TxOutcome::Sent);
    assert_eq!(device.pending_frame(), None);
    assert_eq!(device.dictionary().writes, 1);
    assert_eq!(device.dictionary().reads, 1);

    // 3. Unfragmented produced image (<= 8B): SET failure emits 0-byte Poll Response (&[]) and
    //    refreshes EPR (CT31.5 Test 38); oversized frame (> limit) returns None (CT31.5 Test 39).
    let mut small = online(4, 2);
    small.dictionary_mut().fail_write = true;
    small.on_time(2_020);
    small.on_frame(&frame(0x415, &[0xff, 0xff])).unwrap();
    assert_eq!(small.pending_frame(), Some(&frame(0x3c2, &[])));
    small.tx_result(TxOutcome::Sent);
    assert_eq!(small.dictionary().reads, 0);
    // Watchdog refreshed past initial 2040ms deadline; verify Connection 2 is still Established (3).
    small.on_time(2_045);
    let mut conn_state = [0u8; 1];
    assert_eq!(
        small.dispatch(Request::get_attribute(5, 2, 1), &mut conn_state),
        Ok(1)
    );
    assert_eq!(conn_state, [3]);
    // Oversized Poll Command (3 bytes when consumed=2) is silently dropped (Malformed).
    small.on_frame(&frame(0x415, &[0xff, 0xff, 0xff])).unwrap();
    assert_eq!(small.pending_frame(), None);

    // 4. Input GET fails after valid write: must NOT emit a spurious 0-byte Poll Response,
    //    and subsequent Poll exchanges must still work cleanly.
    device.dictionary_mut().fail_read = true;
    device
        .on_frame(&frame(0x415, &[0x00, 1, 2, 3, 4, 5, 6, 7]))
        .unwrap();
    device
        .on_frame(&frame(0x415, &[0x41, 8, 9, 10, 11, 12, 13, 14]))
        .unwrap();
    device.on_frame(&frame(0x415, &[0x82, 15])).unwrap();
    assert_eq!(device.pending_frame(), None);
    device.dictionary_mut().fail_read = false;
    device.dictionary_mut().sample = 0x77;
    device
        .on_frame(&frame(0x415, &[0x00, 1, 2, 3, 4, 5, 6, 7]))
        .unwrap();
    device
        .on_frame(&frame(0x415, &[0x41, 8, 9, 10, 11, 12, 13, 14]))
        .unwrap();
    device.on_frame(&frame(0x415, &[0x82, 15])).unwrap();
    assert_eq!(
        device.pending_frame(),
        Some(&frame(
            0x3c2,
            &[0x00, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77]
        ))
    );
    device.tx_result(TxOutcome::Sent);
    assert_eq!(
        device.pending_frame(),
        Some(&frame(
            0x3c2,
            &[0x41, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77]
        ))
    );
    device.tx_result(TxOutcome::Sent);
    assert_eq!(device.pending_frame(), Some(&frame(0x3c2, &[0x82, 0x77])));
    device.tx_result(TxOutcome::Sent);

    // 5. Zero-output Poll with GET failure also emits no spurious 0-byte Poll Response.
    let mut zero_out = online(15, 0);
    zero_out.dictionary_mut().fail_read = true;
    zero_out.on_frame(&frame(0x415, &[])).unwrap();
    assert_eq!(zero_out.pending_frame(), None);
    zero_out.dictionary_mut().fail_read = false;
    zero_out.dictionary_mut().sample = 0x88;
    zero_out.on_frame(&frame(0x415, &[])).unwrap();
    assert_eq!(
        zero_out.pending_frame(),
        Some(&frame(
            0x3c2,
            &[0x00, 0x88, 0x88, 0x88, 0x88, 0x88, 0x88, 0x88]
        ))
    );
    zero_out.tx_result(TxOutcome::Sent);
    assert_eq!(
        zero_out.pending_frame(),
        Some(&frame(
            0x3c2,
            &[0x41, 0x88, 0x88, 0x88, 0x88, 0x88, 0x88, 0x88]
        ))
    );
    zero_out.tx_result(TxOutcome::Sent);
    assert_eq!(zero_out.pending_frame(), Some(&frame(0x3c2, &[0x82, 0x88])));
    zero_out.tx_result(TxOutcome::Sent);
}
