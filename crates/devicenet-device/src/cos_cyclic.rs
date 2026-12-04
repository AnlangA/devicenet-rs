//! The device-to-controller half of predefined COS/cyclic I/O (connection 4).
//! Controller output uses connection 2. See `DeviceNet` Vol. 3 Ed. 1.16 §3-13.

use crate::objects::{GET, SET, read_only, write_value};
use crate::{PollConfig, PredefinedConnection};
use devicenet_core::protocol::{attr, can_id, class_id, connection, fragment};
use devicenet_core::{
    CanFrame, CipError, IoFragmenter, IoReassembly, MacId, ObjectDictionary, ObjectPath, Request,
    TxOutcome, encode_padded_epath,
};

const DEFAULT_COS_SAMPLE_MS: u64 = 1;
const DEFAULT_ACK_TIMER_MS: u16 = 16;
const DEFAULT_RETRY_LIMIT: u8 = 1;
const ACK_HANDLER_SINGLE_PATH_CAP: usize = 16;

/// Effective settings of established connection 4. EPR and PIT are milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Production {
    pub kind: PredefinedConnection,
    pub mapping: PollConfig,
    pub epr: u16,
    pub pit: u16,
    pub ack_suppressed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Image<const IO_CAP: usize> {
    bytes: [u8; IO_CAP],
    len: u8,
}

impl<const IO_CAP: usize> Image<IO_CAP> {
    const EMPTY: Self = Self {
        bytes: [0; IO_CAP],
        len: 0,
    };

    fn sample(config: PollConfig, application: &mut impl ObjectDictionary) -> Self {
        let mut image = Self::EMPTY;
        if config.input_size == 0 {
            return image;
        }
        let request = Request {
            service: GET,
            path: ObjectPath {
                class: class_id::ASSEMBLY,
                instance: config.input_instance,
                attribute: Some(attr::assembly::DATA),
            },
            data: &[],
        };
        let Some(buffer) = image.bytes.get_mut(..usize::from(config.input_size)) else {
            return Self::EMPTY;
        };
        if let Ok(len) = application.dispatch(request, buffer)
            && len <= buffer.len()
            && let Ok(len_u8) = u8::try_from(len)
        {
            image.len = len_u8;
            if let Some(tail) = image.bytes.get_mut(len..) {
                tail.fill(0);
            }
            return image;
        }
        // An empty image on a nonempty connection signifies no valid data (§3-13.4).
        Self::EMPTY
    }

    fn data(&self) -> &[u8] {
        self.bytes.get(..usize::from(self.len)).unwrap_or(&[])
    }
}

struct SamplingState<const IO_CAP: usize> {
    sampled: Image<IO_CAP>,
    changed: bool,
    dirty: bool,
    period_ms: u64,
    next_at: Option<u64>,
}

impl<const IO_CAP: usize> SamplingState<IO_CAP> {
    const fn new() -> Self {
        Self {
            sampled: Image::EMPTY,
            changed: false,
            dirty: false,
            period_ms: DEFAULT_COS_SAMPLE_MS,
            next_at: None,
        }
    }
}

/// Fixed-size acknowledged producer and its preinstantiated Ack Handler (class 0x2B).
pub(crate) struct CosCyclic<const IO_CAP: usize> {
    active: Option<Production>,
    sent: Image<IO_CAP>,
    sampling: SamplingState<IO_CAP>,
    last_production: u64,
    last_new: u64,
    heartbeat_at: Option<u64>,
    inhibit_until: u64,
    ack_at: Option<u64>,
    ack_ms: u16,
    retry_limit: u8,
    retries: u8,
    retry_limit_reached: bool,
    ack_seen: bool,
    ack_output_instance: u16,
    ack_output_size: u8,
    ack_rx: IoReassembly,
    ack_image: [u8; IO_CAP],
    generation: u32,
    cursor: IoFragmenter,
    pending: Option<CanFrame>,
}

