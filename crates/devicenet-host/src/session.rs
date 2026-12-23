//! Buffer-free Group 2 and UCMM control-plane sessions shared by standalone clients and `Scanner`.

use crate::admission::{close_request, open_request, parse_open_instance};
use crate::explicit::ExchangeRoute;
use crate::transaction::{
    RetryPolicy, Transaction, decode_format, encode_request_frame, matches_explicit,
    parse_remote_error,
};
use crate::{ClientError, MessageBodyFormat, u16_to_u8};
use devicenet_core::protocol::{
    AllocationChoice, additional_status, alloc_status,
    can_id::{self, Group2Message},
    class_id,
    fragment::{EXPLICIT_FRAG_BIT, EXPLICIT_XID_BIT},
    general_status, service,
};
use devicenet_core::{
    CanFrame, CanId, ExplicitGroup, ExplicitRoute, MacId, Node, PendingTx, ReceiveBusy, Request,
    TxCompletion, TxOutcome, TxToken,
};

const DEVICENET_CLASS_U8: u8 = u16_to_u8(class_id::DEVICENET);
const ZERO_MAC: MacId = MacId::new(0).expect("MAC ID 0 is valid");
const TOKEN_MASK: u32 = 0x3FFF_FFFF;

// These lean explicit transactions are used only by the scanner control
// plane. Application requests use ExplicitExchange and have arbitrary data.
// Vol. 3 §§3-5.1.4, 3-5.3.4: on an existing connection the Allocate
// format byte is ignored, but it is still present. Release carries no data.
// The heartbeat reads the Identity Vendor ID (UINT, Vol. 1 §5A-2.3.1.1).
fn validate_control_reply(svc: u8, data: &[u8]) -> Result<(), ClientError> {
    match (svc, data) {
        (service::ALLOCATE_MASTER_SLAVE, [_, _, _])
        | (service::RELEASE_MASTER_SLAVE, [_, _])
        | (service::GET_ATTRIBUTE_SINGLE, [_, _, _, _]) => Ok(()),
        _ => Err(ClientError::MalformedResponse),
    }
}

pub(crate) const fn tag_token(tag: u8, token: TxToken) -> TxToken {
    TxToken::from_raw(((tag as u32) << 30) | (token.raw() & TOKEN_MASK))
}

pub(crate) const fn token_tag(token: TxToken) -> u8 {
    // Shift by 30 bits leaves only 2 bits (`0..=3`), fitting losslessly in `u8`.
    (token.raw() >> 30) as u8
}

pub(crate) const fn matches_tagged_token(supplied: TxToken, tag: u8, expected: TxToken) -> bool {
    (supplied.raw() >> 30) == (tag as u32)
        && (supplied.raw() & TOKEN_MASK) == (expected.raw() & TOKEN_MASK)
}

/// Lifecycle state of a [`crate::Group2Client`] session.
#[must_use]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Group2State {
    /// Waiting for the Group 2 Allocate Master/Slave reply.
    Allocating,
    /// Predefined connections are allocated; Poll EPR must be configured before polling.
    ConfiguringPoll,
    /// Explicit traffic is ready. If allocated, the Poll connection is configured.
    Ready,
    /// Operation outcome or remote ownership is unknown; release or requalify the node.
    Uncertain,
    /// Session is closed or link admission was lost.
    Closed,
}

/// Lifecycle state of a [`crate::UcmmClient`] dynamic explicit connection.
#[must_use]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UcmmState {
    /// Waiting for the UCMM Open reply.
    Opening,
    /// Dynamic explicit connection is open and ready for requests.
    Open,
    /// Waiting for the UCMM Close reply.
    Closing,
    /// No further application transactions are permitted. When the instance
    /// is known, the caller can still request a Close.
    Uncertain,
    /// Connection is closed or link admission was lost.
    Closed,
}

/// Message group and local source identifier requested when opening a dynamic UCMM session.
///
/// Group 2 obtains both dynamic identifiers from the responder and therefore carries no
/// caller-chosen `source_id` (`DeviceNet` Vol. 3 Ed. 1.16 §2-7.2.1).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UcmmGroupSpec {
    /// Message Group 1 (`source_id` in `0..=15`).
    Group1 {
        /// Local Group 1 producer message identifier.
        source_id: u8,
    },
    /// Message Group 2 (both identifiers assigned by responder).
    Group2,
    /// Message Group 3 (`source_id` in `0..=4`).
    Group3 {
        /// Local Group 3 producer message identifier.
        source_id: u8,
    },
}

