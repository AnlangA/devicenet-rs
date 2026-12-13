//! A full connected explicit exchange (`DeviceNet` Vol. 3 Ed. 1.16 §§2-9.3, 2-10).

use crate::transaction::{encode_request, parse_remote_error};
use crate::{ClientError, MessageBodyFormat, RESPONSE_WAIT_MS};
use core::fmt;
use devicenet_core::protocol::{
    fragment::{
        ACK_TOO_MUCH_DATA, EXPLICIT_FRAG_BIT, EXPLICIT_HEADER_MASK, EXPLICIT_UNFRAG_MAX, KIND_LAST,
        KIND_SHIFT,
    },
    service::{ERROR_RESPONSE, REPLY_BIT},
};
use devicenet_core::{
    CanFrame, ExplicitFragmentEngine, ExplicitRoute, FragmentRx, Node, PendingTx, ReceiveBusy,
    Request, TxCompletion, TxOutcome, TxToken,
};

/// Validated bidirectional CAN routing and body format for one explicit transaction.
///
/// Wraps two validated [`ExplicitRoute`] endpoints (guaranteed 11-bit CAN IDs and sanitized
/// headers with fragment bit 7 cleared) together with the negotiated [`MessageBodyFormat`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ExchangeRoute {
    request: ExplicitRoute,
    response: ExplicitRoute,
    format: MessageBodyFormat,
}

impl ExchangeRoute {
    /// Creates a validated bidirectional explicit route.
    #[must_use]
    pub const fn new(
        request: ExplicitRoute,
        response: ExplicitRoute,
        format: MessageBodyFormat,
    ) -> Self {
        Self {
            request,
            response,
            format,
        }
    }

    /// Returns the outgoing request CAN ID and explicit header.
    #[must_use]
    pub const fn request(self) -> ExplicitRoute {
        self.request
    }

    /// Returns the expected incoming response CAN ID and explicit header.
    #[must_use]
    pub const fn response(self) -> ExplicitRoute {
        self.response
    }

