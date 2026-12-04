//! Scheduler for established predefined DeviceNet I/O connections (Vol. 3 Ed. 1.16 §§3-7–3-13).
//!
//! Call [`Node::on_time`] after staging configuration or outputs on [`IoScanner`];
//! [`Node::next_deadline`] reports when a command, acknowledgement, or watchdog is due.

mod config;
use config::group2;
pub use config::{IoChannelConfig, IoError, IoFault, IoKind, IoMode, IoStatus};
use core::fmt;
use devicenet_core::{
    CanFrame, IoFragmenter, IoReassembly, MacId, Node, ReceiveBusy, TxOutcome,
    protocol::{can_id, identity_status},
};

#[derive(Clone, Copy)]
struct Image<const B: usize> {
    bytes: [u8; B],
    len: u16,
}

impl<const B: usize> Image<B> {
    const EMPTY: Self = Self {
        bytes: [0; B],
        len: 0,
    };
    fn as_slice(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
    fn store(&mut self, data: &[u8]) {
        self.bytes[..data.len()].copy_from_slice(data);
        self.len = u16::try_from(data.len()).expect("I/O image length fits u16 capacity");
    }
}

struct Receiver<const B: usize> {
    image: Image<B>,
    partial: [u8; B],
    rx: IoReassembly,
    received: bool,
}

impl<const B: usize> Receiver<B> {
    fn new() -> Self {
        Self {
            image: Image::EMPTY,
            partial: [0; B],
            rx: IoReassembly::default(),
            received: false,
        }
    }
    fn accept(&mut self, size: u16, frame: &CanFrame) -> bool {
        let size = usize::from(size);
        let data = if size > can_id::MAX_DLC {
            let Some(complete) = self.rx.receive(frame, &mut self.partial[..size]) else {
                return false;
            };
            complete
        } else {
            if frame.data().len() > size {
                return false;
            }
            frame.data()
        };
        self.image.store(data);
        self.received = true;
        true
    }
    fn latest(&self) -> Option<&[u8]> {
        self.received.then_some(self.image.as_slice())
    }
}

#[derive(Clone, Copy)]
struct ChannelFlags(u8);

impl ChannelFlags {
    const HAS_DUE: u8 = 1 << 0;
    const HAS_REPLY_BY: u8 = 1 << 1;
    const HAS_INPUT_BY: u8 = 1 << 2;
    const DIRTY: u8 = 1 << 3;
    const RETRY_PENDING: u8 = 1 << 4;
    const ACK_DUE: u8 = 1 << 5;

    const INITIAL: Self = Self(Self::HAS_DUE | Self::DIRTY);

    const fn get(self, mask: u8) -> bool {
        self.0 & mask != 0
    }

