//! DeviceNet Vol. 3 Ed. 1.16 §§3-15.2–3; §2-9.3 for acknowledged fragmentation.
use devicenet_core::{CanFrame, MacId, Node, TxOutcome};
use devicenet_host::{ClientError, Group2Proxy, MessageBodyFormat};

fn mac(n: u8) -> MacId {
    MacId::new(n).unwrap()
}
fn frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::new(id, data).unwrap()
}
fn rx(n: &mut impl Node, id: u16, data: &[u8]) {
    n.on_frame(&frame(id, data)).unwrap()
}
fn tx(n: &mut impl Node, id: u16, data: &[u8]) {
    assert_eq!(n.pending_tx(), Some(&frame(id, data)));
    n.tx_result(TxOutcome::Sent);
}
fn new_proxy() -> Group2Proxy<2, 16> {
    Group2Proxy::new(mac(3), mac(0x10), MessageBodyFormat::EightEight).unwrap()
}
fn open(n: &mut impl Node, tool: u8, source: u8) {
    rx(n, 0x780 | u16::from(tool), &[0x10, 0x4b, 2, 0x30 | source]);
    tx(n, 0x750, &[tool, 0xcb, 0, 4, 1, 0]);
}

#[test]
fn tools_see_the_owned_server_and_distinct_virtual_connections() {
    let mut n = new_proxy();
    rx(&mut n, 0x785, &[0x11, 0x4b, 2, 0x30]);
    assert!(n.pending_tx().is_none());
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

    rx(&mut n, 0x605, &[0x50, 0x10, 5, 1, 9, 10, 0]);
    tx(&mut n, 0x710, &[0x45, 0x90, 10, 0]);
    rx(&mut n, 0x646, &[0x10, 0x0e, 5, 1, 9]);
    tx(&mut n, 0x710, &[6, 0x8e, 0xc4, 9]);
    rx(&mut n, 0x605, &[0x10, 0x0e, 5, 1, 4]);
    tx(&mut n, 0x710, &[5, 0x8e, 0x10, 7]);
    rx(&mut n, 0x605, &[0x10, 0x0e, 5, 1, 5]);
    tx(&mut n, 0x710, &[5, 0x8e, 5, 6]);
    rx(&mut n, 0x647, &[0x10, 0x0e, 5, 1, 9]);
    assert!(n.pending_tx().is_none());
    rx(&mut n, 0x787, &[0x10, 0x4c, 1, 0]);
    tx(&mut n, 0x750, &[7, 0x94, 0x16, 0xff]);
    rx(&mut n, 0x786, &[0x10, 0x4c, 1, 0]);
    tx(&mut n, 0x750, &[6, 0xcc]);
    n.on_time(40);
    rx(&mut n, 0x605, &[0x10, 0x0e, 5, 1, 9]);
    assert!(n.pending_tx().is_none());
}

#[test]
fn per_tool_queue_shares_one_explicit_port_with_the_controller() {
    let mut n = new_proxy();
    open(&mut n, 5, 0);
    open(&mut n, 6, 1);
    n.begin_local_transaction().unwrap();
    rx(&mut n, 0x605, &[0x50, 0x0e, 5, 2, 9]);
    rx(&mut n, 0x646, &[0x10, 0x10, 0x31, 1, 1, 7]);
    assert!(n.pending_tx().is_none());
    n.end_local_transaction();
    n.tx_result(TxOutcome::Retry);
    assert!(n.downstream_busy());
    assert_eq!(n.begin_local_transaction(), Err(ClientError::Busy));
    tx(&mut n, 0x484, &[0x43, 0x0e, 5, 2, 9]);
    rx(&mut n, 0x483, &[0x03, 0x8e, 10, 0]);
    assert!(n.pending_tx().is_none());
    rx(&mut n, 0x483, &[0x43, 0x8e, 10, 0]);
    // Both operations can be pending on different links. The scanner gives
    // its next downstream request priority without losing the first reply.
    tx(&mut n, 0x484, &[3, 0x10, 0x31, 1, 1, 7]);
    rx(&mut n, 0x483, &[3, 0x94, 9, 0xff]);
    tx(&mut n, 0x710, &[0x45, 0x8e, 10, 0]);
    tx(&mut n, 0x710, &[6, 0x94, 9, 0xff]);
    assert!(!n.downstream_busy());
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
    tx(&mut n, 0x484, &[0xc3, 0, 0x10, 0x31, 1, 4, 10, 11]);
    tx(&mut n, 0x710, &[0xc5, 0xc1, 0]);
    rx(&mut n, 0x483, &[0xc3, 0xc0, 0]);
    tx(&mut n, 0x484, &[0xc3, 0x81, 12, 13, 14]);
    rx(&mut n, 0x483, &[0xc3, 0xc1, 0]);
    // A long response is also terminated and re-fragmented on the other link.
    rx(&mut n, 0x483, &[0xc3, 0, 0x90, 1, 2, 3, 4, 5]);
    tx(&mut n, 0x484, &[0xc3, 0xc0, 0]);
    rx(&mut n, 0x483, &[0xc3, 0x81, 6, 7, 8]);
    tx(&mut n, 0x484, &[0xc3, 0xc1, 0]);
    tx(&mut n, 0x710, &[0xc5, 0, 0x90, 1, 2, 3, 4, 5]);
    rx(&mut n, 0x605, &[0xd0, 0xc0, 0]);
    tx(&mut n, 0x710, &[0xc5, 0x81, 6, 7, 8]);
    rx(&mut n, 0x605, &[0xd0, 0xc1, 0]);
    assert!(!n.downstream_busy());
    assert!(n.pending_tx().is_none());
    // Replayed final request is ACKed without sending the Set again.
    rx(&mut n, 0x605, &[0xd0, 0x81, 12, 13, 14]);
    tx(&mut n, 0x710, &[0xc5, 0xc1, 0]);
    assert!(n.pending_tx().is_none());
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
    assert!(!n.downstream_busy());
}

