//! Group 2 Only controller proxy for a single owned server (Vol. 3 Ed. 1.16 §3-15.2–3).

mod tool;

use self::tool::{PROXY_SERVER_PORT_ID, RequestSource, Tool, proxy_server_id};
use crate::{ClientError, ExchangeRoute, ExplicitExchange, MessageBodyFormat};
use core::fmt;
use devicenet_core::protocol::{
    additional_status,
    can_id::{self, Group2Message},
    connection, fragment, general_status, service, ucmm_status,
};
use devicenet_core::{
    CanFrame, ExplicitGroup, ExplicitRoute, FragmentRx, FragmentTimerEvent, MacId, Node, PendingTx,
    ReceiveBusy, Request, TxCompletion, TxOutcome, TxToken,
};

/// Downstream forwarded explicit response timeout (ms).
const FORWARD_TIMEOUT_MS: u64 = 3_000;
const ZERO_MAC: MacId = MacId::new(0).expect("MAC ID 0 is valid");
const FLAG_LOCAL_ACTIVE: u8 = 1 << 0;
const FLAG_UNCERTAIN: u8 = 1 << 1;
const FLAG_RETIRED: u8 = 1 << 2;
const FLAG_YIELD_MGMT: u8 = 1 << 3;
const FLAG_YIELD_SERVER: u8 = 1 << 4;
const FLAG_DUPLICATE_PROXY: u8 = 1 << 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sender {
    Management,
    Server,
    Tool(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ForwardPhase {
    Sending,
    AwaitingFinalAck,
    Waiting,
    FinalAck,
}

struct Forward {
    deadline: u64,
    slot: Option<usize>,
    service: u8,
    phase: ForwardPhase,
}

/// Group 2 Only explicit-message proxy for a single owned server (Vol. 3 Ed. 1.16 §3-15.2–3).
///
/// Construct one proxy per successful predefined explicit allocation with the server's
/// negotiated format, route relevant frames to this node, and serialize its use of the
/// Group 2 explicit port with local controller calls.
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
    flags: u8,
    tool_tx_cursor: usize,
    sending: Option<Sender>,
    tx_token: TxToken,
    cursor: usize,
}

impl<const T: usize, const B: usize> fmt::Debug for Group2Proxy<T, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let active_tools = self.tools.iter().flatten().count();
        f.debug_struct("Group2Proxy")
            .field("local", &self.local)
            .field("server", &self.server)
            .field("format", &self.format)
            .field("clock", &self.clock)
            .field("local_active", &self.is_local_active())
            .field("uncertain", &self.is_downstream_uncertain())
            .field("sending", &self.sending)
            .field("active_tools", &active_tools)
            .finish_non_exhaustive()
    }
}

impl<const T: usize, const B: usize> Group2Proxy<T, B> {
    pub(crate) const EMPTY: Self = {
        assert!(
            B >= fragment::EXPLICIT_UNFRAG_MAX && B <= u16::MAX as usize,
            "Group2Proxy buffer capacity BYTES must be in 7..=65535"
        );
        Self {
            local: ZERO_MAC,
            server: ZERO_MAC,
            format: MessageBodyFormat::EightEight,
            tools: [const { None }; T],
            reuse: [(ZERO_MAC, 0); T],
            management: None,
            down: ExplicitExchange::new(),
            forward: None,
            last_xid: None,
            clock: 0,
            flags: 0,
            tool_tx_cursor: 0,
            sending: None,
            tx_token: TxToken::from_raw(0),
            cursor: 0,
        }
    };

    /// Creates a proxy for an owned Group 2 Only `server` using negotiated `format`.
    ///
    /// Enforces `7 <= BYTES <= u16::MAX` at compile time. Advance [`Node::on_time`]
    /// to the current monotonic clock before feeding frames if starting at a non-zero time.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidAddress`] when `local == server`.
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

    #[cfg(test)]
    pub(crate) fn insert(
        slot: &mut Option<Self>,
        local: MacId,
        server: MacId,
        format: MessageBodyFormat,
        now: u64,
    ) -> Result<(), ClientError> {
        *slot = const { Some(Self::EMPTY) };
        if let Some(proxy) = slot.as_mut() {
            proxy.configure_at(local, server, format, now)?;
        }
        Ok(())
    }

    pub(crate) fn configure_at(
        &mut self,
        local: MacId,
        server: MacId,
        format: MessageBodyFormat,
        now: u64,
    ) -> Result<(), ClientError> {
        if local == server {
            return Err(ClientError::InvalidAddress);
        }
        self.local = local;
        self.server = server;
        self.format = format;
        self.clock = now;
        self.down.on_time(now);
        Ok(())
    }

    const fn is_local_active(&self) -> bool {
        self.flags & FLAG_LOCAL_ACTIVE != 0
    }

    pub(crate) const fn is_retired(&self) -> bool {
        self.flags & FLAG_RETIRED != 0
    }

    /// Returns `true` if another node was observed transmitting on this server's
    /// UCMM Response CAN ID (`0x740 | server`), retiring the proxy to avoid bus collisions.
    #[must_use]
    pub const fn has_duplicate_proxy(&self) -> bool {
        self.flags & FLAG_DUPLICATE_PROXY != 0
    }

    pub(crate) fn retire_for_recovery(&mut self) {
        if self.is_local_active() || self.down.has_result() {
            self.down.link_lost();
        } else {
            self.down.reset();
        }
        self.flags = FLAG_RETIRED | (self.flags & FLAG_DUPLICATE_PROXY);
        self.management = None;
        self.forward = None;
        self.sending = None;
        self.tx_token = self.tx_token.next();
        for tool in &mut self.tools {
            *tool = None;
        }
    }

    /// Returns `true` while a forwarded tool transaction occupies the downstream Group 2 port.
    #[must_use]
    pub fn is_downstream_busy(&self) -> bool {
        self.forward.is_some() || self.down.engine().pending().is_some()
    }

