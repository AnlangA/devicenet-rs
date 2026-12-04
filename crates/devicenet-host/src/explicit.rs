//! A full connected explicit exchange (Vol. 3 Ed. 1.16 §§2-9.3, 2-10).
use crate::transaction::encode_request;
use crate::{ClientError, MessageBodyFormat, RESPONSE_WAIT_MS};
use core::fmt;
use devicenet_core::{
    CanFrame, ExplicitFragmentEngine, FrameError, Node, ReceiveBusy, Request, TxOutcome,
};

/// Negotiated CAN identifiers, MAC addresses and XID for one transaction.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ExplicitRoute {
    /// CAN identifier used for outgoing request frames.
    pub request_id: u16,
    /// CAN identifier expected on incoming response frames.
    pub response_id: u16,
    /// Explicit header byte (MAC ID | XID) placed in outgoing requests.
    pub request_header: u8,
    /// Explicit header byte (MAC ID | XID) expected in incoming responses.
    pub response_header: u8,
    /// Negotiated DeviceNet short explicit message body format.
    pub format: MessageBodyFormat,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Delivery {
    Active,
    Finishing,
    Consumed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ResponseSource {
    Fragmented,
    Unfragmented,
}

/// Fixed-capacity state machine driving one single-frame or fragmented explicit transaction.
pub struct ExplicitExchange<const N: usize> {
    engine: ExplicitFragmentEngine<N>,
    now: u64,
    response_deadline: u64,
    route: Option<ExplicitRoute>,
    result: Option<Result<u16, ClientError>>,
    rx_len: u16,
    service: u8,
    delivery: Delivery,
    source: ResponseSource,
    sent: bool,
    has_response_deadline: bool,
}

impl<const N: usize> Default for ExplicitExchange<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> fmt::Debug for ExplicitExchange<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExplicitExchange")
            .field("route", &self.route)
            .field("now", &self.now)
            .field("rx_len", &self.rx_len)
            .field("service", &self.service)
            .field("sent", &self.sent)
            .field("delivery", &self.delivery)
            .field("has_result", &self.has_result())
            .finish_non_exhaustive()
    }
}

impl<const N: usize> ExplicitExchange<N> {
    /// Create an idle explicit exchange with fixed body capacity `N` bytes.
    ///
    /// Enforces `7 <= N <= u16::MAX` at compile time.
    #[must_use]
    pub const fn new() -> Self {
        const {
            assert!(
                N >= 7 && N <= u16::MAX as usize,
                "ExplicitExchange buffer capacity N must be in 7..=65535"
            );
        }
        Self {
            engine: ExplicitFragmentEngine::new(),
            now: 0,
            response_deadline: 0,
            route: None,
            result: None,
            rx_len: 0,
            service: 0,
            delivery: Delivery::Active,
            source: ResponseSource::Fragmented,
            sent: false,
            has_response_deadline: false,
        }
    }

    /// Encode and stage a connected explicit request over `route`.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if a transaction or unconsumed result is
    /// pending, [`ClientError::TooLarge`] if the encoded request exceeds `N`,
    /// or [`ClientError::InvalidRequest`] if the CIP path cannot be encoded.
    pub fn start(&mut self, route: ExplicitRoute, req: Request<'_>) -> Result<(), ClientError> {
        if self.busy() || self.result.is_some() {
            return Err(ClientError::Busy);
        }
        let n = encode_request(route.format, req, self.engine.response_buffer())?;
        // Keep the previous final-fragment acknowledgment replayable when
        // encoding a new request fails. Reset preserves the output bytes.
        self.engine.reset();
        self.engine
            .finish_response(n, route.request_id, route.request_header)
            .map_err(|err| match err {
                FrameError::DataTooLong => ClientError::TooLarge,
                _ => ClientError::InvalidRequest,
            })?;
        self.route = Some(route);
        self.service = req.service;
        self.rx_len = 0;
        self.sent = false;
        self.has_response_deadline = false;
        self.delivery = Delivery::Active;
        self.source = ResponseSource::Fragmented;
        Ok(())
    }

