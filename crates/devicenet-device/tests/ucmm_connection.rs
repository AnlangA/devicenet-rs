//! UCMM dynamic explicit connection lifecycle, watchdog, and cooldown integration tests.
#![cfg(feature = "ucmm")]

use devicenet_core::{
    CanFrame, CipError, ExplicitError, MacId, ObjectDictionary, Request, TxOutcome,
};
use devicenet_device::{
    Device, DeviceConfig, DeviceMode, Identity, NetworkState, NoStorage, ReceiveBusy,
};

const OPEN_PORT: u16 = 0x780; // client MAC 0
const REPLY_PORT: u16 = 0x745; // server MAC 5
const CLIENT_DATA_PORT: u16 = 0x700; // client source message ID 4, MAC 0
const SERVER_DATA_PORT: u16 = 0x605; // server source message ID 0, MAC 5

#[derive(Default)]
struct Application {
    writes: u8,
}

impl ObjectDictionary for Application {
    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        if request.path.class == 0x64
            && request.path.instance == 1
            && request.path.attribute == Some(2)
            && request.service == 0x0e
        {
            let dest = output.get_mut(..8).ok_or(CipError::ReplyDataTooLarge)?;
            dest.copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
            return Ok(8);
        }
        if request.path.class == 0x64
            && request.path.instance == 1
            && request.path.attribute == Some(1)
            && request.service == 0x10
            && request.data == [42]
        {
            self.writes += 1;
            Ok(0)
        } else {
            Err(CipError::PathDestinationUnknown.into())
        }
    }
}

fn frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::from_raw(id, data).expect("valid test CAN frame")
}

fn online_with_cap<const EXP_CAP: usize>() -> Device<Application, NoStorage, EXP_CAP> {
    let mut device = Device::new(
        DeviceConfig::new(
            MacId::new(5).expect("valid MAC ID"),
            Identity {
                vendor_id: 0x1234,
                product_code: 8,
                device_type: 1,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 41,
            },
        )
        .with_mode(DeviceMode::Ucmm),
        Application::default(),
    );
    device.tx_result(TxOutcome::Sent);
    device.on_time(1000);
    device.tx_result(TxOutcome::Sent);
    device.on_time(2000);
    assert_eq!(
        device.state(),
        NetworkState::Online,
        "UCMM device must transition Online after duplicate MAC check"
    );
    device
}

fn online() -> Device<Application> {
    online_with_cap::<64>()
}

fn exchange<const EXP_CAP: usize>(
    device: &mut Device<Application, NoStorage, EXP_CAP>,
    id: u16,
    request: &[u8],
    reply: CanFrame,
) {
    device
        .on_frame(&frame(id, request))
        .expect("frame accepted");
    assert_eq!(
        device.pending_frame(),
        Some(&reply),
        "expected UCMM response frame"
    );
    device.tx_result(TxOutcome::Sent);
}

#[test]
fn open_negotiates_body_format_and_routes_only_its_peer_and_identifier() {
    // Vol. 3 Ed. 1.16 §§2-2.3, 2-7.1.1, 2-7.2.1–2-7.2.3. The example in §2-7.2.3
    // uses client MAC 0 and server MAC 5. This server negotiates 8/8 and assigns instance 6.
    for source_id in 0..=4 {
        let mut device = online();
        exchange(
            &mut device,
            OPEN_PORT,
            &[0x45, 0x4b, 2, 0x30 | source_id],
            frame(REPLY_PORT, &[0x40, 0xcb, 0, 0, 6, 0]),
        );
        let id = 0x600 | (u16::from(source_id) << 6);
        // The ACK uses the client destination MAC and the negotiated response CAN ID.
        exchange(
            &mut device,
            id,
            &[0xc5, 0, 0x0e, 1, 1, 1, 0, 0],
            frame(SERVER_DATA_PORT, &[0xc0, 0xc0, 0]),
        );
        let other_source_id = 0x600 | (u16::from((source_id + 1) % 5) << 6);
        for (wrong_id, header) in [(id | 1, 5), (id, 4), (other_source_id, 5)] {
            device
                .on_frame(&frame(wrong_id, &[header, 0x0e, 1, 1, 1]))
                .unwrap();
            assert!(device.pending_tx().is_none());
        }
        exchange(
            &mut device,
            id,
            &[0x45, 0x0e, 1, 1, 1],
            frame(SERVER_DATA_PORT, &[0x40, 0x8e, 0x34, 0x12]),
        );
        // Close uses the actual instance ID, even from a different UCMM request originator.
        exchange(
            &mut device,
            OPEN_PORT | 2,
            &[0x45, 0x4c, 6, 0],
            frame(REPLY_PORT, &[0x42, 0xcc]),
        );
        device.on_frame(&frame(id, &[5, 0x0e, 1, 1, 1])).unwrap();
        assert!(device.pending_tx().is_none());
    }
}

