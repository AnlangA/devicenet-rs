//! Dynamic UCMM explicit client integration tests (`DeviceNet` Vol. 3 Ed. 1.16 §2-7).

use devicenet_core::{
    CanFrame, CipError, ExplicitError, MacId, Node, ObjectDictionary, ObjectPath, Request,
    StaticDictionary, TxCompletion, TxOutcome,
};
use devicenet_device::{Device, DeviceConfig, DeviceMode, Identity, NetworkState};
use devicenet_host::{
    ClientError, MessageBodyFormat, UcmmClient, UcmmGroupSpec, UcmmOutcome, UcmmState,
};

fn mac(id: u8) -> MacId {
    MacId::new(id).expect("valid test MAC ID")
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
    let pending = source
        .pending_tx()
        .expect("expected a pending CAN transmission");
    let (token, frame) = (pending.token, *pending.frame);
    assert_eq!(
        source.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied,
        "fresh TX token must apply"
    );
    receiver.on_frame(&frame).expect("receiver accepts frame");
    frame
}

fn online_ucmm_peer(addr: u8, vendor_id: u16, serial_number: u32) -> Device<StaticDictionary> {
    let mut peer: Device<_> = Device::new(
        DeviceConfig::new(
            mac(addr),
            Identity {
                vendor_id,
                device_type: 2,
                product_code: 3,
                major_revision: 1,
                minor_revision: 0,
                serial_number,
            },
        )
        .with_mode(DeviceMode::Ucmm),
        StaticDictionary::new(),
    );
    for deadline in [1_000, 2_000] {
        peer.tx_result(TxOutcome::Sent);
        peer.on_time(deadline);
    }
    assert_eq!(
        peer.state(),
        NetworkState::Online,
        "UCMM peer must reach Online"
    );
    peer
}

// Vol. 3 §2-7.2.3, Group 1/2 examples. The Group 2 command carries the
// source MAC in its body; its CAN ID contains the destination/server MAC.
#[test]
fn group_one_and_two_open_use_distinct_identifiers_and_reply_before_reset() {
    for (spec, request_id, reply_id, request_mac) in [
        (UcmmGroupSpec::Group1 { source_id: 10 }, 0x283, 0x00c, 12),
        (UcmmGroupSpec::Group2, 0x461, 0x460, 3),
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
        let mut host = UcmmClient::<64>::open(mac(3), mac(12), spec).unwrap();
        let _ = transmit(&mut host, &mut peer);
        let _ = transmit(&mut peer, &mut host);
        let mut buf = [0u8; 64];
        assert!(
            matches!(
                host.take_result(&mut buf),
                Ok(Some(UcmmOutcome::Opened { instance: 6, .. }))
            ),
            "dynamic UCMM Open must succeed in {spec:?}"
        );

        host.explicit(attribute(0x0e, 1, 1, 1, &[])).unwrap();
        let req = transmit(&mut host, &mut peer);
        assert_eq!(
            (req.id().raw(), req.data()[0] & 0x3f),
            (request_id, request_mac)
        );
        let response = transmit(&mut peer, &mut host);
        assert_eq!(
            (response.id().raw(), &response.data()[1..]),
            (reply_id, &[0x8e, 7, 0][..])
        );
        assert_eq!(
            host.take_result(&mut buf),
            Ok(Some(UcmmOutcome::Explicit {
                service: 0x8e,
                len: 2,
                instance: 6,
            }))
        );
        assert_eq!(&buf[..2], [7, 0]);

        host.explicit(Request::service(5, 1, 1, &[])).unwrap();
        let _ = transmit(&mut host, &mut peer);
        assert_eq!(peer.state(), NetworkState::Online);
        peer.tx_result(TxOutcome::Retry);
        assert_eq!(peer.pending_frame().unwrap().data()[1], 0x85);
        let _ = transmit(&mut peer, &mut host);
        assert_eq!(peer.state(), NetworkState::Checking);
        assert_eq!(peer.pending_frame().unwrap().id().raw(), 0x467);
    }
}

