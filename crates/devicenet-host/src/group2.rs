//! Connected transactions on the predefined explicit and Poll connections,
//! including built-in explicit and Poll I/O fragmentation (Vol. 3 §2-9.2, §2-9.3).

use crate::transaction::{Transaction, decode_format, matches_explicit};
use crate::{ClientError, ClientResponse, ExplicitExchange, ExplicitRoute, MessageBodyFormat};
use core::fmt;
use devicenet_core::{
    CanFrame, IoFragmenter, IoReassembly, MacId, Node, ObjectPath, ReceiveBusy, Request, TxOutcome,
    protocol::{
        additional_status, attr, can_id, class_id, connection,
        fragment::{EXPLICIT_FRAG_BIT, EXPLICIT_XID_BIT},
        general_status, service,
    },
};

const DEVICENET_CLASS_U8: u8 = {
    assert!(
        class_id::DEVICENET <= u8::MAX as u16,
        "DeviceNet class ID fits u8"
    );
    class_id::DEVICENET as u8
};

/// Lifecycle state of a [`Group2Client`] session.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Group2State {
    /// Waiting for the Group 2 Allocate Master/Slave reply.
    Allocating,
    /// Predefined connections are allocated; Poll EPR must be configured before polling.
    ConfiguringPoll,
    /// Explicit and Poll connections are ready for normal traffic.
    Ready,
    /// Operation outcome or remote ownership is unknown; release or requalify the node.
    Uncertain,
    /// Session is closed or link admission was lost.
    Closed,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum MgmtOp {
    Allocate,
    Release,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Operation {
    Mgmt(MgmtOp),
    Poll,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PendingExplicit {
    Explicit,
    ConfigurePoll,
    QueryPollInSize,
    QueryPollOutSize,
}

#[derive(Clone, Copy)]
enum ResultData {
    Allocate(u8),
    Release,
    Poll(u16),
}

/// Predefined explicit and Poll client for one Group 2 Only server on an admitted link.
///
/// Only one transaction may be outstanding; consume its result before starting the next.
/// Supports both single-frame and fragmented explicit messages up to `EXP_CAP` bytes
/// (including service byte) and Poll I/O up to `IO_CAP` bytes. The caller schedules Polls
/// according to the endpoint's expected packet rate.
pub struct Group2Client<const EXP_CAP: usize = 64, const IO_CAP: usize = 255> {
    local: MacId,
    remote: MacId,
    format: MessageBodyFormat,
    allocation: u8,
    state: Group2State,
    next_xid: u8,
    now_ms: u64,
    transaction: Option<Transaction<Operation>>,
    explicit: ExplicitExchange<EXP_CAP>,
    pending_explicit: Option<PendingExplicit>,
    poll_input_size: Option<u16>,
    poll_output_size: Option<u16>,
    poll_tx_buf: [u8; IO_CAP],
    poll_tx_len: u16,
    poll_tx_frag: Option<IoFragmenter>,
    poll_rx_buf: [u8; IO_CAP],
    poll_rx: IoReassembly,
    result: Option<Result<ResultData, ClientError>>,
}

impl<const EXP_CAP: usize, const IO_CAP: usize> fmt::Debug for Group2Client<EXP_CAP, IO_CAP> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Group2Client")
            .field("local", &self.local)
            .field("remote", &self.remote)
            .field("format", &self.format)
            .field("allocation", &self.allocation)
            .field("state", &self.state)
            .field("poll_input_size", &self.poll_input_size)
            .field("poll_output_size", &self.poll_output_size)
            .finish_non_exhaustive()
    }
}

