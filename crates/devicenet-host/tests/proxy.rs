//! `DeviceNet` Vol. 3 Ed. 1.16 §§3-15.2–3; §2-9.3 for acknowledged fragmentation.

use devicenet_core::{
    CanFrame, CipError, ExplicitError, Identity, MacId, Node, ObjectDictionary, Request,
    StaticDictionary, TxCompletion, TxOutcome,
};
use devicenet_device::{Device, DeviceConfig, NetworkState};
use devicenet_host::local::LocalServer;
use devicenet_host::{
    ClientError, Group2Proxy, MessageBodyFormat, UcmmClient, UcmmOutcome, UcmmState,
};

fn mac(n: u8) -> MacId {
    MacId::new(n).expect("valid test MAC ID")
}

fn frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::from_raw(id, data).expect("valid test CAN frame")
}

fn rx(n: &mut impl Node, id: u16, data: &[u8]) {
    n.on_frame(&frame(id, data)).expect("node accepts frame");
}

fn tx(n: &mut impl Node, id: u16, data: &[u8]) {
    let pending = n.pending_tx().expect("expected pending TX frame");
    let (token, actual) = (pending.token, *pending.frame);
    assert_eq!(actual, frame(id, data), "unexpected transmitted frame");
    assert_eq!(
        n.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied,
        "fresh TX token must apply"
    );
}

fn transfer(source: &mut impl Node, peer: &mut impl Node) -> CanFrame {
    let pending = source.pending_tx().expect("expected pending TX frame");
    let (token, message) = (pending.token, *pending.frame);
    assert_eq!(
        source.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied,
        "fresh TX token must apply"
    );
    peer.on_frame(&message).expect("peer accepts frame");
    message
}

fn new_proxy() -> Group2Proxy<2, 16> {
    Group2Proxy::new(mac(3), mac(0x10), MessageBodyFormat::EightEight)
        .expect("distinct local and server MAC IDs")
}

fn open(n: &mut impl Node, tool: u8, source: u8) {
    rx(n, 0x780 | u16::from(tool), &[0x10, 0x4b, 2, 0x30 | source]);
    tx(n, 0x750, &[tool, 0xcb, 0, 4, 1, 0]);
}

#[test]
fn tools_see_the_owned_server_and_distinct_virtual_connections() {
    let mut n = new_proxy();
    rx(&mut n, 0x785, &[0x11, 0x4b, 2, 0x30]);
    assert!(
        n.pending_tx().is_none(),
        "UCMM open for unrelated destination must be ignored"
    );
    open(&mut n, 5, 0);
    open(&mut n, 6, 1);
    rx(&mut n, 0x785, &[0x50, 0x4b, 0, 0x30]);
    tx(&mut n, 0x750, &[0x45, 0x94, 2, 4]);
    rx(&mut n, 0x787, &[0x10, 0x4b, 0, 0x30]);
    tx(&mut n, 0x750, &[7, 0x94, 2, 2]);
    rx(&mut n, 0x787, &[0x10, 0x4b, 0, 0x10]);
    tx(&mut n, 0x750, &[7, 0x94, 2, 1]);
    rx(&mut n, 0x787, &[0x10, 0x4b, 0, 0x35]);
    tx(&mut n, 0x750, &[7, 0x94, 0x20, 2]);
    rx(&mut n, 0x787, &[0x10, 0x4b, 0, 0xf0]);
    tx(&mut n, 0x750, &[7, 0x94, 0x20, 1]);
    rx(&mut n, 0x787, &[0x10, 0x4b, 0xff, 0xff]);
    tx(&mut n, 0x750, &[7, 0x94, 0x20, 1]);

    rx(&mut n, 0x605, &[0x50, 0x10, 5, 1, 9, 10, 0]);
    tx(&mut n, 0x710, &[0x45, 0x90, 10, 0]);
    rx(&mut n, 0x646, &[0x10, 0x0e, 5, 1, 9]);
    tx(&mut n, 0x710, &[6, 0x8e, 0xc4, 9]);
    rx(&mut n, 0x605, &[0x10, 0x0e, 5, 1, 4]);
    tx(&mut n, 0x710, &[5, 0x8e, 0x10, 7]);
    rx(&mut n, 0x605, &[0x10, 0x0e, 5, 1, 5]);
    tx(&mut n, 0x710, &[5, 0x8e, 5, 6]);
    rx(&mut n, 0x647, &[0x10, 0x0e, 5, 1, 9]);
    assert!(
        n.pending_tx().is_none(),
        "unknown tool must receive no reply"
    );
    rx(&mut n, 0x787, &[0x10, 0x4c, 1, 0]);
    tx(&mut n, 0x750, &[7, 0x94, 0x16, 0xff]);
    rx(&mut n, 0x786, &[0x10, 0x4c, 1, 0]);
    tx(&mut n, 0x750, &[6, 0xcc]);
    n.on_time(40);
    rx(&mut n, 0x605, &[0x10, 0x0e, 5, 1, 9]);
    assert!(
        n.pending_tx().is_none(),
        "expired tool session must be deleted at 4*EPR=40ms"
    );
}

