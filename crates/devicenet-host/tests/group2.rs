//! Group 2 Only predefined explicit and Poll client integration tests (`DeviceNet` Vol. 3 §3-5, §3-11, §3-14, §3-15).

use devicenet_core::{
    AssemblyEndpoint, CanFrame, CipError, ExplicitError, IoMapping, MacId, Node, ObjectDictionary,
    ObjectPath, PredefinedConnection, Request, TxCompletion, TxOutcome, protocol::AllocationChoice,
};
use devicenet_device::{Device, DeviceConfig, Identity, NetworkState};
use devicenet_host::{
    ClientError, Group2Admission, Group2Client, Group2Outcome, Group2Prequalified, Group2State,
    MessageBodyFormat, PollSizes,
};

#[derive(Default)]
struct ProcessImage {
    setpoint: u8,
    writes: u8,
    long_data: [u8; 20],
}

impl ObjectDictionary for ProcessImage {
    fn dispatch(&mut self, request: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        if request.path.class != 4 || request.path.attribute != Some(3) {
            return Err(CipError::PathDestinationUnknown.into());
        }
        match (request.service, request.path.instance, request.data) {
            (0x10, 7, &[value]) => {
                self.setpoint = value;
                self.writes += 1;
                Ok(0)
            }
            (0x0e, 2, []) => {
                let bytes = out.get_mut(..2).ok_or(CipError::ReplyDataTooLarge)?;
                bytes.copy_from_slice(&[self.writes, self.setpoint]);
                Ok(2)
            }
            (0x10, 10, data) if data.len() == 20 => {
                self.long_data.copy_from_slice(data);
                self.writes += 1;
                Ok(0)
            }
            (0x0e, 10, []) => {
                let bytes = out.get_mut(..20).ok_or(CipError::ReplyDataTooLarge)?;
                bytes.copy_from_slice(&self.long_data);
                Ok(20)
            }
            (0x10, 9, [first, rest @ ..]) if rest.len() == 11 => {
                self.setpoint = *first;
                self.writes += 1;
                Ok(0)
            }
            (0x0e, 8, []) => {
                let bytes = out.get_mut(..12).ok_or(CipError::ReplyDataTooLarge)?;
                bytes.fill(self.setpoint);
                Ok(12)
            }
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

fn frame(id: u16, bytes: &[u8]) -> CanFrame {
    CanFrame::from_raw(id, bytes).expect("test CAN frame is valid")
}

fn mapping(in_inst: u16, in_size: u16, out_inst: u16, out_size: u16) -> IoMapping {
    IoMapping::new(
        AssemblyEndpoint::new(in_inst, in_size),
        AssemblyEndpoint::new(out_inst, out_size),
    )
}

fn request(service: u8, class: u16, instance: u16, attribute: u16, data: &[u8]) -> Request<'_> {
    Request {
        service,
        path: ObjectPath {
            class,
            instance,
            attribute: Some(attribute),
        },
        data,
    }
}

fn attach() -> Group2Client {
    Group2Client::attach(
        MacId::new(1).expect("MAC 1 valid"),
        MacId::new(2).expect("MAC 2 valid"),
        MessageBodyFormat::EightEight,
    )
    .expect("attach succeeds")
}

fn send_one(node: &mut impl Node) -> CanFrame {
    let pending = node.pending_tx().expect("expected a transmit frame");
    let (token, sent) = (pending.token, *pending.frame);
    assert_eq!(
        node.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied,
        "fresh TX token must apply"
    );
    sent
}

fn transmit(source: &mut impl Node, peer: &mut impl Node) -> CanFrame {
    let sent = send_one(source);
    peer.on_frame(&sent).expect("peer accepts frame");
    sent
}

fn pump(left: &mut impl Node, right: &mut impl Node) {
    for _ in 0..64 {
        let mut progress = false;
        if left.pending_tx().is_some() {
            let f = send_one(left);
            right.on_frame(&f).expect("right accepts frame");
            progress = true;
        }
        if right.pending_tx().is_some() {
            let f = send_one(right);
            left.on_frame(&f).expect("left accepts frame");
            progress = true;
        }
        if !progress {
            return;
        }
    }
    panic!("nodes did not settle");
}

fn online_group2_peer(poll: IoMapping) -> Device<ProcessImage> {
    let identity = Identity {
        vendor_id: 0x1234,
        device_type: 3,
        product_code: 4,
        major_revision: 1,
        minor_revision: 1,
        serial_number: 123,
    };
    let mut peer: Device<_> = Device::new(
        DeviceConfig::group2_only(MacId::new(2).expect("MAC 2 valid"), identity),
        ProcessImage::default(),
    );
    peer.configure_poll(poll).expect("poll config valid");
    for deadline in [1_000, 2_000] {
        let dup = send_one(&mut peer);
        assert_eq!(dup.id().raw(), 0x417, "expected Dup-MAC check CAN ID");
        peer.on_time(deadline);
    }
    assert_eq!(
        peer.state(),
        NetworkState::Online,
        "peer must reach Online after two Dup-MAC checks"
    );
    peer
}

#[test]
fn allocation_denied_for_another_owner_cannot_trigger_a_release() {
    // Vol. 3 Ed. 1.16 §3-5.2: 0x0c/01 prevents this controller gaining ownership.
    let mut host = Group2Client::<64, 16>::allocate_prequalified(
        MacId::new(1).unwrap(),
        MacId::new(2).unwrap(),
    )
    .unwrap();
    let _ = send_one(&mut host);
    host.on_frame(&frame(0x413, &[1, 0x94, 0x0c, 1])).unwrap();
    let mut buf = [0u8; 64];
    assert_eq!(
        host.take_result(&mut buf),
        Err(ClientError::Remote(
            ExplicitError::from_codes(0x0c, 1).unwrap()
        ))
    );
    assert_eq!(host.state(), Group2State::Closed);
    assert_eq!(host.release(), Err(ClientError::NotConnected));
    assert!(
        host.pending_tx().is_none(),
        "denied allocation must not queue a release"
    );
}

#[test]
fn allocated_peer_reads_identity_configures_poll_and_exchanges_process_data() {
    // Vol. 3 Ed. 1.16 §§2-3, 3-5, 3-8, 3-11, 3-14.
    let mut peer = online_group2_peer(mapping(2, 2, 7, 1));
    let mut host = Group2Client::<64, 16>::allocate_prequalified(
        MacId::new(1).unwrap(),
        MacId::new(2).unwrap(),
    )
    .unwrap();
    host.on_time(2_000);
    assert!(
        host.explicit(request(0x0e, 1, 1, 1, &[])).is_err(),
        "explicit cannot start while allocation is pending"
    );
    assert!(
        host.poll(&[42]).is_err(),
        "poll cannot start before allocation completes"
    );
    let allocate = transmit(&mut host, &mut peer);
    assert_eq!(allocate.id().raw(), 0x416);
    assert_eq!(&allocate.data()[1..], [0x4b, 3, 1, 3, 1]);
    let allocated = transmit(&mut peer, &mut host);
    assert_eq!(allocated, frame(0x413, &[allocate.data()[0], 0xcb, 0]));
    let mut buf = [0u8; 64];
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(Group2Outcome::Allocated {
            format: MessageBodyFormat::EightEight,
            raw_format: 0,
        }))
    );
    assert!(
        host.poll(&[42]).is_err(),
        "poll requires EPR configuration first"
    );

