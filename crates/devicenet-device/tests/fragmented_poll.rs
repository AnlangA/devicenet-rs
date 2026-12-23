//! Fragmented Polled I/O integration tests (`DeviceNet` Vol. 3 Ed. 1.16 §§2-9.2, 3-8.2, 3-11.1/2).
#![cfg(all(feature = "poll", feature = "group2-only"))]

use devicenet_core::{
    AssemblyEndpoint, CanFrame, CanId, CipError, ExplicitError, IoFragmenter, IoMapping, MacId,
    ObjectDictionary, ObjectPath, Request, TxOutcome,
};
use devicenet_device::{Device, DeviceConfig, Identity, NoStorage, ReceiveBusy};

#[derive(Default)]
struct Process {
    sample: u8,
    reported_len: Option<usize>,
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
                Ok(self.reported_len.unwrap_or(out.len()))
            }
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

fn frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::from_raw(id, data).expect("valid test CAN frame")
}

fn configuring(input_size: u8, output_size: u8) -> Device<Process> {
    configuring_with(Process::default(), input_size, output_size)
}

fn configuring_with<D: ObjectDictionary, const N: usize>(
    process: D,
    input_size: u8,
    output_size: u8,
) -> Device<D, NoStorage, 64, N> {
    let mut device = Device::new(
        DeviceConfig::group2_only(
            MacId::new(2).expect("valid MAC ID"),
            Identity {
                vendor_id: 1,
                device_type: 1,
                serial_number: 1,
                major_revision: 1,
                minor_revision: 1,
                product_code: 1,
            },
        ),
        process,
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
    device
}

fn online(input_size: u8, output_size: u8) -> Device<Process> {
    let mut device = configuring(input_size, output_size);
    exchange(
        &mut device,
        0x414,
        &[1, 0x10, 5, 2, 9, 10, 0],
        &[1, 0x90, 10, 0],
    );
    device
}

fn exchange<D: ObjectDictionary, const N: usize>(
    device: &mut Device<D, NoStorage, 64, N>,
    id: u16,
    data: &[u8],
    expected: &[u8],
) {
    device.on_frame(&frame(id, data)).expect("frame accepted");
    assert_eq!(
        device.pending_frame(),
        Some(&frame(0x413, expected)),
        "expected explicit response frame on 0x413"
    );
    device.tx_result(TxOutcome::Sent);
}

#[derive(Default)]
struct SnapshotProbe {
    reads: usize,
    writes: u8,
    command_len: usize,
}

impl ObjectDictionary for SnapshotProbe {
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        if req == Request::get_attribute(4, 8, 3) {
            self.reads += 1;
            out.fill(0x42 + self.writes);
            return Ok(out.len());
        }
        if req == Request::set_attribute(4, 9, 3, req.data)
            && req.data.len() == self.command_len
            && req
                .data
                .iter()
                .copied()
                .eq((0..=255).take(self.command_len))
        {
            self.writes += 1;
            return Ok(0);
        }
        Err(CipError::InvalidAttributeValue.into())
    }
}

