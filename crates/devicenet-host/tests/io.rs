//! Predefined `DeviceNet` I/O scheduler integration tests (Vol. 3 Ed. 1.16 §§3-5, 3-7–3-13).

use devicenet_core::{
    AssemblyEndpoint, CanFrame, CanId, CipError, ExplicitError, IoDirection, IoFragmenter,
    IoMapping, MacId, Node, ObjectDictionary, Request, TxCompletion, TxOutcome,
};
use devicenet_host::io::{
    AckPolicy, AckSizes, IoChannelConfig, IoError, IoFault, IoKind, IoMode, IoScanner, IoStatus,
    StrobeOutput, TriggerDirection,
};

fn mac(n: u8) -> MacId {
    MacId::new(n).expect("valid test MAC ID")
}

fn cid(raw: u16) -> CanId {
    CanId::new(raw).expect("valid test CAN ID")
}

fn frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::from_raw(id, data).expect("valid test CAN frame")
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
    }
}

fn sent(node: &mut impl Node) -> CanFrame {
    let pending = node.pending_tx().expect("a command is due");
    let (token, f) = (pending.token, *pending.frame);
    assert_eq!(
        node.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied,
        "fresh TX token must apply"
    );
    f
}

#[test]
fn poll_nodes_have_independent_timeouts_and_recover_without_another_nodes_data() {
    // Vol. 3 Ed. 1.16 §3-11. Each Poll command has a unique destination.
    let mut scan = IoScanner::<2, 8>::new(mac(1));
    for n in [9, 62] {
        scan.attach_established(IoChannelConfig::poll(mac(n), 2, 1, 100, 20))
            .unwrap();
        scan.write_output(mac(n), IoKind::Poll, &[n]).unwrap();
    }
    scan.on_time(5);
    assert_eq!(scan.pending_frame(), Some(&frame(0x44d, &[9])));
    let token = scan.pending_tx().unwrap().token;
    assert_eq!(
        scan.complete_tx(token, TxOutcome::Retry),
        TxCompletion::Applied
    );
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
        scan.attach_established(IoChannelConfig::bit_strobe(mac(n), 1, 100, 20))
            .unwrap();
        scan.write_bit_strobe(mac(n), StrobeOutput::Active).unwrap();
    }
    scan.on_time(0);
    assert_eq!(sent(&mut scan), frame(0x408, &[0, 2, 0, 0, 0, 0, 0, 0x40]));
    assert!(
        scan.pending_tx().is_none(),
        "only one shared strobe command should be sent"
    );
    scan.on_frame(&frame(0x3be, &[62])).unwrap();
    scan.on_frame(&frame(0x389, &[9])).unwrap();
    assert_eq!(scan.input(mac(62), IoKind::BitStrobe), Some(&[62][..]));
    assert_eq!(scan.input(mac(9), IoKind::BitStrobe), Some(&[9][..]));
    scan.set_bit_strobe_idle();
    scan.on_time(100);
    assert_eq!(sent(&mut scan), frame(0x408, &[]));
}

#[test]
fn multicast_freezes_one_shared_fragmented_output_and_reassembles_per_member() {
    // Vol. 3 Ed. 1.16 §3-12 and §2-9.2.
    let mut scan = IoScanner::<2, 16>::new(mac(1));
    assert_eq!(
        scan.attach_established(IoChannelConfig::multicast_poll(
            mac(62),
            mac(9),
            12,
            12,
            100,
            20
        )),
        Err(IoError::InvalidConfig)
    );
    for n in [9, 62] {
        scan.attach_established(IoChannelConfig::multicast_poll(
            mac(n),
            mac(9),
            12,
            12,
            100,
            20,
        ))
        .unwrap();
    }
    scan.write_output(mac(62), IoKind::MulticastPoll, &[1; 12])
        .unwrap();
    scan.on_time(0);
    let mut cursor = IoFragmenter::new();
    assert_eq!(
        sent(&mut scan),
        cursor.next_frame(cid(0x449), &[1; 12]).unwrap().unwrap()
    );
    scan.write_output(mac(9), IoKind::MulticastPoll, &[3; 12])
        .unwrap();
    assert_eq!(
        sent(&mut scan),
        cursor.next_frame(cid(0x449), &[1; 12]).unwrap().unwrap()
    );
    assert!(
        scan.pending_tx().is_none(),
        "frozen multicast command finished all fragments"
    );
    let mut a = IoFragmenter::new();
    let mut b = IoFragmenter::new();
    for _ in 0..2 {
        scan.on_frame(&a.next_frame(cid(0x309), &[4; 12]).unwrap().unwrap())
            .unwrap();
        scan.on_frame(&b.next_frame(cid(0x33e), &[5; 12]).unwrap().unwrap())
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
            .next_frame(cid(0x449), &[3; 12])
            .unwrap()
            .unwrap()
    );
}