    host.explicit(request(0x0e, 1, 1, 1, &[])).unwrap();
    let get = transmit(&mut host, &mut peer);
    assert_eq!(get.id().raw(), 0x414);
    assert_eq!(&get.data()[1..], [0x0e, 1, 1, 1]);
    let _ = transmit(&mut peer, &mut host);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(Group2Outcome::Explicit {
            service: 0x8e,
            len: 2,
        }))
    );
    assert_eq!(&buf[..2], [0x34, 0x12]);

    host.configure_poll(100).unwrap();
    let _ = transmit(&mut host, &mut peer);
    let _ = transmit(&mut peer, &mut host);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(Group2Outcome::Explicit {
            service: 0x90,
            len: 2,
        }))
    );
    assert_eq!(&buf[..2], [100, 0]);

    host.poll(&[42]).unwrap();
    assert_eq!(transmit(&mut host, &mut peer), frame(0x415, &[42]));
    assert_eq!(transmit(&mut peer, &mut host), frame(0x3c2, &[1, 42]));
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(Group2Outcome::Poll { len: 2 }))
    );
    assert_eq!(&buf[..2], [1, 42]);
    assert_eq!(peer.dictionary().writes, 1);

    // Zero-length Poll signals idle; this process image retains its last setpoint.
    host.poll(&[]).unwrap();
    let _ = transmit(&mut host, &mut peer);
    let _ = transmit(&mut peer, &mut host);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(Group2Outcome::Poll { len: 2 }))
    );
    assert_eq!(&buf[..2], [1, 42]);
    assert_eq!(peer.dictionary().writes, 1);
    assert_eq!(host.poll(&[0; 17]), Err(ClientError::TooLarge));

    host.release().unwrap();
    let _ = transmit(&mut host, &mut peer);
    let _ = transmit(&mut peer, &mut host);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(Group2Outcome::Released))
    );
    assert_eq!(host.state(), Group2State::Closed);
    assert!(
        host.explicit(request(0x0e, 1, 1, 1, &[])).is_err(),
        "closed session must reject explicit requests"
    );
}

