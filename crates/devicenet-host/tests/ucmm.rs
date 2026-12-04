use devicenet_core::{
    CanFrame, CipError, MacId, Node, ObjectPath, Request, StaticDictionary, TxOutcome,
};
use devicenet_device::{Device, DeviceConfig, DeviceMode, Identity, NetworkState};
use devicenet_host::{ClientError, ClientResponse, UcmmClient, UcmmState};

// Vol. 3 §2-7.2.3, Group 1/2 examples. The Group 2 command carries the
// source MAC in its body; its CAN ID contains the destination/server MAC.
#[test]
fn group_one_and_two_open_use_distinct_identifiers_and_reply_before_reset() {
    use devicenet_core::ExplicitGroup;
    for (group, source, request_id, reply_id, request_mac) in [
        (ExplicitGroup::One, 10, 0x283, 0x00c, 12),
        (ExplicitGroup::Two, 0, 0x461, 0x460, 3),
    ] {
        let mut peer: Device<_> = Device::new(
            DeviceConfig::new(
                mac(12),
                Identity {
                    vendor_id: 7,
                    device_type: 2,
                    product_code: 3,
                    major_revision: 1,
                    minor_revision: 0,
                    serial_number: 123,
                },
            )
            .with_mode(DeviceMode::Ucmm),
            StaticDictionary::new(),
        );
        for deadline in [1_000, 2_000] {
            peer.tx_result(TxOutcome::Sent);
            peer.on_time(deadline);
        }
        let mut host = UcmmClient::<64>::open_in_group(mac(3), mac(12), group, source).unwrap();
        transmit(&mut host, &mut peer);
        transmit(&mut peer, &mut host);
        let mut buf = [0u8; 64];
        assert_eq!(host.take_result(&mut buf).unwrap().unwrap().service, 0xcb);

        host.explicit(attribute(0x0e, 1, 1, 1, &[])).unwrap();
        let req = transmit(&mut host, &mut peer);
        assert_eq!((req.id(), req.data()[0] & 0x3f), (request_id, request_mac));
        let response = transmit(&mut peer, &mut host);
        assert_eq!(
            (response.id(), &response.data()[1..]),
            (reply_id, &[0x8e, 7, 0][..])
        );
        assert_eq!(
            host.take_result(&mut buf),
            Ok(Some(ClientResponse {
                service: 0x8e,
                len: 2,
                instance: 6,
            }))
        );
        assert_eq!(&buf[..2], [7, 0]);

        host.explicit(Request {
            service: 5,
            path: ObjectPath {
                class: 1,
                instance: 1,
                attribute: None,
            },
            data: &[],
        })
        .unwrap();
        transmit(&mut host, &mut peer);
        assert_eq!(peer.state(), NetworkState::Online);
        peer.tx_result(TxOutcome::Retry);
        assert_eq!(peer.pending_tx().unwrap().data()[1], 0x85);
        transmit(&mut peer, &mut host);
        assert_eq!(peer.state(), NetworkState::Checking);
        assert_eq!(peer.pending_tx().unwrap().id(), 0x467);
    }
}

fn mac(id: u8) -> MacId {
    MacId::new(id).unwrap()
}

fn attribute(service: u8, class: u16, instance: u16, attr: u16, data: &[u8]) -> Request<'_> {
    Request {
        service,
        path: ObjectPath {
            class,
            instance,
            attribute: Some(attr),
        },
        data,
    }
}

fn transmit(source: &mut impl Node, receiver: &mut impl Node) -> CanFrame {
    let frame = *source
        .pending_tx()
        .expect("expected a pending CAN transmission");
    source.tx_result(TxOutcome::Sent);
    receiver.on_frame(&frame).unwrap();
    frame
}

