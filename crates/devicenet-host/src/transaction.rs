//! Common explicit message encoding helpers, errors, and driver transaction timing.

use crate::RESPONSE_WAIT_MS;
use core::error::Error;
use core::fmt;
use devicenet_core::protocol::{
    fragment::{EXPLICIT_FRAG_BIT, EXPLICIT_HEADER_MASK},
    service::ERROR_RESPONSE,
};
use devicenet_core::{
    CanFrame, CanId, CipError, ExplicitError, MessageBodyFormat, PendingTx, Request, TxCompletion,
    TxOutcome, TxToken,
};

/// Errors returned by [`crate::Group2Client`], [`crate::UcmmClient`], and [`crate::ExplicitExchange`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ClientError {
    /// Local and remote MAC IDs are identical.
    InvalidAddress,
    /// Request parameters or target path violate client constraints.
    InvalidRequest,
    /// Encoded request or incoming remote payload exceeds internal buffer capacity.
    TooLarge,
    /// Caller's output buffer is smaller than the completed payload; the result is retained.
    BufferTooSmall {
        /// Exact payload byte count required to consume the pending response.
        required: u16,
    },
    /// Another operation or unconsumed result is already pending.
    Busy,
    /// The underlying connection is not open or ready for this operation.
    NotConnected,
    /// The Poll connection EPR has not been configured yet.
    PollNotConfigured,
    /// The peer negotiated an unsupported `DeviceNet` message body format.
    UnsupportedFormat,
    /// A management reply was unexpectedly fragmented.
    FragmentedResponse,
    /// The peer rejected an explicit fragment with a non-OK, non-overflow ACK status.
    FragmentRejected {
        /// Fragment acknowledgment status byte returned by the peer (`0x02..=0xFF`).
        status: u8,
    },
    /// The peer sent a syntactically invalid response frame.
    MalformedResponse,
    /// The negotiated COS/Cyclic input period leaves no time before the
    /// configured input watchdog expires. The scanner did not attach I/O.
    WatchdogConflict {
        /// Actual Expected Packet Rate reported by Connection instance 4.
        epr_ms: u16,
    },
    /// No valid response arrived before the transaction deadline expired.
    Timeout,
    /// Link admission was lost while a transaction was in flight.
    LinkLost,
    /// The remote node returned a CIP Error Response (`0x94`).
    Remote(ExplicitError),
}

impl From<ExplicitError> for ClientError {
    fn from(err: ExplicitError) -> Self {
        Self::Remote(err)
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAddress => f.write_str("invalid MAC address"),
            Self::InvalidRequest => f.write_str("invalid explicit request"),
            Self::TooLarge => f.write_str("message exceeds buffer capacity"),
            Self::BufferTooSmall { required } => {
                write!(f, "output buffer too small (need {required} bytes)")
            }
            Self::Busy => f.write_str("client busy"),
            Self::NotConnected => f.write_str("client not connected"),
            Self::PollNotConfigured => f.write_str("poll connection not configured"),
            Self::UnsupportedFormat => f.write_str("unsupported message body format"),
            Self::FragmentedResponse => f.write_str("unexpected fragmented response"),
            Self::FragmentRejected { status } => {
                write!(f, "explicit fragment rejected (status 0x{status:02x})")
            }
            Self::MalformedResponse => f.write_str("malformed response"),
            Self::WatchdogConflict { epr_ms } => {
                write!(
                    f,
                    "negotiated EPR of {epr_ms} ms conflicts with input watchdog"
                )
            }
            Self::Timeout => f.write_str("transaction timed out"),
            Self::LinkLost => f.write_str("link lost"),
            Self::Remote(err) => write!(f, "remote error: {err}"),
        }
    }
}

impl Error for ClientError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Remote(err) => Some(err),
            _ => None,
        }
    }
}

pub(crate) const fn decode_format(byte: u8) -> Result<MessageBodyFormat, ClientError> {
    // Vol. 3 Ed. 1.16 §3-5.1.4: reserved high nibble is ignored.
    match MessageBodyFormat::decode_nibble(byte) {
        Some(format) => Ok(format),
        None => Err(ClientError::UnsupportedFormat),
    }
}

pub(crate) const fn parse_remote_error(general: u8, additional: u8) -> ClientError {
    match ExplicitError::from_codes(general, additional) {
        Some(err) => ClientError::Remote(err),
        None => ClientError::MalformedResponse,
    }
}

pub(crate) fn encode_request(
    format: MessageBodyFormat,
    request: Request<'_>,
    out: &mut [u8],
) -> Result<usize, ClientError> {
    format
        .encode_request(request, out)
        .map_err(|err| match err {
            CipError::PathSegmentError | CipError::ReplyDataTooLarge => ClientError::TooLarge,
            _ => ClientError::InvalidRequest,
        })
}

