//! Acknowledged explicit message fragmentation (`DeviceNet` Vol. 3 Ed. 1.16 §2-9.3).

use crate::protocol::{additional_status, can_id, fragment, service};
use crate::{CanFrame, CanId, CipError, ReceiveBusy, TxOutcome};

const CHUNK: usize = fragment::EXPLICIT_FRAG_CHUNK;
// The interval is application-specific. This matches the CT31.4 GT-2000-D capture.
const ACK_TIMEOUT_MS: u64 = 1_000;

/// Validated return routing information for one explicit message connection port.
///
/// Pairs an 11-bit response [`CanId`] with the unfragmented explicit header byte
/// (XID bit 6 plus 6-bit peer MAC ID; fragment bit 7 is always cleared, Vol. 3 §2-7.3).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ExplicitRoute {
    id: CanId,
    header: u8,
}

impl ExplicitRoute {
    /// Creates a return route for `id` and `header`, clearing fragment bit 7.
    #[must_use]
    pub const fn new(id: CanId, header: u8) -> Self {
        Self {
            id,
            header: header & fragment::EXPLICIT_HEADER_MASK,
        }
    }

    /// Returns the 11-bit CAN identifier used for outgoing responses and fragment ACKs.
    #[must_use]
    pub const fn id(self) -> CanId {
        self.id
    }

    /// Returns the sanitized unfragmented explicit header byte (XID bit 6 + peer MAC ID).
    #[must_use]
    pub const fn header(self) -> u8 {
        self.header
    }

    const fn acknowledgment(self, count: u8, status: u8) -> CanFrame {
        CanFrame::from_array(
            self.id,
            [
                self.header | fragment::EXPLICIT_FRAG_BIT,
                fragment::KIND_ACK_BITS | count,
                status,
            ],
        )
    }
}

/// Outcome of processing one fragmented explicit frame or fragment ACK (Vol. 3 Ed. 1.16 §2-9.3).
#[must_use]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FragmentRx<'a> {
    /// Final fragment completed reassembly. The body includes the service byte,
    /// and the final ACK is already queued.
    Completed(&'a [u8]),
    /// A valid non-final fragment or duplicate fragment was accepted and acknowledged.
    Progress,
    /// Incoming fragmented body exceeded buffer capacity `N`; a `TooMuchData` ACK was queued.
    OverflowNackQueued,
    /// Peer acknowledged our last transmitted fragment (`ACK_OK`); transfer advanced or completed.
    AckAccepted,
    /// Peer rejected our last transmitted fragment with a non-zero ACK status; transfer aborted.
    AckRejected(u8),
    /// Frame was malformed, out of sequence, or addressed to a different route/XID and was ignored.
    Ignored,
}

impl<'a> FragmentRx<'a> {
    /// Returns `true` when this event represents valid protocol traffic that should
    /// refresh the explicit connection inactivity watchdog.
    #[must_use]
    pub const fn refreshes_watchdog(&self) -> bool {
        matches!(
            self,
            Self::Completed(_) | Self::Progress | Self::AckAccepted | Self::AckRejected(_)
        )
    }

    /// Returns the reassembled message body if this fragment completed reception.
    #[must_use]
    pub const fn completed(&self) -> Option<&'a [u8]> {
        match *self {
            Self::Completed(body) => Some(body),
            _ => None,
        }
    }
}

/// Outcome of advancing [`ExplicitFragmentEngine`]'s acknowledgment retry timer
/// (`DeviceNet` Vol. 3 Ed. 1.16 §2-9.3).
#[must_use]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FragmentTimerEvent {
    /// No acknowledgment timeout elapsed.
    None,
    /// An unacknowledged fragment was queued for its one-time retransmission.
    Retried,
    /// Retransmission also timed out without acknowledgment; transfer aborted.
    Aborted,
}

#[derive(Clone, Copy, Debug)]
struct Reception {
    route: ExplicitRoute,
    control: u8,
    // None retains only a negative ACK for replay (Table 2-9.6). Some(0) is
    // distinct: the first fragment may carry just the two header bytes.
    len: Option<u16>,
}

#[derive(Debug)]
struct Transmission {
    route: ExplicitRoute,
    len: u16,
    offset: u16,
    count: u8,
    deadline: Option<u64>,
    retried: bool,
}

impl Transmission {
    fn frame(&self, body: &[u8]) -> CanFrame {
        let mut bytes = [0u8; can_id::MAX_DLC];
        let len = usize::from(self.len).min(body.len());
        if len <= fragment::EXPLICIT_UNFRAG_MAX {
            let [first, tail @ ..] = &mut bytes;
            *first = self.route.header();
            if let (Some(dst), Some(src)) = (tail.get_mut(..len), body.get(..len)) {
                dst.copy_from_slice(src);
            }
            #[expect(
                clippy::cast_possible_truncation,
                reason = "len <= EXPLICIT_UNFRAG_MAX (7), so len + 1 <= 8 fits in u8"
            )]
            let dlc = (len + 1) as u8;
            return CanFrame::from_buf(self.route.id(), bytes, dlc);
        }
        let offset = usize::from(self.offset).min(len);
        let end = offset.saturating_add(CHUNK).min(len);
        let kind = if offset == 0 {
            fragment::KIND_FIRST_BITS
        } else if end == len {
            fragment::KIND_LAST_BITS
        } else {
            fragment::KIND_MIDDLE_BITS
        };
        let [b0, b1, payload @ ..] = &mut bytes;
        *b0 = self.route.header() | fragment::EXPLICIT_FRAG_BIT;
        *b1 = kind | self.count;
        let chunk_len = if let (Some(src), Some(dst)) = (
            body.get(offset..end),
            payload.get_mut(..end.saturating_sub(offset)),
        ) {
            dst.copy_from_slice(src);
            src.len()
        } else {
            0
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "chunk_len <= CHUNK (6), so 2 + chunk_len <= 8 fits in u8"
        )]
        let dlc = (2 + chunk_len) as u8;
        CanFrame::from_buf(self.route.id(), bytes, dlc)
    }
}