    fn set(&mut self, mask: u8, value: bool) {
        if value {
            self.0 |= mask;
        } else {
            self.0 &= !mask;
        }
    }
}

struct Channel<const B: usize, const A: usize> {
    config: IoChannelConfig,
    output: Image<B>,
    last_output: Image<B>,
    input: Receiver<B>,
    ack_input: Receiver<A>,
    ack_output: Image<A>,
    due: u64,
    inhibit_until: u64,
    reply_by: u64,
    input_by: u64,
    ack_input_size: u16,
    ack_output_size: u16,
    state: IoStatus,
    retries: u8,
    flags: ChannelFlags,
}

impl<const B: usize, const A: usize> Channel<B, A> {
    fn new(config: IoChannelConfig, now: u64) -> Self {
        let mut channel = Self {
            config,
            output: Image::EMPTY,
            last_output: Image::EMPTY,
            input: Receiver::new(),
            ack_input: Receiver::new(),
            ack_output: Image::EMPTY,
            due: now,
            inhibit_until: now,
            reply_by: 0,
            input_by: 0,
            ack_input_size: 0,
            ack_output_size: 0,
            state: IoStatus::Active,
            retries: 0,
            flags: ChannelFlags::INITIAL,
        };
        channel.watch_input(now);
        channel
    }
    fn due(&self) -> Option<u64> {
        self.flags.get(ChannelFlags::HAS_DUE).then_some(self.due)
    }
    fn reply_by(&self) -> Option<u64> {
        self.flags
            .get(ChannelFlags::HAS_REPLY_BY)
            .then_some(self.reply_by)
    }
    fn input_by(&self) -> Option<u64> {
        self.flags
            .get(ChannelFlags::HAS_INPUT_BY)
            .then_some(self.input_by)
    }
    fn watch_input(&mut self, now: u64) {
        if self.config.mode.triggered() && self.config.input_watchdog_ms != 0 {
            self.input_by = now.saturating_add(u64::from(self.config.input_watchdog_ms));
            self.flags.set(ChannelFlags::HAS_INPUT_BY, true);
        } else {
            self.flags.set(ChannelFlags::HAS_INPUT_BY, false);
        }
    }
    fn work_at(&self, now: u64) -> Option<u64> {
        if self.state != IoStatus::Active {
            return None;
        }
        if self.flags.get(ChannelFlags::ACK_DUE) || self.flags.get(ChannelFlags::RETRY_PENDING) {
            return Some(now);
        }
        if !self.config.mode.produces() || self.flags.get(ChannelFlags::HAS_REPLY_BY) {
            return None;
        }
        if self.flags.get(ChannelFlags::DIRTY)
            && matches!(self.config.mode, IoMode::ChangeOfState { .. })
        {
            return Some(
                self.due()
                    .map_or(self.inhibit_until, |period| period.min(self.inhibit_until)),
            );
        }
        self.due()
    }
    fn expire(&mut self, now: u64) {
        if self.state != IoStatus::Active {
            return;
        }
        if self.flags.get(ChannelFlags::HAS_INPUT_BY) && self.input_by <= now {
            self.state = IoStatus::TimedOut(IoFault::InputTimeout);
        } else if self.flags.get(ChannelFlags::HAS_REPLY_BY) && self.reply_by <= now {
            self.flags.set(ChannelFlags::HAS_REPLY_BY, false);
            if self.config.mode.triggered() {
                self.ack_input.rx.reset();
            } else {
                self.input.rx.reset();
            }
            if self.config.mode.acknowledged() && self.retries < self.config.ack_retries {
                self.retries += 1;
                self.flags.set(ChannelFlags::RETRY_PENDING, true);
            } else {
                self.state = IoStatus::TimedOut(IoFault::ResponseTimeout);
            }
        }
    }
}

struct Transmission<const B: usize> {
    slot: usize,
    /// MAC IDs addressed by this frozen shared or unicast production.
    members: u64,
    ack: bool,
    retry: bool,
    late_ack: bool,
    frame: CanFrame,
    image: Image<B>,
    fragments: Option<IoFragmenter>,
}

/// Fixed-capacity scheduler for established predefined DeviceNet I/O connections.
///
/// `C` counts channels rather than devices (one device can own several channels),
/// `IO_CAP` bounds each direction's application payload in bytes, and `ACK_CAP`
/// independently reserves optional COS/Cyclic ACK path storage (default `0`).
pub struct IoScanner<const C: usize, const IO_CAP: usize = 16, const ACK_CAP: usize = 0> {
    local: MacId,
    channels: [Option<Channel<IO_CAP, ACK_CAP>>; C],
    now: u64,
    cursor: usize,
    tx: Option<Transmission<IO_CAP>>,
    strobe_bits: u64,
    strobe_idle: bool,
}

impl<const C: usize, const IO_CAP: usize, const ACK_CAP: usize> fmt::Debug
    for IoScanner<C, IO_CAP, ACK_CAP>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let attached = self.channels.iter().flatten().count();
        f.debug_struct("IoScanner")
            .field("local", &self.local)
            .field("now", &self.now)
            .field("attached_channels", &attached)
            .field("tx_in_flight", &self.tx.is_some())
            .field("strobe_idle", &self.strobe_idle)
            .finish_non_exhaustive()
    }
}