    /// Returns `true` if a failed downstream transaction left the server port uncertain.
    ///
    /// When `true`, the owner must re-establish its connection before constructing a fresh
    /// proxy so stale replies cannot be delivered to a different configuration tool.
    #[must_use]
    pub const fn is_downstream_uncertain(&self) -> bool {
        self.flags & FLAG_UNCERTAIN != 0
    }

    fn require_local_port(&self) -> Result<(), ClientError> {
        if self.is_downstream_uncertain() || self.is_retired() {
            return Err(ClientError::NotConnected);
        }
        if self.is_local_active() || self.is_downstream_busy() || self.down.is_busy() {
            return Err(ClientError::Busy);
        }
        Ok(())
    }

    /// Reserve the downstream Group 2 explicit port for a local controller transaction.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if a downstream forwarded transaction is
    /// still active, or [`ClientError::NotConnected`] if the downstream link is
    /// uncertain and must be re-established.
    pub fn begin_local_transaction(&mut self) -> Result<(), ClientError> {
        self.require_local_port()?;
        if !self.down.has_result() {
            self.down.reset();
            self.last_xid = None;
        }
        self.flags |= FLAG_LOCAL_ACTIVE;
        self.schedule();
        Ok(())
    }

    /// Releases the downstream Group 2 explicit port back to proxied configuration tools.
    pub fn end_local_transaction(&mut self) {
        self.flags &= !FLAG_LOCAL_ACTIVE;
        self.schedule();
    }

    pub(crate) fn start_local_explicit(
        &mut self,
        route: ExchangeRoute,
        req: Request<'_>,
        now: u64,
    ) -> Result<(), ClientError> {
        self.require_local_port()?;
        // Retain the last ACK receipt on a local encoding failure.
        self.down.start(route, req)?;
        self.last_xid = None;
        self.flags |= FLAG_LOCAL_ACTIVE;
        self.down.on_time(now);
        self.schedule();
        Ok(())
    }

    pub(crate) const fn local_exchange(&self) -> &ExplicitExchange<B> {
        &self.down
    }

    pub(crate) const fn local_exchange_mut(&mut self) -> &mut ExplicitExchange<B> {
        &mut self.down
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
        if let Some(entry) = idx.and_then(|i| self.reuse.get_mut(i)) {
            *entry = (mac, until);
        }
    }

    fn in_cooldown(&self, mac: MacId) -> bool {
        self.reuse
            .iter()
            .any(|&(m, until)| m == mac && until > self.clock)
    }

    fn remove(&mut self, slot: usize) {
        if let Some(t) = self.tools.get_mut(slot).and_then(Option::take) {
            let until = self
                .clock
                .saturating_add(u64::from(t.epr) * connection::WATCHDOG_MULTIPLIER);
            self.record_cooldown(t.mac, until);
            let cancel_unsent = self
                .forward
                .as_ref()
                .is_some_and(|f| f.slot == Some(slot) && f.phase == ForwardPhase::Sending)
                && self.sending != Some(Sender::Server)
                && self.down.engine().next_deadline().is_none()
                && !self.is_local_active()
                && !self.down.has_result();
            if cancel_unsent {
                self.forward = None;
                self.down.engine_mut().reset();
            } else if let Some(f) = &mut self.forward
                && f.slot == Some(slot)
            {
                f.slot = None;
            }
        }
    }

    fn handle_open(
        &mut self,
        source: MacId,
        first: u8,
        ids: u8,
        existing_slot: Option<usize>,
        out: &mut [u8; 8],
    ) -> Result<usize, (u8, u8)> {
        // A Node Ping (Group Select F) always gets 20/01, including when
        // the preferred body format is reserved (Table 2-7.5 note 2).
        let group = ExplicitGroup::from_select(ids >> can_id::UCMM_GROUP_SHIFT).ok_or((
            general_status::INVALID_PARAMETER,
            ucmm_status::INVALID_GROUP_SELECT,
        ))?;
        if (first & 0x0F) > 4 {
            return Err((general_status::INVALID_PARAMETER, additional_status::NONE));
        }
        let source_id = ids & can_id::GROUP3_SOURCE_MASK;
        if group != ExplicitGroup::Three {
            return Err((
                general_status::RESOURCE_UNAVAILABLE,
                ucmm_status::UNSUPPORTED_GROUP,
            ));
        }
        if source_id > ExplicitGroup::Three.max_id() {
            return Err((
                general_status::INVALID_PARAMETER,
                ucmm_status::INVALID_SOURCE_ID,
            ));
        }
        if let Some(slot) = existing_slot {
            let same_source = self
                .tools
                .get(slot)
                .and_then(Option::as_ref)
                .is_some_and(|t| t.source == source_id);
            return Err((
                general_status::RESOURCE_UNAVAILABLE,
                if same_source {
                    ucmm_status::DUPLICATE_OPEN
                } else {
                    ucmm_status::NO_MORE_CONNECTIONS
                },
            ));
        }
        if self.in_cooldown(source) {
            return Err((
                general_status::RESOURCE_UNAVAILABLE,
                ucmm_status::NO_MORE_IDENTIFIERS,
            ));
        }
        if let Some(slot) = self.tools.iter_mut().find(|s| s.is_none()) {
            Tool::open(slot, source, source_id, self.clock);
            out[2..6].copy_from_slice(&[self.format.as_u8(), PROXY_SERVER_PORT_ID, 1, 0]);
            Ok(6)
        } else {
            Err((
                general_status::RESOURCE_UNAVAILABLE,
                ucmm_status::NO_MORE_CONNECTIONS,
            ))
        }
    }