#[test]
fn negotiates_uses_and_closes_the_dynamic_connection_with_a_device() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-7.2.1 through 2-7.2.5 and §2-7.3.
    let mut peer = online_ucmm_peer(12, 0x1234, 0x1234_5678);

    let mut host = UcmmClient::<64>::open_group3(mac(3), mac(12), 3).unwrap();
    host.on_time(2_000);
    assert_eq!(host.state(), UcmmState::Opening);
    let open = transmit(&mut host, &mut peer);
    assert_eq!(open.id().raw(), 0x783);
    assert_eq!(open.data()[0] & 0x3f, 12);
    assert_eq!(open.data()[1], 0x4b);
    assert_eq!(open.data()[3], 0x33);
    let opened = transmit(&mut peer, &mut host);
    assert_eq!(opened.id().raw(), 0x74c);
    assert_eq!(&opened.data()[1..3], [0xcb, 0]);
    let server_source_id = u16::from(opened.data()[3] & 0x0f);
    assert!(server_source_id <= 4, "Group 3 source ID must be <= 4");
    let mut buf = [0u8; 64];
    let instance = u16::from_le_bytes([opened.data()[4], opened.data()[5]]);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(UcmmOutcome::Opened {
            format: MessageBodyFormat::EightEight,
            instance,
            raw: [
                opened.data()[2],
                opened.data()[3],
                opened.data()[4],
                opened.data()[5],
            ],
        }))
    );
    assert_eq!(host.instance(), Some(instance));
    assert_eq!(host.state(), UcmmState::Open);

    // Both endpoints use the negotiated Group 3 IDs and 8/8 body format.
    host.explicit(attribute(0x0e, 1, 1, 1, &[])).unwrap();
    let read = transmit(&mut host, &mut peer);
    assert_eq!(read.id().raw(), 0x6c3);
    assert_eq!(&read.data()[1..], [0x0e, 1, 1, 1]);
    let response = transmit(&mut peer, &mut host);
    assert_eq!(response.id().raw(), 0x60c | (server_source_id << 6));
    assert_eq!(&response.data()[1..], [0x8e, 0x34, 0x12]);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(UcmmOutcome::Explicit {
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
        let _ = transmit(&mut host, &mut peer);
        let reply = transmit(&mut peer, &mut host);
        assert_eq!(&reply.data()[1..], [service | 0x80, 100, 0]);
        assert_eq!(
            host.take_result(&mut buf),
            Ok(Some(UcmmOutcome::Explicit {
                service: service | 0x80,
                len: 2,
                instance,
            }))
        );
        assert_eq!(&buf[..2], [100, 0]);
    }

    host.close().unwrap();
    let close = transmit(&mut host, &mut peer);
    assert_eq!(close.id().raw(), 0x783);
    assert_eq!(
        &close.data()[1..],
        [0x4c, opened.data()[4], opened.data()[5]]
    );
    let _ = transmit(&mut peer, &mut host);
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(UcmmOutcome::Closed { instance }))
    );
    assert_eq!(host.state(), UcmmState::Closed);
    assert_eq!(
        peer.dispatch(attribute(0x0e, 5, instance, 1, &[]), &mut [0]),
        Err(ExplicitError::from(CipError::ObjectDoesNotExist))
    );
    assert!(
        host.explicit(attribute(0x0e, 1, 1, 1, &[])).is_err(),
        "closed UCMM client must reject new explicit requests"
    );
}

#[test]
fn wrong_endpoint_is_ignored_and_a_matched_open_error_is_reported() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-7.1.1, 2-7.2.7.
    let mut host = UcmmClient::<64>::open_group3(mac(3), mac(12), 3).unwrap();
    let header = 3 | (host.pending_frame().unwrap().data()[0] & 0x40);
    host.tx_result(TxOutcome::Sent);
    let mut buf = [0u8; 64];
    for (id, address) in [(0x74d, header), (0x74c, header ^ 0x40), (0x74c, header ^ 1)] {
        host.on_frame(&CanFrame::from_raw(id, &[address, 0x94, 0x02, 0x02]).unwrap())
            .unwrap();
        assert_eq!(host.take_result(&mut buf), Ok(None));
    }
    host.on_frame(&CanFrame::from_raw(0x74c, &[header, 0x94, 0x02, 0x02]).unwrap())
        .unwrap();
    assert_eq!(
        host.take_result(&mut buf),
        Err(ClientError::Remote(
            ExplicitError::from_codes(2, 2).unwrap()
        ))
    );
    assert_eq!(host.state(), UcmmState::Closed);
}

#[test]
fn explicit_response_deadline_starts_after_a_successful_transmission() {
    // DeviceNet Vol. 3 Ed. 1.16 §2-10.1: a failed send is still pending.
    let mut host = UcmmClient::<64>::open_group3(mac(3), mac(12), 2).unwrap();
    let header = 3 | (host.pending_frame().unwrap().data()[0] & 0x40);
    host.tx_result(TxOutcome::Sent);
    host.on_frame(&CanFrame::from_raw(0x74c, &[header, 0xcb, 0, 1, 6, 0]).unwrap())
        .unwrap();
    let mut buf = [0u8; 64];
    assert!(
        host.take_result(&mut buf).unwrap().is_some(),
        "open result must be present"
    );
    host.explicit(attribute(0x10, 5, 6, 9, &[0x30, 0])).unwrap();
    let pending = host.pending_tx().unwrap();
    let (token, write) = (pending.token, *pending.frame);
    assert_eq!(
        host.complete_tx(token, TxOutcome::Retry),
        TxCompletion::Applied
    );
    host.on_time(10_000);
    assert_eq!(host.pending_frame().copied(), Some(write));
    assert!(
        host.next_deadline().is_none(),
        "deadline must not arm while frame waits for TX confirmation"
    );
    assert_eq!(
        host.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied
    );
    let deadline = host.next_deadline().unwrap();
    assert!(deadline > 10_000, "response deadline must be in the future");
    host.on_time(deadline);
    assert_eq!(host.take_result(&mut buf), Err(ClientError::Timeout));
    assert_eq!(host.state(), UcmmState::Uncertain);
    assert!(
        host.pending_tx().is_none(),
        "timed-out UCMM client must clear pending TX"
    );
}