impl<const C: usize, const IO_CAP: usize, const ACK_CAP: usize> IoScanner<C, IO_CAP, ACK_CAP> {
    pub(crate) fn set_empty_address(&mut self, local: MacId) {
        self.local = local;
    }

    /// Create an empty predefined I/O scheduler bound to `local`.
    ///
    /// Enforces `IO_CAP <= u16::MAX` and `ACK_CAP <= u16::MAX` at compile time.
    #[must_use]
    pub const fn new(local: MacId) -> Self {
        const {
            assert!(
                IO_CAP <= u16::MAX as usize,
                "IoScanner I/O capacity IO_CAP must be <= 65535"
            );
            assert!(
                ACK_CAP <= u16::MAX as usize,
                "IoScanner ACK capacity ACK_CAP must be <= 65535"
            );
        }
        Self {
            local,
            channels: [const { None }; C],
            now: 0,
            cursor: 0,
            tx: None,
            strobe_bits: 0,
            strobe_idle: true,
        }
    }

    /// Attach an established predefined I/O channel to the scheduler.
    ///
    /// The caller must have confirmed allocation and establishment of each instance,
    /// including EPR and (for multicast) the consumed CAN identifier. Attach the device
    /// providing a multicast group's address before other members.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::InvalidConfig`] if `cfg` fails validation or lacks its
    /// multicast anchor, [`IoError::Conflict`] if `cfg` overlaps an existing
    /// channel, or [`IoError::Full`] if all `C` slots are occupied.
    pub fn attach_established(&mut self, cfg: IoChannelConfig) -> Result<(), IoError> {
        if !cfg.valid::<IO_CAP>(self.local) {
            return Err(IoError::InvalidConfig);
        }
        let mut incoming = Channel::new(cfg, self.now);
        let mut group_anchor = match cfg.mode {
            IoMode::MulticastPoll { group } => group == self.local || group == cfg.remote,
            _ => true,
        };
        for channel in self.channels.iter().flatten() {
            let existing = channel.config;
            if cfg.conflicts(existing) {
                return Err(IoError::Conflict);
            }
            if cfg.mode.shared() && existing.mode == cfg.mode {
                incoming.output = channel.output;
                if let IoMode::MulticastPoll { group } = cfg.mode {
                    group_anchor |= existing.remote == group;
                }
            }
        }
        if !group_anchor {
            return Err(IoError::InvalidConfig);
        }
        *self
            .channels
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(IoError::Full)? = Some(incoming);
        Ok(())
    }

    fn index(&self, remote: MacId, kind: IoKind) -> Result<usize, IoError> {
        self.channels
            .iter()
            .position(|s| {
                s.as_ref()
                    .is_some_and(|c| c.config.remote == remote && c.config.mode.kind() == kind)
            })
            .ok_or(IoError::Unknown)
    }

    /// Detach an established channel and release its slot.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Unknown`] if `(remote, kind)` is not attached,
    /// [`IoError::Busy`] if a transmission targeting this channel is in flight,
    /// or [`IoError::Conflict`] if other multicast members still depend on this anchor.
    pub fn detach(&mut self, remote: MacId, kind: IoKind) -> Result<(), IoError> {
        let index = self.index(remote, kind)?;
        if self.transmitting_to(index) {
            return Err(IoError::Busy);
        }
        if kind == IoKind::MulticastPoll
            && self.channels.iter().flatten().any(|c| {
                c.config.remote != remote
                    && c.config.mode == IoMode::MulticastPoll { group: remote }
            })
        {
            return Err(IoError::Conflict);
        }
        if kind == IoKind::BitStrobe {
            self.strobe_bits &= !(1u64 << remote.get());
        }
        self.channels[index] = None;
        Ok(())
    }

