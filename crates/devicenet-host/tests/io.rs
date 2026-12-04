use devicenet_core::{CanFrame, IoFragmenter, MacId, Node, TxOutcome};
use devicenet_host::io::{IoChannelConfig, IoError, IoFault, IoKind, IoMode, IoScanner, IoStatus};

fn mac(n: u8) -> MacId {
    MacId::new(n).unwrap()
}
fn frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::new(id, data).unwrap()
}
fn cfg(n: u8, mode: IoMode, rx: u16, tx: u16) -> IoChannelConfig {
    IoChannelConfig {
        remote: mac(n),
        mode,
        input_size: rx,
        output_size: tx,
        interval_ms: 100,
        inhibit_ms: 0,
        reply_timeout_ms: 20,
        input_watchdog_ms: 0,
        ack_retries: 0,
    }
}
fn sent(node: &mut impl Node) -> CanFrame {
    let f = *node.pending_tx().expect("a command is due");
    node.tx_result(TxOutcome::Sent);
    f
}

#[test]
fn poll_nodes_have_independent_timeouts_and_recover_without_another_nodes_data() {
    // Vol. 3 Ed. 1.16 §3-11. Each Poll command has a unique destination.
    let mut scan = IoScanner::<2, 8>::new(mac(1));
    for n in [9, 62] {
        scan.attach_established(cfg(n, IoMode::Poll, 2, 1)).unwrap();
        scan.write_output(mac(n), IoKind::Poll, &[n]).unwrap();
    }
    scan.on_time(5);
    assert_eq!(scan.pending_tx(), Some(&frame(0x44d, &[9])));
    scan.tx_result(TxOutcome::Retry);
    scan.on_time(12);
    assert_eq!(sent(&mut scan), frame(0x44d, &[9]));
    assert_eq!(sent(&mut scan), frame(0x5f5, &[62]));
    scan.on_frame(&frame(0x3fe, &[10, 11])).unwrap();
    scan.on_time(32);
    assert_eq!(
        scan.status(mac(9), IoKind::Poll),
        Some(IoStatus::TimedOut(IoFault::ResponseTimeout))
    );
    assert_eq!(scan.status(mac(62), IoKind::Poll), Some(IoStatus::Active));
    assert_eq!(scan.input(mac(62), IoKind::Poll), Some(&[10, 11][..]));
    scan.on_frame(&frame(0x3c9, &[99])).unwrap();
    assert_eq!(scan.input(mac(9), IoKind::Poll), None);
    scan.resume_established(mac(9), IoKind::Poll).unwrap();
    scan.on_time(32);
    assert_eq!(sent(&mut scan), frame(0x44d, &[9]));
    scan.on_frame(&frame(0x3c9, &[])).unwrap();
    assert_eq!(scan.input(mac(9), IoKind::Poll), Some(&[][..]));
}

#[test]
fn one_strobe_contains_both_output_bits_and_accepts_each_members_reply() {
    // Vol. 3 Ed. 1.16 §3-10.1, figures 3-10.1–2. Bit 0 is at byte 0 LSB.
    let mut scan = IoScanner::<2, 8>::new(mac(1));
    for n in [9, 62] {
        scan.attach_established(cfg(n, IoMode::BitStrobe, 1, 8))
            .unwrap();
        scan.write_output(mac(n), IoKind::BitStrobe, &[1]).unwrap();
    }
    scan.on_time(0);
    assert_eq!(sent(&mut scan), frame(0x408, &[0, 2, 0, 0, 0, 0, 0, 0x40]));
    assert!(scan.pending_tx().is_none());
    scan.on_frame(&frame(0x3be, &[62])).unwrap();
    scan.on_frame(&frame(0x389, &[9])).unwrap();
    assert_eq!(scan.input(mac(62), IoKind::BitStrobe), Some(&[62][..]));
    assert_eq!(scan.input(mac(9), IoKind::BitStrobe), Some(&[9][..]));
    scan.write_output(mac(9), IoKind::BitStrobe, &[]).unwrap();
    scan.on_time(100);
    assert_eq!(sent(&mut scan), frame(0x408, &[]));
}

