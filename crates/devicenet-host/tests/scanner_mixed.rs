//! DeviceNet Vol. 3 Ed. 1.16 §§2-3, 2-7, 3-5, 3-11 and 3-15.
use devicenet_core::{
    CanFrame, CipError, MacId, Node, ObjectDictionary, ObjectPath, Request, TxOutcome,
};
use devicenet_device::{Device, DeviceConfig, DeviceMode, Identity, NetworkState, PollConfig};
use devicenet_host::io::{IoChannelConfig, IoKind, IoMode};
use devicenet_host::scanner::{PeerConfig, PeerStatus, Scanner};
use devicenet_host::{LinkState, UcmmClient, UcmmState};
use std::collections::VecDeque;

fn mac(v: u8) -> MacId {
    MacId::new(v).unwrap()
}
const SCANNER: u8 = 3;
const GROUP2: u8 = 16;
const UCMM: u8 = 12;
const TOOL: u8 = 5;
struct Image {
    output: u8,
}
impl ObjectDictionary for Image {
    fn dispatch(&mut self, r: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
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
            _ => Err(CipError::PathDestinationUnknown),
        }
    }
}
fn peer(mac_id: u8, mode: DeviceMode) -> Device<Image> {
    let mut peer = Device::new(
        DeviceConfig::new(
            mac(mac_id),
            Identity {
                vendor_id: 0x4300 | u16::from(mac_id),
                device_type: 12,
                product_code: 1,
                major_revision: 1,
                minor_revision: 0,
                serial_number: u32::from(mac_id),
            },
        )
        .with_mode(mode),
        Image { output: 0 },
    );
    if mode == DeviceMode::Group2Only {
        peer.configure_poll(PollConfig {
            input_instance: 2,
            input_size: 1,
            output_instance: 7,
            output_size: 1,
        })
        .unwrap();
    }
    peer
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
                n.on_time(t)
            }
        }
        for _ in 0..256 {
            // Each listener keeps its own RX FIFO. Only the lowest CAN ID wins
            // the bus, and the sender first receives its actual TX confirmation.
            for i in 0..5 {
                while let Some(next) = self.rx[i].front().copied() {
                    if self.node(i).is_some_and(|n| n.on_frame(&next).is_err()) {
                        break;
                    }
                    self.rx[i].pop_front();
                }
            }
            let winner = (0..5)
                .filter_map(|i| self.node(i)?.pending_tx().copied().map(|f| (i, f)))
                .min_by_key(|(_, f)| f.id());
            let Some((source, frame)) = winner else {
                assert!(
                    self.rx.iter().all(VecDeque::is_empty),
                    "receiver stalled without a transmitting node"
                );
                return;
            };
            self.node(source).unwrap().tx_result(TxOutcome::Sent);
            self.wire.push((source, frame));
            for i in 0..5 {
                if i != source && self.node(i).is_some() {
                    self.rx[i].push_back(frame)
                }
            }
        }
        panic!("virtual bus did not become idle at {}", self.now);
    }
    fn advance(&mut self, ms: u64) {
        for _ in 0..ms {
            self.now += 1;
            self.pump()
        }
    }
    fn identity_request() -> Request<'static> {
        Request {
            service: 0x0e,
            path: ObjectPath {
                class: 1,
                instance: 1,
                attribute: Some(1),
            },
            data: &[],
        }
    }
    fn read_identity(&mut self, remote: u8) {
        self.scanner
            .explicit(mac(remote), Self::identity_request())
            .unwrap();
        self.pump();
        let mut data = [0; 4];
        let len = self
            .scanner
            .take_response(mac(remote), &mut data)
            .unwrap()
            .unwrap();
        assert_eq!(&data[..len], &[remote, 0x43]);
    }
    fn configure_scanner(&mut self) {
        let config = PeerConfig {
            retry_ms: 100,
            heartbeat_ms: 500,
        };
        for target in [GROUP2, UCMM] {
            self.scanner.add(mac(target), config).unwrap()
        }
        self.scanner
            .configure_io(IoChannelConfig {
                remote: mac(GROUP2),
                mode: IoMode::Poll,
                input_size: 1,
                output_size: 1,
                interval_ms: 25,
                inhibit_ms: 0,
                reply_timeout_ms: 15,
                input_watchdog_ms: 0,
                ack_retries: 0,
            })
            .unwrap();
        self.scanner.set_link_state(LinkState::Online);
        self.pump()
    }
}

