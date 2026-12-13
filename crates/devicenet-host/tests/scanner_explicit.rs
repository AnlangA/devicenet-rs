//! Long fragmented explicit messaging integration tests for [`Scanner`].

use devicenet_core::{
    AssemblyEndpoint, CipError, ExplicitError, IoMapping, MacId, Node, ObjectDictionary,
    PredefinedConnection, Request, TxCompletion, TxOutcome,
};
use devicenet_device::{Device, DeviceConfig, DeviceMode, Identity, NoStorage};
use devicenet_host::ClientError;
use devicenet_host::LinkState;
use devicenet_host::io::{AckPolicy, IoChannelConfig, TriggerDirection};
use devicenet_host::scanner::{PeerConfig, PeerStatus, Scanner, ScannerError};

#[derive(Default)]
struct Echo {
    calls: usize,
}

impl ObjectDictionary for Echo {
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        if req.service != 0x42 || req.path.class != 0x64 {
            return Err(CipError::ServiceNotSupported.into());
        }
        self.calls += 1;
        out.get_mut(..req.data.len())
            .ok_or(CipError::ReplyDataTooLarge)?
            .copy_from_slice(req.data);
        Ok(req.data.len())
    }
}

#[test]
fn scanner_reassembles_long_responses_and_fragmented_requests_over_both_transports() {
    // Vol. 3 Ed. 1.16 §§2-9.3 and 3-15.1. Each leg crosses the 64-fragment count wrap.
    for (mode, status) in [
        (DeviceMode::Group2Only, PeerStatus::OnlineGroup2),
        (DeviceMode::Ucmm, PeerStatus::OnlineUcmm),
    ] {
        let remote = MacId::new(2).unwrap();
        let mut device = Device::<_, NoStorage, 512, 16>::new(
            DeviceConfig::new(
                remote,
                Identity {
                    vendor_id: 1,
                    device_type: 1,
                    product_code: 1,
                    major_revision: 1,
                    minor_revision: 0,
                    serial_number: 1,
                },
            )
            .with_mode(mode),
            Echo::default(),
        );
        let mut scanner = Scanner::<1, 0, 512, 1>::new(MacId::new(1).unwrap());
        for t in [1_000, 2_000] {
            device.tx_result(TxOutcome::Sent);
            device.on_time(t);
        }
        scanner.add(remote, PeerConfig::default()).unwrap();
        scanner.on_time(2_000);
        scanner.set_link_state(LinkState::Online).unwrap();
        let mut now = 2_000;
        for _ in 0..80 {
            let _ = pump(&mut scanner, &mut device);
            if scanner.status(remote) == Some(status) {
                break;
            }
            now = scanner.next_deadline().unwrap().max(now + 1);
            scanner.on_time(now);
            device.on_time(now);
        }
        assert_eq!(scanner.status(remote), Some(status));
        let data = core::array::from_fn::<_, 400, _>(|i| u8::try_from((i * 13) % 251).unwrap());
        let req = Request::service(0x42, 0x64, 1, &data);
        scanner.explicit(remote, req).unwrap();
        let count = pump(&mut scanner, &mut device);
        assert!(
            count > 240,
            "400-byte round trip must cross the 64-fragment counter wrap"
        );
        assert_eq!(device.dictionary_mut().calls, 1);
        assert_eq!(
            scanner.take_response(remote, &mut [0; 8]),
            Err(ScannerError::BufferTooSmall { required: 400 })
        );
        let mut result = [0; 400];
        assert_eq!(scanner.take_response(remote, &mut result), Ok(Some(400)));
        assert_eq!(data, result);
    }
}