#[test]
fn link_loss_cannot_reopen_a_closed_session_on_the_next_tick() {
    let mut host = UcmmClient::<16>::open_group3(mac(3), mac(12), 2).unwrap();
    host.tx_result(TxOutcome::Sent);
    host.on_frame(&CanFrame::from_raw(0x74c, &[3, 0xcb, 0, 4, 6, 0]).unwrap())
        .unwrap();
    host.take_result(&mut []).unwrap();
    host.explicit(Request::get_attribute(1, 1, 3)).unwrap();
    host.link_lost();
    host.on_time(100);
    assert_eq!(host.state(), UcmmState::Closed);
    assert_eq!(host.take_result(&mut []), Err(ClientError::LinkLost));
    assert_eq!(host.close(), Err(ClientError::NotConnected));
}

#[test]
fn negotiated_server_source_id_and_body_format_drive_connected_routing() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-7.2.2 and 2-7.3.1.
    let mut host = UcmmClient::<64>::open_group3(mac(3), mac(12), 2).unwrap();
    let header = 3 | (host.pending_frame().unwrap().data()[0] & 0x40);
    host.tx_result(TxOutcome::Sent);
    let opened = CanFrame::from_raw(0x74c, &[header, 0xcb, 2, 4, 0x89, 0x01]).unwrap();
    host.on_frame(&opened).unwrap();
    let mut buf = [0u8; 64];
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(UcmmOutcome::Opened {
            format: MessageBodyFormat::SixteenSixteen,
            instance: 0x0189,
            raw: [2, 4, 0x89, 0x01],
        }))
    );
    assert_eq!(host.instance(), Some(0x0189));

    assert_eq!(
        host.explicit(Request::set_attribute(4, 1, 3, &[0; 64])),
        Err(ClientError::TooLarge)
    );
    host.explicit(attribute(0x0e, 0x1201, 0x0101, 3, &[]))
        .unwrap();
    let read = *host.pending_frame().unwrap();
    assert_eq!(read.id().raw(), 0x683);
    assert_eq!(read.data()[0], 0x4c, "failed encoding must not consume XID");
    assert_eq!(&read.data()[1..], [0x0e, 0x01, 0x12, 0x01, 0x01, 3]);
    host.tx_result(TxOutcome::Sent);
    let data = [3 | (read.data()[0] & 0x40), 0x8e, 11];
    host.on_frame(&CanFrame::from_raw(0x60c, &data).unwrap())
        .unwrap();
    assert_eq!(host.take_result(&mut buf), Ok(None));
    let reply = CanFrame::from_raw(0x70c, &data).unwrap();
    host.on_frame(&reply).unwrap();
    assert_eq!(
        host.take_result(&mut buf),
        Ok(Some(UcmmOutcome::Explicit {
            service: 0x8e,
            len: 1,
            instance: 0x0189,
        }))
    );
    assert_eq!(buf[0], 11);
}

#[test]
fn ucmm_client_exchanges_fragmented_explicit_requests_and_responses_with_device() {
    struct Echo20;
    impl ObjectDictionary for Echo20 {
        fn dispatch(
            &mut self,
            request: Request<'_>,
            out: &mut [u8],
        ) -> Result<usize, ExplicitError> {
            if request.path.class == 0x64 && request.service == 0x42 {
                let len = request.data.len();
                let dst = out.get_mut(..len).ok_or(CipError::ReplyDataTooLarge)?;
                dst.copy_from_slice(request.data);
                return Ok(len);
            }
            Err(CipError::PathDestinationUnknown.into())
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
    let mut host = UcmmClient::<64>::open_group3(mac(3), mac(12), 0).unwrap();
    for _ in 0..8 {
        if host.pending_tx().is_some() {
            let _ = transmit(&mut host, &mut peer);
        }
        if peer.pending_tx().is_some() {
            let _ = transmit(&mut peer, &mut host);
        }
    }
    let mut buf = [0u8; 64];
    assert!(
        matches!(
            host.take_result(&mut buf),
            Ok(Some(UcmmOutcome::Opened { .. }))
        ),
        "UCMM open must succeed"
    );

    let payload: [u8; 20] = core::array::from_fn(|i| u8::try_from(i * 3 + 1).unwrap());
    host.explicit(Request::service(0x42, 0x64, 1, &payload))
        .unwrap();
    for _ in 0..32 {
        let mut progress = false;
        if host.pending_tx().is_some() {
            let _ = transmit(&mut host, &mut peer);
            progress = true;
        }
        if peer.pending_tx().is_some() {
            let _ = transmit(&mut peer, &mut host);
            progress = true;
        }
        if !progress {
            break;
        }
    }
    assert!(
        matches!(
            host.take_result(&mut buf),
            Ok(Some(UcmmOutcome::Explicit {
                service: 0xc2,
                len: 20,
                ..
            }))
        ),
        "fragmented UCMM echo must return 20 bytes"
    );
    assert_eq!(&buf[..20], &payload);
}