    /// Rearm a suspended or timed-out channel using its most recently staged output.
    ///
    /// Call only after re-establishing the remote connection and draining old driver traffic.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Unknown`] if not attached, [`IoError::Busy`] if a
    /// transmission targeting it is in flight, or [`IoError::Conflict`] if the
    /// channel is already active.
    pub fn resume_established(&mut self, remote: MacId, kind: IoKind) -> Result<(), IoError> {
        let i = self.index(remote, kind)?;
        if self.transmitting_to(i) {
            return Err(IoError::Busy);
        }
        let Some(channel) = self.channels[i].as_mut() else {
            return Err(IoError::Unknown);
        };
        if channel.state == IoStatus::Active {
            return Err(IoError::Conflict);
        }
        let output = channel.output;
        let ack = (
            channel.ack_input_size,
            channel.ack_output_size,
            channel.ack_output,
        );
        *channel = Channel::new(channel.config, self.now);
        channel.output = output;
        (
            channel.ack_input_size,
            channel.ack_output_size,
            channel.ack_output,
        ) = ack;
        Ok(())
    }

    /// Stop all I/O producers targeting a disconnected remote peer.
    ///
    /// A frame already owned by the driver keeps its identity until completion; other
    /// channels retain their mailboxes, timers, and buffered data.
    pub fn suspend_remote(&mut self, remote: MacId) {
        for ch in self
            .channels
            .iter_mut()
            .flatten()
            .filter(|c| c.config.remote == remote)
        {
            ch.state = IoStatus::Suspended;
        }
    }

    fn transmitting_to(&self, index: usize) -> bool {
        let Some(tx) = &self.tx else {
            return false;
        };
        let (Some(ch), Some(active)) = (&self.channels[index], &self.channels[tx.slot]) else {
            return false;
        };
        active.config.mode == ch.config.mode && tx.members & (1u64 << ch.config.remote.get()) != 0
    }

    /// Stage the next output image for `(remote, kind)`.
    ///
    /// Strobe accepts one logical bit (`[0]` or `[1]`); empty sets idle for
    /// the entire strobe group. Multicast output is shared by every group member.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Unknown`] if not attached, [`IoError::InvalidConfig`]
    /// for input-only channels, or [`IoError::InvalidSize`] if `data` violates
    /// the channel's configured output size or strobe bit encoding.
    pub fn write_output(
        &mut self,
        remote: MacId,
        kind: IoKind,
        data: &[u8],
    ) -> Result<(), IoError> {
        let i = self.index(remote, kind)?;
        let Some(cfg) = self.channels[i].as_ref().map(|ch| ch.config) else {
            return Err(IoError::Unknown);
        };
        if !cfg.mode.produces() {
            return Err(IoError::InvalidConfig);
        }
        if kind == IoKind::BitStrobe {
            let mask = 1u64 << remote.get();
            match data {
                [] => self.strobe_idle = true,
                [bit @ (0 | 1)] => {
                    self.strobe_idle = false;
                    self.strobe_bits =
                        (self.strobe_bits & !mask) | (u64::from(*bit) << remote.get());
                }
                _ => return Err(IoError::InvalidSize),
            }
            return Ok(());
        }
        if data.len() > usize::from(cfg.output_size) {
            return Err(IoError::InvalidSize);
        }
        for ch in self.channels.iter_mut().flatten().filter(|ch| {
            ch.config.mode == cfg.mode && (cfg.mode.shared() || ch.config.remote == remote)
        }) {
            if ch.output.as_slice() != data {
                ch.output.store(data);
                ch.flags.set(ChannelFlags::DIRTY, true);
            }
        }
        Ok(())
    }

    /// Return the latest received input payload for `(remote, kind)`, if any.
    #[must_use]
    pub fn input(&self, remote: MacId, kind: IoKind) -> Option<&[u8]> {
        let ch = self.channels[self.index(remote, kind).ok()?].as_ref()?;
        ch.input.latest()
    }