#[test]
fn scanner_cos_ack_suppress_release_and_explicit_timeout_against_real_device() {
    // Vol. 3 Ed. 1.16 §3-5.3.1 Table 3-5.5: Scanner must strip ACK_SUPPRESS on 0x4C release,
    // and preserve explicit ClientError::Timeout when the peer recovers.
    let remote = MacId::new(2).unwrap();
    let mut device = Device::<_, NoStorage, 64, 16>::new(
        DeviceConfig::new(
            remote,
            Identity {
                vendor_id: 1,
                device_type: 1,
                product_code: 1,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 1,
            },
        )
        .with_mode(DeviceMode::Group2Only),
        Echo::default(),
    );
    device
        .configure_predefined(
            PredefinedConnection::ChangeOfState,
            IoMapping::new(AssemblyEndpoint::new(1, 0), AssemblyEndpoint::new(1, 0)),
        )
        .unwrap();
    for t in [1_000, 2_000] {
        device.tx_result(TxOutcome::Sent);
        device.on_time(t);
    }

    let mut scanner = Scanner::<1, 1, 64, 16, 1, 0>::new(MacId::new(1).unwrap());
    scanner.add(remote, PeerConfig::default()).unwrap();
    scanner
        .configure_io(IoChannelConfig::change_of_state(
            remote,
            AckPolicy::Unacknowledged,
            TriggerDirection::InputOnly,
            0,
            0,
            100,
        ))
        .unwrap();
    scanner.on_time(2_000);
    scanner.set_link_state(LinkState::Online).unwrap();

    let mut now = 2_000u64;
    for _ in 0..40 {
        let _ = pump(&mut scanner, &mut device);
        if scanner.status(remote) == Some(PeerStatus::OnlineGroup2) {
            break;
        }
        now = scanner.next_deadline().unwrap().max(now + 1);
        scanner.on_time(now);
        device.on_time(now);
    }
    assert_eq!(scanner.status(remote), Some(PeerStatus::OnlineGroup2));

    // Remove peer -> Release (0x4C) must strip ACK_SUPPRESS and be accepted cleanly by Device.
    scanner.remove(remote).unwrap();
    let _ = pump(&mut scanner, &mut device);
    assert_eq!(scanner.status(remote), None);

    // Re-add peer, bring online, then drop its response so Scanner explicit times out -> preserved!
    scanner.add(remote, PeerConfig::default()).unwrap();
    for _ in 0..40 {
        let _ = pump(&mut scanner, &mut device);
        if scanner.status(remote) == Some(PeerStatus::OnlineGroup2) {
            break;
        }
        now = scanner.next_deadline().unwrap().max(now + 1);
        scanner.on_time(now);
        device.on_time(now);
    }
    assert_eq!(scanner.status(remote), Some(PeerStatus::OnlineGroup2));
    scanner
        .explicit(remote, Request::get_attribute(1, 1, 1))
        .unwrap();
    let p = scanner.pending_tx().unwrap();
    let tok = p.token;
    assert_eq!(
        scanner.complete_tx(tok, TxOutcome::Sent),
        TxCompletion::Applied
    );
    scanner.on_time(now + 1_000);
    assert_eq!(scanner.status(remote), Some(PeerStatus::Recovering));
    let mut out = [0u8; 16];
    assert_eq!(
        scanner.take_response(remote, &mut out),
        Err(ScannerError::Protocol(ClientError::Timeout))
    );
}

#[test]
fn scanner_completed_unconsumed_explicit_survives_offline_and_reopen() {
    for (mode, status) in [
        (DeviceMode::Group2Only, PeerStatus::OnlineGroup2),
        (DeviceMode::Ucmm, PeerStatus::OnlineUcmm),
    ] {
        let remote = MacId::new(2).unwrap();
        let mut device = Device::<_, NoStorage, 64, 16>::new(
            DeviceConfig::new(
                remote,
                Identity {
                    vendor_id: 1,
                    device_type: 1,
                    product_code: 1,
                    major_revision: 1,
                    minor_revision: 0,
                    serial_number: 1,
                },
            )
            .with_mode(mode),
            Echo::default(),
        );
        for t in [1_000, 2_000] {
            device.tx_result(TxOutcome::Sent);
            device.on_time(t);
        }

        let mut scanner = Scanner::<1, 0, 64, 1>::new(MacId::new(1).unwrap());
        scanner.add(remote, PeerConfig::default()).unwrap();
        scanner.on_time(2_000);
        scanner.set_link_state(LinkState::Online).unwrap();

        let mut now = 2_000u64;
        for _ in 0..40 {
            let _ = pump(&mut scanner, &mut device);
            if scanner.status(remote) == Some(status) {
                break;
            }
            now = scanner.next_deadline().unwrap().max(now + 1);
            scanner.on_time(now);
            device.on_time(now);
        }
        assert_eq!(scanner.status(remote), Some(status));

        let payload = [0xAA, 0xBB, 0xCC];
        scanner
            .explicit(remote, Request::service(0x42, 0x64, 1, &payload))
            .unwrap();
        let _ = pump(&mut scanner, &mut device);
        assert_eq!(device.dictionary_mut().calls, 1);

        // Link drops Offline and then recovers/re-opens before the application calls take_response.
        scanner.set_link_state(LinkState::Offline).unwrap();
        assert_eq!(scanner.status(remote), Some(PeerStatus::Recovering));
        scanner.set_link_state(LinkState::Online).unwrap();
        for _ in 0..40 {
            let _ = pump(&mut scanner, &mut device);
            if scanner.status(remote) == Some(status) {
                break;
            }
            now = scanner.next_deadline().unwrap().max(now + 1);
            scanner.on_time(now);
            device.on_time(now);
        }
        assert_eq!(scanner.status(remote), Some(status));

        let mut out = [0u8; 16];
        assert_eq!(
            scanner.take_response(remote, &mut out),
            Ok(Some(payload.len())),
            "completed unconsumed explicit reply must survive Offline -> re-open for {mode:?}"
        );
        assert_eq!(&out[..payload.len()], &payload);
    }
}