    fn management(&mut self, source: MacId, data: &[u8]) -> Result<(), ReceiveBusy> {
        let &[header, service, ref args @ ..] = data else {
            return Ok(());
        };
        if header & fragment::EXPLICIT_NO_XID_MASK != self.server.get()
            || service & service::REPLY_BIT != 0
            || source == self.local
            || source == self.server
        {
            return Ok(());
        }
        if self.management.is_some() {
            return Err(ReceiveBusy);
        }
        let mut out = [0u8; 8];
        out[0] = source.get() | (header & fragment::EXPLICIT_XID_BIT);
        out[1] = service | service::REPLY_BIT;
        let slot = self
            .tools
            .iter()
            .position(|t| t.as_ref().is_some_and(|t| t.mac == source));
        let result = match (service, args, slot) {
            (service::UCMM_OPEN, [first, ids], slot) => {
                self.handle_open(source, *first, *ids, slot, &mut out)
            }
            (service::UCMM_CLOSE, [1, 0], Some(i)) => {
                if self.sending == Some(Sender::Tool(i)) {
                    return Err(ReceiveBusy);
                }
                self.remove(i);
                Ok(2)
            }
            (service::UCMM_CLOSE, [_, _], _) => Err((
                general_status::OBJECT_DOES_NOT_EXIST,
                additional_status::NONE,
            )),
            (service::UCMM_OPEN | service::UCMM_CLOSE, _, _) => Err((
                if args.len() < 2 {
                    general_status::NOT_ENOUGH_DATA
                } else {
                    general_status::TOO_MUCH_DATA
                },
                additional_status::NONE,
            )),
            _ => Err((
                general_status::SERVICE_NOT_SUPPORTED,
                additional_status::NONE,
            )),
        };
        let n = match result {
            Ok(n) => n,
            Err((g, a)) => {
                out[1..4].copy_from_slice(&[service::ERROR_RESPONSE, g, a]);
                4
            }
        };
        self.management = out
            .get(..n)
            .and_then(|slice| CanFrame::new(can_id::ucmm_response_id(self.server), slice).ok());
        Ok(())
    }

    fn receive_tool_fragment(
        &mut self,
        slot: usize,
        xid: u8,
        frame: &CanFrame,
        body: &[u8],
    ) -> Result<(), ReceiveBusy> {
        let Some(&ctrl) = body.first() else {
            return Ok(());
        };
        let Some(tool) = self.tools.get_mut(slot).and_then(Option::as_mut) else {
            return Ok(());
        };
        let active = self.forward.as_ref().is_some_and(|f| f.slot == Some(slot)) || tool.len != 0;
        // CT31.5 CCommonObjTest::UnusedServices (RVA 0x099ec0 / 0x3af390): drop
        // fragmented explicit requests with service > 0x7F silently with no ACK or reply.
        if !active && ctrl == 0 && body.get(1).is_some_and(|s| s & service::REPLY_BIT != 0) {
            return Ok(());
        }
        // An ACK or a retransmitted last fragment can belong to the current
        // operation. A new request cannot displace a queued/in-flight one.
        if active
            && ctrl >> fragment::KIND_SHIFT != fragment::KIND_ACK
            && !(ctrl >> fragment::KIND_SHIFT == fragment::KIND_LAST
                && xid == tool.xid
                && tool.request_source == RequestSource::Fragmented
                && tool.port.last_rx_receipt() == Some((tool.mac.get() | xid, ctrl)))
        {
            return Ok(());
        }
        let is_ack = ctrl >> fragment::KIND_SHIFT == fragment::KIND_ACK;
        let reply_route = ExplicitRoute::new(proxy_server_id(self.server), tool.mac.get() | xid);
        let rx = tool.port.receive_fragment(frame.data(), reply_route)?;
        let refreshes = rx.refreshes_watchdog();
        let completed_len = match rx {
            FragmentRx::Completed(message) => Some(message.len()),
            _ => None,
        };
        if !active
            && !is_ack
            && tool
                .port
                .input_data()
                .first()
                .is_some_and(|s| s & service::REPLY_BIT != 0)
        {
            tool.port.reset();
            tool.len = 0;
            return Ok(());
        }
        if let Some(msg_len) = completed_len
            && !active
        {
            tool.len = u16::try_from(msg_len).unwrap_or(u16::MAX);
            tool.xid = xid;
            tool.request_source = RequestSource::AwaitingFinalAck;
        }
        if refreshes {
            tool.touch(self.clock);
        }
        Ok(())
    }

    fn tool_frame(&mut self, slot: usize, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let Some((&header, body)) = frame.data().split_first() else {
            return Ok(());
        };
        if header & can_id::MAC_MASK != self.server.get() {
            return Ok(());
        }
        if self
            .tools
            .get(slot)
            .and_then(Option::as_ref)
            .is_none_or(|tool| tool.retiring)
        {
            return Ok(());
        }
        let xid = header & fragment::EXPLICIT_XID_BIT;
        let is_fragment = header & fragment::EXPLICIT_FRAG_BIT != 0;
        if is_fragment {
            self.receive_tool_fragment(slot, xid, frame, body)?;
        } else {
            let Some(tool) = self.tools.get_mut(slot).and_then(Option::as_mut) else {
                return Ok(());
            };
            let active =
                self.forward.as_ref().is_some_and(|f| f.slot == Some(slot)) || tool.len != 0;
            let Some(&first_service) = body.first() else {
                return Ok(());
            };
            if active || first_service & service::REPLY_BIT != 0 {
                return Ok(());
            }
            tool.port.accept_unfragmented()?;
            let Some(dst) = tool.port.response_buffer().get_mut(..body.len()) else {
                tool.error(self.server, general_status::TOO_MUCH_DATA);
                return Ok(());
            };
            dst.copy_from_slice(body);
            tool.len = u16::try_from(body.len()).unwrap_or(u16::MAX);
            tool.xid = xid;
            tool.request_source = RequestSource::Unfragmented;
            tool.touch(self.clock);
            tool.dispatch(self.server, self.format, self.clock);
        }
        Ok(())
    }

    fn pending_frame_for(&self, sender: Sender) -> Option<&CanFrame> {
        match sender {
            Sender::Management => self.management.as_ref(),
            Sender::Server => self.down.pending_frame(),
            Sender::Tool(s) => self.tools.get(s)?.as_ref()?.port.pending(),
        }
    }

    pub(crate) fn schedule(&mut self) {
        if self.is_retired() {
            self.sending = None;
            return;
        }
        if let Some(sender) = self.sending
            && self.pending_frame_for(sender).is_none()
        {
            self.sending = None;
            self.tx_token = self.tx_token.next();
        }
        self.schedule_forward();
        self.schedule_tx();
    }

