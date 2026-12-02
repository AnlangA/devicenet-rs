//! Group 2 Only controller proxy for a single owned server (Vol. 3 Ed. 1.16 §3-15.2–3).
use crate::{ClientError, ExplicitExchange, ExplicitRoute, MessageBodyFormat};
use devicenet_core::{CanFrame, ExplicitFragmentEngine as Port, MacId, Node, ReceiveBusy, Request};

const GET: u8 = 0x0e;
const SET: u8 = 0x10;
const DELETE: u8 = 9;
const DEFAULT_EPR: u16 = 2_500;

fn group3(mac: MacId, id: u8) -> u16 {
    0x600 | (u16::from(id) << 6) | u16::from(mac.get())
}

struct Tool<const B: usize> {
    expires: u64,
    port: Port<B>,
    mac: MacId,
    source: u8,
    epr: u16,
    timeout_action: u8,
    len: u16,
    xid: u8,
    has_expires: bool,
    retiring: bool,
    fragmented: bool,
}

impl<const B: usize> Tool<B> {
    const EMPTY: Self = Self {
        expires: 0,
        port: Port::new(),
        mac: MacId::new(0).unwrap(),
        source: 0,
        epr: DEFAULT_EPR,
        timeout_action: 1,
        len: 0,
        xid: 0,
        has_expires: false,
        retiring: false,
        fragmented: false,
    };

    fn open(slot: &mut Option<Self>, mac: MacId, source: u8, now: u64) {
        *slot = const { Some(Self::EMPTY) };
        let tool = slot.as_mut().expect("inserted proxy tool");
        tool.mac = mac;
        tool.source = source;
        tool.touch(now);
    }

    fn touch(&mut self, now: u64) {
        if self.epr != 0 {
            self.expires = now.saturating_add(u64::from(self.epr) * 4);
            self.has_expires = true;
        } else {
            self.has_expires = false;
        }
    }

    fn request_slice(&mut self, len: usize) -> &[u8] {
        let (rx_buf, tx_buf) = self.port.buffers();
        if self.fragmented {
            &rx_buf[..len]
        } else {
            &tx_buf[..len]
        }
    }

    fn error(&mut self, server: MacId, code: u8) {
        self.port.response_buffer()[..3].copy_from_slice(&[0x94, code, 0xff]);
        self.port
            .finish_response(3, group3(server, 4), self.mac.get() | self.xid);
    }

