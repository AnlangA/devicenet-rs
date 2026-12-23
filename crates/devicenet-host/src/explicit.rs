//! A full connected explicit exchange (`DeviceNet` Vol. 3 Ed. 1.16 §§2-9.3, 2-10).

use crate::transaction::{encode_request, parse_remote_error};
use crate::{ClientError, MessageBodyFormat, RESPONSE_WAIT_MS};
use core::fmt;
use devicenet_core::protocol::{
    fragment::{
        ACK_TOO_MUCH_DATA, EXPLICIT_FRAG_BIT, EXPLICIT_HEADER_MASK, EXPLICIT_UNFRAG_MAX,
        EXPLICIT_XID_BIT, KIND_ACK, KIND_FIRST, KIND_LAST, KIND_SHIFT,
    },
    service::{ERROR_RESPONSE, REPLY_BIT},
};
use devicenet_core::{
    CanFrame, ExplicitFragmentEngine, ExplicitRoute, FragmentRx, FragmentTimerEvent, Node,
    PendingTx, ReceiveBusy, Request, TxCompletion, TxOutcome, TxToken,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RequestPhase {
    Queued,
    FirstSent,
    MiddleSent,
    Complete,
    NeedsResync,
}

// Vol. 3 §2-10.1. An error response has no original service code. Once
// both XIDs are ambiguous no transaction on this connection is safe.
#[derive(Clone, Copy)]
enum ResponseSync {
    Ready,
    TimedOut(ExplicitRoute),
    Reconnect,
}

impl ResponseSync {
    fn for_request(self, route: ExchangeRoute) -> Result<Self, ClientError> {
        let response = route.response();
        if (route.request().header() ^ response.header()) & EXPLICIT_XID_BIT != 0 {
            return Err(ClientError::InvalidRequest);
        }
        match self {
            Self::Reconnect => Err(ClientError::NotConnected),
            Self::TimedOut(last) if last == response => Err(ClientError::NotConnected),
            Self::TimedOut(last)
                if last.id() == response.id()
                    && last.header() ^ response.header() == EXPLICIT_XID_BIT =>
            {
                Ok(self)
            }
            _ => Ok(Self::Ready),
        }
    }
}

/// Fixed-capacity state machine driving one single-frame or fragmented explicit transaction.
pub struct ExplicitExchange<const N: usize> {
    engine: ExplicitFragmentEngine<N>,
    now: u64,
    response_deadline: u64,
    tx_token: TxToken,
    route: Option<ExchangeRoute>,
    result: Option<Result<u16, ClientError>>,
    // Length of the saved request until a response replaces it. The first
    // fragment can time out before receiving any response (Vol. 3 §2-10.2).
    body_len: u16,
    service: u8,
    delivery: Delivery,
    source: ResponseSource,
    request_phase: RequestPhase,
    response_sync: ResponseSync,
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
            .field("body_len", &self.body_len)
            .field("service", &self.service)
            .field("request_phase", &self.request_phase)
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
            body_len: 0,
            service: 0,
            delivery: Delivery::Active,
            source: ResponseSource::Fragmented,
            request_phase: RequestPhase::Queued,
            response_sync: ResponseSync::Ready,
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
    /// or [`ClientError::InvalidRequest`] if the CIP path cannot be encoded
    /// or the request and response XIDs differ.
    ///
    /// After a response timeout the same XID cannot be reused immediately.
    /// Two consecutive response timeouts require re-establishing the
    /// connection and calling [`Self::reset`]. A blocked start returns
    /// [`ClientError::NotConnected`] (Vol. 3 §2-10.1).
    ///
    /// After two first-fragment ACK timeouts the same request can be retried.
    /// A different fragmented request returns [`ClientError::NotConnected`]
    /// until a single-frame request is
    /// attempted or the connection is re-established and [`Self::reset`] called
    /// (Vol. 3 §2-10.2).
    pub fn start(&mut self, route: ExchangeRoute, req: Request<'_>) -> Result<(), ClientError> {
        if self.is_busy() || self.result.is_some() {
            return Err(ClientError::Busy);
        }
        let response_sync = self.response_sync.for_request(route)?;
        let buffer = self.engine.response_buffer();
        let n = if self.request_phase == RequestPhase::NeedsResync {
            // Compare the complete previous message, including service data.
            // A rejected request must not overwrite the bytes needed for a retry.
            let previous = buffer
                .get(..usize::from(self.body_len))
                .ok_or(ClientError::TooLarge)?;
            if route.format().decode_request(previous) == Ok(req) {
                previous.len()
            } else {
                let single = buffer
                    .get_mut(..EXPLICIT_UNFRAG_MAX)
                    .ok_or(ClientError::TooLarge)?;
                encode_request(route.format(), req, single).map_err(|err| match err {
                    ClientError::TooLarge => ClientError::NotConnected,
                    other => other,
                })?
            }
        } else {
            encode_request(route.format(), req, buffer)?
        };
        let length = u16::try_from(n).map_err(|_overflow| ClientError::TooLarge)?;
        // Keep the previous final-fragment acknowledgment replayable when
        // encoding a new request fails. Reset preserves the output bytes.
        self.engine.reset();
        self.engine.finish_response(n, route.request());
        self.tx_token = self.tx_token.next();
        self.route = Some(route);
        self.response_sync = response_sync;
        self.service = req.service;
        self.body_len = length;
        self.request_phase = RequestPhase::Queued;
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

    pub(crate) fn expect_payload_len(&mut self, expected: u16) {
        if matches!(self.result, Some(Ok(len)) if len != expected) {
            self.result = Some(Err(ClientError::MalformedResponse));
        }
    }

    pub(crate) fn peek_u16(&mut self) -> Option<u16> {
        if self.delivery == Delivery::Finishing || self.result != Some(Ok(2)) {
            return None;
        }
        let (rx_buf, tx_buf) = self.engine.buffers();
        let total = usize::from(self.body_len);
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
                        let total = usize::from(self.body_len);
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
        self.body_len = 0;
        self.service = 0;
        self.delivery = Delivery::Active;
        self.source = ResponseSource::Fragmented;
        self.request_phase = RequestPhase::Queued;
        self.response_sync = ResponseSync::Ready;
        self.has_response_deadline = false;
    }

    pub(crate) fn abort(&mut self, error: ClientError) {
        self.fail(error);
    }

    /// Withdraw the transport while preserving any result already published
    /// to the application. A repeated ACK alone is not a new transaction.
    pub(crate) fn link_lost(&mut self) {
        if self.has_result() {
            self.route = None;
            if self.engine.pending().is_some() {
                // A duplicate arrived before the result was collected.
                // Resetting the engine drops its receive length, so save
                // those bytes in the idle TX buffer before withdrawing ACK.
                if self.source == ResponseSource::Fragmented && self.succeeded() {
                    let (rx, tx) = self.engine.buffers();
                    if let Some(dst) = tx.get_mut(..rx.len()) {
                        dst.copy_from_slice(rx);
                        self.source = ResponseSource::Unfragmented;
                    }
                }
                self.engine.reset();
                self.tx_token = self.tx_token.next();
            }
        } else if self.delivery != Delivery::Consumed && self.is_busy() {
            self.fail(ClientError::LinkLost);
        } else {
            self.reset();
        }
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
        self.body_len = rx_len;
        self.record_response(decode_body(self.service, body));
        self.has_response_deadline = false;
        Ok(())
    }

    fn record_response(&mut self, result: Result<u16, ClientError>) {
        if matches!(result, Ok(_) | Err(ClientError::Remote(_))) {
            self.response_sync = ResponseSync::Ready;
        }
        self.result = Some(result);
    }

    fn receive_fragmented(
        &mut self,
        route: ExchangeRoute,
        frame: &CanFrame,
        control: u8,
    ) -> Result<(), ReceiveBusy> {
        // Vol. 3 Fig. 2-7.14 fixes the error response at four bytes, Frag=0.
        // A purported fragmented error cannot stand in for a missing final ACK.
        let first_body_byte = if control == 0
            || (control >> KIND_SHIFT != KIND_ACK
                && self.engine.receiving()
                && self.engine.input_data().is_empty())
        {
            frame.data().get(2)
        } else {
            None
        };
        if first_body_byte.is_some_and(|s| *s == ERROR_RESPONSE || *s != self.service | REPLY_BIT) {
            return Ok(());
        }
        // A matching terminal receipt may be a positive final ACK or a
        // capacity NACK at any fragment (Vol. 3 Table 2-9.6).
        let replay = self.delivery == Delivery::Consumed || self.result.is_some();
        if replay
            && (self.source == ResponseSource::Unfragmented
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
                self.body_len = rx_len;
                let result = decode_body(self.service, body);
                self.record_response(result);
                self.delivery = Delivery::Finishing;
                self.has_response_deadline = false;
            }
            FragmentRx::OverflowNackQueued if !replay => {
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
        [ERROR_RESPONSE, g, a] => Err(parse_remote_error(*g, *a)),
        [ERROR_RESPONSE, ..] => Err(ClientError::MalformedResponse),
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
        let fragment_ack = header & EXPLICIT_FRAG_BIT != 0 && control >> KIND_SHIFT == KIND_ACK;
        // §2-10.2 permits a reply to substitute for the *final* ACK only.
        if self.request_phase == RequestPhase::Queued
            || (self.request_phase != RequestPhase::Complete && !fragment_ack)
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
        match self.engine.on_time_checked(self.now) {
            FragmentTimerEvent::Retried => self.tx_token = self.tx_token.next(),
            FragmentTimerEvent::Aborted => {
                if self.request_phase == RequestPhase::FirstSent {
                    self.request_phase = RequestPhase::NeedsResync;
                } else if self.request_phase == RequestPhase::Complete {
                    self.response_sync = match (self.response_sync, self.route) {
                        (ResponseSync::Ready, Some(route)) => {
                            ResponseSync::TimedOut(route.response())
                        }
                        _ => ResponseSync::Reconnect,
                    };
                }
                self.fail(ClientError::Timeout);
            }
            _ => {}
        }
        if self.has_response_deadline && self.now >= self.response_deadline {
            self.response_sync = match (self.response_sync, self.route) {
                (ResponseSync::Ready, Some(route)) => ResponseSync::TimedOut(route.response()),
                _ => ResponseSync::Reconnect,
            };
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
        let Some(frame) = self.engine.pending().filter(|_| token == self.tx_token) else {
            return TxCompletion::Stale;
        };
        if outcome != TxOutcome::Sent {
            return TxCompletion::Applied;
        }
        self.request_phase = match frame.data() {
            [header, ctrl, ..] if header & EXPLICIT_FRAG_BIT != 0 => match ctrl >> KIND_SHIFT {
                KIND_FIRST => RequestPhase::FirstSent,
                KIND_LAST => RequestPhase::Complete,
                KIND_ACK => self.request_phase,
                _ => RequestPhase::MiddleSent,
            },
            _ => RequestPhase::Complete,
        };
        self.engine.tx_result(outcome, self.now);
        self.tx_token = self.tx_token.next();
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

    fn alternate_route() -> ExchangeRoute {
        ExchangeRoute::new(
            ExplicitRoute::new(route().request().id(), 0x41),
            ExplicitRoute::new(route().response().id(), 0x41),
            MessageBodyFormat::EightEight,
        )
    }

    #[test]
    fn consecutive_response_timeouts_quarantine_both_xids_until_resync() {
        // Vol. 3 §2-10.1, Figure 2-10.1. A delayed response to request #1
        // must never be mistaken for the response to request #3.
        let mut ex = ExplicitExchange::<16>::new();
        let get = Request::get_attribute(1, 1, 1);
        for (time, wire) in [(1_000, route()), (2_000, alternate_route())] {
            ex.start(wire, get).unwrap();
            send(&mut ex);
            ex.on_time(time);
            assert_eq!(ex.take_response(&mut []), Err(ClientError::Timeout));
        }
        for wire in [route(), alternate_route()] {
            assert_eq!(ex.start(wire, get), Err(ClientError::NotConnected));
        }
        ex.on_frame(&CanFrame::from_raw(0x413, &[1, 0x8e, 1, 2]).unwrap())
            .unwrap();
        assert!(!ex.has_result());
        assert!(ex.pending_tx().is_none());
        ex.reset();
        ex.start(route(), get).unwrap();
        send(&mut ex);
        assert_eq!(ex.next_deadline(), Some(3_000));
    }

    #[test]
    fn response_timeout_requires_new_xid_and_valid_response_restores_sync() {
        let mut ex = ExplicitExchange::<16>::new();
        let get = Request::get_attribute(1, 1, 1);
        ex.start(route(), get).unwrap();
        send(&mut ex);
        ex.on_time(1_000);
        assert_eq!(ex.take_response(&mut []), Err(ClientError::Timeout));
        assert_eq!(ex.start(route(), get), Err(ClientError::NotConnected));
        ex.start(alternate_route(), get).unwrap();
        send(&mut ex);
        ex.on_frame(&CanFrame::from_raw(0x413, &[1, 0x8e, 1, 2]).unwrap())
            .unwrap();
        assert!(!ex.has_result());
        ex.on_frame(&CanFrame::from_raw(0x413, &[0x41, 0x8e, 3, 4]).unwrap())
            .unwrap();
        let mut value = [0; 2];
        assert_eq!(ex.take_response(&mut value), Ok(Some(2)));
        assert_eq!(value, [3, 4]);
        ex.start(route(), get).unwrap();
    }

    #[test]
    fn inconsistent_xids_cannot_start_an_exchange() {
        let mut ex = ExplicitExchange::<16>::new();
        let mismatch = ExchangeRoute::new(
            route().request(),
            alternate_route().response(),
            route().format(),
        );
        assert_eq!(
            ex.start(mismatch, Request::get_attribute(1, 1, 1)),
            Err(ClientError::InvalidRequest)
        );
        assert!(ex.pending_tx().is_none());
    }

    #[test]
    fn a_truncated_error_response_never_decodes_as_service_success() {
        for payload in [&[0x94][..], &[0x94, 8], &[0x94, 8, 0xff, 0]] {
            assert_eq!(
                decode_body(0x14, payload),
                Err(ClientError::MalformedResponse)
            );
        }
    }

    #[test]
    fn fragmented_error_does_not_cancel_the_request_final_ack_timer() {
        let mut ex = ExplicitExchange::<16>::new();
        ex.start(route(), Request::set_attribute(4, 7, 3, &[1, 2, 3, 4]))
            .unwrap();
        send(&mut ex);
        ex.on_frame(&CanFrame::from_raw(0x413, &[0x81, 0xc0, 0]).unwrap())
            .unwrap();
        let last = send(&mut ex);
        ex.on_frame(&CanFrame::from_raw(0x413, &[0x81, 0, 0x94, 8]).unwrap())
            .unwrap();
        assert!(ex.pending_tx().is_none());
        ex.on_time(1_000);
        assert_eq!(send(&mut ex), last);
        ex.on_frame(&CanFrame::from_raw(0x413, &[1, 0x94, 8, 0xff]).unwrap())
            .unwrap();
        assert!(matches!(
            ex.take_response(&mut []),
            Err(ClientError::Remote(_))
        ));
        assert!(ex.next_deadline().is_none());
    }

    #[test]
    fn first_fragment_timeouts_require_resynchronization_and_ignore_early_replies() {
        let mut ex = ExplicitExchange::<16>::new();
        let write = Request::set_attribute(4, 7, 3, &[1, 2, 3, 4]);
        ex.start(route(), write).unwrap();
        let first = send(&mut ex);
        ex.on_frame(&CanFrame::from_raw(0x413, &[1, 0x90]).unwrap())
            .unwrap();
        ex.on_frame(&CanFrame::from_raw(0x413, &[0x81, 0, 0x90, 1, 2]).unwrap())
            .unwrap();
        assert!(!ex.has_result());
        ex.on_time(1_000);
        assert_eq!(send(&mut ex), first);
        ex.on_time(2_000);
        assert_eq!(ex.take_response(&mut []), Err(ClientError::Timeout));
        let different = Request::set_attribute(4, 7, 3, &[5, 6, 7, 8]);
        assert_eq!(ex.start(route(), different), Err(ClientError::NotConnected));
        assert!(ex.pending_tx().is_none());
        // §2-10.2 permits a non-fragmented exchange to restore synchronization.
        ex.start(route(), Request::get_attribute(1, 1, 1)).unwrap();
        send(&mut ex);
        ex.on_frame(&CanFrame::from_raw(0x413, &[1, 0x8e, 0, 1]).unwrap())
            .unwrap();
        assert_eq!(ex.take_response(&mut [0; 2]), Ok(Some(2)));
        ex.start(route(), different).unwrap();
        send(&mut ex);
        ex.on_frame(&CanFrame::from_raw(0x413, &[0x81, 0xc0, 0]).unwrap())
            .unwrap();
        assert_eq!(send(&mut ex).data(), &[0x81, 0x81, 7, 8]);
        // A genuine response may stand in for the last ACK.
        ex.on_frame(&CanFrame::from_raw(0x413, &[1, 0x90]).unwrap())
            .unwrap();
        assert_eq!(ex.take_response(&mut []), Ok(Some(0)));
    }

    #[test]
    fn first_fragment_timeout_allows_an_identical_retry_after_rejecting_different_tail() {
        let mut ex = ExplicitExchange::<16>::new();
        let request = Request::set_attribute(4, 7, 3, &[1, 2, 3, 4]);
        ex.start(route(), request).unwrap();
        let first = send(&mut ex);
        ex.on_time(1_000);
        assert_eq!(send(&mut ex), first);
        ex.on_time(2_000);
        assert_eq!(ex.take_response(&mut []), Err(ClientError::Timeout));
        let different = Request::set_attribute(4, 7, 3, &[1, 2, 3, 5]);
        assert_eq!(ex.start(route(), different), Err(ClientError::NotConnected));
        assert_eq!(ex.start(route(), different), Err(ClientError::NotConnected));
        ex.start(route(), request).unwrap();
        assert_eq!(send(&mut ex), first);
        ex.on_frame(&CanFrame::from_raw(0x413, &[0x81, 0xc0, 0]).unwrap())
            .unwrap();
        assert_eq!(send(&mut ex).data(), &[0x81, 0x81, 3, 4]);
    }

    #[test]
    fn overflow_retransmission_repeats_only_the_nack() {
        let mut ex = ExplicitExchange::<8>::new();
        ex.start(route(), Request::get_attribute(1, 1, 7)).unwrap();
        send(&mut ex);
        let first = CanFrame::from_raw(0x413, &[0x81, 0x00, 0x8e, 1, 2, 3, 4, 5]).unwrap();
        ex.on_frame(&first).unwrap();
        assert_eq!(send(&mut ex).data(), &[0x81, 0xc0, 0]);
        let middle = CanFrame::from_raw(0x413, &[0x81, 0x41, 6, 7, 8, 9, 10, 11]).unwrap();
        ex.on_frame(&middle).unwrap();
        assert_eq!(send(&mut ex).data(), &[0x81, 0xc1, 1]);
        assert_eq!(ex.take_response(&mut []), Err(ClientError::TooLarge));
        ex.on_frame(&middle).unwrap();
        assert_eq!(send(&mut ex).data(), &[0x81, 0xc1, 1]);
        assert_eq!(ex.take_response(&mut []), Ok(None));

        let mut single = ExplicitExchange::<7>::new();
        single
            .start(route(), Request::get_attribute(1, 1, 7))
            .unwrap();
        send(&mut single);
        single.on_frame(&first).unwrap();
        assert_eq!(send(&mut single).data(), &[0x81, 0xc0, 1]);
        single.on_frame(&first).unwrap();
        assert_eq!(send(&mut single).data(), &[0x81, 0xc0, 1]);
        assert_eq!(single.take_response(&mut []), Err(ClientError::TooLarge));
        assert_eq!(single.take_response(&mut []), Ok(None));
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

    #[test]
    fn final_ack_abort_quarantines_xid_and_allows_two_byte_fragment_zero_response() {
        // Vol. 3 §2-10.2: two consecutive final-ACK timeouts trigger ResponseSync quarantine.
        let mut ex = ExplicitExchange::<16>::new();
        let write = Request::set_attribute(4, 7, 3, &[1, 2, 3, 4]);
        ex.start(route(), write).unwrap();
        send(&mut ex);
        ex.on_frame(&CanFrame::from_raw(0x413, &[0x81, 0xc0, 0]).unwrap())
            .unwrap();
        let last = send(&mut ex);
        ex.on_time(1_000);
        assert_eq!(send(&mut ex), last);
        ex.on_time(2_000);
        assert_eq!(ex.take_response(&mut []), Err(ClientError::Timeout));
        assert_eq!(ex.start(route(), write), Err(ClientError::NotConnected));

        // Alternate XID is allowed; 2-byte fragment 0 followed by service byte in fragment 1 succeeds.
        ex.start(alternate_route(), Request::get_attribute(1, 1, 7))
            .unwrap();
        send(&mut ex);
        ex.on_frame(&CanFrame::from_raw(0x413, &[0xc1, 0x00]).unwrap())
            .unwrap();
        assert_eq!(send(&mut ex).data(), &[0xc1, 0xc0, 0]);
        ex.on_frame(&CanFrame::from_raw(0x413, &[0xc1, 0x81, 0x8e, 0xaa, 0xbb]).unwrap())
            .unwrap();
        assert_eq!(send(&mut ex).data(), &[0xc1, 0xc1, 0]);
        let mut out = [0u8; 8];
        assert_eq!(ex.take_response(&mut out), Ok(Some(2)));
        assert_eq!(&out[..2], &[0xaa, 0xbb]);

        // Valid response cleared ResponseSync, so original XID works again.
        ex.start(route(), Request::get_attribute(1, 1, 1)).unwrap();
    }
}
