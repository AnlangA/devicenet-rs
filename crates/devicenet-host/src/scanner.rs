//! Statically provisioned multi-node DeviceNet scanner for an admitted CAN link.
//!
//! [`Scanner`] orchestrates optional built-in duplicate-MAC admission, automatic UCMM vs.
//! Group 2 Only peer discovery, predefined I/O scheduling, [`crate::local::LocalServer`],
//! and [`Group2Proxy`] forwarding for configuration tools.
use crate::admission::{close_request, is_competing_open, open_request, parse_open_instance};
use crate::io::{IoChannelConfig, IoError, IoKind, IoScanner, IoStatus};
use crate::transaction::{Transaction, decode_format, encode_request_frame, matches_explicit};
use crate::{
    ClientError, ExplicitExchange, ExplicitRoute, Group2Proxy, Group2State, LinkState,
    MessageBodyFormat, UCMM_RESPONSE, UcmmState,
};
use core::fmt;
use devicenet_core::{
    CanFrame, ExplicitGroup, MacId, Node, ObjectPath, ReceiveBusy, Request, TaggedNode, TxOutcome,
    protocol::{
        additional_status, attr, can_id, class_id, connection,
        fragment::{EXPLICIT_FRAG_BIT, EXPLICIT_XID_BIT},
        general_status, identity_status, service,
    },
};

/// Number of Group 3 source IDs reserved for outgoing scanner dynamic sessions (`0..=3`).
const DYNAMIC_GROUP3_SOURCE_COUNT: u8 = 4;
/// Highest Group 3 source ID reserved for outgoing scanner dynamic sessions.
const LAST_DYNAMIC_GROUP3_SOURCE: u8 = DYNAMIC_GROUP3_SOURCE_COUNT - 1;
/// Total source IDs (`4` Group 3 + `8` Group 1) reserved for outgoing dynamic sessions (`0..12`).
const DYNAMIC_SOURCE_ID_COUNT: u8 = 12;
/// Default delay before probing an offline/failed peer again (ms).
const DEFAULT_RETRY_MS: u32 = 1000;
/// Default explicit connection EPR and idle health-check interval (ms).
const DEFAULT_HEARTBEAT_MS: u16 = 1000;
const ZERO_MAC: MacId = MacId::new(0).expect("MAC ID 0 is valid");
const DEVICENET_CLASS_U8: u8 = {
    assert!(
        class_id::DEVICENET <= u8::MAX as u16,
        "DeviceNet class ID fits u8"
    );
    class_id::DEVICENET as u8
};

fn group2_id(remote: MacId, msg: u16) -> u16 {
    can_id::GROUP2_BASE | (u16::from(remote.get()) << can_id::MAC_SHIFT) | msg
}

/// Per-peer timing policy for [`Scanner`].
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct PeerConfig {
    /// Delay before probing a failed node again.
    pub retry_ms: u32,
    /// Explicit connection EPR and interval between health reads when idle.
    pub heartbeat_ms: u16,
}

impl Default for PeerConfig {
    fn default() -> Self {
        Self {
            retry_ms: DEFAULT_RETRY_MS,
            heartbeat_ms: DEFAULT_HEARTBEAT_MS,
        }
    }
}

/// Discovery and connection lifecycle state of a peer managed by [`Scanner`].
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum PeerStatus {
    /// Peer has not yet begun discovery (or link is offline).
    Offline,
    /// Probing the peer with UCMM Open to determine UCMM vs. Group 2 Only support.
    Discovering,
    /// Allocating the peer's predefined master/slave connection set.
    Allocating,
    /// Writing initial Connection Object EPR, inhibit, and multicast attributes.
    Configuring,
    /// Peer is online via Group 2 Only predefined connections and proxy.
    OnlineGroup2,
    /// Peer is online via a dynamic UCMM explicit connection.
    OnlineUcmm,
    /// Peer faulted and is releasing resources or waiting for its retry timer.
    Recovering,
    /// Peer removal was requested; releasing and closing connections before reclaiming its slot.
    Removing,
}

/// Errors returned by [`Scanner`] management, I/O, and explicit operations.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum ScannerError {
    /// Peer or I/O channel table has reached its fixed capacity.
    Full,
    /// Peer MAC ID or conflicting I/O channel is already registered.
    Duplicate,
    /// Referenced peer or I/O channel is not registered.
    Unknown,
    /// Supplied address, timing parameter, or request violates scanner constraints.
    Invalid,
    /// Peer or scanner is busy with an active transaction or live state.
    Busy,
    /// Target peer is not currently online.
    Offline,
    /// Caller's output buffer is smaller than the pending explicit response payload.
    TooSmall,
    /// Underlying explicit protocol or transport error.
    Protocol(ClientError),
    /// Underlying predefined I/O scheduler error.
    Io(IoError),
}

impl fmt::Display for ScannerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Full => f.write_str("scanner table full"),
            Self::Duplicate => f.write_str("duplicate scanner entry"),
            Self::Unknown => f.write_str("unknown scanner entry"),
            Self::Invalid => f.write_str("invalid scanner argument"),
            Self::Busy => f.write_str("scanner busy"),
            Self::Offline => f.write_str("peer offline"),
            Self::TooSmall => f.write_str("output buffer too small"),
            Self::Protocol(err) => write!(f, "protocol error: {err}"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
        }
    }
}

impl core::error::Error for ScannerError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Protocol(err) => Some(err),
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<ClientError> for ScannerError {
    fn from(e: ClientError) -> Self {
        Self::Protocol(e)
    }
}

impl From<IoError> for ScannerError {
    fn from(e: IoError) -> Self {
        Self::Io(e)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ControlOp {
    Open,
    Close,
    Allocate,
    Release,
    Explicit(u8),
}

impl ControlOp {
    fn response_service(self) -> u8 {
        match self {
            Self::Open | Self::Allocate => service::UCMM_OPEN_REPLY,
            Self::Close | Self::Release => service::UCMM_CLOSE_REPLY,
            Self::Explicit(s) => s | service::REPLY_BIT,
        }
    }
}

struct Group2Control {
    local: MacId,
    remote: MacId,
    format: MessageBodyFormat,
    allocation: u8,
    state: Group2State,
    next_xid: u8,
    now_ms: u64,
    tx: Option<Transaction<ControlOp>>,
    result: Option<Result<CanFrame, ClientError>>,
}

impl Group2Control {
    fn allocate_set(local: MacId, remote: MacId, allocation: u8) -> Result<Self, ClientError> {
        if allocation & connection::ALLOC_EXPLICIT_BIT == 0
            || allocation & connection::ALLOC_DISALLOWED_MASK != 0
        {
            return Err(ClientError::InvalidRequest);
        }
        let data = [
            local.get(),
            service::ALLOCATE_MASTER_SLAVE,
            DEVICENET_CLASS_U8,
            1,
            allocation,
            local.get(),
        ];
        let frame = CanFrame::new(group2_id(remote, can_id::GROUP2_MSG_ALLOC), &data)
            .map_err(|_| ClientError::TooLarge)?;
        Ok(Self {
            local,
            remote,
            format: MessageBodyFormat::EightEight,
            allocation,
            state: Group2State::Allocating,
            next_xid: EXPLICIT_XID_BIT,
            now_ms: 0,
            tx: Some(Transaction::new(ControlOp::Allocate, frame)),
            result: None,
        })
    }

    fn explicit(&mut self, request: Request<'_>) -> Result<(), ClientError> {
        if self.tx.is_some() || self.result.is_some() {
            return Err(ClientError::Busy);
        }
        if !matches!(
            self.state,
            Group2State::Ready | Group2State::ConfiguringPoll
        ) {
            return Err(ClientError::NotConnected);
        }
        let frame = encode_request_frame(
            self.format,
            group2_id(self.remote, can_id::GROUP2_MSG_EXPLICIT_REQ),
            self.local.get() | self.next_xid,
            request,
        )?;
        self.next_xid ^= EXPLICIT_XID_BIT;
        self.tx = Some(Transaction::new(
            ControlOp::Explicit(request.service),
            frame,
        ));
        Ok(())
    }

    fn release(&mut self) -> Result<(), ClientError> {
        if self.tx.is_some() || self.result.is_some() {
            return Err(ClientError::Busy);
        }
        if self.state == Group2State::Closed {
            return Err(ClientError::NotConnected);
        }
        let data = [
            self.local.get() | self.next_xid,
            service::RELEASE_MASTER_SLAVE,
            DEVICENET_CLASS_U8,
            1,
            self.allocation,
        ];
        self.next_xid ^= EXPLICIT_XID_BIT;
        let frame = CanFrame::new(group2_id(self.remote, can_id::GROUP2_MSG_ALLOC), &data)
            .map_err(|_| ClientError::TooLarge)?;
        self.tx = Some(Transaction::new(ControlOp::Release, frame));
        Ok(())
    }

    fn reserve(&mut self) -> Result<ExplicitRoute, ClientError> {
        if self.tx.is_some() || self.result.is_some() {
            return Err(ClientError::Busy);
        }
        if !matches!(
            self.state,
            Group2State::Ready | Group2State::ConfiguringPoll
        ) {
            return Err(ClientError::NotConnected);
        }
        let header = self.local.get() | self.next_xid;
        self.next_xid ^= EXPLICIT_XID_BIT;
        Ok(ExplicitRoute {
            request_id: group2_id(self.remote, can_id::GROUP2_MSG_EXPLICIT_REQ),
            response_id: group2_id(self.remote, can_id::GROUP2_MSG_EXPLICIT_RSP),
            request_header: header,
            response_header: header,
            format: self.format,
        })
    }

    fn finish(&mut self, frame: CanFrame) {
        let Some(tx) = self.tx.take() else {
            return;
        };
        let data = frame.data();
        let outcome = if data[0] & EXPLICIT_FRAG_BIT != 0 {
            self.state = Group2State::Uncertain;
            Err(ClientError::FragmentedResponse)
        } else if let [_, s, general, additional] = *data
            && s == service::ERROR_RESPONSE
        {
            match tx.operation {
                ControlOp::Allocate => {
                    self.state = if (general, additional)
                        == (
                            general_status::ALREADY_IN_REQUESTED_MODE,
                            additional_status::INVALID_RELEASE_CHOICE,
                        ) {
                        Group2State::Uncertain
                    } else {
                        Group2State::Closed
                    };
                }
                ControlOp::Release => self.state = Group2State::Uncertain,
                _ => {}
            }
            Err(ClientError::Remote {
                general,
                additional,
            })
        } else {
            match tx.operation {
                ControlOp::Allocate => {
                    self.state = Group2State::Uncertain;
                    match data {
                        &[_, _, fmt] => decode_format(fmt).map(|format| {
                            self.format = format;
                            self.state = Group2State::ConfiguringPoll;
                            frame
                        }),
                        _ => Err(ClientError::MalformedResponse),
                    }
                }
                ControlOp::Release if data.len() == 2 => {
                    self.state = Group2State::Closed;
                    Ok(frame)
                }
                ControlOp::Explicit(_) => Ok(frame),
                _ => {
                    self.state = Group2State::Uncertain;
                    Err(ClientError::MalformedResponse)
                }
            }
        };
        self.result = Some(outcome);
    }
}

impl Node for Group2Control {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let Some(tx) = &mut self.tx else {
            return Ok(());
        };
        if matches_explicit(
            frame,
            group2_id(self.remote, can_id::GROUP2_MSG_EXPLICIT_RSP),
            tx.frame.data()[0],
            tx.operation.response_service(),
        ) && let Some(reply) = tx.receive(*frame)
        {
            self.finish(reply);
        }
        Ok(())
    }

    fn on_time(&mut self, now_ms: u64) {
        self.now_ms = self.now_ms.max(now_ms);
        let Some(tx) = &mut self.tx else {
            return;
        };
        if tx.timed_out(self.now_ms, tx.operation == ControlOp::Allocate) {
            self.tx = None;
            self.state = Group2State::Uncertain;
            self.result = Some(Err(ClientError::Timeout));
        }
    }

    fn next_deadline(&self) -> Option<u64> {
        self.tx.as_ref()?.deadline()
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        self.tx.as_ref()?.pending_tx()
    }

    fn tx_result(&mut self, outcome: TxOutcome) {
        let Some(tx) = &mut self.tx else {
            return;
        };
        if let Some(reply) = tx.tx_result(self.now_ms, outcome) {
            self.finish(reply);
        }
    }
}

struct UcmmControl {
    local: MacId,
    remote: MacId,
    source_id: u8,
    group: ExplicitGroup,
    state: UcmmState,
    instance: Option<u16>,
    format: MessageBodyFormat,
    response_id: u16,
    next_xid: u8,
    now_ms: u64,
    tx: Option<Transaction<ControlOp>>,
    result: Option<Result<CanFrame, ClientError>>,
}

impl UcmmControl {
    fn open_in_group(
        local: MacId,
        remote: MacId,
        group: ExplicitGroup,
        source_id: u8,
    ) -> Result<Self, ClientError> {
        if local == remote {
            return Err(ClientError::InvalidAddress);
        }
        if source_id > group.max_id() || (group == ExplicitGroup::Two && source_id != 0) {
            return Err(ClientError::InvalidRequest);
        }
        Ok(Self {
            local,
            remote,
            source_id,
            group,
            state: UcmmState::Opening,
            instance: None,
            format: MessageBodyFormat::SixteenSixteen,
            response_id: 0,
            next_xid: EXPLICIT_XID_BIT,
            now_ms: 0,
            tx: Some(Transaction::new(
                ControlOp::Open,
                open_request(local, remote, group, source_id),
            )),
            result: None,
        })
    }