#[test]
fn per_tool_queue_shares_one_explicit_port_with_the_controller() {
    let mut n = new_proxy();
    open(&mut n, 5, 0);
    open(&mut n, 6, 1);
    n.begin_local_transaction().unwrap();
    assert_eq!(n.begin_local_transaction(), Err(ClientError::Busy));
    rx(&mut n, 0x605, &[0x50, 0x0e, 5, 2, 9]);
    rx(&mut n, 0x646, &[0x10, 0x10, 0x31, 1, 1, 7]);
    assert!(
        n.pending_tx().is_none(),
        "proxied requests must wait while local transaction holds port"
    );
    n.end_local_transaction();
    let token = n.pending_tx().unwrap().token;
    assert_eq!(
        n.complete_tx(token, TxOutcome::Retry),
        TxCompletion::Applied
    );
    assert!(
        n.is_downstream_busy(),
        "downstream port must report busy while forwarded frame is pending"
    );
    assert_eq!(n.begin_local_transaction(), Err(ClientError::Busy));
    tx(&mut n, 0x484, &[0x43, 0x0e, 5, 2, 9]);
    rx(&mut n, 0x483, &[0xc3, 0, 0x90, 1, 2, 3, 4, 5]);
    assert!(
        n.pending_tx().is_none(),
        "wrong service must not start reassembly"
    );
    rx(&mut n, 0x483, &[0x03, 0x8e, 10, 0]);
    assert!(
        n.pending_tx().is_none(),
        "reply with mismatched XID must be ignored"
    );
    rx(&mut n, 0x483, &[0x43, 0x8e, 10, 0]);
    // Both operations can be pending on different links. The scanner gives
    // its next downstream request priority without losing the first reply.
    tx(&mut n, 0x484, &[3, 0x10, 0x31, 1, 1, 7]);
    rx(&mut n, 0x483, &[3, 0x94, 9, 0xff]);
    tx(&mut n, 0x710, &[0x45, 0x8e, 10, 0]);
    tx(&mut n, 0x710, &[6, 0x94, 9, 0xff]);
    assert!(
        !n.is_downstream_busy(),
        "downstream port must be idle after both forwarded transactions complete"
    );
}