impl UcmmGroupSpec {
    pub(crate) const fn into_group_and_source(self) -> Result<(ExplicitGroup, u8), ClientError> {
        let (group, source_id) = match self {
            Self::Group1 { source_id } => (ExplicitGroup::One, source_id),
            Self::Group2 => (ExplicitGroup::Two, 0),
            Self::Group3 { source_id } => (ExplicitGroup::Three, source_id),
        };
        if source_id > group.max_id() {
            return Err(ClientError::InvalidRequest);
        }
        Ok((group, source_id))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Group2Op {
    Allocate,
    Release,
    Explicit(u8),
}

impl Group2Op {
    const fn response_service(self) -> u8 {
        match self {
            Self::Allocate => service::UCMM_OPEN_REPLY,
            Self::Release => service::UCMM_CLOSE_REPLY,
            Self::Explicit(s) => s | service::REPLY_BIT,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Group2MgmtReply {
    Allocated {
        format: MessageBodyFormat,
        raw_format: u8,
    },
    Released,
    Explicit,
}

/// Lean Group 2 predefined control-plane session (no explicit/Poll body buffers).
pub(crate) struct Group2Session {
    local: MacId,
    remote: MacId,
    format: MessageBodyFormat,
    allocation: AllocationChoice,
    state: Group2State,
    next_xid: u8,
    now_ms: u64,
    tx_token: TxToken,
    tx: Option<Transaction<Group2Op>>,
    result: Option<Result<Group2MgmtReply, ClientError>>,
}

impl Group2Session {
    pub(crate) const PLACEHOLDER: Self = Self {
        local: ZERO_MAC,
        remote: ZERO_MAC,
        format: MessageBodyFormat::EightEight,
        allocation: AllocationChoice::EMPTY,
        state: Group2State::Closed,
        next_xid: 0,
        now_ms: 0,
        tx_token: TxToken::from_raw(0),
        tx: None,
        result: None,
    };

    #[inline]
    pub(crate) const fn attach(
        local: MacId,
        remote: MacId,
        format: MessageBodyFormat,
    ) -> Result<Self, ClientError> {
        if local.get() == remote.get() {
            return Err(ClientError::InvalidAddress);
        }
        Ok(Self {
            local,
            remote,
            format,
            allocation: AllocationChoice::EXPLICIT.union(AllocationChoice::POLL),
            state: Group2State::Ready,
            next_xid: 0,
            now_ms: 0,
            tx_token: TxToken::from_raw(0),
            tx: None,
            result: None,
        })
    }

    #[inline]
    pub(crate) fn allocate_default(proof: crate::Group2Prequalified) -> Self {
        let (local, remote) = proof.into_parts();
        let allocation = AllocationChoice::EXPLICIT.union(AllocationChoice::POLL);
        Self::allocating(local, remote, allocation)
    }

    #[inline]
    pub(crate) fn allocate_set(
        local: MacId,
        remote: MacId,
        allocation: AllocationChoice,
    ) -> Result<Self, ClientError> {
        // Vol. 3 §3-5.2: COS and Cyclic are exclusive. ACK suppression
        // modifies one of these choices and is invalid by itself.
        if !allocation.contains(AllocationChoice::EXPLICIT)
            || allocation.contains(AllocationChoice::EVENT_MASK)
            || (allocation.contains(AllocationChoice::ACK_SUPPRESS)
                && !allocation.intersects(AllocationChoice::EVENT_MASK))
        {
            return Err(ClientError::InvalidRequest);
        }
        if local == remote {
            return Err(ClientError::InvalidAddress);
        }
        Ok(Self::allocating(local, remote, allocation))
    }

    fn allocating(local: MacId, remote: MacId, allocation: AllocationChoice) -> Self {
        let frame = CanFrame::from_array(
            Group2Message::UnconnectedRequest.can_id(remote),
            [
                local.get(),
                service::ALLOCATE_MASTER_SLAVE,
                DEVICENET_CLASS_U8,
                1,
                allocation.bits(),
                local.get(),
            ],
        );
        let token = TxToken::from_raw(1);
        Self {
            local,
            remote,
            format: MessageBodyFormat::EightEight,
            allocation,
            state: Group2State::Allocating,
            next_xid: EXPLICIT_XID_BIT,
            now_ms: 0,
            tx_token: token,
            tx: Some(Transaction::new(Group2Op::Allocate, frame, token)),
            result: None,
        }
    }

    pub(crate) const fn local(&self) -> MacId {
        self.local
    }

    pub(crate) const fn remote(&self) -> MacId {
        self.remote
    }

    pub(crate) const fn format(&self) -> MessageBodyFormat {
        self.format
    }

    pub(crate) const fn allocation(&self) -> AllocationChoice {
        self.allocation
    }

    pub(crate) const fn state(&self) -> Group2State {
        self.state
    }

    pub(crate) const fn set_state(&mut self, state: Group2State) {
        self.state = state;
    }

    pub(crate) const fn now_ms(&self) -> u64 {
        self.now_ms
    }

    pub(crate) const fn is_busy(&self) -> bool {
        self.tx.is_some() || self.result.is_some()
    }

    pub(crate) const fn has_result(&self) -> bool {
        self.result.is_some()
    }

    pub(crate) fn take_result(&mut self) -> Option<Result<Group2MgmtReply, ClientError>> {
        self.result.take()
    }

    pub(crate) fn explicit(&mut self, request: Request<'_>) -> Result<(), ClientError> {
        if self.is_busy() {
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
            Group2Message::ExplicitRequest.can_id(self.remote),
            self.local.get() | self.next_xid,
            request,
        )?;
        self.next_xid ^= EXPLICIT_XID_BIT;
        self.tx_token = self.tx_token.next();
        self.tx = Some(Transaction::new(
            Group2Op::Explicit(request.service),
            frame,
            self.tx_token,
        ));
        Ok(())
    }

    pub(crate) fn release(&mut self) -> Result<(), ClientError> {
        if self.is_busy() {
            return Err(ClientError::Busy);
        }
        if self.state == Group2State::Closed {
            return Err(ClientError::NotConnected);
        }
        let frame = CanFrame::from_array(
            Group2Message::UnconnectedRequest.can_id(self.remote),
            [
                self.local.get() | self.next_xid,
                service::RELEASE_MASTER_SLAVE,
                DEVICENET_CLASS_U8,
                1,
                // Vol. 3 Ed. 1.16 Table 3-5.5: reserved bit 6 (ACK_SUPPRESS) shall be zero on 0x4C.
                self.allocation.release_bits(),
            ],
        );
        self.next_xid ^= EXPLICIT_XID_BIT;
        self.tx_token = self.tx_token.next();
        self.tx = Some(Transaction::new(Group2Op::Release, frame, self.tx_token));
        Ok(())
    }

    /// Commit the XID only after encoding and staging succeed. A locally
    /// rejected request must not reuse the last on-wire XID (§2-7.1.1).
    pub(crate) fn start_exchange(
        &mut self,
        start: impl FnOnce(ExchangeRoute) -> Result<(), ClientError>,
    ) -> Result<(), ClientError> {
        if self.is_busy() {
            return Err(ClientError::Busy);
        }
        if !matches!(
            self.state,
            Group2State::Ready | Group2State::ConfiguringPoll
        ) {
            return Err(ClientError::NotConnected);
        }
        let header = self.local.get() | self.next_xid;
        start(ExchangeRoute::new(
            ExplicitRoute::new(Group2Message::ExplicitRequest.can_id(self.remote), header),
            ExplicitRoute::new(Group2Message::ExplicitResponse.can_id(self.remote), header),
            self.format,
        ))?;
        self.next_xid ^= EXPLICIT_XID_BIT;
        Ok(())
    }

    pub(crate) fn link_lost(&mut self) {
        self.tx_token = self.tx_token.next();
        if self.tx.take().is_some() {
            self.result = Some(Err(ClientError::LinkLost));
        }
        self.state = Group2State::Closed;
    }

    fn finish(&mut self, frame: CanFrame) {
        let Some(tx) = self.tx.take() else {
            return;
        };
        let data = frame.data();
        let outcome = match data {
            [header, ..] if header & EXPLICIT_FRAG_BIT != 0 => {
                self.state = Group2State::Uncertain;
                Err(ClientError::FragmentedResponse)
            }
            &[_, s, general, additional] if s == service::ERROR_RESPONSE => {
                match tx.operation {
                    Group2Op::Allocate => {
                        // §3-5.2: Already In Requested Mode for this allocator
                        // can follow a lost success. Other rejections grant no ownership.
                        self.state = if (general, additional)
                            == (
                                general_status::ALREADY_IN_REQUESTED_MODE,
                                alloc_status::ALREADY_ALLOCATED,
                            ) {
                            Group2State::Uncertain
                        } else {
                            Group2State::Closed
                        };
                    }
                    Group2Op::Release => self.state = Group2State::Uncertain,
                    Group2Op::Explicit(_) => {}
                }
                Err(parse_remote_error(general, additional))
            }
            _ => match tx.operation {
                Group2Op::Allocate => {
                    self.state = Group2State::Uncertain;
                    match data {
                        &[_, _, raw_format] => decode_format(raw_format).map(|format| {
                            self.format = format;
                            self.state = if self.allocation.contains(AllocationChoice::POLL) {
                                Group2State::ConfiguringPoll
                            } else {
                                Group2State::Ready
                            };
                            Group2MgmtReply::Allocated { format, raw_format }
                        }),
                        _ => Err(ClientError::MalformedResponse),
                    }
                }
                Group2Op::Release if data.len() == 2 => {
                    self.state = Group2State::Closed;
                    Ok(Group2MgmtReply::Released)
                }
                Group2Op::Explicit(svc) => {
                    validate_control_reply(svc, data).map(|()| Group2MgmtReply::Explicit)
                }
                Group2Op::Release => {
                    self.state = Group2State::Uncertain;
                    Err(ClientError::MalformedResponse)
                }
            },
        };
        self.result = Some(outcome);
    }
}

impl Node for Group2Session {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let Some(tx) = &mut self.tx else {
            return Ok(());
        };
        let Some(&tx_header) = tx.frame.data().first() else {
            return Ok(());
        };
        if matches_explicit(
            frame,
            Group2Message::ExplicitResponse.can_id(self.remote),
            tx_header,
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
        let policy = if tx.operation == Group2Op::Allocate {
            RetryPolicy::Once
        } else {
            RetryPolicy::Never
        };
        if tx.timed_out(self.now_ms, policy, &mut self.tx_token) {
            self.tx = None;
            self.state = Group2State::Uncertain;
            self.result = Some(Err(ClientError::Timeout));
        }
    }

    fn next_deadline(&self) -> Option<u64> {
        self.tx.as_ref()?.deadline()
    }

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        self.tx.as_ref()?.pending_tx()
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        let Some(tx) = &mut self.tx else {
            return TxCompletion::Stale;
        };
        let (completion, late) = tx.complete_tx(token, self.now_ms, outcome, &mut self.tx_token);
        if let Some(reply) = late {
            self.finish(reply);
        }
        completion
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum UcmmOp {
    Open,
    Close,
    Explicit(u8),
}

impl UcmmOp {
    const fn response_service(self) -> u8 {
        match self {
            Self::Open => service::UCMM_OPEN_REPLY,
            Self::Close => service::UCMM_CLOSE_REPLY,
            Self::Explicit(s) => s | service::REPLY_BIT,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum UcmmMgmtReply {
    Opened {
        format: MessageBodyFormat,
        instance: u16,
        raw: [u8; 4],
    },
    Closed {
        instance: u16,
    },
    Explicit,
}

/// Lean dynamic UCMM control-plane session (no explicit body buffers).
pub(crate) struct UcmmSession {
    local: MacId,
    remote: MacId,
    source_id: u8,
    group: ExplicitGroup,
    state: UcmmState,
    instance: Option<u16>,
    format: MessageBodyFormat,
    response_id: Option<CanId>,
    next_xid: u8,
    open_retry: RetryPolicy,
    now_ms: u64,
    tx_token: TxToken,
    tx: Option<Transaction<UcmmOp>>,
    result: Option<Result<UcmmMgmtReply, ClientError>>,
}

impl UcmmSession {
    pub(crate) const PLACEHOLDER: Self = Self {
        local: ZERO_MAC,
        remote: ZERO_MAC,
        source_id: 0,
        group: ExplicitGroup::Three,
        state: UcmmState::Closed,
        instance: None,
        format: MessageBodyFormat::SixteenSixteen,
        response_id: None,
        next_xid: 0,
        open_retry: RetryPolicy::Never,
        now_ms: 0,
        tx_token: TxToken::from_raw(0),
        tx: None,
        result: None,
    };

    #[inline]
    pub(crate) fn open(
        local: MacId,
        remote: MacId,
        spec: UcmmGroupSpec,
    ) -> Result<Self, ClientError> {
        Self::open_with_retry(local, remote, spec, RetryPolicy::Once)
    }

    #[inline]
    pub(crate) fn open_no_retry(
        local: MacId,
        remote: MacId,
        spec: UcmmGroupSpec,
    ) -> Result<Self, ClientError> {
        Self::open_with_retry(local, remote, spec, RetryPolicy::Never)
    }

    #[inline]
    fn open_with_retry(
        local: MacId,
        remote: MacId,
        spec: UcmmGroupSpec,
        open_retry: RetryPolicy,
    ) -> Result<Self, ClientError> {
        if local == remote {
            return Err(ClientError::InvalidAddress);
        }
        let (group, source_id) = spec.into_group_and_source()?;
        let token = TxToken::from_raw(1);
        Ok(Self {
            local,
            remote,
            source_id,
            group,
            state: UcmmState::Opening,
            instance: None,
            format: MessageBodyFormat::SixteenSixteen,
            response_id: None,
            next_xid: EXPLICIT_XID_BIT,
            open_retry,
            now_ms: 0,
            tx_token: token,
            tx: Some(Transaction::new(
                UcmmOp::Open,
                open_request(local, remote, group, source_id),
                token,
            )),
            result: None,
        })
    }

    pub(crate) const fn local(&self) -> MacId {
        self.local
    }

    pub(crate) const fn remote(&self) -> MacId {
        self.remote
    }

    pub(crate) const fn source_id(&self) -> u8 {
        self.source_id
    }

    pub(crate) const fn group(&self) -> ExplicitGroup {
        self.group
    }

    pub(crate) const fn state(&self) -> UcmmState {
        self.state
    }

    pub(crate) const fn set_uncertain(&mut self) {
        self.state = UcmmState::Uncertain;
    }

    pub(crate) const fn instance(&self) -> Option<u16> {
        self.instance
    }

    pub(crate) const fn format(&self) -> MessageBodyFormat {
        self.format
    }

    pub(crate) const fn now_ms(&self) -> u64 {
        self.now_ms
    }

    pub(crate) const fn is_busy(&self) -> bool {
        self.tx.is_some() || self.result.is_some()
    }

    pub(crate) const fn has_result(&self) -> bool {
        self.result.is_some()
    }

    pub(crate) fn take_result(&mut self) -> Option<Result<UcmmMgmtReply, ClientError>> {
        self.result.take()
    }

    pub(crate) fn explicit(&mut self, request: Request<'_>) -> Result<(), ClientError> {
        if self.is_busy() {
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
        self.tx_token = self.tx_token.next();
        self.tx = Some(Transaction::new(
            UcmmOp::Explicit(request.service),
            frame,
            self.tx_token,
        ));
        Ok(())
    }

    pub(crate) fn close(&mut self) -> Result<(), ClientError> {
        if self.is_busy() {
            return Err(ClientError::Busy);
        }
        if !matches!(self.state, UcmmState::Open | UcmmState::Uncertain) {
            return Err(ClientError::NotConnected);
        }
        let instance = self.instance.ok_or(ClientError::NotConnected)?;
        let frame = close_request(self.local, self.remote, self.next_xid, instance);
        self.next_xid ^= EXPLICIT_XID_BIT;
        self.tx_token = self.tx_token.next();
        self.tx = Some(Transaction::new(UcmmOp::Close, frame, self.tx_token));
        self.state = UcmmState::Closing;
        Ok(())
    }

    pub(crate) fn start_exchange(
        &mut self,
        start: impl FnOnce(ExchangeRoute) -> Result<(), ClientError>,
    ) -> Result<(), ClientError> {
        if self.is_busy() {
            return Err(ClientError::Busy);
        }
        if self.state != UcmmState::Open {
            return Err(ClientError::NotConnected);
        }
        let response_id = self.response_id.ok_or(ClientError::NotConnected)?;
        let request_id = self
            .group
            .identifier(self.local, self.remote, self.source_id)
            .ok_or(ClientError::InvalidRequest)?;
        let xid = self.next_xid;
        let route = ExchangeRoute::new(
            ExplicitRoute::new(
                request_id,
                self.group.request_mac(self.local, self.remote).get() | xid,
            ),
            ExplicitRoute::new(response_id, self.local.get() | xid),
            self.format,
        );
        start(route)?;
        self.next_xid ^= EXPLICIT_XID_BIT;
        Ok(())
    }

    pub(crate) fn link_lost(&mut self) {
        self.tx_token = self.tx_token.next();
        if self.tx.take().is_some() {
            self.result = Some(Err(ClientError::LinkLost));
        }
        self.state = UcmmState::Closed;
    }

    fn accept_open(&mut self, data: &[u8]) -> Result<UcmmMgmtReply, ClientError> {
        self.state = UcmmState::Uncertain;
        let &[_, _, format_byte, ids, lo, hi] = data else {
            return Err(ClientError::MalformedResponse);
        };
        let instance = parse_open_instance(lo, hi).ok_or(ClientError::MalformedResponse)?;
        // Record the remote instance before further checks so it can still be closed on error.
        self.instance = Some(instance);
        let format = decode_format(format_byte)?;
        let remote_source = ids & can_id::GROUP3_SOURCE_MASK;
        if remote_source > self.group.max_id() {
            return Err(ClientError::MalformedResponse);
        }
        let group2_dest = if self.group == ExplicitGroup::Two {
            let dest = ids >> can_id::UCMM_GROUP_SHIFT;
            if dest > self.group.max_id() || dest == remote_source {
                return Err(ClientError::MalformedResponse);
            }
            Some(dest)
        } else {
            None
        };
        let response_id = self
            .group
            .identifier(self.remote, self.remote, remote_source)
            .ok_or(ClientError::MalformedResponse)?;
        self.format = format;
        if let Some(dest) = group2_dest {
            self.source_id = dest;
        }
        self.response_id = Some(response_id);
        self.state = UcmmState::Open;
        Ok(UcmmMgmtReply::Opened {
            format,
            instance,
            raw: [format_byte, ids, lo, hi],
        })
    }

    fn finish(&mut self, frame: CanFrame) {
        let Some(tx) = self.tx.take() else {
            return;
        };
        let data = frame.data();
        let outcome = match data {
            [header, ..] if header & EXPLICIT_FRAG_BIT != 0 => {
                self.state = UcmmState::Uncertain;
                Err(ClientError::FragmentedResponse)
            }
            &[_, s, general, additional] if s == service::ERROR_RESPONSE => {
                match tx.operation {
                    UcmmOp::Open => self.state = UcmmState::Closed,
                    UcmmOp::Close
                        if general == general_status::OBJECT_DOES_NOT_EXIST
                            && additional == additional_status::NONE =>
                    {
                        self.instance = None;
                        self.state = UcmmState::Closed;
                    }
                    UcmmOp::Close => self.state = UcmmState::Uncertain,
                    UcmmOp::Explicit(_) => {}
                }
                Err(parse_remote_error(general, additional))
            }
            _ => match tx.operation {
                UcmmOp::Open => self.accept_open(data),
                UcmmOp::Explicit(svc) => {
                    validate_control_reply(svc, data).map(|()| UcmmMgmtReply::Explicit)
                }
                UcmmOp::Close if data.len() == 2 => {
                    let instance = self.instance.take().unwrap_or(0);
                    self.state = UcmmState::Closed;
                    Ok(UcmmMgmtReply::Closed { instance })
                }
                UcmmOp::Close => {
                    self.state = UcmmState::Uncertain;
                    Err(ClientError::MalformedResponse)
                }
            },
        };
        self.result = Some(outcome);
    }
}

impl Node for UcmmSession {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let Some(tx) = &mut self.tx else {
            return Ok(());
        };
        let id = match tx.operation {
            UcmmOp::Open | UcmmOp::Close => can_id::ucmm_response_id(self.remote),
            UcmmOp::Explicit(_) => {
                let Some(id) = self.response_id else {
                    return Ok(());
                };
                id
            }
        };
        let Some(&tx_header) = tx.frame.data().first() else {
            return Ok(());
        };
        // Group 3 uses each producer's MAC in the CAN ID and the consumer's
        // in the header; only the transaction ID is echoed (Vol. 3 §2-7.1.1).
        let header = self.local.get() | (tx_header & EXPLICIT_XID_BIT);
        if matches_explicit(frame, id, header, tx.operation.response_service())
            && let Some(reply) = tx.receive(*frame)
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
        let policy = if tx.operation == UcmmOp::Open {
            self.open_retry
        } else {
            RetryPolicy::Never
        };
        if tx.timed_out(self.now_ms, policy, &mut self.tx_token) {
            self.tx = None;
            self.state = UcmmState::Uncertain;
            self.result = Some(Err(ClientError::Timeout));
        }
    }

    fn next_deadline(&self) -> Option<u64> {
        self.tx.as_ref()?.deadline()
    }

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        self.tx.as_ref()?.pending_tx()
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        let Some(tx) = &mut self.tx else {
            return TxCompletion::Stale;
        };
        let (completion, late) = tx.complete_tx(token, self.now_ms, outcome, &mut self.tx_token);
        if let Some(reply) = late {
            self.finish(reply);
        }
        completion
    }
}