/// Acknowledged explicit fragmentation state machine for one connected port.
///
/// The const generic `N` sets the compile-time capacity in bytes for both
/// reassembled requests and outgoing response bodies (including the CIP service
/// byte). `N` must lie in `7..=65535`.
///
/// Use one engine per port. Filter by CAN identifier and peer before calling
/// [`Self::receive_fragment`]. Dispatch a request once on [`FragmentRx::Completed`].
/// The response can be prepared immediately because [`Self::pending`] yields
/// its final ACK first. Report one [`Self::tx_result`] per hardware completion.
/// While [`Self::transmitting`] is true, retain the response bytes for retries.
///
/// # Examples
///
/// ```
/// use devicenet_core::{
///     CanId, ExplicitFragmentEngine, ExplicitRoute, FragmentRx, TxOutcome,
/// };
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let route = ExplicitRoute::new(CanId::try_from(0x413)?, 0x01);
/// let mut engine = ExplicitFragmentEngine::<16>::new();
///
/// // Receive a 2-fragment explicit message (8 bytes total).
/// let first = [0x81, 0x00, 0x10, 0x04, 0x02, 0x03, 0x11, 0x22];
/// let last = [0x81, 0x81, 0x33, 0x44];
/// assert_eq!(engine.receive_fragment(&first, route), Ok(FragmentRx::Progress));
/// engine.tx_result(TxOutcome::Sent, 10);
///
/// let rx = engine.receive_fragment(&last, route)?;
/// assert_eq!(rx.completed(), Some(&[0x10, 0x04, 0x02, 0x03, 0x11, 0x22, 0x33, 0x44][..]));
/// assert!(rx.refreshes_watchdog());
///
/// // Build the response in place while the final ACK is pending.
/// engine.send_response(route, |input, out| {
///     out[0] = input[0] | 0x80;
///     1
/// });
/// assert_eq!(engine.pending().unwrap().data(), &[0x81, 0xC1, 0x00]);
/// engine.tx_result(TxOutcome::Sent, 11);
/// assert_eq!(engine.pending().unwrap().data(), &[0x01, 0x90]);
/// engine.tx_result(TxOutcome::Sent, 12);
/// assert!(!engine.transmitting());
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct ExplicitFragmentEngine<const N: usize> {
    input: [u8; N],
    output: [u8; N],
    reception: Option<Reception>,
    transmission: Option<Transmission>,
    ack: Option<CanFrame>,
    outgoing: Option<CanFrame>,
    ack_timeout_ms: u64,
}