#[test]
fn cos_honours_inhibit_and_acknowledges_incoming_data_independently() {
    // Vol. 3 Ed. 1.16 §§3-13.2–3-13.6, figure 3-13.7.
    let mut scan = IoScanner::<1, 8>::new(mac(1));
    let config = IoChannelConfig::change_of_state(
        mac(9),
        AckPolicy::Acknowledged { retries: 1 },
        TriggerDirection::Bidirectional,
        1,
        1,
        100,
    )
    .with_inhibit_ms(10)
    .with_reply_timeout_ms(20);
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
    assert!(
        scan.pending_tx().is_none(),
        "inhibit window must hold back COS transmission until t=10"
    );
    scan.on_time(10);
    assert_eq!(sent(&mut scan), frame(0x44d, &[2]));
    scan.write_output(mac(9), IoKind::ChangeOfState, &[3])
        .unwrap();
    scan.on_time(30);
    // §5A-31.6.3: ACK timeout and PIT already elapsed, send the latest data.
    assert_eq!(sent(&mut scan), frame(0x44d, &[3]));
    assert_eq!(scan.input(mac(9), IoKind::ChangeOfState), Some(&[42][..]));
}

#[test]
fn cos_retry_during_inhibit_does_not_extend_inhibit_or_heartbeat() {
    // CIP Vol. 1 §5A-31.6.3. A retry of the old image arms only the ACK timer.
    let mut scan = IoScanner::<1, 1>::new(mac(1));
    let cfg = IoChannelConfig::change_of_state(
        mac(9),
        AckPolicy::Acknowledged { retries: 1 },
        TriggerDirection::Bidirectional,
        1,
        1,
        100,
    )
    .with_inhibit_ms(30)
    .with_reply_timeout_ms(20);
    scan.attach_established(cfg).unwrap();
    scan.write_output(mac(9), IoKind::ChangeOfState, &[1])
        .unwrap();
    scan.on_time(0);
    assert_eq!(sent(&mut scan), frame(0x44d, &[1]));
    scan.write_output(mac(9), IoKind::ChangeOfState, &[2])
        .unwrap();
    scan.on_time(20);
    assert_eq!(scan.pending_frame(), Some(&frame(0x44d, &[1])));
    scan.on_frame(&frame(0x3c9, &[])).unwrap(); // late ACK while retry is owned
    assert_eq!(sent(&mut scan), frame(0x44d, &[1]));
    assert_eq!(scan.next_deadline(), Some(30));
    scan.on_time(30);
    assert_eq!(sent(&mut scan), frame(0x44d, &[2]));
    scan.on_time(50);
    assert_eq!(sent(&mut scan), frame(0x44d, &[2]));
    scan.on_frame(&frame(0x3c9, &[])).unwrap();
    assert_eq!(scan.next_deadline(), Some(130));
}