impl<const IO_CAP: usize> CosCyclic<IO_CAP> {
    pub(crate) const fn new() -> Self {
        const {
            crate::assert_io_cap::<IO_CAP>();
        }
        Self {
            active: None,
            sent: Image::EMPTY,
            sampling: SamplingState::new(),
            last_production: 0,
            last_new: 0,
            heartbeat_at: None,
            inhibit_until: 0,
            ack_at: None,
            ack_ms: DEFAULT_ACK_TIMER_MS,
            retry_limit: DEFAULT_RETRY_LIMIT,
            retries: 0,
            retry_limit_reached: false,
            ack_seen: false,
            ack_output_instance: 0,
            ack_output_size: 0,
            ack_rx: IoReassembly::new(),
            ack_image: [0; IO_CAP],
            generation: 0,
            cursor: IoFragmenter::new(),
            pending: None,
        }
    }

    pub(crate) fn reset(&mut self) {
        let mapping = (self.ack_output_instance, self.ack_output_size);
        let sample_period_ms = self.sampling.period_ms;
        let generation = self
            .generation
            .wrapping_add(u32::from(self.pending.is_some()));
        *self = Self::new();
        self.generation = generation;
        self.sampling.period_ms = sample_period_ms;
        (self.ack_output_instance, self.ack_output_size) = mapping;
    }

    /// The outer device validates both sizes and binds connection 2's return path.
    /// Connection 4 forwards controller ACK data to this fixed output Assembly.
    pub(crate) fn configure_ack(&mut self, config: Option<PollConfig>) {
        if let Some(config) = config {
            self.ack_output_size = config.output_size;
            self.ack_output_instance = config.output_instance;
        } else {
            self.ack_output_size = 0;
            self.ack_output_instance = 0;
        }
        self.ack_rx.reset();
    }

    pub(crate) fn set_sample_period_ms(&mut self, period_ms: u64, now: u64) {
        self.sampling.period_ms = period_ms;
        if self
            .active
            .is_some_and(|a| a.kind == PredefinedConnection::ChangeOfState)
        {
            self.sampling.next_at = if period_ms == 0 {
                None
            } else {
                let next = now.saturating_add(period_ms);
                Some(self.sampling.next_at.map_or(next, |at| at.min(next)))
            };
        }
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.sampling.dirty = true;
    }

    pub(crate) fn take_retry_limit_reached(&mut self) -> bool {
        core::mem::take(&mut self.retry_limit_reached)
    }

    /// Tracks invalidations of an existing CAN mailbox independently of byte contents.
    /// Positive TX completions are already counted by the owning device.
    pub(crate) fn generation(&self) -> u32 {
        self.generation
    }

    fn stop(&mut self) {
        let (timer, limit, event) = (self.ack_ms, self.retry_limit, self.retry_limit_reached);
        self.reset();
        (self.ack_ms, self.retry_limit, self.retry_limit_reached) = (timer, limit, event);
    }