    fn schedule_forward(&mut self) {
        if self.is_local_active()
            || self.down.has_result()
            || self.forward.is_some()
            || self.down.engine().pending().is_some()
            || T == 0
        {
            return;
        }
        let down_id = Group2Message::ExplicitRequest.can_id(self.server);
        let local_mac = self.local.get();
        let uncertain = self.is_downstream_uncertain();
        for distance in 0..T {
            let slot = (self.cursor + distance) % T;
            let Some(tool) = self.tools.get_mut(slot).and_then(Option::as_mut) else {
                continue;
            };
            if tool.retiring
                || tool.len == 0
                || tool.request_source == RequestSource::AwaitingFinalAck
            {
                continue;
            }
            let len = usize::from(core::mem::take(&mut tool.len));
            if uncertain {
                tool.error(self.server, general_status::RESOURCE_UNAVAILABLE);
                continue;
            }
            let xid = tool.xid;
            let Some(request) = tool.request_slice(len) else {
                tool.error(self.server, general_status::NOT_ENOUGH_DATA);
                continue;
            };
            let Some(&service) = request.first() else {
                tool.error(self.server, general_status::NOT_ENOUGH_DATA);
                continue;
            };
            if service & service::REPLY_BIT != 0 {
                continue;
            }
            let down = self.down.engine_mut();
            down.reset();
            let Some(dst) = down.response_buffer().get_mut(..len) else {
                tool.error(self.server, general_status::TOO_MUCH_DATA);
                continue;
            };
            dst.copy_from_slice(request);
            // The forwarding rule rewrites MAC IDs and CAN identifiers,
            // preserving the transaction bit on both links (§3-15.3).
            let down_route = ExplicitRoute::new(down_id, local_mac | xid);
            down.finish_response(len, down_route);
            self.forward = Some(Forward {
                deadline: 0,
                slot: Some(slot),
                service,
                phase: ForwardPhase::Sending,
            });
            self.last_xid = Some(xid);
            self.cursor = (slot + 1) % T;
            break;
        }
    }

    fn schedule_tx(&mut self) {
        // Keep a handed-out CAN mailbox stable until its completion callback while
        // bounding Management/Server priority and rotating fairly across Tools.
        if self.sending.is_some() {
            return;
        }
        let has_mgmt = self.management.is_some();
        let has_server = self.down.pending_frame().is_some();
        let next_tool = if T == 0 {
            None
        } else {
            let start = self.tool_tx_cursor % T;
            (0..T).map(|offset| (start + offset) % T).find(|&slot| {
                self.tools
                    .get(slot)
                    .and_then(Option::as_ref)
                    .is_some_and(|t| t.port.pending().is_some())
            })
        };
        self.sending = if has_mgmt
            && (self.flags & FLAG_YIELD_MGMT == 0 || (!has_server && next_tool.is_none()))
        {
            if has_server || next_tool.is_some() {
                self.flags |= FLAG_YIELD_MGMT;
            }
            Some(Sender::Management)
        } else if has_server && (self.flags & FLAG_YIELD_SERVER == 0 || next_tool.is_none()) {
            if next_tool.is_some() {
                self.flags |= FLAG_YIELD_SERVER;
            } else {
                self.flags &= !FLAG_YIELD_MGMT;
            }
            Some(Sender::Server)
        } else if let Some(slot) = next_tool {
            self.tool_tx_cursor = (slot + 1) % T;
            self.flags &= !(FLAG_YIELD_MGMT | FLAG_YIELD_SERVER);
            Some(Sender::Tool(slot))
        } else {
            None
        };
        if self.sending.is_some() {
            self.tx_token = self.tx_token.next();
        }
    }

    fn deliver_server_payload(&mut self, destination: Option<usize>, payload: &[u8]) {
        if let Some(slot) = destination
            && let Some(tool) = self.tools.get_mut(slot).and_then(Option::as_mut)
        {
            tool.reply(self.server, payload);
        }
        self.forward = None;
    }

    fn server_fragmented_frame(
        &mut self,
        frame: &CanFrame,
        xid: u8,
        service: Option<u8>,
    ) -> Result<(), ReceiveBusy> {
        let down_id = Group2Message::ExplicitRequest.can_id(self.server);
        let down_route = ExplicitRoute::new(down_id, self.local.get() | xid);
        let down = self.down.engine_mut();
        let rx = down.receive_fragment(frame.data(), down_route)?;
        let payload_len = match rx {
            FragmentRx::Completed(body_slice) => body_slice.len(),
            FragmentRx::OverflowNackQueued => {
                // Vol. 3 §2-9.3: overflow NACK terminates the oversized reply cleanly
                // without losing server synchronization, so keep `uncertain == false`.
                if let Some(f) = self.forward.take()
                    && let Some(t) = f.slot.and_then(|s| self.tools.get_mut(s)?.as_mut())
                {
                    t.error(self.server, general_status::REPLY_DATA_TOO_LARGE);
                }
                return Ok(());
            }
            FragmentRx::AckRejected(status) => {
                if let Some(f) = self.forward.take() {
                    let code = if status == fragment::ACK_TOO_MUCH_DATA {
                        general_status::TOO_MUCH_DATA
                    } else {
                        general_status::CONNECTION_FAILURE
                    };
                    if let Some(t) = f.slot.and_then(|s| self.tools.get_mut(s)?.as_mut()) {
                        t.error(self.server, code);
                    }
                }
                return Ok(());
            }
            FragmentRx::Progress | FragmentRx::AckAccepted => {
                if down.pending().is_none()
                    && down.next_deadline().is_none()
                    && let Some(f) = &mut self.forward
                {
                    f.deadline = self.clock.saturating_add(FORWARD_TIMEOUT_MS);
                    f.phase = ForwardPhase::Waiting;
                }
                return Ok(());
            }
            FragmentRx::Ignored | _ => return Ok(()),
        };
        let Some(service) = service else {
            return Ok(());
        };
        let Some(payload) = self.down.engine().input_data().get(..payload_len) else {
            return Ok(());
        };
        if !reply_matches_service(payload, service) {
            return Ok(());
        }
        // The response stays in the downstream reassembly buffer until
        // its final ACK is confirmed. No tool can receive a partial exchange.
        if let Some(f) = &mut self.forward {
            f.phase = ForwardPhase::FinalAck;
        }
        Ok(())
    }