    /// Configure non-default COS/Cyclic ACK payload sizes before driving this channel (Vol. 3 §3-13.3/.5).
    ///
    /// The optional third const parameter `ACK_CAP` bounds ACK storage.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Unknown`] if not attached, [`IoError::InvalidSize`]
    /// if `produced` or `consumed` exceeds buffer capacities, [`IoError::InvalidConfig`]
    /// if the channel is unacknowledged, or [`IoError::Busy`] if traffic has started.
    pub fn configure_ack_sizes(
        &mut self,
        remote: MacId,
        kind: IoKind,
        produced: u16,
        consumed: u16,
    ) -> Result<(), IoError> {
        let i = self.index(remote, kind)?;
        if usize::from(produced) > ACK_CAP.min(IO_CAP) || usize::from(consumed) > ACK_CAP {
            return Err(IoError::InvalidSize);
        }
        if self.transmitting_to(i) {
            return Err(IoError::Busy);
        }
        let Some(ch) = self.channels[i].as_mut() else {
            return Err(IoError::Unknown);
        };
        if !ch.config.mode.acknowledged() {
            return Err(IoError::InvalidConfig);
        }
        if ch.flags.get(ChannelFlags::HAS_REPLY_BY)
            || ch.flags.get(ChannelFlags::RETRY_PENDING)
            || ch.flags.get(ChannelFlags::ACK_DUE)
            || ch.input.received
            || ch.ack_input.received
        {
            return Err(IoError::Busy);
        }
        ch.ack_output_size = produced;
        ch.ack_input_size = consumed;
        ch.ack_output = Image::EMPTY;
        Ok(())
    }

    /// Stage the outgoing acknowledgement payload for an acknowledged COS/Cyclic channel.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Unknown`] if not attached, [`IoError::InvalidConfig`]
    /// if unacknowledged, or [`IoError::InvalidSize`] if `data` exceeds the
    /// configured produced ACK size.
    pub fn write_ack(&mut self, remote: MacId, kind: IoKind, data: &[u8]) -> Result<(), IoError> {
        let i = self.index(remote, kind)?;
        let Some(ch) = self.channels[i].as_mut() else {
            return Err(IoError::Unknown);
        };
        if !ch.config.mode.acknowledged() {
            return Err(IoError::InvalidConfig);
        }
        if data.len() > usize::from(ch.ack_output_size) {
            return Err(IoError::InvalidSize);
        }
        ch.ack_output.store(data);
        Ok(())
    }

    /// Return the latest received ACK payload for `(remote, kind)`, if any.
    #[must_use]
    pub fn ack_input(&self, remote: MacId, kind: IoKind) -> Option<&[u8]> {
        self.channels[self.index(remote, kind).ok()?]
            .as_ref()?
            .ack_input
            .latest()
    }

    /// Return the current lifecycle status for `(remote, kind)`, if attached.
    #[must_use]
    pub fn status(&self, remote: MacId, kind: IoKind) -> Option<IoStatus> {
        Some(
            self.channels[self.index(remote, kind).ok()?]
                .as_ref()?
                .state,
        )
    }

    /// Identity Object extended status, CIP Vol. 1 Ed. 3.37 table 5A-2.6.
    pub(crate) fn extended_status(&self) -> u16 {
        let mut established = false;
        let mut active_data = false;
        for ch in self.channels.iter().flatten() {
            if ch.state != IoStatus::Active {
                return identity_status::EXT_IO_FAULT;
            }
            established = true;
            active_data |= !ch.last_output.as_slice().is_empty()
                || ch.input.latest().is_some_and(|value| !value.is_empty());
        }
        if active_data {
            identity_status::EXT_IO_RUN
        } else if established {
            identity_status::EXT_IO_IDLE
        } else {
            identity_status::EXT_NO_IO
        }
    }

    /// Withdraw driver-owned frames before dropping an admitted link.
    pub fn link_lost(&mut self) {
        self.tx = None;
        self.channels = [const { None }; C];
        self.strobe_bits = 0;
        self.strobe_idle = true;
    }

