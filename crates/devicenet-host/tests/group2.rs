use devicenet_core::{
    CanFrame, CipError, MacId, Node, ObjectDictionary, ObjectPath, Request, TxOutcome,
};
use devicenet_device::{Device, DeviceConfig, Identity, NetworkState, PollConfig};
use devicenet_host::{ClientError, ClientResponse, Group2Client, Group2State, MessageBodyFormat};

#[derive(Default)]
struct ProcessImage {
    setpoint: u8,
    writes: u8,
    long_data: [u8; 20],
}

impl ObjectDictionary for ProcessImage {
    fn dispatch(&mut self, request: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
        if request.path.class != 4 || request.path.attribute != Some(3) {
            return Err(CipError::PathDestinationUnknown);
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
            (0x10, 9, data) if data.len() == 12 => {
                self.setpoint = data[0];
                self.writes += 1;
                Ok(0)
            }
            (0x0e, 8, []) => {
                let bytes = out.get_mut(..12).ok_or(CipError::ReplyDataTooLarge)?;
                bytes.fill(self.setpoint);
                Ok(12)
            }
            _ => Err(CipError::PathDestinationUnknown),
        }
    }
}

fn frame(id: u16, bytes: &[u8]) -> CanFrame {
    CanFrame::new(id, bytes).unwrap()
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
    Group2Client::<64, 16>::attach(
        MacId::new(1).unwrap(),
        MacId::new(2).unwrap(),
        MessageBodyFormat::EightEight,
    )
    .unwrap()
}

#[test]
fn allocation_denied_for_another_owner_cannot_trigger_a_release() {
    // Vol. 3 Ed. 1.16 §3-5.2: 0x0c/01 prevents this controller gaining ownership.
    let mut host = Group2Client::<64, 16>::allocate_prequalified(
        MacId::new(1).unwrap(),
        MacId::new(2).unwrap(),
    )
    .unwrap();
    host.tx_result(TxOutcome::Sent);
    host.on_frame(&frame(0x413, &[1, 0x94, 0x0c, 1])).unwrap();
    let mut buf = [0u8; 64];
    assert_eq!(
        host.take_result(&mut buf),
        Err(ClientError::Remote {
            general: 0x0c,
            additional: 1
        })
    );
    assert_eq!(host.state(), Group2State::Closed);
    assert_eq!(host.release(), Err(ClientError::NotConnected));
    assert!(host.pending_tx().is_none());
}

fn transmit(source: &mut impl Node, peer: &mut impl Node) -> CanFrame {
    let sent = *source.pending_tx().expect("expected a transmit frame");
    source.tx_result(TxOutcome::Sent);
    peer.on_frame(&sent).unwrap();
    sent
}

fn pump(left: &mut impl Node, right: &mut impl Node) {
    for _ in 0..64 {
        let mut progress = false;
        if let Some(f) = left.pending_tx().copied() {
            left.tx_result(TxOutcome::Sent);
            right.on_frame(&f).unwrap();
            progress = true;
        }
        if let Some(f) = right.pending_tx().copied() {
            right.tx_result(TxOutcome::Sent);
            left.on_frame(&f).unwrap();
            progress = true;
        }
        if !progress {
            return;
        }
    }
    panic!("nodes did not settle");
}