#[test]
fn negotiates_uses_and_closes_the_dynamic_connection_with_a_device() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-7.2.1 through 2-7.2.5 and §2-7.3.
    let mut peer: Device<_> = Device::new(
        DeviceConfig::new(
            mac(12),
            Identity {
                vendor_id: 0x1234,
                device_type: 2,
                product_code: 3,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 0x12345678,
            },
        )
        .with_mode(DeviceMode::Ucmm),
        StaticDictionary::new(),
    );
    for deadline in [1_000, 2_000] {
        peer.tx_result(TxOutcome::Sent);
        peer.on_time(deadline);
    }
    assert_eq!(peer.state(), NetworkState::Online);

    let mut host = UcmmClient::<64>::open(mac(3), mac(12), 3).unwrap();
    host.on_time(2_000);
    assert_eq!(host.state(), UcmmState::Opening);
    let open = transmit(&mut host, &mut peer);
    assert_eq!(open.id(), 0x783);
    assert_eq!(open.data()[0] & 0x3f, 12);
    assert_eq!(open.data()[1], 0x4b);
    assert_eq!(open.data()[3], 0x33);
    let opened = transmit(&mut peer, &mut host);
    assert_eq!(opened.id(), 0x74c);
    assert_eq!(&opened.data()[1..3], [0xcb, 0]);
    let server_source_id = u16::from(opened.data()[3] & 0x0f);
    assert!(server_source_id <= 4);
    let mut buf = [0u8; 64];
    let instance = u16::from_le_bytes([opened.data()[4], opened.data()[5]]);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(ClientResponse {
            service: 0xcb,
            len: 4,
            instance,
        }))
    );
    assert_eq!(host.instance(), Some(instance));
    assert_eq!(host.state(), UcmmState::Open);

    // Both endpoints use the negotiated Group 3 IDs and 8/8 body format.
    host.explicit(attribute(0x0e, 1, 1, 1, &[])).unwrap();
    let read = transmit(&mut host, &mut peer);
    assert_eq!(read.id(), 0x6c3);
    assert_eq!(&read.data()[1..], [0x0e, 1, 1, 1]);
    let response = transmit(&mut peer, &mut host);
    assert_eq!(response.id(), 0x60c | (server_source_id << 6));
    assert_eq!(&response.data()[1..], [0x8e, 0x34, 0x12]);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(ClientResponse {
            service: 0x8e,
            len: 2,
            instance,
        }))
    );
    assert_eq!(&buf[..2], [0x34, 0x12]);

    // CIP Vol. 1 Ed. 3.37 §3-4.5.9: set and read the negotiated connection's EPR.
    for (service, value) in [(0x10, &[100, 0][..]), (0x0e, &[])] {
        host.explicit(attribute(service, 5, instance, 9, value))
            .unwrap();
        transmit(&mut host, &mut peer);
        let reply = transmit(&mut peer, &mut host);
        assert_eq!(&reply.data()[1..], [service | 0x80, 100, 0]);
        assert_eq!(
            host.take_result(&mut buf).unwrap().unwrap().service,
            service | 0x80
        );
        assert_eq!(&buf[..2], [100, 0]);
    }

    host.close().unwrap();
    let close = transmit(&mut host, &mut peer);
    assert_eq!(close.id(), 0x783);
    assert_eq!(
        &close.data()[1..],
        [0x4c, opened.data()[4], opened.data()[5]]
    );
    transmit(&mut peer, &mut host);
    assert_eq!(host.take_result(&mut buf).unwrap().unwrap().service, 0xcc);
    assert_eq!(host.state(), UcmmState::Closed);
    assert_eq!(
        peer.dispatch(attribute(0x0e, 5, instance, 1, &[]), &mut [0]),
        Err(CipError::ObjectDoesNotExist)
    );
    assert!(host.explicit(attribute(0x0e, 1, 1, 1, &[])).is_err());
}

#[test]
fn wrong_endpoint_is_ignored_and_a_matched_open_error_is_reported() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-7.1.1, 2-7.2.7.
    let mut host = UcmmClient::<64>::open(mac(3), mac(12), 3).unwrap();
    let header = 3 | (host.pending_tx().unwrap().data()[0] & 0x40);
    host.tx_result(TxOutcome::Sent);
    let mut buf = [0u8; 64];
    for (id, address) in [(0x74d, header), (0x74c, header ^ 0x40), (0x74c, header ^ 1)] {
        host.on_frame(&CanFrame::new(id, &[address, 0x94, 0x02, 0x02]).unwrap())
            .unwrap();
        assert_eq!(host.take_result(&mut buf), Ok(None));
    }
    host.on_frame(&CanFrame::new(0x74c, &[header, 0x94, 0x02, 0x02]).unwrap())
        .unwrap();
    assert_eq!(
        host.take_result(&mut buf),
        Err(ClientError::Remote {
            general: 2,
            additional: 2
        })
    );
    assert_eq!(host.state(), UcmmState::Closed);
}

#[test]
fn explicit_response_deadline_starts_after_a_successful_transmission() {
    // DeviceNet Vol. 3 Ed. 1.16 §2-10.1: a failed send is still pending.
    let mut host = UcmmClient::<64>::open(mac(3), mac(12), 2).unwrap();
    let header = 3 | (host.pending_tx().unwrap().data()[0] & 0x40);
    host.tx_result(TxOutcome::Sent);
    host.on_frame(&CanFrame::new(0x74c, &[header, 0xcb, 0, 1, 6, 0]).unwrap())
        .unwrap();
    let mut buf = [0u8; 64];
    host.take_result(&mut buf).unwrap().unwrap();
    host.explicit(attribute(0x10, 5, 6, 9, &[0x30, 0])).unwrap();
    let write = host.pending_tx().copied();
    host.tx_result(TxOutcome::Retry);
    host.on_time(10_000);
    assert_eq!(host.pending_tx().copied(), write);
    assert!(host.next_deadline().is_none());
    host.tx_result(TxOutcome::Sent);
    let deadline = host.next_deadline().unwrap();
    assert!(deadline > 10_000);
    host.on_time(deadline);
    assert_eq!(host.take_result(&mut buf), Err(ClientError::Timeout));
    assert_eq!(host.state(), UcmmState::Uncertain);
    assert!(host.pending_tx().is_none());
}