fn make_echo_device(
    mac: MacId,
    mode: DeviceMode,
    poll_mapping: Option<IoMapping>,
) -> Device<Echo, NoStorage, 64, 16> {
    let mut dev = Device::<Echo, NoStorage, 64, 16>::new(
        DeviceConfig::new(
            mac,
            devicenet_device::Identity {
                vendor_id: 1,
                device_type: 1,
                product_code: 1,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 1,
            },
        )
        .with_mode(mode),
        Echo::default(),
    );
    if let Some(mapping) = poll_mapping {
        dev.configure_poll(mapping)
            .expect("poll mapping must configure");
    }
    for t in [1_000, 2_000] {
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(t);
    }
    dev
}

fn drive_until_status<const N: usize, const C: usize, const IO_CAP: usize, const T: usize>(
    scanner: &mut Scanner<N, C, 64, IO_CAP, T, 0>,
    device: &mut Device<Echo, NoStorage, 64, 16>,
    remote: MacId,
    target: PeerStatus,
    now: &mut u64,
) {
    'outer: for _ in 0..160 {
        for _ in 0..64 {
            if scanner.status(remote) == Some(target) {
                break 'outer;
            }
            let mut moved = false;
            if let Some(pending) = scanner.pending_tx() {
                let (token, frame) = (pending.token, *pending.frame);
                assert_eq!(
                    scanner.complete_tx(token, TxOutcome::Sent),
                    TxCompletion::Applied,
                    "scanner TX token must apply"
                );
                device.on_frame(&frame).expect("device accepts frame");
                moved = true;
            }
            if scanner.status(remote) == Some(target) {
                break 'outer;
            }
            if let Some(pending) = device.pending_tx() {
                let (token, frame) = (pending.token, *pending.frame);
                assert_eq!(
                    device.complete_tx(token, TxOutcome::Sent),
                    TxCompletion::Applied,
                    "device TX token must apply"
                );
                scanner.on_frame(&frame).expect("scanner accepts frame");
                moved = true;
            }
            if !moved {
                break;
            }
        }
        *now = scanner
            .next_deadline()
            .expect("scanner must have active deadline")
            .max(*now + 1);
        scanner.on_time(*now);
        device.on_time(*now);
    }
    assert_eq!(
        scanner.status(remote),
        Some(target),
        "peer failed to reach {target:?}"
    );
}

fn pump_two<const N: usize, const C: usize>(
    scanner: &mut Scanner<N, C, 64, 16, 1, 0>,
    a: &mut Device<Echo, NoStorage, 64, 16>,
    b: &mut Device<Echo, NoStorage, 64, 16>,
) {
    for _ in 0..256 {
        let mut moved = false;
        if let Some(p) = scanner.pending_tx() {
            let (tok, f) = (p.token, *p.frame);
            assert_eq!(
                scanner.complete_tx(tok, TxOutcome::Sent),
                TxCompletion::Applied,
                "scanner TX token must apply"
            );
            a.on_frame(&f).expect("a accepts");
            b.on_frame(&f).expect("b accepts");
            moved = true;
        }
        if let Some(p) = a.pending_tx() {
            let (tok, f) = (p.token, *p.frame);
            assert_eq!(
                a.complete_tx(tok, TxOutcome::Sent),
                TxCompletion::Applied,
                "device A TX token must apply"
            );
            scanner.on_frame(&f).expect("scanner accepts");
            b.on_frame(&f).expect("b accepts");
            moved = true;
        }
        if let Some(p) = b.pending_tx() {
            let (tok, f) = (p.token, *p.frame);
            assert_eq!(
                b.complete_tx(tok, TxOutcome::Sent),
                TxCompletion::Applied,
                "device B TX token must apply"
            );
            scanner.on_frame(&f).expect("scanner accepts");
            a.on_frame(&f).expect("a accepts");
            moved = true;
        }
        if !moved {
            break;
        }
    }
}