#[test]
fn timeout_cannot_deliver_an_old_reply_to_a_new_tool() {
    let mut n = new_proxy();
    open(&mut n, 5, 0);
    open(&mut n, 6, 1);
    rx(&mut n, 0x605, &[16, 14, 1, 1, 1]);
    tx(&mut n, 0x484, &[3, 14, 1, 1, 1]);
    n.on_time(3000);
    tx(&mut n, 0x710, &[5, 0x94, 1, 0xff]);
    assert!(n.downstream_uncertain());
    rx(&mut n, 0x646, &[16, 14, 1, 1, 1]);
    tx(&mut n, 0x710, &[6, 0x94, 2, 0xff]);
    rx(&mut n, 0x483, &[3, 0x8e, 1, 0]);
    assert!(n.pending_tx().is_none());
}

#[test]
fn actual_ucmm_tool_reads_identity_on_actual_group2_only_server() {
    use devicenet_core::{ObjectPath, Request, StaticDictionary};
    use devicenet_device::{Device, DeviceConfig, Identity, NetworkState};
    use devicenet_host::{ClientResponse, UcmmClient, UcmmState};
    fn transfer(source: &mut impl Node, peer: &mut impl Node) -> CanFrame {
        let message = *source.pending_tx().unwrap();
        source.tx_result(TxOutcome::Sent);
        peer.on_frame(&message).unwrap();
        message
    }
    // Vol. 3 Ed. 1.16 §3-15.2 figures 3-15.7–11.
    let identity = Identity {
        vendor_id: 0x1234,
        device_type: 1,
        product_code: 2,
        major_revision: 1,
        minor_revision: 0,
        serial_number: 34,
    };
    let mut server: Device<_> = Device::new(
        DeviceConfig::group2_only(mac(16), identity),
        StaticDictionary::new(),
    );
    for now in [1000, 2000] {
        server.tx_result(TxOutcome::Sent);
        server.on_time(now);
    }
    assert_eq!(server.state(), NetworkState::Online);
    rx(&mut server, 0x486, &[3, 0x4b, 3, 1, 1, 3]);
    tx(&mut server, 0x483, &[3, 0xcb, 0]);
    let mut proxy = new_proxy();
    let mut tool = UcmmClient::<64>::open(mac(5), mac(16), 0).unwrap();
    transfer(&mut tool, &mut proxy);
    transfer(&mut proxy, &mut tool);
    let mut buf = [0u8; 64];
    assert!(tool.take_result(&mut buf).unwrap().is_some());
    assert_eq!(tool.instance(), Some(1));
    tool.explicit(Request {
        service: 0x0e,
        path: ObjectPath {
            class: 1,
            instance: 1,
            attribute: Some(1),
        },
        data: &[],
    })
    .unwrap();
    transfer(&mut tool, &mut proxy);
    transfer(&mut proxy, &mut server);
    transfer(&mut server, &mut proxy);
    transfer(&mut proxy, &mut tool);
    assert_eq!(
        tool.take_result(&mut buf),
        Ok(Some(ClientResponse {
            service: 0x8e,
            len: 2,
            instance: 1,
        }))
    );
    assert_eq!(&buf[..2], [0x34, 0x12]);
    tool.close().unwrap();
    transfer(&mut tool, &mut proxy);
    transfer(&mut proxy, &mut tool);
    assert_eq!(tool.state(), UcmmState::Closed);
    // The real Group 2 ownership and explicit port survive a tool's Close.
    rx(&mut server, 0x484, &[3, 0x0e, 3, 1, 5]);
    tx(&mut server, 0x483, &[3, 0x8e, 1, 3]);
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
    tx(&mut proxy, 0x484, &[0xc3, 0x00, 0x10, 0x31, 1, 4, 10, 11]);
    tx(&mut proxy, 0x710, &[0xc5, 0xc1, 0]);

    // Fragment 0 TX completed, but Fragment 1 has not yet been ACKed/transmitted.
    // The 3000 ms downstream response deadline must NOT be armed yet.
    assert!(proxy.downstream_busy());
    assert!(proxy.next_deadline().is_some_and(|d| d < 3_000));
    proxy.on_time(3_000);
    assert!(!proxy.downstream_uncertain());

    // Early/spurious reply from server while downstream request is still in-flight
    // must be rejected without completing the transaction or notifying the tool.
    rx(&mut proxy, 0x483, &[0x43, 0x90]);
    assert!(proxy.downstream_busy());
    assert_ne!(proxy.pending_tx().map(CanFrame::id), Some(0x710));

    // Complete the retried Fragment 0 -> ACK -> Fragment 1 -> ACK -> genuine reply.
    tx(&mut proxy, 0x484, &[0xc3, 0x00, 0x10, 0x31, 1, 4, 10, 11]);
    rx(&mut proxy, 0x483, &[0xc3, 0xc0, 0]);
    tx(&mut proxy, 0x484, &[0xc3, 0x81, 12, 13, 14]);
    rx(&mut proxy, 0x483, &[0xc3, 0xc1, 0]);
    assert_eq!(proxy.next_deadline(), Some(6_000));

    rx(&mut proxy, 0x483, &[0x43, 0x90]);
    tx(&mut proxy, 0x710, &[0x45, 0x90]);
    assert!(!proxy.downstream_busy());
}

