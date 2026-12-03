//! Acknowledged explicit message fragmentation (DeviceNet Vol. 3 Ed. 1.16 §2-9.3).

use crate::protocol::{additional_status, can_id, fragment, service};
use crate::{CanFrame, CipError, ReceiveBusy};

const CHUNK: usize = fragment::EXPLICIT_FRAG_CHUNK;
// The interval is application-specific. This matches the CT31.4 GT-2000-D capture.
const ACK_TIMEOUT_MS: u64 = 1_000;

#[derive(Clone, Copy, PartialEq, Eq)]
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

#[derive(Clone, Copy)]
struct Reception {
    route: Route,
    control: u8,
    len: u16,
}

struct Transmission {
    route: Route,
    len: u16,
    offset: u16,
    deadline: Option<u64>,
    retried: bool,
}

impl Transmission {
    fn count(&self) -> u8 {
        ((usize::from(self.offset) / CHUNK) & usize::from(fragment::COUNT_MASK)) as u8
    }

    fn frame(&self, body: &[u8]) -> Option<CanFrame> {
        let mut bytes = [0; can_id::MAX_DLC];
        let len = usize::from(self.len);
        if len <= fragment::EXPLICIT_UNFRAG_MAX {
            bytes[0] = self.route.header;
            bytes[1..1 + len].copy_from_slice(&body[..len]);
            return CanFrame::new(self.route.id, &bytes[..1 + len]).ok();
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
        CanFrame::new(self.route.id, &bytes[..2 + chunk.len()]).ok()
    }
}

/// One connected explicit port with compile-time sized message bodies, including the service byte.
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
    pub const fn new() -> Self {
        Self::with_ack_timeout(ACK_TIMEOUT_MS)
    }

