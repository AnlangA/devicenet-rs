//! Common explicit message encoding helpers and driver transaction timing.
use crate::RESPONSE_WAIT_MS;
use core::fmt;
use devicenet_core::{CanFrame, CipError, MessageBodyFormat, Request, TxOutcome};

/// Errors returned by [`crate::Group2Client`], [`crate::UcmmClient`], and [`crate::ExplicitExchange`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ClientError {
    /// Local and remote MAC IDs are identical.
    InvalidAddress,
    /// Request parameters or target path violate client constraints.
    InvalidRequest,
    /// Encoded message or response payload exceeds the available buffer capacity.
    TooLarge,
    /// Another operation or unconsumed result is already pending.
    Busy,
    /// The underlying connection is not open or ready for this operation.
    NotConnected,
    /// The Poll connection EPR has not been configured yet.
    PollNotConfigured,
    /// The peer negotiated an unsupported DeviceNet message body format.
    UnsupportedFormat,
    /// A management reply was unexpectedly fragmented.
    FragmentedResponse,
    /// The peer sent a syntactically invalid response frame.
    MalformedResponse,
    /// No valid response arrived before the transaction deadline expired.
    Timeout,
    /// Link admission was lost while a transaction was in flight.
    LinkLost,
    /// The remote node returned a CIP Error Response (`0x94`).
    Remote {
        /// CIP general status code.
        general: u8,
        /// DeviceNet additional status code (`0xFF` when none).
        additional: u8,
    },
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAddress => f.write_str("invalid MAC address"),
            Self::InvalidRequest => f.write_str("invalid explicit request"),
            Self::TooLarge => f.write_str("message or buffer too large"),
            Self::Busy => f.write_str("client busy"),
            Self::NotConnected => f.write_str("client not connected"),
            Self::PollNotConfigured => f.write_str("poll connection not configured"),
            Self::UnsupportedFormat => f.write_str("unsupported message body format"),
            Self::FragmentedResponse => f.write_str("unexpected fragmented response"),
            Self::MalformedResponse => f.write_str("malformed response"),
            Self::Timeout => f.write_str("transaction timed out"),
            Self::LinkLost => f.write_str("link lost"),
            Self::Remote {
                general,
                additional,
            } => write!(
                f,
                "remote error (general 0x{general:02x}, additional 0x{additional:02x})"
            ),
        }
    }
}

impl core::error::Error for ClientError {}

/// Completed operation response metadata returned by [`crate::Group2Client`] and [`crate::UcmmClient`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ClientResponse {
    /// CIP reply service code (or `0` for Poll I/O responses).
    pub service: u8,
    /// Number of payload bytes written into the caller's output buffer.
    pub len: usize,
    /// Connection Object instance associated with the completed operation.
    pub instance: u16,
}

pub(crate) fn decode_format(byte: u8) -> Result<MessageBodyFormat, ClientError> {
    // Vol. 3 Ed. 1.16 §3-5.1.4: reserved high nibble is ignored.
    MessageBodyFormat::decode_nibble(byte).ok_or(ClientError::UnsupportedFormat)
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
    id: u16,
    header: u8,
    request: Request<'_>,
) -> Result<CanFrame, ClientError> {
    let mut frame = [0; 8];
    frame[0] = header;
    let n = encode_request(format, request, &mut frame[1..])?;
    CanFrame::new(id, &frame[..=n]).map_err(|_| ClientError::TooLarge)
}

/// Match the negotiated response route and XID before decoding the service body.
pub(crate) fn matches_explicit(frame: &CanFrame, id: u16, header: u8, success: u8) -> bool {
    use devicenet_core::protocol::{
        fragment::{EXPLICIT_FRAG_BIT, EXPLICIT_HEADER_MASK},
        service::ERROR_RESPONSE,
    };
    let [received, service, ..] = frame.data() else {
        return false;
    };
    frame.id() == id
        && received & EXPLICIT_HEADER_MASK == header
        && (received & EXPLICIT_FRAG_BIT != 0
            || *service == success
            || (*service == ERROR_RESPONSE && frame.data().len() == 4))
}

pub(crate) struct Transaction<O> {
    pub(crate) operation: O,
    pub(crate) frame: CanFrame,
    deadline: u64,
    has_deadline: bool,
    retry: bool,
    late_response: Option<CanFrame>,
}

impl<O> Transaction<O> {
    pub(crate) fn new(operation: O, frame: CanFrame) -> Self {
        Self {
            operation,
            frame,
            deadline: 0,
            has_deadline: false,
            retry: false,
            late_response: None,
        }
    }

    pub(crate) fn deadline(&self) -> Option<u64> {
        self.has_deadline.then_some(self.deadline)
    }

    pub(crate) fn pending_tx(&self) -> Option<&CanFrame> {
        (!self.has_deadline).then_some(&self.frame)
    }

    pub(crate) fn receive(&mut self, frame: CanFrame) -> Option<CanFrame> {
        if self.has_deadline {
            return Some(frame);
        }
        if self.retry && self.late_response.is_none() {
            // A late response cannot replace a retry already owned by the CAN mailbox.
            self.late_response = Some(frame);
        }
        None
    }

    pub(crate) fn tx_result(&mut self, now: u64, outcome: TxOutcome) -> Option<CanFrame> {
        if self.has_deadline {
            return None;
        }
        if let Some(frame) = self.late_response.take() {
            return Some(frame);
        }
        if outcome == TxOutcome::Sent {
            self.deadline = now.saturating_add(RESPONSE_WAIT_MS);
            self.has_deadline = true;
        }
        None
    }

    pub(crate) fn timed_out(&mut self, now: u64, retry_once: bool) -> bool {
        if !self.has_deadline || now < self.deadline {
            return false;
        }
        if retry_once && !self.retry {
            self.retry = true;
            self.has_deadline = false;
            return false;
        }
        true
    }
}