#[test]
fn reassembles_fragments_and_keeps_both_hops_acknowledged() {
    let mut n = new_proxy();
    open(&mut n, 5, 0);
    // Tool sends one fragmented Set; ACKs are tool-specific. Only the
    // reassembled request enters the shared downstream connection.
    rx(&mut n, 0x605, &[0xd0, 0, 0x10, 0x31, 1, 4, 10, 11]);
    tx(&mut n, 0x710, &[0xc5, 0xc0, 0]);
    rx(&mut n, 0x605, &[0xd0, 0x81, 12, 13, 14]);
    tx(&mut n, 0x710, &[0xc5, 0xc1, 0]);
    tx(&mut n, 0x484, &[0xc3, 0, 0x10, 0x31, 1, 4, 10, 11]);
    rx(&mut n, 0x483, &[0xc3, 0xc0, 0]);
    tx(&mut n, 0x484, &[0xc3, 0x81, 12, 13, 14]);
    rx(&mut n, 0x483, &[0xc3, 0xc1, 0]);
    // Replayed final request while awaiting response re-ACKs without re-forwarding downstream.
    rx(&mut n, 0x605, &[0xd0, 0x81, 12, 13, 14]);
    tx(&mut n, 0x710, &[0xc5, 0xc1, 0]);
    // A long response is also terminated and re-fragmented on the other link.
    rx(&mut n, 0x483, &[0xc3, 0, 0x90, 1, 2, 3, 4, 5]);
    tx(&mut n, 0x484, &[0xc3, 0xc0, 0]);
    rx(&mut n, 0x483, &[0xc3, 0x81, 6, 7, 8]);
    tx(&mut n, 0x484, &[0xc3, 0xc1, 0]);
    tx(&mut n, 0x710, &[0xc5, 0, 0x90, 1, 2, 3, 4, 5]);
    rx(&mut n, 0x605, &[0xd0, 0xc0, 0]);
    tx(&mut n, 0x710, &[0xc5, 0x81, 6, 7, 8]);
    rx(&mut n, 0x605, &[0xd0, 0xc1, 0]);
    assert!(
        !n.is_downstream_busy(),
        "downstream port must be idle after fragmented round-trip"
    );
    assert!(
        n.pending_tx().is_none(),
        "no frames should remain pending after final ACK"
    );
    // Once the fragmented response is acknowledged (Vol. 3 §2-10.2), the completed
    // request reception is retired so a late replayed last fragment is ignored
    // without re-ACKing or re-forwarding downstream.
    rx(&mut n, 0x605, &[0xd0, 0x81, 12, 13, 14]);
    assert!(
        n.pending_tx().is_none(),
        "retired last fragment must not re-ACK or re-forward request downstream"
    );
    assert!(
        !n.is_downstream_busy(),
        "retired last fragment must not occupy downstream port"
    );
}

#[test]
fn malformed_and_oversized_local_requests_remain_local() {
    let mut n =
        Group2Proxy::<1, 8>::new(mac(3), mac(16), MessageBodyFormat::SixteenSixteen).unwrap();
    rx(&mut n, 0x785, &[16, 0x4b, 0, 0x30]);
    tx(&mut n, 0x750, &[5, 0xcb, 2, 4, 1, 0]);
    rx(&mut n, 0x605, &[16, 0x0e, 5, 0, 1, 0, 9]);
    tx(&mut n, 0x710, &[5, 0x8e, 0xc4, 9]);
    rx(&mut n, 0x605, &[0x90, 0, 0x10, 5, 0, 1, 0, 9]);
    tx(&mut n, 0x710, &[0x85, 0xc0, 0]);
    rx(&mut n, 0x605, &[0x90, 0x81, 1, 0, 1]);
    tx(&mut n, 0x710, &[0x85, 0xc1, 1]);
    assert!(
        !n.is_downstream_busy(),
        "overflowed request must never enter downstream link"
    );
}

#[test]
fn timeout_cannot_deliver_an_old_reply_to_a_new_tool() {
    let mut n = new_proxy();
    open(&mut n, 5, 0);
    open(&mut n, 6, 1);
    rx(&mut n, 0x605, &[16, 14, 1, 1, 1]);
    tx(&mut n, 0x484, &[3, 14, 1, 1, 1]);
    n.on_time(3_000);
    tx(&mut n, 0x710, &[5, 0x94, 1, 0xff]);
    assert!(
        n.is_downstream_uncertain(),
        "downstream timeout must mark proxy uncertain"
    );
    rx(&mut n, 0x646, &[16, 14, 1, 1, 1]);
    tx(&mut n, 0x710, &[6, 0x94, 2, 0xff]);
    rx(&mut n, 0x483, &[3, 0x8e, 1, 0]);
    assert!(
        n.pending_tx().is_none(),
        "late reply after timeout must be dropped"
    );
}