    fn server_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if self.is_local_active() || self.last_xid.is_none() || self.down.has_result() {
            return self.down.on_frame(frame);
        }
        let Some((&header, body)) = frame.data().split_first() else {
            return Ok(());
        };
        let xid = header & fragment::EXPLICIT_XID_BIT;
        if header & can_id::MAC_MASK != self.local.get() || self.last_xid != Some(xid) {
            return Ok(());
        }
        let is_frag_ack = header & fragment::EXPLICIT_FRAG_BIT != 0
            && body
                .first()
                .is_some_and(|&c| c >> fragment::KIND_SHIFT == fragment::KIND_ACK);
        if self.forward.as_ref().is_some_and(|f| {
            !matches!(
                f.phase,
                ForwardPhase::Waiting | ForwardPhase::AwaitingFinalAck
            )
        }) && !is_frag_ack
        {
            return Ok(());
        }
        let destination = self.forward.as_ref().and_then(|f| f.slot);
        let service = self.forward.as_ref().map(|f| f.service);
        // A lost ACK may be a final confirmation or a capacity NACK at
        // any fragment. The core retains the exact control byte for both.
        if service.is_none()
            && !(header & fragment::EXPLICIT_FRAG_BIT != 0
                && body.first().is_some_and(|&c| {
                    self.down.engine().last_rx_receipt() == Some((self.local.get() | xid, c))
                }))
        {
            return Ok(());
        }
        if header & fragment::EXPLICIT_FRAG_BIT != 0 {
            if let (Some(expected), [0, actual, ..]) = (service, body)
                && (*actual == service::ERROR_RESPONSE || *actual != expected | service::REPLY_BIT)
            {
                return Ok(());
            }
            return self.server_fragmented_frame(frame, xid, service);
        }
        let Some(service) = service else {
            return Ok(());
        };
        if !reply_matches_service(body, service) {
            return Ok(());
        }
        // Clear any prior fragmented last-fragment receipt once an unfragmented
        // response arrives on the same Group 2 port (Vol. 3 §2-9.3).
        self.down.engine_mut().accept_unfragmented()?;
        self.deliver_server_payload(destination, body);
        Ok(())
    }
}

fn reply_matches_service(payload: &[u8], service: u8) -> bool {
    match payload {
        [service::ERROR_RESPONSE, general, _] => *general != 0,
        [service::ERROR_RESPONSE, ..] | [] => false,
        [reply, ..] => *reply == service | service::REPLY_BIT,
    }
}