    fn connection(&mut self, server: MacId, format: MessageBodyFormat, now: u64) {
        // Vol. 1 Ed. 3.37 §3-4 and Vol. 3 §3-2: each tool sees its own instance 1.
        let len = usize::from(self.len);
        let mut stack_buf = [0u8; 8];
        let buf: &[u8] = if self.fragmented {
            &self.port.buffers().0[..len]
        } else {
            let n = len.min(stack_buf.len());
            stack_buf[..n].copy_from_slice(&self.port.response_buffer()[..n]);
            &stack_buf[..n]
        };
        let service = buf[0];
        let (_, _, args) = buf
            .get(1..)
            .and_then(|rest| format.decode_path(rest))
            .expect("already decoded local Connection Object");
        let mut data = [0; 2];
        let size: Result<usize, u8> = match (service, args) {
            (DELETE, []) => {
                self.retiring = true;
                Ok(0)
            }
            (DELETE, _) => Err(0x15),
            (GET | SET, []) => Err(0x13),
            (GET, [attr]) => match attr {
                1 | 2 | 3 | 6 | 12 => {
                    data[0] = match attr {
                        1 => 3,
                        2 => 0,
                        3 => 0x83,
                        6 => 0x33,
                        _ => self.timeout_action,
                    };
                    Ok(1)
                }
                4 | 5 | 7 | 8 | 9 | 13 | 15 => {
                    let val = match attr {
                        4 => group3(server, 4),
                        5 => group3(self.mac, self.source),
                        7 | 8 => B as u16,
                        9 => self.epr,
                        _ => 0,
                    };
                    data = val.to_le_bytes();
                    Ok(2)
                }
                14 | 16 => Ok(0),
                _ => Err(0x14),
            },
            (GET, _) => Err(0x15),
            (SET, [9, lo, hi]) => {
                data = [*lo, *hi];
                self.epr = u16::from_le_bytes(data);
                Ok(2)
            }
            (SET, [9, tail @ ..]) => Err(if tail.len() < 2 { 0x13 } else { 0x15 }),
            (SET, [12, value]) if matches!(value, 1 | 3) => {
                self.timeout_action = *value;
                Ok(0)
            }
            (SET, [12, _]) => Err(9),
            (SET, [12, tail @ ..]) => Err(if tail.is_empty() { 0x13 } else { 0x15 }),
            (SET, [1..=8 | 13..=16, ..]) => Err(0x0e),
            (SET, _) => Err(0x14),
            _ => Err(8),
        };
        self.len = 0;
        match size {
            Ok(n) => {
                let out = self.port.response_buffer();
                out[0] = service | 0x80;
                out[1..1 + n].copy_from_slice(&data[..n]);
                self.port
                    .finish_response(1 + n, group3(server, 4), self.mac.get() | self.xid);
            }
            Err(code) => self.error(server, code),
        }
        self.touch(now);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sender {
    Management,
    Server,
    Tool(usize),
}

struct Forward {
    deadline: u64,
    slot: Option<usize>,
    service: u8,
    has_deadline: bool,
}

/// One proxy per successful predefined explicit allocation. The caller supplies
/// the server's negotiated format and routes all relevant frames to this node.
/// Serialize its use of the Group 2 explicit port with local application calls.
pub struct Group2Proxy<const TOOLS: usize, const BYTES: usize = 64> {
    local: MacId,
    server: MacId,
    format: MessageBodyFormat,
    tools: [Option<Tool<BYTES>>; TOOLS],
    reuse: [(MacId, u64); TOOLS],
    management: Option<CanFrame>,
    down: ExplicitExchange<BYTES>,
    forward: Option<Forward>,
    last_xid: Option<u8>,
    clock: u64,
    local_active: bool,
    uncertain: bool,
    sending: Option<Sender>,
    cursor: usize,
}

impl<const T: usize, const B: usize> Group2Proxy<T, B> {
    const EMPTY: Self = Self {
        local: MacId::new(0).unwrap(),
        server: MacId::new(0).unwrap(),
        format: MessageBodyFormat::EightEight,
        tools: [const { None }; T],
        reuse: [(MacId::new(0).unwrap(), 0); T],
        management: None,
        down: ExplicitExchange::new(),
        forward: None,
        last_xid: None,
        clock: 0,
        local_active: false,
        uncertain: false,
        sending: None,
        cursor: 0,
    };

    pub const fn new(
        local: MacId,
        server: MacId,
        format: MessageBodyFormat,
    ) -> Result<Self, ClientError> {
        if local.get() == server.get() {
            return Err(ClientError::InvalidAddress);
        }
        Ok(Self {
            local,
            server,
            format,
            ..Self::EMPTY
        })
    }

    pub(crate) fn insert(
        slot: &mut Option<Self>,
        local: MacId,
        server: MacId,
        format: MessageBodyFormat,
    ) -> Result<(), ClientError> {
        if local == server {
            return Err(ClientError::InvalidAddress);
        }
        // The immutable template can be copied directly into the scanner slot
        // even when B or the configured number of tool connections is large.
        *slot = const { Some(Self::EMPTY) };
        let proxy = slot.as_mut().expect("inserted proxy");
        proxy.local = local;
        proxy.server = server;
        proxy.format = format;
        Ok(())
    }

    pub fn downstream_busy(&self) -> bool {
        self.forward.is_some() || self.down.engine().pending().is_some()
    }

    /// A failed downstream transaction requires the owner to reestablish its
    /// connection before constructing a fresh proxy. Old replies cannot then
    /// be delivered to a different tool.
    pub fn downstream_uncertain(&self) -> bool {
        self.uncertain
    }

    pub fn set_local_transaction_active(&mut self, active: bool) -> Result<(), ClientError> {
        if active && (self.downstream_busy() || self.down.busy()) {
            return Err(ClientError::Busy);
        }
        if active && self.uncertain {
            return Err(ClientError::NotConnected);
        }
        if active && !self.down.has_result() {
            self.down.reset();
            self.last_xid = None;
        }
        self.local_active = active;
        self.schedule();
        Ok(())
    }

    pub(crate) fn start_local_explicit(
        &mut self,
        route: ExplicitRoute,
        req: Request<'_>,
        now: u64,
    ) -> Result<(), ClientError> {
        if self.down.has_result() {
            return Err(ClientError::Busy);
        }
        self.set_local_transaction_active(true)?;
        if let Err(err) = self.down.start(route, req) {
            let _ = self.set_local_transaction_active(false);
            return Err(err);
        }
        self.down.on_time(now);
        self.schedule();
        Ok(())
    }

    pub(crate) fn local_exchange(&self) -> &ExplicitExchange<B> {
        &self.down
    }

    pub(crate) fn local_exchange_mut(&mut self) -> &mut ExplicitExchange<B> {
        &mut self.down
    }

    fn down_id(&self, port: u16) -> u16 {
        0x400 | (u16::from(self.server.get()) << 3) | port
    }

    fn record_cooldown(&mut self, mac: MacId, until: u64) {
        if until <= self.clock {
            return;
        }
        let idx = self
            .reuse
            .iter()
            .position(|(m, _)| *m == mac)
            .or_else(|| self.reuse.iter().position(|(_, d)| *d <= self.clock))
            .or_else(|| {
                self.reuse
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, (_, d))| *d)
                    .map(|(i, _)| i)
            });
        if let Some(i) = idx {
            self.reuse[i] = (mac, until);
        }
    }

