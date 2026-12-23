//! Connected transactions on the predefined explicit and Poll connections,
//! including built-in explicit and Poll I/O fragmentation (Vol. 3 §2-9.2, §2-9.3).

use crate::admission::Group2Prequalified;
use crate::session::{Group2MgmtReply, Group2Session, matches_tagged_token, tag_token, token_tag};
use crate::transaction::{RetryPolicy, Transaction};
use crate::{ClientError, ExplicitExchange, Group2State, MessageBodyFormat};
use core::fmt;
use devicenet_core::protocol::{
    AllocationChoice, attr,
    can_id::{self, Group1Message, Group2Message},
    class_id, connection,
    fragment::EXPLICIT_UNFRAG_MAX,
    service,
};
use devicenet_core::{
    CanFrame, IoFragmenter, IoReassembly, MacId, Node, ObjectPath, PendingTx, ReceiveBusy, Request,
    TxCompletion, TxOutcome, TxToken,
};

const TAG_SESSION: u8 = 0;
const TAG_EXPLICIT: u8 = 1;
const TAG_POLL: u8 = 2;

const POLL_EPR: ObjectPath = ObjectPath::attribute(
    class_id::CONNECTION,
    connection::INSTANCE_POLL,
    attr::connection::EXPECTED_PACKET_RATE,
);

const POLL_IN_SIZE: ObjectPath = ObjectPath::attribute(
    class_id::CONNECTION,
    connection::INSTANCE_POLL,
    attr::connection::PRODUCED_CONN_SIZE,
);

const POLL_OUT_SIZE: ObjectPath = ObjectPath::attribute(
    class_id::CONNECTION,
    connection::INSTANCE_POLL,
    attr::connection::CONSUMED_CONN_SIZE,
);

/// Negotiated Poll connection payload sizes from the host's perspective (`0x05/2` Attrs `7`/`8`).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct PollSizes {
    /// Bytes produced by the remote slave and consumed by the host (Attr `7`).
    pub input: u16,
    /// Bytes produced by the host and consumed by the remote slave (Attr `8`).
    pub output: u16,
}

/// Completed operation outcome returned by [`Group2Client::take_result`].
#[must_use]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Group2Outcome {
    /// Group 2 Master/Slave allocation succeeded with the negotiated explicit body format.
    Allocated {
        /// Negotiated short explicit message body format.
        format: MessageBodyFormat,
        /// Raw wire format byte returned in the Allocate reply.
        raw_format: u8,
    },
    /// Group 2 Master/Slave connection set was released.
    Released,
    /// Connected explicit transaction completed; `len` reply payload bytes were copied to `out`.
    Explicit {
        /// CIP reply service code (request service with bit `0x80` set).
        service: u8,
        /// Number of payload bytes written into the caller's output buffer.
        len: usize,
    },
    /// Poll I/O transaction completed; `len` input bytes were copied to `out`.
    Poll {
        /// Number of input bytes written into the caller's output buffer.
        len: usize,
    },
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PendingExplicit {
    Explicit,
    ConfigurePoll,
    QueryPollInSize,
    QueryPollOutSize,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum TxSource {
    Explicit,
    Session,
    Poll,
}

const fn assert_caps<const EXP_CAP: usize, const IO_CAP: usize>() {
    const {
        assert!(
            EXP_CAP >= EXPLICIT_UNFRAG_MAX && EXP_CAP <= u16::MAX as usize,
            "Group2Client explicit capacity EXP_CAP must be in 7..=65535"
        );
        assert!(
            IO_CAP <= u16::MAX as usize,
            "Group2Client Poll I/O capacity IO_CAP must be <= 65535"
        );
    }
}

/// Predefined explicit and Poll client for one Group 2 Only server on an admitted link.
///
/// Only one transaction may be outstanding; consume its result before starting the next.
/// Supports both single-frame and fragmented explicit messages up to `EXP_CAP` bytes
/// (including service byte) and Poll I/O up to `IO_CAP` bytes. The caller schedules Polls
/// according to the endpoint's expected packet rate.
pub struct Group2Client<const EXP_CAP: usize = 64, const IO_CAP: usize = 255> {
    session: Group2Session,
    explicit: ExplicitExchange<EXP_CAP>,
    pending_explicit: Option<PendingExplicit>,
    head_tx: Option<TxSource>,
    poll_input_size: Option<u16>,
    poll_output_size: Option<u16>,
    poll_tx_token: TxToken,
    poll_tx: Option<Transaction<()>>,
    poll_tx_buf: [u8; IO_CAP],
    poll_tx_len: u16,
    poll_tx_frag: Option<IoFragmenter>,
    poll_rx_buf: [u8; IO_CAP],
    poll_rx: IoReassembly,
    poll_result: Option<Result<u16, ClientError>>,
}

impl<const EXP_CAP: usize, const IO_CAP: usize> fmt::Debug for Group2Client<EXP_CAP, IO_CAP> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Group2Client")
            .field("local", &self.session.local())
            .field("remote", &self.session.remote())
            .field("format", &self.session.format())
            .field("allocation", &self.session.allocation())
            .field("state", &self.session.state())
            .field("poll_input_size", &self.poll_input_size)
            .field("poll_output_size", &self.poll_output_size)
            .finish_non_exhaustive()
    }
}