#[test]
fn actual_ucmm_tool_reads_identity_on_actual_group2_only_server() {
    // Vol. 3 Ed. 1.16 §3-15.2 figures 3-15.7–11.
    let identity = Identity {
        vendor_id: 0x1234,
        device_type: 1,
        product_code: 2,
        major_revision: 1,
        minor_revision: 1,
        serial_number: 34,
    };
    let mut server: Device<_> = Device::new(
        DeviceConfig::group2_only(mac(16), identity),
        StaticDictionary::new(),
    );
    for now in [1_000, 2_000] {
        server.tx_result(TxOutcome::Sent);
        server.on_time(now);
    }
    assert_eq!(server.state(), NetworkState::Online);
    rx(&mut server, 0x486, &[3, 0x4b, 3, 1, 1, 3]);
    tx(&mut server, 0x483, &[3, 0xcb, 0]);
    let mut proxy = new_proxy();
    let mut tool = UcmmClient::<64>::open_group3(mac(5), mac(16), 0).unwrap();
    let _ = transfer(&mut tool, &mut proxy);
    let _ = transfer(&mut proxy, &mut tool);
    let mut buf = [0u8; 64];
    assert!(
        matches!(
            tool.take_result(&mut buf),
            Ok(Some(UcmmOutcome::Opened { instance: 1, .. }))
        ),
        "tool open must succeed with virtual instance 1"
    );
    assert_eq!(tool.instance(), Some(1));
    tool.explicit(Request::get_attribute(1, 1, 1)).unwrap();
    let _ = transfer(&mut tool, &mut proxy);
    let _ = transfer(&mut proxy, &mut server);
    let _ = transfer(&mut server, &mut proxy);
    let _ = transfer(&mut proxy, &mut tool);
    assert_eq!(
        tool.take_result(&mut buf),
        Ok(Some(UcmmOutcome::Explicit {
            service: 0x8e,
            len: 2,
            instance: 1,
        }))
    );
    assert_eq!(&buf[..2], [0x34, 0x12]);
    tool.close().unwrap();
    let _ = transfer(&mut tool, &mut proxy);
    let _ = transfer(&mut proxy, &mut tool);
    assert_eq!(tool.state(), UcmmState::Closed);
    // The real Group 2 ownership and explicit port survive a tool's Close.
    rx(&mut server, 0x484, &[3, 0x0e, 3, 1, 5]);
    tx(&mut server, 0x483, &[3, 0x8e, 1, 3]);
}