pub(crate) fn encode_request_frame(
    format: MessageBodyFormat,
    id: CanId,
    header: u8,
    request: Request<'_>,
) -> Result<CanFrame, ClientError> {
    let mut frame = [0u8; 8];
    let [first, body @ ..] = &mut frame;
    *first = header;
    let n = encode_request(format, request, body)?;
    let slice = frame.get(..=n).ok_or(ClientError::TooLarge)?;
    CanFrame::new(id, slice).map_err(|_err| ClientError::TooLarge)
}

/// Match the negotiated response route and XID before decoding the service body.
pub(crate) fn matches_explicit(frame: &CanFrame, id: CanId, header: u8, success: u8) -> bool {
    let [received, service, ..] = frame.data() else {
        return false;
    };
    frame.id() == id
        && received & EXPLICIT_HEADER_MASK == header
        && (received & EXPLICIT_FRAG_BIT != 0
            || *service == success
            || (*service == ERROR_RESPONSE && frame.len() == 4))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RetryPolicy {
    Never,
    Once,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Attempt {
    Initial,
    Retried,
}

#[derive(Clone, Copy, Debug)]
enum TxPhase {
    Sending {
        token: TxToken,
        attempt: Attempt,
        late_response: Option<CanFrame>,
    },
    Waiting {
        deadline: u64,
        attempt: Attempt,
    },
}

/// Single-frame request transaction with optional one-shot retry and late-reply deferral.
///
/// Guarantees a CAN frame handed to a hardware driver stays pinned under its [`TxToken`]
/// until [`Self::complete_tx`] reports completion, even if a late reply to an earlier attempt
/// arrives while a retry sits in the transmit mailbox.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Transaction<O> {
    pub(crate) operation: O,
    pub(crate) frame: CanFrame,
    phase: TxPhase,
}

impl<O> Transaction<O> {
    pub(crate) const fn new(operation: O, frame: CanFrame, token: TxToken) -> Self {
        Self {
            operation,
            frame,
            phase: TxPhase::Sending {
                token,
                attempt: Attempt::Initial,
                late_response: None,
            },
        }
    }

    pub(crate) const fn deadline(&self) -> Option<u64> {
        match self.phase {
            TxPhase::Waiting { deadline, .. } => Some(deadline),
            TxPhase::Sending { .. } => None,
        }
    }

    pub(crate) const fn pending_tx(&self) -> Option<PendingTx<'_>> {
        match self.phase {
            TxPhase::Sending { token, .. } => Some(PendingTx {
                token,
                frame: &self.frame,
            }),
            TxPhase::Waiting { .. } => None,
        }
    }

    pub(crate) fn replace_frame(&mut self, frame: CanFrame, next_token: &mut TxToken) {
        self.frame = frame;
        if let TxPhase::Sending { token, .. } = &mut self.phase {
            *next_token = next_token.next();
            *token = *next_token;
        }
    }

    pub(crate) fn receive(&mut self, frame: CanFrame) -> Option<CanFrame> {
        match &mut self.phase {
            TxPhase::Waiting { .. } => Some(frame),
            TxPhase::Sending {
                attempt: Attempt::Retried,
                late_response,
                ..
            } if late_response.is_none() => {
                // A late response cannot replace a retry already owned by the CAN mailbox.
                *late_response = Some(frame);
                None
            }
            TxPhase::Sending { .. } => None,
        }
    }

    pub(crate) fn complete_tx(
        &mut self,
        supplied: TxToken,
        now: u64,
        outcome: TxOutcome,
        next_token: &mut TxToken,
    ) -> (TxCompletion, Option<CanFrame>) {
        let TxPhase::Sending {
            token,
            attempt,
            late_response,
        } = &mut self.phase
        else {
            return (TxCompletion::Stale, None);
        };
        if supplied != *token {
            return (TxCompletion::Stale, None);
        }
        if let Some(frame) = late_response.take() {
            *next_token = next_token.next();
            return (TxCompletion::Applied, Some(frame));
        }
        if outcome == TxOutcome::Sent {
            let attempt = *attempt;
            *next_token = next_token.next();
            self.phase = TxPhase::Waiting {
                deadline: now.saturating_add(RESPONSE_WAIT_MS),
                attempt,
            };
        }
        (TxCompletion::Applied, None)
    }

    pub(crate) fn timed_out(
        &mut self,
        now: u64,
        retry_policy: RetryPolicy,
        next_token: &mut TxToken,
    ) -> bool {
        let TxPhase::Waiting { deadline, attempt } = self.phase else {
            return false;
        };
        if now < deadline {
            return false;
        }
        if retry_policy == RetryPolicy::Once && attempt == Attempt::Initial {
            *next_token = next_token.next();
            self.phase = TxPhase::Sending {
                token: *next_token,
                attempt: Attempt::Retried,
                late_response: None,
            };
            return false;
        }
        true
    }
}