#[test]
fn fragmented_empty_explicit_and_proxy_reply_bit_error_responses() {
    use devicenet_host::local::{LocalIdentity, LocalServer};

    // LocalServer fragmented 0-byte explicit request returns ERROR_RESPONSE (NOT_ENOUGH_DATA).
    let mut local = LocalServer::new(mac(3));
    local
        .configure(
            LocalIdentity {
                vendor_id: 1,
                device_type: 12,
                product_code: 2,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 9,
            },
            "scanner",
        )
        .unwrap();
    rx(&mut local, 0x785, &[3, 0x4b, 0, 0x32]);
    tx(
        &mut local,
        0x743,
        &[5, 0xcb, 0, 4, devicenet_core::UCMM_INSTANCE as u8, 0],
    );
    rx(&mut local, 0x685, &[0x83, 0x00]);
    tx(&mut local, 0x703, &[0x85, 0xc0, 0]);
    rx(&mut local, 0x685, &[0x83, 0x81]);
    tx(&mut local, 0x703, &[0x85, 0xc1, 0]);
    tx(&mut local, 0x703, &[5, 0x94, 0x13, 0xff]);

    // Group2Proxy fragmented request with REPLY_BIT set (0x8E) returns SERVICE_NOT_SUPPORTED.
    let mut proxy = new_proxy();
    open(&mut proxy, 5, 0);
    rx(&mut proxy, 0x605, &[0x90, 0x00, 0x8e, 0x31, 1, 1, 2, 3]);
    tx(&mut proxy, 0x710, &[0x85, 0xc0, 0]);
    rx(&mut proxy, 0x605, &[0x90, 0x81, 4, 5]);
    tx(&mut proxy, 0x710, &[0x85, 0xc1, 0]);
    tx(&mut proxy, 0x710, &[5, 0x94, 0x08, 0xff]);
    assert!(!proxy.downstream_busy());
    assert!(proxy.pending_tx().is_none());

    // Group2Proxy fragmented 0-byte explicit request returns NOT_ENOUGH_DATA.
    rx(&mut proxy, 0x605, &[0x90, 0x00]);
    tx(&mut proxy, 0x710, &[0x85, 0xc0, 0]);
    rx(&mut proxy, 0x605, &[0x90, 0x81]);
    tx(&mut proxy, 0x710, &[0x85, 0xc1, 0]);
    tx(&mut proxy, 0x710, &[5, 0x94, 0x13, 0xff]);
    assert!(!proxy.downstream_busy());
    assert!(proxy.pending_tx().is_none());
}