    /// Returns the negotiated short explicit message body format.
    #[must_use]
    pub const fn format(self) -> MessageBodyFormat {
        self.format
    }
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
    tx_token: TxToken,
    route: Option<ExchangeRoute>,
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
    /// Creates an idle explicit exchange with fixed body capacity `N` bytes.
    ///
    /// Enforces `7 <= N <= u16::MAX` at compile time.
    #[must_use]
    pub const fn new() -> Self {
        const {
            assert!(
                N >= EXPLICIT_UNFRAG_MAX && N <= u16::MAX as usize,
                "ExplicitExchange buffer capacity N must be in 7..=65535"
            );
        }
        Self {
            engine: ExplicitFragmentEngine::new(),
            now: 0,
            response_deadline: 0,
            tx_token: TxToken::from_raw(0),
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
    /// Keeps any previous duplicate-final-fragment acknowledgment replayable when local
    /// request encoding fails.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if a transaction or unconsumed result is
    /// pending, [`ClientError::TooLarge`] if the encoded request exceeds `N`,
    /// or [`ClientError::InvalidRequest`] if the CIP path cannot be encoded.
    pub fn start(&mut self, route: ExchangeRoute, req: Request<'_>) -> Result<(), ClientError> {
        if self.is_busy() || self.result.is_some() {
            return Err(ClientError::Busy);
        }
        let n = encode_request(route.format(), req, self.engine.response_buffer())?;
        // Keep the previous final-fragment acknowledgment replayable when
        // encoding a new request fails. Reset preserves the output bytes.
        self.engine.reset();
        self.engine.finish_response(n, route.request());
        self.tx_token = self.tx_token.next();
        self.route = Some(route);
        self.service = req.service;
        self.rx_len = 0;
        self.sent = false;
        self.has_response_deadline = false;
        self.delivery = Delivery::Active;
        self.source = ResponseSource::Fragmented;
        Ok(())
    }

    /// Returns `true` while frames or responses are still in flight.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.engine.pending().is_some()
            || self.route.is_some() && self.result.is_none() && self.delivery != Delivery::Consumed
    }

    /// Returns `true` when a completed response or error is ready for [`Self::take_response`].
    #[must_use]
    pub const fn has_result(&self) -> bool {
        self.result.is_some() && !matches!(self.delivery, Delivery::Finishing)
    }

    /// Returns the payload length in bytes of a completed successful response without consuming it.
    #[must_use]
    pub const fn peek_len(&self) -> Option<usize> {
        if matches!(self.delivery, Delivery::Finishing) {
            return None;
        }
        match self.result {
            Some(Ok(n)) => Some(n as usize),
            _ => None,
        }
    }

    pub(crate) const fn service(&self) -> u8 {
        self.service
    }

    pub(crate) const fn engine(&self) -> &ExplicitFragmentEngine<N> {
        &self.engine
    }

    pub(crate) const fn engine_mut(&mut self) -> &mut ExplicitFragmentEngine<N> {
        &mut self.engine
    }

    pub(crate) const fn succeeded(&self) -> bool {
        !matches!(self.delivery, Delivery::Finishing) && matches!(self.result, Some(Ok(_)))
    }

    pub(crate) fn peek_u16(&mut self) -> Option<u16> {
        if self.delivery == Delivery::Finishing || self.result != Some(Ok(2)) {
            return None;
        }
        let (rx_buf, tx_buf) = self.engine.buffers();
        let total = usize::from(self.rx_len);
        let body = match self.source {
            ResponseSource::Unfragmented => tx_buf.get(..total)?,
            ResponseSource::Fragmented => rx_buf.get(..total)?,
        };
        let &[_, lo, hi] = body else {
            return None;
        };
        Some(u16::from_le_bytes([lo, hi]))
    }

    /// Copies the completed response payload into `out`, returning the payload length.
    ///
    /// A short destination retains the entire result for a subsequent call.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::BufferTooSmall`] without consuming the result if `out`
    /// is smaller than the reply payload, or returns any stored transport or
    /// remote CIP error while consuming it.
    pub fn take_response(&mut self, out: &mut [u8]) -> Result<Option<usize>, ClientError> {
        if self.delivery == Delivery::Finishing {
            return Ok(None);
        }
        match self.result {
            None => Ok(None),
            Some(Ok(required)) if out.len() < usize::from(required) => {
                Err(ClientError::BufferTooSmall { required })
            }
            Some(result) => {
                self.result = None;
                self.delivery = Delivery::Consumed;
                match result {
                    Ok(n) => {
                        let len = usize::from(n);
                        let total = usize::from(self.rx_len);
                        let (rx_buf, tx_buf) = self.engine.buffers();
                        let body = match self.source {
                            ResponseSource::Unfragmented => tx_buf.get(..total),
                            ResponseSource::Fragmented => rx_buf.get(..total),
                        };
                        let payload = body
                            .and_then(|slice| slice.get(1..=len))
                            .ok_or(ClientError::MalformedResponse)?;
                        let dst = out
                            .get_mut(..len)
                            .ok_or(ClientError::BufferTooSmall { required: n })?;
                        dst.copy_from_slice(payload);
                        Ok(Some(len))
                    }
                    Err(err) => Err(err),
                }
            }
        }
    }

    /// Clears all pending state, buffers, and fragment receipts in place while preserving monotonic time.
    pub fn reset(&mut self) {
        self.engine.reset();
        self.tx_token = self.tx_token.next();
        self.response_deadline = 0;
        self.route = None;
        self.result = None;
        self.rx_len = 0;
        self.service = 0;
        self.delivery = Delivery::Active;
        self.source = ResponseSource::Fragmented;
        self.sent = false;
        self.has_response_deadline = false;
    }

    pub(crate) fn abort(&mut self, error: ClientError) {
        self.fail(error);
    }

    pub(crate) const fn transport_failure(&self) -> Option<ClientError> {
        match self.result {
            Some(Err(error @ (ClientError::Timeout | ClientError::LinkLost))) => Some(error),
            _ => None,
        }
    }

    fn fail(&mut self, error: ClientError) {
        self.engine.reset();
        self.tx_token = self.tx_token.next();
        self.result = Some(Err(error));
        self.has_response_deadline = false;
        self.delivery = Delivery::Active;
        self.route = None;
    }

    fn receive_unfragmented(&mut self, frame: &CanFrame, control: u8) -> Result<(), ReceiveBusy> {
        if self.result.is_some()
            || self.delivery == Delivery::Consumed
            || (control != self.service | REPLY_BIT && control != ERROR_RESPONSE)
        {
            return Ok(());
        }
        self.engine.accept_unfragmented()?;
        let Some((_, body)) = frame.data().split_first() else {
            return Ok(());
        };
        let Ok(rx_len) = u16::try_from(body.len()) else {
            self.fail(ClientError::TooLarge);
            return Ok(());
        };
        let Some(dst) = self.engine.response_buffer().get_mut(..body.len()) else {
            self.fail(ClientError::TooLarge);
            return Ok(());
        };
        dst.copy_from_slice(body);
        self.source = ResponseSource::Unfragmented;
        self.rx_len = rx_len;
        self.result = Some(decode_body(self.service, body));
        self.has_response_deadline = false;
        Ok(())
    }

    fn receive_fragmented(
        &mut self,
        route: ExchangeRoute,
        frame: &CanFrame,
        control: u8,
    ) -> Result<(), ReceiveBusy> {
        if control == 0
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
                || self.engine.last_rx_receipt() != Some((route.request().header(), control)))
        {
            return Ok(());
        }
        let had_pending = self.engine.pending().is_some();
        let rx = self
            .engine
            .receive_fragment(frame.data(), route.request())?;
        match rx {
            FragmentRx::Completed(body) => {
                let Ok(rx_len) = u16::try_from(body.len()) else {
                    self.fail(ClientError::TooLarge);
                    return Ok(());
                };
                self.source = ResponseSource::Fragmented;
                self.rx_len = rx_len;
                self.result = Some(decode_body(self.service, body));
                self.delivery = Delivery::Finishing;
                self.has_response_deadline = false;
            }
            FragmentRx::OverflowNackQueued => {
                // Send the negative ACK before returning the capacity error.
                self.result = Some(Err(ClientError::TooLarge));
                self.delivery = Delivery::Finishing;
                self.has_response_deadline = false;
            }
            FragmentRx::AckRejected(status) => {
                let err = if status == ACK_TOO_MUCH_DATA {
                    ClientError::TooLarge
                } else {
                    ClientError::FragmentRejected { status }
                };
                self.fail(err);
            }
            FragmentRx::Progress | FragmentRx::AckAccepted => {
                if !self.has_result() && self.delivery == Delivery::Active {
                    if self.engine.pending().is_none() && self.engine.next_deadline().is_none() {
                        self.response_deadline = self.now.saturating_add(RESPONSE_WAIT_MS);
                        self.has_response_deadline = true;
                    } else {
                        self.has_response_deadline = false;
                    }
                }
            }
            FragmentRx::Ignored | _ => {}
        }
        if !had_pending && self.engine.pending().is_some() {
            self.tx_token = self.tx_token.next();
        }
        Ok(())
    }
}

