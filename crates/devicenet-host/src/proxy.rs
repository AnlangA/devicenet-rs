//! Group 2 Only controller proxy for a single owned server (Vol. 3 Ed. 1.16 §3-15.2–3).
use crate::{ClientError, ExplicitExchange, ExplicitRoute, MessageBodyFormat};
use core::fmt;
use devicenet_core::{
    CanFrame, ExplicitFragmentEngine as Port, ExplicitGroup, MacId, Node, ReceiveBusy, Request,
    TxOutcome,
    protocol::{
        additional_status, attr::connection as conn_attr, can_id, class_id, connection, fragment,
        general_status, service,
    },
};

const GET: u8 = service::GET_ATTRIBUTE_SINGLE;
const SET: u8 = service::SET_ATTRIBUTE_SINGLE;
const DELETE: u8 = service::DELETE;
const DEFAULT_EPR: u16 = connection::DEFAULT_EPR_MS;
/// Downstream forwarded explicit response timeout (ms).
const FORWARD_TIMEOUT_MS: u64 = 3_000;
const ZERO_MAC: MacId = MacId::new(0).expect("MAC ID 0 is valid");
const GROUP3_MSG_UCMM_SERVER_U8: u8 = {
    assert!(
        can_id::GROUP3_MSG_UCMM_SERVER <= u8::MAX as u16,
        "Group 3 server message ID fits u8"
    );
    can_id::GROUP3_MSG_UCMM_SERVER as u8
};
const GROUP3_MSG_UCMM_MGMT_U8: u8 = {
    assert!(
        can_id::GROUP3_MSG_UCMM_MGMT <= u8::MAX as u16,
        "Group 3 management message ID fits u8"
    );
    can_id::GROUP3_MSG_UCMM_MGMT as u8
};