    fn explicit(&mut self, request: Request<'_>) -> Result<(), ClientError> {
        if self.tx.is_some() || self.result.is_some() {
            return Err(ClientError::Busy);
        }
        if self.state != UcmmState::Open {
            return Err(ClientError::NotConnected);
        }
        let frame = encode_request_frame(
            self.format,
            self.group
                .identifier(self.local, self.remote, self.source_id)
                .ok_or(ClientError::InvalidRequest)?,
            self.group.request_mac(self.local, self.remote).get() | self.next_xid,
            request,
        )?;
        self.next_xid ^= EXPLICIT_XID_BIT;
        self.tx = Some(Transaction::new(
            ControlOp::Explicit(request.service),
            frame,
        ));
        Ok(())
    }

    fn close(&mut self) -> Result<(), ClientError> {
        if self.tx.is_some() || self.result.is_some() {
            return Err(ClientError::Busy);
        }
        if !matches!(self.state, UcmmState::Open | UcmmState::Uncertain) {
            return Err(ClientError::NotConnected);
        }
        let instance = self.instance.ok_or(ClientError::NotConnected)?;
        let frame = close_request(self.local, self.remote, self.next_xid, instance);
        self.next_xid ^= EXPLICIT_XID_BIT;
        self.tx = Some(Transaction::new(ControlOp::Close, frame));
        self.state = UcmmState::Closing;
        Ok(())
    }

    fn reserve(&mut self) -> Result<ExplicitRoute, ClientError> {
        if self.tx.is_some() || self.result.is_some() {
            return Err(ClientError::Busy);
        }
        if self.state != UcmmState::Open {
            return Err(ClientError::NotConnected);
        }
        let xid = self.next_xid;
        let route = ExplicitRoute {
            request_id: self
                .group
                .identifier(self.local, self.remote, self.source_id)
                .ok_or(ClientError::InvalidRequest)?,
            response_id: self.response_id,
            request_header: self.group.request_mac(self.local, self.remote).get() | xid,
            response_header: self.local.get() | xid,
            format: self.format,
        };
        self.next_xid ^= EXPLICIT_XID_BIT;
        Ok(route)
    }

    fn accept_open(&mut self, data: &[u8]) -> Result<(), ClientError> {
        self.state = UcmmState::Uncertain;
        let &[_, _, format, ids, lo, hi] = data else {
            return Err(ClientError::MalformedResponse);
        };
        let instance = parse_open_instance(lo, hi).ok_or(ClientError::MalformedResponse)?;
        self.instance = Some(instance);
        self.format = decode_format(format)?;
        let remote_source = ids & can_id::GROUP3_SOURCE_MASK;
        if remote_source > self.group.max_id() {
            return Err(ClientError::MalformedResponse);
        }
        if self.group == ExplicitGroup::Two {
            let dest = ids >> can_id::UCMM_GROUP_SHIFT;
            if dest > self.group.max_id() || dest == remote_source {
                return Err(ClientError::MalformedResponse);
            }
            self.source_id = dest;
        }
        self.response_id = self
            .group
            .identifier(self.remote, self.remote, remote_source)
            .ok_or(ClientError::MalformedResponse)?;
        self.state = UcmmState::Open;
        Ok(())
    }

    fn finish(&mut self, frame: CanFrame) {
        let Some(tx) = self.tx.take() else {
            return;
        };
        let data = frame.data();
        let outcome = if data[0] & EXPLICIT_FRAG_BIT != 0 {
            self.state = UcmmState::Uncertain;
            Err(ClientError::FragmentedResponse)
        } else if let &[_, s, general, additional] = data
            && s == service::ERROR_RESPONSE
        {
            match tx.operation {
                ControlOp::Open => self.state = UcmmState::Closed,
                ControlOp::Close
                    if general == general_status::OBJECT_DOES_NOT_EXIST
                        && additional == additional_status::NONE =>
                {
                    self.instance = None;
                    self.state = UcmmState::Closed;
                }
                ControlOp::Close => self.state = UcmmState::Uncertain,
                ControlOp::Explicit(_) | ControlOp::Allocate | ControlOp::Release => {}
            }
            Err(ClientError::Remote {
                general,
                additional,
            })
        } else {
            match tx.operation {
                ControlOp::Open => self.accept_open(data),
                ControlOp::Explicit(_) => Ok(()),
                ControlOp::Close if data.len() == 2 => {
                    self.instance = None;
                    self.state = UcmmState::Closed;
                    Ok(())
                }
                _ => {
                    self.state = UcmmState::Uncertain;
                    Err(ClientError::MalformedResponse)
                }
            }
        };
        self.result = Some(outcome.map(|()| frame));
    }
}

impl Node for UcmmControl {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let Some(tx) = &mut self.tx else {
            return Ok(());
        };
        let management_id = UCMM_RESPONSE | u16::from(self.remote.get());
        let id = match tx.operation {
            ControlOp::Open | ControlOp::Close => management_id,
            _ => self.response_id,
        };
        let header = self.local.get() | (tx.frame.data()[0] & EXPLICIT_XID_BIT);
        if matches_explicit(frame, id, header, tx.operation.response_service())
            && let Some(reply) = tx.receive(*frame)
        {
            self.finish(reply);
        }
        Ok(())
    }

    fn on_time(&mut self, now_ms: u64) {
        self.now_ms = self.now_ms.max(now_ms);
        if let Some(tx) = &mut self.tx
            && tx.timed_out(self.now_ms, false)
        {
            self.tx = None;
            self.state = UcmmState::Uncertain;
            self.result = Some(Err(ClientError::Timeout));
        }
    }

    fn next_deadline(&self) -> Option<u64> {
        self.tx.as_ref()?.deadline()
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        self.tx.as_ref()?.pending_tx()
    }

    fn tx_result(&mut self, outcome: TxOutcome) {
        if let Some(tx) = &mut self.tx
            && let Some(reply) = tx.tx_result(self.now_ms, outcome)
        {
            self.finish(reply);
        }
    }
}

enum PeerChannel<const EXP_CAP: usize, const T: usize> {
    Ucmm {
        link: UcmmControl,
        exchange: ExplicitExchange<EXP_CAP>,
    },
    Group2 {
        link: Group2Control,
        proxy: Option<Group2Proxy<T, EXP_CAP>>,
    },
}

impl<const EXP_CAP: usize, const T: usize> PeerChannel<EXP_CAP, T> {
    fn ucmm(link: UcmmControl) -> Self {
        Self::Ucmm {
            link,
            exchange: ExplicitExchange::new(),
        }
    }

    fn group2(local: MacId, remote: MacId, bits: u8) -> Result<Self, ClientError> {
        Ok(Self::Group2 {
            link: Group2Control::allocate_set(local, remote, bits)?,
            proxy: None,
        })
    }

    fn control_node(&self) -> &dyn Node {
        match self {
            Self::Ucmm { link, .. } => link,
            Self::Group2 { link, .. } => link,
        }
    }

    fn control_node_mut(&mut self) -> &mut dyn Node {
        match self {
            Self::Ucmm { link, .. } => link,
            Self::Group2 { link, .. } => link,
        }
    }

    fn explicit(&mut self, req: Request<'_>) -> Result<(), ClientError> {
        match self {
            Self::Ucmm { link, .. } => link.explicit(req),
            Self::Group2 { link, .. } => link.explicit(req),
        }
    }

