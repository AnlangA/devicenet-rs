//! One half-duplex Poll exchange (Volume 3 Ed. 1.16 §§2-9.2, 3-11).

use devicenet_core::protocol::{attr, can_id, class_id};
use devicenet_core::{
    CanFrame, CanId, IoFragmenter, IoMapping, IoReassembly, ObjectDictionary, Request,
};

/// Whether an I/O command carried active run data or an idle zero-length trigger.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum IoRunState {
    Idle,
    Run,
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
    ) -> Option<CanFrame> {
        self.event = None;
        let limit = mapping.consumed.map_or(0, |ep| usize::from(ep.size()));
        let data = if limit > can_id::MAX_DLC {
            let Sequence::Receiving(rx) = &mut self.sequence else {
                return None;
            };
            rx.receive(frame, self.image.get_mut(..limit)?)?
        } else if frame.data().len() <= limit {
            frame.data()
        } else {
            return None;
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

        if valid {
            if data.is_empty() {
                self.event = Some(IoRunState::Idle);
            } else {
                self.event = Some(IoRunState::Run);
                application.io_data_received();
            }
        }
        let produced_len = mapping.produced.map_or(0, |ep| usize::from(ep.size()));
        let input = self.image.get_mut(..produced_len)?;
        let sampled = valid
            && match mapping.produced {
                None => true,
                Some(produced) => {
                    application.dispatch(
                        Request::get_attribute(
                            class_id::ASSEMBLY,
                            produced.instance(),
                            attr::assembly::DATA,
                        ),
                        input,
                    ) == Ok(input.len())
                }
            };
        let len_u8 = if sampled {
            u8::try_from(produced_len).ok()?
        } else {
            0
        };
        if produced_len > can_id::MAX_DLC {
            self.sequence = Sequence::Producing {
                cursor: IoFragmenter::new(),
                len: len_u8,
            };
            self.next_response(response_id)
        } else {
            let payload = self.image.get(..usize::from(len_u8))?;
            CanFrame::new(response_id, payload).ok()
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