#[test]
fn proxy_oversized_device_reply_returns_reply_data_too_large_and_keeps_session_healthy() {
    // Vol. 3 Ed. 1.16 §2-9.3 & §3-15.3: a device reply larger than the proxy's explicit buffer
    // must NACK downstream, return CIP 0x11 (ReplyDataTooLarge) to the tool, and leave proxy healthy.
    struct BigReplyDict;
    impl ObjectDictionary for BigReplyDict {
        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
            if req.path.class == 0x64 && req.service == 0x0e {
                let dst = out.get_mut(..20).ok_or(CipError::ReplyDataTooLarge)?;
                dst.fill(0xab);
                return Ok(20);
            }
            Err(CipError::PathDestinationUnknown.into())
        }
    }

    let identity = Identity {
        vendor_id: 0x5678,
        device_type: 1,
        product_code: 2,
        major_revision: 1,
        minor_revision: 1,
        serial_number: 99,
    };
    let mut server: Device<BigReplyDict> =
        Device::new(DeviceConfig::group2_only(mac(16), identity), BigReplyDict);
    for now in [1_000, 2_000] {
        server.tx_result(TxOutcome::Sent);
        server.on_time(now);
    }
    rx(&mut server, 0x486, &[3, 0x4b, 3, 1, 1, 3]);
    tx(&mut server, 0x483, &[3, 0xcb, 0]);

    // Proxy capacity 12 bytes < server's 20-byte reply.
    let mut proxy =
        Group2Proxy::<2, 12>::new(mac(3), mac(16), MessageBodyFormat::EightEight).unwrap();
    let mut tool = UcmmClient::<64>::open_group3(mac(5), mac(16), 0).unwrap();
    let mut buf = [0u8; 64];

    let pump_three = |tool: &mut UcmmClient<64>,
                      proxy: &mut Group2Proxy<2, 12>,
                      server: &mut Device<BigReplyDict>| {
        for _ in 0..32 {
            let mut moved = false;
            if tool.pending_tx().is_some() {
                let _ = transfer(tool, proxy);
                moved = true;
            }
            if proxy.pending_tx().is_some() {
                let pending = proxy.pending_tx().unwrap();
                let (token, f) = (pending.token, *pending.frame);
                assert_eq!(
                    proxy.complete_tx(token, TxOutcome::Sent),
                    TxCompletion::Applied
                );
                tool.on_frame(&f).unwrap();
                server.on_frame(&f).unwrap();
                moved = true;
            }
            if server.pending_tx().is_some() {
                let _ = transfer(server, proxy);
                moved = true;
            }
            if !moved {
                break;
            }
        }
    };

    pump_three(&mut tool, &mut proxy, &mut server);
    assert!(
        tool.take_result(&mut buf).unwrap().is_some(),
        "tool UCMM open must succeed"
    );

    // Request the 20-byte vendor attribute -> proxy NACKs downstream and returns 0x11 to tool.
    tool.explicit(Request::get_attribute(0x64, 1, 1)).unwrap();
    pump_three(&mut tool, &mut proxy, &mut server);
    assert_eq!(
        tool.take_result(&mut buf),
        Err(ClientError::Remote(ExplicitError::from(
            CipError::ReplyDataTooLarge
        )))
    );
    assert!(
        !proxy.is_downstream_uncertain(),
        "clean overflow NACK must not mark downstream proxy uncertain"
    );
    assert!(
        !proxy.is_downstream_busy(),
        "proxy must return idle after overflow NACK completes"
    );

    // Subsequent Identity Vendor ID read must succeed over the same healthy session.
    tool.explicit(Request::get_attribute(1, 1, 1)).unwrap();
    pump_three(&mut tool, &mut proxy, &mut server);
    assert_eq!(
        tool.take_result(&mut buf),
        Ok(Some(UcmmOutcome::Explicit {
            service: 0x8e,
            len: 2,
            instance: 1,
        }))
    );
    assert_eq!(&buf[..2], &0x5678u16.to_le_bytes());
}