#[test]
fn ucmm_rejects_invalid_parameters_and_distinguishes_duplicate_from_full() {
    // Vol. 3 Ed. 1.16 §2-7.2.7, table 2-7.8.
    let mut device = online();
    for (selector, general, additional) in [
        (0x20, 0x20, 1),
        (0xf0, 0x20, 1),
        (0x35, 0x20, 2),
        (0x3f, 0x20, 2),
    ] {
        exchange(
            &mut device,
            OPEN_PORT,
            &[5, 0x4b, 0, selector],
            frame(REPLY_PORT, &[0, 0x94, general, additional]),
        );
    }
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4c, 6, 0],
        frame(REPLY_PORT, &[0, 0x94, 0x16, 0xff]),
    );
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x0e],
        frame(REPLY_PORT, &[0, 0x94, 8, 0xff]),
    );
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0x34],
        frame(REPLY_PORT, &[0, 0xcb, 0, 0, 6, 0]),
    );
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0x34],
        frame(REPLY_PORT, &[0, 0x94, 2, 4]),
    );
    exchange(
        &mut device,
        OPEN_PORT | 1,
        &[5, 0x4b, 0, 0x34],
        frame(REPLY_PORT, &[1, 0x94, 2, 2]),
    );
    exchange(
        &mut device,
        CLIENT_DATA_PORT,
        &[5, 0x0e, 1, 1, 1],
        frame(SERVER_DATA_PORT, &[0, 0x8e, 0x34, 0x12]),
    );
}

#[test]
fn full_tx_mailbox_keeps_pending_reply_and_defers_application_mutation() {
    // Vol. 3 Ed. 1.16 §§2-7.2, 2-7.3; synchronous Node ownership contract.
    let mut device = online();
    device
        .on_frame(&frame(OPEN_PORT, &[5, 0x4b, 0, 0x34]))
        .unwrap();
    let write = frame(CLIENT_DATA_PORT, &[5, 0x10, 0x64, 1, 1, 42]);
    assert_eq!(device.on_frame(&write), Err(ReceiveBusy));
    assert_eq!(device.dictionary().writes, 0);
    assert_eq!(
        device.pending_frame(),
        Some(&frame(REPLY_PORT, &[0, 0xcb, 0, 0, 6, 0]))
    );
    device.tx_result(TxOutcome::Sent);
    device.on_frame(&write).unwrap();
    assert_eq!(device.dictionary().writes, 1);
    device.tx_result(TxOutcome::Retry);
    let close = frame(OPEN_PORT, &[5, 0x4c, 6, 0]);
    assert_eq!(device.on_frame(&close), Err(ReceiveBusy));
    assert_eq!(
        device.pending_frame(),
        Some(&frame(SERVER_DATA_PORT, &[0, 0x90]))
    );
    device.tx_result(TxOutcome::Sent);
    exchange(
        &mut device,
        CLIENT_DATA_PORT,
        &[5, 0x0e, 1, 1, 1],
        frame(SERVER_DATA_PORT, &[0, 0x8e, 0x34, 0x12]),
    );
    exchange(
        &mut device,
        OPEN_PORT,
        close.data(),
        frame(REPLY_PORT, &[0, 0xcc]),
    );
}