impl<const N: usize> Default for ExplicitFragmentEngine<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ExplicitFragmentEngine<N> {
    /// Creates an engine with the default 1 000 ms fragment acknowledgment timeout.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_ack_timeout(ACK_TIMEOUT_MS)
    }

    /// Creates an engine with a custom fragment acknowledgment timeout in milliseconds.
    ///
    /// The timer starts on [`TxOutcome::Sent`]. A zero timeout makes the next
    /// timer check immediately eligible to retry or abort. An engine with
    /// `N == 7` rejects fragmented reception with [`FragmentRx::OverflowNackQueued`].
    /// Construction fails at compile time if `N < 7` or `N > u16::MAX`.
    #[must_use]
    pub const fn with_ack_timeout(ack_timeout_ms: u64) -> Self {
        const {
            assert!(
                N >= fragment::EXPLICIT_UNFRAG_MAX && N <= u16::MAX as usize,
                "explicit fragment buffer capacity N must be in 7..=65535"
            );
        }
        Self {
            input: [0; N],
            output: [0; N],
            reception: None,
            transmission: None,
            ack: None,
            outgoing: None,
            ack_timeout_ms,
        }
    }

    /// Returns the compile-time body buffer capacity in bytes (`N`).
    #[must_use]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Discards all in-flight transfers, queued frames and ACK deadlines.
    ///
    /// The buffers are reused without erasing their bytes. Retire pending
    /// driver completions before reusing this engine.
    pub fn reset(&mut self) {
        self.reception = None;
        self.transmission = None;
        self.ack = None;
        self.outgoing = None;
    }

    /// Reports whether an outgoing response transfer is currently in progress.
    ///
    /// Remains `true` for multi-frame sends waiting for a peer ACK after CAN
    /// transmission completes.
    #[must_use]
    pub const fn transmitting(&self) -> bool {
        self.transmission.is_some()
    }

    /// Reports whether a multi-frame request is mid-reassembly and awaiting more fragments.
    #[must_use]
    pub fn receiving(&self) -> bool {
        self.reception.is_some_and(|rx| {
            rx.len.is_some() && rx.control >> fragment::KIND_SHIFT != fragment::KIND_LAST
        })
    }

    /// Returns the next CAN frame queued for transmission, prioritizing ACKs.
    ///
    /// While waiting for an ACK from the peer this may return `None` even
    /// though [`Self::transmitting`] is true. Keep servicing [`Self::next_deadline`].
    #[must_use]
    pub fn pending(&self) -> Option<&CanFrame> {
        // A completed request has two outputs. Its final ACK must be sent first.
        self.ack.as_ref().or(self.outgoing.as_ref())
    }

    /// Records the completion status of the frame returned by [`Self::pending`].
    ///
    /// `now` is the monotonic completion time in milliseconds. [`TxOutcome::Retry`]
    /// leaves the frame pending and does not consume the protocol retry.
    pub fn tx_result(&mut self, outcome: TxOutcome, now: u64) {
        if outcome != TxOutcome::Sent {
            return;
        }
        if self.ack.take().is_some() {
            return;
        }
        if self.outgoing.take().is_none() {
            return;
        }
        if let Some(tx) = self.transmission.as_mut() {
            if usize::from(tx.len) <= fragment::EXPLICIT_UNFRAG_MAX {
                self.transmission = None;
                self.reception = None;
            } else {
                tx.deadline = Some(now.saturating_add(self.ack_timeout_ms));
            }
        }
    }

    /// Advances the fragment acknowledgment retry timer to `now` milliseconds.
    pub fn on_time(&mut self, now: u64) {
        let _event = self.advance_timer(now);
    }

    /// Advances the fragment acknowledgment retry timer to `now` milliseconds and reports
    /// whether a retransmission was queued or the transfer aborted after exhausting retries.
    ///
    /// # Examples
    ///
    /// Each fragment gets one protocol retry. The second interval starts
    /// at transmission of the retry (Vol. 3 Ed. 1.16 Table 2-9.5).
    ///
    /// ```
    /// use devicenet_core::{CanId, ExplicitFragmentEngine, ExplicitRoute, FragmentTimerEvent, TxOutcome};
    ///
    /// let mut port = ExplicitFragmentEngine::<8>::with_ack_timeout(25);
    /// let route = ExplicitRoute::new(CanId::try_new(0x413).unwrap(), 1);
    /// port.send_response(route, |_, out| {
    ///     out.copy_from_slice(&[0x8e, 1, 2, 3, 4, 5, 6, 7]);
    ///     out.len()
    /// });
    /// let first = port.pending().copied();
    /// port.tx_result(TxOutcome::Sent, 10);
    /// assert_eq!(port.next_deadline(), Some(35));
    /// assert_eq!(port.on_time_checked(35), FragmentTimerEvent::Retried);
    /// assert_eq!(port.pending().copied(), first);
    /// assert_eq!(port.next_deadline(), None);
    /// port.tx_result(TxOutcome::Sent, 40);
    /// assert_eq!(port.on_time_checked(65), FragmentTimerEvent::Aborted);
    /// assert!(!port.transmitting());
    /// ```
    pub fn on_time_checked(&mut self, now: u64) -> FragmentTimerEvent {
        self.advance_timer(now)
    }

    fn advance_timer(&mut self, now: u64) -> FragmentTimerEvent {
        let Some(tx) = self.transmission.as_mut() else {
            return FragmentTimerEvent::None;
        };
        if tx.deadline.is_none_or(|deadline| now < deadline) {
            return FragmentTimerEvent::None;
        }
        if tx.retried {
            self.transmission = None;
            self.reception = None;
            FragmentTimerEvent::Aborted
        } else {
            tx.deadline = None; // Start the next interval when the retry actually leaves CAN.
            tx.retried = true;
            self.outgoing = Some(tx.frame(&self.output));
            FragmentTimerEvent::Retried
        }
    }

    /// Returns the next ACK timeout deadline in milliseconds, if awaiting a peer ACK.
    #[must_use]
    pub fn next_deadline(&self) -> Option<u64> {
        self.transmission.as_ref().and_then(|tx| tx.deadline)
    }

    /// Returns `(route_header, fragment_control)` for the latest acknowledged fragment.
    ///
    /// This includes negative acknowledgments, so upper layers can recognize a
    /// retry even when the oversized body has already been discarded.
    #[must_use]
    pub fn last_rx_receipt(&self) -> Option<(u8, u8)> {
        self.reception.map(|rx| (rx.route.header(), rx.control))
    }

    /// Cancels any partial fragment state before dispatching an unfragmented request.
    ///
    /// This includes a transmission waiting for a peer ACK. The caller
    /// processes the unfragmented body directly from its CAN frame.
    ///
    /// # Errors
    ///
    /// Returns [`ReceiveBusy`] if a queued ACK or outgoing response frame has
    /// not yet been transmitted.
    pub fn accept_unfragmented(&mut self) -> Result<(), ReceiveBusy> {
        if self.pending().is_some() {
            return Err(ReceiveBusy);
        }
        self.reset();
        Ok(())
    }

    /// Returns the currently reassembled input slice (empty when no reception is recorded).
    ///
    /// It can be a partial message. Use [`FragmentRx::completed`] to detect
    /// a newly completed body without dispatching duplicate final fragments.
    #[must_use]
    pub fn input_data(&self) -> &[u8] {
        self.input.get(..self.input_len()).unwrap_or(&[])
    }

    fn input_len(&self) -> usize {
        self.reception.and_then(|rx| rx.len).map_or(0, usize::from)
    }

    /// Returns mutable access to the outgoing response body buffer.
    ///
    /// Write a complete body including its service byte, then commit its
    /// length with [`Self::finish_response`]. Modifying this buffer during a
    /// transfer can change subsequent fragments and retransmissions.
    #[must_use]
    pub fn response_buffer(&mut self) -> &mut [u8] {
        &mut self.output
    }

    /// Returns the currently reassembled input slice and mutable response buffer simultaneously.
    #[must_use]
    pub fn buffers(&mut self) -> (&[u8], &mut [u8]) {
        let input = self.input.get(..self.input_len()).unwrap_or(&[]);
        (input, &mut self.output)
    }

    /// Starts sending the first `len` bytes of [`Self::response_buffer`] on `route`.
    ///
    /// This replaces any in-flight response and preserves a queued fragment ACK.
    /// If `len` is zero or exceeds the compile-time buffer capacity `N`, the
    /// engine substitutes a 3-byte `ReplyDataTooLarge` (`0x11`) error response
    /// instead of indexing out of bounds.
    pub fn finish_response(&mut self, len: usize, route: ExplicitRoute) {
        let len = match u16::try_from(len) {
            Ok(n) if n > 0 && usize::from(n) <= N => n,
            _ => {
                // Even a misreported application length must not index outside the send buffer.
                // Construction guarantees N >= 7.
                if let Some(dst) = self.output.get_mut(..3) {
                    dst.copy_from_slice(&[
                        service::ERROR_RESPONSE,
                        CipError::ReplyDataTooLarge.as_u8(),
                        additional_status::NONE,
                    ]);
                }
                3
            }
        };
        let tx = Transmission {
            route,
            len,
            offset: 0,
            count: 0,
            deadline: None,
            retried: false,
        };
        self.outgoing = Some(tx.frame(&self.output));
        self.transmission = Some(tx);
    }

    /// Populates the outgoing response buffer from the current input slice and starts sending on `route`.
    ///
    /// Convenience wrapper over [`Self::buffers`] and [`Self::finish_response`].
    /// `build` receives the current request body and an `N`-byte output buffer.
    /// Return the number of initialized bytes including the response service.
    pub fn send_response(
        &mut self,
        route: ExplicitRoute,
        build: impl FnOnce(&[u8], &mut [u8]) -> usize,
    ) {
        let len = {
            let (input, output) = self.buffers();
            build(input, output)
        };
        self.finish_response(len, route);
    }

    /// Processes one fragmented explicit frame or fragment ACK addressed to `route`.
    ///
    /// Pass the entire CAN payload, including the explicit header and
    /// fragmentation control byte. `route` identifies the return port and XID.
    /// The engine checks the fragment flag and XID. The caller verifies the
    /// incoming CAN ID and MAC, e.g. with [`crate::UcmmResponder::connected_route`].
    ///
    /// A final fragment yields [`FragmentRx::Completed`]. A retransmission
    /// matching the saved final receipt queues another ACK and yields
    /// [`FragmentRx::Progress`] without redelivering the request.
    /// A repeated overflowing middle or final fragment replays the negative
    /// ACK and yields [`FragmentRx::OverflowNackQueued`] again.
    ///
    /// # Errors
    ///
    /// Returns [`ReceiveBusy`] when an uncompleted ACK or outgoing fragment is
    /// still pending on CAN and the caller must retry this frame later.
    pub fn receive_fragment(
        &mut self,
        bytes: &[u8],
        route: ExplicitRoute,
    ) -> Result<FragmentRx<'_>, ReceiveBusy> {
        let &[header, control, ref data @ ..] = bytes else {
            return Ok(FragmentRx::Ignored);
        };
        if header & fragment::EXPLICIT_FRAG_BIT == 0
            || (header ^ route.header()) & fragment::EXPLICIT_XID_BIT != 0
            || data.len() > CHUNK
        {
            return Ok(FragmentRx::Ignored);
        }
        let kind = control >> fragment::KIND_SHIFT;
        let count = control & fragment::COUNT_MASK;
        if kind == fragment::KIND_ACK {
            return match *data {
                [status] => self.receive_ack(route, count, status),
                _ => Ok(FragmentRx::Ignored),
            };
        }
        if self.pending().is_some() {
            return Err(ReceiveBusy);
        }
        let offset = if kind == fragment::KIND_FIRST {
            // Table 2-9.6 requires count zero for the first explicit fragment.
            self.reception = None;
            if count != 0 {
                return Ok(FragmentRx::Ignored);
            }
            self.transmission = None;
            if N <= fragment::EXPLICIT_UNFRAG_MAX {
                // Vol. 3 Ed. 1.16 §§2-4.1, 2-9.3 & DeviceNet PCTS §2.0.2 Step 15 (CT31.5
                // CXprtLyrTest 0x0ffab0 / 0x100960): when Consumed_connection_size < 8 (N == 7),
                // fragmented explicit consumption is unsupported and the first fragment must
                // immediately return ACK status 0x01 (Too_Much_Data).
                return Ok(self.queue_overflow(route, control));
            }
            0
        } else {
            let Some(rx) = self.reception else {
                return Ok(FragmentRx::Ignored);
            };
            if rx.route != route {
                return Ok(FragmentRx::Ignored);
            }
            if rx.control == control {
                // Replay the original ACK, including a negative one, without
                // appending data or delivering the message again (Table 2-9.6).
                if rx.len.is_none() {
                    return Ok(self.queue_overflow(route, control));
                }
                self.ack = Some(route.acknowledgment(count, fragment::ACK_OK));
                return Ok(FragmentRx::Progress);
            }
            let Some(len) = rx.len.filter(|_| {
                rx.control >> fragment::KIND_SHIFT != fragment::KIND_LAST
                    && count == fragment::next_count(rx.control)
            }) else {
                self.reception = None;
                return Ok(FragmentRx::Ignored);
            };
            usize::from(len)
        };

        let Some((end, end_u16, dest)) = offset.checked_add(data.len()).and_then(|end| {
            let end_u16 = u16::try_from(end).ok()?;
            let dest = self.input.get_mut(offset..end)?;
            Some((end, end_u16, dest))
        }) else {
            return Ok(self.queue_overflow(route, control));
        };
        dest.copy_from_slice(data);
        self.reception = Some(Reception {
            route,
            control,
            len: Some(end_u16),
        });
        self.ack = Some(route.acknowledgment(count, fragment::ACK_OK));
        Ok(if kind == fragment::KIND_LAST {
            FragmentRx::Completed(self.input.get(..end).unwrap_or(&[]))
        } else {
            FragmentRx::Progress
        })
    }

    fn queue_overflow(&mut self, route: ExplicitRoute, control: u8) -> FragmentRx<'_> {
        self.reception = Some(Reception {
            route,
            control,
            len: None,
        });
        self.ack =
            Some(route.acknowledgment(control & fragment::COUNT_MASK, fragment::ACK_TOO_MUCH_DATA));
        FragmentRx::OverflowNackQueued
    }

    fn receive_ack(
        &mut self,
        route: ExplicitRoute,
        count: u8,
        status: u8,
    ) -> Result<FragmentRx<'_>, ReceiveBusy> {
        let Some(tx) = self.transmission.as_mut() else {
            return Ok(FragmentRx::Ignored);
        };
        if tx.route != route
            || usize::from(tx.len) <= fragment::EXPLICIT_UNFRAG_MAX
            || tx.count != count
        {
            return Ok(FragmentRx::Ignored);
        }
        if self.outgoing.is_some() {
            // A driver may have already submitted this fragment; keep its completion valid.
            return Err(ReceiveBusy);
        }
        if tx.deadline.is_none() {
            return Ok(FragmentRx::Ignored);
        }
        let end = tx.offset.saturating_add(fragment::EXPLICIT_FRAG_CHUNK_U16);
        self.reception = None;
        if status != fragment::ACK_OK {
            self.transmission = None;
            return Ok(FragmentRx::AckRejected(status));
        }
        if end >= tx.len {
            self.transmission = None;
        } else {
            tx.offset = end;
            tx.count = fragment::next_count(tx.count);
            tx.retried = false;
            tx.deadline = None;
            self.outgoing = Some(tx.frame(&self.output));
        }
        Ok(FragmentRx::AckAccepted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: CanId = CanId::new(0x413).unwrap();
    const HEADER: u8 = 1;
    const ROUTE: ExplicitRoute = ExplicitRoute::new(PORT, HEADER);

    #[test]
    fn every_nonzero_explicit_first_count_discards_the_incomplete_series() {
        // Table 2-9.6 is the formal explicit reception matrix. I/O's
        // single-frame 0x3F marker does not start an explicit series.
        let mut engine = ExplicitFragmentEngine::<16>::new();
        for count in 1..=fragment::COUNT_MASK {
            assert_eq!(
                engine.receive_fragment(&[0x81, 0, 0x10, 4], ROUTE),
                Ok(FragmentRx::Progress)
            );
            engine.tx_result(TxOutcome::Sent, 0);
            assert_eq!(
                engine.receive_fragment(&[0x81, count, 0x10, 4], ROUTE),
                Ok(FragmentRx::Ignored)
            );
            assert_eq!(
                engine.receive_fragment(&[0x81, 0x81, 7, 3], ROUTE),
                Ok(FragmentRx::Ignored)
            );
            assert!(engine.pending().is_none());
            assert!(engine.input_data().is_empty());
        }
    }

    #[test]
    fn new_first_fragment_replaces_incomplete_data_and_uses_the_new_xid() {
        let mut engine = ExplicitFragmentEngine::<16>::new();
        assert_eq!(
            engine.receive_fragment(&[0x81, 0, 0x10, 4, 7, 3, 1, 2], ROUTE),
            Ok(FragmentRx::Progress)
        );
        engine.tx_result(TxOutcome::Sent, 0);
        let new_route = ExplicitRoute::new(PORT, 0x41);
        let rx = engine
            .receive_fragment(&[0xc1, 0, 0x0e, 1], new_route)
            .unwrap();
        assert_eq!(rx, FragmentRx::Progress);
        assert_eq!(engine.pending().unwrap().data(), &[0xc1, 0xc0, 0]);
        engine.tx_result(TxOutcome::Sent, 1);
        assert_eq!(
            engine.receive_fragment(&[0x81, 0x81, 3, 4], ROUTE),
            Ok(FragmentRx::Ignored)
        );
        let rx = engine
            .receive_fragment(&[0xc1, 0x81, 1, 2], new_route)
            .unwrap();
        assert_eq!(rx.completed(), Some(&[0x0e, 1, 1, 2][..]));
        assert_eq!(engine.pending().unwrap().data(), &[0xc1, 0xc1, 0]);
    }

    #[test]
    fn retries_once_after_wire_completion_and_ignores_stale_acks() {
        // Vol. 3 Ed. 1.16 table 2-9.5; CT31.4 GT-2000-D records 55–63.
        let mut engine = ExplicitFragmentEngine::<23>::new();
        engine.response_buffer()[..10].copy_from_slice(&[0x8e, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        engine.finish_response(10, ROUTE);
        let first = CanFrame::new(PORT, &[0x81, 0, 0x8e, 1, 2, 3, 4, 5]).unwrap();
        assert_eq!(engine.pending(), Some(&first));
        engine.tx_result(TxOutcome::Retry, 1);
        engine.on_time(7_000);
        assert_eq!(engine.next_deadline(), None);
        engine.tx_result(TxOutcome::Sent, 7_000);
        for (bytes, header) in [([0x81, 0xc3, 0], 1), ([0xc1, 0xc0, 0], 0x41)] {
            assert_eq!(
                engine.receive_fragment(&bytes, ExplicitRoute::new(PORT, header)),
                Ok(FragmentRx::Ignored)
            );
            assert!(engine.pending().is_none());
        }
        assert_eq!(engine.next_deadline(), Some(8_000));
        engine.on_time(8_000);
        assert_eq!(engine.pending(), Some(&first));
        engine.tx_result(TxOutcome::Sent, 8_020);
        assert_eq!(
            engine.receive_fragment(&[0x81, 0xc0, 0], ROUTE),
            Ok(FragmentRx::AckAccepted)
        );
        let last = CanFrame::new(PORT, &[0x81, 0x81, 6, 7, 8, 9]).unwrap();
        assert_eq!(engine.pending(), Some(&last));
        engine.tx_result(TxOutcome::Sent, 8_030);
        engine.on_time(9_030);
        assert_eq!(engine.pending(), Some(&last));
        engine.tx_result(TxOutcome::Sent, 9_031);
        engine.on_time(10_031);
        assert_eq!(
            engine.receive_fragment(&[0x81, 0xc1, 0], ROUTE),
            Ok(FragmentRx::Ignored)
        );
        assert!(engine.pending().is_none());
        assert!(engine.next_deadline().is_none());
    }

    #[test]
    fn duplicate_final_only_reacks_and_queued_reply_survives_backpressure() {
        // Vol. 3 Ed. 1.16 table 2-9.6 and fig. 2-9.12; GT-2000-D records 230–237.
        let mut engine = ExplicitFragmentEngine::<16>::new();
        let first = [0x81, 0, 0x10, 4, 2, 3, 11, 22];
        let last = [0x81, 0x81, 33, 44];
        assert_eq!(
            engine.receive_fragment(&first, ROUTE),
            Ok(FragmentRx::Progress)
        );
        assert_eq!(engine.receive_fragment(&last, ROUTE), Err(ReceiveBusy));
        engine.tx_result(TxOutcome::Sent, 100);
        let rx = engine.receive_fragment(&last, ROUTE).unwrap();
        assert_eq!(rx.completed(), Some(&[0x10, 4, 2, 3, 11, 22, 33, 44][..]));
        assert_eq!(engine.input_data(), &[0x10, 4, 2, 3, 11, 22, 33, 44]);
        engine.send_response(ROUTE, |input, output| {
            output[0] = input[0] | 0x80;
            1
        });
        assert_eq!(engine.pending().unwrap().data(), &[0x81, 0xc1, 0]);
        engine.tx_result(TxOutcome::Sent, 101);
        assert_eq!(engine.receive_fragment(&last, ROUTE), Err(ReceiveBusy));
        assert_eq!(engine.pending().unwrap().data(), &[1, 0x90]);
        engine.tx_result(TxOutcome::Sent, 102);
        // Once the unfragmented Explicit Response leaves CAN (Vol. 3 §2-10.2), the
        // completed request reception is retired so late stray finals or a subsequent
        // request that dropped fragment 0x00 are ignored rather than falsely ACKed.
        assert_eq!(engine.last_rx_receipt(), None);
        assert_eq!(
            engine.receive_fragment(&last, ROUTE),
            Ok(FragmentRx::Ignored)
        );
        assert!(engine.pending().is_none());
    }

    #[test]
    fn wrong_count_overflow_and_sequence_wrap_obey_the_actual_body_capacity() {
        // Vol. 3 Ed. 1.16 §§2-9.1, 2-9.3; CT31.4 GT-2000-D records 210–219, 244–286.
        let mut engine = ExplicitFragmentEngine::<400>::new();
        assert_eq!(engine.capacity(), 400);
        for ordinal in 0u16..=66 {
            let count = u8::try_from(ordinal % 64).expect("modulo 64 fits in u8");
            let kind = if ordinal == 0 { 0 } else { 0x40 };
            let mut bytes = [42; 8];
            bytes[..2].copy_from_slice(&[0x81, kind | count]);
            let rx = engine.receive_fragment(&bytes, ROUTE).unwrap();
            if ordinal == 66 {
                assert_eq!(rx, FragmentRx::OverflowNackQueued);
                assert!(!rx.refreshes_watchdog());
            } else {
                assert_eq!(rx, FragmentRx::Progress);
                assert!(rx.refreshes_watchdog());
            }
            let status = u8::from(ordinal == 66);
            assert_eq!(
                engine.pending().unwrap().data(),
                &[0x81, 0xc0 | count, status]
            );
            engine.tx_result(TxOutcome::Sent, 0);
        }
        for control in [0, 0x41, 0x81, 0x82] {
            let bytes = [0x81, control, 1];
            let rx = engine.receive_fragment(&bytes, ROUTE).unwrap();
            if control <= 0x41 {
                assert_eq!(rx, FragmentRx::Progress);
                assert!(engine.pending().is_some());
            } else {
                assert_eq!(rx, FragmentRx::Ignored);
                assert!(engine.pending().is_none());
            }
            engine.tx_result(TxOutcome::Sent, 0);
        }
    }

    #[test]
    fn lost_negative_ack_is_replayed_without_resuming_reassembly() {
        // Table 2-9.6: a repeated middle or final fragment gets the previous
        // acknowledgment, including its original error status.
        for control in [0x41, 0x81] {
            let mut engine = ExplicitFragmentEngine::<8>::new();
            let first = [0x81, 0, 0x10, 4, 2, 3, 1, 2];
            let overflow = [0x81, control, 3, 4, 5];
            assert_eq!(
                engine.receive_fragment(&first, ROUTE),
                Ok(FragmentRx::Progress)
            );
            engine.tx_result(TxOutcome::Sent, 1);
            for now in [2, 3] {
                let rx = engine.receive_fragment(&overflow, ROUTE).unwrap();
                assert_eq!(rx, FragmentRx::OverflowNackQueued);
                assert!(!rx.refreshes_watchdog());
                assert_eq!(engine.pending().unwrap().data(), &[0x81, 0xc1, 1]);
                assert_eq!(engine.last_rx_receipt(), Some((HEADER, control)));
                assert!(!engine.receiving());
                assert!(engine.input_data().is_empty());
                assert_eq!(engine.receive_fragment(&overflow, ROUTE), Err(ReceiveBusy));
                engine.tx_result(TxOutcome::Sent, now);
            }
            let other = ExplicitRoute::new(PORT, HEADER | 0x40);
            assert_eq!(
                engine.receive_fragment(&[0xc1, control, 3], other),
                Ok(FragmentRx::Ignored)
            );
            assert_eq!(engine.last_rx_receipt(), Some((HEADER, control)));
            assert_eq!(
                engine.receive_fragment(&[0x81, 0x82, 3], ROUTE),
                Ok(FragmentRx::Ignored)
            );
            assert!(engine.pending().is_none());
            assert_eq!(engine.last_rx_receipt(), None);

            // A new series with the same route and count can succeed.
            assert_eq!(
                engine.receive_fragment(&first, ROUTE),
                Ok(FragmentRx::Progress)
            );
            engine.tx_result(TxOutcome::Sent, 4);
            let rx = engine.receive_fragment(&[0x81, 0x81, 3, 4], ROUTE).unwrap();
            assert_eq!(rx.completed(), Some(&[0x10, 4, 2, 3, 1, 2, 3, 4][..]));
            assert_eq!(engine.pending().unwrap().data(), &[0x81, 0xc1, 0]);
        }
    }

    #[test]
    fn transmitting_wraps_only_after_ack_and_retries_the_same_fragment() {
        // §2-9.1: middle fragments may legitimately have count 0 after 63.
        let mut engine = ExplicitFragmentEngine::<391>::with_ack_timeout(10);
        engine.send_response(ROUTE, |_, out| {
            out.fill(0x5a);
            out.len()
        });
        for ordinal in 0u8..=65 {
            let count = ordinal % 64;
            let kind = match ordinal {
                0 => 0,
                65 => 0x80,
                _ => 0x40,
            };
            let frame = *engine.pending().unwrap();
            assert_eq!(frame.data()[..2], [0x81, kind | count]);
            assert_eq!(frame.data().len(), if ordinal == 65 { 3 } else { 8 });
            let now = u64::from(ordinal) * 20;
            engine.tx_result(TxOutcome::Sent, now);
            if ordinal == 63 {
                assert_eq!(
                    engine.on_time_checked(now + 10),
                    FragmentTimerEvent::Retried
                );
                assert_eq!(engine.pending(), Some(&frame));
                engine.tx_result(TxOutcome::Sent, now + 11);
            }
            assert_eq!(
                engine.receive_fragment(&[0x81, 0xc0 | count, 0], ROUTE),
                Ok(FragmentRx::AckAccepted)
            );
        }
        assert!(!engine.transmitting());
        assert!(engine.pending().is_none());
    }

    #[test]
    fn watchdog_activity_tracks_accepted_frames_and_unfragmented_requests_cancel_partial_data() {
        // Vol. 3 Ed. 1.16 tables 2-9.5 and 2-9.6; CT31.4 GT-2000-D records 200–209.
        let mut engine = ExplicitFragmentEngine::<8>::new();
        let rx = engine.receive_fragment(&[0x81, 0, 0x10], ROUTE).unwrap();
        assert_eq!(rx, FragmentRx::Progress);
        assert!(rx.refreshes_watchdog());
        assert_eq!(engine.accept_unfragmented(), Err(ReceiveBusy));
        engine.tx_result(TxOutcome::Sent, 100);
        let wrong_xid = ExplicitRoute::new(PORT, 0x41);
        let rx = engine
            .receive_fragment(&[0xc1, 0x81, 42], wrong_xid)
            .unwrap();
        assert_eq!(rx, FragmentRx::Ignored);
        assert!(!rx.refreshes_watchdog());
        assert!(engine.pending().is_none());
        engine.accept_unfragmented().unwrap();
        assert!(engine.buffers().0.is_empty());
        assert_eq!(
            engine.receive_fragment(&[0x81, 0x81, 42], ROUTE),
            Ok(FragmentRx::Ignored)
        );
        assert!(engine.pending().is_none());
        engine.finish_response(8, ROUTE);
        engine.tx_result(TxOutcome::Sent, 101);
        let rx = engine.receive_fragment(&[0x81, 0xc0, 0x0f], ROUTE).unwrap();
        assert_eq!(rx, FragmentRx::AckRejected(0x0f));
        assert!(rx.refreshes_watchdog());
        assert!(engine.next_deadline().is_none());
        assert!(engine.pending().is_none());
    }

    #[test]
    fn custom_ack_timeout_and_last_rx_receipt() {
        let mut engine = ExplicitFragmentEngine::<16>::with_ack_timeout(250);
        assert_eq!(engine.last_rx_receipt(), None);

        let xid_route = ExplicitRoute::new(PORT, 0x40 | HEADER);
        let first = [0xc1, 0x00, 0x0e, 4, 2, 3, 11, 22];
        let last = [0xc1, 0x81, 33];
        assert_eq!(
            engine.receive_fragment(&first, xid_route),
            Ok(FragmentRx::Progress)
        );
        assert_eq!(engine.last_rx_receipt(), Some((0x40 | HEADER, 0x00)));
        engine.tx_result(TxOutcome::Sent, 10);

        let rx = engine.receive_fragment(&last, xid_route).unwrap();
        assert_eq!(rx.completed().unwrap().len(), 7);
        assert_eq!(engine.last_rx_receipt(), Some((0x40 | HEADER, 0x81)));
        engine.tx_result(TxOutcome::Sent, 11);

        engine.response_buffer()[..8].copy_from_slice(&[0x8e, 1, 2, 3, 4, 5, 6, 7]);
        engine.finish_response(8, xid_route);
        engine.tx_result(TxOutcome::Sent, 100);
        assert_eq!(engine.next_deadline(), Some(350));

        engine.accept_unfragmented().unwrap();
        assert_eq!(engine.last_rx_receipt(), None);
    }

    #[test]
    fn finish_response_substitutes_reply_too_large_for_invalid_lengths() {
        let mut engine = ExplicitFragmentEngine::<16>::new();
        engine.finish_response(0, ROUTE);
        assert_eq!(
            engine.pending().unwrap().data(),
            &[HEADER, service::ERROR_RESPONSE, 0x11, 0xFF]
        );
        engine.tx_result(TxOutcome::Sent, 1);

        engine.finish_response(17, ROUTE);
        assert_eq!(
            engine.pending().unwrap().data(),
            &[HEADER, service::ERROR_RESPONSE, 0x11, 0xFF]
        );
    }

    #[test]
    fn capacity_seven_rejects_first_fragment_immediately_with_too_much_data() {
        // Vol. 3 Ed. 1.16 §§2-4.1, 2-9.3; DeviceNet PCTS §2.0.2 Step 15; CT31.5 CXprtLyrTest
        // 0x0ffab0 & 0x100960: Consumed_connection_size < 8 (N == 7) does not support fragmented
        // explicit consumption and immediately NACKs fragment 0 with ACK_TOO_MUCH_DATA (0x01).
        let mut small = ExplicitFragmentEngine::<7>::new();
        assert_eq!(
            small.receive_fragment(&[0x81, 0x00, 0x0e, 1, 1, 1, 0, 0], ROUTE),
            Ok(FragmentRx::OverflowNackQueued)
        );
        assert_eq!(
            small.pending().unwrap().data(),
            &[0x81, 0xc0, fragment::ACK_TOO_MUCH_DATA]
        );
        assert_eq!(small.last_rx_receipt(), Some((HEADER, 0)));
        assert!(!small.receiving());
        small.tx_result(TxOutcome::Sent, 1);
        assert_eq!(
            small.receive_fragment(&[0x81, 0x81, 0, 0], ROUTE),
            Ok(FragmentRx::Ignored)
        );
        assert!(small.pending().is_none());

        // N == 8 supports fragmented explicit consumption and reassembles an 8-byte body.
        let mut frag = ExplicitFragmentEngine::<8>::new();
        assert_eq!(
            frag.receive_fragment(&[0x81, 0x00, 0x10, 4, 8, 3, 1, 2], ROUTE),
            Ok(FragmentRx::Progress)
        );
        assert_eq!(
            frag.pending().unwrap().data(),
            &[0x81, 0xc0, fragment::ACK_OK]
        );
        frag.tx_result(TxOutcome::Sent, 2);
        let completed = frag
            .receive_fragment(&[0x81, 0x81, 3, 4], ROUTE)
            .expect("second fragment accepted");
        assert_eq!(
            completed.completed(),
            Some(&[0x10, 4, 8, 3, 1, 2, 3, 4][..])
        );
        assert_eq!(
            frag.pending().unwrap().data(),
            &[0x81, 0xc1, fragment::ACK_OK]
        );
    }

    #[test]
    fn dropped_first_fragment_after_unfragmented_or_fragmented_reply_is_ignored() {
        let mut engine = ExplicitFragmentEngine::<32>::new();
        // Request 1: two fragments (<6-byte valid non-final fragment preserved per Vol. 3 Table 2-9.6).
        let first = [0x81, 0x00, 0x0e, 0x01, 0x01];
        let last = [0x81, 0x81, 0x01];
        assert_eq!(
            engine.receive_fragment(&first, ROUTE),
            Ok(FragmentRx::Progress)
        );
        engine.tx_result(TxOutcome::Sent, 10);
        let req = engine.receive_fragment(&last, ROUTE).unwrap();
        assert_eq!(req.completed(), Some(&[0x0e, 0x01, 0x01, 0x01][..]));

        // Unfragmented response completes on CAN -> clears self.reception.
        engine.send_response(ROUTE, |input, output| {
            output[0] = input[0] | 0x80;
            output[1] = 0x34;
            output[2] = 0x12;
            3
        });
        engine.tx_result(TxOutcome::Sent, 11); // ACK for last request fragment
        engine.tx_result(TxOutcome::Sent, 12); // unfragmented response
        assert_eq!(engine.last_rx_receipt(), None);

        // Request 2 drops fragment 0x00 and only fragment 0x81 arrives -> must be Ignored!
        let dropped_00_then_81 = engine.receive_fragment(&[0x81, 0x81, 0x99], ROUTE).unwrap();
        assert_eq!(dropped_00_then_81, FragmentRx::Ignored);
        assert!(!dropped_00_then_81.refreshes_watchdog());
        assert!(engine.pending().is_none());

        // Request 3 completes and sends a fragmented response (8 bytes -> 2 fragments).
        assert_eq!(
            engine.receive_fragment(&first, ROUTE),
            Ok(FragmentRx::Progress)
        );
        engine.tx_result(TxOutcome::Sent, 20);
        assert!(
            engine
                .receive_fragment(&last, ROUTE)
                .unwrap()
                .completed()
                .is_some()
        );
        engine.send_response(ROUTE, |_input, output| {
            output[..8].copy_from_slice(&[0x8e, 1, 2, 3, 4, 5, 6, 7]);
            8
        });
        engine.tx_result(TxOutcome::Sent, 21); // ACK for request last fragment
        engine.tx_result(TxOutcome::Sent, 22); // response fragment 0
        assert_eq!(
            engine.receive_fragment(&[0x81, 0xc0, fragment::ACK_OK], ROUTE),
            Ok(FragmentRx::AckAccepted)
        );
        // Valid peer ACK_OK immediately clears stale request reception.
        assert_eq!(engine.last_rx_receipt(), None);
        engine.tx_result(TxOutcome::Sent, 23); // response fragment 1
        assert_eq!(
            engine.receive_fragment(&[0x81, 0xc1, fragment::ACK_OK], ROUTE),
            Ok(FragmentRx::AckAccepted)
        );
        let stray_81 = engine.receive_fragment(&[0x81, 0x81, 0x55], ROUTE).unwrap();
        assert_eq!(stray_81, FragmentRx::Ignored);
        assert!(engine.pending().is_none());
    }

    #[test]
    fn aborted_fragmented_reply_clears_prior_reception() {
        let mut engine = ExplicitFragmentEngine::<16>::with_ack_timeout(100);
        assert_eq!(
            engine.receive_fragment(&[0x81, 0x00, 0x10, 4, 2, 3, 1, 2], ROUTE),
            Ok(FragmentRx::Progress)
        );
        engine.tx_result(TxOutcome::Sent, 1);
        assert!(
            engine
                .receive_fragment(&[0x81, 0x81, 3, 4], ROUTE)
                .unwrap()
                .completed()
                .is_some()
        );
        engine.finish_response(8, ROUTE);
        engine.tx_result(TxOutcome::Sent, 2); // ACK
        engine.tx_result(TxOutcome::Sent, 3); // response frag 0
        assert_eq!(engine.on_time_checked(103), FragmentTimerEvent::Retried);
        engine.tx_result(TxOutcome::Sent, 104); // retry frag 0
        assert_eq!(engine.on_time_checked(204), FragmentTimerEvent::Aborted);
        assert_eq!(engine.last_rx_receipt(), None);
        assert_eq!(
            engine.receive_fragment(&[0x81, 0x81, 9, 9], ROUTE),
            Ok(FragmentRx::Ignored)
        );
    }
}
