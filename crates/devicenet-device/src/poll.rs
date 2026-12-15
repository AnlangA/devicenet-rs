//! One half-duplex Poll exchange (Volume 3 Ed. 1.16 §§2-9.2, 3-11).

use devicenet_core::protocol::{attr, can_id, class_id, fragment};
use devicenet_core::{
    CanFrame, CanId, IoFragmentRx, IoFragmenter, IoMapping, IoReassembly, ObjectDictionary, Request,
};

/// Whether an I/O command carried active run data or an idle zero-length trigger.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum IoRunState {
    Idle,
    Run,
}

/// Outcome of processing one Poll or Multicast Poll command frame.
pub(crate) enum PollRxOutcome {
    /// Complete command processed; carries the outgoing response frame.
    Replied(CanFrame),
    /// Valid non-final I/O fragment accepted; awaiting subsequent fragments.
    FragmentProgress,
    /// Malformed unfragmented command or command received while still producing.
    Malformed,
    /// Malformed, out-of-sequence, or overflowing I/O fragment discarded by [`IoReassembly`].
    FragmentError,
}

pub(crate) struct PollIo<const IO_CAP: usize> {
    image: [u8; IO_CAP],
    sequence: Sequence,
    event: Option<IoRunState>,
}

enum Sequence {
    Receiving(IoReassembly),
    Producing { cursor: IoFragmenter, len: u8 },
}

impl Default for Sequence {
    fn default() -> Self {
        Self::Receiving(IoReassembly::default())
    }
}

impl<const IO_CAP: usize> PollIo<IO_CAP> {
    pub(crate) const fn new() -> Self {
        const {
            crate::assert_io_cap::<IO_CAP>();
        }
        Self {
            image: [0; IO_CAP],
            sequence: Sequence::Receiving(IoReassembly::new()),
            event: None,
        }
    }

    pub(crate) const fn event(&self) -> Option<IoRunState> {
        self.event
    }

    pub(crate) fn reset(&mut self) {
        self.sequence = Sequence::default();
        self.event = None;
    }

    /// The node calls this only with room to queue a reply, so callbacks are
    /// never repeated on RX backpressure or on local TX retries.
    pub(crate) fn receive<D: ObjectDictionary>(
        &mut self,
        frame: &CanFrame,
        mapping: IoMapping,
        application: &mut D,
        response_id: CanId,
    ) -> PollRxOutcome {
        self.event = None;
        let limit = mapping.consumed.map_or(0, |ep| usize::from(ep.size()));
        let data = if limit > can_id::MAX_DLC {
            let Sequence::Receiving(rx) = &mut self.sequence else {
                return PollRxOutcome::Malformed;
            };
            let Some(buf) = self.image.get_mut(..limit) else {
                return PollRxOutcome::Malformed;
            };
            match rx.receive_checked(frame, buf) {
                IoFragmentRx::Complete(assembled) => assembled,
                IoFragmentRx::Progress => return PollRxOutcome::FragmentProgress,
                _ => return PollRxOutcome::FragmentError,
            }
        } else if frame.data().len() <= limit {
            frame.data()
        } else {
            self.sequence = Sequence::default();
            return PollRxOutcome::Malformed;
        };
        // Zero-length data is an idle command (Vol. 3 §3-11.2), even when
        // consumed is None. The endpoint holds the previous output; a nonempty
        // command must match the application's static layout.
        let valid = match (data.is_empty(), mapping.consumed) {
            (true, _) => true,
            (false, Some(consumed)) if data.len() == limit => {
                application.dispatch(
                    Request::set_attribute(
                        class_id::ASSEMBLY,
                        consumed.instance(),
                        attr::assembly::DATA,
                        data,
                    ),
                    &mut [],
                ) == Ok(0)
            }
            _ => false,
        };

        let produced_len = mapping.produced.map_or(0, |ep| usize::from(ep.size()));
        if !valid {
            // Vol. 3 §3-11.2 ("no valid Poll data for the controller"): valid-framing
            // Poll commands whose application write fails or carry wrong payload length
            // keep event = None, skip GET, reset fragmentation state, and emit an empty
            // Poll Response (0-byte or single-fragment [0x3F]) so the EPR watchdog refreshes.
            self.sequence = Sequence::default();
            let reply = if produced_len > can_id::MAX_DLC {
                CanFrame::new(response_id, &[fragment::IO_SINGLE_HEADER]).ok()
            } else {
                CanFrame::new(response_id, &[]).ok()
            };
            return match reply {
                Some(frame) => PollRxOutcome::Replied(frame),
                None => PollRxOutcome::Malformed,
            };
        }

        if data.is_empty() {
            self.event = Some(IoRunState::Idle);
        } else {
            self.event = Some(IoRunState::Run);
            application.io_data_received();
        }
        let Some(input) = self.image.get_mut(..produced_len) else {
            self.sequence = Sequence::default();
            return PollRxOutcome::Malformed;
        };
        if let Some(produced) = mapping.produced
            && application.dispatch(
                Request::get_attribute(
                    class_id::ASSEMBLY,
                    produced.instance(),
                    attr::assembly::DATA,
                ),
                input,
            ) != Ok(input.len())
        {
            self.sequence = Sequence::default();
            return PollRxOutcome::Malformed;
        }
        let Ok(len_u8) = u8::try_from(produced_len) else {
            self.sequence = Sequence::default();
            return PollRxOutcome::Malformed;
        };
        let reply = if produced_len > can_id::MAX_DLC {
            self.sequence = Sequence::Producing {
                cursor: IoFragmenter::new(),
                len: len_u8,
            };
            self.next_response(response_id)
        } else {
            let Some(payload) = self.image.get(..usize::from(len_u8)) else {
                self.sequence = Sequence::default();
                return PollRxOutcome::Malformed;
            };
            CanFrame::new(response_id, payload).ok()
        };
        match reply {
            Some(frame) => PollRxOutcome::Replied(frame),
            None => PollRxOutcome::Malformed,
        }
    }

    pub(crate) fn next_response(&mut self, response_id: CanId) -> Option<CanFrame> {
        let Sequence::Producing { cursor, len } = &mut self.sequence else {
            return None;
        };
        let payload = self.image.get(..usize::from(*len))?;
        let frame = cursor.next_frame(response_id, payload).ok().flatten();
        if frame.is_none() {
            self.sequence = Sequence::default();
        }
        frame
    }
}