fn group3(mac: MacId, id: u8) -> u16 {
    can_id::GROUP3_BASE | (u16::from(id) << can_id::GROUP3_MSG_SHIFT) | u16::from(mac.get())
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
        mac: ZERO_MAC,
        source: 0,
        epr: DEFAULT_EPR,
        timeout_action: connection::WTA_AUTO_DELETE,
        len: 0,
        xid: 0,
        has_expires: false,
        retiring: false,
        fragmented: false,
    };

    fn open(slot: &mut Option<Self>, mac: MacId, source: u8, now: u64) {
        *slot = const { Some(Self::EMPTY) };
        if let Some(tool) = slot.as_mut() {
            tool.mac = mac;
            tool.source = source;
            tool.touch(now);
        }
    }

    fn touch(&mut self, now: u64) {
        if self.epr != 0 {
            self.expires =
                now.saturating_add(u64::from(self.epr) * connection::WATCHDOG_MULTIPLIER);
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
        self.port.response_buffer()[..3].copy_from_slice(&[
            service::ERROR_RESPONSE,
            code,
            additional_status::NONE,
        ]);
        let _ = self.port.finish_response(
            3,
            group3(server, GROUP3_MSG_UCMM_SERVER_U8),
            self.mac.get() | self.xid,
        );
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
        let Some((&service, rest)) = buf.split_first() else {
            self.len = 0;
            self.error(server, general_status::NOT_ENOUGH_DATA);
            return;
        };
        let Some((_, _, args)) = format.decode_path(rest) else {
            self.len = 0;
            self.error(server, general_status::NOT_ENOUGH_DATA);
            return;
        };
        let mut data = [0; 2];
        let size: Result<usize, u8> = match (service, args) {
            (DELETE, []) => {
                self.retiring = true;
                Ok(0)
            }
            (GET | SET, []) => Err(general_status::NOT_ENOUGH_DATA),
            (GET, [attr]) => match u16::from(*attr) {
                conn_attr::STATE
                | conn_attr::INSTANCE_TYPE
                | conn_attr::TRANSPORT_CLASS_TRIGGER
                | conn_attr::INITIAL_COMM_CHAR
                | conn_attr::WATCHDOG_TIMEOUT_ACTION => {
                    data[0] = match u16::from(*attr) {
                        conn_attr::STATE => connection::State::Established as u8,
                        conn_attr::INSTANCE_TYPE => connection::TYPE_EXPLICIT,
                        conn_attr::TRANSPORT_CLASS_TRIGGER => connection::TRANSPORT_EXPLICIT_SERVER,
                        conn_attr::INITIAL_COMM_CHAR => connection::INIT_COMM_GROUP3,
                        _ => self.timeout_action,
                    };
                    Ok(1)
                }
                conn_attr::PRODUCED_CONN_ID
                | conn_attr::CONSUMED_CONN_ID
                | conn_attr::PRODUCED_CONN_SIZE
                | conn_attr::CONSUMED_CONN_SIZE
                | conn_attr::EXPECTED_PACKET_RATE
                | conn_attr::PRODUCED_CONN_PATH_LEN
                | conn_attr::CONSUMED_CONN_PATH_LEN => {
                    let val = match u16::from(*attr) {
                        conn_attr::PRODUCED_CONN_ID => group3(server, GROUP3_MSG_UCMM_SERVER_U8),
                        conn_attr::CONSUMED_CONN_ID => group3(self.mac, self.source),
                        conn_attr::PRODUCED_CONN_SIZE | conn_attr::CONSUMED_CONN_SIZE => {
                            u16::try_from(B).unwrap_or(u16::MAX)
                        }
                        conn_attr::EXPECTED_PACKET_RATE => self.epr,
                        _ => 0,
                    };
                    data = val.to_le_bytes();
                    Ok(2)
                }
                conn_attr::PRODUCED_CONN_PATH | conn_attr::CONSUMED_CONN_PATH => Ok(0),
                _ => Err(general_status::ATTRIBUTE_NOT_SUPPORTED),
            },
            (DELETE | GET, _) => Err(general_status::TOO_MUCH_DATA),
            (SET, [attr, lo, hi]) if u16::from(*attr) == conn_attr::EXPECTED_PACKET_RATE => {
                data = [*lo, *hi];
                self.epr = u16::from_le_bytes(data);
                Ok(2)
            }
            (SET, [attr, tail @ ..]) if u16::from(*attr) == conn_attr::EXPECTED_PACKET_RATE => {
                Err(if tail.len() < 2 {
                    general_status::NOT_ENOUGH_DATA
                } else {
                    general_status::TOO_MUCH_DATA
                })
            }
            (SET, [attr, value])
                if u16::from(*attr) == conn_attr::WATCHDOG_TIMEOUT_ACTION
                    && (*value == connection::WTA_AUTO_DELETE
                        || *value == connection::WTA_DEFERRED_DELETE) =>
            {
                self.timeout_action = *value;
                Ok(0)
            }
            (SET, [attr, _]) if u16::from(*attr) == conn_attr::WATCHDOG_TIMEOUT_ACTION => {
                Err(general_status::INVALID_ATTRIBUTE_VALUE)
            }
            (SET, [attr, tail @ ..]) if u16::from(*attr) == conn_attr::WATCHDOG_TIMEOUT_ACTION => {
                Err(if tail.is_empty() {
                    general_status::NOT_ENOUGH_DATA
                } else {
                    general_status::TOO_MUCH_DATA
                })
            }
            (SET, [attr, ..])
                if matches!(
                    u16::from(*attr),
                    conn_attr::STATE..=conn_attr::CONSUMED_CONN_SIZE
                        | conn_attr::PRODUCED_CONN_PATH_LEN..=conn_attr::CONSUMED_CONN_PATH
                ) =>
            {
                Err(general_status::ATTRIBUTE_NOT_SETTABLE)
            }
            (SET, _) => Err(general_status::ATTRIBUTE_NOT_SUPPORTED),
            _ => Err(general_status::SERVICE_NOT_SUPPORTED),
        };
        self.len = 0;
        match size {
            Ok(n) => {
                let out = self.port.response_buffer();
                out[0] = service | service::REPLY_BIT;
                out[1..=n].copy_from_slice(&data[..n]);
                let _ = self.port.finish_response(
                    1 + n,
                    group3(server, GROUP3_MSG_UCMM_SERVER_U8),
                    self.mac.get() | self.xid,
                );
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
    local_active: bool,
    uncertain: bool,
    sending: Option<Sender>,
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
            .field("local_active", &self.local_active)
            .field("uncertain", &self.uncertain)
            .field("sending", &self.sending)
            .field("active_tools", &active_tools)
            .finish_non_exhaustive()
    }
}

impl<const T: usize, const B: usize> Group2Proxy<T, B> {
    const EMPTY: Self = {
        assert!(
            B >= 7 && B <= u16::MAX as usize,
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
            local_active: false,
            uncertain: false,
            sending: None,
            cursor: 0,
        }
    };

    /// Create a proxy for an owned Group 2 Only `server` using negotiated `format`.
    ///
    /// Enforces `7 <= BYTES <= u16::MAX` at compile time.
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
        if let Some(proxy) = slot.as_mut() {
            proxy.local = local;
            proxy.server = server;
            proxy.format = format;
        }
        Ok(())
    }

    /// Return `true` while a forwarded tool transaction occupies the downstream Group 2 port.
    #[must_use]
    pub fn downstream_busy(&self) -> bool {
        self.forward.is_some() || self.down.engine().pending().is_some()
    }

    /// Return `true` if a failed downstream transaction left the server port uncertain.
    ///
    /// When `true`, the owner must re-establish its connection before constructing a fresh
    /// proxy so stale replies cannot be delivered to a different configuration tool.
    #[must_use]
    pub fn downstream_uncertain(&self) -> bool {
        self.uncertain
    }

    /// Reserve the downstream Group 2 explicit port for a local controller transaction.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if a downstream forwarded transaction is
    /// still active, or [`ClientError::NotConnected`] if the downstream link is
    /// uncertain and must be re-established.
    pub fn begin_local_transaction(&mut self) -> Result<(), ClientError> {
        if self.downstream_busy() || self.down.busy() {
            return Err(ClientError::Busy);
        }
        if self.uncertain {
            return Err(ClientError::NotConnected);
        }
        if !self.down.has_result() {
            self.down.reset();
            self.last_xid = None;
        }
        self.local_active = true;
        self.schedule();
        Ok(())
    }

    /// Release the downstream Group 2 explicit port back to proxied configuration tools.
    pub fn end_local_transaction(&mut self) {
        self.local_active = false;
        self.schedule();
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
        self.begin_local_transaction()?;
        if let Err(err) = self.down.start(route, req) {
            self.end_local_transaction();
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
        can_id::GROUP2_BASE | (u16::from(self.server.get()) << can_id::MAC_SHIFT) | port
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
            let until = self
                .clock
                .saturating_add(u64::from(t.epr) * connection::WATCHDOG_MULTIPLIER);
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
        let mut out = [0; 8];
        out[0] = source.get() | (header & fragment::EXPLICIT_XID_BIT);
        out[1] = service | service::REPLY_BIT;
        let slot = self
            .tools
            .iter()
            .position(|t| t.as_ref().is_some_and(|t| t.mac == source));
        let result = match (service, args, slot) {
            (service::UCMM_OPEN, [_, ids], slot) => {
                let group = ids >> can_id::UCMM_GROUP_SHIFT;
                let source_id = ids & can_id::GROUP3_SOURCE_MASK;
                if group != ExplicitGroup::Three as u8 {
                    Err((
                        if group <= 1 {
                            general_status::RESOURCE_UNAVAILABLE
                        } else {
                            general_status::INVALID_PARAMETER
                        },
                        additional_status::INVALID_BODY_FORMAT,
                    ))
                } else if source_id > ExplicitGroup::Three.max_id() {
                    Err((
                        general_status::INVALID_PARAMETER,
                        additional_status::INVALID_PORT,
                    ))
                } else if let Some(slot) = slot {
                    Err((
                        general_status::RESOURCE_UNAVAILABLE,
                        if self.tools[slot]
                            .as_ref()
                            .is_some_and(|t| t.source == source_id)
                        {
                            additional_status::COOLDOWN
                        } else {
                            additional_status::ALREADY_ALLOCATED
                        },
                    ))
                } else if self.in_cooldown(source) {
                    Err((
                        general_status::RESOURCE_UNAVAILABLE,
                        additional_status::NO_MORE_IDENTIFIERS,
                    ))
                } else if let Some(s) = self.tools.iter_mut().find(|s| s.is_none()) {
                    Tool::open(s, source, source_id, self.clock);
                    out[2..6].copy_from_slice(&[
                        self.format.as_u8(),
                        GROUP3_MSG_UCMM_SERVER_U8,
                        1,
                        0,
                    ]);
                    Ok(6)
                } else {
                    Err((
                        general_status::RESOURCE_UNAVAILABLE,
                        additional_status::ALREADY_ALLOCATED,
                    ))
                }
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
        self.management =
            CanFrame::new(group3(self.server, GROUP3_MSG_UCMM_MGMT_U8), &out[..n]).ok();
        Ok(())
    }

    fn tool_frame(&mut self, slot: usize, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let Some((&header, body)) = frame.data().split_first() else {
            return Ok(());
        };
        if header & can_id::MAC_MASK != self.server.get() {
            return Ok(());
        }
        let Some(tool) = self.tools[slot].as_mut() else {
            return Ok(());
        };
        if tool.retiring {
            return Ok(());
        }
        let xid = header & fragment::EXPLICIT_XID_BIT;
        let active = self.forward.as_ref().is_some_and(|f| f.slot == Some(slot)) || tool.len != 0;
        let fragment = header & fragment::EXPLICIT_FRAG_BIT != 0;
        if fragment {
            let Some(&ctrl) = body.first() else {
                return Ok(());
            };
            // An ACK or a retransmitted last fragment can belong to the current
            // operation. A new request cannot displace a queued/in-flight one.
            if active
                && ctrl >> fragment::KIND_SHIFT != fragment::KIND_ACK
                && !(ctrl >> fragment::KIND_SHIFT == fragment::KIND_LAST
                    && xid == tool.xid
                    && tool.fragmented
                    && tool.port.last_rx_receipt() == Some((tool.mac.get() | xid, ctrl)))
            {
                return Ok(());
            }
            let received = tool.port.receive_fragment(
                frame.data(),
                group3(self.server, GROUP3_MSG_UCMM_SERVER_U8),
                tool.mac.get() | xid,
            )?;
            let empty_complete = received.as_ref().is_some_and(|m| m.is_empty());
            if let Some(message) = received
                && !active
            {
                tool.len = u16::try_from(message.len()).unwrap_or(u16::MAX);
                tool.xid = xid;
                tool.fragmented = true;
            }
            if tool.port.take_received_activity() {
                tool.touch(self.clock);
            }
            if empty_complete && !active {
                tool.error(self.server, general_status::NOT_ENOUGH_DATA);
            }
        } else {
            if active || body.is_empty() || body[0] & service::REPLY_BIT != 0 {
                return Ok(());
            }
            tool.port.accept_unfragmented()?;
            tool.port.response_buffer()[..body.len()].copy_from_slice(body);
            tool.len = u16::try_from(body.len()).unwrap_or(u16::MAX);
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
                Some((class_id::CONNECTION, connection::INSTANCE_EXPLICIT)) => {
                    tool.connection(self.server, self.format, self.clock)
                }
                None => {
                    tool.len = 0;
                    tool.error(self.server, general_status::NOT_ENOUGH_DATA);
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
            let down_id = self.down_id(can_id::GROUP2_MSG_EXPLICIT_REQ);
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
                    tool.error(self.server, general_status::RESOURCE_UNAVAILABLE);
                    continue;
                }
                let xid = tool.xid;
                let request = tool.request_slice(len);
                let service = request[0];
                if service & service::REPLY_BIT != 0 {
                    tool.error(self.server, general_status::SERVICE_NOT_SUPPORTED);
                    continue;
                }
                let local_hdr = local_mac | xid;
                let down = self.down.engine_mut();
                down.reset();
                down.response_buffer()[..len].copy_from_slice(request);
                // The forwarding rule rewrites MAC IDs and CAN identifiers,
                // preserving the transaction bit on both links (§3-15.3).
                let _ = down.finish_response(len, down_id, local_hdr);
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
        let xid = header & fragment::EXPLICIT_XID_BIT;
        if header & can_id::MAC_MASK != self.local.get() || self.last_xid != Some(xid) {
            return Ok(());
        }
        let is_frag_ack = header & fragment::EXPLICIT_FRAG_BIT != 0
            && body
                .first()
                .is_some_and(|&c| c >> fragment::KIND_SHIFT == fragment::KIND_ACK);
        if self.forward.as_ref().is_some_and(|f| !f.has_deadline) && !is_frag_ack {
            return Ok(());
        }
        let down_id = self.down_id(can_id::GROUP2_MSG_EXPLICIT_REQ);
        let destination = self.forward.as_ref().and_then(|f| f.slot);
        let service = self.forward.as_ref().map(|f| f.service);
        // After delivering a response, re-ACK only a repeated final
        // fragment if the previous sender missed its confirmation.
        if service.is_none()
            && !(header & fragment::EXPLICIT_FRAG_BIT != 0
                && body.first().is_some_and(|&c| {
                    c >> fragment::KIND_SHIFT == fragment::KIND_LAST
                        && self.down.engine().last_rx_receipt() == Some((self.local.get() | xid, c))
                }))
        {
            return Ok(());
        }
        let payload = if header & fragment::EXPLICIT_FRAG_BIT != 0 {
            let local_hdr = self.local.get() | xid;
            let down = self.down.engine_mut();
            let response = down.receive_fragment(frame.data(), down_id, local_hdr)?;
            if let Some(m) = response {
                m
            } else {
                let activity = down.take_received_activity();
                let complete_tx = down.pending().is_none() && down.next_deadline().is_none();
                if activity
                    && is_frag_ack
                    && body.get(1) != Some(&fragment::ACK_OK)
                    && let Some(f) = self.forward.take()
                {
                    let code = if body.get(1) == Some(&fragment::ACK_TOO_MUCH_DATA) {
                        general_status::TOO_MUCH_DATA
                    } else {
                        general_status::CONNECTION_FAILURE
                    };
                    if let Some(t) = f.slot.and_then(|s| self.tools[s].as_mut()) {
                        t.error(self.server, code);
                    }
                    return Ok(());
                }
                if activity
                    && complete_tx
                    && let Some(f) = &mut self.forward
                {
                    f.deadline = self.clock.saturating_add(FORWARD_TIMEOUT_MS);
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
        if !matches!(payload, [s, _, _] if *s == service::ERROR_RESPONSE)
            && payload.first() != Some(&(service | service::REPLY_BIT))
        {
            return Ok(());
        }
        if let Some(slot) = destination
            && let Some(tool) = &mut self.tools[slot]
        {
            tool.port.response_buffer()[..payload.len()].copy_from_slice(payload);
            let _ = tool.port.finish_response(
                payload.len(),
                group3(self.server, GROUP3_MSG_UCMM_SERVER_U8),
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
        if id >> can_id::GROUP3_MSG_SHIFT == can_id::UCMM_REQUEST_PREFIX {
            if let Some(source) = u8::try_from(id & u16::from(can_id::MAC_MASK))
                .ok()
                .and_then(MacId::new)
            {
                self.management(source, frame.data())?;
            }
        } else if id == self.down_id(can_id::GROUP2_MSG_EXPLICIT_RSP) {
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
            let ack_due = self
                .down
                .engine()
                .next_deadline()
                .is_some_and(|d| self.clock >= d);
            self.down.engine_mut().on_time(self.clock);
            if ack_due
                && self.down.engine().pending().is_none()
                && self.down.engine().next_deadline().is_none()
                && let Some(f) = self.forward.take()
            {
                if let Some(t) = f.slot.and_then(|s| self.tools[s].as_mut()) {
                    t.error(self.server, general_status::CONNECTION_FAILURE);
                }
                self.uncertain = true;
            }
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
        if let Some(f) = self
            .forward
            .take_if(|f| f.has_deadline && f.deadline <= self.clock)
        {
            if let Some(t) = f.slot.and_then(|s| self.tools[s].as_mut()) {
                t.error(self.server, general_status::CONNECTION_FAILURE);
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

    fn tx_result(&mut self, outcome: TxOutcome) {
        if outcome != TxOutcome::Sent {
            return;
        }
        match self.sending.take() {
            Some(Sender::Management) => {
                self.management = None;
            }
            Some(Sender::Server) => {
                if self.local_active {
                    self.down.tx_result(TxOutcome::Sent);
                } else {
                    self.down
                        .engine_mut()
                        .tx_result(TxOutcome::Sent, self.clock);
                    if self.uncertain {
                        self.down.engine_mut().reset();
                    }
                    if self.down.engine().pending().is_none()
                        && self.down.engine().next_deadline().is_none()
                        && let Some(f) = &mut self.forward
                    {
                        f.deadline = self.clock.saturating_add(FORWARD_TIMEOUT_MS);
                        f.has_deadline = true;
                    }
                }
            }
            Some(Sender::Tool(i)) => {
                if let Some(tool) = &mut self.tools[i] {
                    tool.port.tx_result(TxOutcome::Sent, self.clock);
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
        node.tx_result(TxOutcome::Sent);
        f
    }

    #[test]
    fn proxy_forwards_fragmented_request_without_request_copy_buffer_and_enforces_cooldown() {
        let local = MacId::new(1).unwrap();
        let server = MacId::new(2).unwrap();
        let mut proxy =
            Group2Proxy::<2, 32>::new(local, server, MessageBodyFormat::EightEight).unwrap();

        // Open tool session.
        proxy
            .on_frame(&CanFrame::new(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        let open_rsp = send(&mut proxy);
        assert_eq!(
            open_rsp,
            CanFrame::new(0x602 | (5 << 6), &[10, 0xcb, 0, 4, 1, 0]).unwrap()
        );

        // Tool reads local proxy Connection Object Instance 1 Attribute 7 (size = 32).
        proxy
            .on_frame(&CanFrame::new(0x60a, &[2, 0x0e, 5, 1, 7]).unwrap())
            .unwrap();
        let conn_rsp = send(&mut proxy);
        assert_eq!(
            conn_rsp,
            CanFrame::new(0x602 | (4 << 6), &[10, 0x8e, 32, 0]).unwrap()
        );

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