#[test]
fn unacknowledged_cos_heartbeat_does_not_block_new_data() {
    // CIP Vol. 1 §3-4.6.3.
    let mut scan = IoScanner::<1, 1>::new(mac(1));
    let cfg = IoChannelConfig::change_of_state(
        mac(9),
        AckPolicy::Unacknowledged,
        TriggerDirection::Bidirectional,
        1,
        1,
        100,
    )
    .with_inhibit_ms(30);
    scan.attach_established(cfg).unwrap();
    scan.write_output(mac(9), IoKind::ChangeOfState, &[1])
        .unwrap();
    for now in [0, 100] {
        scan.on_time(now);
        assert_eq!(sent(&mut scan), frame(0x44d, &[1]));
    }
    scan.write_output(mac(9), IoKind::ChangeOfState, &[2])
        .unwrap();
    scan.on_time(101);
    assert_eq!(sent(&mut scan), frame(0x44d, &[2]));
}

#[test]
fn cyclic_suppressed_ack_has_periodic_output_and_input_watchdog() {
    // Vol. 3 Ed. 1.16 §§3-8, 3-13 (acknowledgement suppression).
    let mut scan = IoScanner::<2, 8>::new(mac(1));
    let config = IoChannelConfig::cyclic(
        mac(2),
        AckPolicy::Unacknowledged,
        TriggerDirection::Bidirectional,
        2,
        2,
        100,
    )
    .with_input_watchdog_ms(110);
    scan.attach_established(config).unwrap();
    scan.write_output(mac(2), IoKind::Cyclic, &[1, 2]).unwrap();
    scan.on_time(0);
    assert_eq!(sent(&mut scan), frame(0x415, &[1, 2]));
    scan.on_frame(&frame(0x342, &[4, 5])).unwrap();
    assert!(
        scan.pending_tx().is_none(),
        "unacknowledged cyclic input must not queue an ACK"
    );
    scan.write_output(mac(2), IoKind::Cyclic, &[8, 9]).unwrap();
    scan.on_time(99);
    assert!(
        scan.pending_tx().is_none(),
        "cyclic output waits for interval_ms=100"
    );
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
    scan.attach_established(IoChannelConfig::poll(mac(9), 1, 1, 100, 20))
        .unwrap();
    assert_eq!(
        scan.attach_established(IoChannelConfig::change_of_state(
            mac(9),
            AckPolicy::Unacknowledged,
            TriggerDirection::Bidirectional,
            1,
            1,
            100,
        )),
        Err(IoError::Conflict)
    );
    scan.attach_established(IoChannelConfig::change_of_state(
        mac(9),
        AckPolicy::Acknowledged { retries: 0 },
        TriggerDirection::InputOnly,
        2,
        0,
        100,
    ))
    .unwrap();
    scan.on_time(0);
    let _ = sent(&mut scan);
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
    let config = IoChannelConfig::cyclic(
        mac(2),
        AckPolicy::Acknowledged { retries: 0 },
        TriggerDirection::Bidirectional,
        10,
        1,
        100,
    )
    .with_reply_timeout_ms(20);
    scan.attach_established(config).unwrap();
    scan.configure_ack_sizes(
        mac(2),
        IoKind::Cyclic,
        AckSizes {
            produced: 12,
            consumed: 10,
        },
    )
    .unwrap();
    scan.write_ack(mac(2), IoKind::Cyclic, &[3; 12]).unwrap();
    scan.on_time(0);
    let _ = sent(&mut scan);
    let mut input = IoFragmenter::new();
    let mut ack = IoFragmenter::new();
    for _ in 0..2 {
        scan.on_frame(&input.next_frame(cid(0x342), &[1; 10]).unwrap().unwrap())
            .unwrap();
        scan.on_frame(&ack.next_frame(cid(0x3c2), &[2; 10]).unwrap().unwrap())
            .unwrap();
    }
    assert_eq!(scan.input(mac(2), IoKind::Cyclic), Some(&[1; 10][..]));
    assert_eq!(scan.ack_input(mac(2), IoKind::Cyclic), Some(&[2; 10][..]));
    let mut ack_out = IoFragmenter::new();
    for _ in 0..2 {
        assert_eq!(
            sent(&mut scan),
            ack_out.next_frame(cid(0x412), &[3; 12]).unwrap().unwrap()
        );
    }
}

