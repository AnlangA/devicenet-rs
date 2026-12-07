//! Integration tests for unacknowledged I/O fragmentation (Vol. 3 Ed. 1.16 §2-9.2).

// Volume 3 Ed. 1.16 §2-9.2, figures 2-9.4 and 2-9.6 and tables 2-9.2/3.
use devicenet_core::{CanFrame, CanId, IoFragmentError, IoFragmenter, IoReassembly};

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
