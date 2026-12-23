//! The device-to-controller half of predefined COS/cyclic I/O (connection 4).
//! Controller output uses connection 2. See `DeviceNet` Vol. 3 Ed. 1.16 §3-13.

use crate::poll::IoRunState;
use crate::predefined::read_fixed;
use devicenet_core::objects::write_value;
use devicenet_core::protocol::{attr, can_id, class_id, connection, fragment};
use devicenet_core::{
    AssemblyEndpoint, CanFrame, CanId, CipError, IoFragmentRx, IoFragmenter, IoMapping,
    IoReassembly, MacId, ObjectDictionary, ObjectPath, PredefinedConnection, Request, TxOutcome,
};

/// Outcome of inspecting an incoming frame against the COS/Cyclic ACK consumer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AckConsumeOutcome {
    /// Frame did not match an active acknowledged COS/Cyclic ACK CAN ID.
    NotAddressed,
    /// Complete valid ACK accepted and watchdog refreshed.
    Accepted,
    /// Valid non-final fragmented ACK piece accepted; awaiting more fragments.
    FragmentProgress,
    /// Unfragmented ACK payload exceeded configured ACK output assembly size.
    Malformed,
    /// Fragmented ACK rejected by [`IoReassembly`] (bad header/sequence/overflow).
    FragmentError,
}

const DEFAULT_COS_SAMPLE_MS: u64 = 1;
const DEFAULT_ACK_TIMER_MS: u16 = 16;
const DEFAULT_RETRY_LIMIT: u8 = 1;
const ACK_HANDLER_SINGLE_PATH_CAP: usize = 16;

/// Effective settings of established connection 4. EPR and PIT are milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Production {
    pub kind: PredefinedConnection,
    pub mapping: IoMapping,
    pub epr: u16,
    pub pit: u16,
    pub ack_suppressed: bool,
}

#[derive(Eq)]
struct Image<const IO_CAP: usize> {
    bytes: [u8; IO_CAP],
    len: u8,
}

impl<const IO_CAP: usize> PartialEq for Image<IO_CAP> {
    fn eq(&self, other: &Self) -> bool {
        self.data() == other.data()
    }
}

impl<const IO_CAP: usize> Image<IO_CAP> {
    const EMPTY: Self = Self {
        bytes: [0; IO_CAP],
        len: 0,
    };

    fn clear(&mut self) {
        self.bytes.fill(0);
        self.len = 0;
    }

    fn copy_from(&mut self, other: &Self) {
        let len = usize::from(other.len);
        if let (Some(dst), Some(src)) = (self.bytes.get_mut(..len), other.bytes.get(..len)) {
            dst.copy_from_slice(src);
        }
        self.len = other.len;
    }

    fn sample_in_place(&mut self, mapping: IoMapping, application: &mut impl ObjectDictionary) {
        // An empty image on a nonempty connection signifies no valid data (§3-13.4).
        self.len = crate::predefined::sample_input(application, mapping, &mut self.bytes);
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

    fn reset_preserving_period(&mut self) {
        self.sampled.clear();
        self.changed = false;
        self.dirty = false;
        self.next_at = None;
    }
}

// An ACK is still outstanding if its timeout cannot be represented by the
// monotonic clock. Keep this distinct from an inactive timer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AckState {
    Idle,
    ReceivedBeforeCompletion,
    Waiting { sent_at: u64, interval_ms: u16 },
}

impl AckState {
    fn deadline(self) -> Option<u64> {
        match self {
            Self::Waiting {
                sent_at,
                interval_ms,
            } => sent_at.checked_add(u64::from(interval_ms)),
            Self::Idle | Self::ReceivedBeforeCompletion => None,
        }
    }
}