#[test]
fn suspending_a_peer_preserves_driver_ownership_but_skips_unsent_fragments() {
    let mut scan = IoScanner::<2, 16>::new(mac(1));
    for n in [9, 62] {
        scan.attach_established(IoChannelConfig::poll(mac(n), 1, 12, 100, 20))
            .unwrap();
        scan.write_output(mac(n), IoKind::Poll, &[n; 12]).unwrap();
    }
    scan.on_time(0);
    let pending = scan.pending_tx().unwrap();
    let (token, first) = (pending.token, *pending.frame);
    scan.suspend_remote(mac(9));
    assert_eq!(scan.detach(mac(9), IoKind::Poll), Err(IoError::Busy));
    assert_eq!(
        scan.complete_tx(token, TxOutcome::Retry),
        TxCompletion::Applied
    );
    assert_eq!(sent(&mut scan), first);
    assert_eq!(scan.pending_frame().unwrap().id().raw(), 0x5f5);
    assert_eq!(scan.status(mac(9), IoKind::Poll), Some(IoStatus::Suspended));
    scan.resume_established(mac(9), IoKind::Poll).unwrap();
}

#[derive(Default)]
struct PredefinedApp {
    writes: usize,
    last: [u8; 12],
}

impl ObjectDictionary for PredefinedApp {
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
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
                let dst = self
                    .last
                    .get_mut(..req.data.len())
                    .ok_or(CipError::TooMuchData)?;
                dst.copy_from_slice(req.data);
                self.writes += 1;
                Ok(0)
            }
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

fn configure_predefined_step(peer: &mut impl Node, id: u16, bytes: &[u8]) {
    peer.on_frame(&frame(id, bytes))
        .expect("peer accepts frame");
    let response = sent(peer);
    assert_eq!(
        response.id().raw(),
        0x44b,
        "expected Group 2 explicit reply"
    );
    assert_eq!(
        response.data().get(1).copied(),
        bytes.get(1).map(|&svc| svc | 0x80),
        "{:02x?}",
        response.data()
    );
}

fn exercise_predefined_mode(mode: IoMode, kind: devicenet_device::PredefinedConnection, size: u16) {
    use devicenet_device::{Device, DeviceConfig, DeviceMode, Identity, NoStorage};

    let mut peer = Device::<_, NoStorage, 64, 16>::new(
        DeviceConfig::new(
            mac(9),
            Identity {
                vendor_id: 1,
                device_type: 1,
                product_code: 1,
                major_revision: 1,
                minor_revision: 1,
                serial_number: 1,
            },
        )
        .with_mode(DeviceMode::Group2Only),
        PredefinedApp::default(),
    );
    for time in [1_000, 2_000] {
        let _ = sent(&mut peer);
        peer.on_time(time);
    }
    peer.configure_predefined(
        kind,
        IoMapping::new(
            AssemblyEndpoint::new(8, size),
            AssemblyEndpoint::new(9, size),
        ),
    )
    .expect("predefined config valid");
    configure_predefined_step(
        &mut peer,
        0x44e,
        &[1, 0x4b, 3, 1, 1 | mode.allocation_choice().bits(), 1],
    );
    if let Some(consumed_id) = mode.multicast_consumed_id() {
        let [lo, hi] = consumed_id.raw().to_le_bytes();
        configure_predefined_step(&mut peer, 0x44c, &[1, 0x10, 5, 5, 5, lo, hi]);
    }
    for &instance in mode.connection_instances() {
        configure_predefined_step(&mut peer, 0x44c, &[1, 0x10, 5, instance, 9, 100, 0]);
    }
    let mut scan = IoScanner::<1, 16>::new(mac(1));
    scan.on_time(2_000);
    let produced = if mode == IoMode::BitStrobe { 8 } else { size };
    scan.attach_established(cfg(9, mode, size, produced))
        .expect("channel attaches");
    let ones = [1u8; 12];
    let expected_in = [0xa5u8; 12];
    let expected_out = ones.get(..usize::from(size)).expect("size <= 12");
    if mode == IoMode::BitStrobe {
        scan.write_bit_strobe(mac(9), StrobeOutput::Active)
            .expect("strobe bit stages");
    } else {
        scan.write_output(mac(9), mode.kind(), expected_out)
            .expect("output stages");
    }
    scan.on_time(2_000);

    let mut observed_ack = false;
    for _ in 0..16 {
        if peer.pending_tx().is_some() {
            let f = sent(&mut peer);
            scan.on_frame(&f).expect("scanner accepts peer frame");
        } else if scan.pending_tx().is_some() {
            let f = sent(&mut scan);
            observed_ack |= f.id().raw() == 0x44a && f.data().is_empty();
            peer.on_frame(&f).expect("peer accepts scanner frame");
        } else {
            break;
        }
    }
    assert!(
        peer.pending_tx().is_none() && scan.pending_tx().is_none(),
        "both peer and scanner must settle after I/O exchange"
    );
    assert_eq!(
        scan.input(mac(9), mode.kind()),
        expected_in.get(..usize::from(size)),
        "{mode:?}"
    );
    assert_eq!(peer.dictionary().writes, 1, "{mode:?}");
    assert_eq!(
        peer.dictionary().last.get(..usize::from(size)),
        Some(expected_out),
        "{mode:?} output image mismatch"
    );
    assert_eq!(
        observed_ack,
        mode.is_acknowledged(),
        "{mode:?} ACK observation mismatch"
    );
}