impl<const EXP_CAP: usize, const IO_CAP: usize> Group2Client<EXP_CAP, IO_CAP> {
    /// Adopt an already established and owned explicit + Poll connection set.
    ///
    /// The caller is responsible for completing address admission, allocation, Poll EPR
    /// setup, and draining any previous transactions on this link.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidAddress`] when `local == remote`.
    pub fn attach(
        local: MacId,
        remote: MacId,
        format: MessageBodyFormat,
    ) -> Result<Self, ClientError> {
        const {
            assert!(
                EXP_CAP >= 7 && EXP_CAP <= u16::MAX as usize,
                "Group2Client explicit capacity EXP_CAP must be in 7..=65535"
            );
            assert!(
                IO_CAP <= u16::MAX as usize,
                "Group2Client Poll I/O capacity IO_CAP must be <= 65535"
            );
        }
        if local == remote {
            return Err(ClientError::InvalidAddress);
        }
        Ok(Self {
            local,
            remote,
            format,
            allocation: DEFAULT_PREDEFINED_ALLOCATION,
            state: Group2State::Ready,
            next_xid: 0,
            now_ms: 0,
            transaction: None,
            explicit: ExplicitExchange::new(),
            pending_explicit: None,
            poll_input_size: None,
            poll_output_size: None,
            poll_tx_buf: [0; IO_CAP],
            poll_tx_len: 0,
            poll_tx_frag: None,
            poll_rx_buf: [0; IO_CAP],
            poll_rx: IoReassembly::new(),
            result: None,
        })
    }