impl<const T: usize, const B: usize> Node for Group2Proxy<T, B> {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if self.is_retired() {
            return Ok(());
        }
        let id = frame.id();
        if let Some(source) = can_id::parse_ucmm_request(id) {
            self.management(source, frame.data())?;
        } else if id == can_id::ucmm_response_id(self.server) {
            // Runtime duplicate-proxy / active-UCMM collision on `0x740 | server` (Vol. 3 §3-15.4).
            self.retire_for_recovery();
            self.flags |= FLAG_DUPLICATE_PROXY;
            return Ok(());
        } else if id == Group2Message::ExplicitResponse.can_id(self.server) {
            self.server_frame(frame)?;
        } else if let Some(slot) = self.tools.iter().position(|s| {
            s.as_ref()
                .is_some_and(|t| can_id::group3_id(t.source, t.mac) == Some(id))
        }) {
            self.tool_frame(slot, frame)?;
        }
        self.schedule();
        Ok(())
    }

    fn on_time(&mut self, now: u64) {
        if self.is_retired() {
            return;
        }
        self.clock = self.clock.max(now);
        if self.is_local_active() {
            self.down.on_time(self.clock);
        } else if self.down.engine_mut().on_time_checked(self.clock) == FragmentTimerEvent::Aborted
            && let Some(f) = self.forward.take()
        {
            if let Some(t) = f.slot.and_then(|s| self.tools.get_mut(s)?.as_mut()) {
                t.error(self.server, general_status::CONNECTION_FAILURE);
            }
            self.flags |= FLAG_UNCERTAIN;
        }
        for slot in 0..T {
            let mut expired = false;
            if let Some(tool) = self.tools.get_mut(slot).and_then(Option::as_mut) {
                tool.port.on_time(self.clock);
                if tool.has_expires && tool.expires <= self.clock {
                    tool.retiring = true;
                    tool.has_expires = false;
                    expired = true;
                }
            }
            if expired && self.sending != Some(Sender::Tool(slot)) {
                self.remove(slot);
            }
        }
        if let Some(f) = self
            .forward
            .take_if(|f| f.phase == ForwardPhase::Waiting && f.deadline <= self.clock)
        {
            if let Some(t) = f.slot.and_then(|s| self.tools.get_mut(s)?.as_mut()) {
                t.error(self.server, general_status::CONNECTION_FAILURE);
            }
            self.flags |= FLAG_UNCERTAIN;
            // An already submitted downstream frame must keep its generation
            // until the driver's completion; all subsequent requests fail.
            if self.sending != Some(Sender::Server) {
                self.down.engine_mut().reset();
            }
        }
        self.schedule();
    }

    fn next_deadline(&self) -> Option<u64> {
        if self.is_retired() {
            return None;
        }
        let mut earliest = if self.is_local_active() {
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
                .and_then(|f| (f.phase == ForwardPhase::Waiting).then_some(f.deadline)),
        );
        for tool in self.tools.iter().flatten() {
            consider(tool.has_expires.then_some(tool.expires));
            consider(tool.port.next_deadline());
        }
        earliest
    }

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        if self.is_retired() {
            return None;
        }
        let sender = self.sending?;
        let frame = self.pending_frame_for(sender)?;
        Some(PendingTx {
            token: self.tx_token,
            frame,
        })
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        if self.is_retired() {
            return TxCompletion::Stale;
        }
        let Some(sender) = self.sending else {
            return TxCompletion::Stale;
        };
        if token != self.tx_token {
            return TxCompletion::Stale;
        }
        if outcome != TxOutcome::Sent {
            if sender == Sender::Server && self.is_local_active() {
                self.down.tx_result(outcome);
            }
            return TxCompletion::Applied;
        }
        self.sending = None;
        match sender {
            Sender::Management => {
                self.management = None;
            }
            Sender::Server => {
                if self.is_local_active() {
                    self.down.tx_result(TxOutcome::Sent);
                } else {
                    let sent_final_fragment = self.down.engine().pending().is_some_and(|frame| {
                        matches!(
                            frame.data(),
                            [header, ctrl, ..]
                                if header & fragment::EXPLICIT_FRAG_BIT != 0
                                    && ctrl >> fragment::KIND_SHIFT == fragment::KIND_LAST
                        )
                    });
                    self.down
                        .engine_mut()
                        .tx_result(TxOutcome::Sent, self.clock);
                    if self.is_downstream_uncertain() {
                        self.down.engine_mut().reset();
                    }
                    if let Some(f) = self.forward.take_if(|f| f.phase == ForwardPhase::FinalAck) {
                        if let Some(tool) = f.slot.and_then(|i| self.tools.get_mut(i)?.as_mut()) {
                            tool.reply(self.server, self.down.engine().input_data());
                        }
                    } else if self.down.engine().pending().is_none()
                        && let Some(f) = &mut self.forward
                    {
                        if self.down.engine().next_deadline().is_none() {
                            f.deadline = self.clock.saturating_add(FORWARD_TIMEOUT_MS);
                            f.phase = ForwardPhase::Waiting;
                        } else if sent_final_fragment {
                            f.phase = ForwardPhase::AwaitingFinalAck;
                        }
                    }
                }
            }
            Sender::Tool(i) => {
                let mut should_remove = false;
                if let Some(tool) = self.tools.get_mut(i).and_then(Option::as_mut) {
                    tool.port.tx_result(TxOutcome::Sent, self.clock);
                    if !tool.retiring && tool.request_source == RequestSource::AwaitingFinalAck {
                        tool.request_source = RequestSource::Fragmented;
                        tool.dispatch(self.server, self.format, self.clock);
                    }
                    should_remove = tool.retiring && tool.port.pending().is_none();
                }
                if should_remove {
                    self.remove(i);
                }
            }
        }
        self.schedule();
        TxCompletion::Applied
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(node: &mut impl Node) -> CanFrame {
        let pending = node.pending_tx().unwrap();
        let frame = *pending.frame;
        let token = pending.token;
        assert_eq!(
            node.complete_tx(token, TxOutcome::Sent),
            TxCompletion::Applied
        );
        frame
    }

    #[test]
    fn proxy_forwards_fragmented_request_without_request_copy_buffer_and_enforces_cooldown() {
        let local = MacId::new(1).unwrap();
        let server = MacId::new(2).unwrap();
        let mut proxy =
            Group2Proxy::<2, 32>::new(local, server, MessageBodyFormat::EightEight).unwrap();

        // Open tool session.
        proxy
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        let open_rsp = send(&mut proxy);
        assert_eq!(
            open_rsp,
            CanFrame::from_raw(0x602 | (5 << 6), &[10, 0xcb, 0, 4, 1, 0]).unwrap()
        );

        // Tool reads local proxy Connection Object Instance 1 Attribute 7 (size = 32).
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[2, 0x0e, 5, 1, 7]).unwrap())
            .unwrap();
        let conn_rsp = send(&mut proxy);
        assert_eq!(
            conn_rsp,
            CanFrame::from_raw(0x602 | (4 << 6), &[10, 0x8e, 32, 0]).unwrap()
        );

        // Tool sends a fragmented request (10 bytes) -> proxy forwards to Group 2 Port 4 (0x414).
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[0x82, 0x00, 0x10, 4, 7, 3, 1, 2]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[0x0a | 0x80, 0xc0, 0]);
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[0x82, 0x81, 3, 4, 5, 6]).unwrap())
            .unwrap();
        let mut saw_tool_ack = false;
        let mut down_f0 = None;
        for _ in 0..2 {
            let f = send(&mut proxy);
            if f.id().raw() == 0x702 {
                saw_tool_ack = true;
            } else if f.id().raw() == 0x414 {
                down_f0 = Some(f);
            }
        }
        assert!(saw_tool_ack, "expected final fragment ACK to tool");
        assert_eq!(down_f0.unwrap().data(), &[0x81, 0x00, 0x10, 4, 7, 3, 1, 2]);
        proxy
            .on_frame(&CanFrame::from_raw(0x413, &[0x81, 0xc0, 0]).unwrap())
            .unwrap();
        let down_f1 = send(&mut proxy);
        assert_eq!(down_f1.data(), &[0x81, 0x81, 3, 4, 5, 6]);
        proxy
            .on_frame(&CanFrame::from_raw(0x413, &[0x81, 0xc1, 0]).unwrap())
            .unwrap();
        proxy
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0x90]).unwrap())
            .unwrap();
        assert_eq!(
            send(&mut proxy),
            CanFrame::from_raw(0x702, &[10, 0x90]).unwrap()
        );

        // Close tool -> cooldown blocks immediate reopen.
        proxy
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4c, 1, 0]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[10, 0xcc]);
        proxy
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[10, 0x94, 2, 3]);
        proxy.on_time(10_000);
        proxy
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data()[1], 0xcb);
    }

    #[test]
    fn insert_initializes_monotonic_clock_so_immediate_tool_open_survives_next_tick() {
        // Regression for stale clock on proxy construction (Vol. 3 Ed. 1.16 §3-15.2).
        let local = MacId::new(1).unwrap();
        let server = MacId::new(2).unwrap();
        let mut slot = None;
        Group2Proxy::<2, 16>::insert(
            &mut slot,
            local,
            server,
            MessageBodyFormat::EightEight,
            50_000,
        )
        .unwrap();
        let proxy = slot.as_mut().unwrap();

        // Tool opens before any `on_time` tick arrives on the proxy.
        proxy
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        assert_eq!(send(proxy).data()[1], 0xcb);
        assert_eq!(proxy.next_deadline(), Some(60_000));

        // Next tick at 50_001 must NOT expire the newly opened tool.
        proxy.on_time(50_001);
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[2, 0x0e, 5, 1, 9]).unwrap())
            .unwrap();
        let rsp = send(proxy);
        assert_eq!(rsp.data(), &[10, 0x8e, 0xc4, 0x09]);
    }

    #[test]
    fn oversized_downstream_fragmented_reply_returns_reply_data_too_large_without_uncertain() {
        // Vol. 3 Ed. 1.16 §2-9.3: overflow NACK terminates oversized fragmented reply cleanly.
        let local = MacId::new(1).unwrap();
        let server = MacId::new(2).unwrap();
        let mut proxy =
            Group2Proxy::<1, 8>::new(local, server, MessageBodyFormat::EightEight).unwrap();

        proxy
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        send(&mut proxy);

        // Tool sends Get_Attribute_Single -> forwarded downstream.
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[2, 0x0e, 1, 1, 7]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).id().raw(), 0x414);

        // Server starts sending a 12-byte fragmented reply (> 8-byte proxy capacity).
        proxy
            .on_frame(&CanFrame::from_raw(0x413, &[0x81, 0x00, 0x8e, 1, 2, 3, 4, 5]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[0x81, 0xc0, 0x00]);
        let overflow = CanFrame::from_raw(0x413, &[0x81, 0x41, 6, 7, 8, 9, 10, 11]).unwrap();
        proxy.on_frame(&overflow).unwrap();

        // Proxy must send overflow NACK downstream and immediate ReplyDataTooLarge (0x11) to tool,
        // without marking the downstream connection uncertain.
        assert!(!proxy.is_downstream_uncertain());
        let mut saw_nack = false;
        let mut saw_tool_error = false;
        for _ in 0..2 {
            let f = send(&mut proxy);
            if f.id().raw() == 0x414 {
                assert_eq!(f.data(), &[0x81, 0xc1, 0x01]);
                saw_nack = true;
            } else if f.id().raw() == 0x702 {
                assert_eq!(f.data(), &[10, 0x94, 0x11, 0xff]);
                saw_tool_error = true;
            }
        }
        assert!(saw_nack, "expected overflow NACK downstream");
        assert!(saw_tool_error, "expected ReplyDataTooLarge to tool");
        assert!(!proxy.is_downstream_busy());
        assert!(!proxy.is_downstream_uncertain());
        proxy.on_frame(&overflow).unwrap();
        assert_eq!(send(&mut proxy).data(), &[0x81, 0xc1, 1]);
        assert!(proxy.pending_tx().is_none());

        // Subsequent tool request must still succeed over the same healthy downstream port.
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[2, 0x0e, 1, 1, 1]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).id().raw(), 0x414);
        proxy
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0x8e, 0x34, 0x12]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[10, 0x8e, 0x34, 0x12]);
    }

    #[test]
    fn unfragmented_server_reply_clears_stale_fragment_receipt() {
        // Vol. 3 Ed. 1.16 §2-9.3: receiving an unfragmented reply invalidates any prior
        // duplicate-final-fragment receipt on the downstream Group 2 port.
        let local = MacId::new(1).unwrap();
        let server = MacId::new(2).unwrap();
        let mut proxy =
            Group2Proxy::<1, 16>::new(local, server, MessageBodyFormat::EightEight).unwrap();

        proxy
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        send(&mut proxy);

        // Request 1 receives a fragmented reply (leaving last_rx_receipt = Some((1, 0x81))).
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[2, 0x0e, 1, 1, 7]).unwrap())
            .unwrap();
        send(&mut proxy);
        proxy
            .on_frame(&CanFrame::from_raw(0x413, &[0x81, 0x00, 0x8e, 1, 2, 3, 4, 5]).unwrap())
            .unwrap();
        send(&mut proxy);
        let stale_last = CanFrame::from_raw(0x413, &[0x81, 0x81, 6, 7]).unwrap();
        proxy.on_frame(&stale_last).unwrap();
        // Drain downstream final ACK + tool's two fragmented response frames.
        send(&mut proxy);
        send(&mut proxy);
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[0x82, 0xc0, 0]).unwrap())
            .unwrap();
        send(&mut proxy);
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[0x82, 0xc1, 0]).unwrap())
            .unwrap();

        // Request 2 receives an UNFRAGMENTED reply with the same XID (0).
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[2, 0x0e, 1, 1, 1]).unwrap())
            .unwrap();
        send(&mut proxy);
        proxy
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0x8e, 0x34, 0x12]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[10, 0x8e, 0x34, 0x12]);

        // Replaying stale_last now must be ignored (no spurious re-ACK downstream).
        proxy.on_frame(&stale_last).unwrap();
        assert!(
            proxy.pending_tx().is_none(),
            "stale fragment receipt must be cleared after unfragmented reply"
        );
    }

    #[test]
    fn proxy_fairness_prevents_management_server_and_tool_starvation() {
        let local = MacId::new(1).unwrap();
        let server = MacId::new(2).unwrap();
        let mut proxy =
            Group2Proxy::<2, 32>::new(local, server, MessageBodyFormat::EightEight).unwrap();

        // Open two tools: Tool 0 (MAC 10) and Tool 1 (MAC 11).
        proxy
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data()[1], 0xcb);
        proxy
            .on_frame(&CanFrame::from_raw(0x78b, &[2, 0x4b, 0, 0x31]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data()[1], 0xcb);

        // Queue fragmented requests on both tools simultaneously: both queue ACKs while Server forwards Tool 0.
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[0x82, 0x00, 0x10, 4, 7, 3, 1, 2]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[0x0a | 0x80, 0xc0, 0]);
        proxy
            .on_frame(&CanFrame::from_raw(0x64b, &[0x82, 0x00, 0x10, 4, 8, 3, 1, 2]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[0x0b | 0x80, 0xc0, 0]);

        // Tool 0 completes its request (queues Tool 0 ACK + Server forward), and Tool 1 completes too.
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[0x82, 0x81, 3, 4, 5, 6]).unwrap())
            .unwrap();
        proxy
            .on_frame(&CanFrame::from_raw(0x64b, &[0x82, 0x81, 3, 4, 5, 6]).unwrap())
            .unwrap();

        // Seed Management (node 12) and keep refilling it whenever Management drains.
        proxy
            .on_frame(&CanFrame::from_raw(0x78c, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        let mut saw_server = false;
        let mut saw_tool0 = false;
        let mut saw_tool1 = false;
        for _ in 0..8 {
            if proxy.pending_tx().is_none() {
                break;
            }
            let f = send(&mut proxy);
            if f.id().raw() == 0x742 {
                // Immediately re-queue another management reply to simulate sustained management load.
                proxy
                    .on_frame(&CanFrame::from_raw(0x78c, &[2, 0x4b, 0, 0x30]).unwrap())
                    .unwrap();
            } else if f.id().raw() == 0x414 {
                saw_server = true;
            } else if f.id().raw() == 0x702 && (f.data()[0] & 0x3f) == 10 {
                saw_tool0 = true;
            } else if f.id().raw() == 0x702 && (f.data()[0] & 0x3f) == 11 {
                saw_tool1 = true;
            }
            if saw_server && saw_tool0 && saw_tool1 {
                break;
            }
        }
        assert!(
            saw_server && saw_tool0 && saw_tool1,
            "neither Management nor Server nor Tool0 may starve Tool1: server={saw_server}, t0={saw_tool0}, t1={saw_tool1}"
        );
    }

    #[test]
    fn ucmm_close_cancels_unsent_forward_and_duplicate_proxy_on_0x740_retires_proxy() {
        let local = MacId::new(1).unwrap();
        let server = MacId::new(2).unwrap();
        let mut proxy =
            Group2Proxy::<2, 32>::new(local, server, MessageBodyFormat::EightEight).unwrap();

        // Open Tool 0 (MAC 10) and Tool 1 (MAC 11).
        proxy
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data()[1], 0xcb);
        proxy
            .on_frame(&CanFrame::from_raw(0x78b, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data()[1], 0xcb);

        // Pin sending = Some(Sender::Tool(1)) with a Connection Read on Tool 1.
        proxy
            .on_frame(&CanFrame::from_raw(0x60b, &[2, 0x0e, 5, 1, 7]).unwrap())
            .unwrap();
        assert_eq!(proxy.pending_tx().unwrap().frame.id().raw(), 0x702);

        // Now Tool 0 queues a downstream request while Sender::Tool(1) owns TX,
        // so Tool 0's forward is queued in self.forward without starting TX yet.
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[2, 0x0e, 1, 1, 1]).unwrap())
            .unwrap();
        assert!(proxy.is_downstream_busy());

        // Tool 0 closes via 0x4C [1, 0] -> unsent forward must be cancelled immediately.
        proxy
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4c, 1, 0]).unwrap())
            .unwrap();
        assert!(!proxy.is_downstream_busy());
        assert_eq!(send(&mut proxy).data(), &[11, 0x8e, 32, 0]); // Tool 1 reply finishes
        assert_eq!(send(&mut proxy).data(), &[10, 0xcc]); // Tool 0 Close reply
        assert!(proxy.pending_tx().is_none()); // Cancelled request is never sent to server!

        // Any external frame on `0x740 | server` (0x742) indicates duplicate proxy / UCMM collision.
        assert!(!proxy.has_duplicate_proxy());
        assert!(!proxy.is_retired());
        proxy
            .on_frame(&CanFrame::from_raw(0x742, &[11, 0xcb, 0, 4, 1, 0]).unwrap())
            .unwrap();
        assert!(proxy.has_duplicate_proxy());
        assert!(proxy.is_retired());
        assert!(proxy.pending_tx().is_none());

        // Subsequent tool requests / opens are silently ignored once retired.
        proxy
            .on_frame(&CanFrame::from_raw(0x60b, &[2, 0x0e, 1, 1, 1]).unwrap())
            .unwrap();
        assert!(proxy.pending_tx().is_none());
    }

    #[test]
    fn server_response_substitutes_for_missing_final_request_fragment_ack() {
        // Vol. 3 Ed. 1.16 §2-10.2: after sending KIND_LAST, the server may reply
        // directly instead of transmitting the final fragment ACK.
        let local = MacId::new(1).unwrap();
        let server = MacId::new(2).unwrap();
        let mut proxy =
            Group2Proxy::<1, 32>::new(local, server, MessageBodyFormat::EightEight).unwrap();
        proxy
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data()[1], 0xcb);

        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[0x82, 0x00, 0x10, 4, 7, 3, 1, 2]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[0x8a, 0xc0, 0]);
        proxy
            .on_frame(&CanFrame::from_raw(0x60a, &[0x82, 0x81, 3, 4, 5, 6]).unwrap())
            .unwrap();
        // Drain tool final ACK and downstream fragment 0.
        let mut down_f0 = None;
        for _ in 0..2 {
            let f = send(&mut proxy);
            if f.id().raw() == 0x414 {
                down_f0 = Some(f);
            }
        }
        assert_eq!(down_f0.unwrap().data(), &[0x81, 0x00, 0x10, 4, 7, 3, 1, 2]);
        proxy
            .on_frame(&CanFrame::from_raw(0x413, &[0x81, 0xc0, 0]).unwrap())
            .unwrap();
        assert_eq!(send(&mut proxy).data(), &[0x81, 0x81, 3, 4, 5, 6]);

        // Server omits final ACK (0xC1) and sends unfragmented response directly.
        proxy
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0x90]).unwrap())
            .unwrap();
        assert_eq!(
            send(&mut proxy),
            CanFrame::from_raw(0x702, &[10, 0x90]).unwrap()
        );
        assert!(!proxy.is_downstream_busy());
        assert!(!proxy.is_downstream_uncertain());
    }
}