#[test]
fn watchdog_expires_the_instance_and_cools_its_message_id() {
    // Vol. 1 Ed. 3.37 §3-4.6.2 (4×EPR); Vol. 3 Ed. 1.16 §3-3 (message ID reuse).
    let mut device = online();
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0x34],
        frame(REPLY_PORT, &[0, 0xcb, 0, 0, 6, 0]),
    );
    device.on_time(12_000);
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4c, 6, 0],
        frame(REPLY_PORT, &[0, 0x94, 0x16, 0xff]),
    );
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0x34],
        frame(REPLY_PORT, &[0, 0xcb, 0, 1, 6, 0]),
    );
    // Disable the new connection watchdog. The first source ID becomes reusable after its
    // extra watchdog interval, and the second remains responsive indefinitely.
    exchange(
        &mut device,
        CLIENT_DATA_PORT,
        &[5, 0x10, 5, 6, 9, 0, 0],
        frame(0x645, &[0, 0x90, 0, 0]),
    );
    device.on_time(100_000);
    exchange(
        &mut device,
        CLIENT_DATA_PORT,
        &[5, 0x0e, 1, 1, 1],
        frame(0x645, &[0, 0x8e, 0x34, 0x12]),
    );
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4c, 6, 0],
        frame(REPLY_PORT, &[0, 0xcc]),
    );
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0x34],
        frame(REPLY_PORT, &[0, 0xcb, 0, 0, 6, 0]),
    );
}

#[test]
fn message_id_cooldown_exhaustion_is_distinct_from_connection_exhaustion() {
    // Vol. 3 Ed. 1.16 §3-3 and table 2-7.8.
    let mut device = online();
    for id in 0..5 {
        exchange(
            &mut device,
            OPEN_PORT,
            &[5, 0x4b, 0, 0x34],
            frame(REPLY_PORT, &[0, 0xcb, 0, id, 6, 0]),
        );
        exchange(
            &mut device,
            OPEN_PORT,
            &[5, 0x4c, 6, 0],
            frame(REPLY_PORT, &[0, 0xcc]),
        );
    }
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0x34],
        frame(REPLY_PORT, &[0, 0x94, 2, 3]),
    );
    device.on_time(11_999);
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0x34],
        frame(REPLY_PORT, &[0, 0x94, 2, 3]),
    );
    device.on_time(12_000);
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0x34],
        frame(REPLY_PORT, &[0, 0xcb, 0, 0, 6, 0]),
    );
}

#[test]
fn port_reset_releases_the_slot_and_preserves_the_identifier_quarantine() {
    // Vol. 3 Ed. 1.16 §3-3. A controller can still recognize the old ID after a reset.
    let mut device = online();
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0x34],
        frame(REPLY_PORT, &[0, 0xcb, 0, 0, 6, 0]),
    );
    device.reset();
    device.tx_result(TxOutcome::Sent);
    device.on_time(3_000);
    device.tx_result(TxOutcome::Sent);
    device.on_time(4_000);
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0x34],
        frame(REPLY_PORT, &[0, 0xcb, 0, 1, 6, 0]),
    );
}