    fn in_cooldown(&self, mac: MacId) -> bool {
        self.reuse
            .iter()
            .any(|&(m, until)| m == mac && until > self.clock)
    }

    fn remove(&mut self, slot: usize) {
        if let Some(t) = self.tools[slot].take() {
            let until = self.clock.saturating_add(u64::from(t.epr) * 4);
            self.record_cooldown(t.mac, until);
            if let Some(f) = &mut self.forward
                && f.slot == Some(slot)
            {
                f.slot = None
            }
        }
    }

    fn management(&mut self, source: MacId, data: &[u8]) -> Result<(), ReceiveBusy> {
        let &[header, service, ref args @ ..] = data else {
            return Ok(());
        };
        if header & 0xbf != self.server.get()
            || service & 0x80 != 0
            || source == self.local
            || source == self.server
        {
            return Ok(());
        }
        if self.management.is_some() {
            return Err(ReceiveBusy);
        }
        let mut out = [0; 8];
        out[0] = source.get() | (header & 0x40);
        out[1] = service | 0x80;
        let slot = self
            .tools
            .iter()
            .position(|t| t.as_ref().is_some_and(|t| t.mac == source));
        let result = match (service, args) {
            (0x4b, [_, ids]) => {
                let group = ids >> 4;
                let source_id = ids & 15;
                if group != 3 {
                    Err((if group <= 1 { 2 } else { 0x20 }, 1))
                } else if source_id > 4 {
                    Err((0x20, 2))
                } else if let Some(slot) = slot {
                    Err((
                        2,
                        if self.tools[slot]
                            .as_ref()
                            .is_some_and(|t| t.source == source_id)
                        {
                            4
                        } else {
                            2
                        },
                    ))
                } else if self.in_cooldown(source) {
                    Err((2, 3))
                } else if let Some(s) = self.tools.iter_mut().find(|s| s.is_none()) {
                    Tool::open(s, source, source_id, self.clock);
                    out[2..6].copy_from_slice(&[self.format.as_u8(), 4, 1, 0]);
                    Ok(6)
                } else {
                    Err((2, 2))
                }
            }
            (0x4c, [1, 0]) if slot.is_some() => {
                let i = slot.expect("checked slot");
                if self.sending == Some(Sender::Tool(i)) {
                    return Err(ReceiveBusy);
                }
                self.remove(i);
                Ok(2)
            }
            (0x4c, [_, _]) => Err((0x16, 0xff)),
            (0x4b | 0x4c, _) => Err((if args.len() < 2 { 0x13 } else { 0x15 }, 0xff)),
            _ => Err((8, 0xff)),
        };
        let n = match result {
            Ok(n) => n,
            Err((g, a)) => {
                out[1..4].copy_from_slice(&[0x94, g, a]);
                4
            }
        };
        self.management = CanFrame::new(group3(self.server, 5), &out[..n]).ok();
        Ok(())
    }

