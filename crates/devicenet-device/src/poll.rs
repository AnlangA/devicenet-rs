//! One half-duplex Poll exchange (Volume 3 Ed. 1.16 §§2-9.2, 3-11).

use crate::PollConfig;
use devicenet_core::protocol::{attr, can_id, class_id, service};
use devicenet_core::{CanFrame, IoFragmenter, IoReassembly, ObjectDictionary, ObjectPath, Request};

pub(crate) struct PollIo<const IO_CAP: usize> {
    image: [u8; IO_CAP],
    sequence: Sequence,
    event: Option<bool>,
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

fn assembly(instance: u16, service: u8, data: &[u8]) -> Request<'_> {
    Request {
        service,
        path: ObjectPath {
            class: class_id::ASSEMBLY,
            instance,
            attribute: Some(attr::assembly::DATA),
        },
        data,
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

    pub(crate) fn event(&self) -> Option<bool> {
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
        config: PollConfig,
        application: &mut D,
        response_id: u16,
    ) -> Option<CanFrame> {
        self.event = None;
        let limit = usize::from(config.output_size);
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
        // output_size == 0. The endpoint holds the previous output; a nonempty
        // command must match the application's static layout.
        let valid = data.is_empty()
            || (data.len() == limit
                && application.dispatch(
                    assembly(config.output_instance, service::SET_ATTRIBUTE_SINGLE, data),
                    &mut [],
                ) == Ok(0));

        if valid {
            self.event = Some(!data.is_empty());
            if !data.is_empty() {
                application.io_data_received();
            }
        }
        let input_len = usize::from(config.input_size);
        let input = self.image.get_mut(..input_len)?;
        let sampled = valid
            && (input.is_empty()
                || application.dispatch(
                    assembly(config.input_instance, service::GET_ATTRIBUTE_SINGLE, &[]),
                    input,
                ) == Ok(input.len()));
        let len = if sampled { config.input_size } else { 0 };
        if usize::from(config.input_size) > can_id::MAX_DLC {
            self.sequence = Sequence::Producing {
                cursor: IoFragmenter::new(),
                len,
            };
            self.next_response(response_id)
        } else {
            let payload = self.image.get(..usize::from(len))?;
            CanFrame::new(response_id, payload).ok()
        }
    }

    pub(crate) fn next_response(&mut self, response_id: u16) -> Option<CanFrame> {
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