#[test]
fn proxy_multifrag_request_defers_deadline_and_rejects_early_reply() {
    let mut proxy =
        Group2Proxy::<2, 64>::new(mac(3), mac(0x10), MessageBodyFormat::EightEight).unwrap();
    open(&mut proxy, 5, 0);

    // Tool sends a 2-fragment Set_Attribute_Single request (> 6 bytes).
    rx(&mut proxy, 0x605, &[0xd0, 0x00, 0x10, 0x31, 1, 4, 10, 11]);
    tx(&mut proxy, 0x710, &[0xc5, 0xc0, 0]);
    rx(&mut proxy, 0x605, &[0xd0, 0x81, 12, 13, 14]);
    tx(&mut proxy, 0x710, &[0xc5, 0xc1, 0]);
    tx(&mut proxy, 0x484, &[0xc3, 0x00, 0x10, 0x31, 1, 4, 10, 11]);

    // Fragment 0 TX completed, but Fragment 1 has not yet been ACKed/transmitted.
    // The 3000 ms downstream response deadline must NOT be armed yet.
    assert!(
        proxy.is_downstream_busy(),
        "proxy must remain busy while request fragments are in flight"
    );
    assert!(
        proxy.next_deadline().is_some_and(|d| d < 3_000),
        "fragment ACK retry timer must fire before 3000 ms"
    );
    proxy.on_time(3_000);
    assert!(
        !proxy.is_downstream_uncertain(),
        "forward deadline must not expire before final fragment is ACKed"
    );

    // Early/spurious reply from server while downstream request is still in-flight
    // must be rejected without completing the transaction or notifying the tool.
    rx(&mut proxy, 0x483, &[0x43, 0x90]);
    assert!(
        proxy.is_downstream_busy(),
        "spurious early reply must not finish the forwarded transaction"
    );
    assert_ne!(proxy.pending_frame().map(|f| f.id().raw()), Some(0x710));

    // Complete the retried Fragment 0 -> ACK -> Fragment 1 -> ACK -> genuine reply.
    tx(&mut proxy, 0x484, &[0xc3, 0x00, 0x10, 0x31, 1, 4, 10, 11]);
    rx(&mut proxy, 0x483, &[0xc3, 0xc0, 0]);
    tx(&mut proxy, 0x484, &[0xc3, 0x81, 12, 13, 14]);
    rx(&mut proxy, 0x483, &[0xc3, 0xc1, 0]);
    assert_eq!(proxy.next_deadline(), Some(6_000));

    rx(&mut proxy, 0x483, &[0x43, 0x90]);
    tx(&mut proxy, 0x710, &[0x45, 0x90]);
    assert!(
        !proxy.is_downstream_busy(),
        "proxy must be idle after genuine reply is forwarded"
    );
}

#[test]
fn fragmented_empty_explicit_and_proxy_reply_bit_error_responses() {
    // LocalServer fragmented 0-byte explicit request returns ERROR_RESPONSE (NOT_ENOUGH_DATA).
    let mut local = LocalServer::new(mac(3));
    local
        .configure(
            Identity {
                vendor_id: 1,
                device_type: 12,
                product_code: 2,
                major_revision: 1,
                minor_revision: 1,
                serial_number: 9,
            },
            "scanner",
        )
        .unwrap();
    rx(&mut local, 0x785, &[3, 0x4b, 0, 0x32]);
    tx(
        &mut local,
        0x743,
        &[
            5,
            0xcb,
            0,
            4,
            u8::try_from(devicenet_core::UCMM_INSTANCE).unwrap(),
            0,
        ],
    );
    rx(&mut local, 0x685, &[0x83, 0x00]);
    tx(&mut local, 0x703, &[0x85, 0xc0, 0]);
    rx(&mut local, 0x685, &[0x83, 0x81]);
    tx(&mut local, 0x703, &[0x85, 0xc1, 0]);
    tx(&mut local, 0x703, &[5, 0x94, 0x13, 0xff]);

    // CT31.5 CCommonObjTest::UnusedServices (RVA 0x099ec0 / 0x3af390): Group2Proxy must drop
    // explicit service requests > 0x7F silently (0 CAN reply) on unfragmented, 3B+ first fragment
    // (including Connection 0x05/1 and downstream classes), and 2B-frag0-then-final sequences.
    let mut proxy = new_proxy();
    open(&mut proxy, 5, 0);
    for svc in [0x80u8, 0x8e, 0xff] {
        // Unfragmented > 0x7F targeting downstream & virtual Connection 0x05/1.
        rx(&mut proxy, 0x605, &[0x10, svc, 0x31, 1, 1]);
        assert!(
            proxy.pending_tx().is_none(),
            "unfragmented svc 0x{svc:02x} must drop silently"
        );
        rx(&mut proxy, 0x605, &[0x10, svc, 0x05, 1, 1]);
        assert!(
            proxy.pending_tx().is_none(),
            "unfragmented 0x05/1 svc 0x{svc:02x} must drop silently"
        );
        // 3B+ first fragment carrying svc > 0x7F.
        rx(&mut proxy, 0x605, &[0x90, 0x00, svc, 0x31, 1, 1, 2, 3]);
        assert!(
            proxy.pending_tx().is_none(),
            "3B+ first fragment svc 0x{svc:02x} must drop silently without ACK"
        );
        rx(&mut proxy, 0x605, &[0x90, 0x00, svc, 0x05, 1, 1, 0, 0]);
        assert!(
            proxy.pending_tx().is_none(),
            "3B+ first fragment 0x05/1 svc 0x{svc:02x} must drop silently without ACK"
        );
    }
    // 2-byte empty fragment 0 ACKs, then fragment 1 carrying svc 0x80 drops with 0 TX.
    rx(&mut proxy, 0x605, &[0x90, 0x00]);
    tx(&mut proxy, 0x710, &[0x85, 0xc0, 0]);
    rx(&mut proxy, 0x605, &[0x90, 0x81, 0x80, 0x31, 1, 1]);
    assert!(
        proxy.pending_tx().is_none(),
        "completed fragmented >0x7F request must drop silently without final ACK or 0x94"
    );
    assert!(
        !proxy.is_downstream_busy(),
        "dropped >0x7F request must never occupy downstream link"
    );

    // Group2Proxy fragmented 0-byte explicit request returns NOT_ENOUGH_DATA.
    rx(&mut proxy, 0x605, &[0x90, 0x00]);
    tx(&mut proxy, 0x710, &[0x85, 0xc0, 0]);
    rx(&mut proxy, 0x605, &[0x90, 0x81]);
    tx(&mut proxy, 0x710, &[0x85, 0xc1, 0]);
    tx(&mut proxy, 0x710, &[5, 0x94, 0x13, 0xff]);
    assert!(
        !proxy.is_downstream_busy(),
        "empty fragmented request error must stay local"
    );
    assert!(
        proxy.pending_tx().is_none(),
        "no frames should remain pending after empty fragmented request"
    );
}