#[test]
fn scanner_preserved_response_survives_buffer_too_small_and_reopen() {
    let remote = MacId::new(2).unwrap();
    let mut ucmm_dev = make_echo_device(remote, DeviceMode::Ucmm, None);
    let mut scanner = Scanner::<1, 0, 64, 1>::new(MacId::new(1).unwrap());
    scanner.add(remote, PeerConfig::default()).unwrap();
    scanner.on_time(2_000);
    scanner.set_link_state(LinkState::Online).unwrap();

    let mut now = 2_000u64;
    drive_until_status(
        &mut scanner,
        &mut ucmm_dev,
        remote,
        PeerStatus::OnlineUcmm,
        &mut now,
    );

    let payload20: [u8; 20] = core::array::from_fn(|i| u8::try_from(i + 1).unwrap());
    scanner
        .explicit(remote, Request::service(0x42, 0x64, 1, &payload20))
        .unwrap();
    let _ = pump(&mut scanner, &mut ucmm_dev);
    assert_eq!(
        scanner.take_response(remote, &mut [0u8; 4]),
        Err(ScannerError::BufferTooSmall { required: 20 })
    );

    scanner.set_link_state(LinkState::Offline).unwrap();
    scanner.set_link_state(LinkState::Online).unwrap();
    drive_until_status(
        &mut scanner,
        &mut ucmm_dev,
        remote,
        PeerStatus::OnlineUcmm,
        &mut now,
    );
    assert_eq!(
        scanner.take_response(remote, &mut [0u8; 4]),
        Err(ScannerError::BufferTooSmall { required: 20 })
    );
    let mut out20 = [0u8; 20];
    assert_eq!(scanner.take_response(remote, &mut out20), Ok(Some(20)));
    assert_eq!(out20, payload20);
    assert_eq!(scanner.take_response(remote, &mut out20), Ok(None));
}

#[test]
fn scanner_group2_fallback_handoff_preserves_unconsumed_explicit() {
    let remote = MacId::new(2).unwrap();
    let mut ucmm_dev = make_echo_device(remote, DeviceMode::Ucmm, None);
    let mut scanner = Scanner::<1, 0, 64, 1>::new(MacId::new(1).unwrap());
    scanner.add(remote, PeerConfig::default()).unwrap();
    scanner.on_time(2_000);
    scanner.set_link_state(LinkState::Online).unwrap();

    let mut now = 2_000u64;
    drive_until_status(
        &mut scanner,
        &mut ucmm_dev,
        remote,
        PeerStatus::OnlineUcmm,
        &mut now,
    );

    let first = [0x11, 0x22, 0x33];
    scanner
        .explicit(remote, Request::service(0x42, 0x64, 1, &first))
        .unwrap();
    let _ = pump(&mut scanner, &mut ucmm_dev);

    scanner.set_link_state(LinkState::Offline).unwrap();
    let mut g2_dev = make_echo_device(remote, DeviceMode::Group2Only, None);
    g2_dev.on_time(now);
    scanner.set_link_state(LinkState::Online).unwrap();
    drive_until_status(
        &mut scanner,
        &mut g2_dev,
        remote,
        PeerStatus::OnlineGroup2,
        &mut now,
    );

    let mut out = [0u8; 16];
    assert_eq!(scanner.take_response(remote, &mut out), Ok(Some(3)));
    assert_eq!(&out[..3], &first);
    assert_eq!(scanner.take_response(remote, &mut out), Ok(None));

    let second = [0x44, 0x55, 0x66, 0x77];
    scanner
        .explicit(remote, Request::service(0x42, 0x64, 1, &second))
        .unwrap();
    let _ = pump(&mut scanner, &mut g2_dev);
    assert_eq!(scanner.take_response(remote, &mut out), Ok(Some(4)));
    assert_eq!(&out[..4], &second);

    // Consume Group2Side::Preserved mid-fallback while PeerStatus::Allocating.
    let third = [0x88, 0x99];
    scanner
        .explicit(remote, Request::service(0x42, 0x64, 1, &third))
        .unwrap();
    let _ = pump(&mut scanner, &mut g2_dev);
    scanner.set_link_state(LinkState::Offline).unwrap();
    scanner.set_link_state(LinkState::Online).unwrap();
    drive_until_status(
        &mut scanner,
        &mut g2_dev,
        remote,
        PeerStatus::Allocating,
        &mut now,
    );
    assert_eq!(scanner.take_response(remote, &mut out), Ok(Some(2)));
    assert_eq!(&out[..2], &third);
    assert_eq!(scanner.take_response(remote, &mut out), Ok(None));
    drive_until_status(
        &mut scanner,
        &mut g2_dev,
        remote,
        PeerStatus::OnlineGroup2,
        &mut now,
    );
    assert_eq!(scanner.take_response(remote, &mut out), Ok(None));
    let fourth = [0xAB, 0xCD];
    scanner
        .explicit(remote, Request::service(0x42, 0x64, 1, &fourth))
        .unwrap();
    let _ = pump(&mut scanner, &mut g2_dev);
    assert_eq!(scanner.take_response(remote, &mut out), Ok(Some(2)));
    assert_eq!(&out[..2], &fourth);
}