#[test]
fn allocated_peer_reads_identity_configures_poll_and_exchanges_process_data() {
    // Vol. 3 Ed. 1.16 §§2-3, 3-5, 3-8, 3-11, 3-14.
    let identity = Identity {
        vendor_id: 0x1234,
        device_type: 3,
        product_code: 4,
        major_revision: 1,
        minor_revision: 0,
        serial_number: 123,
    };
    let mut peer: Device<_> = Device::new(
        DeviceConfig::group2_only(MacId::new(2).unwrap(), identity),
        ProcessImage::default(),
    );
    peer.configure_poll(PollConfig {
        input_instance: 2,
        input_size: 2,
        output_instance: 7,
        output_size: 1,
    })
    .unwrap();
    for deadline in [1_000, 2_000] {
        assert_eq!(peer.pending_tx().unwrap().id(), 0x417);
        peer.tx_result(TxOutcome::Sent);
        peer.on_time(deadline);
    }
    assert_eq!(peer.state(), NetworkState::Online);

    // This fixture supplies an admitted host and a known Group 2 Only peer.
    let mut host = Group2Client::<64, 16>::allocate_prequalified(
        MacId::new(1).unwrap(),
        MacId::new(2).unwrap(),
    )
    .unwrap();
    host.on_time(2_000);
    assert!(host.explicit(request(0x0e, 1, 1, 1, &[])).is_err());
    assert!(host.poll(&[42]).is_err());
    let allocate = transmit(&mut host, &mut peer);
    assert_eq!(allocate.id(), 0x416);
    assert_eq!(&allocate.data()[1..], [0x4b, 3, 1, 3, 1]);
    let allocated = transmit(&mut peer, &mut host);
    assert_eq!(allocated, frame(0x413, &[allocate.data()[0], 0xcb, 0]));
    let mut buf = [0u8; 64];
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(ClientResponse {
            service: 0xcb,
            len: 1,
            instance: 1,
        }))
    );
    assert_eq!(buf[0], 0);
    assert!(host.poll(&[42]).is_err());

    host.explicit(request(0x0e, 1, 1, 1, &[])).unwrap();
    let get = transmit(&mut host, &mut peer);
    assert_eq!(get.id(), 0x414);
    assert_eq!(&get.data()[1..], [0x0e, 1, 1, 1]);
    transmit(&mut peer, &mut host);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(ClientResponse {
            service: 0x8e,
            len: 2,
            instance: 1,
        }))
    );
    assert_eq!(&buf[..2], [0x34, 0x12]);

    host.configure_poll(100).unwrap();
    transmit(&mut host, &mut peer);
    transmit(&mut peer, &mut host);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(ClientResponse {
            service: 0x90,
            len: 2,
            instance: 1,
        }))
    );
    assert_eq!(&buf[..2], [100, 0]);

    host.poll(&[42]).unwrap();
    assert_eq!(transmit(&mut host, &mut peer), frame(0x415, &[42]));
    assert_eq!(transmit(&mut peer, &mut host), frame(0x3c2, &[1, 42]));
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(ClientResponse {
            service: 0,
            len: 2,
            instance: 2,
        }))
    );
    assert_eq!(&buf[..2], [1, 42]);
    assert_eq!(peer.dictionary().writes, 1);

    // The zero-length Poll signals idle. This process image retains its value.
    host.poll(&[]).unwrap();
    transmit(&mut host, &mut peer);
    transmit(&mut peer, &mut host);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(ClientResponse {
            service: 0,
            len: 2,
            instance: 2,
        }))
    );
    assert_eq!(&buf[..2], [1, 42]);
    assert_eq!(peer.dictionary().writes, 1);
    assert_eq!(host.poll(&[0; 17]), Err(ClientError::TooLarge));

    host.release().unwrap();
    transmit(&mut host, &mut peer);
    transmit(&mut peer, &mut host);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(ClientResponse {
            service: 0xcc,
            len: 0,
            instance: 1,
        }))
    );
    assert_eq!(host.state(), Group2State::Closed);
    assert!(host.explicit(request(0x0e, 1, 1, 1, &[])).is_err());
}