#[test]
fn multicast_freezes_one_shared_fragmented_output_and_reassembles_per_member() {
    // Vol. 3 Ed. 1.16 §3-12 and §2-9.2.
    let mut scan = IoScanner::<2, 16>::new(mac(1));
    let mode = IoMode::MulticastPoll { group: mac(9) };
    assert_eq!(
        scan.attach_established(cfg(62, mode, 12, 12)),
        Err(IoError::InvalidConfig)
    );
    for n in [9, 62] {
        scan.attach_established(cfg(n, mode, 12, 12)).unwrap();
    }
    scan.write_output(mac(62), IoKind::MulticastPoll, &[1; 12])
        .unwrap();
    scan.on_time(0);
    let mut cursor = IoFragmenter::new();
    assert_eq!(
        sent(&mut scan),
        cursor.next_frame(0x449, &[1; 12]).unwrap().unwrap()
    );
    scan.write_output(mac(9), IoKind::MulticastPoll, &[3; 12])
        .unwrap();
    assert_eq!(
        sent(&mut scan),
        cursor.next_frame(0x449, &[1; 12]).unwrap().unwrap()
    );
    assert!(scan.pending_tx().is_none());
    let mut a = IoFragmenter::new();
    let mut b = IoFragmenter::new();
    for _ in 0..2 {
        scan.on_frame(&a.next_frame(0x309, &[4; 12]).unwrap().unwrap())
            .unwrap();
        scan.on_frame(&b.next_frame(0x33e, &[5; 12]).unwrap().unwrap())
            .unwrap();
    }
    assert_eq!(
        scan.input(mac(9), IoKind::MulticastPoll),
        Some(&[4; 12][..])
    );
    assert_eq!(
        scan.input(mac(62), IoKind::MulticastPoll),
        Some(&[5; 12][..])
    );
    scan.on_time(100);
    assert_eq!(
        sent(&mut scan),
        IoFragmenter::new()
            .next_frame(0x449, &[3; 12])
            .unwrap()
            .unwrap()
    );
}

#[test]
fn cos_honours_inhibit_and_acknowledges_incoming_data_independently() {
    // Vol. 3 Ed. 1.16 §§3-13.2–3-13.6, figure 3-13.7.
    let mut scan = IoScanner::<1, 8>::new(mac(1));
    let mode = IoMode::ChangeOfState {
        produce: true,
        acknowledged: true,
    };
    let mut config = cfg(9, mode, 1, 1);
    config.inhibit_ms = 10;
    config.ack_retries = 1;
    scan.attach_established(config).unwrap();
    scan.write_output(mac(9), IoKind::ChangeOfState, &[1])
        .unwrap();
    scan.on_time(0);
    assert_eq!(sent(&mut scan), frame(0x44d, &[1]));
    scan.on_frame(&frame(0x349, &[42])).unwrap();
    assert_eq!(sent(&mut scan), frame(0x44a, &[]));
    scan.on_frame(&frame(0x3c9, &[])).unwrap();
    scan.write_output(mac(9), IoKind::ChangeOfState, &[2])
        .unwrap();
    scan.on_time(9);
    assert!(scan.pending_tx().is_none());
    scan.on_time(10);
    assert_eq!(sent(&mut scan), frame(0x44d, &[2]));
    scan.write_output(mac(9), IoKind::ChangeOfState, &[3])
        .unwrap();
    scan.on_time(30);
    assert_eq!(scan.pending_tx(), Some(&frame(0x44d, &[2])));
    scan.on_frame(&frame(0x3c9, &[])).unwrap(); // late ACK while retry is owned
    assert_eq!(sent(&mut scan), frame(0x44d, &[2]));
    scan.on_time(40);
    assert_eq!(sent(&mut scan), frame(0x44d, &[3]));
    assert_eq!(scan.input(mac(9), IoKind::ChangeOfState), Some(&[42][..]));
}

#[test]
fn cyclic_suppressed_ack_has_periodic_output_and_input_watchdog() {
    // Vol. 3 Ed. 1.16 §§3-8, 3-13 (acknowledgement suppression).
    let mut scan = IoScanner::<2, 8>::new(mac(1));
    let mode = IoMode::Cyclic {
        produce: true,
        acknowledged: false,
    };
    let mut c = cfg(2, mode, 2, 2);
    c.input_watchdog_ms = 110;
    scan.attach_established(c).unwrap();
    scan.write_output(mac(2), IoKind::Cyclic, &[1, 2]).unwrap();
    scan.on_time(0);
    assert_eq!(sent(&mut scan), frame(0x415, &[1, 2]));
    scan.on_frame(&frame(0x342, &[4, 5])).unwrap();
    assert!(scan.pending_tx().is_none());
    scan.write_output(mac(2), IoKind::Cyclic, &[8, 9]).unwrap();
    scan.on_time(99);
    assert!(scan.pending_tx().is_none());
    scan.on_time(100);
    assert_eq!(sent(&mut scan), frame(0x415, &[8, 9]));
    scan.on_time(110);
    assert_eq!(
        scan.status(mac(2), IoKind::Cyclic),
        Some(IoStatus::TimedOut(IoFault::InputTimeout))
    );
}