#[test]
fn scanner_runs_mixed_devices_proxies_a_tool_and_recovers_one_peer() {
    let mut bus = Bus::new();
    bus.pump();
    bus.advance(2000);
    assert_eq!(bus.group2.as_ref().unwrap().state(), NetworkState::Online);
    assert_eq!(bus.ucmm.state(), NetworkState::Online);
    bus.configure_scanner();
    bus.advance(2001);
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
                && ((f.id() == 0x783 && matches!(f.data(),[hdr,0x4b,_,_] if hdr&63==GROUP2))
                    || f.id() == 0x486)
        })
        .map(|(_, f)| f.id())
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

    bus.tool = Some(UcmmClient::<64>::open(mac(TOOL), mac(GROUP2), 4).unwrap());
    bus.pump();
    let tool = bus.tool.as_mut().unwrap();
    assert_eq!(tool.state(), UcmmState::Open);
    assert_eq!(tool.instance(), Some(1));
    let mut tool_buf = [0u8; 64];
    tool.take_result(&mut tool_buf).unwrap().unwrap();
    tool.explicit(Bus::identity_request()).unwrap();
    bus.pump();
    let reply = bus
        .tool
        .as_mut()
        .unwrap()
        .take_result(&mut tool_buf)
        .unwrap()
        .unwrap();
    assert_eq!((reply.service, reply.len), (0x8e, 2));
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
                minor_revision: 0,
                serial_number: 15,
            },
            "Scanner",
        )
        .unwrap();
    bus.scanner.start_network(0x1277, 15);
    bus.pump();
    bus.advance(2000);
    bus.configure_scanner();
    bus.advance(2001);
    assert_eq!(
        bus.scanner.status(mac(GROUP2)),
        Some(PeerStatus::OnlineGroup2)
    );
    assert_eq!(bus.scanner.status(mac(UCMM)), Some(PeerStatus::OnlineUcmm));
    bus.tool = Some(UcmmClient::<64>::open(mac(TOOL), mac(GROUP2), 0).unwrap());
    bus.local_tool = Some(UcmmClient::<64>::open(mac(7), mac(SCANNER), 0).unwrap());
    bus.pump();
    // Proxy presents instance 1; the scanner's own dynamic object is separate.
    assert_eq!(bus.tool.as_ref().unwrap().instance(), Some(1));
    assert_ne!(bus.local_tool.as_ref().unwrap().instance(), Some(1));
    let mut tool_buf = [0u8; 64];
    let mut local_buf = [0u8; 64];
    for (port, buf) in [
        (&mut bus.tool, &mut tool_buf),
        (&mut bus.local_tool, &mut local_buf),
    ] {
        let client = port.as_mut().unwrap();
        client.take_result(buf).unwrap().unwrap();
        client.explicit(Bus::identity_request()).unwrap();
    }
    // The originator and both distinct tool connections run on one physical link.
    bus.scanner
        .explicit(mac(UCMM), Bus::identity_request())
        .unwrap();
    bus.pump();
    let proxied = bus
        .tool
        .as_mut()
        .unwrap()
        .take_result(&mut tool_buf)
        .unwrap()
        .unwrap();
    let local = bus
        .local_tool
        .as_mut()
        .unwrap()
        .take_result(&mut local_buf)
        .unwrap()
        .unwrap();
    assert_eq!((proxied.service, proxied.len), (0x8e, 2));
    assert_eq!(&tool_buf[..2], &[GROUP2, 0x43]);
    assert_eq!((local.service, local.len), (0x8e, 2));
    assert_eq!(&local_buf[..2], &[0x77, 0x12]);
    let mut bytes = [0; 2];
    assert_eq!(
        bus.scanner.take_response(mac(UCMM), &mut bytes),
        Ok(Some(2))
    );
    assert_eq!(bytes, [UCMM, 0x43]);
    // CIP Vol. 1 Ed. 3.37 table 5A-2.6: an active I/O connection is in Run.
    bus.scanner
        .write_output(mac(GROUP2), IoKind::Poll, &[9])
        .unwrap();
    bus.advance(26);
    let mut get_status = Bus::identity_request();
    get_status.path.attribute = Some(5);
    bus.local_tool
        .as_mut()
        .unwrap()
        .explicit(get_status)
        .unwrap();
    bus.pump();
    let status = bus
        .local_tool
        .as_mut()
        .unwrap()
        .take_result(&mut local_buf)
        .unwrap()
        .unwrap();
    assert_eq!((status.service, status.len), (0x8e, 2));
    assert_eq!(&local_buf[..2], &[0x60, 0]);
    bus.tool.as_mut().unwrap().close().unwrap();
    bus.local_tool.as_mut().unwrap().close().unwrap();
    bus.pump();
    assert_eq!(bus.tool.as_ref().unwrap().state(), UcmmState::Closed);
    assert_eq!(bus.local_tool.as_ref().unwrap().state(), UcmmState::Closed);
}