fn decode_body(service: u8, body: &[u8]) -> Result<u16, ClientError> {
    match body {
        [s, g, a] if *s == ERROR_RESPONSE => Err(parse_remote_error(*g, *a)),
        [s, rest @ ..] if *s == service | REPLY_BIT => {
            u16::try_from(rest.len()).map_err(|_err| ClientError::TooLarge)
        }
        _ => Err(ClientError::MalformedResponse),
    }
}

impl<const N: usize> Node for ExplicitExchange<N> {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let Some(route) = self.route else {
            return Ok(());
        };
        let [header, control, ..] = frame.data() else {
            return Ok(());
        };
        if !self.sent
            || frame.id() != route.response().id()
            || header & EXPLICIT_HEADER_MASK != route.response().header()
        {
            return Ok(());
        }
        if header & EXPLICIT_FRAG_BIT == 0 {
            self.receive_unfragmented(frame, *control)
        } else {
            self.receive_fragmented(route, frame, *control)
        }
    }

    fn on_time(&mut self, now: u64) {
        self.now = self.now.max(now);
        let had_pending = self.engine.pending().is_some();
        let ack_due = self.engine.next_deadline().is_some_and(|d| self.now >= d);
        self.engine.on_time(self.now);
        if !had_pending && self.engine.pending().is_some() {
            self.tx_token = self.tx_token.next();
        }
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

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        self.engine.pending().map(|frame| PendingTx {
            token: self.tx_token,
            frame,
        })
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        if self.engine.pending().is_none() || token != self.tx_token {
            return TxCompletion::Stale;
        }
        self.engine.tx_result(outcome, self.now);
        if outcome != TxOutcome::Sent {
            return TxCompletion::Applied;
        }
        self.tx_token = self.tx_token.next();
        self.sent = true;
        if self.delivery == Delivery::Finishing && self.engine.pending().is_none() {
            self.delivery = Delivery::Active;
            return TxCompletion::Applied;
        }
        if self.delivery != Delivery::Consumed
            && self.result.is_none()
            && self.engine.pending().is_none()
            && self.engine.next_deadline().is_none()
        {
            self.response_deadline = self.now.saturating_add(RESPONSE_WAIT_MS);
            self.has_response_deadline = true;
        }
        TxCompletion::Applied
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devicenet_core::{CanId, ObjectPath};

    fn route() -> ExchangeRoute {
        ExchangeRoute::new(
            ExplicitRoute::new(CanId::new(0x414).unwrap(), 1),
            ExplicitRoute::new(CanId::new(0x413).unwrap(), 1),
            MessageBodyFormat::EightEight,
        )
    }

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
    fn fragmented_response_reads_from_engine_and_preserves_duplicate_final_ack() {
        // Vol. 3 Ed. 1.16 §2-9.3: duplicate final fragment re-ACKs without
        // disturbing buffered response bytes or re-delivering the result.
        let mut ex = ExplicitExchange::<16>::new();
        ex.start(route(), Request::get_attribute(1, 1, 7)).unwrap();
        let req = send(&mut ex);
        assert_eq!(req.data(), &[1, 0x0e, 1, 1, 7]);

        ex.on_frame(&CanFrame::from_raw(0x413, &[0x81, 0x00, 0x8e, 1, 2, 3, 4, 5]).unwrap())
            .unwrap();
        assert_eq!(send(&mut ex).data(), &[0x81, 0xc0, 0]);
        let last = CanFrame::from_raw(0x413, &[0x81, 0x81, 6, 7]).unwrap();
        ex.on_frame(&last).unwrap();
        assert!(!ex.has_result()); // Waiting to transmit final ACK.
        assert_eq!(send(&mut ex).data(), &[0x81, 0xc1, 0]);
        assert!(ex.has_result());

        // Short destination returns BufferTooSmall without consuming the result.
        let mut small = [0u8; 4];
        assert_eq!(
            ex.take_response(&mut small),
            Err(ClientError::BufferTooSmall { required: 7 })
        );
        assert!(ex.has_result());

        // Rogue wrong-count final fragment while result is pending must not clear engine buffer.
        ex.on_frame(&CanFrame::from_raw(0x413, &[0x81, 0x82, 99]).unwrap())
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
    fn unfragmented_response_supports_buffer_too_small_retry() {
        let mut ex = ExplicitExchange::<16>::new();
        ex.start(route(), Request::get_attribute(1, 1, 1)).unwrap();
        send(&mut ex);
        ex.on_frame(&CanFrame::from_raw(0x413, &[1, 0x8e, 0x34, 0x12]).unwrap())
            .unwrap();
        assert!(ex.has_result());
        let mut tiny = [0u8; 1];
        assert_eq!(
            ex.take_response(&mut tiny),
            Err(ClientError::BufferTooSmall { required: 2 })
        );
        let mut ok = [0u8; 2];
        assert_eq!(ex.take_response(&mut ok), Ok(Some(2)));
        assert_eq!(ok, [0x34, 0x12]);
    }

    #[test]
    fn reset_preserves_monotonic_clock_and_distinguishes_fragment_rejection_status() {
        let mut ex = ExplicitExchange::<16>::new();
        ex.on_time(50_000);
        ex.reset();
        ex.start(
            route(),
            Request {
                service: 0x10,
                path: ObjectPath::attribute(4, 7, 3),
                data: &[1, 2, 3, 4, 5, 6],
            },
        )
        .unwrap();
        send(&mut ex);
        // Deadline must be armed relative to 50_000 (not 0).
        assert_eq!(ex.next_deadline(), Some(51_000));

        // Non-overflow ACK rejection code (0x02) maps to FragmentRejected, not TooLarge.
        ex.on_frame(&CanFrame::from_raw(0x413, &[0x81, 0xc0, 0x02]).unwrap())
            .unwrap();
        assert_eq!(
            ex.take_response(&mut [0u8; 8]),
            Err(ClientError::FragmentRejected { status: 0x02 })
        );
    }
}