    pub(crate) fn update(
        &mut self,
        active: Option<Production>,
        local: MacId,
        now: u64,
        application: &mut impl ObjectDictionary,
    ) {
        let Some(config) = active else {
            if self.active.is_some() {
                self.stop();
            }
            return;
        };
        let initial = self.active.is_none_or(|previous| {
            previous.kind != config.kind
                || previous.mapping != config.mapping
                || previous.ack_suppressed != config.ack_suppressed
        });
        if initial {
            self.stop();
        } else if self.active != active {
            self.heartbeat_at = deadline(self.last_production, config.epr);
            self.inhibit_until = self.last_new.saturating_add(u64::from(config.pit));
        }
        self.active = active;
        if self.pending.is_some() {
            return;
        }

        let cos = config.kind == PredefinedConnection::ChangeOfState;
        let heartbeat = self.heartbeat_at.is_some_and(|at| now >= at);
        let ack_expired = self.ack_at.is_some_and(|at| now >= at);
        let cos_sample_due =
            cos && (self.sampling.dirty || self.sampling.next_at.is_some_and(|at| now >= at));
        if initial || cos_sample_due || (!cos && heartbeat) {
            let next = Image::sample(config.mapping, application);
            self.sampling.changed |= next != self.sampling.sampled;
            self.sampling.sampled = next;
            self.sampling.dirty = false;
            self.sampling.next_at = if cos && self.sampling.period_ms > 0 {
                Some(now.saturating_add(self.sampling.period_ms))
            } else {
                None
            };
        }
        if ack_expired {
            self.ack_at = None;
        }
        let new_allowed = self.ack_at.is_none() && now >= self.inhibit_until;
        let new_event = cos && self.sampling.changed && new_allowed;
        let id = can_id::GROUP1_COS_CYCLIC_BASE | u16::from(local.get());
        if initial || new_event || heartbeat {
            // A transmission-trigger expiry while inhibited or awaiting acknowledgment
            // repeats the frozen production (Vol. 1 Ed. 3.37 §§3-4.6.1, 5A-31.6.3).
            if initial || new_allowed {
                self.sent = self.sampling.sampled;
                self.sampling.changed = false;
            }
            self.last_production = now;
            self.heartbeat_at = deadline(now, config.epr);
            if initial || new_event || !config.ack_suppressed {
                self.last_new = now;
                self.inhibit_until = now.saturating_add(u64::from(config.pit));
            }
            self.ack_at = None;
            self.retries = 0;
            self.begin_send(id, config);
        } else if ack_expired && self.retries < self.retry_limit {
            self.retries += 1;
            self.retry_limit_reached |= self.retries == self.retry_limit;
            self.begin_send(id, config);
        } else if ack_expired && self.retry_limit == 0 {
            self.retry_limit_reached = true;
        }
    }

    fn begin_send(&mut self, id: u16, config: Production) {
        self.ack_seen = false;
        self.cursor = IoFragmenter::new();
        self.pending = if usize::from(config.mapping.input_size) > can_id::MAX_DLC {
            self.cursor.next_frame(id, self.sent.data()).ok().flatten()
        } else {
            CanFrame::new(id, self.sent.data()).ok()
        };
    }

    pub(crate) fn pending_tx(&self) -> Option<&CanFrame> {
        self.pending.as_ref()
    }

    /// A complete production becomes observable when its final CAN frame succeeds.
    pub(crate) fn completion_run(&self) -> Option<bool> {
        let frame = self.pending.as_ref()?;
        let config = self.active?;
        let last = usize::from(config.mapping.input_size) <= can_id::MAX_DLC
            || frame.data().first().is_some_and(|h| {
                *h == fragment::IO_SINGLE_HEADER
                    || (h >> fragment::KIND_SHIFT) == fragment::KIND_LAST
            });
        last.then_some(self.sent.len != 0)
    }

    pub(crate) fn tx_result(&mut self, outcome: TxOutcome, now: u64) {
        if outcome != TxOutcome::Sent {
            return;
        }
        let (Some(frame), Some(config)) = (self.pending.take(), self.active) else {
            return;
        };
        if usize::from(config.mapping.input_size) > can_id::MAX_DLC {
            self.pending = self
                .cursor
                .next_frame(frame.id(), self.sent.data())
                .ok()
                .flatten();
        }
        // Start the remote ACK wait only after the final local CAN completion.
        if self.pending.is_none() && !config.ack_suppressed && !self.ack_seen {
            self.ack_at = deadline(now, self.ack_ms);
        }
    }