#[test]
fn node_ping_filters_port_and_destination_and_echoes_xid_to_the_can_source() {
    // Vol. 3 Ed. 1.16 §§2-2.3, 2-7.1.1 and table 2-7.5. Group select F asks
    // for a ping without allocating any message ID; its source-ID nibble is irrelevant.
    let mut device = online();
    for (id, request) in [
        (0x77f, &[5, 0x4b, 0, 0xf0][..]),    // unconnected response
        (0x7c0, &[5, 0x4b, 0, 0xf0]),        // outside the request port
        (0x600, &[5, 0x4b, 0, 0xf0]),        // connected ID without a connection
        (OPEN_PORT, &[0x3f, 0x4b, 0, 0xf0]), // MAC 63 is a different destination
        (OPEN_PORT, &[0x85, 0x4b, 0, 0xf0]), // fragmented
        (OPEN_PORT, &[5, 0xcb, 0, 0xf0]),    // response service
        (OPEN_PORT, &[5]),                   // missing service
    ] {
        device.on_frame(&frame(id, request)).unwrap();
        assert!(device.pending_tx().is_none());
    }
    for xid in [0, 0x40] {
        exchange(
            &mut device,
            OPEN_PORT | 0x3f,
            &[xid | 5, 0x4b, 0x82, 0xff],
            frame(REPLY_PORT, &[xid | 0x3f, 0x94, 0x20, 1]),
        );
    }
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0],
        frame(REPLY_PORT, &[0, 0x94, 0x13, 0xff]),
    );
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0xf0, 0],
        frame(REPLY_PORT, &[0, 0x94, 0x15, 0xff]),
    );
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0x34],
        frame(REPLY_PORT, &[0, 0xcb, 0, 0, 6, 0]),
    );
}

#[test]
fn node_ping_while_tx_is_pending_does_not_replace_open_or_refresh_watchdog() {
    // Vol. 3 Ed. 1.16 table 2-7.5 and Vol. 1 Ed. 3.37 §3-4.6.2.
    let mut device = online();
    device
        .on_frame(&frame(OPEN_PORT, &[5, 0x4b, 0, 0x34]))
        .unwrap();
    let ping = frame(OPEN_PORT | 1, &[0x45, 0x4b, 0, 0xf3]);
    assert_eq!(device.on_frame(&ping), Err(ReceiveBusy));
    assert_eq!(
        device.pending_frame(),
        Some(&frame(REPLY_PORT, &[0, 0xcb, 0, 0, 6, 0]))
    );
    device.tx_result(TxOutcome::Sent);
    device.on_time(11_999);
    exchange(
        &mut device,
        ping.id().raw(),
        ping.data(),
        frame(REPLY_PORT, &[0x41, 0x94, 0x20, 1]),
    );
    device.on_time(12_000);
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4c, 6, 0],
        frame(REPLY_PORT, &[0, 0x94, 0x16, 0xff]),
    );
}

// Vol. 3 Ed. 1.16 §§2-7.1.1, 2-7.2.3, 2-9.3. Group 3 puts the transmitting
// node in the CAN ID and the receiver in the MAC/XID header on every fragment and ACK.
#[test]
fn group_three_fragmented_response_uses_the_negotiated_ports_and_peer_header() {
    let mut device = online_with_cap::<34>();
    device
        .on_frame(&frame(OPEN_PORT, &[5, 0x4b, 0, 0x34]))
        .unwrap();
    assert_eq!(
        device.pending_frame(),
        Some(&frame(REPLY_PORT, &[0, 0xcb, 0, 0, 6, 0]))
    );
    device.tx_result(TxOutcome::Sent);
    device
        .on_frame(&frame(CLIENT_DATA_PORT, &[5, 0x0e, 5, 6, 8]))
        .unwrap();
    assert_eq!(
        device.pending_frame(),
        Some(&frame(SERVER_DATA_PORT, &[0, 0x8e, 34, 0]))
    );
    device.tx_result(TxOutcome::Sent);
    device
        .on_frame(&frame(CLIENT_DATA_PORT, &[0x45, 0x0e, 0x64, 1, 2]))
        .unwrap();
    assert_eq!(
        device.pending_frame(),
        Some(&frame(SERVER_DATA_PORT, &[0xc0, 0, 0x8e, 1, 2, 3, 4, 5]))
    );
    device.tx_result(TxOutcome::Sent);
    device
        .on_frame(&frame(CLIENT_DATA_PORT, &[0x85, 0xc0, 0]))
        .unwrap();
    assert!(device.pending_tx().is_none()); // Incorrect XID.
    device
        .on_frame(&frame(CLIENT_DATA_PORT, &[0xc5, 0xc0, 0]))
        .unwrap();
    assert_eq!(
        device.pending_frame(),
        Some(&frame(SERVER_DATA_PORT, &[0xc0, 0x81, 6, 7, 8]))
    );
    device.tx_result(TxOutcome::Sent);
    device
        .on_frame(&frame(CLIENT_DATA_PORT, &[0xc5, 0xc1, 0]))
        .unwrap();
    assert!(device.pending_tx().is_none());
}

