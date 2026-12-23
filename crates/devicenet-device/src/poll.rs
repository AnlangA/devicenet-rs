//! One half-duplex Poll exchange (Volume 3 Ed. 1.16 §§2-9.2, 3-11).

use crate::predefined::ServerClass;
use devicenet_core::protocol::{attr, can_id, class_id};
use devicenet_core::{
    CanFrame, CanId, IoFragmentRx, IoFragmenter, IoMapping, IoReassembly, ObjectDictionary, Request,
};

// One standard profile image fits here even for a 255-byte FFI port.
const SMALL_IMAGE: usize = 32;

/// Whether an I/O command carried active run data or an idle zero-length trigger.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum IoRunState {
    Idle,
    Run,
}

/// Outcome of processing one Poll or Multicast Poll command frame.
#[derive(Clone, Copy)]
pub(crate) enum PollRxOutcome {
    /// Any complete, in-bounds command refreshes the watchdog, including
    /// a consume-only delivery or an application-level failure.
    Consumed {
        response: Option<CanFrame>,
        event: Option<IoRunState>,
    },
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
        }
    }

    pub(crate) fn reset(&mut self) {
        self.sequence = Sequence::default();
    }

    /// The node calls this only with room to queue a reply, so callbacks are
    /// never repeated on RX backpressure or on local TX retries.
    pub(crate) fn receive<D: ObjectDictionary>(
        &mut self,
        frame: &CanFrame,
        mapping: IoMapping,
        application: &mut D,
        response_id: CanId,
        class: ServerClass,
    ) -> PollRxOutcome {
        let limit = mapping.consumed.map_or(0, |ep| usize::from(ep.size()));
        let (data, spare) = if limit > can_id::MAX_DLC {
            let Sequence::Receiving(rx) = &mut self.sequence else {
                return PollRxOutcome::Malformed;
            };
            // Assemble at the end so Class 2 can freeze its response in the
            // unused prefix before the application sees the command.
            let Some(start) = IO_CAP.checked_sub(limit) else {
                return PollRxOutcome::Malformed;
            };
            let (prefix, buf) = self.image.split_at_mut(start);
            match rx.receive_checked(frame, buf) {
                IoFragmentRx::Complete(assembled) => (assembled, prefix),
                IoFragmentRx::Progress => return PollRxOutcome::FragmentProgress,
                _ => return PollRxOutcome::FragmentError,
            }
        } else if frame.data().len() <= limit {
            (frame.data(), self.image.as_mut_slice())
        } else {
            self.sequence = Sequence::default();
            return PollRxOutcome::Malformed;
        };
        // The response snapshot shares storage with the completed command.
        // Class 2 must freeze the response before delivering the command to
        // the application. Class 3 lets the application validate it first
        // (Vol. 1 §§3-4.5.3.2/3, Vol. 3 §3-2.1).
        let (event, len) = match class {
            ServerClass::ConsumeOnly => {
                return PollRxOutcome::Consumed {
                    response: None,
                    event: apply_command(application, mapping, data),
                };
            }
            ServerClass::Immediate => {
                let size = mapping.produced.map_or(0, |ep| usize::from(ep.size()));
                if size <= spare.len() {
                    let len = sample_input(application, mapping, spare);
                    (apply_command(application, mapping, data), len)
                } else if data.len() != limit {
                    // Neither an idle nor a short command writes any output.
                    let event = apply_command(application, mapping, data);
                    (event, sample_input(application, mapping, &mut self.image))
                } else if IO_CAP > SMALL_IMAGE && size.min(limit) <= SMALL_IMAGE {
                    self.immediate_asymmetric(application, mapping, limit)
                } else {
                    self.immediate_overlapping(application, mapping, limit)
                }
            }
            ServerClass::Application => {
                let event = apply_command(application, mapping, data);
                let len = if event.is_some() {
                    sample_input(application, mapping, &mut self.image)
                } else {
                    0
                };
                (event, len)
            }
        };
        // Vol. 3 §§3-11.2/3-12.2: unavailable application data yields a
        // no-data response, with a header if the connection is fragmented.
        let response = self.start_response(response_id, mapping, len);
        PollRxOutcome::Consumed { response, event }
    }

    // Save one short image when two assemblies overlap in a large buffer.
    // Keep scratch off the normal Class 3 stack.
    #[inline(never)]
    fn immediate_asymmetric(
        &mut self,
        application: &mut impl ObjectDictionary,
        mapping: IoMapping,
        received: usize,
    ) -> (Option<IoRunState>, u8) {
        let mut scratch = [0; SMALL_IMAGE];
        let (_, command) = self.image.split_at_mut(IO_CAP - received);
        if let Some(saved) = scratch.get_mut(..received) {
            saved.copy_from_slice(command);
            let len = sample_input(application, mapping, &mut self.image);
            (apply_command(application, mapping, saved), len)
        } else {
            let len = sample_input(application, mapping, &mut scratch);
            let event = apply_command(application, mapping, command);
            let n = usize::from(len);
            if let (Some(src), Some(dst)) = (scratch.get(..n), self.image.get_mut(..n)) {
                dst.copy_from_slice(src);
            }
            (event, len)
        }
    }

    // The images overlap and neither fits the small scratch buffer, or the
    // whole port already fits it. Save the command once and sample in place.
    #[inline(never)]
    fn immediate_overlapping(
        &mut self,
        application: &mut impl ObjectDictionary,
        mapping: IoMapping,
        received: usize,
    ) -> (Option<IoRunState>, u8) {
        let command = self.image;
        let len = sample_input(application, mapping, &mut self.image);
        let event = command
            .get(IO_CAP - received..)
            .and_then(|data| apply_command(application, mapping, data));
        (event, len)
    }

    fn start_response(&mut self, id: CanId, mapping: IoMapping, len: u8) -> Option<CanFrame> {
        if mapping
            .produced
            .is_some_and(|ep| usize::from(ep.size()) > can_id::MAX_DLC)
        {
            self.sequence = Sequence::Producing {
                cursor: IoFragmenter::new(),
                len,
            };
            self.next_response(id)
        } else {
            CanFrame::new(id, self.image.get(..usize::from(len))?).ok()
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

fn apply_command(
    application: &mut impl ObjectDictionary,
    mapping: IoMapping,
    data: &[u8],
) -> Option<IoRunState> {
    if data.is_empty() {
        return Some(IoRunState::Idle);
    }
    let consumed = mapping.consumed?;
    if data.len() != usize::from(consumed.size()) {
        return None;
    }
    let request = Request::set_attribute(
        class_id::ASSEMBLY,
        consumed.instance(),
        attr::assembly::DATA,
        data,
    );
    if application.dispatch(request, &mut []) != Ok(0) {
        return None;
    }
    application.io_data_received();
    Some(IoRunState::Run)
}

fn sample_input(
    application: &mut impl ObjectDictionary,
    mapping: IoMapping,
    image: &mut [u8],
) -> u8 {
    let Some(produced) = mapping.produced else {
        return 0;
    };
    let Some(input) = image.get_mut(..usize::from(produced.size())) else {
        return 0;
    };
    let request = Request::get_attribute(
        class_id::ASSEMBLY,
        produced.instance(),
        attr::assembly::DATA,
    );
    if application.dispatch(request, input) != Ok(input.len()) {
        return 0;
    }
    u8::try_from(input.len()).unwrap_or(0)
}
