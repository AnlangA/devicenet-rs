//! Acknowledged explicit message fragmentation (DeviceNet Vol. 3 Ed. 1.16 §2-9.3).

use crate::protocol::{additional_status, can_id, fragment, service};
use crate::{CanFrame, CipError, FrameError, ReceiveBusy, TxOutcome};

const CHUNK: usize = fragment::EXPLICIT_FRAG_CHUNK;
const CHUNK_U16: u16 = 6;
// The interval is application-specific. This matches the CT31.4 GT-2000-D capture.
const ACK_TIMEOUT_MS: u64 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Route {
    id: u16,
    // The unfragmented return header contains both the XID and the peer's MAC ID.
    header: u8,
}

impl Route {
    fn new(id: u16, header: u8) -> Self {
        Self {
            id,
            header: header & fragment::EXPLICIT_HEADER_MASK,
        }
    }

    fn acknowledgment(self, count: u8, status: u8) -> Option<CanFrame> {
        CanFrame::new(
            self.id,
            &[
                self.header | fragment::EXPLICIT_FRAG_BIT,
                fragment::KIND_ACK_BITS | count,
                status,
            ],
        )
        .ok()
    }
}

#[derive(Clone, Copy, Debug)]
struct Reception {
    route: Route,
    control: u8,
    len: u16,
}

#[derive(Debug)]
struct Transmission {
    route: Route,
    len: u16,
    offset: u16,
    deadline: Option<u64>,
    retried: bool,
}

impl Transmission {
    fn count(&self) -> u8 {
        (self.offset / CHUNK_U16).to_le_bytes()[0] & fragment::COUNT_MASK
    }

    fn frame(&self, body: &[u8]) -> Result<CanFrame, FrameError> {
        let mut bytes = [0; can_id::MAX_DLC];
        let len = usize::from(self.len);
        if len <= fragment::EXPLICIT_UNFRAG_MAX {
            bytes[0] = self.route.header;
            bytes[1..=len].copy_from_slice(&body[..len]);
            return CanFrame::new(self.route.id, &bytes[..=len]);
        }
        let offset = usize::from(self.offset);
        let end = (offset + CHUNK).min(len);
        let kind = if offset == 0 {
            fragment::KIND_FIRST_BITS
        } else if end == len {
            fragment::KIND_LAST_BITS
        } else {
            fragment::KIND_MIDDLE_BITS
        };
        bytes[0] = self.route.header | fragment::EXPLICIT_FRAG_BIT;
        bytes[1] = kind | self.count();
        let chunk = &body[offset..end];
        bytes[2..2 + chunk.len()].copy_from_slice(chunk);
        CanFrame::new(self.route.id, &bytes[..2 + chunk.len()])
    }
}