#[test]
fn input_only_cos_can_share_a_peer_with_poll_but_cannot_duplicate_the_output_port() {
    // Vol. 3 Ed. 1.16 figs. 3-13.1–3-13.2. Poll owns connection 2.
    let mut scan = IoScanner::<3, 8>::new(mac(1));
    scan.attach_established(cfg(9, IoMode::Poll, 1, 1)).unwrap();
    assert_eq!(
        scan.attach_established(cfg(
            9,
            IoMode::ChangeOfState {
                acknowledged: false,
                produce: true
            },
            1,
            1
        )),
        Err(IoError::Conflict)
    );
    let cos = IoMode::ChangeOfState {
        acknowledged: true,
        produce: false,
    };
    scan.attach_established(cfg(9, cos, 2, 0)).unwrap();
    scan.on_time(0);
    sent(&mut scan);
    scan.on_frame(&frame(0x349, &[8, 1])).unwrap();
    assert_eq!(sent(&mut scan), frame(0x44a, &[]));
    scan.on_frame(&frame(0x3c9, &[10])).unwrap();
    assert_eq!(scan.input(mac(9), IoKind::Poll), Some(&[10][..]));
    assert_eq!(scan.input(mac(9), IoKind::ChangeOfState), Some(&[8, 1][..]));
}

#[test]
fn optional_ack_paths_have_independent_fragment_buffers() {
    // Vol. 3 Ed. 1.16 §§2-9.2 and 3-13.3/.5: either ACK may carry data.
    let mut scan = IoScanner::<1, 16, 16>::new(mac(1));
    let mode = IoMode::Cyclic {
        produce: true,
        acknowledged: true,
    };
    scan.attach_established(cfg(2, mode, 10, 1)).unwrap();
    scan.configure_ack_sizes(mac(2), IoKind::Cyclic, 12, 10)
        .unwrap();
    scan.write_ack(mac(2), IoKind::Cyclic, &[3; 12]).unwrap();
    scan.on_time(0);
    sent(&mut scan);
    let mut input = IoFragmenter::new();
    let mut ack = IoFragmenter::new();
    for _ in 0..2 {
        scan.on_frame(&input.next_frame(0x342, &[1; 10]).unwrap().unwrap())
            .unwrap();
        scan.on_frame(&ack.next_frame(0x3c2, &[2; 10]).unwrap().unwrap())
            .unwrap();
    }
    assert_eq!(scan.input(mac(2), IoKind::Cyclic), Some(&[1; 10][..]));
    assert_eq!(scan.ack_input(mac(2), IoKind::Cyclic), Some(&[2; 10][..]));
    let mut ack_out = IoFragmenter::new();
    for _ in 0..2 {
        assert_eq!(
            sent(&mut scan),
            ack_out.next_frame(0x412, &[3; 12]).unwrap().unwrap()
        );
    }
}

#[test]
fn suspending_a_peer_preserves_driver_ownership_but_skips_unsent_fragments() {
    let mut scan = IoScanner::<2, 16>::new(mac(1));
    for n in [9, 62] {
        scan.attach_established(cfg(n, IoMode::Poll, 1, 12))
            .unwrap();
        scan.write_output(mac(n), IoKind::Poll, &[n; 12]).unwrap();
    }
    scan.on_time(0);
    let first = *scan.pending_tx().unwrap();
    scan.suspend_remote(mac(9));
    assert_eq!(scan.detach(mac(9), IoKind::Poll), Err(IoError::Busy));
    scan.tx_result(TxOutcome::Retry);
    assert_eq!(sent(&mut scan), first);
    assert_eq!(scan.pending_tx().unwrap().id(), 0x5f5);
    assert_eq!(scan.status(mac(9), IoKind::Poll), Some(IoStatus::Suspended));
    scan.resume_established(mac(9), IoKind::Poll).unwrap();
}