    fn work_at(&self, ch: &Channel<IO_CAP, ACK_CAP>) -> Option<u64> {
        let t = ch.work_at(self.now)?;
        if ch.config.mode.shared()
            && self.channels.iter().flatten().any(|other| {
                other.config.mode == ch.config.mode
                    && other.state == IoStatus::Active
                    && other.flags.get(ChannelFlags::HAS_REPLY_BY)
            })
        {
            return None;
        }
        Some(t)
    }

    fn schedule(&mut self) {
        if self.tx.is_some() {
            return;
        }
        for offset in 0..C {
            let i = (self.cursor + offset) % C;
            if self.channels[i]
                .as_ref()
                .is_some_and(|ch| self.work_at(ch).is_some_and(|t| t <= self.now))
            {
                self.start(i);
                self.cursor = (i + 1) % C;
                break;
            }
        }
    }

    fn start(&mut self, i: usize) {
        let Some(ch) = self.channels[i].as_mut() else {
            return;
        };
        let cfg = ch.config;
        let mut members = 1u64 << cfg.remote.get();
        if ch.flags.get(ChannelFlags::ACK_DUE) {
            ch.flags.set(ChannelFlags::ACK_DUE, false);
            let mut image = Image::EMPTY;
            image.store(ch.ack_output.as_slice());
            let (frame, fragments) = begin_image(
                group2(cfg.remote, can_id::GROUP2_MSG_COS_ACK),
                ch.ack_output_size,
                image.as_slice(),
            );
            self.tx = Some(Transmission {
                slot: i,
                members,
                ack: true,
                retry: false,
                late_ack: false,
                frame,
                image,
                fragments,
            });
            return;
        }
        let retry = ch.flags.get(ChannelFlags::RETRY_PENDING);
        let image = if retry {
            ch.flags.set(ChannelFlags::RETRY_PENDING, false);
            ch.last_output
        } else {
            ch.flags.set(ChannelFlags::DIRTY, false);
            ch.retries = 0;
            ch.output
        };
        if cfg.mode.shared() {
            for other in self
                .channels
                .iter_mut()
                .flatten()
                .filter(|c| c.config.mode == cfg.mode && c.state == IoStatus::Active)
            {
                members |= 1u64 << other.config.remote.get();
                other.flags.set(ChannelFlags::DIRTY, false);
            }
        }
        let id = cfg.command_id(self.local);
        let (frame, fragments) = if cfg.mode == IoMode::BitStrobe {
            let bits = self.strobe_bits.to_le_bytes();
            (
                CanFrame::new(id, if self.strobe_idle { &[] } else { &bits })
                    .expect("bit-strobe CAN frame has standard ID and <= 8 bytes"),
                None,
            )
        } else {
            begin_image(id, cfg.output_size, image.as_slice())
        };
        self.tx = Some(Transmission {
            slot: i,
            members,
            ack: false,
            retry,
            late_ack: false,
            frame,
            image,
            fragments,
        });
    }
}

fn begin_image(id: u16, size: u16, data: &[u8]) -> (CanFrame, Option<IoFragmenter>) {
    if usize::from(size) > can_id::MAX_DLC {
        let mut cursor = IoFragmenter::new();
        (
            cursor
                .next_frame(id, data)
                .ok()
                .flatten()
                .expect("multi-frame I/O image produces initial CAN frame"),
            Some(cursor),
        )
    } else {
        (
            CanFrame::new(id, data).expect("single-frame I/O image has standard ID and <= 8 bytes"),
            None,
        )
    }
}