#[test]
fn retrying_final_ack_does_not_dispatch_or_forward_a_request() {
    let mut proxy = new_proxy();
    open(&mut proxy, 5, 0);
    rx(&mut proxy, 0x605, &[0x90, 0, 0x10, 5, 1, 9]);
    tx(&mut proxy, 0x710, &[0x85, 0xc0, 0]);
    rx(&mut proxy, 0x605, &[0x90, 0x81, 100, 0]);
    proxy.tx_result(TxOutcome::Retry);
    assert_eq!(proxy.next_deadline(), Some(10_000));
    tx(&mut proxy, 0x710, &[0x85, 0xc1, 0]);
    assert_eq!(proxy.next_deadline(), Some(400));
    tx(&mut proxy, 0x710, &[5, 0x90, 100, 0]);
    rx(&mut proxy, 0x605, &[0x90, 0, 0x0e, 1, 1]);
    tx(&mut proxy, 0x710, &[0x85, 0xc0, 0]);
    rx(&mut proxy, 0x605, &[0x90, 0x81, 1]);
    proxy.tx_result(TxOutcome::Retry);
    assert!(!proxy.is_downstream_busy());
    tx(&mut proxy, 0x710, &[0x85, 0xc1, 0]);
    tx(&mut proxy, 0x484, &[3, 0x0e, 1, 1, 1]);
}

#[test]
fn malformed_error_reply_cannot_become_a_success_response() {
    let mut proxy = new_proxy();
    open(&mut proxy, 5, 0);
    rx(&mut proxy, 0x605, &[16, 0x14, 1, 1]);
    tx(&mut proxy, 0x484, &[3, 0x14, 1, 1]);
    for invalid in [&[3, 0x94][..], &[3, 0x94, 0, 0xff]] {
        rx(&mut proxy, 0x483, invalid);
        assert!(proxy.pending_frame().is_none());
    }
    rx(&mut proxy, 0x483, &[3, 0x94, 0x08, 0xff]);
    tx(&mut proxy, 0x710, &[5, 0x94, 0x08, 0xff]);
}