#[test]
fn exchanges_all_five_predefined_modes_with_a_real_device() {
    // Vol. 3 Ed. 1.16 §§3-5, 3-7–3-13. Bring up the peer, allocate, write
    // multicast CID and EPR, then use two independent public Node implementations.
    use devicenet_core::{CipError, ObjectDictionary, Request};
    use devicenet_device::{
        Device, DeviceConfig, DeviceMode, Identity, NoStorage, PollConfig,
        PredefinedConnection as Conn,
    };
    #[derive(Default)]
    struct App {
        writes: usize,
        last: [u8; 12],
    }
    impl ObjectDictionary for App {
        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
            match (
                req.path.class,
                req.path.instance,
                req.path.attribute,
                req.service,
            ) {
                (4, 8, Some(3), 0x0e) => {
                    out.fill(0xa5);
                    Ok(out.len())
                }
                (4, 9, Some(3), 0x10) => {
                    self.last[..req.data.len()].copy_from_slice(req.data);
                    self.writes += 1;
                    Ok(0)
                }
                _ => Err(CipError::PathDestinationUnknown),
            }
        }
    }
    fn configure(peer: &mut impl Node, id: u16, bytes: &[u8]) {
        peer.on_frame(&frame(id, bytes)).unwrap();
        let response = sent(peer);
        assert_eq!(response.id(), 0x44b);
        assert_eq!(
            response.data()[1],
            bytes[1] | 0x80,
            "{:02x?}",
            response.data()
        );
    }
    for (mode, kind, size) in [
        (IoMode::Poll, Conn::Poll, 12),
        (IoMode::BitStrobe, Conn::BitStrobe, 1),
        (
            IoMode::MulticastPoll { group: mac(9) },
            Conn::MulticastPoll,
            12,
        ),
        (
            IoMode::ChangeOfState {
                produce: true,
                acknowledged: true,
            },
            Conn::ChangeOfState,
            12,
        ),
        (
            IoMode::Cyclic {
                produce: true,
                acknowledged: false,
            },
            Conn::Cyclic,
            12,
        ),
    ] {
        let mut peer = Device::<_, NoStorage, 64, 16>::new(
            DeviceConfig::new(
                mac(9),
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
            App::default(),
        );
        for time in [1000, 2000] {
            sent(&mut peer);
            peer.on_time(time);
        }
        peer.configure_predefined(
            kind,
            PollConfig {
                input_instance: 8,
                output_instance: 9,
                input_size: size,
                output_size: size,
            },
        )
        .unwrap();
        configure(
            &mut peer,
            0x44e,
            &[1, 0x4b, 3, 1, 1 | mode.allocation_bits(), 1],
        );
        if let Some(cid) = mode.multicast_consumed_id() {
            let [lo, hi] = cid.to_le_bytes();
            configure(&mut peer, 0x44c, &[1, 0x10, 5, 5, 5, lo, hi]);
        }
        for &instance in mode.connection_instances() {
            configure(&mut peer, 0x44c, &[1, 0x10, 5, instance, 9, 100, 0]);
        }
        let mut scan = IoScanner::<1, 16>::new(mac(1));
        scan.on_time(2000);
        let produced = if mode == IoMode::BitStrobe {
            8
        } else {
            u16::from(size)
        };
        scan.attach_established(cfg(9, mode, u16::from(size), produced))
            .unwrap();
        scan.write_output(mac(9), mode.kind(), &[1; 12][..usize::from(size)])
            .unwrap();
        scan.on_time(2000);

        let mut observed_ack = false;
        // An I/O from the device may already be pending when instance 4 starts.
        for _ in 0..16 {
            if peer.pending_tx().is_some() {
                let f = sent(&mut peer);
                scan.on_frame(&f).unwrap();
            } else if scan.pending_tx().is_some() {
                let f = sent(&mut scan);
                observed_ack |= f.id() == 0x44a && f.data().is_empty();
                peer.on_frame(&f).unwrap();
            } else {
                break;
            }
        }
        assert!(peer.pending_tx().is_none() && scan.pending_tx().is_none());
        assert_eq!(
            scan.input(mac(9), mode.kind()),
            Some(&[0xa5; 12][..usize::from(size)]),
            "{mode:?}"
        );
        assert_eq!(peer.dictionary().writes, 1, "{mode:?}");
        assert_eq!(
            &peer.dictionary().last[..usize::from(size)],
            &[1; 12][..usize::from(size)]
        );
        assert_eq!(
            observed_ack,
            mode == IoMode::ChangeOfState {
                produce: true,
                acknowledged: true
            }
        );
    }
}