#[test]
fn ucmm_management_rejects_self_peer_mac_without_mutating_connections() {
    // Vol. 3 Ed. 1.16 §2-7.2.1: peer == local must be rejected cleanly.
    let mut device = online();
    let self_open = OPEN_PORT | 5; // peer MAC 5 == server MAC 5
    exchange(
        &mut device,
        self_open,
        &[5, 0x4b, 0, 0x30],
        frame(REPLY_PORT, &[5, 0x94, 0x20, 0xff]),
    );
    let mut out = [0u8; 4];
    assert_eq!(
        device.dispatch(Request::get_attribute(5, 6, 1), &mut out),
        Err(CipError::ObjectDoesNotExist.into())
    );

    // Open legitimately from peer MAC 0, then verify peer == local cannot UCMM_CLOSE instance 6.
    exchange(
        &mut device,
        OPEN_PORT,
        &[5, 0x4b, 0, 0x30],
        frame(REPLY_PORT, &[0, 0xcb, 0, 0, 6, 0]),
    );
    exchange(
        &mut device,
        self_open,
        &[5, 0x4c, 6, 0],
        frame(REPLY_PORT, &[5, 0x94, 0x20, 0xff]),
    );
    assert_eq!(
        device.dispatch(Request::get_attribute(5, 6, 1), &mut out),
        Ok(1)
    );
    assert_eq!(out[0], 3); // Established
}

#[cfg(feature = "poll")]
fn make_ucmm_poll_device() -> Device<impl ObjectDictionary, NoStorage, 64, 16> {
    use devicenet_core::{AssemblyEndpoint, IoMapping};

    struct PollApp;
    impl ObjectDictionary for PollApp {
        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
            if req.path.class == 4 && req.path.instance == 8 && req.path.attribute == Some(3) {
                *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = 0x77;
                return Ok(1);
            }
            Err(CipError::PathDestinationUnknown.into())
        }
    }

    let mut dev = Device::<PollApp, NoStorage, 64, 16>::new(
        DeviceConfig::ucmm(
            MacId::new(5).expect("valid MAC ID"),
            Identity {
                vendor_id: 0x1234,
                product_code: 8,
                device_type: 1,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 41,
            },
        ),
        PollApp,
    );
    dev.configure_poll(IoMapping::new(AssemblyEndpoint::new(8, 1), None))
        .expect("poll mapping accepted");
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    assert_eq!(
        dev.state(),
        NetworkState::Online,
        "device must reach Online after DupMAC waits"
    );
    dev
}