#[test]
fn group2_client_handles_fragmented_explicit_and_fragmented_poll_end_to_end() {
    let identity = Identity {
        vendor_id: 0x1234,
        device_type: 3,
        product_code: 4,
        major_revision: 1,
        minor_revision: 0,
        serial_number: 123,
    };
    let mut peer: Device<_> = Device::new(
        DeviceConfig::group2_only(MacId::new(2).unwrap(), identity),
        ProcessImage::default(),
    );
    peer.configure_poll(PollConfig {
        input_instance: 8,
        input_size: 12,
        output_instance: 9,
        output_size: 12,
    })
    .unwrap();
    for deadline in [1_000, 2_000] {
        peer.tx_result(TxOutcome::Sent);
        peer.on_time(deadline);
    }

    let mut host = Group2Client::<64, 16>::allocate_prequalified(
        MacId::new(1).unwrap(),
        MacId::new(2).unwrap(),
    )
    .unwrap();
    pump(&mut host, &mut peer);
    let mut buf = [0u8; 64];
    assert_eq!(host.take_result(&mut buf).unwrap().unwrap().service, 0xcb);

    // Fragmented Explicit SET (20B payload) + GET (20B reply)
    let payload: [u8; 20] = core::array::from_fn(|i| (i as u8) + 1);
    host.explicit(request(0x10, 4, 10, 3, &payload)).unwrap();
    pump(&mut host, &mut peer);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(ClientResponse {
            service: 0x90,
            len: 0,
            instance: 1,
        }))
    );
    host.explicit(request(0x0e, 4, 10, 3, &[])).unwrap();
    pump(&mut host, &mut peer);
    let resp = host.take_result(&mut buf).unwrap().unwrap();
    assert_eq!((resp.service, resp.len), (0x8e, 20));
    assert_eq!(&buf[..20], &payload);

    // Fragmented Poll I/O (12B out / 12B in)
    host.configure_poll(100).unwrap();
    pump(&mut host, &mut peer);
    assert_eq!(host.take_result(&mut buf).unwrap().unwrap().service, 0x90);
    host.set_poll_sizes(12, 12).unwrap();
    host.poll(&[0x7a; 12]).unwrap();
    pump(&mut host, &mut peer);
    let poll = host.take_result(&mut buf).unwrap().unwrap();
    assert_eq!((poll.service, poll.len, poll.instance), (0, 12, 2));
    assert_eq!(&buf[..12], &[0x7a; 12]);
}

#[test]
fn explicit_filters_echo_wrong_target_and_stale_xid_and_preserves_remote_error() {
    // Vol. 3 Ed. 1.16 §§2-7.1.1 and 2-7.3.4.
    let mut host = attach();
    host.explicit(request(0x0e, 1, 1, 3, &[])).unwrap();
    let sent = *host.pending_tx().unwrap();
    let header = sent.data()[0];
    host.tx_result(TxOutcome::Sent);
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
        Err(ClientError::Remote {
            general: 0x0c,
            additional: 1
        })
    );
}

#[test]
fn busy_driver_preserves_the_single_frame_and_defers_timeout_until_transmitted() {
    // Vol. 3 Ed. 1.16 §2-7 and §2-10.1. Do not replay a timed-out write.
    let mut host = attach();
    let write = request(0x10, 4, 7, 3, &[99]);
    host.explicit(write).unwrap();
    assert_eq!(host.explicit(write), Err(ClientError::Busy));
    let queued = *host.pending_tx().unwrap();
    host.tx_result(TxOutcome::Retry);
    host.on_time(20_000);
    assert_eq!(host.pending_tx().copied(), Some(queued));
    assert!(host.next_deadline().is_none());
    host.tx_result(TxOutcome::Sent);
    assert_eq!(host.next_deadline(), Some(21_000));
    host.on_time(20_999);
    let mut buf = [0u8; 64];
    assert_eq!(host.take_result(&mut buf), Ok(None));
    host.on_time(21_000);
    assert_eq!(host.take_result(&mut buf), Err(ClientError::Timeout));
    assert!(host.explicit(write).is_err());
    host.on_frame(&frame(0x413, &[queued.data()[0], 0x90]))
        .unwrap();
    assert_eq!(host.take_result(&mut buf), Ok(None));
}

#[test]
fn negotiated_message_format_sets_the_class_and_instance_widths() {
    // Vol. 3 Ed. 1.16 table 2-7.4 and §2-7.3.1.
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
        let data = host.pending_tx().unwrap().data();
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
    let allocate = host.pending_tx().copied();
    host.tx_result(TxOutcome::Sent);
    host.on_time(1_000);
    assert_eq!(host.pending_tx().copied(), allocate);
    let mut buf = [0u8; 64];
    assert_eq!(host.take_result(&mut buf), Ok(None));
    host.tx_result(TxOutcome::Sent);
    host.on_time(2_000);
    assert_eq!(host.take_result(&mut buf), Err(ClientError::Timeout));
    assert_eq!(host.state(), Group2State::Uncertain);
    assert_eq!(host.poll(&[42]), Err(ClientError::NotConnected));
}