#[test]
fn group2_client_handles_fragmented_explicit_and_fragmented_poll_end_to_end() {
    let mut peer = online_group2_peer(mapping(8, 12, 9, 12));
    let mut host = Group2Client::<64, 16>::allocate_prequalified(
        MacId::new(1).unwrap(),
        MacId::new(2).unwrap(),
    )
    .unwrap();
    pump(&mut host, &mut peer);
    let mut buf = [0u8; 64];
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(Group2Outcome::Allocated {
            format: MessageBodyFormat::EightEight,
            raw_format: 0,
        }))
    );

    // Fragmented Explicit SET (20B payload) + GET (20B reply).
    let payload: [u8; 20] = core::array::from_fn(|i| u8::try_from(i + 1).unwrap());
    host.explicit(request(0x10, 4, 10, 3, &payload)).unwrap();
    pump(&mut host, &mut peer);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(Group2Outcome::Explicit {
            service: 0x90,
            len: 0,
        }))
    );
    host.explicit(request(0x0e, 4, 10, 3, &[])).unwrap();
    pump(&mut host, &mut peer);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(Group2Outcome::Explicit {
            service: 0x8e,
            len: 20,
        }))
    );
    assert_eq!(&buf[..20], &payload);

    // Fragmented Poll I/O (12B out / 12B in).
    host.configure_poll(100).unwrap();
    pump(&mut host, &mut peer);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(Group2Outcome::Explicit {
            service: 0x90,
            len: 2,
        }))
    );
    host.set_poll_sizes(PollSizes {
        input: 12,
        output: 12,
    })
    .unwrap();
    host.poll(&[0x7a; 12]).unwrap();
    pump(&mut host, &mut peer);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(Group2Outcome::Poll { len: 12 }))
    );
    assert_eq!(&buf[..12], &[0x7a; 12]);
}

#[test]
fn group2_admission_proof_and_oversized_poll_rejection_with_real_device() {
    // Vol. 3 Ed. 1.16 §3-15.1 & §2-9.2: Group2Admission yields a compile-time proof token,
    // and learning a remote Poll size > IO_CAP rejects poll() with TooLarge instead of misparsing.
    let local = MacId::new(1).unwrap();
    let remote = MacId::new(2).unwrap();
    let mut peer = online_group2_peer(mapping(8, 12, 9, 12));

    let mut admission = Group2Admission::new(local, remote).unwrap();
    admission.on_time(2_000);
    for expected_deadline in [3_000, 4_000] {
        let open = transmit(&mut admission, &mut peer);
        assert_eq!(open.id().raw(), 0x781);
        assert!(
            peer.pending_tx().is_none(),
            "Group 2 Only peer ignores UCMM Open"
        );
        assert_eq!(admission.next_deadline(), Some(expected_deadline));
        admission.on_time(expected_deadline);
    }
    let proof = admission.take_result().unwrap().unwrap();
    assert_eq!((proof.local(), proof.remote()), (local, remote));

    // IO_CAP = 8 < remote's 12-byte fragmented Poll mapping.
    let mut host = Group2Client::<64, 8>::allocate(proof);
    let mut buf = [0u8; 64];
    pump(&mut host, &mut peer);
    assert!(
        matches!(
            host.take_result(&mut buf),
            Ok(Some(Group2Outcome::Allocated { .. }))
        ),
        "allocation must succeed with proof token"
    );

    // Query Connection 0x05/2 Attributes 7 (produced) and 8 (consumed).
    for attr in [7u16, 8u16] {
        host.explicit(Request::get_attribute(5, 2, attr)).unwrap();
        pump(&mut host, &mut peer);
        assert_eq!(
            host.take_result(&mut buf),
            Ok(Some(Group2Outcome::Explicit {
                service: 0x8e,
                len: 2,
            }))
        );
        assert_eq!(&buf[..2], &12u16.to_le_bytes());
    }

    host.configure_poll(100).unwrap();
    pump(&mut host, &mut peer);
    assert!(
        host.take_result(&mut buf).unwrap().is_some(),
        "Poll EPR write must succeed"
    );
    assert_eq!(host.state(), Group2State::Ready);
    // Remote's 12-byte Poll exceeds IO_CAP = 8 -> must fail cleanly with TooLarge.
    assert_eq!(host.poll(&[1, 2]), Err(ClientError::TooLarge));
}