#[test]
fn fragmented_commands_and_frozen_responses_survive_all_buffer_boundaries() {
    // Vol. 1 §§3-4.5.3.2–3: Class 2 replies with the pre-write state,
    // Class 3 with the post-write state. Exercise both at the FFI size.
    for (trigger, value) in [(0x82, 0x42), (0x83, 0x43)] {
        for (input, output) in [
            (4, 9),
            (128, 127),
            (128, 128),
            (4, 255),
            (32, 255),
            (33, 255),
            (255, 32),
            (255, 33),
            (255, 255),
        ] {
            let probe = SnapshotProbe {
                command_len: usize::from(output),
                ..SnapshotProbe::default()
            };
            let mut device = configuring_with::<_, 255>(probe, input, output);
            exchange(&mut device, 0x414, &[1, 0x10, 5, 2, 3, trigger], &[1, 0x90]);
            exchange(
                &mut device,
                0x414,
                &[1, 0x10, 5, 2, 9, 10, 0],
                &[1, 0x90, 10, 0],
            );
            let data: Vec<_> = (0..output).collect();
            let mut frames = IoFragmenter::new();
            let request_id = CanId::new(0x415).unwrap();
            while let Some(command) = frames.next_frame(request_id, &data).unwrap() {
                device.on_frame(&command).unwrap();
            }
            let expected = vec![value; usize::from(input)];
            if input <= 8 {
                assert_eq!(device.pending_frame(), Some(&frame(0x3c2, &expected)));
                device.tx_result(TxOutcome::Sent);
            } else {
                let mut reply = IoFragmenter::new();
                let response_id = CanId::new(0x3c2).unwrap();
                while let Some(fragment) = reply.next_frame(response_id, &expected).unwrap() {
                    device.tx_result(TxOutcome::Retry);
                    assert_eq!(device.pending_frame(), Some(&fragment));
                    device.tx_result(TxOutcome::Sent);
                }
            }
            assert!(device.pending_frame().is_none());
            assert_eq!(device.dictionary().writes, 1);
            assert_eq!(device.dictionary().reads, 1);
        }
    }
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
                minor_revision: 1,
                product_code: 1,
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
fn poll_uses_the_actual_length_but_fragments_by_connection_size() {
    // Vol. 1 §3-4.5.7 and Vol. 3 §2-9.2. A short dynamic sample is valid.
    for trigger in [0x82, 0x83] {
        for size in [8, 9] {
            let mut dev = configuring(size, 0);
            exchange(&mut dev, 0x414, &[1, 0x10, 5, 2, 3, trigger], &[1, 0x90]);
            exchange(
                &mut dev,
                0x414,
                &[1, 0x10, 5, 2, 9, 10, 0],
                &[1, 0x90, 10, 0],
            );
            dev.dictionary_mut().sample = 0xa5;
            for len in [3, 0, usize::MAX, 1] {
                dev.dictionary_mut().reported_len = Some(len);
                dev.on_frame(&frame(0x415, &[])).unwrap();
                let mut expected = if size > 8 { vec![0x3f] } else { vec![] };
                if len <= usize::from(size) {
                    expected.extend_from_slice(&[0xa5; 3][..len]);
                }
                assert_eq!(dev.pending_frame(), Some(&frame(0x3c2, &expected)));
                dev.tx_result(TxOutcome::Sent);
                assert!(dev.pending_frame().is_none());
            }
        }
    }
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

    // 4. Vol. 1 §3-4.5.3.3 and Vol. 3 §3-11.2. A valid write requires
    //    production even when no valid input data is available.
    device.dictionary_mut().fail_read = true;
    device
        .on_frame(&frame(0x415, &[0x00, 1, 2, 3, 4, 5, 6, 7]))
        .unwrap();
    device
        .on_frame(&frame(0x415, &[0x41, 8, 9, 10, 11, 12, 13, 14]))
        .unwrap();
    device.on_frame(&frame(0x415, &[0x82, 15])).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x3c2, &[0x3f])));
    device.tx_result(TxOutcome::Sent);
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

    // 5. An idle command also triggers a no-data response if GET fails.
    let mut zero_out = online(15, 0);
    zero_out.dictionary_mut().fail_read = true;
    zero_out.on_frame(&frame(0x415, &[])).unwrap();
    assert_eq!(zero_out.pending_frame(), Some(&frame(0x3c2, &[0x3f])));
    zero_out.tx_result(TxOutcome::Sent);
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

#[test]
fn class_two_freezes_the_input_even_if_the_application_rejects_the_command() {
    // Vol. 1 §3-4.5.3.2, Vol. 3 §3-2.1. No 16-bit sequence count on DeviceNet.
    let mut device = configuring(9, 9);
    exchange(&mut device, 0x414, &[1, 0x10, 5, 2, 3, 0x82], &[1, 0x90]);
    exchange(
        &mut device,
        0x414,
        &[1, 0x10, 5, 2, 9, 10, 0],
        &[1, 0x90, 10, 0],
    );
    for fail_write in [true, false] {
        device.dictionary_mut().fail_write = fail_write;
        device.dictionary_mut().sample = 0x42;
        device
            .on_frame(&frame(0x415, &[0, 1, 2, 3, 4, 5, 6, 7]))
            .unwrap();
        assert!(device.pending_frame().is_none());
        device.on_frame(&frame(0x415, &[0x81, 8, 9])).unwrap();
        device.dictionary_mut().sample = 0x99;
        assert_eq!(
            device.pending_frame(),
            Some(&frame(
                0x3c2,
                &[0, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42]
            ))
        );
        device.tx_result(TxOutcome::Sent);
        assert_eq!(
            device.pending_frame(),
            Some(&frame(0x3c2, &[0x81, 0x42, 0x42]))
        );
        device.tx_result(TxOutcome::Sent);
        assert_eq!(device.dictionary().writes, usize::from(!fail_write));
    }
    assert_eq!(
        &device.dictionary().output[..9],
        &[1, 2, 3, 4, 5, 6, 7, 8, 9]
    );
}

#[test]
fn complete_consumption_refreshes_the_watchdog_even_when_input_is_unavailable() {
    // Vol. 1 table 3-4.23 notes 2 and 3. Incomplete fragments never refresh it.
    let mut device = online(4, 9);
    device.dictionary_mut().fail_read = true;
    device.on_frame(&frame(0x415, &[0x3f])).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x3c2, &[])));
    device.tx_result(TxOutcome::Sent);
    assert_eq!(device.next_deadline(), Some(2_040));
    device.on_time(2_030);
    device
        .on_frame(&frame(0x415, &[0, 1, 2, 3, 4, 5, 6, 7]))
        .unwrap();
    assert_eq!(device.next_deadline(), Some(2_040));
    device.on_frame(&frame(0x415, &[0x81, 8, 9])).unwrap();
    assert_eq!(device.pending_frame(), Some(&frame(0x3c2, &[])));
    device.tx_result(TxOutcome::Sent);
    assert_eq!(device.next_deadline(), Some(2_070));
    device.on_time(2_070);
    let mut state = [0];
    assert_eq!(
        device.dispatch(Request::get_attribute(5, 2, 1), &mut state),
        Ok(1)
    );
    assert_eq!(state, [4]);
}