fn send_from_scanner(scanner: &mut impl Node) -> CanFrame {
    let sent = *scanner
        .pending_tx()
        .expect("scanner has an outgoing request");
    scanner.tx_result(TxOutcome::Sent);
    sent
}

#[test]
fn unusable_open_is_closed_before_the_scanner_retries() {
    // Vol. 3 Ed. 1.16 §2-7.2.2 and §2-7.2.4: an Open reply discloses
    // the created connection instance even when its format cannot be used.
    let mut scanner = Scanner::<1, 0, 32, 1>::new(mac(SCANNER));
    scanner.add(mac(UCMM), PeerConfig::default()).unwrap();
    scanner.set_link_state(LinkState::Online);
    let open = send_from_scanner(&mut scanner);
    let header = (open.data()[0] & 0x40) | SCANNER;
    scanner
        .on_frame(
            &CanFrame::new(0x740 | u16::from(UCMM), &[header, 0xcb, 0xf, 1, 0x34, 0x12]).unwrap(),
        )
        .unwrap();
    let close = send_from_scanner(&mut scanner);
    assert_eq!(close.id(), open.id());
    assert_eq!(close.data()[0] & 63, UCMM);
    assert_eq!(&close.data()[1..], &[0x4c, 0x34, 0x12]);
    scanner
        .on_frame(
            &CanFrame::new(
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
    scanner.set_link_state(LinkState::Online);
    for i in 0..5 {
        scanner.on_time(100 * i);
        let open = send_from_scanner(&mut scanner);
        assert_eq!(open.data()[0] & 63, UCMM);
        scanner
            .on_frame(
                &CanFrame::new(
                    0x740 | u16::from(UCMM),
                    &[(open.data()[0] & 0x40) | SCANNER, 0x94, 2, 2],
                )
                .unwrap(),
            )
            .unwrap();
    }
    scanner.add(mac(GROUP2), retry).unwrap();
    let next = send_from_scanner(&mut scanner);
    assert_eq!(next.data()[0] & 63, GROUP2);
    assert_eq!(next.data()[1], 0x4b);
}

#[test]
fn competing_controller_with_lower_mac_prevents_group2_allocation() {
    // Vol. 3 Ed. 1.16 §3-15.4.2: two losing Open timeouts cannot trigger
    // Allocate when another controller with a lower address is in contention.
    let mut scanner = Scanner::<1, 0, 32, 1>::new(mac(SCANNER));
    scanner.add(mac(GROUP2), PeerConfig::default()).unwrap();
    scanner.set_link_state(LinkState::Online);
    send_from_scanner(&mut scanner);
    scanner
        .on_frame(&CanFrame::new(0x781, &[GROUP2, 0x4b, 2, 0x30]).unwrap())
        .unwrap();
    scanner.on_time(1_000);
    let retry = send_from_scanner(&mut scanner);
    assert_eq!(retry.id(), 0x780 | u16::from(SCANNER));
    scanner.on_time(2_000);
    assert!(scanner.pending_tx().is_none());
    assert_eq!(scanner.status(mac(GROUP2)), Some(PeerStatus::Recovering));
}

#[test]
fn invalid_local_request_preserves_duplicate_final_ack_for_the_previous_exchange() {
    // Vol. 3 Ed. 1.16 §2-9.3: the sender can retry the last fragment if it lost
    // our ACK. A request which failed local encoding did not start a new exchange.
    use devicenet_host::{ClientError, ExplicitExchange, ExplicitRoute, MessageBodyFormat};
    let route = ExplicitRoute {
        request_id: 0x484,
        response_id: 0x483,
        request_header: 3,
        response_header: 3,
        format: MessageBodyFormat::EightEight,
    };
    let mut exchange = ExplicitExchange::<16>::new();
    exchange.start(route, Bus::identity_request()).unwrap();
    send_from_scanner(&mut exchange);
    exchange
        .on_frame(&CanFrame::new(0x483, &[0x83, 0, 0x8e, 1, 2, 3, 4, 5]).unwrap())
        .unwrap();
    assert_eq!(send_from_scanner(&mut exchange).data(), [0x83, 0xc0, 0]);
    let last = CanFrame::new(0x483, &[0x83, 0x81, 6, 7]).unwrap();
    exchange.on_frame(&last).unwrap();
    assert_eq!(send_from_scanner(&mut exchange).data(), [0x83, 0xc1, 0]);
    assert_eq!(exchange.take_response(&mut [0; 16]).unwrap(), Some(7));
    let mut invalid = Bus::identity_request();
    invalid.path.class = 0x100;
    assert_eq!(exchange.start(route, invalid), Err(ClientError::TooLarge));
    exchange.on_frame(&last).unwrap();
    assert_eq!(send_from_scanner(&mut exchange).data(), [0x83, 0xc1, 0]);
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
    scanner.set_link_state(LinkState::Online);
    // Two UCMM Open timeouts qualify Group 2 Only
    send_from_scanner(&mut scanner);
    scanner.on_time(1_000);
    send_from_scanner(&mut scanner);
    scanner.on_time(2_000);
    // Initial Allocate gets 0x0B / 0x02 (Already In Requested Mode)
    let alloc = send_from_scanner(&mut scanner);
    assert_eq!(alloc.data()[1], 0x4b);
    let hdr = alloc.data()[0];
    scanner
        .on_frame(&CanFrame::new(0x483, &[hdr, 0x94, 0x0b, 0x02]).unwrap())
        .unwrap();
    // Scanner emits Release (0x4C)
    let release = send_from_scanner(&mut scanner);
    assert_eq!(release.data()[1], 0x4c);
    scanner
        .on_frame(&CanFrame::new(0x483, &[release.data()[0], 0xcc]).unwrap())
        .unwrap();
    // Immediately issues Allocate (0x4B) without waiting retry_ms = 5000 ms!
    let realloc = send_from_scanner(&mut scanner);
    assert_eq!(realloc.data()[1], 0x4b);
    scanner
        .on_frame(&CanFrame::new(0x483, &[realloc.data()[0], 0xcb, 0]).unwrap())
        .unwrap();
    assert_eq!(scanner.status(mac(GROUP2)), Some(PeerStatus::Configuring));
    // Complete EPR configuration to reach OnlineGroup2
    let epr = send_from_scanner(&mut scanner);
    assert_eq!(epr.data()[1], 0x10);
    scanner
        .on_frame(&CanFrame::new(0x483, &[epr.data()[0], 0x90, 0xf4, 1]).unwrap())
        .unwrap();
    assert_eq!(scanner.status(mac(GROUP2)), Some(PeerStatus::OnlineGroup2));
}