#[test]
fn allocation_rejects_conflicting_choices_and_only_enables_allocated_poll() {
    // Vol. 3 §3-5.2: COS and Cyclic are mutually exclusive. Standalone ACK
    // suppression must never be sent. An explicit-only set is already usable.
    let proof = Group2Prequalified::assume(MacId::new(1).unwrap(), MacId::new(2).unwrap()).unwrap();
    for invalid in [AllocationChoice::EVENT_MASK, AllocationChoice::ACK_SUPPRESS] {
        assert!(
            matches!(
                Group2Client::<16, 8>::allocate_set(
                    proof.clone(),
                    AllocationChoice::EXPLICIT | invalid
                ),
                Err(ClientError::InvalidRequest)
            ),
            "invalid allocation must fail before transmission"
        );
    }
    let mut host = Group2Client::<16, 8>::allocate_set(proof, AllocationChoice::EXPLICIT).unwrap();
    assert_eq!(send_one(&mut host), frame(0x416, &[1, 0x4b, 3, 1, 1, 1]));
    host.on_frame(&frame(0x413, &[1, 0xcb, 0])).unwrap();
    host.take_result(&mut []).unwrap();
    assert_eq!(host.state(), Group2State::Ready);
    assert_eq!(host.configure_poll(10), Err(ClientError::NotConnected));
    assert_eq!(host.poll(&[]), Err(ClientError::NotConnected));
    host.explicit(Request::get_attribute(1, 1, 1)).unwrap();
    assert_eq!(send_one(&mut host).id().raw(), 0x414);
}

#[test]
fn poll_requires_epr_uint_and_keeps_sizes_fixed_until_the_response() {
    let mut host = Group2Client::<16, 8>::allocate_prequalified(
        MacId::new(1).unwrap(),
        MacId::new(2).unwrap(),
    )
    .unwrap();
    send_one(&mut host);
    host.on_frame(&frame(0x413, &[1, 0xcb, 0])).unwrap();
    host.take_result(&mut []).unwrap();
    host.configure_poll(10).unwrap();
    let header = send_one(&mut host).data()[0];
    host.on_frame(&frame(0x413, &[header, 0x90])).unwrap();
    assert_eq!(
        host.take_result(&mut []),
        Err(ClientError::MalformedResponse)
    );
    assert_eq!(host.state(), Group2State::ConfiguringPoll);
    host.configure_poll(10).unwrap();
    let header = send_one(&mut host).data()[0];
    host.on_frame(&frame(0x413, &[header, 0x90, 12, 0]))
        .unwrap();
    host.take_result(&mut [0; 2]).unwrap();
    host.poll(&[]).unwrap();
    send_one(&mut host);
    assert_eq!(
        host.set_poll_sizes(PollSizes::default()),
        Err(ClientError::Busy)
    );
    host.on_frame(&frame(0x3c2, &[1])).unwrap();
    assert_eq!(
        host.take_result(&mut [0]),
        Ok(Some(Group2Outcome::Poll { len: 1 }))
    );
}