    pub const fn with_ack_timeout(ack_timeout_ms: u64) -> Self {
        const {
            assert!(N >= fragment::EXPLICIT_UNFRAG_MAX && N <= u16::MAX as usize);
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

    pub fn reset(&mut self) {
        self.reception = None;
        self.transmission = None;
        self.ack = None;
        self.outgoing = None;
        self.received_activity = false;
    }

    /// Includes multi-frame sends waiting for an ACK after their CAN TX completed.
    pub fn transmitting(&self) -> bool {
        self.transmission.is_some()
    }

    /// A first or middle fragment has been accepted and more request data is expected.
    pub fn receiving(&self) -> bool {
        self.reception
            .is_some_and(|rx| rx.control >> fragment::KIND_SHIFT != fragment::KIND_LAST)
    }

    pub fn pending(&self) -> Option<&CanFrame> {
        // A completed request has two outputs. Its final ACK must be sent first.
        self.ack.as_ref().or(self.outgoing.as_ref())
    }

    pub fn tx_result(&mut self, sent: bool, now: u64) {
        if !sent {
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

    pub fn on_time(&mut self, now: u64) {
        let Some(tx) = self.transmission.as_mut() else {
            return;
        };
        if !tx.deadline.is_some_and(|deadline| now >= deadline) {
            return;
        }
        if tx.retried {
            self.transmission = None;
        } else {
            tx.deadline = None; // Start the next interval when the retry actually leaves CAN.
            tx.retried = true;
            self.outgoing = tx.frame(&self.output);
        }
    }

    pub fn next_deadline(&self) -> Option<u64> {
        self.transmission.as_ref().and_then(|tx| tx.deadline)
    }

    pub fn take_received_activity(&mut self) -> bool {
        core::mem::take(&mut self.received_activity)
    }

    /// Returns `(route_header, fragment_control)` for the latest accepted fragment
    /// on this port, enabling per-port duplicate final fragment tracking.
    pub fn last_rx_receipt(&self) -> Option<(u8, u8)> {
        self.reception.map(|rx| (rx.route.header, rx.control))
    }

    pub fn accept_unfragmented(&mut self) -> Result<(), ReceiveBusy> {
        if self.pending().is_some() {
            return Err(ReceiveBusy);
        }
        self.reset();
        Ok(())
    }

    pub fn response_buffer(&mut self) -> &mut [u8] {
        &mut self.output
    }

    pub fn buffers(&mut self) -> (&[u8], &mut [u8]) {
        let len = self.reception.map_or(0, |rx| usize::from(rx.len));
        (&self.input[..len], &mut self.output)
    }

    pub fn finish_response(&mut self, len: usize, reply_id: u16, reply_header: u8) {
        let len = if len == 0 || len > N || len > usize::from(u16::MAX) {
            // Even a misreported application length must not index outside the send buffer.
            // The adapter requires N >= 7 when constructing this engine.
            self.output[..3].copy_from_slice(&[
                service::ERROR_RESPONSE,
                CipError::ReplyDataTooLarge.code(),
                additional_status::NONE,
            ]);
            3
        } else {
            len as u16
        };
        let tx = Transmission {
            route: Route::new(reply_id, reply_header),
            len,
            offset: 0,
            deadline: None,
            retried: false,
        };
        self.outgoing = tx.frame(&self.output);
        self.transmission = Some(tx);
    }

    pub fn receive_fragment(
        &mut self,
        bytes: &[u8],
        reply_id: u16,
        reply_header: u8,
        _now: u64,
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

        let end = offset + data.len();
        let Some(dest) = self
            .input
            .get_mut(offset..end)
            .filter(|_| end <= usize::from(u16::MAX))
        else {
            self.ack = route.acknowledgment(count, fragment::ACK_TOO_MUCH_DATA);
            self.reception = None;
            return Ok(None);
        };
        dest.copy_from_slice(data);
        self.reception = Some(Reception {
            route,
            control,
            len: end as u16,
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
        let end = usize::from(tx.offset) + CHUNK;
        if status != fragment::ACK_OK || end >= usize::from(tx.len) {
            self.transmission = None;
        } else {
            tx.offset = end as u16;
            tx.retried = false;
            tx.deadline = None;
            self.outgoing = tx.frame(&self.output);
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
        engine.finish_response(10, PORT, HEADER);
        let first = CanFrame::new(PORT, &[0x81, 0, 0x8e, 1, 2, 3, 4, 5]).unwrap();
        assert_eq!(engine.pending(), Some(&first));
        engine.tx_result(false, 1);
        engine.on_time(7_000);
        assert_eq!(engine.next_deadline(), None);
        engine.tx_result(true, 7_000);
        for (bytes, header) in [([0x81, 0xc3, 0], 1), ([0xc1, 0xc0, 0], 0x41)] {
            engine
                .receive_fragment(&bytes, PORT, header, 7_900)
                .unwrap();
            assert!(engine.pending().is_none());
        }
        assert_eq!(engine.next_deadline(), Some(8_000));
        engine.on_time(8_000);
        assert_eq!(engine.pending(), Some(&first));
        engine.tx_result(true, 8_020);
        engine
            .receive_fragment(&[0x81, 0xc0, 0], PORT, HEADER, 8_021)
            .unwrap();
        let last = CanFrame::new(PORT, &[0x81, 0x81, 6, 7, 8, 9]).unwrap();
        assert_eq!(engine.pending(), Some(&last));
        engine.tx_result(true, 8_030);
        engine.on_time(9_030);
        assert_eq!(engine.pending(), Some(&last));
        engine.tx_result(true, 9_031);
        engine.on_time(10_031);
        engine
            .receive_fragment(&[0x81, 0xc1, 0], PORT, HEADER, 10_032)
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
        engine.receive_fragment(&first, PORT, HEADER, 0).unwrap();
        assert_eq!(
            engine.receive_fragment(&last, PORT, HEADER, 0),
            Err(ReceiveBusy)
        );
        engine.tx_result(true, 100);
        let completed = engine
            .receive_fragment(&last, PORT, HEADER, 100)
            .unwrap()
            .unwrap();
        assert_eq!(completed, &[0x10, 4, 2, 3, 11, 22, 33, 44]);
        let (input, output) = engine.buffers();
        output[0] = input[0] | 0x80;
        engine.finish_response(1, PORT, HEADER);
        assert_eq!(engine.pending().unwrap().data(), &[0x81, 0xc1, 0]);
        engine.tx_result(true, 101);
        assert_eq!(
            engine.receive_fragment(&last, PORT, HEADER, 101),
            Err(ReceiveBusy)
        );
        assert_eq!(engine.pending().unwrap().data(), &[1, 0x90]);
        engine.tx_result(true, 102);
        assert!(
            engine
                .receive_fragment(&last, PORT, HEADER, 102)
                .unwrap()
                .is_none()
        );
        assert_eq!(engine.pending().unwrap().data(), &[0x81, 0xc1, 0]);
        engine.tx_result(true, 103);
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
                    .receive_fragment(&bytes, PORT, HEADER, 0)
                    .unwrap()
                    .is_none()
            );
            let status = if ordinal == 66 { 1 } else { 0 };
            assert_eq!(
                engine.pending().unwrap().data(),
                &[0x81, 0xc0 | count, status]
            );
            engine.tx_result(true, 0);
        }
        for control in [0, 0x41, 0x81, 0x82] {
            let bytes = [0x81, control, 1];
            assert!(
                engine
                    .receive_fragment(&bytes, PORT, HEADER, 0)
                    .unwrap()
                    .is_none()
            );
            if control <= 0x41 {
                assert!(engine.pending().is_some());
            } else {
                assert!(engine.pending().is_none());
            }
            engine.tx_result(true, 0);
        }
    }

    #[test]
    fn watchdog_activity_tracks_accepted_frames_and_unfragmented_requests_cancel_partial_data() {
        // Vol. 3 Ed. 1.16 tables 2-9.5 and 2-9.6; CT31.4 GT-2000-D records 200–209.
        let mut engine = ExplicitFragmentEngine::<8>::new();
        engine
            .receive_fragment(&[0x81, 0, 0x10], PORT, HEADER, 0)
            .unwrap();
        assert!(engine.take_received_activity());
        assert!(!engine.take_received_activity());
        assert_eq!(engine.accept_unfragmented(), Err(ReceiveBusy));
        engine.tx_result(true, 100);
        engine
            .receive_fragment(&[0xc1, 0x81, 42], PORT, 0x41, 100)
            .unwrap();
        assert!(!engine.take_received_activity());
        assert!(engine.pending().is_none());
        engine.accept_unfragmented().unwrap();
        assert!(engine.buffers().0.is_empty());
        assert!(
            engine
                .receive_fragment(&[0x81, 0x81, 42], PORT, HEADER, 101)
                .unwrap()
                .is_none()
        );
        assert!(engine.pending().is_none());
        engine.finish_response(8, PORT, HEADER);
        engine.tx_result(true, 101);
        engine
            .receive_fragment(&[0x81, 0xc0, 0x0f], PORT, HEADER, 102)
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
                .receive_fragment(&first, PORT, 0x40 | HEADER, 0)
                .unwrap()
                .is_none()
        );
        assert_eq!(engine.last_rx_receipt(), Some((0x40 | HEADER, 0x00)));
        engine.tx_result(true, 10);

        let completed = engine
            .receive_fragment(&last, PORT, 0x40 | HEADER, 10)
            .unwrap()
            .unwrap();
        assert_eq!(completed.len(), 7);
        assert_eq!(engine.last_rx_receipt(), Some((0x40 | HEADER, 0x81)));
        engine.tx_result(true, 11);

        engine.response_buffer()[..8].copy_from_slice(&[0x8e, 1, 2, 3, 4, 5, 6, 7]);
        engine.finish_response(8, PORT, 0x40 | HEADER);
        engine.tx_result(true, 100);
        assert_eq!(engine.next_deadline(), Some(350));

        engine.accept_unfragmented().unwrap();
        assert_eq!(engine.last_rx_receipt(), None);
    }
}