    /// Only a complete, in-bounds ACK resets the watchdog. The optional output
    /// uses the same fixed Assembly layout as explicit and other I/O accesses.
    pub(crate) fn consume_ack(
        &mut self,
        local: MacId,
        frame: &CanFrame,
        application: &mut impl ObjectDictionary,
    ) -> bool {
        if self.active.is_none_or(|config| config.ack_suppressed)
            || frame.id()
                != (can_id::GROUP2_COS_ACK_BASE | (u16::from(local.get()) << can_id::MAC_SHIFT))
        {
            return false;
        }
        let size = usize::from(self.ack_output_size);
        let payload = if size > can_id::MAX_DLC {
            let Some(buffer) = self.ack_image.get_mut(..size) else {
                return false;
            };
            let Some(payload) = self.ack_rx.receive(frame, buffer) else {
                return false;
            };
            payload
        } else if frame.data().len() <= size {
            frame.data()
        } else {
            return false;
        };
        // Vol. 1 Ed. 3.37 §§3-4.5.8, 5A-31.6.1: a valid consumption counts as
        // an ACK even if its data is shorter than the application's fixed layout.
        if !payload.is_empty() && payload.len() == size {
            let set = Request {
                service: SET,
                path: ObjectPath {
                    class: class_id::ASSEMBLY,
                    instance: self.ack_output_instance,
                    attribute: Some(attr::assembly::DATA),
                },
                data: payload,
            };
            if application.dispatch(set, &mut []) == Ok(0) {
                application.io_data_received();
            }
        }
        self.ack_at = None;
        self.retries = 0;
        // A CAN driver can deliver the peer's ACK shortly before reporting the final
        // successful TX callback. Preserve that ordering without retracting its mailbox.
        self.ack_seen = self.completion_run().is_some();
        true
    }

    pub(crate) fn next_deadline(&self) -> Option<u64> {
        let config = self.active?;
        if self.pending.is_some() {
            return None;
        }
        let sample = (config.kind == PredefinedConnection::ChangeOfState)
            .then_some(self.sampling.next_at)
            .flatten();
        [sample, self.ack_at, self.heartbeat_at]
            .into_iter()
            .flatten()
            .min()
    }

