//! Integration tests for unacknowledged I/O fragmentation (Vol. 3 Ed. 1.16 §2-9.2).

// Volume 3 Ed. 1.16 §2-9.2, figures 2-9.4 and 2-9.6 and tables 2-9.2/3.
use devicenet_core::{CanFrame, CanId, IoFragmentError, IoFragmentRx, IoFragmenter, IoReassembly};

const IO_ID: CanId = CanId::new(0x20a).expect("valid 11-bit test CAN ID");

fn frame(bytes: &[u8]) -> CanFrame {
    CanFrame::new(IO_ID, bytes).expect("valid test CAN frame")
}

#[test]
fn fifteen_bytes_and_the_single_fragment_marker() {
    let data = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    let mut tx = IoFragmenter::new();
    let mut rx = IoReassembly::default();
    let mut image = [0; 15];
    let first = tx.next_frame(IO_ID, &data).unwrap().unwrap();
    assert_eq!(first, frame(&[0, 1, 2, 3, 4, 5, 6, 7]));
    assert!(rx.receive(&first, &mut image).is_none());
    let middle = tx.next_frame(IO_ID, &data).unwrap().unwrap();
    assert_eq!(middle, frame(&[0x41, 8, 9, 10, 11, 12, 13, 14]));
    assert!(rx.receive(&middle, &mut image).is_none());
    let last = tx.next_frame(IO_ID, &data).unwrap().unwrap();
    assert_eq!(last, frame(&[0x82, 15]));
    assert_eq!(rx.receive(&last, &mut image), Some(&data[..]));
    assert_eq!(tx.next_frame(IO_ID, &data), Ok(None));
    assert!(rx.receive(&last, &mut image).is_none());

    for small in [&[][..], &[8, 9, 10], &[0u8; 7]] {
        let packet = IoFragmenter::new()
            .next_frame(IO_ID, small)
            .unwrap()
            .unwrap();
        assert_eq!(packet.data()[0], 0x3f);
        assert_eq!(rx.receive(&packet, &mut image), Some(small));
    }

    let oversized = vec![0u8; usize::from(u16::MAX) + 1];
    assert_eq!(
        IoFragmenter::new().next_frame(IO_ID, &oversized),
        Err(IoFragmentError::SnapshotTooLong {
            len: usize::from(u16::MAX) + 1
        })
    );
}

#[test]
fn wrong_sequence_overflow_and_unexpected_ack_discard_the_partial_image() {
    let mut rx = IoReassembly::default();
    let mut buffer = [0; 9];
    let first = frame(&[0, 1, 2, 3, 4, 5, 6, 7]);
    for invalid in [frame(&[0x42]), frame(&[0xc1]), frame(&[0x81, 8, 9, 10])] {
        assert!(rx.receive(&first, &mut buffer).is_none());
        assert!(rx.receive(&invalid, &mut buffer).is_none());
        assert!(rx.receive(&frame(&[0x81, 8, 9]), &mut buffer).is_none());
    }
    assert!(rx.receive(&first, &mut buffer).is_none());
    assert_eq!(
        rx.receive(&frame(&[0x3f, 42]), &mut buffer),
        Some(&[42][..])
    );
    assert!(rx.receive(&frame(&[0x81, 8, 9]), &mut buffer).is_none());
}

#[test]
fn every_io_control_byte_follows_the_initial_and_receiving_state_matrices() {
    // Vol. 3 Table 2-9.3. A nonempty payload ensures a rejection is due to
    // the type/count itself, not an empty intermediate fragment.
    let mut image = [0; 12];
    for control in 0..=u8::MAX {
        let part = frame(&[control, 2]);
        let mut rx = IoReassembly::new();
        let initial = rx.receive_checked(&part, &mut image);
        match control {
            0 => assert_eq!(initial, IoFragmentRx::Progress),
            0x3f => assert_eq!(initial, IoFragmentRx::Complete(&[2])),
            _ => assert_eq!(initial, IoFragmentRx::Error),
        }
        assert_eq!(
            rx.receive_checked(&frame(&[0, 1]), &mut image),
            IoFragmentRx::Progress
        );
        let next = rx.receive_checked(&part, &mut image);
        match control {
            0 | 0x41 => assert_eq!(next, IoFragmentRx::Progress),
            0x3f => assert_eq!(next, IoFragmentRx::Complete(&[2])),
            0x81 => assert_eq!(next, IoFragmentRx::Complete(&[1, 2])),
            _ => assert_eq!(next, IoFragmentRx::Error),
        }
        let last = if control == 0x41 { 0x82 } else { 0x81 };
        let tail = rx.receive_checked(&frame(&[last, 3]), &mut image);
        match control {
            0 => assert_eq!(tail, IoFragmentRx::Complete(&[2, 3])),
            0x41 => assert_eq!(tail, IoFragmentRx::Complete(&[1, 2, 3])),
            _ => assert_eq!(tail, IoFragmentRx::Error),
        }
    }
}