impl<const EXP_CAP: usize, const IO_CAP: usize> Group2Client<EXP_CAP, IO_CAP> {
    #[inline]
    fn from_session(session: Group2Session) -> Self {
        assert_caps::<EXP_CAP, IO_CAP>();
        let mut client = Self {
            session,
            explicit: ExplicitExchange::new(),
            pending_explicit: None,
            head_tx: None,
            poll_input_size: None,
            poll_output_size: None,
            poll_tx_token: TxToken::from_raw(0),
            poll_tx: None,
            poll_tx_buf: [0; IO_CAP],
            poll_tx_len: 0,
            poll_tx_frag: None,
            poll_rx_buf: [0; IO_CAP],
            poll_rx: IoReassembly::new(),
            poll_result: None,
        };
        client.sync_head_tx();
        client
    }

    /// Adopt an already established and owned explicit + Poll connection set.
    ///
    /// The caller is responsible for completing address admission, allocation, Poll EPR
    /// setup, and draining any previous transactions on this link.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidAddress`] when `local == remote`.
    #[inline]
    pub fn attach(
        local: MacId,
        remote: MacId,
        format: MessageBodyFormat,
    ) -> Result<Self, ClientError> {
        let session = Group2Session::attach(local, remote, format)?;
        Ok(Self::from_session(session))
    }

    /// Starts an explicit + Poll allocation using a [`Group2Prequalified`] admission proof.
    #[inline]
    #[must_use]
    pub fn allocate(proof: Group2Prequalified) -> Self {
        Self::from_session(Group2Session::allocate_default(proof))
    }

    /// Allocates in caller-owned [`core::mem::MaybeUninit`] storage using a [`Group2Prequalified`] proof.
    #[inline(never)]
    #[must_use]
    pub fn allocate_in_place(
        slot: &mut core::mem::MaybeUninit<Self>,
        proof: Group2Prequalified,
    ) -> &mut Self {
        assert_caps::<EXP_CAP, IO_CAP>();
        let client = slot.write(Self {
            session: Group2Session::PLACEHOLDER,
            explicit: ExplicitExchange::new(),
            pending_explicit: None,
            head_tx: None,
            poll_input_size: None,
            poll_output_size: None,
            poll_tx_token: TxToken::from_raw(0),
            poll_tx: None,
            poll_tx_buf: [0; IO_CAP],
            poll_tx_len: 0,
            poll_tx_frag: None,
            poll_rx_buf: [0; IO_CAP],
            poll_rx: IoReassembly::new(),
            poll_result: None,
        });
        client.session = Group2Session::allocate_default(proof);
        client.sync_head_tx();
        client
    }

    /// Request a custom predefined connection set using a [`Group2Prequalified`] proof.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidRequest`] if `allocation` lacks [`AllocationChoice::EXPLICIT`],
    /// combines COS and Cyclic, or suppresses ACKs without specifying COS or Cyclic.
    #[inline]
    pub fn allocate_set(
        proof: Group2Prequalified,
        allocation: AllocationChoice,
    ) -> Result<Self, ClientError> {
        let (local, remote) = proof.into_parts();
        let session = Group2Session::allocate_set(local, remote, allocation)?;
        Ok(Self::from_session(session))
    }