    fn result(&mut self) -> Option<Result<CanFrame, ClientError>> {
        match self {
            Self::Ucmm { link, .. } => link.result.take(),
            Self::Group2 { link, .. } => link.result.take(),
        }
    }

    fn instance(&self) -> u16 {
        match self {
            Self::Group2 { .. } => 1,
            Self::Ucmm { link, .. } => link.instance.unwrap_or(0),
        }
    }

    fn exchange(&self) -> Option<&ExplicitExchange<EXP_CAP>> {
        match self {
            Self::Ucmm { exchange, .. } => Some(exchange),
            Self::Group2 {
                proxy: Some(proxy), ..
            } => Some(proxy.local_exchange()),
            Self::Group2 { proxy: None, .. } => None,
        }
    }

    fn exchange_mut(&mut self) -> Option<&mut ExplicitExchange<EXP_CAP>> {
        match self {
            Self::Ucmm { exchange, .. } => Some(exchange),
            Self::Group2 {
                proxy: Some(proxy), ..
            } => Some(proxy.local_exchange_mut()),
            Self::Group2 { proxy: None, .. } => None,
        }
    }

    fn proxy(&self) -> Option<&Group2Proxy<T, EXP_CAP>> {
        match self {
            Self::Group2 { proxy, .. } => proxy.as_ref(),
            Self::Ucmm { .. } => None,
        }
    }

