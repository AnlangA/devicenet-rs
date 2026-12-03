//! Common explicit message encoding helpers and driver transaction timing.
use crate::RESPONSE_WAIT_MS;
use devicenet_core::{CanFrame, CipError, MessageBodyFormat, Request};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientError {
    InvalidAddress,
    InvalidRequest,
    TooLarge,
    Busy,
    NotConnected,
    PollNotConfigured,
    UnsupportedFormat,
    FragmentedResponse,
    MalformedResponse,
    Timeout,
    LinkLost,
    Remote { general: u8, additional: u8 },
}

/// Completed operation response metadata returned by `Group2Client` and `UcmmClient`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientResponse {
    pub service: u8,
    pub len: usize,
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
            CipError::InvalidParameter => ClientError::InvalidRequest,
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

    pub(crate) fn tx_result(&mut self, now: u64, sent: bool) -> Option<CanFrame> {
        if self.has_deadline {
            return None;
        }
        if let Some(frame) = self.late_response.take() {
            return Some(frame);
        }
        if sent {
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