/// Acknowledged explicit fragmentation state machine for one connected port.
///
/// The const generic `N` sets the compile-time capacity in bytes for both
/// reassembled requests and outgoing response bodies (including the CIP service
/// byte). `N` must lie in `7..=65535`.
#[derive(Debug)]
pub struct ExplicitFragmentEngine<const N: usize> {
    input: [u8; N],
    output: [u8; N],
    reception: Option<Reception>,
    transmission: Option<Transmission>,
    ack: Option<CanFrame>,
    outgoing: Option<CanFrame>,
    received_activity: bool,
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
    /// Fails to compile if `N < 7` or `N > u16::MAX`.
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
            received_activity: false,
            ack_timeout_ms,
        }
    }

    /// Clears all in-flight reception, transmission, and queued frames.
    pub fn reset(&mut self) {
        self.reception = None;
        self.transmission = None;
        self.ack = None;
        self.outgoing = None;
        self.received_activity = false;
    }

    /// Reports whether an outgoing response transfer is currently in progress.
    ///
    /// Remains `true` for multi-frame sends waiting for a peer ACK after CAN
    /// transmission completes.
    #[must_use]
    pub fn transmitting(&self) -> bool {
        self.transmission.is_some()
    }

    /// Reports whether a multi-frame request is mid-reassembly and awaiting more fragments.
    #[must_use]
    pub fn receiving(&self) -> bool {
        self.reception
            .is_some_and(|rx| rx.control >> fragment::KIND_SHIFT != fragment::KIND_LAST)
    }

    /// Returns the next CAN frame queued for transmission, prioritizing final ACKs.
    #[must_use]
    pub fn pending(&self) -> Option<&CanFrame> {
        // A completed request has two outputs. Its final ACK must be sent first.
        self.ack.as_ref().or(self.outgoing.as_ref())
    }

    /// Records the completion status of the frame returned by [`Self::pending`].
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
            } else {
                tx.deadline = Some(now.saturating_add(self.ack_timeout_ms));
            }
        }
    }

    /// Advances the fragment acknowledgment retry timer to `now` milliseconds.
    pub fn on_time(&mut self, now: u64) {
        let Some(tx) = self.transmission.as_mut() else {
            return;
        };
        if tx.deadline.is_none_or(|deadline| now < deadline) {
            return;
        }
        if tx.retried {
            self.transmission = None;
        } else {
            tx.deadline = None; // Start the next interval when the retry actually leaves CAN.
            tx.retried = true;
            self.outgoing = tx.frame(&self.output).ok();
        }
    }

    /// Returns the next ACK timeout deadline in milliseconds, if awaiting a peer ACK.
    #[must_use]
    pub fn next_deadline(&self) -> Option<u64> {
        self.transmission.as_ref().and_then(|tx| tx.deadline)
    }

    /// Takes and clears the latched connection-activity flag from the last fragment call.
    ///
    /// Returns `true` when the latest [`Self::receive_fragment`] accepted valid
    /// protocol traffic that should refresh the explicit connection watchdog.
    pub fn take_received_activity(&mut self) -> bool {
        core::mem::take(&mut self.received_activity)
    }

    /// Returns `(route_header, fragment_control)` for the latest accepted fragment.
    ///
    /// Enables per-port duplicate final fragment detection by upper layers.
    #[must_use]
    pub fn last_rx_receipt(&self) -> Option<(u8, u8)> {
        self.reception.map(|rx| (rx.route.header, rx.control))
    }

    /// Cancels any partial fragment state before dispatching an unfragmented request.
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

    /// Returns mutable access to the outgoing response body buffer.
    pub fn response_buffer(&mut self) -> &mut [u8] {
        &mut self.output
    }

    /// Returns the currently reassembled input slice and mutable response buffer.
    pub fn buffers(&mut self) -> (&[u8], &mut [u8]) {
        let len = self.reception.map_or(0, |rx| usize::from(rx.len));
        (&self.input[..len], &mut self.output)
    }

    /// Starts sending the first `len` bytes of [`Self::response_buffer`] on `reply_id`.
    ///
    /// If `len` is zero or exceeds the compile-time buffer capacity `N`, the
    /// engine substitutes a 3-byte `ReplyDataTooLarge` (`0x11`) error response
    /// instead of indexing out of bounds.
    ///
    /// # Errors
    ///
    /// Returns [`FrameError::IdentifierOutOfRange`] if `reply_id` exceeds the
    /// 11-bit standard CAN range, leaving the engine state untouched.
    pub fn finish_response(
        &mut self,
        len: usize,
        reply_id: u16,
        reply_header: u8,
    ) -> Result<(), FrameError> {
        if reply_id > can_id::MAX_CAN_ID {
            return Err(FrameError::IdentifierOutOfRange);
        }
        let len = match u16::try_from(len) {
            Ok(n) if n > 0 && usize::from(n) <= N => n,
            _ => {
                // Even a misreported application length must not index outside the send buffer.
                // The adapter requires N >= 7 when constructing this engine.
                self.output[..3].copy_from_slice(&[
                    service::ERROR_RESPONSE,
                    CipError::ReplyDataTooLarge.code(),
                    additional_status::NONE,
                ]);
                3
            }
        };
        let tx = Transmission {
            route: Route::new(reply_id, reply_header),
            len,
            offset: 0,
            deadline: None,
            retried: false,
        };
        let frame = tx.frame(&self.output)?;
        self.outgoing = Some(frame);
        self.transmission = Some(tx);
        Ok(())
    }

    /// Processes one fragmented explicit frame or fragment ACK.
    ///
    /// Returns `Ok(Some(body))` once a final fragment completes reassembly.
    ///
    /// # Errors
    ///
    /// Returns [`ReceiveBusy`] when an uncompleted ACK or outgoing fragment is
    /// still pending on CAN and the caller must retry this frame later.
    pub fn receive_fragment(
        &mut self,
        bytes: &[u8],
        reply_id: u16,
        reply_header: u8,
    ) -> Result<Option<&[u8]>, ReceiveBusy> {
        self.received_activity = false;
        let &[header, control, ref data @ ..] = bytes else {
            return Ok(None);
        };
        if header & fragment::EXPLICIT_FRAG_BIT == 0
            || (header ^ reply_header) & fragment::EXPLICIT_XID_BIT != 0
            || data.len() > CHUNK
        {
            return Ok(None);
        }
        let route = Route::new(reply_id, reply_header);
        let kind = control >> fragment::KIND_SHIFT;
        let count = control & fragment::COUNT_MASK;
        if kind == fragment::KIND_ACK {
            if let [status] = *data {
                self.received_activity = self.receive_ack(route, count, status)?;
            }
            return Ok(None);
        }
        if self.pending().is_some() {
            return Err(ReceiveBusy);
        }
        let offset = if kind == fragment::KIND_FIRST {
            // Table 2-9.6 requires count zero for the first explicit fragment.
            self.reception = None;
            if count != 0 {
                return Ok(None);
            }
            self.transmission = None;
            0
        } else {
            let Some(rx) = self.reception else {
                return Ok(None);
            };
            if rx.route != route {
                return Ok(None);
            }
            if rx.control == control {
                // Includes retransmission of a completed final fragment, without redelivery.
                self.ack = route.acknowledgment(count, fragment::ACK_OK);
                self.received_activity = true;
                return Ok(None);
            }
            if rx.control >> fragment::KIND_SHIFT == fragment::KIND_LAST
                || count != (rx.control.wrapping_add(1) & fragment::COUNT_MASK)
            {
                self.reception = None;
                return Ok(None);
            }
            usize::from(rx.len)
        };

        let Some((end, end_u16, dest)) = offset.checked_add(data.len()).and_then(|end| {
            let end_u16 = u16::try_from(end).ok()?;
            let dest = self.input.get_mut(offset..end)?;
            Some((end, end_u16, dest))
        }) else {
            self.ack = route.acknowledgment(count, fragment::ACK_TOO_MUCH_DATA);
            self.reception = None;
            return Ok(None);
        };
        dest.copy_from_slice(data);
        self.reception = Some(Reception {
            route,
            control,
            len: end_u16,
        });
        self.ack = route.acknowledgment(count, fragment::ACK_OK);
        self.received_activity = true;
        Ok((kind == fragment::KIND_LAST).then_some(&self.input[..end]))
    }

    fn receive_ack(&mut self, route: Route, count: u8, status: u8) -> Result<bool, ReceiveBusy> {
        let Some(tx) = self.transmission.as_mut() else {
            return Ok(false);
        };
        if tx.route != route
            || usize::from(tx.len) <= fragment::EXPLICIT_UNFRAG_MAX
            || tx.count() != count
        {
            return Ok(false);
        }
        if self.outgoing.is_some() {
            // A driver may have already submitted this fragment; keep its completion valid.
            return Err(ReceiveBusy);
        }
        if tx.deadline.is_none() {
            return Ok(false);
        }
        let end = tx.offset.saturating_add(CHUNK_U16);
        if status != fragment::ACK_OK || end >= tx.len {
            self.transmission = None;
        } else {
            tx.offset = end;
            tx.retried = false;
            tx.deadline = None;
            self.outgoing = tx.frame(&self.output).ok();
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: u16 = 0x413;
    const HEADER: u8 = 1;

    #[test]
    fn retries_once_after_wire_completion_and_ignores_stale_acks() {
        // Vol. 3 Ed. 1.16 table 2-9.5; CT31.4 GT-2000-D records 55–63.
        let mut engine = ExplicitFragmentEngine::<23>::new();
        engine.response_buffer()[..10].copy_from_slice(&[0x8e, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        engine.finish_response(10, PORT, HEADER).unwrap();
        let first = CanFrame::new(PORT, &[0x81, 0, 0x8e, 1, 2, 3, 4, 5]).unwrap();
        assert_eq!(engine.pending(), Some(&first));
        engine.tx_result(TxOutcome::Retry, 1);
        engine.on_time(7_000);
        assert_eq!(engine.next_deadline(), None);
        engine.tx_result(TxOutcome::Sent, 7_000);
        for (bytes, header) in [([0x81, 0xc3, 0], 1), ([0xc1, 0xc0, 0], 0x41)] {
            engine.receive_fragment(&bytes, PORT, header).unwrap();
            assert!(engine.pending().is_none());
        }
        assert_eq!(engine.next_deadline(), Some(8_000));
        engine.on_time(8_000);
        assert_eq!(engine.pending(), Some(&first));
        engine.tx_result(TxOutcome::Sent, 8_020);
        engine
            .receive_fragment(&[0x81, 0xc0, 0], PORT, HEADER)
            .unwrap();
        let last = CanFrame::new(PORT, &[0x81, 0x81, 6, 7, 8, 9]).unwrap();
        assert_eq!(engine.pending(), Some(&last));
        engine.tx_result(TxOutcome::Sent, 8_030);
        engine.on_time(9_030);
        assert_eq!(engine.pending(), Some(&last));
        engine.tx_result(TxOutcome::Sent, 9_031);
        engine.on_time(10_031);
        engine
            .receive_fragment(&[0x81, 0xc1, 0], PORT, HEADER)
            .unwrap();
        assert!(engine.pending().is_none());
        assert!(engine.next_deadline().is_none());
    }

    #[test]
    fn duplicate_final_only_reacks_and_queued_reply_survives_backpressure() {
        // Vol. 3 Ed. 1.16 table 2-9.6 and fig. 2-9.12; GT-2000-D records 230–237.
        let mut engine = ExplicitFragmentEngine::<16>::new();
        let first = [0x81, 0, 0x10, 4, 2, 3, 11, 22];
        let last = [0x81, 0x81, 33, 44];
        engine.receive_fragment(&first, PORT, HEADER).unwrap();
        assert_eq!(
            engine.receive_fragment(&last, PORT, HEADER),
            Err(ReceiveBusy)
        );
        engine.tx_result(TxOutcome::Sent, 100);
        let completed = engine
            .receive_fragment(&last, PORT, HEADER)
            .unwrap()
            .unwrap();
        assert_eq!(completed, &[0x10, 4, 2, 3, 11, 22, 33, 44]);
        let (input, output) = engine.buffers();
        output[0] = input[0] | 0x80;
        engine.finish_response(1, PORT, HEADER).unwrap();
        assert_eq!(engine.pending().unwrap().data(), &[0x81, 0xc1, 0]);
        engine.tx_result(TxOutcome::Sent, 101);
        assert_eq!(
            engine.receive_fragment(&last, PORT, HEADER),
            Err(ReceiveBusy)
        );
        assert_eq!(engine.pending().unwrap().data(), &[1, 0x90]);
        engine.tx_result(TxOutcome::Sent, 102);
        assert!(
            engine
                .receive_fragment(&last, PORT, HEADER)
                .unwrap()
                .is_none()
        );
        assert_eq!(engine.pending().unwrap().data(), &[0x81, 0xc1, 0]);
        engine.tx_result(TxOutcome::Sent, 103);
        assert!(engine.pending().is_none());
    }

    #[test]
    fn wrong_count_overflow_and_sequence_wrap_obey_the_actual_body_capacity() {
        // Vol. 3 Ed. 1.16 §§2-9.1, 2-9.3; CT31.4 GT-2000-D records 210–219, 244–286.
        let mut engine = ExplicitFragmentEngine::<400>::new();
        for ordinal in 0u16..=66 {
            let count = (ordinal % 64) as u8;
            let kind = if ordinal == 0 { 0 } else { 0x40 };
            let mut bytes = [42; 8];
            bytes[..2].copy_from_slice(&[0x81, kind | count]);
            assert!(
                engine
                    .receive_fragment(&bytes, PORT, HEADER)
                    .unwrap()
                    .is_none()
            );
            let status = u8::from(ordinal == 66);
            assert_eq!(
                engine.pending().unwrap().data(),
                &[0x81, 0xc0 | count, status]
            );
            engine.tx_result(TxOutcome::Sent, 0);
        }
        for control in [0, 0x41, 0x81, 0x82] {
            let bytes = [0x81, control, 1];
            assert!(
                engine
                    .receive_fragment(&bytes, PORT, HEADER)
                    .unwrap()
                    .is_none()
            );
            if control <= 0x41 {
                assert!(engine.pending().is_some());
            } else {
                assert!(engine.pending().is_none());
            }
            engine.tx_result(TxOutcome::Sent, 0);
        }
    }

    #[test]
    fn watchdog_activity_tracks_accepted_frames_and_unfragmented_requests_cancel_partial_data() {
        // Vol. 3 Ed. 1.16 tables 2-9.5 and 2-9.6; CT31.4 GT-2000-D records 200–209.
        let mut engine = ExplicitFragmentEngine::<8>::new();
        engine
            .receive_fragment(&[0x81, 0, 0x10], PORT, HEADER)
            .unwrap();
        assert!(engine.take_received_activity());
        assert!(!engine.take_received_activity());
        assert_eq!(engine.accept_unfragmented(), Err(ReceiveBusy));
        engine.tx_result(TxOutcome::Sent, 100);
        engine
            .receive_fragment(&[0xc1, 0x81, 42], PORT, 0x41)
            .unwrap();
        assert!(!engine.take_received_activity());
        assert!(engine.pending().is_none());
        engine.accept_unfragmented().unwrap();
        assert!(engine.buffers().0.is_empty());
        assert!(
            engine
                .receive_fragment(&[0x81, 0x81, 42], PORT, HEADER)
                .unwrap()
                .is_none()
        );
        assert!(engine.pending().is_none());
        engine.finish_response(8, PORT, HEADER).unwrap();
        engine.tx_result(TxOutcome::Sent, 101);
        engine
            .receive_fragment(&[0x81, 0xc0, 0x0f], PORT, HEADER)
            .unwrap();
        assert!(engine.take_received_activity());
        assert!(engine.next_deadline().is_none());
        assert!(engine.pending().is_none());
    }

    #[test]
    fn custom_ack_timeout_and_last_rx_receipt() {
        let mut engine = ExplicitFragmentEngine::<16>::with_ack_timeout(250);
        assert_eq!(engine.last_rx_receipt(), None);

        let first = [0xc1, 0x00, 0x0e, 4, 2, 3, 11, 22];
        let last = [0xc1, 0x81, 33];
        assert!(
            engine
                .receive_fragment(&first, PORT, 0x40 | HEADER)
                .unwrap()
                .is_none()
        );
        assert_eq!(engine.last_rx_receipt(), Some((0x40 | HEADER, 0x00)));
        engine.tx_result(TxOutcome::Sent, 10);

        let completed = engine
            .receive_fragment(&last, PORT, 0x40 | HEADER)
            .unwrap()
            .unwrap();
        assert_eq!(completed.len(), 7);
        assert_eq!(engine.last_rx_receipt(), Some((0x40 | HEADER, 0x81)));
        engine.tx_result(TxOutcome::Sent, 11);

        engine.response_buffer()[..8].copy_from_slice(&[0x8e, 1, 2, 3, 4, 5, 6, 7]);
        engine.finish_response(8, PORT, 0x40 | HEADER).unwrap();
        engine.tx_result(TxOutcome::Sent, 100);
        assert_eq!(engine.next_deadline(), Some(350));

        engine.accept_unfragmented().unwrap();
        assert_eq!(engine.last_rx_receipt(), None);
    }

    #[test]
    fn finish_response_with_invalid_can_id_does_not_wedge_engine() {
        let mut engine = ExplicitFragmentEngine::<16>::new();
        engine.response_buffer()[..2].copy_from_slice(&[0x8e, 0x42]);
        assert_eq!(
            engine.finish_response(2, 0x800, HEADER),
            Err(FrameError::IdentifierOutOfRange)
        );
        assert!(engine.pending().is_none());
        assert!(!engine.transmitting());
        assert_eq!(engine.next_deadline(), None);

        // Subsequent valid response still works cleanly.
        engine.finish_response(2, PORT, HEADER).unwrap();
        assert!(engine.transmitting());
        assert_eq!(engine.pending().unwrap().data(), &[HEADER, 0x8e, 0x42]);
    }
}