impl<const C: usize, const IO_CAP: usize, const ACK_CAP: usize> Node
    for IoScanner<C, IO_CAP, ACK_CAP>
{
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        for (index, slot) in self.channels.iter_mut().enumerate() {
            let Some(ch) = slot else {
                continue;
            };
            if ch.state != IoStatus::Active {
                continue;
            }
            let cfg = ch.config;
            if cfg.mode.acknowledged()
                && cfg.mode.produces()
                && frame.id()
                    == devicenet_core::protocol::can_id::GROUP1_POLL_BASE
                        | u16::from(cfg.remote.get())
            {
                let retry_in_driver = self
                    .tx
                    .as_ref()
                    .is_some_and(|tx| tx.slot == index && tx.retry);
                if (ch.flags.get(ChannelFlags::HAS_REPLY_BY)
                    || ch.flags.get(ChannelFlags::RETRY_PENDING)
                    || retry_in_driver)
                    && ch.ack_input.accept(ch.ack_input_size, frame)
                {
                    ch.flags.set(ChannelFlags::HAS_REPLY_BY, false);
                    ch.flags.set(ChannelFlags::RETRY_PENDING, false);
                    if let Some(tx) = &mut self.tx
                        && tx.slot == index
                        && tx.retry
                    {
                        tx.late_ack = true;
                    }
                }
                break;
            }
            if frame.id() != cfg.input_id()
                || (!cfg.mode.triggered() && !ch.flags.get(ChannelFlags::HAS_REPLY_BY))
            {
                continue;
            }
            if ch.input.accept(ch.config.input_size, frame) {
                ch.watch_input(self.now);
                if cfg.mode.triggered() {
                    if cfg.mode.acknowledged() {
                        ch.flags.set(ChannelFlags::ACK_DUE, true);
                    }
                } else {
                    ch.flags.set(ChannelFlags::HAS_REPLY_BY, false);
                }
            }
            break;
        }
        self.schedule();
        Ok(())
    }

    fn on_time(&mut self, now: u64) {
        self.now = self.now.max(now);
        for ch in self.channels.iter_mut().flatten() {
            ch.expire(self.now);
        }
        self.schedule();
    }

    fn next_deadline(&self) -> Option<u64> {
        self.channels
            .iter()
            .flatten()
            .filter(|c| c.state == IoStatus::Active)
            .flat_map(|c| {
                [
                    c.reply_by(),
                    c.input_by(),
                    if self.tx.is_none() {
                        self.work_at(c)
                    } else {
                        None
                    },
                ]
            })
            .flatten()
            .min()
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        Some(&self.tx.as_ref()?.frame)
    }

    fn tx_result(&mut self, outcome: TxOutcome) {
        if outcome != TxOutcome::Sent {
            return;
        }
        let Some(mut tx) = self.tx.take() else {
            return;
        };
        // The in-flight frame remains owned by the CAN driver even when its
        // peer is suspended. Only continue a series with surviving recipients.
        let Some(ch) = self.channels[tx.slot].as_ref() else {
            self.schedule();
            return;
        };
        let mode = ch.config.mode;
        let active = self.channels.iter().flatten().any(|ch| {
            ch.config.mode == mode
                && ch.state == IoStatus::Active
                && tx.members & (1u64 << ch.config.remote.get()) != 0
        });
        if active
            && let Some(cursor) = &mut tx.fragments
            && let Ok(Some(frame)) = cursor.next_frame(tx.frame.id(), tx.image.as_slice())
        {
            tx.frame = frame;
            self.tx = Some(tx);
            return;
        }
        if !tx.ack {
            for ch in self.channels.iter_mut().flatten().filter(|ch| {
                ch.config.mode == mode
                    && ch.state == IoStatus::Active
                    && tx.members & (1u64 << ch.config.remote.get()) != 0
            }) {
                ch.last_output = tx.image;
                ch.inhibit_until = self.now.saturating_add(u64::from(ch.config.inhibit_ms));
                if ch.config.interval_ms != 0 {
                    ch.due = self.now.saturating_add(u64::from(ch.config.interval_ms));
                    ch.flags.set(ChannelFlags::HAS_DUE, true);
                } else {
                    ch.flags.set(ChannelFlags::HAS_DUE, false);
                }
                if (!mode.triggered() || mode.acknowledged()) && !tx.late_ack {
                    ch.reply_by = self
                        .now
                        .saturating_add(u64::from(ch.config.reply_timeout_ms));
                    ch.flags.set(ChannelFlags::HAS_REPLY_BY, true);
                }
            }
        }
        self.schedule();
    }
}