    /// Return `true` while frames or responses are still in flight.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.engine.pending().is_some()
            || self.route.is_some() && self.result.is_none() && self.delivery != Delivery::Consumed
    }

    /// Return `true` when a completed response or error is ready for [`Self::take_response`].
    #[must_use]
    pub fn has_result(&self) -> bool {
        self.result.is_some() && self.delivery != Delivery::Finishing
    }

    pub(crate) fn service(&self) -> u8 {
        self.service
    }

    pub(crate) fn engine(&self) -> &ExplicitFragmentEngine<N> {
        &self.engine
    }

    pub(crate) fn engine_mut(&mut self) -> &mut ExplicitFragmentEngine<N> {
        &mut self.engine
    }

    pub(crate) fn succeeded(&self) -> bool {
        self.delivery != Delivery::Finishing && matches!(self.result, Some(Ok(_)))
    }

    pub(crate) fn peek_len(&self) -> Option<usize> {
        if self.delivery == Delivery::Finishing {
            return None;
        }
        match self.result {
            Some(Ok(n)) => Some(usize::from(n)),
            _ => None,
        }
    }

    pub(crate) fn peek_u16(&mut self) -> Option<u16> {
        if self.delivery == Delivery::Finishing || self.result != Some(Ok(2)) {
            return None;
        }
        let (rx_buf, tx_buf) = self.engine.buffers();
        let body = match self.source {
            ResponseSource::Unfragmented => &tx_buf[..usize::from(self.rx_len)],
            ResponseSource::Fragmented => &rx_buf[..usize::from(self.rx_len)],
        };
        let bytes = body.get(1..3)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    /// Copy the completed response payload into `out`, returning the payload length.
    ///
    /// A short destination retains the entire result for a subsequent call.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::TooLarge`] without consuming the result if `out`
    /// is smaller than the reply payload, or returns any stored transport or
    /// remote CIP error while consuming it.
    pub fn take_response(&mut self, out: &mut [u8]) -> Result<Option<usize>, ClientError> {
        if self.delivery == Delivery::Finishing {
            return Ok(None);
        }
        match self.result {
            None => Ok(None),
            Some(Ok(n)) if out.len() < usize::from(n) => Err(ClientError::TooLarge),
            Some(result) => {
                self.result = None;
                self.delivery = Delivery::Consumed;
                result.map(|n| {
                    let n = usize::from(n);
                    let total = usize::from(self.rx_len);
                    let (rx_buf, tx_buf) = self.engine.buffers();
                    let body = match self.source {
                        ResponseSource::Unfragmented => &tx_buf[..total],
                        ResponseSource::Fragmented => &rx_buf[..total],
                    };
                    out[..n].copy_from_slice(&body[1..=n]);
                    Some(n)
                })
            }
        }
    }

    /// Clear all pending state, buffers, and fragment receipts.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub(crate) fn abort(&mut self, error: ClientError) {
        self.fail(error);
    }

    pub(crate) fn transport_failure(&self) -> Option<ClientError> {
        match self.result {
            Some(Err(error @ (ClientError::Timeout | ClientError::LinkLost))) => Some(error),
            _ => None,
        }
    }

    fn fail(&mut self, error: ClientError) {
        self.engine.reset();
        self.result = Some(Err(error));
        self.has_response_deadline = false;
        self.delivery = Delivery::Active;
        self.route = None;
    }

    fn decode_body(service: u8, body: &[u8]) -> Result<u16, ClientError> {
        use devicenet_core::protocol::service::{ERROR_RESPONSE, REPLY_BIT};
        match body {
            [s, g, a] if *s == ERROR_RESPONSE => Err(ClientError::Remote {
                general: *g,
                additional: *a,
            }),
            [s, rest @ ..] if *s == service | REPLY_BIT => {
                u16::try_from(rest.len()).map_err(|_| ClientError::TooLarge)
            }
            _ => Err(ClientError::MalformedResponse),
        }
    }
}