    /// Starts an explicit + Poll allocation when Vol. 3 §3-15.1 prequalification was verified externally.
    ///
    /// Prefer [`Self::allocate`] with the proof returned by [`crate::Group2Admission::take_result`].
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidAddress`] when `local == remote`.
    #[inline]
    pub fn allocate_prequalified(local: MacId, remote: MacId) -> Result<Self, ClientError> {
        let proof = Group2Prequalified::assume(local, remote)?;
        Ok(Self::allocate(proof))
    }

    /// Returns the current lifecycle state of this Group 2 session.
    pub const fn state(&self) -> Group2State {
        self.session.state()
    }

    /// Returns the negotiated short explicit message body format.
    #[must_use]
    pub const fn message_format(&self) -> MessageBodyFormat {
        self.session.format()
    }

    /// Configures negotiated Poll input and output byte sizes (Class `0x05`, Instance `2`, Attrs `7`/`8`).
    ///
    /// Enables fragmented Poll framing (`> 8` bytes, including `0x3F` empty-idle frames when
    /// `sizes.output > 8`) per Vol. 3 §2-9.2. Explicit reads of `0x05/2/7` and `0x05/2/8` also
    /// auto-learn these sizes.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] during a Poll transaction, or [`ClientError::TooLarge`]
    /// if `sizes.input` or `sizes.output` exceeds `IO_CAP`.
    pub const fn set_poll_sizes(&mut self, sizes: PollSizes) -> Result<(), ClientError> {
        if self.poll_tx.is_some() {
            return Err(ClientError::Busy);
        }
        if (sizes.input as usize) > IO_CAP || (sizes.output as usize) > IO_CAP {
            return Err(ClientError::TooLarge);
        }
        self.poll_input_size = Some(sizes.input);
        self.poll_output_size = Some(sizes.output);
        Ok(())
    }

    /// Returns `true` if a completed Allocate, Release, explicit, or Poll result is waiting.
    #[must_use]
    pub const fn has_result(&self) -> bool {
        self.explicit.has_result() || self.session.has_result() || self.poll_result.is_some()
    }

    /// Returns the payload length in bytes of a pending successful result without consuming it.
    #[must_use]
    pub const fn peek_result_len(&self) -> Option<usize> {
        if self.explicit.has_result() {
            return self.explicit.peek_len();
        }
        if let Some(Ok(n)) = self.poll_result {
            return Some(n as usize);
        }
        None
    }

    /// Copies the completed explicit or Poll payload into `out` and returns its typed [`Group2Outcome`].
    ///
    /// If `out` is too small, returns `Err(ClientError::BufferTooSmall { required })` without
    /// consuming the pending result.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::BufferTooSmall`] without consuming the result if `out`
    /// cannot hold the payload, or returns any stored transaction or CIP error.
    pub fn take_result(&mut self, out: &mut [u8]) -> Result<Option<Group2Outcome>, ClientError> {
        self.sync_explicit_completion();
        if self.explicit.has_result() {
            let service = self.explicit.service() | service::REPLY_BIT;
            return self
                .explicit
                .take_response(out)
                .map(|opt| opt.map(|len| Group2Outcome::Explicit { service, len }));
        }
        if let Some(poll_res) = self.poll_result {
            return match poll_res {
                Ok(required) if out.len() < usize::from(required) => {
                    Err(ClientError::BufferTooSmall { required })
                }
                Ok(n) => {
                    let len = usize::from(n);
                    let src = self
                        .poll_rx_buf
                        .get(..len)
                        .ok_or(ClientError::MalformedResponse)?;
                    let dst = out
                        .get_mut(..len)
                        .ok_or(ClientError::BufferTooSmall { required: n })?;
                    dst.copy_from_slice(src);
                    self.poll_result = None;
                    Ok(Some(Group2Outcome::Poll { len }))
                }
                Err(err) => {
                    self.poll_result = None;
                    Err(err)
                }
            };
        }
        match self.session.take_result() {
            None => Ok(None),
            Some(Ok(Group2MgmtReply::Allocated { format, raw_format })) => {
                Ok(Some(Group2Outcome::Allocated { format, raw_format }))
            }
            Some(Ok(Group2MgmtReply::Released)) => {
                self.explicit.reset();
                Ok(Some(Group2Outcome::Released))
            }
            Some(Ok(Group2MgmtReply::Explicit)) => Err(ClientError::MalformedResponse),
            Some(Err(err)) => Err(err),
        }
    }

    fn idle(&self) -> Result<(), ClientError> {
        if self.session.is_busy()
            || self.poll_tx.is_some()
            || self.poll_result.is_some()
            || self.explicit.is_busy()
            || self.explicit.has_result()
        {
            Err(ClientError::Busy)
        } else {
            Ok(())
        }
    }

    /// Sends a connected explicit request in the negotiated `DeviceNet` body format (Vol. 3 §2-7.3.1).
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
        let kind = classify_explicit(request)?;
        self.session
            .start_exchange(|route| self.explicit.start(route, request))?;
        self.pending_explicit = Some(kind);
        self.explicit.on_time(self.session.now_ms());
        self.sync_head_tx();
        Ok(())
    }

    /// Writes the Poll Connection Expected Packet Rate (Class `0x05`, Instance `2`, Attribute `9`).
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::NotConnected`] if Poll was not allocated, or
    /// the same errors as [`Self::explicit`].
    pub fn configure_poll(&mut self, expected_packet_rate_ms: u16) -> Result<(), ClientError> {
        if !self.session.allocation().contains(AllocationChoice::POLL) {
            return Err(ClientError::NotConnected);
        }
        self.explicit(Request::set_attribute(
            POLL_EPR.class,
            POLL_EPR.instance,
            attr::connection::EXPECTED_PACKET_RATE,
            &expected_packet_rate_ms.to_le_bytes(),
        ))
    }

    /// Submits one Poll output Assembly, or an empty idle command, up to `IO_CAP` bytes.
    ///
    /// Fragments automatically when `output.len() > 8` or the learned/configured output size `> 8`.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if another transaction or result is pending,
    /// [`ClientError::PollNotConfigured`] before Poll EPR setup completes,
    /// [`ClientError::NotConnected`] if not ready, or [`ClientError::TooLarge`]
    /// if `output` or the configured/learned Poll sizes exceed `IO_CAP`.
    pub fn poll(&mut self, output: &[u8]) -> Result<(), ClientError> {
        self.idle()?;
        match self.session.state() {
            Group2State::Ready if self.session.allocation().contains(AllocationChoice::POLL) => {}
            Group2State::ConfiguringPoll => return Err(ClientError::PollNotConfigured),
            _ => return Err(ClientError::NotConnected),
        }
        if output.len() > IO_CAP
            || self
                .poll_output_size
                .is_some_and(|s| output.len() > usize::from(s) || usize::from(s) > IO_CAP)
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
        let cmd_id = Group2Message::IoCommand.can_id(self.session.remote());
        if !fragmented {
            self.poll_tx_frag = None;
            self.poll_tx_len = 0;
            let frame = CanFrame::new(cmd_id, output).map_err(|_err| ClientError::TooLarge)?;
            self.poll_tx_token = self.poll_tx_token.next();
            self.poll_tx = Some(Transaction::new((), frame, self.poll_tx_token));
            self.sync_head_tx();
            return Ok(());
        }
        self.poll_tx_len = u16::try_from(output.len()).map_err(|_err| ClientError::TooLarge)?;
        let tx_slice = self
            .poll_tx_buf
            .get_mut(..output.len())
            .ok_or(ClientError::TooLarge)?;
        tx_slice.copy_from_slice(output);
        let mut frag = IoFragmenter::new();
        let first = frag
            .next_frame(cmd_id, tx_slice)
            .map_err(|_err| ClientError::TooLarge)?
            .ok_or(ClientError::TooLarge)?;
        self.poll_tx_frag = Some(frag);
        self.poll_tx_token = self.poll_tx_token.next();
        self.poll_tx = Some(Transaction::new((), first, self.poll_tx_token));
        self.sync_head_tx();
        Ok(())
    }

    /// Releases the predefined connection set via the Group 2 unconnected port (§3-5.3, §3-14).
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if another transaction or result is pending,
    /// or [`ClientError::NotConnected`] if the session is already closed.
    pub fn release(&mut self) -> Result<(), ClientError> {
        self.idle()?;
        let res = self.session.release();
        self.sync_head_tx();
        res
    }

    /// Notify loss of link admission after the driver withdraws its TX mailbox.
    /// Already completed replies remain available via [`Self::take_result`].
    pub fn link_lost(&mut self) {
        self.explicit.link_lost();
        self.pending_explicit = None;
        self.head_tx = None;
        self.poll_tx_frag = None;
        self.poll_rx.reset();
        self.poll_tx_token = self.poll_tx_token.next();
        if self.poll_tx.take().is_some() {
            self.poll_result = Some(Err(ClientError::LinkLost));
        }
        self.session.link_lost();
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
            self.session.set_state(Group2State::Uncertain);
            return;
        }
        // The EPR Set response carries the actual UINT even if the device
        // rounded the value (Vol. 3 §3-5.2 step 5). Both sizes are UINT as well.
        if op != PendingExplicit::Explicit {
            self.explicit.expect_payload_len(2);
        }
        match op {
            PendingExplicit::Explicit => {}
            PendingExplicit::ConfigurePoll => {
                if self.explicit.succeeded() && self.session.state() == Group2State::ConfiguringPoll
                {
                    self.session.set_state(Group2State::Ready);
                }
            }
            // Store the reported size unconditionally so `poll()` rejects oversized
            // fragmented devices with `ClientError::TooLarge` instead of misparsing fragments.
            PendingExplicit::QueryPollInSize => {
                if let Some(size) = self.explicit.peek_u16() {
                    self.poll_input_size = Some(size);
                }
            }
            PendingExplicit::QueryPollOutSize => {
                if let Some(size) = self.explicit.peek_u16() {
                    self.poll_output_size = Some(size);
                }
            }
        }
    }

    fn receive_poll(&mut self, frame: &CanFrame) -> Result<Option<usize>, ClientError> {
        // The negotiated size, not the received DLC, selects fragmentation.
        let size = self
            .poll_input_size
            .map_or(IO_CAP.min(can_id::MAX_DLC), usize::from);
        let buffer = self
            .poll_rx_buf
            .get_mut(..size)
            .ok_or(ClientError::TooLarge)?;
        if size > can_id::MAX_DLC {
            return Ok(self.poll_rx.receive(frame, buffer).map(<[u8]>::len));
        }
        let data = frame.data();
        let dst = buffer.get_mut(..data.len()).ok_or(ClientError::TooLarge)?;
        dst.copy_from_slice(data);
        Ok(Some(data.len()))
    }

    fn finish_poll(&mut self, result: Result<usize, ClientError>) {
        self.poll_tx = None;
        self.poll_tx_frag = None;
        self.poll_rx.reset();
        self.poll_result =
            Some(result.and_then(|len| u16::try_from(len).map_err(|_err| ClientError::TooLarge)));
    }

    fn has_pending_for(&self, src: TxSource) -> bool {
        match src {
            TxSource::Explicit => self.explicit.pending_tx().is_some(),
            TxSource::Session => self.session.pending_tx().is_some(),
            TxSource::Poll => self
                .poll_tx
                .as_ref()
                .and_then(Transaction::pending_tx)
                .is_some(),
        }
    }

    fn sync_head_tx(&mut self) {
        if let Some(src) = self.head_tx
            && self.has_pending_for(src)
        {
            return;
        }
        self.head_tx = if self.explicit.pending_tx().is_some() {
            Some(TxSource::Explicit)
        } else if self.session.pending_tx().is_some() {
            Some(TxSource::Session)
        } else if self
            .poll_tx
            .as_ref()
            .and_then(Transaction::pending_tx)
            .is_some()
        {
            Some(TxSource::Poll)
        } else {
            None
        };
    }
}

fn classify_explicit(request: Request<'_>) -> Result<PendingExplicit, ClientError> {
    if (request.path.class == class_id::DEVICENET
        && request.path.instance == 1
        && matches!(
            request.service,
            service::ALLOCATE_MASTER_SLAVE | service::RELEASE_MASTER_SLAVE
        ))
        || (request.service == service::DELETE
            && request.path.class == class_id::CONNECTION
            && request.path.instance == connection::INSTANCE_EXPLICIT)
    {
        return Err(ClientError::InvalidRequest);
    }
    Ok(
        if request.service == service::SET_ATTRIBUTE_SINGLE
            && request.path == POLL_EPR
            && request.data.len() == 2
        {
            PendingExplicit::ConfigurePoll
        } else if request.service == service::GET_ATTRIBUTE_SINGLE && request.path == POLL_IN_SIZE {
            PendingExplicit::QueryPollInSize
        } else if request.service == service::GET_ATTRIBUTE_SINGLE && request.path == POLL_OUT_SIZE
        {
            PendingExplicit::QueryPollOutSize
        } else {
            PendingExplicit::Explicit
        },
    )
}

impl<const EXP_CAP: usize, const IO_CAP: usize> Node for Group2Client<EXP_CAP, IO_CAP> {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        self.session.on_frame(frame)?;
        if let Some(tx) = &self.poll_tx
            && self.poll_tx_frag.is_none()
            && tx.deadline().is_some()
            && frame.id() == Group1Message::Poll.can_id(self.session.remote())
            && let Some(result) = self.receive_poll(frame).transpose()
        {
            self.finish_poll(result);
        }
        self.explicit.on_frame(frame)?;
        self.sync_explicit_completion();
        self.sync_head_tx();
        Ok(())
    }

    fn on_time(&mut self, now_ms: u64) {
        self.session.on_time(now_ms);
        let now = self.session.now_ms();
        if let Some(tx) = &mut self.poll_tx
            && tx.timed_out(now, RetryPolicy::Never, &mut self.poll_tx_token)
        {
            // Replaying an application output may duplicate a side effect.
            self.session.set_state(Group2State::Uncertain);
            self.finish_poll(Err(ClientError::Timeout));
        }
        self.explicit.on_time(now);
        self.sync_explicit_completion();
        self.sync_head_tx();
    }

    fn next_deadline(&self) -> Option<u64> {
        self.session
            .next_deadline()
            .into_iter()
            .chain(self.poll_tx.as_ref().and_then(Transaction::deadline))
            .chain(self.explicit.next_deadline())
            .min()
    }

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        match self.head_tx? {
            TxSource::Explicit => self.explicit.pending_tx().map(|tx| PendingTx {
                token: tag_token(TAG_EXPLICIT, tx.token),
                frame: tx.frame,
            }),
            TxSource::Session => self.session.pending_tx().map(|tx| PendingTx {
                token: tag_token(TAG_SESSION, tx.token),
                frame: tx.frame,
            }),
            TxSource::Poll => self.poll_tx.as_ref()?.pending_tx().map(|tx| PendingTx {
                token: tag_token(TAG_POLL, tx.token),
                frame: tx.frame,
            }),
        }
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        let completion = match token_tag(token) {
            TAG_EXPLICIT => {
                if self.head_tx != Some(TxSource::Explicit) {
                    return TxCompletion::Stale;
                }
                let Some(pending) = self.explicit.pending_tx() else {
                    return TxCompletion::Stale;
                };
                if !matches_tagged_token(token, TAG_EXPLICIT, pending.token) {
                    return TxCompletion::Stale;
                }
                let completion = self.explicit.complete_tx(pending.token, outcome);
                self.sync_explicit_completion();
                if outcome == TxOutcome::Sent && self.head_tx == Some(TxSource::Explicit) {
                    self.head_tx = None;
                }
                completion
            }
            TAG_SESSION => {
                if self.head_tx != Some(TxSource::Session) {
                    return TxCompletion::Stale;
                }
                let Some(pending) = self.session.pending_tx() else {
                    return TxCompletion::Stale;
                };
                if !matches_tagged_token(token, TAG_SESSION, pending.token) {
                    return TxCompletion::Stale;
                }
                let completion = self.session.complete_tx(pending.token, outcome);
                if outcome == TxOutcome::Sent && self.head_tx == Some(TxSource::Session) {
                    self.head_tx = None;
                }
                completion
            }
            TAG_POLL => {
                if self.head_tx != Some(TxSource::Poll) {
                    return TxCompletion::Stale;
                }
                let Some(tx) = &mut self.poll_tx else {
                    return TxCompletion::Stale;
                };
                let Some(pending) = tx.pending_tx() else {
                    return TxCompletion::Stale;
                };
                if !matches_tagged_token(token, TAG_POLL, pending.token) {
                    return TxCompletion::Stale;
                }
                if outcome != TxOutcome::Sent {
                    return TxCompletion::Applied;
                }
                if let Some(frag) = &mut self.poll_tx_frag {
                    let cmd_id = Group2Message::IoCommand.can_id(self.session.remote());
                    if let Some(snapshot) = self.poll_tx_buf.get(..usize::from(self.poll_tx_len))
                        && let Ok(Some(next)) = frag.next_frame(cmd_id, snapshot)
                    {
                        tx.replace_frame(next, &mut self.poll_tx_token);
                        if self.head_tx == Some(TxSource::Poll) {
                            self.head_tx = None;
                        }
                        self.sync_head_tx();
                        return TxCompletion::Applied;
                    }
                    self.poll_tx_frag = None;
                }
                let (completion, _) = tx.complete_tx(
                    pending.token,
                    self.session.now_ms(),
                    TxOutcome::Sent,
                    &mut self.poll_tx_token,
                );
                if self.head_tx == Some(TxSource::Poll) {
                    self.head_tx = None;
                }
                completion
            }
            _ => return TxCompletion::Stale,
        };
        self.sync_head_tx();
        completion
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::size_of;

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

    fn allocate_and_learn_poll_sizes() -> Group2Client<32, 16> {
        let local = MacId::new(1).unwrap();
        let remote = MacId::new(2).unwrap();
        let mut client = Group2Client::<32, 16>::allocate_prequalified(local, remote).unwrap();
        let alloc = send(&mut client);
        assert_eq!(
            alloc,
            CanFrame::from_raw(0x416, &[1, 0x4b, 3, 1, 3, 1]).unwrap()
        );
        client
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        let mut out = [0u8; 32];
        assert_eq!(
            client.take_result(&mut out),
            Ok(Some(Group2Outcome::Allocated {
                format: MessageBodyFormat::EightEight,
                raw_format: 0,
            }))
        );
        assert_eq!(client.state(), Group2State::ConfiguringPoll);

        // Read Class 5 Instance 2 Attr 7 (produced = 15) and Attr 8 (consumed = 15).
        client
            .explicit(Request {
                service: 0x0e,
                path: POLL_IN_SIZE,
                data: &[],
            })
            .unwrap();
        let q_in = send(&mut client);
        assert_eq!(q_in.id().raw(), 0x414);
        client
            .on_frame(&CanFrame::from_raw(0x413, &[q_in.data()[0], 0x8e, 15, 0]).unwrap())
            .unwrap();
        assert_eq!(
            client.take_result(&mut out),
            Ok(Some(Group2Outcome::Explicit {
                service: 0x8e,
                len: 2,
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
            .on_frame(&CanFrame::from_raw(0x413, &[q_out.data()[0], 0x8e, 15, 0]).unwrap())
            .unwrap();
        client.take_result(&mut out).unwrap();
        client
    }

    #[test]
    fn group2_client_footprint_fits_ffi_storage() {
        let sz_64_16 = size_of::<Group2Client<64, 16>>();
        let sz_64_255 = size_of::<Group2Client<64, 255>>();
        assert!(sz_64_16 <= 512, "Group2Client<64,16>={sz_64_16}");
        assert!(sz_64_255 <= 960, "Group2Client<64,255>={sz_64_255}");
    }

    #[test]
    fn group2_client_handles_fragmented_explicit_and_fragmented_poll() {
        // Vol. 3 Ed. 1.16 §§2-9.2, 2-9.3, 3-5, 3-11.
        let mut client = allocate_and_learn_poll_sizes();
        let mut out = [0u8; 32];

        client
            .explicit(Request::set_attribute(4, 9, 3, &[1, 2, 3, 4, 5, 6]))
            .unwrap();
        let f0 = send(&mut client);
        let hdr = f0.data()[0] & 0x7f;
        assert_eq!(f0.data(), &[hdr | 0x80, 0x00, 0x10, 4, 9, 3, 1, 2]);
        client
            .on_frame(&CanFrame::from_raw(0x413, &[hdr | 0x80, 0xc0, 0]).unwrap())
            .unwrap();
        let f1 = send(&mut client);
        assert_eq!(f1.data(), &[hdr | 0x80, 0x81, 3, 4, 5, 6]);
        client
            .on_frame(&CanFrame::from_raw(0x413, &[hdr | 0x80, 0xc1, 0]).unwrap())
            .unwrap();
        client
            .on_frame(&CanFrame::from_raw(0x413, &[hdr | 0x80, 0x00, 0x90, 9, 8, 7, 6, 5]).unwrap())
            .unwrap();
        assert_eq!(send(&mut client).data(), &[hdr | 0x80, 0xc0, 0]);
        client
            .on_frame(&CanFrame::from_raw(0x413, &[hdr | 0x80, 0x81, 4, 3, 2]).unwrap())
            .unwrap();
        assert_eq!(send(&mut client).data(), &[hdr | 0x80, 0xc1, 0]);
        assert_eq!(
            client.take_result(&mut out),
            Ok(Some(Group2Outcome::Explicit {
                service: 0x90,
                len: 8,
            }))
        );
        assert_eq!(&out[..8], &[9, 8, 7, 6, 5, 4, 3, 2]);

        client.configure_poll(100).unwrap();
        let epr = send(&mut client);
        client
            .on_frame(&CanFrame::from_raw(0x413, &[epr.data()[0], 0x90, 100, 0]).unwrap())
            .unwrap();
        client.take_result(&mut out).unwrap();
        assert_eq!(client.state(), Group2State::Ready);

        let tx_img = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        client.poll(&tx_img).unwrap();
        assert_eq!(
            send(&mut client),
            CanFrame::from_raw(0x415, &[0x00, 1, 2, 3, 4, 5, 6, 7]).unwrap()
        );
        assert!(client.next_deadline().is_none());
        assert_eq!(
            send(&mut client),
            CanFrame::from_raw(0x415, &[0x41, 8, 9, 10, 11, 12, 13, 14]).unwrap()
        );
        assert!(client.next_deadline().is_none());
        assert_eq!(
            send(&mut client),
            CanFrame::from_raw(0x415, &[0x82, 15]).unwrap()
        );
        assert!(client.next_deadline().is_some());

        client
            .on_frame(
                &CanFrame::from_raw(0x3c2, &[0x00, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa])
                    .unwrap(),
            )
            .unwrap();
        client
            .on_frame(
                &CanFrame::from_raw(0x3c2, &[0x41, 0xbb, 0xbb, 0xbb, 0xbb, 0xbb, 0xbb, 0xbb])
                    .unwrap(),
            )
            .unwrap();
        assert!(!client.has_result());
        client
            .on_frame(&CanFrame::from_raw(0x3c2, &[0x82, 0xcc]).unwrap())
            .unwrap();
        assert_eq!(
            client.take_result(&mut out),
            Ok(Some(Group2Outcome::Poll { len: 15 }))
        );
        assert_eq!(
            &out[..15],
            &[
                0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xbb, 0xbb, 0xbb, 0xbb, 0xbb, 0xbb, 0xbb,
                0xcc
            ]
        );

        client.poll(&[]).unwrap();
        assert_eq!(
            send(&mut client),
            CanFrame::from_raw(0x415, &[0x3f]).unwrap()
        );
    }

    #[test]
    fn oversized_learned_poll_input_rejects_poll_instead_of_corrupting_fragments() {
        let local = MacId::new(1).unwrap();
        let remote = MacId::new(2).unwrap();
        let mut client =
            Group2Client::<32, 16>::attach(local, remote, MessageBodyFormat::EightEight).unwrap();
        client
            .explicit(Request {
                service: 0x0e,
                path: POLL_IN_SIZE,
                data: &[],
            })
            .unwrap();
        let q_in = send(&mut client);
        // Peer advertises 32-byte Poll input, exceeding IO_CAP = 16.
        client
            .on_frame(&CanFrame::from_raw(0x413, &[q_in.data()[0], 0x8e, 32, 0]).unwrap())
            .unwrap();
        let mut out = [0u8; 32];
        client.take_result(&mut out).unwrap();
        assert_eq!(client.poll(&[]), Err(ClientError::TooLarge));
    }

    #[test]
    fn late_allocate_response_delivers_on_retry_tx_completion() {
        let local = MacId::new(1).unwrap();
        let remote = MacId::new(2).unwrap();
        let mut client = Group2Client::<32, 16>::allocate_prequalified(local, remote).unwrap();
        send(&mut client);
        client.on_time(1_000);
        // Retry frame is now staged; late response to first Allocate arrives.
        client
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        assert!(!client.has_result());
        // Driver cancels retry with TxOutcome::Retry; late reply must now complete.
        let token = client.pending_tx().unwrap().token;
        assert_eq!(
            client.complete_tx(token, TxOutcome::Retry),
            TxCompletion::Applied
        );
        let mut out = [0u8; 8];
        assert_eq!(
            client.take_result(&mut out),
            Ok(Some(Group2Outcome::Allocated {
                format: MessageBodyFormat::EightEight,
                raw_format: 0,
            }))
        );
        assert_eq!(client.state(), Group2State::ConfiguringPoll);
    }

    #[test]
    fn tx_mailbox_pins_poll_and_session_across_concurrent_duplicate_explicit_ack() {
        let local = MacId::new(1).unwrap();
        let remote = MacId::new(2).unwrap();
        let mut client = Group2Client::<32, 16>::allocate_prequalified(local, remote).unwrap();
        let _ = send(&mut client);
        client
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        let mut out = [0u8; 32];
        client.take_result(&mut out).unwrap();

        client.configure_poll(100).unwrap();
        let epr = send(&mut client);
        client
            .on_frame(&CanFrame::from_raw(0x413, &[epr.data()[0], 0x90, 100, 0]).unwrap())
            .unwrap();
        client.take_result(&mut out).unwrap();
        // Read a fragmented product name to retain a duplicate-final receipt.
        client.explicit(Request::get_attribute(1, 1, 7)).unwrap();
        let hdr = send(&mut client).data()[0];
        client
            .on_frame(&CanFrame::from_raw(0x413, &[hdr | 0x80, 0x00, 0x8e, 6, 2, 3, 4, 5]).unwrap())
            .unwrap();
        assert_eq!(send(&mut client).data(), &[hdr | 0x80, 0xc0, 0]);
        let dup_last = CanFrame::from_raw(0x413, &[hdr | 0x80, 0x81, 6, 7]).unwrap();
        client.on_frame(&dup_last).unwrap();
        assert_eq!(send(&mut client).data(), &[hdr | 0x80, 0xc1, 0]);
        client.take_result(&mut out).unwrap();
        assert_eq!(client.state(), Group2State::Ready);

        // Start Poll TX and capture its token before driver completes it.
        client.poll(&[0xaa, 0xbb]).unwrap();
        let poll_pending = client.pending_tx().unwrap();
        let poll_tok = poll_pending.token;
        assert_eq!(poll_pending.frame.id().raw(), 0x415);

        // Duplicate final explicit fragment arrives while Poll is in the driver mailbox.
        client.on_frame(&dup_last).unwrap();
        // Head stays pinned to Poll until complete_tx retires it.
        assert_eq!(client.pending_tx().unwrap().token, poll_tok);
        assert_eq!(
            client.complete_tx(poll_tok, TxOutcome::Sent),
            TxCompletion::Applied
        );
        // Queued explicit ACK is now handed out cleanly.
        let ack_pending = client.pending_tx().unwrap();
        assert_eq!(ack_pending.frame.data(), &[hdr | 0x80, 0xc1, 0]);
        let ack_tok = ack_pending.token;
        assert_eq!(
            client.complete_tx(ack_tok, TxOutcome::Sent),
            TxCompletion::Applied
        );

        // Complete Poll RX, then repeat race with Session Release.
        client
            .on_frame(&CanFrame::from_raw(0x3c2, &[0x11, 0x22]).unwrap())
            .unwrap();
        client.take_result(&mut out).unwrap();

        client.release().unwrap();
        let rel_pending = client.pending_tx().unwrap();
        let rel_tok = rel_pending.token;
        assert_eq!(rel_pending.frame.id().raw(), 0x416);
        client.on_frame(&dup_last).unwrap();
        assert_eq!(client.pending_tx().unwrap().token, rel_tok);
        assert_eq!(
            client.complete_tx(rel_tok, TxOutcome::Sent),
            TxCompletion::Applied
        );
        let second_ack = client.pending_tx().unwrap();
        assert_eq!(second_ack.frame.data(), &[hdr | 0x80, 0xc1, 0]);
        let second_ack_token = second_ack.token;
        assert_eq!(
            client.complete_tx(second_ack_token, TxOutcome::Sent),
            TxCompletion::Applied
        );
    }

    #[test]
    fn oversized_unfragmented_poll_input_returns_too_large() {
        let local = MacId::new(1).unwrap();
        let remote = MacId::new(2).unwrap();
        let mut client =
            Group2Client::<32, 16>::attach(local, remote, MessageBodyFormat::EightEight).unwrap();
        client
            .set_poll_sizes(PollSizes {
                input: 4,
                output: 4,
            })
            .unwrap();
        client.poll(&[1, 2, 3, 4]).unwrap();
        send(&mut client);
        client
            .on_frame(&CanFrame::from_raw(0x3c2, &[1, 2, 3, 4, 5]).unwrap())
            .unwrap();
        let mut out = [0u8; 16];
        assert_eq!(client.take_result(&mut out), Err(ClientError::TooLarge));
    }

    #[test]
    fn release_with_ack_suppress_strips_reserved_bit() {
        let proof =
            Group2Prequalified::assume(MacId::new(1).unwrap(), MacId::new(2).unwrap()).unwrap();
        let mut client = Group2Client::<32, 16>::allocate_set(
            proof,
            AllocationChoice::EXPLICIT
                .union(AllocationChoice::COS)
                .union(AllocationChoice::ACK_SUPPRESS),
        )
        .unwrap();
        let _ = send(&mut client);
        client
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        let mut out = [0u8; 16];
        client.take_result(&mut out).unwrap();

        client.release().unwrap();
        let rel = send(&mut client);
        assert_eq!(rel.id().raw(), 0x416);
        assert_eq!(rel.data()[1], 0x4c);
        assert_eq!(
            rel.data()[4],
            (AllocationChoice::EXPLICIT.union(AllocationChoice::COS)).bits()
        );
        assert_eq!(rel.data()[4] & AllocationChoice::ACK_SUPPRESS.bits(), 0);
    }

    #[test]
    fn explicit_guards_against_delete_on_connection_instance_one() {
        let local = MacId::new(1).unwrap();
        let remote = MacId::new(2).unwrap();
        let mut client =
            Group2Client::<32, 16>::attach(local, remote, MessageBodyFormat::EightEight).unwrap();
        assert_eq!(
            client.explicit(Request {
                service: service::DELETE,
                path: ObjectPath::instance(class_id::CONNECTION, connection::INSTANCE_EXPLICIT),
                data: &[],
            }),
            Err(ClientError::InvalidRequest)
        );
    }
}