#[test]
fn lost_link_with_duplicate_ack_pending_preserves_one_completed_response() {
    let mut host = attach();
    host.explicit(Request::get_attribute(1, 1, 7)).unwrap();
    let hdr = send_one(&mut host).data()[0] | 0x80;
    host.on_frame(&frame(0x413, &[hdr, 0, 0x8e, 6, 1, 2, 3, 4]))
        .unwrap();
    send_one(&mut host);
    let last = frame(0x413, &[hdr, 0x81, 5, 6]);
    host.on_frame(&last).unwrap();
    send_one(&mut host);
    host.on_frame(&last).unwrap();
    let token = host.pending_tx().unwrap().token;
    host.link_lost();
    assert_eq!(
        host.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Stale
    );
    assert_eq!(host.state(), Group2State::Closed);
    let mut buf = [0; 7];
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(Group2Outcome::Explicit {
            service: 0x8e,
            len: 7
        }))
    );
    assert_eq!(buf, [6, 1, 2, 3, 4, 5, 6]);
    assert_eq!(host.take_result(&mut buf), Ok(None));
}

#[test]
fn rejected_request_does_not_reuse_last_wire_xid() {
    let mut host = attach();
    let read = Request::get_attribute(1, 1, 1);
    host.explicit(read).unwrap();
    let first = send_one(&mut host);
    let previous = frame(0x413, &[first.data()[0], 0x8e, 1, 0]);
    host.on_frame(&previous).unwrap();
    host.take_result(&mut [0; 2]).unwrap();
    assert_eq!(
        host.explicit(Request::set_attribute(4, 1, 3, &[0; 128])),
        Err(ClientError::TooLarge)
    );
    host.explicit(read).unwrap();
    let second = send_one(&mut host);
    assert_eq!(first.data()[0] ^ second.data()[0], 0x40);
    host.on_frame(&previous).unwrap();
    assert_eq!(host.take_result(&mut [0; 2]), Ok(None));
}

#[test]
fn explicit_filters_echo_wrong_target_and_stale_xid_and_preserves_remote_error() {
    // Vol. 3 Ed. 1.16 §§2-7.1.1 and 2-7.3.4.
    let mut host = attach();
    host.explicit(request(0x0e, 1, 1, 3, &[])).unwrap();
    let sent = send_one(&mut host);
    let header = sent.data()[0];
    host.on_frame(&sent).unwrap();
    for unrelated in [
        frame(0x41b, &[header, 0x8e]),
        frame(0x413, &[header ^ 0x40, 0x8e]),
        frame(0x413, &[header ^ 1, 0x8e]),
        frame(0x413, &[header, 0x90]),
    ] {
        host.on_frame(&unrelated).unwrap();
    }
    let mut buf = [0u8; 64];
    assert_eq!(host.take_result(&mut buf), Ok(None));
    host.on_frame(&frame(0x413, &[header, 0x94, 0x0c, 0x01]))
        .unwrap();
    assert_eq!(
        host.take_result(&mut buf),
        Err(ClientError::Remote(
            ExplicitError::from_codes(0x0c, 1).unwrap()
        ))
    );
}

#[test]
fn busy_driver_preserves_the_single_frame_and_defers_timeout_until_transmitted() {
    // Vol. 3 Ed. 1.16 §2-7 and §2-10.1. Do not replay a timed-out write.
    let mut host = attach();
    let write = request(0x10, 4, 7, 3, &[99]);
    host.explicit(write).unwrap();
    assert_eq!(host.explicit(write), Err(ClientError::Busy));
    let pending = host.pending_tx().unwrap();
    let (token, queued) = (pending.token, *pending.frame);
    assert_eq!(
        host.complete_tx(token, TxOutcome::Retry),
        TxCompletion::Applied
    );
    host.on_time(20_000);
    assert_eq!(host.pending_frame().copied(), Some(queued));
    assert!(
        host.next_deadline().is_none(),
        "response timer must not arm before TX confirmation"
    );
    assert_eq!(
        host.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied
    );
    assert_eq!(host.next_deadline(), Some(21_000));
    host.on_time(20_999);
    let mut buf = [0u8; 64];
    assert_eq!(host.take_result(&mut buf), Ok(None));
    host.on_time(21_000);
    assert_eq!(host.take_result(&mut buf), Err(ClientError::Timeout));
    assert!(
        host.explicit(write).is_err(),
        "uncertain session must reject new explicit requests"
    );
    host.on_frame(&frame(0x413, &[queued.data()[0], 0x90]))
        .unwrap();
    assert_eq!(host.take_result(&mut buf), Ok(None));
}