#[cfg(feature = "poll")]
#[test]
fn ucmm_deferred_delete_waits_for_established_child_io_and_closes_when_child_ends() {
    let mut dev = make_ucmm_poll_device();

    // Open UCMM (instance 6), allocate Poll (instance 2) as child, set UCMM WTA = DeferredDelete (3),
    // UCMM EPR = 100 (400 ms), and Poll EPR = 500 (2000 ms).
    dev.on_frame(&frame(OPEN_PORT, &[5, 0x4b, 0, 0x30]))
        .unwrap();
    assert_eq!(
        dev.pending_frame(),
        Some(&frame(REPLY_PORT, &[0, 0xcb, 0, 0, 6, 0]))
    );
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&frame(0x600, &[5, 0x4b, 3, 1, 2, 1])).unwrap();
    assert_eq!(dev.pending_frame(), Some(&frame(0x605, &[0, 0xcb, 0])));
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&frame(0x600, &[5, 0x10, 5, 6, 12, 3]))
        .unwrap();
    assert_eq!(dev.pending_frame(), Some(&frame(0x605, &[0, 0x90])));
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&frame(0x600, &[5, 0x10, 5, 6, 9, 100, 0]))
        .unwrap();
    assert_eq!(dev.pending_frame(), Some(&frame(0x605, &[0, 0x90, 100, 0])));
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&frame(0x600, &[5, 0x10, 5, 2, 9, 0xf4, 0x01]))
        .unwrap();
    assert_eq!(
        dev.pending_frame(),
        Some(&frame(0x605, &[0, 0x90, 0xf4, 0x01]))
    );
    dev.tx_result(TxOutcome::Sent);

    // Advance past UCMM watchdog (400 ms) while Poll is Established -> UCMM enters DeferredDelete (5)!
    dev.on_time(2_500);
    let mut out = [0u8; 4];
    assert_eq!(
        dev.dispatch(Request::get_attribute(5, 6, 1), &mut out),
        Ok(1)
    );
    assert_eq!(out[0], 5, "UCMM must enter DeferredDelete (5)");

    // Deleting child Poll (0x05/2) must close DeferredDelete UCMM immediately.
    assert_eq!(
        dev.dispatch(
            Request::service(devicenet_core::protocol::service::DELETE, 5, 2, &[]),
            &mut out
        ),
        Ok(0)
    );
    assert_eq!(
        dev.dispatch(Request::get_attribute(5, 6, 1), &mut out),
        Err(CipError::ObjectDoesNotExist.into())
    );
}

#[cfg(feature = "poll")]
#[test]
fn ucmm_deferred_delete_closes_when_child_io_watchdog_expires() {
    let mut dev = make_ucmm_poll_device();

    dev.on_frame(&frame(OPEN_PORT, &[5, 0x4b, 0, 0x30]))
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&frame(0x600, &[5, 0x4b, 3, 1, 2, 1])).unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&frame(0x600, &[5, 0x10, 5, 6, 12, 3]))
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&frame(0x600, &[5, 0x10, 5, 6, 9, 100, 0]))
        .unwrap();
    dev.tx_result(TxOutcome::Sent);
    dev.on_frame(&frame(0x600, &[5, 0x10, 5, 2, 9, 200, 0]))
        .unwrap();
    dev.tx_result(TxOutcome::Sent);

    // UCMM expires at 2_000 + 400 = 2_400 while Poll (10_000 ms initial pre-consumption) stays Established.
    dev.on_time(2_500);
    let mut out = [0u8; 4];
    assert_eq!(
        dev.dispatch(Request::get_attribute(5, 6, 1), &mut out),
        Ok(1)
    );
    assert_eq!(out[0], 5);

    // Poll expires at 12_000 ms (TimedOut) -> child_connections becomes None -> UCMM closes!
    dev.on_time(12_000);
    assert_eq!(
        dev.dispatch(Request::get_attribute(5, 6, 1), &mut out),
        Err(CipError::ObjectDoesNotExist.into())
    );
}

#[cfg(feature = "poll")]
#[test]
fn predefined_explicit_is_the_parent_even_when_allocation_arrives_over_ucmm() {
    // Vol. 3 figure 3-5.3, Vol. 1 table 3-4.25. Instance 6 has no child
    // when the controller also allocated instance 1 in the same request.
    let mut dev = make_ucmm_poll_device();
    for (id, request, reply) in [
        (
            OPEN_PORT,
            &[5, 0x4b, 0, 0x30][..],
            frame(REPLY_PORT, &[0, 0xcb, 0, 0, 6, 0]),
        ),
        (0x600, &[5, 0x4b, 3, 1, 3, 1], frame(0x605, &[0, 0xcb, 0])),
        (0x600, &[5, 0x10, 5, 6, 12, 3], frame(0x605, &[0, 0x90])),
        (
            0x600,
            &[5, 0x10, 5, 6, 9, 100, 0],
            frame(0x605, &[0, 0x90, 100, 0]),
        ),
        (
            0x600,
            &[5, 0x10, 5, 2, 9, 100, 0],
            frame(0x605, &[0, 0x90, 100, 0]),
        ),
    ] {
        dev.on_frame(&frame(id, request)).unwrap();
        assert_eq!(dev.pending_frame(), Some(&reply));
        dev.tx_result(TxOutcome::Sent);
    }
    dev.on_time(2_400);
    let mut out = [0u8; 1];
    assert_eq!(
        dev.dispatch(Request::get_attribute(5, 6, 1), &mut out),
        Err(CipError::ObjectDoesNotExist.into())
    );
    for instance in [1, 2] {
        assert_eq!(
            dev.dispatch(Request::get_attribute(5, instance, 1), &mut out),
            Ok(1)
        );
        assert_eq!(out, [3]);
    }
}