impl<const N: usize> Node for ExplicitExchange<N> {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        use devicenet_core::protocol::{
            fragment::{
                ACK_OK, ACK_TOO_MUCH_DATA, EXPLICIT_FRAG_BIT, EXPLICIT_HEADER_MASK, KIND_ACK,
                KIND_LAST, KIND_SHIFT,
            },
            service::{ERROR_RESPONSE, REPLY_BIT},
        };
        let Some(route) = self.route else {
            return Ok(());
        };
        let [header, control, ..] = frame.data() else {
            return Ok(());
        };
        if !self.sent
            || frame.id() != route.response_id
            || header & EXPLICIT_HEADER_MASK != route.response_header
        {
            return Ok(());
        }
        if header & EXPLICIT_FRAG_BIT == 0 {
            if self.result.is_some()
                || self.delivery == Delivery::Consumed
                || (*control != self.service | REPLY_BIT && *control != ERROR_RESPONSE)
            {
                return Ok(());
            }
            self.engine.accept_unfragmented()?;
            let body = &frame.data()[1..];
            let Ok(rx_len) = u16::try_from(body.len()) else {
                self.fail(ClientError::TooLarge);
                return Ok(());
            };
            self.engine.response_buffer()[..body.len()].copy_from_slice(body);
            self.source = ResponseSource::Unfragmented;
            self.rx_len = rx_len;
            self.result = Some(Self::decode_body(self.service, body));
            self.has_response_deadline = false;
            return Ok(());
        }
        if *control == 0
            && frame
                .data()
                .get(2)
                .is_none_or(|s| *s != self.service | REPLY_BIT && *s != ERROR_RESPONSE)
        {
            return Ok(());
        }
        // During the duplicate-final window only exact retransmissions of the
        // completed last fragment may be accepted without clearing reception.
        if (self.delivery == Delivery::Consumed || self.result.is_some())
            && (control >> KIND_SHIFT != KIND_LAST
                || self.source == ResponseSource::Unfragmented
                || self.engine.last_rx_receipt()
                    != Some((route.request_header & EXPLICIT_HEADER_MASK, *control)))
        {
            return Ok(());
        }
        let next =
            self.engine
                .receive_fragment(frame.data(), route.request_id, route.request_header)?;
        if let Some(body) = next {
            let Ok(rx_len) = u16::try_from(body.len()) else {
                self.fail(ClientError::TooLarge);
                return Ok(());
            };
            self.source = ResponseSource::Fragmented;
            self.rx_len = rx_len;
            self.result = Some(Self::decode_body(self.service, body));
            self.delivery = Delivery::Finishing;
            self.has_response_deadline = false;
        }
        let activity = self.engine.take_received_activity();
        if activity && control >> KIND_SHIFT == KIND_ACK && frame.data().get(2) != Some(&ACK_OK) {
            self.fail(ClientError::TooLarge);
        } else if self.engine.pending().is_some_and(|ack| {
            ack.data().get(2) == Some(&ACK_TOO_MUCH_DATA)
                && ack
                    .data()
                    .get(1)
                    .is_some_and(|c| c >> KIND_SHIFT == KIND_ACK)
        }) {
            // Send the negative ACK before returning the capacity error.
            self.result = Some(Err(ClientError::TooLarge));
            self.delivery = Delivery::Finishing;
            self.has_response_deadline = false;
        } else if activity && !self.has_result() && self.delivery == Delivery::Active {
            if self.engine.pending().is_none() && self.engine.next_deadline().is_none() {
                self.response_deadline = self.now.saturating_add(RESPONSE_WAIT_MS);
                self.has_response_deadline = true;
            } else {
                self.has_response_deadline = false;
            }
        }
        Ok(())
    }

    fn on_time(&mut self, now: u64) {
        self.now = self.now.max(now);
        let ack_due = self.engine.next_deadline().is_some_and(|d| self.now >= d);
        self.engine.on_time(self.now);
        if ack_due && self.engine.pending().is_none() && self.engine.next_deadline().is_none()
            || (self.has_response_deadline && self.now >= self.response_deadline)
        {
            self.fail(ClientError::Timeout);
        }
    }

    fn next_deadline(&self) -> Option<u64> {
        let resp = self.has_response_deadline.then_some(self.response_deadline);
        self.engine.next_deadline().into_iter().chain(resp).min()
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        self.engine.pending()
    }

    fn tx_result(&mut self, outcome: TxOutcome) {
        if self.engine.pending().is_none() {
            return;
        }
        self.engine.tx_result(outcome, self.now);
        if outcome != TxOutcome::Sent {
            return;
        }
        self.sent = true;
        if self.delivery == Delivery::Finishing && self.engine.pending().is_none() {
            self.delivery = Delivery::Active;
            return;
        }
        if self.delivery != Delivery::Consumed
            && self.result.is_none()
            && self.engine.pending().is_none()
            && self.engine.next_deadline().is_none()
        {
            self.response_deadline = self.now.saturating_add(RESPONSE_WAIT_MS);
            self.has_response_deadline = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devicenet_core::ObjectPath;

    fn route() -> ExplicitRoute {
        ExplicitRoute {
            request_id: 0x414,
            response_id: 0x413,
            request_header: 1,
            response_header: 1,
            format: MessageBodyFormat::EightEight,
        }
    }

    fn send(node: &mut impl Node) -> CanFrame {
        let f = *node.pending_tx().unwrap();
        node.tx_result(TxOutcome::Sent);
        f
    }

    #[test]
    fn fragmented_response_reads_from_engine_and_preserves_duplicate_final_ack() {
        // Vol. 3 Ed. 1.16 §2-9.3: duplicate final fragment re-ACKs without
        // disturbing buffered response bytes or re-delivering the result.
        let mut ex = ExplicitExchange::<16>::new();
        ex.start(
            route(),
            Request {
                service: 0x0e,
                path: ObjectPath {
                    class: 1,
                    instance: 1,
                    attribute: Some(7),
                },
                data: &[],
            },
        )
        .unwrap();
        let req = send(&mut ex);
        assert_eq!(req.data(), &[1, 0x0e, 1, 1, 7]);

        ex.on_frame(&CanFrame::new(0x413, &[0x81, 0x00, 0x8e, 1, 2, 3, 4, 5]).unwrap())
            .unwrap();
        assert_eq!(send(&mut ex).data(), &[0x81, 0xc0, 0]);
        let last = CanFrame::new(0x413, &[0x81, 0x81, 6, 7]).unwrap();
        ex.on_frame(&last).unwrap();
        assert!(!ex.has_result()); // Waiting to transmit final ACK.
        assert_eq!(send(&mut ex).data(), &[0x81, 0xc1, 0]);
        assert!(ex.has_result());

        // Short destination does not consume the result.
        let mut small = [0u8; 4];
        assert_eq!(ex.take_response(&mut small), Err(ClientError::TooLarge));
        assert!(ex.has_result());

        // Rogue wrong-count final fragment while result is pending must not clear engine buffer.
        ex.on_frame(&CanFrame::new(0x413, &[0x81, 0x82, 99]).unwrap())
            .unwrap();
        assert!(ex.pending_tx().is_none());

        let mut out = [0u8; 16];
        assert_eq!(ex.take_response(&mut out), Ok(Some(7)));
        assert_eq!(&out[..7], &[1, 2, 3, 4, 5, 6, 7]);
        assert!(!ex.has_result());

        // Retransmitted final fragment after consumption only re-ACKs.
        ex.on_frame(&last).unwrap();
        assert_eq!(send(&mut ex).data(), &[0x81, 0xc1, 0]);
        assert_eq!(ex.take_response(&mut out), Ok(None));
    }

    #[test]
    fn unfragmented_response_supports_too_large_retry_without_extra_buffer() {
        let mut ex = ExplicitExchange::<16>::new();
        ex.start(
            route(),
            Request {
                service: 0x0e,
                path: ObjectPath {
                    class: 1,
                    instance: 1,
                    attribute: Some(1),
                },
                data: &[],
            },
        )
        .unwrap();
        send(&mut ex);
        ex.on_frame(&CanFrame::new(0x413, &[1, 0x8e, 0x34, 0x12]).unwrap())
            .unwrap();
        assert!(ex.has_result());
        let mut tiny = [0u8; 1];
        assert_eq!(ex.take_response(&mut tiny), Err(ClientError::TooLarge));
        let mut ok = [0u8; 2];
        assert_eq!(ex.take_response(&mut ok), Ok(Some(2)));
        assert_eq!(ok, [0x34, 0x12]);
    }
}