#[test]
fn negotiated_message_format_sets_the_class_and_instance_widths() {
    // Vol. 3 Ed. 1.16 Table 2-7.4 and §2-7.3.1.
    for (format, class, instance, path) in [
        (MessageBodyFormat::EightEight, 0x34, 0x78, &[0x34, 0x78][..]),
        (
            MessageBodyFormat::EightSixteen,
            0x34,
            0x5678,
            &[0x34, 0x78, 0x56],
        ),
        (
            MessageBodyFormat::SixteenSixteen,
            0x1234,
            0x5678,
            &[0x34, 0x12, 0x78, 0x56],
        ),
        (
            MessageBodyFormat::SixteenEight,
            0x1234,
            0x78,
            &[0x34, 0x12, 0x78],
        ),
    ] {
        let mut host =
            Group2Client::<64, 16>::attach(MacId::new(1).unwrap(), MacId::new(2).unwrap(), format)
                .unwrap();
        host.explicit(request(0x0e, class, instance, 3, &[]))
            .unwrap();
        let data = host.pending_frame().unwrap().data();
        assert_eq!(data[1], 0x0e);
        assert_eq!(&data[2..data.len() - 1], path);
        assert_eq!(data.last(), Some(&3));
    }
}

#[test]
fn allocation_retries_once_and_never_allows_poll_on_silence() {
    // Vol. 3 Ed. 1.16 §3-15.1 step 5.
    let mut host = Group2Client::<64, 16>::allocate_prequalified(
        MacId::new(1).unwrap(),
        MacId::new(2).unwrap(),
    )
    .unwrap();
    let allocate = send_one(&mut host);
    host.on_time(1_000);
    assert_eq!(host.pending_frame().copied(), Some(allocate));
    let mut buf = [0u8; 64];
    assert_eq!(host.take_result(&mut buf), Ok(None));
    let _ = send_one(&mut host);
    host.on_time(2_000);
    assert_eq!(host.take_result(&mut buf), Err(ClientError::Timeout));
    assert_eq!(host.state(), Group2State::Uncertain);
    assert_eq!(host.poll(&[42]), Err(ClientError::NotConnected));
}

#[test]
fn release_master_slave_with_cos_and_cyclic_ack_suppress_succeeds_against_real_device() {
    // Vol. 3 Ed. 1.16 §3-5.3.1 Table 3-5.5: reserved bit 6 (ACK_SUPPRESS) must be 0 in 0x4C.
    for (conn_kind, choice) in [
        (
            PredefinedConnection::ChangeOfState,
            AllocationChoice::EXPLICIT
                .union(AllocationChoice::COS)
                .union(AllocationChoice::ACK_SUPPRESS),
        ),
        (
            PredefinedConnection::Cyclic,
            AllocationChoice::EXPLICIT
                .union(AllocationChoice::CYCLIC)
                .union(AllocationChoice::ACK_SUPPRESS),
        ),
    ] {
        let local = MacId::new(1).unwrap();
        let remote = MacId::new(2).unwrap();
        let identity = Identity {
            vendor_id: 0x1234,
            device_type: 3,
            product_code: 4,
            major_revision: 1,
            minor_revision: 1,
            serial_number: 123,
        };
        let mut peer: Device<_> = Device::new(
            DeviceConfig::group2_only(remote, identity),
            ProcessImage::default(),
        );
        peer.configure_predefined(conn_kind, mapping(2, 2, 7, 1))
            .expect("COS/Cyclic mapping valid");
        for deadline in [1_000, 2_000] {
            let _ = send_one(&mut peer);
            peer.on_time(deadline);
        }
        assert_eq!(peer.state(), NetworkState::Online);

        let proof = Group2Prequalified::assume(local, remote).unwrap();
        let mut host = Group2Client::<64, 16>::allocate_set(proof, choice).unwrap();
        let mut buf = [0u8; 64];
        pump(&mut host, &mut peer);
        assert!(matches!(
            host.take_result(&mut buf),
            Ok(Some(Group2Outcome::Allocated { .. }))
        ));

        host.release().unwrap();
        let rel = host.pending_tx().unwrap().frame;
        assert_eq!(rel.data()[1], 0x4c);
        assert_eq!(rel.data()[4] & AllocationChoice::ACK_SUPPRESS.bits(), 0);
        pump(&mut host, &mut peer);
        assert_eq!(
            host.take_result(&mut buf),
            Ok(Some(Group2Outcome::Released))
        );
        assert_eq!(host.state(), Group2State::Closed);
    }
}