#[test]
fn negotiated_server_source_id_and_body_format_drive_connected_routing() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-7.2.2 and 2-7.3.1.
    let mut host = UcmmClient::<64>::open(mac(3), mac(12), 2).unwrap();
    let header = 3 | (host.pending_tx().unwrap().data()[0] & 0x40);
    host.tx_result(TxOutcome::Sent);
    let opened = CanFrame::new(0x74c, &[header, 0xcb, 2, 4, 0x89, 0x01]).unwrap();
    host.on_frame(&opened).unwrap();
    let mut buf = [0u8; 64];
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(ClientResponse {
            service: 0xcb,
            len: 4,
            instance: 0x0189,
        }))
    );
    assert_eq!(host.instance(), Some(0x0189));

    host.explicit(attribute(0x0e, 0x1201, 0x0101, 3, &[]))
        .unwrap();
    let read = *host.pending_tx().unwrap();
    assert_eq!(read.id(), 0x683);
    assert_eq!(read.data()[0] & 0x3f, 12);
    assert_eq!(&read.data()[1..], [0x0e, 0x01, 0x12, 0x01, 0x01, 3]);
    host.tx_result(TxOutcome::Sent);
    let data = [3 | (read.data()[0] & 0x40), 0x8e, 11];
    host.on_frame(&CanFrame::new(0x60c, &data).unwrap())
        .unwrap();
    assert_eq!(host.take_result(&mut buf), Ok(None));
    let reply = CanFrame::new(0x70c, &data).unwrap();
    host.on_frame(&reply).unwrap();
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(ClientResponse {
            service: 0x8e,
            len: 1,
            instance: 0x0189,
        }))
    );
    assert_eq!(buf[0], 11);
}

#[test]
fn ucmm_client_exchanges_fragmented_explicit_requests_and_responses_with_device() {
    use devicenet_core::ObjectDictionary;
    struct Echo20;
    impl ObjectDictionary for Echo20 {
        fn dispatch(&mut self, request: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
            if request.path.class == 0x64 && request.service == 0x42 {
                let len = request.data.len();
                let dst = out.get_mut(..len).ok_or(CipError::ReplyDataTooLarge)?;
                dst.copy_from_slice(request.data);
                return Ok(len);
            }
            Err(CipError::PathDestinationUnknown)
        }
    }
    let mut peer: Device<_> = Device::new(
        DeviceConfig::new(
            mac(12),
            Identity {
                vendor_id: 0x1234,
                device_type: 2,
                product_code: 3,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 99,
            },
        )
        .with_mode(DeviceMode::Ucmm),
        Echo20,
    );
    for deadline in [1_000, 2_000] {
        peer.tx_result(TxOutcome::Sent);
        peer.on_time(deadline);
    }
    let mut host = UcmmClient::<64>::open(mac(3), mac(12), 0).unwrap();
    for _ in 0..8 {
        if let Some(f) = host.pending_tx().copied() {
            host.tx_result(TxOutcome::Sent);
            peer.on_frame(&f).unwrap();
        }
        if let Some(f) = peer.pending_tx().copied() {
            peer.tx_result(TxOutcome::Sent);
            host.on_frame(&f).unwrap();
        }
    }
    let mut buf = [0u8; 64];
    assert_eq!(host.take_result(&mut buf).unwrap().unwrap().service, 0xcb);

    let payload: [u8; 20] = core::array::from_fn(|i| (i as u8) * 3 + 1);
    host.explicit(Request {
        service: 0x42,
        path: ObjectPath {
            class: 0x64,
            instance: 1,
            attribute: None,
        },
        data: &payload,
    })
    .unwrap();
    for _ in 0..32 {
        let mut progress = false;
        if let Some(f) = host.pending_tx().copied() {
            host.tx_result(TxOutcome::Sent);
            peer.on_frame(&f).unwrap();
            progress = true;
        }
        if let Some(f) = peer.pending_tx().copied() {
            peer.tx_result(TxOutcome::Sent);
            host.on_frame(&f).unwrap();
            progress = true;
        }
        if !progress {
            break;
        }
    }
    let resp = host.take_result(&mut buf).unwrap().unwrap();
    assert_eq!((resp.service, resp.len), (0xc2, 20));
    assert_eq!(&buf[..20], &payload);
}