#[test]
fn exchanges_all_five_predefined_modes_with_a_real_device() {
    // Vol. 3 Ed. 1.16 §§3-5, 3-7–3-13.
    use devicenet_device::PredefinedConnection as Conn;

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
                ack: AckPolicy::Acknowledged { retries: 0 },
                direction: TriggerDirection::Bidirectional,
            },
            Conn::ChangeOfState,
            12,
        ),
        (
            IoMode::Cyclic {
                ack: AckPolicy::Unacknowledged,
                direction: TriggerDirection::Bidirectional,
            },
            Conn::Cyclic,
            12,
        ),
    ] {
        exercise_predefined_mode(mode, kind, size);
    }
}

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

    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        match (
            req.path.class,
            req.path.instance,
            req.path.attribute,
            req.service,
        ) {
            (4, 100, Some(3), 0x0e) => {
                let dst = out.get_mut(..255).ok_or(CipError::ReplyDataTooLarge)?;
                for (i, b) in dst.iter_mut().enumerate() {
                    *b = u8::try_from(i).expect("index < 255") ^ 0x5A;
                }
                Ok(255)
            }
            (4, 101, Some(3), 0x10) => {
                let dst = self
                    .last_out
                    .get_mut(..req.data.len())
                    .ok_or(CipError::TooMuchData)?;
                self.out_len = req.data.len();
                dst.copy_from_slice(req.data);
                Ok(0)
            }
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

fn pump_big_poll(
    host: &mut devicenet_host::Group2Client<64, 255>,
    peer: &mut devicenet_device::Device<BigPollApp, devicenet_device::NoStorage, 64, 255>,
    now_ms: u64,
) {
    host.on_time(now_ms);
    peer.on_time(now_ms);
    for _ in 0..16 {
        let mut moved = false;
        if host.pending_tx().is_some() {
            let f = sent(host);
            peer.on_frame(&f).expect("peer accepts host frame");
            moved = true;
        }
        if peer.pending_tx().is_some() {
            let f = sent(peer);
            host.on_frame(&f).expect("host accepts peer frame");
            moved = true;
        }
        if !moved {
            break;
        }
    }
}

#[test]
fn poll_exchanges_255_byte_fragmented_payload_with_group2_client() {
    use devicenet_device::{
        BaudRate, Device, DeviceConfig, DeviceMode, Identity, NoStorage,
        PredefinedConnection as Conn,
    };
    use devicenet_host::{Group2Client, Group2Outcome, Group2State, PollSizes};

    let mut peer = Device::<_, NoStorage, 64, 255>::new(
        DeviceConfig::new(
            mac(9),
            Identity {
                vendor_id: 1,
                device_type: 0x27,
                product_code: 1,
                major_revision: 1,
                minor_revision: 1,
                serial_number: 1,
            },
        )
        .with_baud_rate(BaudRate::Baud500k)
        .with_mode(DeviceMode::Group2Only),
        BigPollApp::new(),
    );

    for time in [1_000, 2_000] {
        let _ = sent(&mut peer);
        peer.on_time(time);
    }
    peer.configure_predefined(
        Conn::Poll,
        IoMapping::new(
            AssemblyEndpoint::new(100, 255),
            AssemblyEndpoint::new(101, 255),
        ),
    )
    .unwrap();

    let mut host = Group2Client::<64, 255>::allocate_prequalified(mac(1), mac(9)).unwrap();
    let mut rsp_buf = [0u8; 255];
    pump_big_poll(&mut host, &mut peer, 2_001);
    assert!(
        matches!(
            host.take_result(&mut rsp_buf),
            Ok(Some(Group2Outcome::Allocated { .. }))
        ),
        "allocation must succeed"
    );
    assert_eq!(host.state(), Group2State::ConfiguringPoll);

    host.set_poll_sizes(PollSizes {
        input: 255,
        output: 255,
    })
    .unwrap();
    host.configure_poll(100).unwrap();
    pump_big_poll(&mut host, &mut peer, 2_002);
    assert!(
        host.take_result(&mut rsp_buf).unwrap().is_some(),
        "Poll EPR configuration must succeed"
    );
    assert_eq!(host.state(), Group2State::Ready);

    let mut payload = [0u8; 255];
    for (i, b) in payload.iter_mut().enumerate() {
        *b = u8::try_from(i).unwrap().wrapping_mul(3).wrapping_add(1);
    }
    host.poll(&payload).unwrap();

    let mut rx_len = None;
    for step in 0..80 {
        pump_big_poll(&mut host, &mut peer, 2_010 + step);
        if let Some(Group2Outcome::Poll { len }) = host.take_result(&mut rsp_buf).unwrap() {
            rx_len = Some(len);
            break;
        }
    }

    assert_eq!(rx_len, Some(255));
    assert_eq!(peer.dictionary().out_len, 255);
    assert_eq!(peer.dictionary().last_out, payload);
    for (i, &b) in rsp_buf.iter().enumerate() {
        assert_eq!(b, u8::try_from(i).unwrap() ^ 0x5A);
    }
}

#[test]
fn losing_a_multicast_anchor_stops_stale_commands_even_mid_fragment() {
    let mut scan = IoScanner::<2, 16>::new(mac(1));
    let member = IoChannelConfig::multicast_poll(mac(4), mac(2), 1, 16, 20, 10);
    let wrong_anchor = IoChannelConfig::multicast_poll(mac(2), mac(3), 1, 16, 20, 10);
    assert!(member.conflicts(wrong_anchor) && wrong_anchor.conflicts(member));
    scan.attach_established(IoChannelConfig::multicast_poll(
        mac(2),
        mac(2),
        1,
        16,
        20,
        10,
    ))
    .unwrap();
    scan.attach_established(member).unwrap();
    scan.write_output(mac(4), IoKind::MulticastPoll, &[0x55; 16])
        .unwrap();
    scan.on_time(0);
    let frame = scan.pending_tx().unwrap();
    let (token, old) = (frame.token, *frame.frame);
    scan.suspend_remote(mac(2));
    assert_eq!(scan.pending_frame(), Some(&old));
    assert_eq!(
        scan.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied
    );
    for time in [10, 20, 1000] {
        scan.on_time(time);
        assert!(scan.pending_tx().is_none());
        assert!(scan.next_deadline().is_none());
    }
}
