//! `DeviceNet` Vol. 3 Ed. 1.16 §§2-3, 2-7, 3-5, 3-11, 3-12, 3-13 and 3-15.

use devicenet_core::{
    AssemblyEndpoint, CanFrame, CanId, CipError, ExplicitError, ExplicitRoute, Identity, IoMapping,
    MacId, Node, ObjectDictionary, PredefinedConnection, Request, TxCompletion, TxOutcome,
    UcmmBodyFormats,
};
use devicenet_device::{Device, DeviceConfig, DeviceMode, NetworkState};
use devicenet_host::io::{
    AckPolicy, AckSizes, IoChannelConfig, IoKind, IoStatus, TriggerDirection,
};
use devicenet_host::scanner::{PeerConfig, PeerStatus, Scanner, ScannerError};
use devicenet_host::{
    ClientError, ExchangeRoute, ExplicitExchange, LinkState, MessageBodyFormat, UcmmClient,
    UcmmOutcome, UcmmState,
};
use std::collections::VecDeque;

fn mac(v: u8) -> MacId {
    MacId::new(v).expect("valid test MAC ID")
}

const SCANNER: u8 = 3;
const GROUP2: u8 = 16;
const UCMM: u8 = 12;
const TOOL: u8 = 5;

#[derive(Default)]
struct Image {
    output: u8,
    ack_data: [u8; 2],
}