#[test]
fn ioscanner_zeroslot_channels_recycle_at_capacity() {
    use devicenet_host::io::{IoError, IoKind, IoScanner};

    let local = MacId::new(1).unwrap();
    let m2 = MacId::new(2).unwrap();
    let m3 = MacId::new(3).unwrap();
    let m4 = MacId::new(4).unwrap();
    let m5 = MacId::new(5).unwrap();

    let mut io = IoScanner::<2, 16, 0>::new(local);
    assert!(io.is_empty());
    assert_eq!(io.len(), 0);
    io.attach_established(IoChannelConfig::poll(m2, 2, 2, 100, 100))
        .unwrap();
    io.attach_established(IoChannelConfig::poll(m3, 2, 2, 100, 100))
        .unwrap();
    assert_eq!(io.len(), 2);
    assert!(!io.is_empty());
    assert_eq!(
        io.attach_established(IoChannelConfig::poll(m4, 2, 2, 100, 100)),
        Err(IoError::Full)
    );
    io.detach(m2, IoKind::Poll).unwrap();
    io.detach(m3, IoKind::Poll).unwrap();
    assert!(io.is_empty());
    assert_eq!(io.len(), 0);
    io.attach_established(IoChannelConfig::poll(m4, 2, 2, 100, 100))
        .unwrap();
    io.attach_established(IoChannelConfig::poll(m5, 2, 2, 100, 100))
        .unwrap();
    assert_eq!(io.len(), 2);
}