    /// Start an explicit + Poll allocation on the Group 2 unconnected port.
    ///
    /// Precondition: the two UCMM **Open** attempts required by Vol. 3 Ed. 1.16 §3-15.1
    /// timed out; see [`crate::Group2Admission::take_result`].
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidAddress`] when `local == remote`.
    pub fn allocate_prequalified(local: MacId, remote: MacId) -> Result<Self, ClientError> {
        Self::allocate_set(local, remote, DEFAULT_PREDEFINED_ALLOCATION)
    }

    /// Request a configured predefined connection set after normal controller admission.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidRequest`] if `allocation` lacks the explicit
    /// bit or sets disallowed bits, or [`ClientError::InvalidAddress`] when
    /// `local == remote`.
    pub fn allocate_set(local: MacId, remote: MacId, allocation: u8) -> Result<Self, ClientError> {
        if allocation & connection::ALLOC_EXPLICIT_BIT == 0
            || allocation & connection::ALLOC_DISALLOWED_MASK != 0
        {
            return Err(ClientError::InvalidRequest);
        }
        let mut client = Self::attach(local, remote, MessageBodyFormat::EightEight)?;
        client.allocation = allocation;
        client.state = Group2State::Allocating;
        let data = [
            local.get(),
            service::ALLOCATE_MASTER_SLAVE,
            DEVICENET_CLASS_U8,
            1,
            allocation,
            local.get(),
        ];
        client.queue(
            Operation::Mgmt(MgmtOp::Allocate),
            group2(remote, can_id::GROUP2_MSG_ALLOC),
            &data,
        )?;
        Ok(client)
    }

    /// Return the current lifecycle state of this Group 2 session.
    #[must_use]
    pub fn state(&self) -> Group2State {
        self.state
    }

    /// Return the negotiated short explicit message body format.
    #[must_use]
    pub fn message_format(&self) -> MessageBodyFormat {
        self.format
    }

    /// Configure negotiated Poll input and output byte sizes (Class `0x05`, Instance `2`, Attrs `7`/`8`).
    ///
    /// Enables fragmented Poll framing (`> 8` bytes, including `0x3F` empty-idle frames when
    /// `output_size > 8`) per Vol. 3 §2-9.2.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::TooLarge`] if `input_size` or `output_size` exceeds `IO_CAP`.
    pub fn set_poll_sizes(&mut self, input_size: u16, output_size: u16) -> Result<(), ClientError> {
        if usize::from(input_size) > IO_CAP || usize::from(output_size) > IO_CAP {
            return Err(ClientError::TooLarge);
        }
        self.poll_input_size = Some(input_size);
        self.poll_output_size = Some(output_size);
        Ok(())
    }

    fn build_route(&self, xid: u8) -> ExplicitRoute {
        let header = self.local.get() | xid;
        ExplicitRoute {
            request_id: group2(self.remote, can_id::GROUP2_MSG_EXPLICIT_REQ),
            response_id: group2(self.remote, can_id::GROUP2_MSG_EXPLICIT_RSP),
            request_header: header,
            response_header: header,
            format: self.format,
        }
    }

    /// Reserve the next explicit transaction ID and return its route for an external [`ExplicitExchange`].
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if another transaction or result is pending,
    /// or [`ClientError::NotConnected`] if the session is not ready for explicit traffic.
    pub fn reserve_explicit(&mut self) -> Result<ExplicitRoute, ClientError> {
        self.idle()?;
        if !matches!(
            self.state,
            Group2State::Ready | Group2State::ConfiguringPoll
        ) {
            return Err(ClientError::NotConnected);
        }
        let route = self.build_route(self.next_xid);
        self.next_xid ^= EXPLICIT_XID_BIT;
        Ok(route)
    }

    /// Return `true` if a completed Allocate, Release, explicit, or Poll result is waiting.
    #[must_use]
    pub fn has_result(&self) -> bool {
        self.explicit.has_result() || self.result.is_some()
    }

    /// Return the payload length in bytes of a pending successful result without consuming it.
    #[must_use]
    pub fn peek_result_len(&self) -> Option<usize> {
        if self.explicit.has_result() {
            self.explicit.peek_len()
        } else if let Some(Ok(data)) = &self.result {
            Some(match data {
                ResultData::Allocate(_) => 1,
                ResultData::Release => 0,
                ResultData::Poll(n) => usize::from(*n),
            })
        } else {
            None
        }
    }

    /// Copy the completed Allocate, Release, explicit, or Poll payload into `out`.
    ///
    /// If `out` is too small, returns `Err(ClientError::TooLarge)` without consuming the
    /// pending result.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::TooLarge`] without consuming the result if `out`
    /// cannot hold the payload, or returns any stored transaction or CIP error.
    pub fn take_result(&mut self, out: &mut [u8]) -> Result<Option<ClientResponse>, ClientError> {
        self.sync_explicit_completion();
        if self.explicit.has_result() {
            let service = self.explicit.service() | service::REPLY_BIT;
            return self.explicit.take_response(out).map(|opt| {
                opt.map(|len| ClientResponse {
                    service,
                    len,
                    instance: 1,
                })
            });
        }
        match self.result {
            None => Ok(None),
            Some(Ok(data)) => {
                let (service, instance, len) = match data {
                    ResultData::Allocate(_) => {
                        (service::UCMM_OPEN_REPLY, connection::INSTANCE_EXPLICIT, 1)
                    }
                    ResultData::Release => {
                        (service::UCMM_CLOSE_REPLY, connection::INSTANCE_EXPLICIT, 0)
                    }
                    ResultData::Poll(n) => (0, connection::INSTANCE_POLL, usize::from(n)),
                };
                if out.len() < len {
                    return Err(ClientError::TooLarge);
                }
                match data {
                    ResultData::Allocate(format) => out[0] = format,
                    ResultData::Release => {}
                    ResultData::Poll(n) => {
                        out[..usize::from(n)].copy_from_slice(&self.poll_rx_buf[..usize::from(n)]);
                    }
                }
                self.result = None;
                Ok(Some(ClientResponse {
                    service,
                    len,
                    instance,
                }))
            }
            Some(Err(err)) => {
                self.result = None;
                Err(err)
            }
        }
    }

    fn idle(&self) -> Result<(), ClientError> {
        if self.transaction.is_some()
            || self.result.is_some()
            || self.explicit.busy()
            || self.explicit.has_result()
        {
            Err(ClientError::Busy)
        } else {
            Ok(())
        }
    }

    fn queue(&mut self, operation: Operation, id: u16, data: &[u8]) -> Result<(), ClientError> {
        self.idle()?;
        let frame = CanFrame::new(id, data).map_err(|_| ClientError::TooLarge)?;
        self.queue_frame(operation, frame);
        Ok(())
    }

    fn queue_frame(&mut self, operation: Operation, frame: CanFrame) {
        self.transaction = Some(Transaction::new(operation, frame));
        if !matches!(operation, Operation::Poll) {
            self.next_xid ^= EXPLICIT_XID_BIT;
        }
    }

    /// Send a connected explicit request in the negotiated DeviceNet body format (Vol. 3 §2-7.3.1).
    ///
    /// Supports both single-frame and fragmented requests and responses up to `EXP_CAP` bytes.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if another transaction or result is pending,
    /// [`ClientError::NotConnected`] if not allocated, [`ClientError::InvalidRequest`]
    /// for disallowed allocation/release requests or invalid paths, or
    /// [`ClientError::TooLarge`] if the encoded request exceeds `EXP_CAP`.
    pub fn explicit(&mut self, request: Request<'_>) -> Result<(), ClientError> {
        self.idle()?;
        if !matches!(
            self.state,
            Group2State::Ready | Group2State::ConfiguringPoll
        ) {
            return Err(ClientError::NotConnected);
        }
        if request.path.class == class_id::DEVICENET
            && request.path.instance == 1
            && matches!(
                request.service,
                service::ALLOCATE_MASTER_SLAVE | service::RELEASE_MASTER_SLAVE
            )
        {
            return Err(ClientError::InvalidRequest);
        }
        let route = self.build_route(self.next_xid);
        self.explicit.start(route, request)?;
        self.next_xid ^= EXPLICIT_XID_BIT;
        self.pending_explicit = Some(
            if request.service == service::SET_ATTRIBUTE_SINGLE
                && request.path == POLL_EPR
                && request.data.len() == 2
            {
                PendingExplicit::ConfigurePoll
            } else if request.service == service::GET_ATTRIBUTE_SINGLE
                && request.path == POLL_IN_SIZE
            {
                PendingExplicit::QueryPollInSize
            } else if request.service == service::GET_ATTRIBUTE_SINGLE
                && request.path == POLL_OUT_SIZE
            {
                PendingExplicit::QueryPollOutSize
            } else {
                PendingExplicit::Explicit
            },
        );
        self.explicit.on_time(self.now_ms);
        Ok(())
    }

    /// Write the Poll Connection Expected Packet Rate (Class `0x05`, Instance `2`, Attribute `9`).
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::explicit`].
    pub fn configure_poll(&mut self, expected_packet_rate_ms: u16) -> Result<(), ClientError> {
        self.explicit(Request {
            service: service::SET_ATTRIBUTE_SINGLE,
            path: POLL_EPR,
            data: &expected_packet_rate_ms.to_le_bytes(),
        })
    }

    /// Submit one Poll output Assembly, or an empty idle command, up to `IO_CAP` bytes.
    ///
    /// Fragments automatically when `output.len() > 8` or `output_size > 8`.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if another transaction or result is pending,
    /// [`ClientError::PollNotConfigured`] before Poll EPR setup completes,
    /// [`ClientError::NotConnected`] if not ready, or [`ClientError::TooLarge`]
    /// if `output` or the configured Poll sizes exceed `IO_CAP`.
    pub fn poll(&mut self, output: &[u8]) -> Result<(), ClientError> {
        self.idle()?;
        match self.state {
            Group2State::Ready => {}
            Group2State::ConfiguringPoll => return Err(ClientError::PollNotConfigured),
            _ => return Err(ClientError::NotConnected),
        }
        if output.len() > IO_CAP
            || self
                .poll_output_size
                .is_some_and(|s| output.len() > usize::from(s))
            || self
                .poll_input_size
                .is_some_and(|s| usize::from(s) > IO_CAP)
        {
            return Err(ClientError::TooLarge);
        }
        self.poll_rx.reset();
        let fragmented = output.len() > can_id::MAX_DLC
            || self
                .poll_output_size
                .is_some_and(|s| usize::from(s) > can_id::MAX_DLC);
        if !fragmented {
            self.poll_tx_frag = None;
            self.poll_tx_len = 0;
            return self.queue(
                Operation::Poll,
                group2(self.remote, can_id::GROUP2_MSG_IO_CMD),
                output,
            );
        }
        self.poll_tx_len = u16::try_from(output.len()).map_err(|_| ClientError::TooLarge)?;
        self.poll_tx_buf[..output.len()].copy_from_slice(output);
        let mut frag = IoFragmenter::new();
        let first = frag
            .next_frame(
                group2(self.remote, can_id::GROUP2_MSG_IO_CMD),
                &self.poll_tx_buf[..output.len()],
            )
            .map_err(|_| ClientError::TooLarge)?
            .ok_or(ClientError::TooLarge)?;
        self.poll_tx_frag = Some(frag);
        self.queue_frame(Operation::Poll, first);
        Ok(())
    }

    /// Release both connections via the unconnected port (§3-5.3, §3-14).
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if another transaction or result is pending,
    /// or [`ClientError::NotConnected`] if the session is already closed.
    pub fn release(&mut self) -> Result<(), ClientError> {
        self.idle()?;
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
        self.queue(
            Operation::Mgmt(MgmtOp::Release),
            group2(self.remote, can_id::GROUP2_MSG_ALLOC),
            &data,
        )
    }

    /// Notify loss of link admission after the driver withdraws its TX mailbox.
    pub fn link_lost(&mut self) {
        if self.explicit.busy() {
            self.explicit.abort(ClientError::LinkLost);
        } else {
            self.explicit.reset();
        }
        self.pending_explicit = None;
        self.poll_tx_frag = None;
        self.poll_rx.reset();
        if self.transaction.take().is_some() {
            self.result = Some(Err(ClientError::LinkLost));
        }
        self.state = Group2State::Closed;
    }

    fn sync_explicit_completion(&mut self) {
        let Some(op) = self.pending_explicit else {
            return;
        };
        if !self.explicit.has_result() {
            return;
        }
        self.pending_explicit = None;
        if self.explicit.transport_failure().is_some() {
            self.state = Group2State::Uncertain;
            return;
        }
        match op {
            PendingExplicit::Explicit => {}
            PendingExplicit::ConfigurePoll => {
                if self.explicit.succeeded() && self.state == Group2State::ConfiguringPoll {
                    self.state = Group2State::Ready;
                }
            }
            PendingExplicit::QueryPollInSize => {
                if let Some(size) = self.explicit.peek_u16()
                    && usize::from(size) <= IO_CAP
                {
                    self.poll_input_size = Some(size);
                }
            }
            PendingExplicit::QueryPollOutSize => {
                if let Some(size) = self.explicit.peek_u16()
                    && usize::from(size) <= IO_CAP
                {
                    self.poll_output_size = Some(size);
                }
            }
        }
    }

    fn finish_poll(&mut self, len: usize) {
        self.transaction = None;
        self.poll_tx_frag = None;
        self.poll_rx.reset();
        self.result = Some(
            u16::try_from(len)
                .map(ResultData::Poll)
                .map_err(|_| ClientError::TooLarge),
        );
    }

    fn finish_mgmt(&mut self, frame: CanFrame) {
        let Some(tx) = self.transaction.take() else {
            return;
        };
        let Operation::Mgmt(mgmt) = tx.operation else {
            return;
        };
        let data = frame.data();
        let result = if data[0] & EXPLICIT_FRAG_BIT != 0 {
            self.state = Group2State::Uncertain;
            Err(ClientError::FragmentedResponse)
        } else if let [_, s, general, additional] = *data
            && s == service::ERROR_RESPONSE
        {
            match mgmt {
                MgmtOp::Allocate => {
                    // §3-5.2: Already In Requested Mode for this allocator
                    // can follow a lost success. Other rejections grant no ownership.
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
                MgmtOp::Release => self.state = Group2State::Uncertain,
            }
            Err(ClientError::Remote {
                general,
                additional,
            })
        } else {
            match mgmt {
                MgmtOp::Allocate => {
                    self.state = Group2State::Uncertain;
                    match data {
                        &[_, _, format_byte] => decode_format(format_byte).map(|format| {
                            self.format = format;
                            self.state = Group2State::ConfiguringPoll;
                            ResultData::Allocate(format_byte)
                        }),
                        _ => Err(ClientError::MalformedResponse),
                    }
                }
                MgmtOp::Release if data.len() == 2 => {
                    self.state = Group2State::Closed;
                    self.explicit.reset();
                    Ok(ResultData::Release)
                }
                MgmtOp::Release => {
                    self.state = Group2State::Uncertain;
                    Err(ClientError::MalformedResponse)
                }
            }
        };
        self.result = Some(result);
    }
}

const DEFAULT_PREDEFINED_ALLOCATION: u8 = connection::ALLOC_EXPLICIT | connection::ALLOC_POLL;

const POLL_EPR: ObjectPath = ObjectPath {
    class: class_id::CONNECTION,
    instance: connection::INSTANCE_POLL,
    attribute: Some(attr::connection::EXPECTED_PACKET_RATE),
};

const POLL_IN_SIZE: ObjectPath = ObjectPath {
    class: class_id::CONNECTION,
    instance: connection::INSTANCE_POLL,
    attribute: Some(attr::connection::PRODUCED_CONN_SIZE),
};

const POLL_OUT_SIZE: ObjectPath = ObjectPath {
    class: class_id::CONNECTION,
    instance: connection::INSTANCE_POLL,
    attribute: Some(attr::connection::CONSUMED_CONN_SIZE),
};

fn group2(remote: MacId, message: u16) -> u16 {
    can_id::GROUP2_BASE | (u16::from(remote.get()) << can_id::MAC_SHIFT) | message
}

impl<const EXP_CAP: usize, const IO_CAP: usize> Node for Group2Client<EXP_CAP, IO_CAP> {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if let Some(tx) = &mut self.transaction {
            match tx.operation {
                Operation::Poll => {
                    if self.poll_tx_frag.is_none()
                        && tx.deadline().is_some()
                        && frame.id() == (can_id::GROUP1_POLL_BASE | u16::from(self.remote.get()))
                    {
                        if let Some(in_size) = self
                            .poll_input_size
                            .filter(|&s| usize::from(s) > can_id::MAX_DLC)
                        {
                            let buf = &mut self.poll_rx_buf[..usize::from(in_size)];
                            if let Some(complete) = self.poll_rx.receive(frame, buf) {
                                let len = complete.len();
                                self.finish_poll(len);
                            }
                        } else {
                            let data = frame.data();
                            if data.len() > IO_CAP {
                                self.transaction = None;
                                self.result = Some(Err(ClientError::TooLarge));
                            } else {
                                self.poll_rx_buf[..data.len()].copy_from_slice(data);
                                self.finish_poll(data.len());
                            }
                        }
                    }
                }
                Operation::Mgmt(mgmt) => {
                    let success = match mgmt {
                        MgmtOp::Allocate => service::UCMM_OPEN_REPLY,
                        MgmtOp::Release => service::UCMM_CLOSE_REPLY,
                    };
                    if matches_explicit(
                        frame,
                        group2(self.remote, can_id::GROUP2_MSG_EXPLICIT_RSP),
                        tx.frame.data()[0],
                        success,
                    ) && let Some(reply) = tx.receive(*frame)
                    {
                        self.finish_mgmt(reply);
                    }
                }
            }
        }
        self.explicit.on_frame(frame)?;
        self.sync_explicit_completion();
        Ok(())
    }

    fn on_time(&mut self, now_ms: u64) {
        self.now_ms = self.now_ms.max(now_ms);
        if let Some(tx) = &mut self.transaction
            && tx.timed_out(
                self.now_ms,
                tx.operation == Operation::Mgmt(MgmtOp::Allocate),
            )
        {
            // Replaying an application request or output may duplicate a side effect.
            self.transaction = None;
            self.poll_tx_frag = None;
            self.poll_rx.reset();
            self.state = Group2State::Uncertain;
            self.result = Some(Err(ClientError::Timeout));
        }
        self.explicit.on_time(self.now_ms);
        self.sync_explicit_completion();
    }

    fn next_deadline(&self) -> Option<u64> {
        self.transaction
            .as_ref()
            .and_then(Transaction::deadline)
            .into_iter()
            .chain(self.explicit.next_deadline())
            .min()
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        self.explicit
            .pending_tx()
            .or_else(|| self.transaction.as_ref()?.pending_tx())
    }

    fn tx_result(&mut self, outcome: TxOutcome) {
        if self.explicit.pending_tx().is_some() {
            self.explicit.tx_result(outcome);
            self.sync_explicit_completion();
            return;
        }
        let Some(tx) = &mut self.transaction else {
            return;
        };
        if outcome != TxOutcome::Sent {
            return;
        }
        if tx.operation == Operation::Poll
            && let Some(frag) = &mut self.poll_tx_frag
        {
            let snapshot = &self.poll_tx_buf[..usize::from(self.poll_tx_len)];
            if let Ok(Some(next)) =
                frag.next_frame(group2(self.remote, can_id::GROUP2_MSG_IO_CMD), snapshot)
            {
                tx.frame = next;
                return;
            }
            self.poll_tx_frag = None;
        }
        if let Some(reply) = tx.tx_result(self.now_ms, TxOutcome::Sent) {
            self.finish_mgmt(reply);
        }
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
    fn group2_client_handles_fragmented_explicit_and_fragmented_poll() {
        // Vol. 3 Ed. 1.16 §§2-9.2, 2-9.3, 3-5, 3-11.
        let local = MacId::new(1).unwrap();
        let remote = MacId::new(2).unwrap();
        let mut client = Group2Client::<32, 16>::allocate_prequalified(local, remote).unwrap();
        let alloc = send(&mut client);
        assert_eq!(alloc, CanFrame::new(0x416, &[1, 0x4b, 3, 1, 3, 1]).unwrap());
        client
            .on_frame(&CanFrame::new(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        let mut out = [0u8; 32];
        assert_eq!(
            client.take_result(&mut out),
            Ok(Some(ClientResponse {
                service: 0xcb,
                len: 1,
                instance: 1
            }))
        );
        assert_eq!(out[0], 0);
        assert_eq!(client.state(), Group2State::ConfiguringPoll);

        // Read Class 5 Instance 2 Attr 7 (produced = 15) and Attr 8 (consumed = 15)
        // to auto-learn Poll fragmentation sizes.
        client
            .explicit(Request {
                service: 0x0e,
                path: POLL_IN_SIZE,
                data: &[],
            })
            .unwrap();
        let q_in = send(&mut client);
        assert_eq!(q_in.id(), 0x414);
        client
            .on_frame(&CanFrame::new(0x413, &[q_in.data()[0], 0x8e, 15, 0]).unwrap())
            .unwrap();
        assert_eq!(
            client.take_result(&mut out),
            Ok(Some(ClientResponse {
                service: 0x8e,
                len: 2,
                instance: 1
            }))
        );

        client
            .explicit(Request {
                service: 0x0e,
                path: POLL_OUT_SIZE,
                data: &[],
            })
            .unwrap();
        let q_out = send(&mut client);
        client
            .on_frame(&CanFrame::new(0x413, &[q_out.data()[0], 0x8e, 15, 0]).unwrap())
            .unwrap();
        client.take_result(&mut out).unwrap();

        // Fragmented explicit write (10 bytes) + fragmented explicit response (9 bytes).
        client
            .explicit(Request {
                service: 0x10,
                path: ObjectPath {
                    class: 4,
                    instance: 9,
                    attribute: Some(3),
                },
                data: &[1, 2, 3, 4, 5, 6],
            })
            .unwrap();
        let f0 = send(&mut client);
        let hdr = f0.data()[0] & 0x7f;
        assert_eq!(f0.data(), &[hdr | 0x80, 0x00, 0x10, 4, 9, 3, 1, 2]);
        client
            .on_frame(&CanFrame::new(0x413, &[hdr | 0x80, 0xc0, 0]).unwrap())
            .unwrap();
        let f1 = send(&mut client);
        assert_eq!(f1.data(), &[hdr | 0x80, 0x81, 3, 4, 5, 6]);
        client
            .on_frame(&CanFrame::new(0x413, &[hdr | 0x80, 0xc1, 0]).unwrap())
            .unwrap();
        client
            .on_frame(&CanFrame::new(0x413, &[hdr | 0x80, 0x00, 0x90, 9, 8, 7, 6, 5]).unwrap())
            .unwrap();
        assert_eq!(send(&mut client).data(), &[hdr | 0x80, 0xc0, 0]);
        client
            .on_frame(&CanFrame::new(0x413, &[hdr | 0x80, 0x81, 4, 3, 2]).unwrap())
            .unwrap();
        assert_eq!(send(&mut client).data(), &[hdr | 0x80, 0xc1, 0]);
        assert_eq!(
            client.take_result(&mut out),
            Ok(Some(ClientResponse {
                service: 0x90,
                len: 8,
                instance: 1
            }))
        );
        assert_eq!(&out[..8], &[9, 8, 7, 6, 5, 4, 3, 2]);

        // Configure Poll EPR -> Ready.
        client.configure_poll(100).unwrap();
        let epr = send(&mut client);
        client
            .on_frame(&CanFrame::new(0x413, &[epr.data()[0], 0x90, 100, 0]).unwrap())
            .unwrap();
        client.take_result(&mut out).unwrap();
        assert_eq!(client.state(), Group2State::Ready);

        // Fragmented Poll output (15 bytes -> 3 CAN frames) & fragmented Poll input (15 bytes).
        let tx_img = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        client.poll(&tx_img).unwrap();
        assert_eq!(
            send(&mut client),
            CanFrame::new(0x415, &[0x00, 1, 2, 3, 4, 5, 6, 7]).unwrap()
        );
        assert!(client.next_deadline().is_none());
        assert_eq!(
            send(&mut client),
            CanFrame::new(0x415, &[0x41, 8, 9, 10, 11, 12, 13, 14]).unwrap()
        );
        assert!(client.next_deadline().is_none());
        assert_eq!(
            send(&mut client),
            CanFrame::new(0x415, &[0x82, 15]).unwrap()
        );
        assert!(client.next_deadline().is_some());

        client
            .on_frame(
                &CanFrame::new(0x3c2, &[0x00, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa]).unwrap(),
            )
            .unwrap();
        client
            .on_frame(
                &CanFrame::new(0x3c2, &[0x41, 0xbb, 0xbb, 0xbb, 0xbb, 0xbb, 0xbb, 0xbb]).unwrap(),
            )
            .unwrap();
        assert!(!client.has_result());
        client
            .on_frame(&CanFrame::new(0x3c2, &[0x82, 0xcc]).unwrap())
            .unwrap();
        assert_eq!(
            client.take_result(&mut out),
            Ok(Some(ClientResponse {
                service: 0,
                len: 15,
                instance: 2
            }))
        );
        assert_eq!(
            &out[..15],
            &[
                0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xbb, 0xbb, 0xbb, 0xbb, 0xbb, 0xbb, 0xbb,
                0xcc
            ]
        );

        // Idle Poll when output_size > 8 uses single-fragment header 0x3F.
        client.poll(&[]).unwrap();
        assert_eq!(send(&mut client), CanFrame::new(0x415, &[0x3f]).unwrap());
    }
}