impl ObjectDictionary for Image {
    fn dispatch(&mut self, r: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        match (
            r.service,
            r.path.class,
            r.path.instance,
            r.path.attribute,
            r.data,
        ) {
            (0x0e, 4, 2, Some(3), []) => {
                *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = self.output;
                Ok(1)
            }
            (0x10, 4, 7, Some(3), [value]) => {
                self.output = *value;
                Ok(0)
            }
            (0x0e, 4, 20, Some(3), []) => {
                let dst = out.get_mut(..2).ok_or(CipError::ReplyDataTooLarge)?;
                dst.copy_from_slice(&[0x11, self.output]);
                Ok(2)
            }
            (0x10, 4, 21, Some(3), [a, b]) => {
                self.ack_data = [*a, *b];
                Ok(0)
            }
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

fn peer(mac_id: u8, mode: DeviceMode) -> Device<Image> {
    peer_with_formats(mac_id, mode, UcmmBodyFormats::EIGHT_EIGHT)
}

fn peer_with_formats(mac_id: u8, mode: DeviceMode, formats: UcmmBodyFormats) -> Device<Image> {
    let mut peer = Device::new(
        DeviceConfig::new(
            mac(mac_id),
            Identity {
                vendor_id: 0x4300 | u16::from(mac_id),
                device_type: 12,
                product_code: 1,
                major_revision: 1,
                minor_revision: 1,
                serial_number: u32::from(mac_id),
            },
        )
        .with_mode(mode)
        .with_ucmm_body_formats(formats),
        Image::default(),
    );
    if mode == DeviceMode::Group2Only {
        peer.configure_poll(IoMapping::new(
            AssemblyEndpoint::new(2, 1),
            AssemblyEndpoint::new(7, 1),
        ))
        .expect("poll mapping valid");
    }
    peer
}

fn send_from_node(node: &mut impl Node) -> CanFrame {
    let pending = node.pending_tx().expect("node has an outgoing CAN frame");
    let (token, sent) = (pending.token, *pending.frame);
    assert_eq!(
        node.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied,
        "fresh TX token must apply"
    );
    sent
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum LinkMode {
    Manual,
    Managed,
}

struct Bus {
    scanner: Scanner<2, 1, 32, 2>,
    group2: Option<Device<Image>>,
    ucmm: Device<Image>,
    tool: Option<UcmmClient>,
    local_tool: Option<UcmmClient>,
    now: u64,
    rx: [VecDeque<CanFrame>; 5],
    wire: Vec<(usize, CanFrame)>,
}

impl Bus {
    fn new() -> Self {
        Self {
            scanner: Scanner::new(mac(SCANNER)),
            group2: Some(peer(GROUP2, DeviceMode::Group2Only)),
            ucmm: peer(UCMM, DeviceMode::Ucmm),
            tool: None,
            local_tool: None,
            now: 0,
            rx: std::array::from_fn(|_| VecDeque::new()),
            wire: Vec::new(),
        }
    }

    fn node(&mut self, i: usize) -> Option<&mut dyn Node> {
        match i {
            0 => Some(&mut self.scanner),
            1 => self.group2.as_mut().map(|n| n as &mut dyn Node),
            2 => Some(&mut self.ucmm),
            3 => self.tool.as_mut().map(|n| n as &mut dyn Node),
            4 => self.local_tool.as_mut().map(|n| n as &mut dyn Node),
            _ => unreachable!(),
        }
    }

    fn pump(&mut self) {
        for i in 0..5 {
            let t = self.now;
            if let Some(n) = self.node(i) {
                n.on_time(t);
            }
        }
        for _ in 0..256 {
            for i in 0..5 {
                while let Some(next) = self.rx.get(i).and_then(VecDeque::front).copied() {
                    if self.node(i).is_some_and(|n| n.on_frame(&next).is_err()) {
                        break;
                    }
                    if let Some(q) = self.rx.get_mut(i) {
                        q.pop_front();
                    }
                }
            }
            let winner = (0..5)
                .filter_map(|i| {
                    let pending = self.node(i)?.pending_tx()?;
                    Some((i, pending.token, *pending.frame))
                })
                .min_by_key(|(_, _, f)| f.id());
            let Some((source, token, frame)) = winner else {
                assert!(
                    self.rx.iter().all(VecDeque::is_empty),
                    "receiver stalled without a transmitting node"
                );
                return;
            };
            assert_eq!(
                self.node(source)
                    .expect("winning source exists")
                    .complete_tx(token, TxOutcome::Sent),
                TxCompletion::Applied,
                "winning TX token must apply"
            );
            self.wire.push((source, frame));
            for i in 0..5 {
                if i != source
                    && self.node(i).is_some()
                    && let Some(q) = self.rx.get_mut(i)
                {
                    q.push_back(frame);
                }
            }
        }
        panic!("virtual bus did not become idle at {}", self.now);
    }

    fn advance(&mut self, ms: u64) {
        for _ in 0..ms {
            self.now += 1;
            self.pump();
        }
    }

    const fn identity_request() -> Request<'static> {
        Request::get_attribute(1, 1, 1)
    }

    fn read_identity(&mut self, remote: u8) {
        self.scanner
            .explicit(mac(remote), Self::identity_request())
            .expect("explicit request accepted");
        self.pump();
        let mut data = [0; 4];
        let len = self
            .scanner
            .take_response(mac(remote), &mut data)
            .expect("explicit read succeeds")
            .expect("explicit response ready");
        assert_eq!(
            data.get(..len),
            Some(&[remote, 0x43][..]),
            "identity vendor ID mismatch"
        );
    }

    fn configure_scanner(&mut self, mode: LinkMode) {
        let config = PeerConfig {
            retry_ms: 100,
            heartbeat_ms: 500,
        };
        for target in [GROUP2, UCMM] {
            self.scanner.add(mac(target), config).expect("peer added");
        }
        self.scanner
            .configure_io(IoChannelConfig::poll(mac(GROUP2), 1, 1, 25, 15))
            .expect("poll channel configured");
        match mode {
            LinkMode::Manual => self
                .scanner
                .set_link_state(LinkState::Online)
                .expect("manual link comes online"),
            LinkMode::Managed => assert_eq!(
                self.scanner.set_link_state(LinkState::Online),
                Err(ScannerError::Busy),
                "managed link must reject manual set_link_state"
            ),
        }
        self.pump();
    }
}

#[test]
fn scanner_establishes_poll_over_a_16_16_ucmm_connection() {
    let mut bus = Bus::new();
    bus.group2 = None;
    bus.ucmm = peer_with_formats(UCMM, DeviceMode::Ucmm, UcmmBodyFormats::SIXTEEN_SIXTEEN);
    bus.ucmm
        .configure_poll(IoMapping::new(
            AssemblyEndpoint::new(2, 1),
            AssemblyEndpoint::new(7, 1),
        ))
        .unwrap();
    bus.pump();
    bus.advance(2_000);
    bus.scanner.add(mac(UCMM), PeerConfig::default()).unwrap();
    bus.scanner
        .configure_io(IoChannelConfig::poll(mac(UCMM), 1, 1, 25, 15))
        .unwrap();
    bus.scanner
        .write_output(mac(UCMM), IoKind::Poll, &[0x5a])
        .unwrap();
    bus.scanner.set_link_state(LinkState::Online).unwrap();
    bus.pump();
    assert_eq!(bus.scanner.status(mac(UCMM)), Some(PeerStatus::OnlineUcmm));
    assert_eq!(
        bus.scanner.input(mac(UCMM), IoKind::Poll),
        Some(&[0x5a][..])
    );
    bus.read_identity(UCMM);
}

#[test]
fn scanner_runs_mixed_devices_proxies_a_tool_and_recovers_one_peer() {
    let mut bus = Bus::new();
    bus.pump();
    bus.advance(2_000);
    assert_eq!(bus.group2.as_ref().unwrap().state(), NetworkState::Online);
    assert_eq!(bus.ucmm.state(), NetworkState::Online);
    bus.configure_scanner(LinkMode::Manual);
    bus.advance(2_001);
    assert_eq!(bus.scanner.status(mac(UCMM)), Some(PeerStatus::OnlineUcmm));
    assert_eq!(
        bus.scanner.status(mac(GROUP2)),
        Some(PeerStatus::OnlineGroup2),
        "group2 error {:?}",
        bus.scanner.last_error(mac(GROUP2))
    );
    let fallback: Vec<_> = bus
        .wire
        .iter()
        .filter(|(src, f)| {
            *src == 0
                && ((f.id().raw() == 0x783
                    && matches!(f.data(), [hdr, 0x4b, _, _] if hdr & 63 == GROUP2))
                    || f.id().raw() == 0x486)
        })
        .map(|(_, f)| f.id().raw())
        .collect();
    assert_eq!(fallback, [0x783, 0x783, 0x486]);
    bus.read_identity(GROUP2);
    bus.read_identity(UCMM);
    bus.scanner
        .write_output(mac(GROUP2), IoKind::Poll, &[37])
        .unwrap();
    bus.advance(26);
    assert_eq!(
        bus.scanner.input(mac(GROUP2), IoKind::Poll),
        Some(&[37][..])
    );

    bus.tool = Some(UcmmClient::<64>::open_group3(mac(TOOL), mac(GROUP2), 4).unwrap());
    bus.pump();
    let tool = bus.tool.as_mut().unwrap();
    assert_eq!(tool.state(), UcmmState::Open);
    assert_eq!(tool.instance(), Some(1));
    let mut tool_buf = [0u8; 64];
    assert!(
        matches!(
            tool.take_result(&mut tool_buf),
            Ok(Some(UcmmOutcome::Opened { instance: 1, .. }))
        ),
        "proxied tool open must succeed"
    );
    tool.explicit(Bus::identity_request()).unwrap();
    bus.pump();
    assert_eq!(
        bus.tool.as_mut().unwrap().take_result(&mut tool_buf),
        Ok(Some(UcmmOutcome::Explicit {
            service: 0x8e,
            len: 2,
            instance: 1,
        }))
    );
    assert_eq!(&tool_buf[..2], &[GROUP2, 0x43]);
    bus.tool.as_mut().unwrap().close().unwrap();
    bus.pump();
    assert_eq!(bus.tool.as_ref().unwrap().state(), UcmmState::Closed);

    // Physically remove just the Group 2 device; disconnect its RX queue too.
    bus.group2 = None;
    bus.rx[1].clear();
    bus.advance(41);
    assert_eq!(
        bus.scanner.status(mac(GROUP2)),
        Some(PeerStatus::Recovering)
    );
    assert_eq!(bus.scanner.status(mac(UCMM)), Some(PeerStatus::OnlineUcmm));
    bus.read_identity(UCMM);
    bus.group2 = Some(peer(GROUP2, DeviceMode::Group2Only));
    for _ in 0..8_000 {
        bus.advance(1);
        assert_eq!(bus.scanner.status(mac(UCMM)), Some(PeerStatus::OnlineUcmm));
        if bus.scanner.status(mac(GROUP2)) == Some(PeerStatus::OnlineGroup2) {
            break;
        }
    }
    assert_eq!(
        bus.scanner.status(mac(GROUP2)),
        Some(PeerStatus::OnlineGroup2),
        "recovery error {:?}",
        bus.scanner.last_error(mac(GROUP2))
    );
    bus.read_identity(GROUP2);
    bus.read_identity(UCMM);
    bus.scanner
        .write_output(mac(GROUP2), IoKind::Poll, &[51])
        .unwrap();
    bus.advance(26);
    assert_eq!(
        bus.scanner.input(mac(GROUP2), IoKind::Poll),
        Some(&[51][..])
    );
}

#[test]
fn simultaneous_tool_sessions_distinguish_the_scanners_identity_from_its_group2_target() {
    let mut bus = Bus::new();
    bus.scanner
        .configure_local(
            Identity {
                vendor_id: 0x1277,
                device_type: 12,
                product_code: 1,
                major_revision: 1,
                minor_revision: 1,
                serial_number: 15,
            },
            "Scanner",
        )
        .unwrap();
    bus.scanner.start_network(0x1277, 15);
    bus.pump();
    bus.advance(2_000);
    bus.configure_scanner(LinkMode::Managed);
    bus.advance(2_001);
    assert_eq!(
        bus.scanner.status(mac(GROUP2)),
        Some(PeerStatus::OnlineGroup2)
    );
    assert_eq!(bus.scanner.status(mac(UCMM)), Some(PeerStatus::OnlineUcmm));
    bus.tool = Some(UcmmClient::<64>::open_group3(mac(TOOL), mac(GROUP2), 0).unwrap());
    bus.local_tool = Some(UcmmClient::<64>::open_group3(mac(7), mac(SCANNER), 0).unwrap());
    bus.pump();
    assert_eq!(bus.tool.as_ref().unwrap().instance(), Some(1));
    assert_ne!(bus.local_tool.as_ref().unwrap().instance(), Some(1));
    let mut tool_buf = [0u8; 64];
    let mut local_buf = [0u8; 64];
    for (port, buf) in [
        (&mut bus.tool, &mut tool_buf),
        (&mut bus.local_tool, &mut local_buf),
    ] {
        let client = port.as_mut().unwrap();
        assert!(
            client.take_result(buf).unwrap().is_some(),
            "UCMM open result must be present"
        );
        client.explicit(Bus::identity_request()).unwrap();
    }
    bus.scanner
        .explicit(mac(UCMM), Bus::identity_request())
        .unwrap();
    bus.pump();
    assert_eq!(
        bus.tool.as_mut().unwrap().take_result(&mut tool_buf),
        Ok(Some(UcmmOutcome::Explicit {
            service: 0x8e,
            len: 2,
            instance: 1,
        }))
    );
    assert_eq!(&tool_buf[..2], &[GROUP2, 0x43]);
    assert!(
        matches!(
            bus.local_tool.as_mut().unwrap().take_result(&mut local_buf),
            Ok(Some(UcmmOutcome::Explicit {
                service: 0x8e,
                len: 2,
                ..
            }))
        ),
        "local tool must read scanner Identity Vendor ID"
    );
    assert_eq!(&local_buf[..2], &[0x77, 0x12]);
    let mut bytes = [0; 2];
    assert_eq!(
        bus.scanner.take_response(mac(UCMM), &mut bytes),
        Ok(Some(2))
    );
    assert_eq!(bytes, [UCMM, 0x43]);
    // CIP Vol. 1 Ed. 3.37 Table 5A-2.6: an active I/O connection is in Run.
    bus.scanner
        .write_output(mac(GROUP2), IoKind::Poll, &[9])
        .unwrap();
    bus.advance(26);
    bus.local_tool
        .as_mut()
        .unwrap()
        .explicit(Request::get_attribute(1, 1, 5))
        .unwrap();
    bus.pump();
    assert!(
        matches!(
            bus.local_tool.as_mut().unwrap().take_result(&mut local_buf),
            Ok(Some(UcmmOutcome::Explicit {
                service: 0x8e,
                len: 2,
                ..
            }))
        ),
        "local tool status read must succeed"
    );
    assert_eq!(&local_buf[..2], &[0x60, 0]);
    bus.tool.as_mut().unwrap().close().unwrap();
    bus.local_tool.as_mut().unwrap().close().unwrap();
    bus.pump();
    assert_eq!(bus.tool.as_ref().unwrap().state(), UcmmState::Closed);
    assert_eq!(bus.local_tool.as_ref().unwrap().state(), UcmmState::Closed);
}

#[test]
fn scanner_group2_proxy_non_zero_clock_survives_next_tick_with_real_device_and_tool() {
    // Vol. 3 Ed. 1.16 §3-15.2: proxy instantiated at a large monotonic timestamp must initialize
    // its internal clock so a tool opening immediately survives the next `on_time` tick.
    let mut bus = Bus::new();
    bus.now = 50_000;
    bus.pump();
    bus.advance(2_000);
    bus.configure_scanner(LinkMode::Manual);
    bus.advance(2_001);
    assert_eq!(
        bus.scanner.status(mac(GROUP2)),
        Some(PeerStatus::OnlineGroup2)
    );

    bus.tool = Some(UcmmClient::<64>::open_group3(mac(TOOL), mac(GROUP2), 0).unwrap());
    bus.pump();
    let mut reply = [0u8; 64];
    assert!(
        matches!(
            bus.tool.as_mut().unwrap().take_result(&mut reply),
            Ok(Some(UcmmOutcome::Opened { instance: 1, .. }))
        ),
        "tool open must succeed immediately after peer goes online at t=54001"
    );

    // Advancing 1 ms must not prematurely expire the tool session.
    bus.advance(1);
    bus.tool
        .as_mut()
        .unwrap()
        .explicit(Bus::identity_request())
        .unwrap();
    bus.pump();
    assert_eq!(
        bus.tool.as_mut().unwrap().take_result(&mut reply),
        Ok(Some(UcmmOutcome::Explicit {
            service: 0x8e,
            len: 2,
            instance: 1,
        }))
    );
    assert_eq!(&reply[..2], &[GROUP2, 0x43]);
}

fn pump_three_mcast(
    scanner: &mut Scanner<2, 2, 32, 8, 1, 0>,
    anchor: &mut Device<Image>,
    member: &mut Device<Image>,
    now: u64,
) {
    scanner.on_time(now);
    anchor.on_time(now);
    member.on_time(now);
    for _ in 0..16 {
        let mut moved = false;
        if scanner.pending_tx().is_some() {
            let f = send_from_node(scanner);
            anchor.on_frame(&f).expect("anchor accepts frame");
            member.on_frame(&f).expect("member accepts frame");
            moved = true;
        }
        if anchor.pending_tx().is_some() {
            let f = send_from_node(anchor);
            scanner.on_frame(&f).expect("scanner accepts anchor frame");
            moved = true;
        }
        if member.pending_tx().is_some() {
            let f = send_from_node(member);
            scanner.on_frame(&f).expect("scanner accepts member frame");
            moved = true;
        }
        if !moved {
            break;
        }
    }
}

#[test]
fn scanner_multicast_non_anchor_joins_anchor_with_two_real_devices() {
    // Vol. 3 Ed. 1.16 §3-12: non-anchor member booting before anchor attaches once anchor is online.
    let mut scanner = Scanner::<2, 2, 32, 8, 1, 0>::new(mac(SCANNER));
    let mut anchor = peer(12, DeviceMode::Ucmm);
    let mut member = peer(14, DeviceMode::Ucmm);
    let mcast_map = IoMapping::new(AssemblyEndpoint::new(2, 1), AssemblyEndpoint::new(7, 1));
    anchor
        .configure_predefined(PredefinedConnection::MulticastPoll, mcast_map)
        .unwrap();
    member
        .configure_predefined(PredefinedConnection::MulticastPoll, mcast_map)
        .unwrap();

    for t in [0, 1_000] {
        member.on_time(t);
        let _ = send_from_node(&mut member);
    }
    member.on_time(2_000);
    assert_eq!(member.state(), NetworkState::Online);

    let cfg = PeerConfig {
        retry_ms: 50,
        // The anchor's admission below advances two seconds without a
        // heartbeat. Keep the member's explicit connection alive throughout.
        heartbeat_ms: 1_000,
    };
    for id in [12u8, 14] {
        scanner.add(mac(id), cfg).unwrap();
        scanner
            .configure_io(IoChannelConfig::multicast_poll(
                mac(id),
                mac(12),
                1,
                1,
                25,
                20,
            ))
            .unwrap();
    }
    scanner.on_time(2_000);
    scanner.set_link_state(LinkState::Online).unwrap();

    let mut now = 2_000u64;
    for _ in 0..40 {
        scanner.on_time(now);
        member.on_time(now);
        if scanner.pending_tx().is_some() {
            let f = send_from_node(&mut scanner);
            member.on_frame(&f).unwrap();
        } else if member.pending_tx().is_some() {
            let f = send_from_node(&mut member);
            scanner.on_frame(&f).unwrap();
        } else if scanner.status(mac(14)) == Some(PeerStatus::OnlineUcmm) {
            break;
        } else {
            now += 1;
        }
    }
    assert_eq!(scanner.status(mac(14)), Some(PeerStatus::OnlineUcmm));
    assert_eq!(scanner.io_status(mac(14), IoKind::MulticastPoll), None);

    for t in [now, now + 1_000] {
        anchor.on_time(t);
        let _ = send_from_node(&mut anchor);
    }
    now += 2_000;
    anchor.on_time(now);
    assert_eq!(anchor.state(), NetworkState::Online);

    for _ in 0..3_000 {
        pump_three_mcast(&mut scanner, &mut anchor, &mut member, now);
        if scanner.io_status(mac(12), IoKind::MulticastPoll) == Some(IoStatus::Active)
            && scanner.io_status(mac(14), IoKind::MulticastPoll) == Some(IoStatus::Active)
        {
            break;
        }
        now += 1;
    }
    assert_eq!(
        scanner.io_status(mac(12), IoKind::MulticastPoll),
        Some(IoStatus::Active)
    );
    assert_eq!(
        scanner.io_status(mac(14), IoKind::MulticastPoll),
        Some(IoStatus::Active)
    );

    scanner
        .write_output(mac(12), IoKind::MulticastPoll, &[0x5a])
        .unwrap();
    for _ in 0..100 {
        now += 1;
        pump_three_mcast(&mut scanner, &mut anchor, &mut member, now);
        if scanner.input(mac(12), IoKind::MulticastPoll) == Some(&[0x5a][..])
            && scanner.input(mac(14), IoKind::MulticastPoll) == Some(&[0x5a][..])
        {
            break;
        }
    }
    assert_eq!(
        scanner.input(mac(12), IoKind::MulticastPoll),
        Some(&[0x5a][..])
    );
    assert_eq!(
        scanner.input(mac(14), IoKind::MulticastPoll),
        Some(&[0x5a][..])
    );
    check_multicast_handoff(&mut scanner, &mut member, now);
}

// Vol. 3 §3-12.3: drop the 12 anchor's responses, leave 14 online.
// The surviving connection stays established while its consumed ID changes.
fn check_multicast_handoff(
    scanner: &mut Scanner<2, 2, 32, 8, 1, 0>,
    member: &mut Device<Image>,
    start: u64,
) {
    let mut revised = false;
    let mut got_idle = false;
    let mut sends_after_loss = 0;
    for now in start + 1..=start + 160 {
        member.on_time(now);
        scanner.on_time(now);
        for _ in 0..32 {
            if scanner.pending_tx().is_some() {
                let frame = send_from_node(scanner);
                if frame.id().raw() == 0x461
                    && scanner.status(mac(12)) == Some(PeerStatus::Recovering)
                {
                    sends_after_loss += 1;
                }
                if matches!(frame.data(), [header, 0x10, 5, 5, 5, 0x71, 4] if header & 0x3f == 14) {
                    assert_eq!(
                        scanner.io_status(mac(14), IoKind::MulticastPoll),
                        Some(IoStatus::Suspended),
                        "wait for SET confirmation"
                    );
                    revised = true;
                }
                if frame.id().raw() == 0x471 {
                    assert!(revised, "new group must be programmed before production");
                    if !got_idle {
                        assert!(frame.data().is_empty(), "never replay the old output");
                        got_idle = true;
                        scanner
                            .write_output(mac(14), IoKind::MulticastPoll, &[0x27])
                            .expect("new application output");
                    }
                }
                member.on_frame(&frame).expect("member accepts the command");
            } else if member.pending_tx().is_some() {
                let reply = send_from_node(member);
                scanner.on_frame(&reply).expect("scanner accepts response");
            } else {
                break;
            }
        }
        assert_eq!(
            scanner.status(mac(14)),
            Some(PeerStatus::OnlineUcmm),
            "healthy peer remains online"
        );
        if scanner.input(mac(14), IoKind::MulticastPoll) == Some(&[0x27][..]) {
            break;
        }
    }
    assert!(
        sends_after_loss <= 1,
        "only one driver-owned frame may remain"
    );
    assert!(revised && got_idle, "the new group must start in idle");
    assert_eq!(
        scanner.input(mac(14), IoKind::MulticastPoll),
        Some(&[0x27][..]),
        "new application output should arrive"
    );
    let mut bytes = [0; 2];
    assert_eq!(
        member.dispatch(Request::get_attribute(5, 5, 5), &mut bytes),
        Ok(2),
        "consumed ID readable"
    );
    assert_eq!(u16::from_le_bytes(bytes), 0x471, "new anchor is MAC 14");
}

fn pump_cos_pair(
    scanner: &mut Scanner<1, 1, 32, 8, 1, 4>,
    dev: &mut Option<Device<Image>>,
    now: u64,
) {
    scanner.on_time(now);
    if let Some(d) = dev.as_mut() {
        d.on_time(now);
    }
    for _ in 0..32 {
        let mut moved = false;
        if scanner.pending_tx().is_some() {
            let f = send_from_node(scanner);
            if let Some(d) = dev.as_mut() {
                d.on_frame(&f).expect("device accepts frame");
            }
            moved = true;
        }
        if let Some(d) = dev.as_mut()
            && d.pending_tx().is_some()
        {
            let f = send_from_node(d);
            scanner.on_frame(&f).expect("scanner accepts frame");
            moved = true;
        }
        if !moved {
            break;
        }
    }
}

#[test]
fn scanner_recovery_preserves_cos_ack_payload_with_real_device() {
    // Vol. 3 Ed. 1.16 §3-13.3: peer reconnect must preserve staged COS ACK payload end-to-end.
    let make_cos_peer = || {
        let mut dev = peer(UCMM, DeviceMode::Ucmm);
        dev.configure_predefined(
            PredefinedConnection::ChangeOfState,
            IoMapping::new(AssemblyEndpoint::new(20, 2), None),
        )
        .unwrap();
        dev.configure_ack(IoMapping::new(None, AssemblyEndpoint::new(21, 2)))
            .unwrap();
        dev
    };

    let mut scanner = Scanner::<1, 1, 32, 8, 1, 4>::new(mac(SCANNER));
    scanner
        .add(
            mac(UCMM),
            PeerConfig {
                retry_ms: 50,
                heartbeat_ms: 500,
            },
        )
        .unwrap();
    scanner
        .configure_io(
            IoChannelConfig::change_of_state(
                mac(UCMM),
                AckPolicy::Acknowledged { retries: 0 },
                TriggerDirection::InputOnly,
                2,
                0,
                50,
            )
            .with_input_watchdog_ms(120),
        )
        .unwrap();
    scanner
        .configure_ack_sizes(
            mac(UCMM),
            IoKind::ChangeOfState,
            AckSizes {
                produced: 2,
                consumed: 0,
            },
        )
        .unwrap();

    let mut dev = Some(make_cos_peer());
    let mut now = 0u64;
    for _ in 0..=2_000 {
        pump_cos_pair(&mut scanner, &mut dev, now);
        now += 1;
    }
    scanner.set_link_state(LinkState::Online).unwrap();
    for _ in 0..200 {
        pump_cos_pair(&mut scanner, &mut dev, now);
        if scanner.status(mac(UCMM)) == Some(PeerStatus::OnlineUcmm) {
            break;
        }
        now += 1;
    }
    assert_eq!(scanner.status(mac(UCMM)), Some(PeerStatus::OnlineUcmm));
    scanner
        .write_ack(mac(UCMM), IoKind::ChangeOfState, &[0xde, 0xad])
        .unwrap();

    dev = None;
    for _ in 0..200 {
        pump_cos_pair(&mut scanner, &mut dev, now);
        if scanner.status(mac(UCMM)) == Some(PeerStatus::Recovering) {
            break;
        }
        now += 1;
    }
    assert_eq!(scanner.status(mac(UCMM)), Some(PeerStatus::Recovering));

    let mut fresh = make_cos_peer();
    fresh.dictionary_mut().output = 0x77;
    dev = Some(fresh);
    for _ in 0..4_000 {
        pump_cos_pair(&mut scanner, &mut dev, now);
        if dev.as_ref().unwrap().dictionary().ack_data == [0xde, 0xad] {
            break;
        }
        now += 1;
    }
    assert_eq!(scanner.status(mac(UCMM)), Some(PeerStatus::OnlineUcmm));
    assert_eq!(dev.as_ref().unwrap().dictionary().ack_data, [0xde, 0xad]);
}

#[test]
fn unusable_open_is_closed_before_the_scanner_retries() {
    // Vol. 3 Ed. 1.16 §2-7.2.2 and §2-7.2.4: an Open reply discloses
    // the created connection instance even when its format cannot be used.
    let mut scanner = Scanner::<1, 0, 32, 1>::new(mac(SCANNER));
    scanner.add(mac(UCMM), PeerConfig::default()).unwrap();
    scanner.set_link_state(LinkState::Online).unwrap();
    let open = send_from_node(&mut scanner);
    let header = (open.data()[0] & 0x40) | SCANNER;
    scanner
        .on_frame(
            &CanFrame::from_raw(0x740 | u16::from(UCMM), &[header, 0xcb, 0xf, 1, 0x34, 0x12])
                .unwrap(),
        )
        .unwrap();
    let close = send_from_node(&mut scanner);
    assert_eq!(close.id(), open.id());
    assert_eq!(close.data()[0] & 63, UCMM);
    assert_eq!(&close.data()[1..], &[0x4c, 0x34, 0x12]);
    scanner
        .on_frame(
            &CanFrame::from_raw(
                0x740 | u16::from(UCMM),
                &[(close.data()[0] & 0x40) | SCANNER, 0xcc],
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(scanner.status(mac(UCMM)), Some(PeerStatus::Recovering));
}

#[test]
fn rejected_opens_do_not_exhaust_ids_for_a_new_peer() {
    // Vol. 3 Ed. 1.16 §§2-7.2.7, 3-3. An explicit UCMM Open rejection
    // creates no consuming connection whose watchdog requires ID quarantine.
    let mut scanner = Scanner::<2, 0, 32, 1>::new(mac(SCANNER));
    let retry = PeerConfig {
        retry_ms: 100,
        heartbeat_ms: 500,
    };
    scanner.add(mac(UCMM), retry).unwrap();
    scanner.set_link_state(LinkState::Online).unwrap();
    for i in 0..5 {
        scanner.on_time(100 * i);
        let open = send_from_node(&mut scanner);
        assert_eq!(open.data()[0] & 63, UCMM);
        scanner
            .on_frame(
                &CanFrame::from_raw(
                    0x740 | u16::from(UCMM),
                    &[(open.data()[0] & 0x40) | SCANNER, 0x94, 2, 2],
                )
                .unwrap(),
            )
            .unwrap();
    }
    scanner.add(mac(GROUP2), retry).unwrap();
    let next = send_from_node(&mut scanner);
    assert_eq!(next.data()[0] & 63, GROUP2);
    assert_eq!(next.data()[1], 0x4b);
}

#[test]
fn competing_controller_with_lower_mac_prevents_group2_allocation() {
    // Vol. 3 Ed. 1.16 §3-15.4.2: two losing Open timeouts cannot trigger
    // Allocate when another controller with a lower address is in contention.
    let mut scanner = Scanner::<1, 0, 32, 1>::new(mac(SCANNER));
    scanner.add(mac(GROUP2), PeerConfig::default()).unwrap();
    scanner.set_link_state(LinkState::Online).unwrap();
    let _ = send_from_node(&mut scanner);
    scanner
        .on_frame(&CanFrame::from_raw(0x781, &[GROUP2, 0x4b, 2, 0x30]).unwrap())
        .unwrap();
    scanner.on_time(1_000);
    let retry = send_from_node(&mut scanner);
    assert_eq!(retry.id().raw(), 0x780 | u16::from(SCANNER));
    scanner.on_time(2_000);
    assert!(
        scanner.pending_tx().is_none(),
        "contested peer must not send Group 2 Allocate"
    );
    assert_eq!(scanner.status(mac(GROUP2)), Some(PeerStatus::Recovering));
}

#[test]
fn invalid_local_request_preserves_duplicate_final_ack_for_the_previous_exchange() {
    // Vol. 3 Ed. 1.16 §2-9.3: the sender can retry the last fragment if it lost
    // our ACK. A request which failed local encoding did not start a new exchange.
    let route = ExchangeRoute::new(
        ExplicitRoute::new(CanId::new(0x484).unwrap(), 3),
        ExplicitRoute::new(CanId::new(0x483).unwrap(), 3),
        MessageBodyFormat::EightEight,
    );
    let mut exchange = ExplicitExchange::<16>::new();
    exchange.start(route, Bus::identity_request()).unwrap();
    let _ = send_from_node(&mut exchange);
    exchange
        .on_frame(&CanFrame::from_raw(0x483, &[0x83, 0, 0x8e, 1, 2, 3, 4, 5]).unwrap())
        .unwrap();
    assert_eq!(send_from_node(&mut exchange).data(), [0x83, 0xc0, 0]);
    let last = CanFrame::from_raw(0x483, &[0x83, 0x81, 6, 7]).unwrap();
    exchange.on_frame(&last).unwrap();
    assert_eq!(send_from_node(&mut exchange).data(), [0x83, 0xc1, 0]);
    assert_eq!(exchange.take_response(&mut [0; 16]).unwrap(), Some(7));
    let mut invalid = Bus::identity_request();
    invalid.path.class = 0x100;
    assert_eq!(exchange.start(route, invalid), Err(ClientError::TooLarge));
    exchange.on_frame(&last).unwrap();
    assert_eq!(send_from_node(&mut exchange).data(), [0x83, 0xc1, 0]);
    assert_eq!(exchange.take_response(&mut [0; 16]).unwrap(), None);
}

#[test]
fn group2_already_allocated_0b_02_releases_and_immediately_reallocates_without_retry_delay() {
    let mut scanner = Scanner::<1, 0, 32, 1>::new(mac(SCANNER));
    scanner
        .add(
            mac(GROUP2),
            PeerConfig {
                retry_ms: 5_000,
                heartbeat_ms: 500,
            },
        )
        .unwrap();
    scanner.set_link_state(LinkState::Online).unwrap();
    let _ = send_from_node(&mut scanner);
    scanner.on_time(1_000);
    let _ = send_from_node(&mut scanner);
    scanner.on_time(2_000);
    let alloc = send_from_node(&mut scanner);
    assert_eq!(alloc.data()[1], 0x4b);
    let hdr = alloc.data()[0];
    scanner
        .on_frame(&CanFrame::from_raw(0x483, &[hdr, 0x94, 0x0b, 0x02]).unwrap())
        .unwrap();
    let release = send_from_node(&mut scanner);
    assert_eq!(release.data()[1], 0x4c);
    scanner
        .on_frame(&CanFrame::from_raw(0x483, &[release.data()[0], 0xcc]).unwrap())
        .unwrap();
    let realloc = send_from_node(&mut scanner);
    assert_eq!(realloc.data()[1], 0x4b);
    scanner
        .on_frame(&CanFrame::from_raw(0x483, &[realloc.data()[0], 0xcb, 0]).unwrap())
        .unwrap();
    assert_eq!(scanner.status(mac(GROUP2)), Some(PeerStatus::Configuring));
    let epr = send_from_node(&mut scanner);
    assert_eq!(epr.data()[1], 0x10);
    scanner
        .on_frame(&CanFrame::from_raw(0x483, &[epr.data()[0], 0x90, 0xf4, 1]).unwrap())
        .unwrap();
    assert_eq!(scanner.status(mac(GROUP2)), Some(PeerStatus::OnlineGroup2));
}