#[test]
fn the_six_bit_fragment_count_wraps_without_restarting_the_message() {
    let original = [0x5a; 456];
    let mut saved = [0; 456];
    let mut tx = IoFragmenter::new();
    let mut rx = IoReassembly::default();
    let id = CanId::new(0x100).unwrap();
    let mut count = 0;
    while let Some(fragment) = tx.next_frame(id, &original).unwrap() {
        assert_eq!(fragment.data()[0] & 0x3f, count & 0x3f);
        if let Some(reassembled) = rx.receive(&fragment, &mut saved) {
            assert_eq!(reassembled, original);
            assert_eq!(count, 65);
        }
        count += 1;
    }
    assert_eq!(count, 66);
}

#[test]
fn connection_size_limit_is_enforced_even_with_extra_receive_storage() {
    let len = usize::from(u16::MAX);
    let source = vec![0x55; len];
    let mut image = vec![0; len + 1];
    let mut tx = IoFragmenter::default();
    let mut rx = IoReassembly::new();
    let mut oversized = IoReassembly::new();
    let mut extra = vec![0; len + 1];
    let mut delivered = false;
    while let Some(part) = tx.next_frame(IO_ID, &source).unwrap() {
        if let IoFragmentRx::Complete(bytes) = rx.receive_checked(&part, &mut image) {
            assert_eq!(bytes, source);
            delivered = true;
            // Only one byte remains at 65535, so a second would overflow the
            // connection size even if enough local storage is available.
            let invalid = frame(&[part.data()[0], 0x55, 0x55]);
            assert_eq!(
                oversized.receive_checked(&invalid, &mut extra),
                IoFragmentRx::Error
            );
            assert_eq!(
                oversized.receive_checked(&part, &mut extra),
                IoFragmentRx::Error
            );
        } else {
            assert_eq!(
                oversized.receive_checked(&part, &mut extra),
                IoFragmentRx::Progress
            );
        }
    }
    assert!(delivered, "maximum-length I/O production must be delivered");
}

#[test]
fn single_fragment_accepts_zero_to_seven_bytes_while_empty_multi_fragments_fail() {
    // Vol. 3 Ed. 1.16 Table 2-9.1 Note 1, Fig. 2-9.6 & DeviceNet_PCTS §2.0.2 Steps 36–37.
    let mut rx = IoReassembly::default();
    let mut image = [0u8; 16];
    for len in 0..=7usize {
        let mut raw = [0x3F; 8];
        for (i, slot) in raw[1..=len].iter_mut().enumerate() {
            *slot = u8::try_from(i + 1).expect("len <= 7");
        }
        let pkt = frame(&raw[..=len]);
        assert_eq!(
            rx.receive_checked(&pkt, &mut image),
            IoFragmentRx::Complete(&raw[1..=len])
        );
    }

    // Empty payloads on multi-fragment headers (FIRST/MIDDLE/LAST) must fail and reset.
    for empty_hdr in [0x00u8, 0x41, 0x81] {
        assert_eq!(
            rx.receive_checked(&frame(&[0x00, 1, 2, 3, 4, 5, 6, 7]), &mut image),
            IoFragmentRx::Progress
        );
        assert_eq!(
            rx.receive_checked(&frame(&[empty_hdr]), &mut image),
            IoFragmentRx::Error
        );
        // Prior partial sequence was discarded, so a lone LAST frame must also fail.
        assert_eq!(
            rx.receive_checked(&frame(&[0x81, 8, 9]), &mut image),
            IoFragmentRx::Error
        );
    }
}