    fn proxy_mut(&mut self) -> Option<&mut Group2Proxy<T, EXP_CAP>> {
        match self {
            Self::Group2 { proxy, .. } => proxy.as_mut(),
            Self::Ucmm { .. } => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Idle,
    Open { retry: bool },
    Allocate { reconciled: bool },
    SetAttribute,
    Heartbeat,
    Release,
    Close,
    Reconcile,
}

#[derive(Clone, Copy)]
struct PeerFlags(u8);

impl PeerFlags {
    const USED_SOURCE: u8 = 1 << 0;
    const OBSERVED_UCMM: u8 = 1 << 1;
    const CONTESTED: u8 = 1 << 2;
    const WANT_REMOVE: u8 = 1 << 3;
    const APP_ACTIVE: u8 = 1 << 4;

    const EMPTY: Self = Self(0);

    const fn get(self, mask: u8) -> bool {
        self.0 & mask != 0
    }

    fn set(&mut self, mask: u8, value: bool) {
        if value {
            self.0 |= mask;
        } else {
            self.0 &= !mask;
        }
    }
}

struct Peer<const EXP_CAP: usize, const T: usize> {
    mac: MacId,
    config: PeerConfig,
    status: PeerStatus,
    control: Control,
    channel: Option<PeerChannel<EXP_CAP, T>>,
    source: Option<u8>,
    flags: PeerFlags,
    owned: u8,
    step: usize,
    due: u64,
    fault: Option<ClientError>,
    pending_error: Option<ClientError>,
}

impl<const EXP_CAP: usize, const T: usize> Peer<EXP_CAP, T> {
    const EMPTY: Self = Self {
        mac: ZERO_MAC,
        config: PeerConfig {
            retry_ms: 0,
            heartbeat_ms: 0,
        },
        status: PeerStatus::Offline,
        control: Control::Idle,
        channel: None,
        source: None,
        flags: PeerFlags::EMPTY,
        owned: 0,
        step: 0,
        due: 0,
        fault: None,
        pending_error: None,
    };

    /// Initialize in caller-owned storage. Keeping the template constant avoids
    /// constructing an EXP_CAP-byte exchange and T proxy workspaces on a runtime stack.
    fn insert(slot: &mut Option<Self>, mac: MacId, config: PeerConfig) {
        *slot = const { Some(Self::EMPTY) };
        if let Some(peer) = slot.as_mut() {
            peer.mac = mac;
            peer.config = config;
        }
    }

    fn online(&self) -> bool {
        matches!(
            self.status,
            PeerStatus::OnlineGroup2 | PeerStatus::OnlineUcmm
        )
    }

    fn heartbeat_due(&mut self, now: u64) {
        self.due = now.saturating_add(u64::from(self.config.heartbeat_ms));
    }

    fn has_pending_response(&self) -> bool {
        self.pending_error.is_some()
            || self
                .channel
                .as_ref()
                .and_then(PeerChannel::exchange)
                .is_some_and(ExplicitExchange::has_result)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Producer {
    Network,
    Local,
    Io,
    Control(usize),
    Application(usize),
    Proxy(usize),
}

/// Statically provisioned multi-node DeviceNet scanner managing explicit and I/O sessions.
///
/// Supports up to `N` peers, `C` I/O channels, `EXP_CAP` explicit message-body bytes per
/// endpoint, `IO_CAP` I/O image bytes per channel, `T` simultaneous tool connections per
/// owned Group 2 Only server, and `ACK_CAP` optional COS/Cyclic ACK path bytes.
pub struct Scanner<
    const N: usize,
    const C: usize,
    const EXP_CAP: usize = 128,
    const IO_CAP: usize = 32,
    const T: usize = 2,
    const ACK_CAP: usize = 0,
> {
    local: MacId,
    now: u64,
    online: bool,
    network: Option<devicenet_core::NetworkAccess>,
    local_server: crate::local::LocalServer,
    peers: [Option<Peer<EXP_CAP, T>>; N],
    channels: [Option<IoChannelConfig>; C],
    ack_sizes: [(u16, u16); C],
    io: IoScanner<C, IO_CAP, ACK_CAP>,
    reusable_at: [u64; DYNAMIC_SOURCE_ID_COUNT as usize],
    cursor: usize,
    wire: Option<(Producer, CanFrame)>,
    generation: u32,
}

impl<
    const N: usize,
    const C: usize,
    const EXP_CAP: usize,
    const IO_CAP: usize,
    const T: usize,
    const ACK_CAP: usize,
> fmt::Debug for Scanner<N, C, EXP_CAP, IO_CAP, T, ACK_CAP>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let peer_count = self.peers.iter().flatten().count();
        let channel_count = self.channels.iter().flatten().count();
        f.debug_struct("Scanner")
            .field("local", &self.local)
            .field("now", &self.now)
            .field("online", &self.online)
            .field("network_state", &self.network_state())
            .field("peer_count", &peer_count)
            .field("channel_count", &channel_count)
            .field("tx_pending", &self.wire.is_some())
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl<
    const N: usize,
    const C: usize,
    const EXP_CAP: usize,
    const IO_CAP: usize,
    const T: usize,
    const ACK_CAP: usize,
> Scanner<N, C, EXP_CAP, IO_CAP, T, ACK_CAP>
{
    /// Constant offline template at MAC ID 0 used for zero-stack in-place initialization.
    pub const EMPTY: Self = Self::new(ZERO_MAC);

    /// Create an offline scanner bound to `local`.
    ///
    /// Enforces `7 <= EXP_CAP <= u16::MAX`, `IO_CAP <= u16::MAX`, and
    /// `ACK_CAP <= u16::MAX` at compile time.
    #[must_use]
    pub const fn new(local: MacId) -> Self {
        const {
            assert!(
                EXP_CAP >= 7 && EXP_CAP <= u16::MAX as usize,
                "Scanner explicit capacity EXP_CAP must be in 7..=65535"
            );
            assert!(
                IO_CAP <= u16::MAX as usize,
                "Scanner I/O capacity IO_CAP must be <= 65535"
            );
            assert!(
                ACK_CAP <= u16::MAX as usize,
                "Scanner ACK capacity ACK_CAP must be <= 65535"
            );
        }
        Self {
            local,
            now: 0,
            online: false,
            network: None,
            local_server: crate::local::LocalServer::new(local),
            peers: [const { None }; N],
            channels: [None; C],
            ack_sizes: [(0, 0); C],
            io: IoScanner::new(local),
            reusable_at: [0; DYNAMIC_SOURCE_ID_COUNT as usize],
            cursor: 0,
            wire: None,
            generation: 0,
        }
    }

    /// Initialize directly into caller-owned [`core::mem::MaybeUninit`] storage.
    ///
    /// Copies from the `.rodata` template [`Self::EMPTY`] to avoid large stack temporaries
    /// on bare-metal Cortex-M targets.
    pub fn init_in_place(slot: &mut core::mem::MaybeUninit<Self>, local: MacId) -> &mut Self {
        let scanner = slot.write(const { Self::EMPTY });
        let _ = scanner.set_offline_address(local);
        scanner
    }

    /// Set the address of a fresh, unconfigured scanner held in static storage.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Busy`] if the scanner is online, running network
    /// admission, holding a pending frame, or already has peers or channels configured.
    pub fn set_offline_address(&mut self, local: MacId) -> Result<(), ScannerError> {
        if self.online
            || self.network.is_some()
            || self.wire.is_some()
            || self.peers.iter().any(Option::is_some)
            || self.channels.iter().any(Option::is_some)
        {
            return Err(ScannerError::Busy);
        }
        self.local = local;
        self.local_server.set_address(local);
        self.io.set_empty_address(local);
        self.reusable_at = [0; DYNAMIC_SOURCE_ID_COUNT as usize];
        Ok(())
    }

    fn index(&self, mac: MacId) -> Result<usize, ScannerError> {
        self.peers
            .iter()
            .position(|p| p.as_ref().is_some_and(|p| p.mac == mac))
            .ok_or(ScannerError::Unknown)
    }

    /// Add a remote peer to the scanner's fixed-capacity scan list.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Invalid`] if `remote == local` or timers are zero,
    /// [`ScannerError::Duplicate`] if already registered, or [`ScannerError::Full`]
    /// if all `N` peer slots are occupied.
    pub fn add(&mut self, remote: MacId, config: PeerConfig) -> Result<(), ScannerError> {
        if remote == self.local || config.retry_ms == 0 || config.heartbeat_ms == 0 {
            return Err(ScannerError::Invalid);
        }
        if self.index(remote).is_ok() {
            return Err(ScannerError::Duplicate);
        }
        let slot = self
            .peers
            .iter_mut()
            .find(|p| p.is_none())
            .ok_or(ScannerError::Full)?;
        Peer::insert(slot, remote, config);
        self.progress();
        Ok(())
    }

    /// Register a channel before the peer's predefined connection set is allocated.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if `cfg.remote` is not registered,
    /// [`ScannerError::Busy`] if the peer is already allocating or online,
    /// [`ScannerError::Invalid`] if timing/size limits fail validation,
    /// [`ScannerError::Duplicate`] if `cfg` conflicts with an existing channel,
    /// or [`ScannerError::Full`] if all `C` channel slots are occupied.
    pub fn configure_io(&mut self, cfg: IoChannelConfig) -> Result<(), ScannerError> {
        let i = self.index(cfg.remote)?;
        let Some(peer) = self.peers[i].as_ref() else {
            return Err(ScannerError::Unknown);
        };
        if !matches!(
            peer.status,
            PeerStatus::Offline | PeerStatus::Discovering | PeerStatus::Recovering
        ) {
            return Err(ScannerError::Busy);
        }
        if cfg.interval_ms > u32::from(u16::MAX)
            || cfg.inhibit_ms > u32::from(u16::MAX)
            || !cfg.valid::<IO_CAP>(self.local)
        {
            return Err(ScannerError::Invalid);
        }
        for old in self.channels.iter().flatten() {
            if old.conflicts(cfg) {
                return Err(ScannerError::Duplicate);
            }
        }
        let index = self
            .channels
            .iter()
            .position(Option::is_none)
            .ok_or(ScannerError::Full)?;
        self.channels[index] = Some(cfg);
        self.ack_sizes[index] = (0, 0);
        Ok(())
    }

    /// Return the current lifecycle status for `remote`, if registered.
    #[must_use]
    pub fn status(&self, remote: MacId) -> Option<PeerStatus> {
        let p = self.peers[self.index(remote).ok()?].as_ref()?;
        Some(if p.flags.get(PeerFlags::WANT_REMOVE) {
            PeerStatus::Removing
        } else {
            p.status
        })
    }

    /// Return the most recent [`ClientError`] observed for `remote`, if any.
    #[must_use]
    pub fn last_error(&self, remote: MacId) -> Option<ClientError> {
        self.peers[self.index(remote).ok()?].as_ref()?.fault
    }

    /// Manually notify link admission state when not using [`Self::start_network`].
    pub fn set_link_state(&mut self, state: LinkState) {
        if self.network.is_none() {
            self.transition_link(state == LinkState::Online);
        }
    }

    /// Begin built-in duplicate-MAC address admission (Vol. 3 Ed. 1.16 §2-3).
    ///
    /// Withdraw any external driver-owned transmissions before switching from an already
    /// active link.
    pub fn start_network(&mut self, vendor: u16, serial: u32) {
        self.transition_link(false);
        self.local_server.set_network_identity(vendor, serial);
        self.wire = None;
        self.generation = self.generation.wrapping_add(1);
        let mut network = devicenet_core::NetworkAccess::new(self.local, Some((vendor, serial)));
        network.on_time(self.now);
        self.network = Some(network);
        self.select_wire();
    }

    /// Return the built-in network-access state machine state, if started.
    #[must_use]
    pub fn network_state(&self) -> Option<devicenet_core::NetworkState> {
        self.network
            .as_ref()
            .map(devicenet_core::NetworkAccess::state)
    }

    /// Configure the local explicit server's CIP Identity Object and product name.
    ///
    /// Copies `name` into fixed storage; on a managed link, `vendor_id` and `serial_number`
    /// must match the duplicate-MAC check identity passed to [`Self::start_network`].
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Invalid`] if `name` exceeds 32 bytes or if
    /// `vendor_id`/`serial_number` conflicts with an active managed network.
    pub fn configure_local(
        &mut self,
        identity: crate::local::LocalIdentity,
        name: &str,
    ) -> Result<(), ScannerError> {
        if self.network.is_some()
            && self.local_server.identity().is_some_and(|old| {
                old.vendor_id != identity.vendor_id || old.serial_number != identity.serial_number
            })
        {
            return Err(ScannerError::Invalid);
        }
        self.local_server
            .configure(identity, name)
            .map_err(|_| ScannerError::Invalid)
    }

    /// Notify CAN bus-off, withdrawing pending transmissions and taking the link offline.
    pub fn bus_off(&mut self) {
        if let Some(n) = &mut self.network {
            n.bus_off();
        }
        self.wire = None;
        self.generation = self.generation.wrapping_add(1);
        self.transition_link(false);
    }

    /// Reset the managed network-access state machine after a bus-off or Identity Reset.
    pub fn reset_network(&mut self) {
        self.bus_off();
        if let Some(n) = &mut self.network {
            n.reset();
        }
        self.select_wire();
    }

    /// Return the currently pinned transmit frame paired with its generation token.
    #[must_use]
    pub fn pending_transmission(&self) -> Option<(u32, &CanFrame)> {
        self.wire.as_ref().map(|(_, f)| (self.generation, f))
    }

    /// Report transmission completion for `ticket`; returns `false` if `ticket` is stale.
    pub fn complete_transmission(&mut self, ticket: u32, outcome: TxOutcome) -> bool {
        if self.wire.is_none() || ticket != self.generation {
            return false;
        }
        self.tx_result(outcome);
        true
    }

    fn transition_link(&mut self, online: bool) {
        if online == self.online {
            return;
        }
        self.online = online;
        if !online {
            self.generation = self.generation.wrapping_add(1);
            self.wire = None;
            self.io.link_lost();
            self.local_server.reset();
            for i in 0..N {
                if self.peers[i].is_some() {
                    self.recover(i, ClientError::LinkLost);
                }
            }
        }
        self.progress();
    }

    /// Asynchronously release ownership and close the remote endpoint, then remove this entry.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if `remote` is not registered, or
    /// [`ScannerError::Io`] (`IoError::Conflict`) if other peers still consume
    /// a multicast poll command anchored at `remote`.
    pub fn remove(&mut self, remote: MacId) -> Result<(), ScannerError> {
        let i = self.index(remote)?;
        // A multicast group using this peer's CAN address still needs an
        // allocated anchor until its other members have been removed (§3-12).
        if self.channels.iter().flatten().any(|cfg| {
            cfg.remote != remote
                && cfg.mode.multicast_consumed_id()
                    == Some(group2_id(remote, can_id::GROUP2_MSG_MULTICAST_CMD))
        }) {
            return Err(ScannerError::Io(IoError::Conflict));
        }
        let Some(p) = self.peers[i].as_mut() else {
            return Err(ScannerError::Unknown);
        };
        p.flags.set(PeerFlags::WANT_REMOVE, true);
        self.progress();
        Ok(())
    }

    /// Stage the next output payload for an established `(remote, kind)` I/O channel.
    ///
    /// # Errors
    ///
    /// Propagates any [`IoError`] wrapped in [`ScannerError::Io`].
    pub fn write_output(
        &mut self,
        remote: MacId,
        kind: IoKind,
        data: &[u8],
    ) -> Result<(), ScannerError> {
        self.io.write_output(remote, kind, data)?;
        self.select_wire();
        Ok(())
    }

    /// Return the latest received input payload for `(remote, kind)`, if available.
    #[must_use]
    pub fn input(&self, remote: MacId, kind: IoKind) -> Option<&[u8]> {
        self.io.input(remote, kind)
    }

    /// Configure non-default COS/Cyclic ACK payload sizes before peer allocation.
    ///
    /// Setting `ACK_CAP = 0` selects empty acknowledgements.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if the peer or channel is unregistered,
    /// [`ScannerError::Busy`] if the peer is already allocating or online, or
    /// [`ScannerError::Invalid`] if the channel is unacknowledged or sizes exceed capacity.
    pub fn configure_ack_sizes(
        &mut self,
        remote: MacId,
        kind: IoKind,
        produced: u16,
        consumed: u16,
    ) -> Result<(), ScannerError> {
        let status = self.status(remote).ok_or(ScannerError::Unknown)?;
        if !matches!(
            status,
            PeerStatus::Offline | PeerStatus::Discovering | PeerStatus::Recovering
        ) {
            return Err(ScannerError::Busy);
        }
        let idx = self
            .channels
            .iter()
            .position(|c| c.is_some_and(|v| v.remote == remote && v.mode.kind() == kind))
            .ok_or(ScannerError::Unknown)?;
        let Some(cfg) = self.channels[idx] else {
            return Err(ScannerError::Unknown);
        };
        if !matches!(
            cfg.mode,
            crate::io::IoMode::ChangeOfState {
                acknowledged: true,
                ..
            } | crate::io::IoMode::Cyclic {
                acknowledged: true,
                ..
            }
        ) || usize::from(produced) > ACK_CAP.min(IO_CAP)
            || usize::from(consumed) > ACK_CAP
        {
            return Err(ScannerError::Invalid);
        }
        self.ack_sizes[idx] = (produced, consumed);
        Ok(())
    }

    /// Stage the outgoing acknowledgement payload for an acknowledged COS/Cyclic channel.
    ///
    /// # Errors
    ///
    /// Propagates any [`IoError`] wrapped in [`ScannerError::Io`].
    pub fn write_ack(
        &mut self,
        remote: MacId,
        kind: IoKind,
        bytes: &[u8],
    ) -> Result<(), ScannerError> {
        self.io.write_ack(remote, kind, bytes)?;
        self.select_wire();
        Ok(())
    }

    /// Return the latest received ACK payload for `(remote, kind)`, if available.
    #[must_use]
    pub fn ack_input(&self, remote: MacId, kind: IoKind) -> Option<&[u8]> {
        self.io.ack_input(remote, kind)
    }

    /// Return the I/O scheduler status for `(remote, kind)`, if attached.
    #[must_use]
    pub fn io_status(&self, remote: MacId, kind: IoKind) -> Option<IoStatus> {
        self.io.status(remote, kind)
    }

    /// Submit an application explicit request to an online peer.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if `remote` is unregistered,
    /// [`ScannerError::Offline`] if not online or being removed,
    /// [`ScannerError::Busy`] if another transaction or unconsumed result is pending,
    /// [`ScannerError::Invalid`] for disallowed connection management services, or
    /// [`ScannerError::Protocol`] if encoding or reserving the route fails.
    pub fn explicit(&mut self, remote: MacId, request: Request<'_>) -> Result<(), ScannerError> {
        let i = self.index(remote)?;
        let Some(p) = self.peers[i].as_mut() else {
            return Err(ScannerError::Unknown);
        };
        if !p.online() || p.flags.get(PeerFlags::WANT_REMOVE) {
            return Err(ScannerError::Offline);
        }
        if p.control != Control::Idle
            || p.flags.get(PeerFlags::APP_ACTIVE)
            || p.has_pending_response()
        {
            return Err(ScannerError::Busy);
        }
        // Ownership is controlled by the scanner; application access cannot invalidate it.
        if matches!(
            request.service,
            service::ALLOCATE_MASTER_SLAVE | service::RELEASE_MASTER_SLAVE
        ) && request.path.class == class_id::DEVICENET
            || request.service == service::DELETE && request.path.class == class_id::CONNECTION
        {
            return Err(ScannerError::Invalid);
        }
        let now = self.now;
        let result = match p.channel.as_mut() {
            Some(PeerChannel::Group2 {
                link,
                proxy: Some(proxy),
            }) => link
                .reserve()
                .and_then(|r| proxy.start_local_explicit(r, request, now)),
            Some(PeerChannel::Ucmm { link, exchange }) => {
                link.reserve().and_then(|r| exchange.start(r, request))
            }
            _ => Err(ClientError::NotConnected),
        };
        result.map_err(ScannerError::from)?;
        if let Some(PeerChannel::Ucmm { exchange, .. }) = p.channel.as_mut() {
            exchange.on_time(now);
        }
        p.flags.set(PeerFlags::APP_ACTIVE, true);
        self.select_wire();
        Ok(())
    }

    /// Return the byte length of a pending explicit response for `remote` without consuming it.
    #[must_use]
    pub fn peek_response_len(&self, remote: MacId) -> Option<usize> {
        let i = self.index(remote).ok()?;
        let p = self.peers[i].as_ref()?;
        p.channel
            .as_ref()
            .and_then(PeerChannel::exchange)
            .and_then(ExplicitExchange::peek_len)
    }

    /// Copy the completed explicit response payload for `remote` into `out`.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if `remote` is unregistered,
    /// [`ScannerError::TooSmall`] without consuming the response if `out` is too
    /// small, or [`ScannerError::Protocol`] if the explicit request failed.
    pub fn take_response(
        &mut self,
        remote: MacId,
        out: &mut [u8],
    ) -> Result<Option<usize>, ScannerError> {
        let i = self.index(remote)?;
        let Some(p) = self.peers[i].as_mut() else {
            return Err(ScannerError::Unknown);
        };
        if let Some(err) = p.pending_error.take() {
            return Err(ScannerError::Protocol(err));
        }
        let Some(exchange) = p.channel.as_mut().and_then(PeerChannel::exchange_mut) else {
            return Ok(None);
        };
        match exchange.take_response(out) {
            Err(ClientError::TooLarge) if exchange.has_result() => Err(ScannerError::TooSmall),
            other => other.map_err(ScannerError::Protocol),
        }
    }

    fn allocation(&self, remote: MacId) -> u8 {
        self.channels
            .iter()
            .flatten()
            .filter(|c| c.remote == remote)
            .fold(0, |bits, c| bits | c.mode.allocation_bits())
    }

    fn recover(&mut self, i: usize, error: ClientError) {
        let Some(p) = self.peers[i].as_mut() else {
            return;
        };
        if p.flags.get(PeerFlags::APP_ACTIVE)
            && !p
                .channel
                .as_ref()
                .and_then(PeerChannel::exchange)
                .is_some_and(ExplicitExchange::has_result)
        {
            p.pending_error = Some(error);
            if let Some(exchange) = p.channel.as_mut().and_then(PeerChannel::exchange_mut) {
                exchange.abort(error);
            }
        }
        let first_failure = p.status != PeerStatus::Recovering;
        if first_failure || p.fault.is_none() {
            p.fault = Some(error);
        }
        if let Some(PeerChannel::Group2 { proxy, .. }) = &mut p.channel {
            *proxy = None;
        }
        p.flags.set(PeerFlags::APP_ACTIVE, false);
        p.control = Control::Idle;
        p.status = PeerStatus::Recovering;
        p.due = self.now.saturating_add(u64::from(p.config.retry_ms));
        self.io.suspend_remote(p.mac);
        if self.online && first_failure && !p.flags.get(PeerFlags::WANT_REMOVE) {
            // An accepted Open may reveal unsupported parameters. Release the
            // actual remote instance, including after later configuration fails.
            match p.channel.as_mut() {
                Some(PeerChannel::Ucmm { link, .. }) if link.instance.is_some() => {
                    p.flags.set(PeerFlags::USED_SOURCE, true);
                    if p.owned != 0
                        && link
                            .explicit(Request {
                                service: service::RELEASE_MASTER_SLAVE,
                                path: path(class_id::DEVICENET, 1, None),
                                data: &[p.owned],
                            })
                            .is_ok()
                    {
                        p.control = Control::Release;
                        return;
                    }
                    if link.close().is_ok() {
                        p.control = Control::Close;
                        return;
                    }
                }
                Some(PeerChannel::Group2 { link, .. }) if p.owned != 0 => {
                    if link.release().is_ok() {
                        p.control = Control::Release;
                        return;
                    }
                }
                _ => {}
            }
        }
        if let Some(id) = p.source.take()
            && p.flags.get(PeerFlags::USED_SOURCE)
        {
            self.reusable_at[usize::from(id)] = self.now.saturating_add(
                u64::from(p.config.heartbeat_ms).max(u64::from(connection::DEFAULT_EPR_MS))
                    * connection::WATCHDOG_MULTIPLIER,
            );
        }
        p.flags.set(PeerFlags::USED_SOURCE, false);
        p.channel = None;
        p.owned = 0;
    }

    // Producer IDs reserved for outgoing dynamic sessions: four Group 3 IDs,
    // eight Group 1 IDs. Remaining server-local IDs can serve configuration tools.
    fn free_source(&self, first: u8) -> Option<u8> {
        (first..DYNAMIC_SOURCE_ID_COUNT).find(|id| {
            self.reusable_at[usize::from(*id)] <= self.now
                && !self.peers.iter().flatten().any(|p| p.source == Some(*id))
        })
    }

    fn originator(
        local: MacId,
        remote: MacId,
        source: Option<u8>,
    ) -> Result<UcmmControl, ClientError> {
        match source {
            Some(id @ 0..=LAST_DYNAMIC_GROUP3_SOURCE) => {
                UcmmControl::open_in_group(local, remote, ExplicitGroup::Three, id)
            }
            Some(id) => UcmmControl::open_in_group(
                local,
                remote,
                ExplicitGroup::One,
                id - DYNAMIC_GROUP3_SOURCE_COUNT,
            ),
            None => UcmmControl::open_in_group(local, remote, ExplicitGroup::Two, 0),
        }
    }

    fn begin(&mut self, i: usize) {
        let source = self.free_source(0);
        let Some(p) = self.peers[i].as_mut() else {
            return;
        };
        let Ok(mut node) = Self::originator(self.local, p.mac, source) else {
            return;
        };
        node.on_time(self.now);
        p.source = source;
        p.flags.set(PeerFlags::USED_SOURCE, false);
        p.flags.set(PeerFlags::OBSERVED_UCMM, false);
        p.channel = Some(PeerChannel::ucmm(node));
        p.flags.set(PeerFlags::CONTESTED, false);
        p.status = PeerStatus::Discovering;
        p.control = Control::Open { retry: false };
    }

    fn configuration(&self, i: usize) -> Option<(u16, u16, u16)> {
        let p = self.peers[i].as_ref()?;
        if p.step == 0 {
            return Some((
                p.channel.as_ref()?.instance(),
                attr::connection::EXPECTED_PACKET_RATE,
                p.config.heartbeat_ms,
            ));
        }
        let mut step = p.step - 1;
        for ch in self.channels.iter().flatten().filter(|c| c.remote == p.mac) {
            if let Some(id) = ch.mode.multicast_consumed_id() {
                if step == 0 {
                    return Some((
                        connection::INSTANCE_MULTICAST_POLL,
                        attr::connection::CONSUMED_CONN_ID,
                        id,
                    ));
                }
                step -= 1;
            }
            for &instance in ch.mode.connection_instances() {
                if ch.inhibit_ms != 0 && u16::from(instance) == connection::INSTANCE_COS_CYCLIC {
                    if step == 0 {
                        return Some((
                            connection::INSTANCE_COS_CYCLIC,
                            attr::connection::PRODUCED_INHIBIT_TIME,
                            u16::try_from(ch.inhibit_ms).ok()?,
                        ));
                    }
                    step -= 1;
                }
                if step == 0 {
                    return Some((
                        u16::from(instance),
                        attr::connection::EXPECTED_PACKET_RATE,
                        u16::try_from(ch.interval_ms).ok()?,
                    ));
                }
                step -= 1;
            }
        }
        None
    }

    fn configured(&mut self, i: usize) -> Result<(), ClientError> {
        let p = self.peers[i].as_mut().ok_or(ClientError::NotConnected)?;
        for (cfg, sizes) in self
            .channels
            .iter()
            .zip(self.ack_sizes.iter())
            .filter_map(|(c, s)| c.filter(|cfg| cfg.remote == p.mac).map(|cfg| (cfg, s)))
        {
            match self.io.status(p.mac, cfg.mode.kind()) {
                Some(IoStatus::Active) => {}
                Some(_) => self
                    .io
                    .resume_established(p.mac, cfg.mode.kind())
                    .map_err(|_| ClientError::Busy)?,
                None => self
                    .io
                    .attach_established(cfg)
                    .map_err(|_| ClientError::InvalidRequest)?,
            }
            if *sizes != (0, 0) {
                self.io
                    .configure_ack_sizes(p.mac, cfg.mode.kind(), sizes.0, sizes.1)
                    .map_err(|_| ClientError::InvalidRequest)?;
            }
        }
        p.status = match p.channel.as_mut().ok_or(ClientError::NotConnected)? {
            PeerChannel::Group2 { link, proxy } => {
                Group2Proxy::insert(proxy, self.local, p.mac, link.format)?;
                PeerStatus::OnlineGroup2
            }
            PeerChannel::Ucmm { .. } => PeerStatus::OnlineUcmm,
        };
        p.fault = None;
        p.heartbeat_due(self.now);
        Ok(())
    }

    fn handle_open_result(
        &mut self,
        i: usize,
        retry: bool,
        bits: u8,
        result: Result<CanFrame, ClientError>,
    ) -> Result<(), ClientError> {
        let p = self.peers[i].as_mut().ok_or(ClientError::NotConnected)?;
        if result == Err(ClientError::Timeout) {
            if !retry {
                let mut n = Self::originator(self.local, p.mac, p.source)?;
                n.on_time(self.now);
                p.channel = Some(PeerChannel::ucmm(n));
                p.control = Control::Open { retry: true };
                return Ok(());
            }
            if p.flags.get(PeerFlags::OBSERVED_UCMM) {
                return Err(ClientError::Timeout);
            }
            if p.flags.get(PeerFlags::CONTESTED) {
                return Err(ClientError::Busy);
            }
            // Only two unanswered UCMM Opens permit access to this unconnected port (§3-15.1).
            p.source = None;
            let mut ch = PeerChannel::group2(self.local, p.mac, connection::ALLOC_EXPLICIT | bits)?;
            ch.control_node_mut().on_time(self.now);
            p.channel = Some(ch);
            p.control = Control::Allocate { reconciled: false };
            p.status = PeerStatus::Allocating;
            return Ok(());
        }
        result?;
        p.flags.set(PeerFlags::USED_SOURCE, true);
        if bits != 0 {
            p.channel
                .as_mut()
                .ok_or(ClientError::NotConnected)?
                .explicit(Request {
                    service: service::ALLOCATE_MASTER_SLAVE,
                    path: path(class_id::DEVICENET, 1, None),
                    data: &[bits, self.local.get()],
                })?;
            p.control = Control::Allocate { reconciled: false };
            p.status = PeerStatus::Allocating;
        } else {
            p.status = PeerStatus::Configuring;
            p.step = 0;
        }
        Ok(())
    }

    fn handle_reconcile_result(&mut self, i: usize, bits: u8) -> Result<(), ClientError> {
        let p = self.peers[i].as_mut().ok_or(ClientError::NotConnected)?;
        p.owned = 0;
        if p.flags.get(PeerFlags::WANT_REMOVE) {
            if let Some(PeerChannel::Ucmm { link, .. }) = p.channel.as_mut() {
                link.close()?;
                p.control = Control::Close;
                return Ok(());
            }
            return Err(ClientError::NotConnected);
        }
        match p.channel.as_mut() {
            Some(PeerChannel::Group2 { .. }) => {
                let mut ch =
                    PeerChannel::group2(self.local, p.mac, connection::ALLOC_EXPLICIT | bits)?;
                ch.control_node_mut().on_time(self.now);
                p.channel = Some(ch);
                p.control = Control::Allocate { reconciled: true };
                p.status = PeerStatus::Allocating;
            }
            Some(PeerChannel::Ucmm { link, .. }) if bits != 0 => {
                link.explicit(Request {
                    service: service::ALLOCATE_MASTER_SLAVE,
                    path: path(class_id::DEVICENET, 1, None),
                    data: &[bits, self.local.get()],
                })?;
                p.control = Control::Allocate { reconciled: true };
                p.status = PeerStatus::Allocating;
            }
            Some(PeerChannel::Ucmm { link, .. }) => {
                link.close()?;
                p.control = Control::Close;
            }
            None => return Err(ClientError::NotConnected),
        }
        Ok(())
    }

    fn control_result(
        &mut self,
        i: usize,
        op: Control,
        result: Result<CanFrame, ClientError>,
    ) -> Result<(), ClientError> {
        let mac = self.peers[i].as_ref().ok_or(ClientError::NotConnected)?.mac;
        let bits = self.allocation(mac);
        // 02/01 reports that this server cannot provide the selected group.
        // Try another group without treating a known UCMM server as Group 2 Only.
        if matches!(op, Control::Open { .. })
            && result
                == Err(ClientError::Remote {
                    general: general_status::RESOURCE_UNAVAILABLE,
                    additional: additional_status::UNSPECIFIED,
                })
            && let Some(id) = self.peers[i].as_ref().and_then(|p| p.source)
        {
            let next = if id < DYNAMIC_GROUP3_SOURCE_COUNT {
                self.free_source(DYNAMIC_GROUP3_SOURCE_COUNT)
            } else {
                None
            };
            let p = self.peers[i].as_mut().ok_or(ClientError::NotConnected)?;
            let mut n = Self::originator(self.local, p.mac, next)?;
            n.on_time(self.now);
            p.source = next;
            p.flags.set(PeerFlags::OBSERVED_UCMM, true);
            p.channel = Some(PeerChannel::ucmm(n));
            p.control = Control::Open { retry: false };
            return Ok(());
        }
        let p = self.peers[i].as_mut().ok_or(ClientError::NotConnected)?;
        p.control = Control::Idle;
        if let Control::Open { retry } = op {
            return self.handle_open_result(i, retry, bits, result);
        }
        if op == (Control::Allocate { reconciled: false })
            && result
                == Err(ClientError::Remote {
                    general: general_status::ALREADY_IN_REQUESTED_MODE,
                    additional: additional_status::INVALID_RELEASE_CHOICE,
                })
        {
            // §3-5.2: previous allocation to this same allocator survived a lost response.
            match p.channel.as_mut().ok_or(ClientError::NotConnected)? {
                PeerChannel::Group2 { link, .. } => link.release()?,
                PeerChannel::Ucmm { link, .. } => link.explicit(Request {
                    service: service::RELEASE_MASTER_SLAVE,
                    path: path(class_id::DEVICENET, 1, None),
                    data: &[bits],
                })?,
            }
            p.control = Control::Reconcile;
            return Ok(());
        }
        result?;
        match op {
            Control::Allocate { .. } => {
                p.owned = if matches!(p.channel, Some(PeerChannel::Group2 { .. })) {
                    bits | connection::ALLOC_EXPLICIT
                } else {
                    bits
                };
                p.status = PeerStatus::Configuring;
                p.step = 0;
            }
            Control::SetAttribute => p.step += 1,
            Control::Heartbeat => {
                p.heartbeat_due(self.now);
                if let Some(proxy) = p.channel.as_mut().and_then(PeerChannel::proxy_mut) {
                    proxy.end_local_transaction();
                }
            }
            Control::Reconcile => return self.handle_reconcile_result(i, bits),
            Control::Release => {
                p.owned = 0;
                if let Some(PeerChannel::Ucmm { link, .. }) = p.channel.as_mut() {
                    link.close()?;
                    p.control = Control::Close;
                } else {
                    return Err(ClientError::NotConnected);
                }
            }
            Control::Close => return Err(ClientError::NotConnected),
            _ => {}
        }
        Ok(())
    }

    fn service_peer(&mut self, i: usize) -> Result<(), ClientError> {
        let Some(p) = self.peers[i].as_mut() else {
            return Ok(());
        };
        if let Some(result) = p.channel.as_mut().and_then(PeerChannel::result) {
            let op = p.control;
            self.control_result(i, op, result)?;
        }
        let Some(p) = self.peers[i].as_mut() else {
            return Ok(());
        };
        if p.flags.get(PeerFlags::APP_ACTIVE)
            && p.channel
                .as_ref()
                .and_then(PeerChannel::exchange)
                .is_some_and(ExplicitExchange::has_result)
        {
            p.flags.set(PeerFlags::APP_ACTIVE, false);
            if let Some(proxy) = p.channel.as_mut().and_then(PeerChannel::proxy_mut) {
                proxy.end_local_transaction();
            }
            if let Some(error) = p
                .channel
                .as_ref()
                .and_then(PeerChannel::exchange)
                .and_then(ExplicitExchange::transport_failure)
            {
                return Err(error);
            }
            p.heartbeat_due(self.now);
        }
        if p.channel
            .as_ref()
            .and_then(PeerChannel::proxy)
            .is_some_and(Group2Proxy::downstream_uncertain)
        {
            return Err(ClientError::Timeout);
        }
        if p.control != Control::Idle || p.flags.get(PeerFlags::APP_ACTIVE) {
            return Ok(());
        }
        if p.flags.get(PeerFlags::WANT_REMOVE) {
            if let Some(channel) = &mut p.channel {
                if channel.proxy().is_some_and(Group2Proxy::downstream_busy) {
                    return Ok(());
                }
                self.io.suspend_remote(p.mac);
                p.control = match channel {
                    PeerChannel::Group2 { link, proxy } => {
                        *proxy = None;
                        link.release()?;
                        Control::Release
                    }
                    PeerChannel::Ucmm { link, .. } if p.owned != 0 => {
                        link.explicit(Request {
                            service: service::RELEASE_MASTER_SLAVE,
                            path: path(class_id::DEVICENET, 1, None),
                            data: &[p.owned],
                        })?;
                        Control::Release
                    }
                    PeerChannel::Ucmm { link, .. } => {
                        link.close()?;
                        Control::Close
                    }
                };
            }
            return Ok(());
        }
        match p.status {
            PeerStatus::Offline | PeerStatus::Recovering if self.now >= p.due => self.begin(i),
            PeerStatus::Configuring => {
                if let Some((instance, attr, value)) = self.configuration(i) {
                    let p = self.peers[i].as_mut().ok_or(ClientError::NotConnected)?;
                    p.channel
                        .as_mut()
                        .ok_or(ClientError::NotConnected)?
                        .explicit(Request {
                            service: service::SET_ATTRIBUTE_SINGLE,
                            path: path(class_id::CONNECTION, instance, Some(attr)),
                            data: &value.to_le_bytes(),
                        })?;
                    p.control = Control::SetAttribute;
                } else {
                    self.configured(i)?;
                }
            }
            PeerStatus::OnlineGroup2 | PeerStatus::OnlineUcmm => {
                if self
                    .channels
                    .iter()
                    .flatten()
                    .filter(|cfg| cfg.remote == p.mac)
                    .any(|c| {
                        matches!(
                            self.io.status(p.mac, c.mode.kind()),
                            Some(IoStatus::TimedOut(_))
                        )
                    })
                {
                    return Err(ClientError::Timeout);
                }
                if self.now >= p.due {
                    if let Some(proxy) = p.channel.as_mut().and_then(PeerChannel::proxy_mut)
                        && proxy.begin_local_transaction().is_err()
                    {
                        return Ok(());
                    }
                    p.channel
                        .as_mut()
                        .ok_or(ClientError::NotConnected)?
                        .explicit(Request {
                            service: service::GET_ATTRIBUTE_SINGLE,
                            path: path(class_id::IDENTITY, 1, Some(attr::identity::VENDOR_ID)),
                            data: &[],
                        })?;
                    p.control = Control::Heartbeat;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn reclaim_peer(&mut self, i: usize) -> bool {
        let Some(p) = self.peers[i].as_ref() else {
            return true;
        };
        if !(p.flags.get(PeerFlags::WANT_REMOVE) && (!self.online || p.channel.is_none())) {
            return false;
        }
        let remote = p.mac;
        let mut busy = false;
        for slot in &mut self.channels {
            if let Some(cfg) = slot.filter(|cfg| cfg.remote == remote) {
                if matches!(
                    self.io.detach(remote, cfg.mode.kind()),
                    Err(IoError::Busy | IoError::Conflict)
                ) {
                    busy = true;
                } else {
                    *slot = None;
                }
            }
        }
        if busy {
            false
        } else {
            self.peers[i] = None;
            true
        }
    }

    fn progress(&mut self) {
        for i in 0..N {
            if self.reclaim_peer(i) {
                continue;
            }
            if self.online
                && let Err(err) = self.service_peer(i)
            {
                self.recover(i, err);
            }
            self.reclaim_peer(i);
        }
        self.select_wire();
    }

    fn node(&self, which: Producer) -> Option<&dyn Node> {
        match which {
            Producer::Network => Some(self.network.as_ref()?),
            Producer::Local => Some(&self.local_server),
            Producer::Io => Some(&self.io),
            Producer::Control(i) => Some(self.peers[i].as_ref()?.channel.as_ref()?.control_node()),
            Producer::Application(i) => match self.peers[i].as_ref()?.channel.as_ref()? {
                PeerChannel::Ucmm { exchange, .. } => Some(exchange),
                PeerChannel::Group2 { .. } => None,
            },
            Producer::Proxy(i) => self.peers[i]
                .as_ref()?
                .channel
                .as_ref()?
                .proxy()
                .map(|p| p as &dyn Node),
        }
    }

    fn node_mut(&mut self, which: Producer) -> Option<&mut dyn Node> {
        match which {
            Producer::Network => Some(self.network.as_mut()?),
            Producer::Local => Some(&mut self.local_server),
            Producer::Io => Some(&mut self.io),
            Producer::Control(i) => {
                Some(self.peers[i].as_mut()?.channel.as_mut()?.control_node_mut())
            }
            Producer::Application(i) => match self.peers[i].as_mut()?.channel.as_mut()? {
                PeerChannel::Ucmm { exchange, .. } => Some(exchange),
                PeerChannel::Group2 { .. } => None,
            },
            Producer::Proxy(i) => self.peers[i]
                .as_mut()?
                .channel
                .as_mut()?
                .proxy_mut()
                .map(|p| p as &mut dyn Node),
        }
    }

    fn select_wire(&mut self) {
        if self.wire.is_some() {
            return;
        }
        if let Some(frame) = self.network.as_ref().and_then(|n| n.pending_tx()).copied() {
            self.wire = Some((Producer::Network, frame));
            return;
        }
        if !self.online {
            return;
        }
        // Round-robin across independent producers. Keep the chosen frame pinned
        // until the CAN adapter returns its mailbox, even across timer/receive events.
        let producers = 2 + 3 * N;
        for offset in 0..producers {
            let index = (self.cursor + offset) % producers;
            let source = if index == 0 {
                Producer::Io
            } else if index == 1 {
                Producer::Local
            } else {
                let n = (index - 2) / 3;
                match (index - 2) % 3 {
                    0 => Producer::Control(n),
                    1 => Producer::Application(n),
                    _ => Producer::Proxy(n),
                }
            };
            if let Some(frame) = self.node(source).and_then(|n| n.pending_tx()).copied() {
                self.wire = Some((source, frame));
                self.cursor = (index + 1) % producers;
                break;
            }
        }
    }
}

fn path(class: u16, instance: u16, attribute: Option<u16>) -> ObjectPath {
    ObjectPath {
        class,
        instance,
        attribute,
    }
}

impl<
    const N: usize,
    const C: usize,
    const EXP_CAP: usize,
    const IO_CAP: usize,
    const T: usize,
    const ACK_CAP: usize,
> Node for Scanner<N, C, EXP_CAP, IO_CAP, T, ACK_CAP>
{
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if let Some(net) = &mut self.network
            && net.receive_duplicate(frame)?
        {
            let online = net.state() == devicenet_core::NetworkState::Online;
            if !online
                && self
                    .wire
                    .as_ref()
                    .is_some_and(|(owner, _)| *owner == Producer::Network)
                && net.pending_tx().is_none()
            {
                self.wire = None;
                self.generation = self.generation.wrapping_add(1);
            }
            self.transition_link(online);
            self.select_wire();
            return Ok(());
        }
        if !self.online {
            return Ok(());
        }
        // The controller originates these I/O connections. They describe its
        // extended status without claiming a third party owns the controller.
        self.local_server
            .set_status(self.io.extended_status() << identity_status::EXTENDED_SHIFT);
        if self.local_server.try_receive(frame)? {
            self.progress();
            return Ok(());
        }
        self.io.on_frame(frame)?;
        for p in self.peers.iter_mut().flatten() {
            if matches!(p.control, Control::Open { .. })
                && is_competing_open(self.local, p.mac, frame)
            {
                // §3-15.4.2: competing controller with a lower MAC takes precedence.
                p.flags.set(PeerFlags::CONTESTED, true);
            }
            match &mut p.channel {
                Some(PeerChannel::Ucmm { link, exchange }) => {
                    exchange.on_frame(frame)?;
                    link.on_frame(frame)?;
                }
                Some(PeerChannel::Group2 { link, proxy }) => {
                    if let Some(proxy) = proxy {
                        proxy.on_frame(frame)?;
                    }
                    link.on_frame(frame)?;
                }
                None => {}
            }
        }
        self.progress();
        Ok(())
    }

    fn on_time(&mut self, now: u64) {
        self.now = self.now.max(now);
        if let Some(net) = &mut self.network {
            net.on_time(self.now);
            let online = net.state() == devicenet_core::NetworkState::Online;
            self.transition_link(online);
            self.select_wire();
        }
        if !self.online {
            return;
        }
        self.io.on_time(self.now);
        self.local_server.on_time(self.now);
        for p in self.peers.iter_mut().flatten() {
            match &mut p.channel {
                Some(PeerChannel::Ucmm { link, exchange }) => {
                    exchange.on_time(self.now);
                    link.on_time(self.now);
                }
                Some(PeerChannel::Group2 { link, proxy }) => {
                    if let Some(proxy) = proxy {
                        proxy.on_time(self.now);
                    }
                    link.on_time(self.now);
                }
                None => {}
            }
        }
        self.progress();
    }

    fn next_deadline(&self) -> Option<u64> {
        let net = self
            .network
            .as_ref()
            .and_then(devicenet_core::NetworkAccess::next_deadline);
        if !self.online {
            return net;
        }
        let mut deadline = self
            .io
            .next_deadline()
            .into_iter()
            .chain(net)
            .chain(self.local_server.next_deadline())
            .min();
        for p in self.peers.iter().flatten() {
            let due = match p.status {
                PeerStatus::OnlineGroup2 | PeerStatus::OnlineUcmm
                    if p.control == Control::Idle
                        && !p.flags.get(PeerFlags::WANT_REMOVE)
                        && !p.flags.get(PeerFlags::APP_ACTIVE)
                        && !p
                            .channel
                            .as_ref()
                            .and_then(PeerChannel::proxy)
                            .is_some_and(Group2Proxy::downstream_busy) =>
                {
                    Some(p.due)
                }
                PeerStatus::Offline | PeerStatus::Recovering
                    if p.control == Control::Idle && !p.flags.get(PeerFlags::WANT_REMOVE) =>
                {
                    Some(p.due)
                }
                _ => None,
            };
            let (ex_dl, proxy_dl, link_dl) = match &p.channel {
                Some(PeerChannel::Ucmm { link, exchange }) => {
                    (exchange.next_deadline(), None, link.next_deadline())
                }
                Some(PeerChannel::Group2 { link, proxy }) => (
                    None,
                    proxy.as_ref().and_then(Node::next_deadline),
                    link.next_deadline(),
                ),
                None => (None, None, None),
            };
            deadline = deadline
                .into_iter()
                .chain(due)
                .chain(ex_dl)
                .chain(proxy_dl)
                .chain(link_dl)
                .min();
        }
        deadline
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        self.wire.as_ref().map(|(_, f)| f)
    }

    fn tx_result(&mut self, outcome: TxOutcome) {
        let Some((source, frame)) = self.wire else {
            return;
        };
        if let Some(n) = self.node_mut(source)
            && n.pending_tx() == Some(&frame)
        {
            n.tx_result(outcome);
        }
        if source == Producer::Local && self.local_server.take_reset() {
            self.reset_network();
            return;
        }
        if outcome == TxOutcome::Sent
            || self.node(source).and_then(Node::pending_tx) != Some(&frame)
        {
            self.wire = None;
            self.generation = self.generation.wrapping_add(1);
        }
        self.progress();
    }
}

impl<
    const N: usize,
    const C: usize,
    const EXP_CAP: usize,
    const IO_CAP: usize,
    const T: usize,
    const ACK_CAP: usize,
> TaggedNode for Scanner<N, C, EXP_CAP, IO_CAP, T, ACK_CAP>
{
    fn pending_transmission(&self) -> Option<(u32, &CanFrame)> {
        Self::pending_transmission(self)
    }

    fn complete_transmission(&mut self, token: u32, outcome: TxOutcome) -> bool {
        Self::complete_transmission(self, token, outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::IoMode;
    use core::mem::{MaybeUninit, size_of};

    fn mac(v: u8) -> MacId {
        MacId::new(v).unwrap()
    }

    fn send(node: &mut impl Node) -> CanFrame {
        let f = *node.pending_tx().unwrap();
        node.tx_result(TxOutcome::Sent);
        f
    }

    #[test]
    fn default_scanner_footprint_is_compact_for_mcu_targets() {
        let sz = size_of::<Scanner<4, 8, 128, 32, 2, 16>>();
        let peer_sz = size_of::<Option<Peer<128, 2>>>();
        let proxy_sz = size_of::<Option<Group2Proxy<2, 128>>>();
        let io_sz = size_of::<IoScanner<8, 32, 16>>();
        let local_sz = size_of::<crate::local::LocalServer>();
        let g2_sz = size_of::<crate::Group2Client<64, 16>>();
        let ucmm_sz = size_of::<crate::UcmmClient<64>>();
        assert!(g2_sz <= 512, "Group2Client<64,16>={g2_sz}");
        assert!(ucmm_sz <= 512, "UcmmClient<64>={ucmm_sz}");
        // Must stay comfortably below DN_SCANNER_STORAGE_BYTES (10,240 bytes)
        // and within <= 8.5 KiB on 64-bit.
        assert!(
            sz <= 8_704,
            "Scanner={sz} (Peer={peer_sz}, Proxy={proxy_sz}, Io={io_sz}, Local={local_sz}, Group2Client={g2_sz}, UcmmClient={ucmm_sz})"
        );
    }

    #[test]
    fn scanner_explicit_supports_fragmented_exchange_on_group2_and_ucmm() {
        let mut scanner = Scanner::<2, 0, 32, 0, 1, 0>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.add(mac(3), PeerConfig::default()).unwrap();
        scanner.set_link_state(LinkState::Online);

        // Drive MAC 2 (Group 2 Only) and MAC 3 (UCMM) discovery simultaneously.
        let mut ucmm_opened = false;
        let mut group2_allocated = false;
        let mut ucmm_req_id = 0u16;
        for _ in 0..32 {
            if scanner.status(mac(2)) == Some(PeerStatus::OnlineGroup2)
                && scanner.status(mac(3)) == Some(PeerStatus::OnlineUcmm)
            {
                break;
            }
            if let Some(frame) = scanner.pending_tx().copied() {
                scanner.tx_result(TxOutcome::Sent);
                if frame.id() == 0x781 && frame.data()[0] & 0x3f == 3 && !ucmm_opened {
                    ucmm_opened = true;
                    let src_id = u16::from(frame.data()[3] & 0x0f);
                    ucmm_req_id = 0x600 | (src_id << 6) | 1;
                    scanner
                        .on_frame(&CanFrame::new(0x743, &[1, 0xcb, 0, 4, 6, 0]).unwrap())
                        .unwrap();
                } else if frame.id() == 0x416 && frame.data()[1] == 0x4b && !group2_allocated {
                    group2_allocated = true;
                    scanner
                        .on_frame(&CanFrame::new(0x413, &[1, 0xcb, 0]).unwrap())
                        .unwrap();
                } else if frame.id() == ucmm_req_id && frame.data()[1] == 0x10 {
                    // UCMM EPR SetAttribute reply.
                    scanner
                        .on_frame(
                            &CanFrame::new(0x703, &[frame.data()[0] & 0x40 | 1, 0x90, 0xe8, 3])
                                .unwrap(),
                        )
                        .unwrap();
                } else if frame.id() == ucmm_req_id && frame.data()[1] == 0x0e {
                    // UCMM Heartbeat reply.
                    scanner
                        .on_frame(
                            &CanFrame::new(0x703, &[frame.data()[0] & 0x40 | 1, 0x8e, 1, 0])
                                .unwrap(),
                        )
                        .unwrap();
                } else if frame.id() == 0x414 && frame.data()[1] == 0x10 {
                    // Group 2 EPR SetAttribute reply.
                    scanner
                        .on_frame(&CanFrame::new(0x413, &[frame.data()[0], 0x90, 0xe8, 3]).unwrap())
                        .unwrap();
                }
            } else if let Some(dl) = scanner.next_deadline() {
                scanner.on_time(dl);
            } else {
                break;
            }
        }
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineGroup2));
        assert_eq!(scanner.status(mac(3)), Some(PeerStatus::OnlineUcmm));

        // Issue fragmented explicit read on Group 2 peer (MAC 2).
        scanner
            .explicit(
                mac(2),
                Request {
                    service: 0x0e,
                    path: path(1, 1, Some(7)),
                    data: &[],
                },
            )
            .unwrap();
        let g2_req = send(&mut scanner);
        assert_eq!(g2_req.id(), 0x414);
        let hdr = g2_req.data()[0];
        scanner
            .on_frame(&CanFrame::new(0x413, &[hdr | 0x80, 0x00, 0x8e, 1, 2, 3, 4, 5]).unwrap())
            .unwrap();
        assert_eq!(send(&mut scanner).data(), &[hdr | 0x80, 0xc0, 0]);
        scanner
            .on_frame(&CanFrame::new(0x413, &[hdr | 0x80, 0x81, 6, 7, 8]).unwrap())
            .unwrap();
        assert_eq!(send(&mut scanner).data(), &[hdr | 0x80, 0xc1, 0]);

        assert_eq!(scanner.peek_response_len(mac(2)), Some(8));
        let mut tiny = [0u8; 4];
        assert_eq!(
            scanner.take_response(mac(2), &mut tiny),
            Err(ScannerError::TooSmall)
        );
        let mut out = [0u8; 16];
        assert_eq!(scanner.take_response(mac(2), &mut out), Ok(Some(8)));
        assert_eq!(&out[..8], &[1, 2, 3, 4, 5, 6, 7, 8]);

        // Issue unfragmented explicit read on UCMM peer (MAC 3).
        scanner
            .explicit(
                mac(3),
                Request {
                    service: 0x0e,
                    path: path(1, 1, Some(1)),
                    data: &[],
                },
            )
            .unwrap();
        let ucmm_req = send(&mut scanner);
        assert_eq!(ucmm_req.id(), ucmm_req_id);
        scanner
            .on_frame(
                &CanFrame::new(0x703, &[ucmm_req.data()[0] & 0x40 | 1, 0x8e, 0x34, 0x12]).unwrap(),
            )
            .unwrap();
        assert_eq!(scanner.take_response(mac(3), &mut out), Ok(Some(2)));
        assert_eq!(&out[..2], &[0x34, 0x12]);
    }

    #[test]
    fn init_in_place_and_tagged_node_token_invalidation() {
        let mut slot = MaybeUninit::<Scanner<2, 2, 64, 16, 2, 0>>::uninit();
        let scanner = Scanner::init_in_place(&mut slot, mac(3));
        scanner.start_network(0x1234, 0x0102_0304);
        let (t0, f0) = TaggedNode::pending_transmission(scanner).unwrap();
        assert_eq!(f0.id(), 0x41f);
        assert!(!TaggedNode::complete_transmission(
            scanner,
            t0.wrapping_add(1),
            TxOutcome::Sent
        ));
        scanner.bus_off();
        assert!(!TaggedNode::complete_transmission(
            scanner,
            t0,
            TxOutcome::Sent
        ));
        scanner.reset_network();
        let (t1, _) = TaggedNode::pending_transmission(scanner).unwrap();
        assert_ne!(t1, t0);
        assert!(TaggedNode::complete_transmission(
            scanner,
            t1,
            TxOutcome::Sent
        ));
    }

    #[test]
    fn group2_reconcile_0b_02_immediately_reallocates_after_release() {
        // Vol. 3 Ed. 1.16 §3-5.2: 0x0B/0x02 during Group 2 Allocate releases
        // prior ownership and immediately issues a fresh Allocate without
        // waiting a retry_ms recovery interval.
        let mut scanner = Scanner::<1, 1, 32, 8, 1, 0>::new(mac(1));
        scanner
            .add(
                mac(2),
                PeerConfig {
                    retry_ms: 5_000,
                    heartbeat_ms: 500,
                },
            )
            .unwrap();
        scanner
            .configure_io(IoChannelConfig {
                remote: mac(2),
                mode: IoMode::Poll,
                input_size: 2,
                output_size: 2,
                interval_ms: 50,
                inhibit_ms: 0,
                reply_timeout_ms: 50,
                input_watchdog_ms: 0,
                ack_retries: 0,
            })
            .unwrap();
        scanner.set_link_state(LinkState::Online);

        // Two unanswered UCMM Opens -> Group 2 Allocate.
        let open0 = send(&mut scanner);
        assert_eq!(open0.id(), 0x781);
        scanner.on_time(1_000);
        let open1 = send(&mut scanner);
        assert_eq!(open1.id(), 0x781);
        scanner.on_time(2_000);

        let alloc1 = send(&mut scanner);
        assert_eq!(
            alloc1,
            CanFrame::new(0x416, &[1, 0x4b, 3, 1, 3, 1]).unwrap()
        );
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Allocating));

        // Target replies 0x0B / 0x02 (Already In Requested Mode).
        scanner
            .on_frame(&CanFrame::new(0x413, &[1, 0x94, 0x0b, 0x02]).unwrap())
            .unwrap();

        // Scanner immediately sends Release on Group 2 Port 6.
        let release = send(&mut scanner);
        assert_eq!(release.id(), 0x416);
        assert_eq!(&release.data()[1..], &[0x4c, 3, 1, 3]);

        // Release succeeds -> Scanner immediately sends fresh Allocate at t=2000 (no 5000ms wait!).
        scanner
            .on_frame(&CanFrame::new(0x413, &[release.data()[0], 0xcc]).unwrap())
            .unwrap();
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Allocating));
        let alloc2 = send(&mut scanner);
        assert_eq!(
            alloc2,
            CanFrame::new(0x416, &[1, 0x4b, 3, 1, 3, 1]).unwrap()
        );

        // Second Allocate succeeds -> moves directly to Configuring.
        scanner
            .on_frame(&CanFrame::new(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Configuring));
    }

    #[test]
    fn remove_immediately_reclaims_peer_slot_and_clears_deadline_after_release() {
        let mut scanner = Scanner::<1, 0, 32, 0, 1, 0>::new(mac(1));
        let cfg = PeerConfig {
            retry_ms: 5_000,
            heartbeat_ms: 500,
        };
        scanner.add(mac(2), cfg).unwrap();
        scanner.set_link_state(LinkState::Online);

        // Two unanswered UCMM Opens -> Group 2 Allocate -> SetAttribute (EPR) -> OnlineGroup2.
        let _ = send(&mut scanner);
        scanner.on_time(1_000);
        let _ = send(&mut scanner);
        scanner.on_time(2_000);
        let _ = send(&mut scanner);
        scanner
            .on_frame(&CanFrame::new(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        let set_epr = send(&mut scanner);
        scanner
            .on_frame(&CanFrame::new(0x413, &[set_epr.data()[0], 0x90, 0xf4, 1]).unwrap())
            .unwrap();
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineGroup2));

        // Remove MAC 2 -> sends Release, then receives 0xCC.
        scanner.remove(mac(2)).unwrap();
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Removing));
        let release = send(&mut scanner);
        assert_eq!(release.id(), 0x416);
        assert_eq!(&release.data()[1..], &[0x4c, 3, 1, 1]);

        scanner
            .on_frame(&CanFrame::new(0x413, &[release.data()[0], 0xcc]).unwrap())
            .unwrap();

        // Slot must be reclaimed immediately without waiting retry_ms.
        assert_eq!(scanner.status(mac(2)), None);
        assert_eq!(scanner.next_deadline(), None);
        assert_eq!(scanner.add(mac(3), cfg), Ok(()));
    }
}