    fn tool_frame(&mut self, slot: usize, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let Some((&header, body)) = frame.data().split_first() else {
            return Ok(());
        };
        if header & 0x3f != self.server.get() {
            return Ok(());
        }
        let tool = self.tools[slot].as_mut().expect("routed by open tool");
        if tool.retiring {
            return Ok(());
        }
        let xid = header & 0x40;
        let active = self.forward.as_ref().is_some_and(|f| f.slot == Some(slot)) || tool.len != 0;
        let fragment = header & 0x80 != 0;
        if fragment {
            let Some(&ctrl) = body.first() else {
                return Ok(());
            };
            // An ACK or a retransmitted last fragment can belong to the current
            // operation. A new request cannot displace a queued/in-flight one.
            if active
                && ctrl >> 6 != 3
                && !(ctrl >> 6 == 2
                    && xid == tool.xid
                    && tool.fragmented
                    && tool.port.last_rx_receipt() == Some((tool.mac.get() | xid, ctrl)))
            {
                return Ok(());
            }
            let received = tool.port.receive_fragment(
                frame.data(),
                group3(self.server, 4),
                tool.mac.get() | xid,
                self.clock,
            )?;
            if let Some(message) = received
                && !active
            {
                tool.len = message.len() as u16;
                tool.xid = xid;
                tool.fragmented = true;
            }
            if tool.port.take_received_activity() {
                tool.touch(self.clock);
            }
        } else {
            if active || body.is_empty() || body[0] & 0x80 != 0 {
                return Ok(());
            }
            tool.port.accept_unfragmented()?;
            tool.port.response_buffer()[..body.len()].copy_from_slice(body);
            tool.len = body.len() as u16;
            tool.xid = xid;
            tool.fragmented = false;
            tool.touch(self.clock);
        }
        if tool.len > 0 {
            let len = usize::from(tool.len);
            let decoded = tool
                .request_slice(len)
                .get(1..)
                .and_then(|rest| self.format.decode_path(rest))
                .map(|(c, i, _)| (c, i));
            match decoded {
                Some((5, 1)) => tool.connection(self.server, self.format, self.clock),
                None => {
                    tool.len = 0;
                    tool.error(self.server, 0x13);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn schedule(&mut self) {
        if !self.local_active
            && !self.down.has_result()
            && self.forward.is_none()
            && self.down.engine().pending().is_none()
        {
            let down_id = self.down_id(4);
            let local_mac = self.local.get();
            for distance in 0..T {
                let slot = (self.cursor + distance) % T;
                let Some(tool) = self.tools[slot].as_mut() else {
                    continue;
                };
                if tool.retiring || tool.len == 0 {
                    continue;
                }
                let len = usize::from(core::mem::take(&mut tool.len));
                if self.uncertain {
                    tool.error(self.server, 2);
                    continue;
                }
                let xid = tool.xid;
                let request = tool.request_slice(len);
                let service = request[0];
                if service & 0x80 != 0 {
                    continue;
                }
                let local_hdr = local_mac | xid;
                let down = self.down.engine_mut();
                down.reset();
                down.response_buffer()[..len].copy_from_slice(request);
                // The forwarding rule rewrites MAC IDs and CAN identifiers,
                // preserving the transaction bit on both links (§3-15.3).
                down.finish_response(len, down_id, local_hdr);
                self.forward = Some(Forward {
                    deadline: 0,
                    slot: Some(slot),
                    service,
                    has_deadline: false,
                });
                self.last_xid = Some(xid);
                self.cursor = (slot + 1) % T;
                break;
            }
        }
        // Keep a handed-out CAN mailbox stable until its completion callback.
        if self.sending.is_none() {
            self.sending = if self.management.is_some() {
                Some(Sender::Management)
            } else if self.down.pending_tx().is_some() {
                Some(Sender::Server)
            } else {
                self.tools
                    .iter()
                    .position(|s| s.as_ref().is_some_and(|t| t.port.pending().is_some()))
                    .map(Sender::Tool)
            };
        }
    }

    fn server_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if self.local_active {
            return self.down.on_frame(frame);
        }
        if self.down.has_result() {
            return self.down.on_frame(frame);
        }
        let Some((&header, body)) = frame.data().split_first() else {
            return Ok(());
        };
        let xid = header & 0x40;
        if header & 0x3f != self.local.get() || self.last_xid != Some(xid) {
            return Ok(());
        }
        if self.forward.as_ref().is_some_and(|f| !f.has_deadline) {
            return Ok(());
        }
        let down_id = self.down_id(4);
        let destination = self.forward.as_ref().and_then(|f| f.slot);
        let service = self.forward.as_ref().map(|f| f.service);
        // After delivering a response, re-ACK only a repeated final
        // fragment if the previous sender missed its confirmation.
        if service.is_none()
            && !(header & 0x80 != 0
                && body.first().is_some_and(|&c| {
                    c >> 6 == 2
                        && self.down.engine().last_rx_receipt()
                            == Some((self.local.get() | xid, c))
                }))
        {
            return Ok(());
        }
        let payload = if header & 0x80 != 0 {
            let local_hdr = self.local.get() | xid;
            let down = self.down.engine_mut();
            let response = down.receive_fragment(frame.data(), down_id, local_hdr, self.clock)?;
            if let Some(m) = response {
                m
            } else {
                if down.take_received_activity()
                    && let Some(f) = &mut self.forward
                {
                    f.deadline = self.clock.saturating_add(3_000);
                    f.has_deadline = true;
                }
                return Ok(());
            }
        } else {
            body
        };
        let Some(service) = service else {
            return Ok(());
        };
        if !matches!(payload, [0x94, _, _]) && payload.first() != Some(&(service | 0x80)) {
            return Ok(());
        }
        if let Some(slot) = destination
            && let Some(tool) = &mut self.tools[slot]
        {
            tool.port.response_buffer()[..payload.len()].copy_from_slice(payload);
            tool.port.finish_response(
                payload.len(),
                group3(self.server, 4),
                tool.mac.get() | tool.xid,
            );
        }
        self.forward = None;
        Ok(())
    }
}

impl<const T: usize, const B: usize> Node for Group2Proxy<T, B> {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let id = frame.id();
        if id >> 6 == 0x1e {
            self.management(
                MacId::new((id & 63) as u8).expect("six-bit source"),
                frame.data(),
            )?;
        } else if id == self.down_id(3) {
            self.server_frame(frame)?;
        } else if let Some(slot) = self
            .tools
            .iter()
            .position(|s| s.as_ref().is_some_and(|t| group3(t.mac, t.source) == id))
        {
            self.tool_frame(slot, frame)?;
        }
        self.schedule();
        Ok(())
    }

    fn on_time(&mut self, now: u64) {
        self.clock = self.clock.max(now);
        if self.local_active {
            self.down.on_time(self.clock);
        } else {
            self.down.engine_mut().on_time(self.clock);
        }
        for slot in 0..T {
            let Some(tool) = &mut self.tools[slot] else {
                continue;
            };
            tool.port.on_time(self.clock);
            if tool.has_expires && tool.expires <= self.clock {
                tool.retiring = true;
                tool.has_expires = false;
                if self.sending != Some(Sender::Tool(slot)) {
                    self.remove(slot);
                }
            }
        }
        if self
            .forward
            .as_ref()
            .is_some_and(|f| f.has_deadline && f.deadline <= self.clock)
        {
            let f = self.forward.take().expect("expired transaction");
            if let Some(t) = f.slot.and_then(|s| self.tools[s].as_mut()) {
                t.error(self.server, 1);
            }
            self.uncertain = true;
            // An already submitted downstream frame must keep its generation
            // until the driver's completion; all subsequent requests fail.
            if self.sending != Some(Sender::Server) {
                self.down.engine_mut().reset();
            }
        }
        self.schedule();
    }

    fn next_deadline(&self) -> Option<u64> {
        let mut earliest = if self.local_active {
            self.down.next_deadline()
        } else {
            self.down.engine().next_deadline()
        };
        let mut consider = |next: Option<u64>| {
            if let Some(next) = next {
                earliest = Some(earliest.map_or(next, |current| next.min(current)));
            }
        };
        consider(
            self.forward
                .as_ref()
                .and_then(|f| f.has_deadline.then_some(f.deadline)),
        );
        for tool in self.tools.iter().flatten() {
            consider(tool.has_expires.then_some(tool.expires));
            consider(tool.port.next_deadline());
        }
        earliest
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        match self.sending? {
            Sender::Management => self.management.as_ref(),
            Sender::Server => self.down.pending_tx(),
            Sender::Tool(s) => self.tools[s].as_ref()?.port.pending(),
        }
    }

    fn tx_result(&mut self, sent: bool) {
        if !sent {
            return;
        }
        match self.sending.take() {
            Some(Sender::Management) => {
                self.management = None;
            }
            Some(Sender::Server) => {
                if self.local_active {
                    self.down.tx_result(true);
                } else {
                    self.down.engine_mut().tx_result(true, self.clock);
                    if self.uncertain {
                        self.down.engine_mut().reset();
                    }
                    if let Some(f) = &mut self.forward {
                        f.deadline = self.clock.saturating_add(3_000);
                        f.has_deadline = true;
                    }
                }
            }
            Some(Sender::Tool(i)) => {
                if let Some(tool) = &mut self.tools[i] {
                    tool.port.tx_result(true, self.clock);
                    if tool.retiring && tool.port.pending().is_none() {
                        self.remove(i);
                    }
                }
            }
            None => {}
        }
        self.schedule();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(node: &mut impl Node) -> CanFrame {
        let f = *node.pending_tx().unwrap();
        node.tx_result(true);
        f
    }

    #[test]
    fn proxy_forwards_fragmented_request_without_request_copy_buffer_and_enforces_cooldown() {
        let local = MacId::new(1).unwrap();
        let server = MacId::new(2).unwrap();
        let mut proxy = Group2Proxy::<2, 32>::new(local, server, MessageBodyFormat::EightEight).unwrap();

        // Open tool session.
        proxy
            .on_frame(&CanFrame::new(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        let open_rsp = send(&mut proxy);
        assert_eq!(open_rsp, CanFrame::new(0x602 | (5 << 6), &[10, 0xcb, 0, 4, 1, 0]).unwrap());

        // Tool reads local proxy Connection Object Instance 1 Attribute 7 (size = 32).
        proxy
            .on_frame(&CanFrame::new(0x60a, &[2, 0x0e, 5, 1, 7]).unwrap())
            .unwrap();
        let conn_rsp = send(&mut proxy);
        assert_eq!(conn_rsp, CanFrame::new(0x602 | (4 << 6), &[10, 0x8e, 32, 0]).unwrap());

        // Tool sends a fragmented request (10 bytes) -> proxy forwards to Group 2 Port 4 (0x414).
        proxy
            .on_frame(&CanFrame::new(0x60a, &[0x82, 0x00, 0x10, 4, 7, 3, 1, 2]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[10 | 0x80, 0xc0, 0]);
        proxy
            .on_frame(&CanFrame::new(0x60a, &[0x82, 0x81, 3, 4, 5, 6]).unwrap())
            .unwrap();
        let mut saw_tool_ack = false;
        let mut down_f0 = None;
        for _ in 0..2 {
            let f = send(&mut proxy);
            if f.id() == 0x702 {
                saw_tool_ack = true;
            } else if f.id() == 0x414 {
                down_f0 = Some(f);
            }
        }
        assert!(saw_tool_ack);
        assert_eq!(down_f0.unwrap().data(), &[0x81, 0x00, 0x10, 4, 7, 3, 1, 2]);
        proxy
            .on_frame(&CanFrame::new(0x413, &[0x81, 0xc0, 0]).unwrap())
            .unwrap();
        let down_f1 = send(&mut proxy);
        assert_eq!(down_f1.data(), &[0x81, 0x81, 3, 4, 5, 6]);
        proxy
            .on_frame(&CanFrame::new(0x413, &[0x81, 0xc1, 0]).unwrap())
            .unwrap();
        proxy
            .on_frame(&CanFrame::new(0x413, &[1, 0x90]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy), CanFrame::new(0x702, &[10, 0x90]).unwrap());

        // Close tool -> cooldown blocks immediate reopen.
        proxy
            .on_frame(&CanFrame::new(0x78a, &[2, 0x4c, 1, 0]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[10, 0xcc]);
        proxy
            .on_frame(&CanFrame::new(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[10, 0x94, 2, 3]);
        proxy.on_time(10_000);
        proxy
            .on_frame(&CanFrame::new(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data()[1], 0xcb);
    }
}