#[test]
fn delete_with_an_attribute_never_deletes_the_dynamic_instance() {
    use devicenet_core::ObjectPath;
    let mut dev = online();
    exchange(
        &mut dev,
        OPEN_PORT,
        &[5, 0x4B, 0, 0x34],
        frame(REPLY_PORT, &[0, 0xCB, 0, 0, 6, 0]),
    );
    for attr in [0, 1, 9, u16::MAX] {
        let req = Request::new(9, ObjectPath::attribute(5, 6, attr), &[]);
        assert_eq!(
            dev.dispatch(req, &mut []),
            Err(CipError::PathSegmentError.into())
        );
    }
    exchange(
        &mut dev,
        CLIENT_DATA_PORT,
        &[5, 0x0E, 5, 6, 1],
        frame(SERVER_DATA_PORT, &[0, 0x8E, 3]),
    );
}

#[cfg(feature = "multiple-service-packet")]
#[test]
fn self_delete_on_group_three_matches_original_ack_id_and_destination() {
    // The request MAC (5) and the response MAC (0) differ on Group 3.
    let mut dev = online();
    exchange(
        &mut dev,
        OPEN_PORT,
        &[5, 0x4B, 0, 0x34],
        frame(REPLY_PORT, &[0, 0xCB, 0, 0, 6, 0]),
    );
    for (control, bytes) in [
        (0, &[10, 2, 1, 1, 0, 4][..]),
        (0x41, &[0, 9, 2, 0x20, 5, 0x24]),
        (0x82, &[6]),
    ] {
        let mut req = vec![0xC5, control];
        req.extend_from_slice(bytes);
        exchange(
            &mut dev,
            CLIENT_DATA_PORT,
            &req,
            frame(SERVER_DATA_PORT, &[0xC0, 0xC0 | (control & 0x3F), 0]),
        );
    }
    assert_eq!(
        dev.pending_frame(),
        Some(&frame(SERVER_DATA_PORT, &[0xC0, 0, 0x8A, 1, 0, 4, 0, 0x89]))
    );
    dev.tx_result(TxOutcome::Sent);
    // Another open cannot steal the return path. Node ping must still work.
    exchange(
        &mut dev,
        OPEN_PORT,
        &[5, 0x4B, 0, 0x34],
        frame(REPLY_PORT, &[0, 0x94, 2, 2]),
    );
    exchange(
        &mut dev,
        OPEN_PORT,
        &[5, 0x4B, 0, 0xF0],
        frame(REPLY_PORT, &[0, 0x94, 0x20, 1]),
    );
    for (id, hdr) in [(0x701, 0xC5), (0x700, 0xC0), (0x700, 0x85)] {
        dev.on_frame(&frame(id, &[hdr, 0xC0, 0])).unwrap();
        assert!(dev.pending_frame().is_none());
    }
    exchange(
        &mut dev,
        CLIENT_DATA_PORT,
        &[0xC5, 0xC0, 0],
        frame(SERVER_DATA_PORT, &[0xC0, 0x81, 0, 0, 0]),
    );
    dev.on_frame(&frame(CLIENT_DATA_PORT, &[0xC5, 0xC1, 0]))
        .unwrap();
    assert_eq!(
        dev.dispatch(Request::get_attribute(5, 6, 1), &mut [0]),
        Err(CipError::ObjectDoesNotExist.into())
    );
}