/// Fixed-size acknowledged producer and its preinstantiated Ack Handler (class 0x2B).
pub(crate) struct CosCyclic<const IO_CAP: usize> {
    active: Option<Production>,
    sent: Image<IO_CAP>,
    sampling: SamplingState<IO_CAP>,
    last_production: u64,
    // None means the current inhibit interval extends beyond the clock.
    inhibit_until: Option<u64>,
    ack: AckState,
    ack_ms: u16,
    retry_limit: u8,
    retries: u8,
    retry_limit_reached: bool,
    ack_output: Option<AssemblyEndpoint>,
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
            inhibit_until: Some(0),
            ack: AckState::Idle,
            ack_ms: DEFAULT_ACK_TIMER_MS,
            retry_limit: DEFAULT_RETRY_LIMIT,
            retries: 0,
            retry_limit_reached: false,
            ack_output: None,
            ack_rx: IoReassembly::new(),
            ack_image: [0; IO_CAP],
            generation: 0,
            cursor: IoFragmenter::new(),
            pending: None,
        }
    }

    /// Restore volatile attributes on device initialization (Vol. 1 §5A-31.3).
    /// The configured data-with-ACK path is part of the application's mapping.
    pub(crate) fn reset_ack_handler(&mut self) {
        self.stop();
        self.ack_ms = DEFAULT_ACK_TIMER_MS;
        self.retry_limit = DEFAULT_RETRY_LIMIT;
        self.retry_limit_reached = false;
    }

    /// Vol. 1 Table 5A-31.7: losing the last connection makes the preinstantiated
    /// handler inactive. Its attributes and application event latch survive.
    pub(crate) fn stop(&mut self) {
        if self.active.is_none() {
            return;
        }
        self.generation = self
            .generation
            .wrapping_add(u32::from(self.pending.is_some()));
        self.active = None;
        self.sent.clear();
        self.sampling.reset_preserving_period();
        self.last_production = 0;
        self.inhibit_until = Some(0);
        self.ack = AckState::Idle;
        self.retries = 0;
        self.ack_rx.reset();
        self.ack_image.fill(0);
        self.cursor = IoFragmenter::new();
        self.pending = None;
    }

    /// The outer device validates both sizes and binds connection 2's return path.
    /// Connection 4 forwards controller ACK data to this fixed output Assembly.
    pub(crate) fn configure_ack(&mut self, config: Option<IoMapping>) {
        self.ack_output = config.and_then(|map| map.consumed);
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
                self.sampling
                    .next_at
                    .into_iter()
                    .chain(now.checked_add(period_ms))
                    .min()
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
    pub(crate) const fn generation(&self) -> u32 {
        self.generation
    }

    pub(crate) fn update(
        &mut self,
        active: Option<Production>,
        local: MacId,
        now: u64,
        application: &mut impl ObjectDictionary,
    ) {
        let Some(config) = active else {
            self.stop();
            return;
        };
        let initial = self.reconcile_config(config);
        if self.pending.is_some() {
            return;
        }

        let cos = config.kind == PredefinedConnection::ChangeOfState;
        let heartbeat = self.heartbeat_at(config.epr).is_some_and(|at| now >= at);
        let ack_expired = self.ack.deadline().is_some_and(|at| now >= at);
        let cos_sample_due =
            cos && (self.sampling.dirty || self.sampling.next_at.is_some_and(|at| now >= at));
        if initial || cos_sample_due || heartbeat {
            self.sample_input(config, now, application);
        }
        if ack_expired {
            self.ack = AckState::Idle;
        }
        let new_allowed =
            self.ack == AckState::Idle && self.inhibit_until.is_some_and(|at| now >= at);
        let new_event = cos && self.sampling.changed && new_allowed;
        let id = can_id::Group1Message::CosCyclic.can_id(local);
        if initial || new_event || heartbeat {
            // A transmission-trigger expiry while inhibited or awaiting acknowledgment
            // repeats the frozen production (Vol. 1 Ed. 3.37 §§3-4.6.1, 5A-31.6.3).
            if initial || new_allowed {
                self.sent.copy_from(&self.sampling.sampled);
                self.sampling.changed = false;
            }
            self.last_production = now;
            // Vol. 1 §5A-31.6.3 also starts PIT for acknowledged heartbeats.
            if initial || new_event || !config.ack_suppressed {
                self.inhibit_until = now.checked_add(u64::from(config.pit));
            }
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

    fn reconcile_config(&mut self, config: Production) -> bool {
        let initial = self.active.is_none_or(|previous| {
            previous.kind != config.kind
                || previous.mapping != config.mapping
                || previous.ack_suppressed != config.ack_suppressed
        });
        if initial {
            self.stop();
        }
        // Use the current EPR for heartbeats. PIT changes only affect the
        // next production, leaving the running timer intact (§3-4.5.17).
        self.active = Some(config);
        initial
    }

    fn heartbeat_at(&self, epr: u16) -> Option<u64> {
        if epr == 0 {
            return None;
        }
        self.last_production.checked_add(u64::from(epr))
    }

    fn sample_input(
        &mut self,
        config: Production,
        now: u64,
        application: &mut impl ObjectDictionary,
    ) {
        self.sampling
            .sampled
            .sample_in_place(config.mapping, application);
        if !self.sampling.changed {
            // When `!self.sampling.changed`, `self.sent` still holds the previous sampled image.
            self.sampling.changed = self.sampling.sampled != self.sent;
        }
        self.sampling.dirty = false;
        let cos = config.kind == PredefinedConnection::ChangeOfState;
        self.sampling.next_at = if cos && self.sampling.period_ms > 0 {
            now.checked_add(self.sampling.period_ms)
        } else {
            None
        };
    }

    fn begin_send(&mut self, id: CanId, config: Production) {
        self.ack = AckState::Idle;
        self.cursor = IoFragmenter::new();
        let produced_size = config
            .mapping
            .produced
            .map_or(0, |ep| usize::from(ep.size()));
        self.pending = if produced_size > can_id::MAX_DLC {
            self.cursor.next_frame(id, self.sent.data()).ok().flatten()
        } else {
            CanFrame::new(id, self.sent.data()).ok()
        };
    }

    pub(crate) const fn pending_tx(&self) -> Option<&CanFrame> {
        self.pending.as_ref()
    }

    /// A complete production becomes observable when its final CAN frame succeeds.
    pub(crate) fn completion_run(&self) -> Option<IoRunState> {
        let frame = self.pending.as_ref()?;
        let config = self.active?;
        let produced_size = config
            .mapping
            .produced
            .map_or(0, |ep| usize::from(ep.size()));
        let last = produced_size <= can_id::MAX_DLC
            || frame.data().first().is_some_and(|h| {
                *h == fragment::IO_SINGLE_HEADER
                    || (h >> fragment::KIND_SHIFT) == fragment::KIND_LAST
            });
        last.then_some(if self.sent.len != 0 {
            IoRunState::Run
        } else {
            IoRunState::Idle
        })
    }

    pub(crate) fn tx_result(&mut self, outcome: TxOutcome, now: u64) {
        if outcome != TxOutcome::Sent {
            return;
        }
        let (Some(frame), Some(config)) = (self.pending.take(), self.active) else {
            return;
        };
        let produced_size = config
            .mapping
            .produced
            .map_or(0, |ep| usize::from(ep.size()));
        if produced_size > can_id::MAX_DLC {
            self.pending = self
                .cursor
                .next_frame(frame.id(), self.sent.data())
                .ok()
                .flatten();
        }
        // Start the remote ACK wait only after the final local CAN completion.
        if self.pending.is_none() {
            self.ack = if config.ack_suppressed || self.ack == AckState::ReceivedBeforeCompletion {
                AckState::Idle
            } else {
                AckState::Waiting {
                    sent_at: now,
                    interval_ms: self.ack_ms,
                }
            };
        }
    }

    /// Only a complete, in-bounds ACK resets the watchdog. The optional output
    /// uses the same fixed Assembly layout as explicit and other I/O accesses.
    pub(crate) fn consume_ack(
        &mut self,
        local: MacId,
        frame: &CanFrame,
        application: &mut impl ObjectDictionary,
    ) -> AckConsumeOutcome {
        if self.active.is_none_or(|config| config.ack_suppressed)
            || frame.id() != can_id::Group2Message::CosCyclicAck.can_id(local)
        {
            return AckConsumeOutcome::NotAddressed;
        }
        let size = self.ack_output.map_or(0, |ep| usize::from(ep.size()));
        let payload = if size > can_id::MAX_DLC {
            let Some(buffer) = self.ack_image.get_mut(..size) else {
                return AckConsumeOutcome::Malformed;
            };
            match self.ack_rx.receive_checked(frame, buffer) {
                IoFragmentRx::Complete(payload) => payload,
                IoFragmentRx::Progress => return AckConsumeOutcome::FragmentProgress,
                _ => return AckConsumeOutcome::FragmentError,
            }
        } else if frame.data().len() <= size {
            frame.data()
        } else {
            return AckConsumeOutcome::Malformed;
        };
        // Vol. 1 Ed. 3.37 §§3-4.5.8, 5A-31.6.1: a valid consumption counts as
        // an ACK even if its data is shorter than the application's fixed layout.
        if !payload.is_empty()
            && payload.len() == size
            && let Some(ack_out) = self.ack_output
        {
            let set = Request::set_attribute(
                class_id::ASSEMBLY,
                ack_out.instance(),
                attr::assembly::DATA,
                payload,
            );
            if application.dispatch(set, &mut []) == Ok(0) {
                application.io_data_received();
            }
        }
        self.retries = 0;
        // A CAN driver can deliver the peer's ACK shortly before reporting the final
        // successful TX callback. Preserve that ordering without retracting its mailbox.
        self.ack = if self.completion_run().is_some() {
            AckState::ReceivedBeforeCompletion
        } else {
            AckState::Idle
        };
        AckConsumeOutcome::Accepted
    }

    pub(crate) fn next_deadline(&self) -> Option<u64> {
        let config = self.active?;
        if self.pending.is_some() {
            return None;
        }
        let cos = config.kind == PredefinedConnection::ChangeOfState;
        let sample = cos.then_some(self.sampling.next_at).flatten();
        // Vol. 1 §3-4.6.1 / Vol. 3 §3-13: wake at `inhibit_until` when a pending COS
        // change is waiting solely on PIT expiry (especially with `cos_sample_period_ms == 0`).
        let inhibit = self
            .inhibit_until
            .filter(|_| cos && self.sampling.changed && self.ack == AckState::Idle);
        [
            sample,
            inhibit,
            self.ack.deadline(),
            self.heartbeat_at(config.epr),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Vol. 1 Ed. 3.37 §5A-31.3; `DeviceNet` §3-13 fixes the producing instance at 4.
    pub(crate) fn get_ack_attr(&self, attr: u16, out: &mut [u8]) -> Result<usize, CipError> {
        match attr {
            attr::ack_handler::ACK_TIMER => write_value(out, &self.ack_ms.to_le_bytes()),
            attr::ack_handler::RETRY_LIMIT => write_value(out, &[self.retry_limit]),
            attr::ack_handler::COS_PRODUCING_CONN_INST => {
                write_value(out, &connection::INSTANCE_COS_CYCLIC.to_le_bytes())
            }
            attr::ack_handler::DATA_WITH_ACK_PATH_LIST_SIZE => write_value(out, &[1]),
            attr::ack_handler::DATA_WITH_ACK_PATH_LIST => self.ack_paths(out),
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    pub(crate) fn set_ack_attr(
        &mut self,
        attr: u16,
        data: &[u8],
        out: &mut [u8],
    ) -> Result<usize, CipError> {
        match attr {
            attr::ack_handler::ACK_TIMER => {
                let ms = u16::from_le_bytes(read_fixed(data)?);
                if ms == 0 {
                    return Err(CipError::InvalidAttributeValue);
                }
                let len = write_value(out, &ms.to_le_bytes())?;
                self.ack_ms = ms;
                Ok(len)
            }
            attr::ack_handler::RETRY_LIMIT => {
                let [limit] = read_fixed(data)?;
                self.retry_limit = limit;
                self.retries = 0;
                Ok(0)
            }
            attr::ack_handler::COS_PRODUCING_CONN_INST => {
                // Vol. 1 table 5A-31.3 permits configuration only while the
                // handler is inactive. Vol. 3 §3-13 fixes the producer at 4.
                if self.active.is_some_and(|config| !config.ack_suppressed) {
                    return Err(CipError::AttributeNotSettable);
                }
                if u16::from_le_bytes(read_fixed(data)?) != connection::INSTANCE_COS_CYCLIC {
                    return Err(CipError::InvalidAttributeValue);
                }
                Ok(0)
            }
            attr::ack_handler::DATA_WITH_ACK_PATH_LIST_SIZE
            | attr::ack_handler::DATA_WITH_ACK_PATH_LIST => Err(CipError::AttributeNotSettable),
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    /// Vol. 1 Ed. 3.37 table 5A-31.3: count, receiving connection instance,
    /// path length in words, then the padded logical path to Assembly Data.
    fn ack_paths(&self, out: &mut [u8]) -> Result<usize, CipError> {
        let Some(ack_out) = self.ack_output else {
            return write_value(out, &[0]);
        };
        let mut buf = [0u8; ACK_HANDLER_SINGLE_PATH_CAP];
        let [count_byte, inst_lo, inst_hi, words_byte, path_buf @ ..] = &mut buf;
        *count_byte = 1;
        let [lo, hi] = connection::INSTANCE_COS_CYCLIC.to_le_bytes();
        *inst_lo = lo;
        *inst_hi = hi;
        let path_len =
            ObjectPath::attribute(class_id::ASSEMBLY, ack_out.instance(), attr::assembly::DATA)
                .encode_padded_epath(path_buf)?;
        let Ok(words) = u8::try_from(path_len / 2) else {
            return Err(CipError::ReplyDataTooLarge);
        };
        *words_byte = words;
        let total = 4usize
            .checked_add(path_len)
            .ok_or(CipError::ReplyDataTooLarge)?;
        let slice = buf.get(..total).ok_or(CipError::ReplyDataTooLarge)?;
        write_value(out, slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devicenet_core::{ExplicitError, protocol::service};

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
        fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
            if req.service != service::GET_ATTRIBUTE_SINGLE
                || req.path != ObjectPath::attribute(4, 42, 3)
            {
                return Err(CipError::PathDestinationUnknown.into());
            }
            self.reads += 1;
            if !self.valid {
                return Err(CipError::ResourceUnavailable.into());
            }
            let src = self
                .bytes
                .get(..out.len())
                .ok_or(CipError::ReplyDataTooLarge)?;
            out.copy_from_slice(src);
            Ok(out.len())
        }
    }

    fn local() -> MacId {
        MacId::new(9).unwrap()
    }
    fn config(kind: PredefinedConnection, size: u16) -> Production {
        Production {
            kind,
            mapping: IoMapping::new(AssemblyEndpoint::new(42, size), AssemblyEndpoint::new(7, 2)),
            epr: 100,
            pit: 0,
            ack_suppressed: false,
        }
    }
    fn frame(id: u16, data: &[u8]) -> CanFrame {
        CanFrame::from_raw(id, data).unwrap()
    }

    #[test]
    fn reachable_final_tick_does_not_trigger_an_endless_heartbeat() {
        let mut producer = CosCyclic::<16>::new();
        producer.set_sample_period_ms(0, 0);
        let mut data = Source::new();
        let kind = if cfg!(feature = "cos") {
            PredefinedConnection::ChangeOfState
        } else {
            PredefinedConnection::Cyclic
        };
        let mut cfg = config(kind, 1);
        cfg.ack_suppressed = true;
        let start = u64::MAX - u64::from(cfg.epr);
        producer.update(Some(cfg), local(), start, &mut data);
        producer.tx_result(TxOutcome::Sent, start);
        assert_eq!(producer.next_deadline(), Some(u64::MAX));
        producer.update(Some(cfg), local(), u64::MAX, &mut data);
        assert!(producer.pending_tx().is_some());
        producer.tx_result(TxOutcome::Sent, u64::MAX);
        producer.update(Some(cfg), local(), u64::MAX, &mut data);
        assert!(producer.pending_tx().is_none());
        assert_eq!(producer.next_deadline(), None);
        assert_eq!(data.reads, 2);
    }

    #[cfg(feature = "cos")]
    #[test]
    fn incomplete_ack_and_inhibit_intervals_still_block_new_data_at_clock_limit() {
        let start = u64::MAX - 1;
        for suppressed in [true, false] {
            let mut producer = CosCyclic::<16>::new();
            let mut cfg = config(PredefinedConnection::ChangeOfState, 1);
            cfg.epr = 0;
            cfg.pit = if suppressed { 2 } else { 0 };
            cfg.ack_suppressed = suppressed;
            let mut data = Source::new();
            producer.update(Some(cfg), local(), start, &mut data);
            producer.tx_result(TxOutcome::Sent, start);
            // One sample is reachable. Neither PIT nor the ACK timer is.
            assert_eq!(producer.next_deadline(), Some(u64::MAX));
            data.bytes[0] = 0x33;
            producer.update(Some(cfg), local(), u64::MAX, &mut data);
            assert_eq!(producer.next_deadline(), None);
            assert!(producer.pending_tx().is_none());
            producer.update(Some(cfg), local(), u64::MAX, &mut data);
            assert_eq!(data.reads, 2);
            if !suppressed {
                assert_eq!(
                    producer.consume_ack(local(), &frame(0x44a, &[]), &mut data),
                    AckConsumeOutcome::Accepted
                );
                producer.update(Some(cfg), local(), u64::MAX, &mut data);
                assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[0x33])));
            }
        }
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
        assert_eq!(
            producer.consume_ack(local(), &frame(0x44b, &[]), &mut data),
            AckConsumeOutcome::NotAddressed
        );
        assert_eq!(
            producer.consume_ack(local(), &frame(0x44a, &[0]), &mut data),
            AckConsumeOutcome::Malformed
        );
        assert_eq!(
            producer.consume_ack(local(), &frame(0x44a, &[]), &mut data),
            AckConsumeOutcome::Accepted
        );
        data.bytes[0] = 7;
        producer.update(Some(cfg), local(), 39, &mut data);
        assert!(producer.pending_tx().is_none());
        producer.update(Some(cfg), local(), 40, &mut data);
        assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[7, 0])));
    }

    #[cfg(feature = "cos")]
    #[test]
    fn cos_next_deadline_wakes_at_inhibit_until_when_sample_period_is_zero() {
        // Vol. 1 §3-4.6.1, Vol. 3 §3-13: dirty change during PIT window with
        // cos_sample_period_ms == 0 must schedule wakeup at inhibit_until even when EPR == 0.
        let mut producer = CosCyclic::<16>::new();
        producer.set_sample_period_ms(0, 0);
        let mut data = Source::new();
        let mut cfg = config(PredefinedConnection::ChangeOfState, 2);
        cfg.epr = 0;
        cfg.pit = 40;
        cfg.ack_suppressed = true;

        producer.update(Some(cfg), local(), 0, &mut data);
        assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[0, 0])));
        producer.tx_result(TxOutcome::Sent, 0);
        assert_eq!(producer.next_deadline(), None);

        data.bytes[0] = 9;
        producer.mark_dirty();
        producer.update(Some(cfg), local(), 10, &mut data);
        assert!(producer.pending_tx().is_none());
        assert_eq!(producer.next_deadline(), Some(40));

        producer.update(Some(cfg), local(), 40, &mut data);
        assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[9, 0])));
    }

    #[cfg(feature = "cos")]
    #[test]
    fn changing_pit_preserves_the_running_timer_and_applies_to_the_next_production() {
        // CIP Vol. 1 §3-4.5.17, including shortening, extending and disabling PIT.
        for new_pit in [0, 10, 80] {
            let mut producer = CosCyclic::<16>::new();
            producer.set_sample_period_ms(0, 0);
            let mut data = Source::new();
            let mut cfg = config(PredefinedConnection::ChangeOfState, 1);
            cfg.ack_suppressed = true;
            cfg.pit = 40;
            producer.update(Some(cfg), local(), 0, &mut data);
            producer.tx_result(TxOutcome::Sent, 0);
            cfg.pit = new_pit;
            data.bytes[0] = 1;
            producer.mark_dirty();
            producer.update(Some(cfg), local(), 10, &mut data);
            assert!(producer.pending_tx().is_none());
            assert_eq!(producer.next_deadline(), Some(40));
            producer.update(Some(cfg), local(), 40, &mut data);
            assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[1])));
            producer.tx_result(TxOutcome::Sent, 40);
            data.bytes[0] = 2;
            producer.mark_dirty();
            producer.update(Some(cfg), local(), 40, &mut data);
            if new_pit != 0 {
                let due = 40 + u64::from(new_pit);
                assert_eq!(producer.next_deadline(), Some(due));
                producer.update(Some(cfg), local(), due, &mut data);
            }
            assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[2])));
        }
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
        assert_eq!(
            producer.consume_ack(local(), &frame(0x44a, &[]), &mut data),
            AckConsumeOutcome::Accepted
        );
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

    #[cfg(feature = "cos")]
    #[test]
    fn cos_sample_period_zero_resamples_live_input_on_epr_heartbeat() {
        let mut producer = CosCyclic::<16>::new();
        producer.set_sample_period_ms(0, 0);
        let mut data = Source::new();
        let mut cfg = config(PredefinedConnection::ChangeOfState, 2);
        cfg.epr = 100;
        cfg.ack_suppressed = true;

        producer.update(Some(cfg), local(), 0, &mut data);
        assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[0, 0])));
        producer.tx_result(TxOutcome::Sent, 0);
        assert_eq!(producer.next_deadline(), Some(100));

        // Update input WITHOUT mark_dirty(); before EPR heartbeat nothing is sampled.
        data.bytes[0] = 0x42;
        data.bytes[1] = 0x99;
        producer.update(Some(cfg), local(), 99, &mut data);
        assert!(producer.pending_tx().is_none());
        assert_eq!(data.reads, 1);

        // At EPR heartbeat (100 ms), COS with period_ms == 0 must resample live input!
        producer.update(Some(cfg), local(), 100, &mut data);
        assert_eq!(data.reads, 2);
        assert_eq!(producer.pending_tx(), Some(&frame(0x349, &[0x42, 0x99])));
    }

    #[cfg(feature = "cyclic")]
    #[test]
    fn cyclic_suppressed_fragments_one_snapshot_and_signals_invalid_data() {
        // Vol. 3 Ed. 1.16 §§2-9.2, 3-13.4 and Vol. 1 Ed. 3.37 §3-4.6.1.
        let mut producer = CosCyclic::<16>::new();
        let mut data = Source::new();
        for (i, b) in (0u8..).zip(&mut data.bytes) {
            *b = i;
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
        assert_eq!(
            producer.consume_ack(local(), &frame(0x44a, &[]), &mut data),
            AckConsumeOutcome::NotAddressed
        );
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
        assert_eq!(
            producer.consume_ack(local(), &frame(0x44a, &[]), &mut data),
            AckConsumeOutcome::Accepted
        );
        producer.tx_result(TxOutcome::Sent, 100);
        assert_eq!(producer.next_deadline(), Some(200));
        assert_eq!(data.reads, 2);
    }

    #[test]
    fn ack_handler_rejects_bad_lengths_and_reports_full_timer_range() {
        // Vol. 1 Table 5A-31.3. Reject malformed writes without modifying
        // an earlier valid value. A successful limit write clears retries.
        let mut handler = CosCyclic::<16>::new();
        let mut out = [0; 2];
        for timer in [1u16, 256, u16::MAX] {
            let value = timer.to_le_bytes();
            assert_eq!(handler.set_ack_attr(1, &value, &mut out), Ok(2));
            assert_eq!(out, value);
            for (payload, error) in [
                (&[][..], CipError::NotEnoughData),
                (&[1], CipError::NotEnoughData),
                (&[1, 0, 0], CipError::TooMuchData),
                (&[0, 0], CipError::InvalidAttributeValue),
            ] {
                assert_eq!(handler.set_ack_attr(1, payload, &mut out), Err(error));
                assert_eq!(handler.get_ack_attr(1, &mut out), Ok(2));
                assert_eq!(out, value);
            }
        }
        for limit in [0, 1, 255] {
            handler.retries = 3;
            assert_eq!(handler.set_ack_attr(2, &[limit], &mut []), Ok(0));
            assert_eq!(handler.retries, 0);
            assert_eq!(handler.get_ack_attr(2, &mut out), Ok(1));
            assert_eq!(out[0], limit);
        }
        for id in [4, 5, 8] {
            assert_eq!(
                handler.get_ack_attr(id, &mut out),
                Err(CipError::AttributeNotSupported)
            );
            assert_eq!(
                handler.set_ack_attr(id, &[1], &mut out),
                Err(CipError::AttributeNotSupported)
            );
        }
        for id in [6, 7] {
            assert_eq!(
                handler.set_ack_attr(id, &[1], &mut out),
                Err(CipError::AttributeNotSettable)
            );
        }
    }

    #[test]
    fn ack_handler_validates_writes() {
        // Vol. 1 Ed. 3.37 table 5A-31.3; CIP PCTS PUB00166R27 pp. 233–234.
        let mut producer = CosCyclic::<16>::new();
        let mut out = [0; 2];
        assert_eq!(
            producer.set_ack_attr(1, &[10, 0], &mut []),
            Err(CipError::ReplyDataTooLarge)
        );
        assert_eq!(producer.get_ack_attr(1, &mut out), Ok(2));
        assert_eq!(out, [16, 0]);
        assert_eq!(
            producer.set_ack_attr(1, &[0, 0], &mut out),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(producer.set_ack_attr(1, &[10, 0], &mut out), Ok(2));
        assert_eq!(out, [10, 0]);
        assert_eq!(producer.set_ack_attr(2, &[0], &mut out), Ok(0));
        assert_eq!(producer.set_ack_attr(3, &[4, 0], &mut out), Ok(0));
        assert_eq!(
            producer.set_ack_attr(3, &[2, 0], &mut out),
            Err(CipError::InvalidAttributeValue)
        );
        let mut cfg = config(PredefinedConnection::ChangeOfState, 1);
        let mut source = Source::new();
        producer.update(Some(cfg), local(), 0, &mut source);
        assert_eq!(
            producer.set_ack_attr(3, &[4, 0], &mut out),
            Err(CipError::AttributeNotSettable)
        );
        cfg.ack_suppressed = true;
        producer.update(Some(cfg), local(), 1, &mut source);
        assert_eq!(producer.set_ack_attr(3, &[4, 0], &mut out), Ok(0));
        let mut paths = [0; 12];
        assert_eq!(producer.get_ack_attr(7, &mut paths), Ok(1));
        producer.configure_ack(Some(IoMapping::new(
            AssemblyEndpoint::new(7, 2),
            AssemblyEndpoint::new(0x1234, 4),
        )));
        producer.reset_ack_handler();
        assert_eq!(producer.get_ack_attr(7, &mut paths), Ok(12));
        assert_eq!(paths, [1, 4, 0, 4, 0x20, 4, 0x25, 0, 0x34, 0x12, 0x30, 3]);
    }
}