    /// Vol. 1 Ed. 3.37 §5A-31.3; `DeviceNet` §3-13 fixes the producing instance at 4.
    pub(crate) fn ack_object(
        &mut self,
        req: Request<'_>,
        out: &mut [u8],
    ) -> Result<usize, CipError> {
        if req.path.instance > 1 {
            return Err(CipError::ObjectDoesNotExist);
        }
        if req.path.instance == 0 {
            if !matches!(req.service, GET | SET) {
                return Err(CipError::ServiceNotSupported);
            }
            if !matches!(
                req.path.attribute,
                Some(attr::CLASS_REVISION..=attr::CLASS_NUM_INSTANCES)
            ) {
                return Err(CipError::AttributeNotSupported);
            }
            read_only(req)?;
            return write_value(out, &1u16.to_le_bytes());
        }
        if !matches!(req.service, GET | SET) {
            return Err(CipError::ServiceNotSupported);
        }
        let attr = req.path.attribute.ok_or(CipError::NotEnoughData)?;
        if req.service == GET {
            if !req.data.is_empty() {
                return Err(CipError::TooMuchData);
            }
            return match attr {
                attr::ack_handler::ACK_TIMER => write_value(out, &self.ack_ms.to_le_bytes()),
                attr::ack_handler::RETRY_LIMIT => write_value(out, &[self.retry_limit]),
                attr::ack_handler::COS_PRODUCING_CONN_INST => {
                    write_value(out, &connection::INSTANCE_COS_CYCLIC.to_le_bytes())
                }
                attr::ack_handler::DATA_WITH_ACK_PATH_LIST_SIZE => write_value(out, &[1]), // One statically configurable forwarding entry.
                attr::ack_handler::DATA_WITH_ACK_PATH_LIST => self.ack_paths(out),
                _ => Err(CipError::AttributeNotSupported),
            };
        }
        match attr {
            attr::ack_handler::ACK_TIMER => {
                let [lo, hi] = *req.data else {
                    return Err(if req.data.len() < 2 {
                        CipError::NotEnoughData
                    } else {
                        CipError::TooMuchData
                    });
                };
                let ms = u16::from_le_bytes([lo, hi]);
                if ms == 0 {
                    return Err(CipError::InvalidAttributeValue);
                }
                let len = write_value(out, &ms.to_le_bytes())?;
                self.ack_ms = ms;
                Ok(len)
            }
            attr::ack_handler::RETRY_LIMIT => {
                let [limit] = *req.data else {
                    return Err(if req.data.is_empty() {
                        CipError::NotEnoughData
                    } else {
                        CipError::TooMuchData
                    });
                };
                self.retry_limit = limit;
                self.retries = 0;
                Ok(0)
            }
            attr::ack_handler::COS_PRODUCING_CONN_INST
            | attr::ack_handler::DATA_WITH_ACK_PATH_LIST_SIZE
            | attr::ack_handler::DATA_WITH_ACK_PATH_LIST => Err(CipError::AttributeNotSettable),
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    /// Vol. 1 Ed. 3.37 table 5A-31.3: count, receiving connection instance,
    /// path length in words, then the padded logical path to Assembly Data.
    fn ack_paths(&self, out: &mut [u8]) -> Result<usize, CipError> {
        if self.ack_output_size == 0 {
            return write_value(out, &[0]);
        }
        let mut buf = [0u8; ACK_HANDLER_SINGLE_PATH_CAP];
        buf[0] = 1;
        buf[1..3].copy_from_slice(&connection::INSTANCE_COS_CYCLIC.to_le_bytes());
        let path_len = encode_padded_epath(
            class_id::ASSEMBLY,
            self.ack_output_instance,
            Some(attr::assembly::DATA),
            &mut buf[4..],
        )?;
        buf[3] = u8::try_from(path_len / 2).map_err(|_| CipError::ReplyDataTooLarge)?;
        let total = 4usize
            .checked_add(path_len)
            .ok_or(CipError::ReplyDataTooLarge)?;
        let slice = buf.get(..total).ok_or(CipError::ReplyDataTooLarge)?;
        write_value(out, slice)
    }
}

fn deadline(start: u64, interval: u16) -> Option<u64> {
    (interval != 0).then(|| start.saturating_add(u64::from(interval)))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Source {
        bytes: [u8; 16],
        reads: u16,
        valid: bool,
    }
    impl Source {
        fn new() -> Self {
            Self {
                bytes: [0; 16],
                reads: 0,
                valid: true,
            }
        }
    }
    impl ObjectDictionary for Source {
        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
            assert_eq!(req.service, GET);
            assert_eq!(
                req.path,
                ObjectPath {
                    class: 4,
                    instance: 42,
                    attribute: Some(3)
                }
            );
            self.reads += 1;
            if !self.valid {
                return Err(CipError::ResourceUnavailable);
            }
            out.copy_from_slice(&self.bytes[..out.len()]);
            Ok(out.len())
        }
    }

    fn local() -> MacId {
        MacId::new(9).unwrap()
    }
    fn config(kind: PredefinedConnection, size: u8) -> Production {
        Production {
            kind,
            mapping: PollConfig {
                input_instance: 42,
                output_instance: 7,
                input_size: size,
                output_size: 2,
            },
            epr: 100,
            pit: 0,
            ack_suppressed: false,
        }
    }
    fn frame(id: u16, data: &[u8]) -> CanFrame {
        CanFrame::new(id, data).unwrap()
    }

    #[cfg(feature = "cos")]
    #[test]
    fn cos_with_pit_delivers_latest_data_and_retries_the_frozen_image() {
        // Vol. 1 Ed. 3.37 §§3-4.6 and 5A-31.6.3; Vol. 3 Ed. 1.16 table 3-13.5.
        let mut producer = CosCyclic::<16>::new();
        let mut data = Source::new();
        let mut cfg = config(PredefinedConnection::ChangeOfState, 2);
        cfg.pit = 40;
        producer.update(Some(cfg), local(), 0, &mut data);
        assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[0, 0])));
        producer.tx_result(TxOutcome::Sent, 0);
        data.bytes[0] = 3;
        producer.update(Some(cfg), local(), 10, &mut data);
        assert!(producer.pending_tx().is_none());
        producer.update(Some(cfg), local(), 16, &mut data);
        assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[0, 0])));
        producer.tx_result(TxOutcome::Retry, 18);
        producer.update(Some(cfg), local(), 20, &mut data);
        assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[0, 0])));
        producer.tx_result(TxOutcome::Sent, 20);
        assert!(!producer.consume_ack(local(), &frame(0x44b, &[]), &mut data));
        assert!(!producer.consume_ack(local(), &frame(0x44a, &[0]), &mut data));
        assert!(producer.consume_ack(local(), &frame(0x44a, &[]), &mut data));
        data.bytes[0] = 7;
        producer.update(Some(cfg), local(), 39, &mut data);
        assert!(producer.pending_tx().is_none());
        producer.update(Some(cfg), local(), 40, &mut data);
        assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[7, 0])));
    }

    #[cfg(feature = "cos")]
    #[test]
    fn cos_configurable_sample_period_and_dirty_notification() {
        let mut producer = CosCyclic::<16>::new();
        producer.set_sample_period_ms(0, 0);
        let mut data = Source::new();
        let cfg = config(PredefinedConnection::ChangeOfState, 2);
        producer.update(Some(cfg), local(), 0, &mut data);
        assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[0, 0])));
        producer.tx_result(TxOutcome::Sent, 0);
        assert!(producer.consume_ack(local(), &frame(0x44a, &[]), &mut data));
        // With sample_period_ms == 0, next_deadline is only the EPR heartbeat (100), not 1 ms!
        assert_eq!(producer.next_deadline(), Some(100));
        data.bytes[0] = 5;
        producer.update(Some(cfg), local(), 50, &mut data);
        assert!(producer.pending_tx().is_none());
        // Explicit dirty notification samples immediately.
        producer.mark_dirty();
        producer.update(Some(cfg), local(), 50, &mut data);
        assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[5, 0])));
    }

    #[cfg(feature = "cyclic")]
    #[test]
    fn cyclic_suppressed_fragments_one_snapshot_and_signals_invalid_data() {
        // Vol. 3 Ed. 1.16 §§2-9.2, 3-13.4 and Vol. 1 Ed. 3.37 §3-4.6.1.
        let mut producer = CosCyclic::<16>::new();
        let mut data = Source::new();
        for (i, b) in data.bytes.iter_mut().enumerate() {
            *b = i as u8;
        }
        let mut cfg = config(PredefinedConnection::Cyclic, 12);
        cfg.ack_suppressed = true;
        producer.update(Some(cfg), local(), 0, &mut data);
        assert_eq!(
            producer.pending_tx(),
            Some(&frame(0x349, &[0, 0, 1, 2, 3, 4, 5, 6]))
        );
        data.bytes.fill(0xff);
        producer.update(Some(cfg), local(), 5, &mut data);
        producer.tx_result(TxOutcome::Sent, 5);
        assert_eq!(
            producer.pending_tx(),
            Some(&frame(0x349, &[0x81, 7, 8, 9, 10, 11]))
        );
        producer.tx_result(TxOutcome::Sent, 7);
        assert_eq!(producer.next_deadline(), Some(100));
        assert!(!producer.consume_ack(local(), &frame(0x44a, &[]), &mut data));
        producer.update(Some(cfg), local(), 99, &mut data);
        assert!(producer.pending_tx().is_none());
        assert_eq!(data.reads, 1);
        data.valid = false;
        producer.update(Some(cfg), local(), 100, &mut data);
        assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[0x3f])));
        assert_eq!(data.reads, 2);
        let generation = producer.generation();
        producer.update(None, local(), 100, &mut data);
        assert!(producer.pending_tx().is_none());
        assert_ne!(producer.generation(), generation);
    }

    #[cfg(feature = "cyclic")]
    #[test]
    fn lost_ack_retries_once_and_ack_before_tx_completion_prevents_a_retry() {
        // Vol. 1 Ed. 3.37 §5A-31.6.1 and tables 5A-31.6–7.
        let mut producer = CosCyclic::<16>::new();
        let mut data = Source::new();
        let cfg = config(PredefinedConnection::Cyclic, 1);
        producer.update(Some(cfg), local(), 0, &mut data);
        producer.tx_result(TxOutcome::Sent, 0);
        assert_eq!(producer.next_deadline(), Some(16));
        producer.update(Some(cfg), local(), 16, &mut data);
        assert!(producer.pending_tx().is_some());
        producer.tx_result(TxOutcome::Sent, 16);
        producer.update(Some(cfg), local(), 32, &mut data);
        assert!(producer.pending_tx().is_none());
        assert_eq!(producer.next_deadline(), Some(100));
        producer.update(Some(cfg), local(), 100, &mut data);
        assert!(producer.consume_ack(local(), &frame(0x44a, &[]), &mut data));
        producer.tx_result(TxOutcome::Sent, 100);
        assert_eq!(producer.next_deadline(), Some(200));
        assert_eq!(data.reads, 2);
    }

    #[test]
    fn ack_handler_instance_zero_and_validates_writes() {
        // Vol. 1 Ed. 3.37 table 5A-31.3; CIP PCTS PUB00166R27 pp. 233–234.
        let mut producer = CosCyclic::<16>::new();
        let mut out = [0; 2];
        for attr in 1..=3 {
            let req = Request {
                path: ObjectPath {
                    class: 0x2b,
                    instance: 0,
                    attribute: Some(attr),
                },
                service: GET,
                data: &[],
            };
            assert_eq!(producer.ack_object(req, &mut out), Ok(2));
            assert_eq!(out, [1, 0]);
        }

        let mut req = Request {
            path: ObjectPath {
                class: 0x2b,
                instance: 1,
                attribute: Some(1),
            },
            service: SET,
            data: &[10, 0],
        };
        assert_eq!(
            producer.ack_object(req, &mut []),
            Err(CipError::ReplyDataTooLarge)
        );
        req.service = GET;
        req.data = &[];
        assert_eq!(producer.ack_object(req, &mut out), Ok(2));
        assert_eq!(out, [16, 0]);
        req.service = SET;
        req.data = &[0, 0];
        assert_eq!(
            producer.ack_object(req, &mut out),
            Err(CipError::InvalidAttributeValue)
        );
        req.data = &[10, 0];
        assert_eq!(producer.ack_object(req, &mut out), Ok(2));
        assert_eq!(out, [10, 0]);
        req.path.attribute = Some(2);
        req.data = &[0];
        assert_eq!(producer.ack_object(req, &mut out), Ok(0));
        req.path.attribute = Some(3);
        req.data = &[4, 0];
        assert_eq!(
            producer.ack_object(req, &mut out),
            Err(CipError::AttributeNotSettable)
        );
        req.service = GET;
        req.path.attribute = Some(7);
        req.data = &[];
        let mut paths = [0; 12];
        assert_eq!(producer.ack_object(req, &mut paths), Ok(1));
        producer.configure_ack(Some(PollConfig {
            input_instance: 7,
            input_size: 2,
            output_instance: 0x1234,
            output_size: 4,
        }));
        producer.reset();
        assert_eq!(producer.ack_object(req, &mut paths), Ok(12));
        assert_eq!(paths, [1, 4, 0, 4, 0x20, 4, 0x25, 0, 0x34, 0x12, 0x30, 3]);
    }
}