#[test]
fn scanner_zeroslot_peers_and_io_channels_recycle_cleanly_at_capacity() {
    use devicenet_host::io::{IoKind, IoStatus};

    let local = MacId::new(1).unwrap();
    let m2 = MacId::new(2).unwrap();
    let m3 = MacId::new(3).unwrap();
    let m4 = MacId::new(4).unwrap();
    let m5 = MacId::new(5).unwrap();

    let poll_map = Some(IoMapping::new(
        AssemblyEndpoint::new(8, 2),
        AssemblyEndpoint::new(9, 2),
    ));
    let mut d2 = make_echo_device(m2, DeviceMode::Group2Only, poll_map);
    let mut d3 = make_echo_device(m3, DeviceMode::Group2Only, poll_map);
    let mut scanner = Scanner::<2, 2, 64, 16, 1, 0>::new(local);
    scanner.add(m2, PeerConfig::default()).unwrap();
    scanner.add(m3, PeerConfig::default()).unwrap();
    assert_eq!(
        scanner.add(m4, PeerConfig::default()),
        Err(ScannerError::Full)
    );
    assert_eq!(scanner.len(), 2);
    assert_eq!(scanner.peers().count(), 2);
    scanner
        .configure_io(IoChannelConfig::poll(m2, 2, 2, 100, 100))
        .unwrap();
    scanner
        .configure_io(IoChannelConfig::poll(m3, 2, 2, 100, 100))
        .unwrap();
    scanner.on_time(2_000);
    scanner.set_link_state(LinkState::Online).unwrap();

    let mut now = 2_000u64;
    for _ in 0..100 {
        pump_two(&mut scanner, &mut d2, &mut d3);
        if scanner.status(m2) == Some(PeerStatus::OnlineGroup2)
            && scanner.status(m3) == Some(PeerStatus::OnlineGroup2)
        {
            break;
        }
        now = scanner.next_deadline().unwrap().max(now + 1);
        scanner.on_time(now);
        d2.on_time(now);
        d3.on_time(now);
    }
    assert_eq!(scanner.status(m2), Some(PeerStatus::OnlineGroup2));
    assert_eq!(scanner.status(m3), Some(PeerStatus::OnlineGroup2));
    assert_eq!(scanner.io_status(m2, IoKind::Poll), Some(IoStatus::Active));
    assert_eq!(scanner.io_status(m3, IoKind::Poll), Some(IoStatus::Active));

    scanner.remove(m2).unwrap();
    scanner.remove(m3).unwrap();
    for _ in 0..40 {
        pump_two(&mut scanner, &mut d2, &mut d3);
        if scanner.is_empty() {
            break;
        }
        now += 1;
        scanner.on_time(now);
        d2.on_time(now);
        d3.on_time(now);
    }
    assert!(scanner.is_empty());
    assert_eq!(scanner.len(), 0);
    assert_eq!(scanner.peers().count(), 0);
    assert_eq!(scanner.io_status(m2, IoKind::Poll), None);
    assert_eq!(scanner.io_status(m3, IoKind::Poll), None);

    let mut d4 = make_echo_device(m4, DeviceMode::Group2Only, poll_map);
    let mut d5 = make_echo_device(m5, DeviceMode::Group2Only, poll_map);
    d4.on_time(now);
    d5.on_time(now);
    scanner.add(m4, PeerConfig::default()).unwrap();
    scanner.add(m5, PeerConfig::default()).unwrap();
    scanner
        .configure_io(IoChannelConfig::poll(m4, 2, 2, 100, 100))
        .unwrap();
    scanner
        .configure_io(IoChannelConfig::poll(m5, 2, 2, 100, 100))
        .unwrap();
    for _ in 0..100 {
        pump_two(&mut scanner, &mut d4, &mut d5);
        if scanner.status(m4) == Some(PeerStatus::OnlineGroup2)
            && scanner.status(m5) == Some(PeerStatus::OnlineGroup2)
        {
            break;
        }
        now = scanner.next_deadline().unwrap().max(now + 1);
        scanner.on_time(now);
        d4.on_time(now);
        d5.on_time(now);
    }
    assert_eq!(scanner.status(m4), Some(PeerStatus::OnlineGroup2));
    assert_eq!(scanner.status(m5), Some(PeerStatus::OnlineGroup2));
    assert_eq!(scanner.len(), 2);
    assert_eq!(scanner.io_status(m4, IoKind::Poll), Some(IoStatus::Active));
    assert_eq!(scanner.io_status(m5, IoKind::Poll), Some(IoStatus::Active));
}

fn pump(left: &mut impl Node, right: &mut impl Node) -> usize {
    let mut count = 0;
    for _ in 0..1024 {
        let mut progress = false;
        if let Some(pending) = left.pending_tx() {
            let (token, f) = (pending.token, *pending.frame);
            assert_eq!(
                left.complete_tx(token, TxOutcome::Sent),
                TxCompletion::Applied,
                "left TX token must apply"
            );
            right.on_frame(&f).expect("right accepts frame");
            progress = true;
            count += 1;
        }
        if let Some(pending) = right.pending_tx() {
            let (token, f) = (pending.token, *pending.frame);
            assert_eq!(
                right.complete_tx(token, TxOutcome::Sent),
                TxCompletion::Applied,
                "right TX token must apply"
            );
            left.on_frame(&f).expect("left accepts frame");
            progress = true;
            count += 1;
        }
        if !progress {
            return count;
        }
    }
    panic!("mailbox did not settle");
}