#[test]
fn poll_exchanges_255_byte_fragmented_payload_with_group2_client() {
    use devicenet_core::{CipError, IoDirection, ObjectDictionary, Request};
    use devicenet_device::{
        BaudRate, Device, DeviceConfig, DeviceMode, Identity, NoStorage, PollConfig,
        PredefinedConnection as Conn,
    };
    use devicenet_host::{Group2Client, Group2State};

    struct BigPollApp {
        last_out: [u8; 255],
        out_len: usize,
    }

    impl BigPollApp {
        const fn new() -> Self {
            Self {
                last_out: [0u8; 255],
                out_len: 0,
            }
        }
    }

    impl ObjectDictionary for BigPollApp {
        fn resolve_io_assembly_size(
            &self,
            _instance: u16,
            _direction: IoDirection,
        ) -> Result<usize, CipError> {
            Ok(255)
        }

        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
            match (
                req.path.class,
                req.path.instance,
                req.path.attribute,
                req.service,
            ) {
                (4, 100, Some(3), 0x0e) => {
                    for (i, b) in out[..255].iter_mut().enumerate() {
                        *b = (i as u8) ^ 0x5A;
                    }
                    Ok(255)
                }
                (4, 101, Some(3), 0x10) => {
                    self.out_len = req.data.len();
                    self.last_out[..req.data.len()].copy_from_slice(req.data);
                    Ok(0)
                }
                _ => Err(CipError::PathDestinationUnknown),
            }
        }
    }

    fn pump(
        host: &mut Group2Client<64, 255>,
        peer: &mut Device<BigPollApp, NoStorage, 64, 255>,
        now_ms: u64,
    ) {
        host.on_time(now_ms);
        peer.on_time(now_ms);
        for _ in 0..16 {
            let mut moved = false;
            if host.pending_tx().is_some() {
                let f = sent(host);
                peer.on_frame(&f).unwrap();
                moved = true;
            }
            if peer.pending_tx().is_some() {
                let f = sent(peer);
                host.on_frame(&f).unwrap();
                moved = true;
            }
            if !moved {
                break;
            }
        }
    }

    let mut peer = Device::<_, NoStorage, 64, 255>::new(
        DeviceConfig::new(
            mac(9),
            Identity {
                vendor_id: 1,
                device_type: 0x27,
                product_code: 1,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 1,
            },
        )
        .with_baud_rate(BaudRate::Baud500k)
        .with_mode(DeviceMode::Group2Only),
        BigPollApp::new(),
    );

    for time in [1000, 2000] {
        sent(&mut peer);
        peer.on_time(time);
    }
    peer.configure_predefined(
        Conn::Poll,
        PollConfig {
            input_instance: 100,
            output_instance: 101,
            input_size: 255,
            output_size: 255,
        },
    )
    .unwrap();

    let mut host = Group2Client::<64, 255>::allocate_prequalified(mac(1), mac(9)).unwrap();
    let mut rsp_buf = [0u8; 255];
    pump(&mut host, &mut peer, 2001);
    assert!(host.take_result(&mut rsp_buf).unwrap().is_some());
    assert_eq!(host.state(), Group2State::ConfiguringPoll);

    host.set_poll_sizes(255, 255).unwrap();
    host.configure_poll(100).unwrap();
    pump(&mut host, &mut peer, 2002);
    assert!(host.take_result(&mut rsp_buf).unwrap().is_some());
    assert_eq!(host.state(), Group2State::Ready);

    let mut payload = [0u8; 255];
    for (i, b) in payload.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(3).wrapping_add(1);
    }
    host.poll(&payload).unwrap();

    let mut rx_len = None;
    for step in 0..80 {
        pump(&mut host, &mut peer, 2010 + step);
        if let Some(rsp) = host.take_result(&mut rsp_buf).unwrap() {
            rx_len = Some(rsp.len);
            break;
        }
    }

    assert_eq!(rx_len, Some(255));
    assert_eq!(peer.dictionary().out_len, 255);
    assert_eq!(peer.dictionary().last_out, payload);
    for (i, &b) in rsp_buf.iter().enumerate() {
        assert_eq!(b, (i as u8) ^ 0x5A);
    }
}
