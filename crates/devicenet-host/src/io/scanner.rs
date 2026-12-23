//! Fixed-capacity predefined `DeviceNet` I/O scheduler (Vol. 3 Ed. 1.16 §§3-7–3-13).

use super::channel::{Channel, ChannelFlags, Image};
use super::config::{AckSizes, IoChannelConfig, IoError, IoKind, IoMode, IoStatus, StrobeOutput};
use super::routes::Routes;
use crate::ZeroSlot;
use core::fmt;
use devicenet_core::protocol::{
    IdentityExtStatus,
    can_id::{self, Group1Message, Group2Message},
};
use devicenet_core::{
    CanFrame, CanId, IoFragmenter, MacId, Node, PendingTx, ReceiveBusy, TxCompletion, TxOutcome,
    TxToken,
};

const ZERO_CAN_ID: CanId = CanId::new(0).expect("CAN ID 0 is valid");

#[derive(Clone, Copy, Eq, PartialEq)]
enum TxKind {
    Data,
    Heartbeat,
    Retry { late_ack: bool },
    Ack,
}

/// A managed scanner also addresses reserved slots before activation.
#[derive(Clone, Copy, Eq, PartialEq)]
enum ChannelAccess {
    Attached,
    Configured,
}

struct Transmission<const B: usize> {
    slot: usize,
    /// MAC IDs addressed by this frozen shared or unicast production.
    members: u64,
    kind: TxKind,
    frame: CanFrame,
    image: Image<B>,
    fragments: Option<IoFragmenter>,
}

impl<const B: usize> Transmission<B> {
    const EMPTY: Self = Self {
        slot: 0,
        members: 0,
        kind: TxKind::Ack,
        frame: CanFrame::from_array(ZERO_CAN_ID, []),
        image: Image::EMPTY,
        fragments: None,
    };

    const fn is_retry(&self) -> bool {
        matches!(self.kind, TxKind::Retry { .. })
    }
}

/// Fixed-capacity scheduler for established predefined `DeviceNet` I/O connections.
///
/// `C` counts channels rather than devices (one device can own several channels),
/// `IO_CAP` bounds each direction's application payload in bytes, and `ACK_CAP`
/// independently reserves optional COS/Cyclic ACK path storage (default `0`).
/// A 64-byte MAC index plus four bytes per channel route responses to their
/// slots. Staging and suspension preserve these routes until detachment.
pub struct IoScanner<const C: usize, const IO_CAP: usize = 16, const ACK_CAP: usize = 0> {
    local: MacId,
    channels: [ZeroSlot<Channel<IO_CAP, ACK_CAP>>; C],
    routes: Routes<C>,
    schedule_pending: bool,
    now: u64,
    cursor: usize,
    tx: Option<Transmission<IO_CAP>>,
    tx_token: TxToken,
    strobe_bits: u64,
    strobe_idle: bool,
}

impl<const C: usize, const IO_CAP: usize, const ACK_CAP: usize> fmt::Debug
    for IoScanner<C, IO_CAP, ACK_CAP>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let attached = self.len();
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
    const EMPTY_CHANNELS: [ZeroSlot<Channel<IO_CAP, ACK_CAP>>; C] = [const { ZeroSlot::Empty }; C];

    pub(crate) const EMPTY: Self = {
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
            local: super::channel::ZERO_MAC,
            channels: Self::EMPTY_CHANNELS,
            routes: Routes::EMPTY,
            schedule_pending: false,
            now: 0,
            cursor: 0,
            tx: None,
            tx_token: TxToken::from_raw(0),
            strobe_bits: 0,
            strobe_idle: true,
        }
    };

    pub(crate) const fn set_empty_address(&mut self, local: MacId) {
        self.local = local;
    }

    /// Creates an empty predefined I/O scheduler bound to `local`.
    ///
    /// Enforces `IO_CAP <= u16::MAX` and `ACK_CAP <= u16::MAX` at compile time.
    #[inline]
    #[must_use]
    pub const fn new(local: MacId) -> Self {
        let mut io = Self::EMPTY;
        io.local = local;
        io
    }

    /// Returns the local controller MAC ID.
    #[must_use]
    pub const fn local_mac(&self) -> MacId {
        self.local
    }

    /// Returns the number of currently attached I/O channels.
    #[must_use]
    pub fn len(&self) -> usize {
        self.channels
            .iter()
            .filter_map(ZeroSlot::as_ref)
            .filter(|c| !c.flags.get(ChannelFlags::STAGED))
            .count()
    }

    /// Returns `true` when no I/O channels are attached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.channels
            .iter()
            .filter_map(ZeroSlot::as_ref)
            .all(|c| c.flags.get(ChannelFlags::STAGED))
    }

    /// Attaches an established predefined I/O channel to the scheduler.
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
        if !cfg.is_valid::<IO_CAP>(self.local) {
            return Err(IoError::InvalidConfig);
        }
        let mut group_anchor = match cfg.mode {
            IoMode::MulticastPoll { group } => group == self.local || group == cfg.remote,
            _ => true,
        };
        let mut shared_peer_idx = None;
        for (idx, channel) in self.channels.iter().enumerate() {
            let Some(channel) = channel
                .as_ref()
                .filter(|c| !c.flags.get(ChannelFlags::STAGED))
            else {
                continue;
            };
            let existing = channel.config;
            if cfg.conflicts(existing) {
                return Err(IoError::Conflict);
            }
            if cfg.mode.is_shared() && existing.mode == cfg.mode {
                shared_peer_idx = Some(idx);
                if let IoMode::MulticastPoll { group } = cfg.mode {
                    group_anchor |= existing.remote == group;
                }
            }
        }
        if !group_anchor {
            return Err(IoError::InvalidConfig);
        }
        let now = self.now;
        let (free_idx, slot) = self.reserve(cfg)?;
        Channel::insert_in_place(slot, cfg, now);
        self.schedule_pending = true;
        if let Some(peer_idx) = shared_peer_idx
            && peer_idx != free_idx
        {
            self.copy_shared_output(peer_idx, free_idx);
        }
        Ok(())
    }

    // Validate conflicts and anchors before reserving anything. Both staged
    // and standalone channels use the same index throughout their lifetime.
    fn reserve(
        &mut self,
        cfg: IoChannelConfig,
    ) -> Result<(usize, &mut ZeroSlot<Channel<IO_CAP, ACK_CAP>>), IoError> {
        let (index, slot) = self
            .channels
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.is_empty())
            .ok_or(IoError::Full)?;
        self.routes.insert(cfg, index)?;
        Ok((index, slot))
    }

    fn copy_shared_output(&mut self, src_idx: usize, dst_idx: usize) {
        if let Ok([src, dst]) = self.channels.get_disjoint_mut([src_idx, dst_idx])
            && let (Some(src), Some(dst)) = (src.as_ref(), dst.as_mut())
        {
            dst.output.copy_from(&src.output);
        }
    }

    /// All configured channels, including staged or suspended peers. Allocation,
    /// connection writes and scheduling use this same order and configuration.
    pub(crate) fn configurations(&self) -> impl Iterator<Item = &IoChannelConfig> {
        self.channels
            .iter()
            .filter_map(ZeroSlot::as_ref)
            .map(|ch| &ch.config)
    }

    pub(crate) fn config_ref(&self, index: usize) -> Option<&IoChannelConfig> {
        Some(&self.channels.get(index)?.as_ref()?.config)
    }

    /// Copy only the configuration before mutating the scheduler in an indexed loop.
    pub(crate) fn configuration_at(&self, index: usize) -> Option<IoChannelConfig> {
        self.config_ref(index).copied()
    }

    pub(crate) fn indices_for(
        &self,
        remote: MacId,
    ) -> impl Iterator<Item = usize> + use<C, IO_CAP, ACK_CAP> {
        self.routes.ports(remote).ordered()
    }

    pub(crate) fn has_timed_out_io(&self, remote: MacId) -> bool {
        self.routes
            .ports(remote)
            .indices()
            .filter_map(|i| self.channels.get(i)?.as_ref())
            .any(|ch| matches!(ch.state, IoStatus::TimedOut(_)))
    }

    pub(crate) fn stage_channel(&mut self, cfg: IoChannelConfig) -> Result<(), IoError> {
        if !cfg.is_valid::<IO_CAP>(self.local) {
            return Err(IoError::InvalidConfig);
        }
        if self.configurations().any(|old| old.conflicts(cfg)) {
            return Err(IoError::Conflict);
        }
        let (_, slot) = self.reserve(cfg)?;
        Channel::insert_staged(slot, cfg);
        Ok(())
    }

    pub(crate) fn configure_staged_ack_sizes(
        &mut self,
        remote: MacId,
        kind: IoKind,
        sizes: AckSizes,
    ) -> Result<(), IoError> {
        self.set_ack_sizes(remote, kind, sizes, ChannelAccess::Configured)
    }

    /// Activate a managed slot in place. A resumed peer reuses its image and
    /// ACK sizes. Only a newly staged member needs the group's shared output.
    pub(crate) fn activate_channel(&mut self, idx: usize) -> Result<(), IoError> {
        let Some(ch) = self.channels.get(idx).and_then(ZeroSlot::as_ref) else {
            return Err(IoError::Unknown);
        };
        if !ch.flags.get(ChannelFlags::STAGED) {
            return if ch.state == IoStatus::Active {
                Ok(())
            } else {
                self.resume_at(idx)
            };
        }
        let cfg = ch.config;
        let already_dirty = ch.flags.get(ChannelFlags::DIRTY);
        let shared_peer_idx = if cfg.mode.is_shared() && !already_dirty {
            self.channels.iter().enumerate().find_map(|(i, slot)| {
                let other = slot.as_ref()?;
                (i != idx
                    && !other.flags.get(ChannelFlags::STAGED)
                    && other.config.mode == cfg.mode)
                    .then_some(i)
            })
        } else {
            None
        };
        if let Some(peer_idx) = shared_peer_idx {
            self.copy_shared_output(peer_idx, idx);
        }
        if let Some(ch) = self.channels.get_mut(idx).and_then(ZeroSlot::as_mut) {
            ch.reset_for_resume(self.now);
            self.schedule_pending = true;
        }
        Ok(())
    }

    /// Release all channels belonging to a peer, keeping in-flight or
    /// depended-on slots until a later progress pass can reclaim them.
    pub(crate) fn remove_channels(&mut self, remote: MacId) -> bool {
        let mut complete = true;
        for index in self.routes.ports(remote).indices() {
            if let Some(cfg) = self.configuration_at(index)
                && self.detach_at(index, cfg).is_err()
            {
                complete = false;
            }
        }
        complete
    }

    pub(crate) fn suspend_all_to_staged(&mut self) {
        self.tx = None;
        self.tx_token = self.tx_token.next();
        self.strobe_bits = 0;
        self.strobe_idle = true;
        self.schedule_pending = false;
        for ch in self.channels.iter_mut().filter_map(ZeroSlot::as_mut) {
            ch.reset_to_staged();
        }
    }

    fn index(&self, remote: MacId, kind: IoKind, access: ChannelAccess) -> Result<usize, IoError> {
        let index = self.routes.channel(remote, kind).ok_or(IoError::Unknown)?;
        // COS and Cyclic occupy the same port, but are distinct API keys.
        let ch = self
            .channels
            .get(index)
            .and_then(ZeroSlot::as_ref)
            .ok_or(IoError::Unknown)?;
        if ch.config.mode.kind() != kind
            || (access == ChannelAccess::Attached && ch.flags.get(ChannelFlags::STAGED))
        {
            return Err(IoError::Unknown);
        }
        Ok(index)
    }

    /// Detaches an established channel and releases its slot.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Unknown`] if `(remote, kind)` is not attached,
    /// [`IoError::Busy`] if a transmission targeting this channel is in flight,
    /// or [`IoError::Conflict`] if other multicast members still depend on this anchor.
    pub fn detach(&mut self, remote: MacId, kind: IoKind) -> Result<(), IoError> {
        let index = self.index(remote, kind, ChannelAccess::Attached)?;
        let cfg = self.configuration_at(index).ok_or(IoError::Unknown)?;
        self.detach_at(index, cfg)
    }

    fn detach_at(&mut self, index: usize, cfg: IoChannelConfig) -> Result<(), IoError> {
        let remote = cfg.remote;
        if self.transmitting_to(index) {
            return Err(IoError::Busy);
        }
        if cfg.mode.kind() == IoKind::MulticastPoll
            && self.channels.iter().filter_map(ZeroSlot::as_ref).any(|c| {
                !c.flags.get(ChannelFlags::STAGED)
                    && c.config.remote != remote
                    && c.config.mode == IoMode::MulticastPoll { group: remote }
            })
        {
            return Err(IoError::Conflict);
        }
        if cfg.mode.kind() == IoKind::BitStrobe {
            self.strobe_bits &= !(1u64 << remote.get());
        }
        if let Some(slot) = self.channels.get_mut(index) {
            self.routes.remove(cfg);
            slot.clear();
            self.schedule_pending = true;
        }
        Ok(())
    }

    /// Rearm a suspended or timed-out channel using its most recently staged output and ACK payload.
    ///
    /// Call only after re-establishing the remote connection and draining old driver traffic.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Unknown`] if not attached, [`IoError::Busy`] if a
    /// transmission targeting it is in flight, or [`IoError::Conflict`] if the
    /// channel is already active.
    pub fn resume_established(&mut self, remote: MacId, kind: IoKind) -> Result<(), IoError> {
        let i = self.index(remote, kind, ChannelAccess::Attached)?;
        self.resume_at(i)
    }

    fn resume_at(&mut self, i: usize) -> Result<(), IoError> {
        if self.transmitting_to(i) {
            return Err(IoError::Busy);
        }
        let Some(channel) = self.channels.get_mut(i).and_then(ZeroSlot::as_mut) else {
            return Err(IoError::Unknown);
        };
        if channel.state == IoStatus::Active {
            return Err(IoError::Conflict);
        }
        channel.reset_for_resume(self.now);
        self.schedule_pending = true;
        Ok(())
    }

    /// Stops all I/O producers targeting a disconnected remote peer.
    ///
    /// A frame already owned by the driver keeps its identity until completion; other
    /// channels retain their mailboxes, timers, and buffered data. Suspending
    /// a multicast anchor inhibits commands on the old ID. Standalone users
    /// must reprogram the members' consumed IDs before attaching the new group
    /// (Vol. 3 §3-12.3). [`crate::scanner::Scanner`] manages this handoff.
    pub fn suspend_remote(&mut self, remote: MacId) {
        for i in self.routes.ports(remote).indices() {
            if let Some(ch) = self.channels.get_mut(i).and_then(ZeroSlot::as_mut)
                && !ch.flags.get(ChannelFlags::STAGED)
            {
                ch.state = IoStatus::Suspended;
                self.schedule_pending = true;
            }
        }
    }

    fn transmitting_to(&self, index: usize) -> bool {
        let Some(tx) = &self.tx else {
            return false;
        };
        let Some(ch) = self.channels.get(index).and_then(ZeroSlot::as_ref) else {
            return false;
        };
        let Some(active) = self.channels.get(tx.slot).and_then(ZeroSlot::as_ref) else {
            return false;
        };
        active.config.mode == ch.config.mode && tx.members & (1u64 << ch.config.remote.get()) != 0
    }

    /// Stages the next output image for `(remote, kind)`.
    ///
    /// Multicast output is shared by every member of the group. Bit-Strobe members
    /// must be updated via [`Self::write_bit_strobe`] and [`Self::set_bit_strobe_idle`].
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Unknown`] if not attached, [`IoError::InvalidConfig`]
    /// for input-only or Bit-Strobe channels, or [`IoError::InvalidSize`] if `data`
    /// exceeds the channel's configured output size.
    pub fn write_output(
        &mut self,
        remote: MacId,
        kind: IoKind,
        data: &[u8],
    ) -> Result<(), IoError> {
        let i = self.index(remote, kind, ChannelAccess::Configured)?;
        let cfg = self.configuration_at(i).ok_or(IoError::Unknown)?;
        if !cfg.mode.produces() || kind == IoKind::BitStrobe {
            return Err(IoError::InvalidConfig);
        }
        if data.len() > usize::from(cfg.output_size) {
            return Err(IoError::InvalidSize);
        }
        if cfg.mode.is_shared() {
            for ch in self.channels.iter_mut().filter_map(ZeroSlot::as_mut) {
                if ch.config.mode == cfg.mode {
                    self.schedule_pending |= ch.stage_output(data);
                }
            }
        } else if let Some(ch) = self.channels.get_mut(i).and_then(ZeroSlot::as_mut) {
            self.schedule_pending |= ch.stage_output(data);
        }
        Ok(())
    }

    /// Stages one member's logical bit in the shared Bit-Strobe command (`DeviceNet` Vol. 3 §3-10).
    ///
    /// Leaves idle mode and emits the 8-byte strobe command bitmask on subsequent scans.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Unknown`] if `(remote, IoKind::BitStrobe)` is not attached.
    pub fn write_bit_strobe(&mut self, remote: MacId, state: StrobeOutput) -> Result<(), IoError> {
        let _ = self.index(remote, IoKind::BitStrobe, ChannelAccess::Configured)?;
        let mask = 1u64 << remote.get();
        self.strobe_idle = false;
        match state {
            StrobeOutput::Inactive => self.strobe_bits &= !mask,
            StrobeOutput::Active => self.strobe_bits |= mask,
        }
        Ok(())
    }

    /// Places the shared Bit-Strobe command group into zero-length idle mode (Vol. 3 §3-10.2).
    pub const fn set_bit_strobe_idle(&mut self) {
        self.strobe_idle = true;
    }

    /// Returns the latest received input payload for `(remote, kind)`, if any.
    #[must_use]
    pub fn input(&self, remote: MacId, kind: IoKind) -> Option<&[u8]> {
        let idx = self.index(remote, kind, ChannelAccess::Attached).ok()?;
        self.channels.get(idx)?.as_ref()?.input.latest()
    }

    /// Configures non-default COS/Cyclic ACK payload sizes before driving this channel (Vol. 3 §3-13.3/.5).
    ///
    /// The optional third const parameter `ACK_CAP` bounds ACK storage.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Unknown`] if not attached, [`IoError::InvalidSize`]
    /// if `sizes.produced` or `sizes.consumed` exceeds buffer capacities,
    /// [`IoError::InvalidConfig`] if the channel is unacknowledged, or
    /// [`IoError::Busy`] if traffic has started.
    pub fn configure_ack_sizes(
        &mut self,
        remote: MacId,
        kind: IoKind,
        sizes: AckSizes,
    ) -> Result<(), IoError> {
        self.set_ack_sizes(remote, kind, sizes, ChannelAccess::Attached)
    }

    fn set_ack_sizes(
        &mut self,
        remote: MacId,
        kind: IoKind,
        sizes: AckSizes,
        update: ChannelAccess,
    ) -> Result<(), IoError> {
        let i = self.index(remote, kind, update)?;
        if usize::from(sizes.produced) > ACK_CAP.min(IO_CAP)
            || usize::from(sizes.consumed) > ACK_CAP
        {
            return Err(IoError::InvalidSize);
        }
        let in_flight = self.transmitting_to(i);
        let ch = self
            .channels
            .get_mut(i)
            .and_then(ZeroSlot::as_mut)
            .ok_or(IoError::Unknown)?;
        // Standalone callers observe a busy mailbox before mode validation.
        // Managed changes validate the proposed configuration first.
        if update == ChannelAccess::Attached && in_flight {
            return Err(IoError::Busy);
        }
        if !ch.config.mode.is_acknowledged() {
            return Err(IoError::InvalidConfig);
        }
        let busy = match update {
            ChannelAccess::Attached => ch.has_ack_activity(),
            ChannelAccess::Configured => in_flight,
        };
        if busy {
            return Err(IoError::Busy);
        }
        ch.ack_sizes = sizes;
        ch.ack_output.clear();
        Ok(())
    }

    /// Stages the outgoing acknowledgement payload for an acknowledged COS/Cyclic channel.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Unknown`] if not attached, [`IoError::InvalidConfig`]
    /// if unacknowledged, or [`IoError::InvalidSize`] if `data` exceeds the
    /// configured produced ACK size.
    pub fn write_ack(&mut self, remote: MacId, kind: IoKind, data: &[u8]) -> Result<(), IoError> {
        let i = self.index(remote, kind, ChannelAccess::Configured)?;
        let Some(ch) = self.channels.get_mut(i).and_then(ZeroSlot::as_mut) else {
            return Err(IoError::Unknown);
        };
        if !ch.config.mode.is_acknowledged() {
            return Err(IoError::InvalidConfig);
        }
        if data.len() > usize::from(ch.ack_sizes.produced) {
            return Err(IoError::InvalidSize);
        }
        ch.ack_output.store(data);
        Ok(())
    }

    /// Returns the latest received ACK payload for `(remote, kind)`, if any.
    #[must_use]
    pub fn ack_input(&self, remote: MacId, kind: IoKind) -> Option<&[u8]> {
        let idx = self.index(remote, kind, ChannelAccess::Attached).ok()?;
        self.channels.get(idx)?.as_ref()?.ack_input.latest()
    }

    /// Returns the current lifecycle status for `(remote, kind)`, if attached.
    #[must_use]
    pub fn status(&self, remote: MacId, kind: IoKind) -> Option<IoStatus> {
        let idx = self.index(remote, kind, ChannelAccess::Attached).ok()?;
        Some(self.channels.get(idx)?.as_ref()?.state)
    }

    /// Identity Object extended status, CIP Vol. 1 Ed. 3.37 Table 5A-2.6.
    pub(crate) const fn extended_status(&self) -> IdentityExtStatus {
        let mut established = false;
        let mut active_data = false;
        let mut i = 0;
        while i < C {
            #[expect(
                clippy::indexing_slicing,
                reason = "i is bounded by 0..C in const fn where slice::get is not const"
            )]
            if let Some(ch) = self.channels[i].as_ref()
                && !ch.flags.get(ChannelFlags::STAGED)
            {
                if !matches!(ch.state, IoStatus::Active) {
                    return IdentityExtStatus::IoFault;
                }
                established = true;
                active_data |= !ch.last_output.is_empty()
                    || (matches!(ch.config.mode, IoMode::BitStrobe) && !self.strobe_idle)
                    || !ch.input.latest_is_empty();
            }
            i += 1;
        }
        if active_data {
            IdentityExtStatus::IoRun
        } else if established {
            IdentityExtStatus::IoIdle
        } else {
            IdentityExtStatus::NoIo
        }
    }

    /// Withdraws driver-owned frames before dropping an admitted link.
    pub fn link_lost(&mut self) {
        self.tx = None;
        self.tx_token = self.tx_token.next();
        self.routes = Routes::EMPTY;
        self.schedule_pending = false;
        for slot in &mut self.channels {
            slot.clear();
        }
        self.strobe_bits = 0;
        self.strobe_idle = true;
    }

    pub(crate) fn multicast_binding(&self, remote: MacId) -> Option<(usize, MacId)> {
        let index = self.routes.channel(remote, IoKind::MulticastPoll)?;
        let IoMode::MulticastPoll { group } = self.configuration_at(index)?.mode else {
            return None;
        };
        Some((index, group))
    }

    pub(crate) fn is_multicast_anchor(&self, group: MacId) -> bool {
        self.multicast_binding(group)
            .is_some_and(|(_, mac)| mac == group)
    }

    pub(crate) fn active_multicast_anchor(&self, group: MacId) -> bool {
        group == self.local
            || (self.is_multicast_anchor(group)
                && self.status(group, IoKind::MulticastPoll) == Some(IoStatus::Active))
    }

    /// Managed scanner only. A new group address requires a fresh application
    /// output. An old in-flight mailbox stays pinned until CAN completion.
    pub(crate) fn reassign_multicast(&mut self, old: MacId, group: MacId) {
        for ch in self.channels.iter_mut().filter_map(ZeroSlot::as_mut) {
            if ch.config.mode == (IoMode::MulticastPoll { group: old }) {
                ch.config.mode = IoMode::MulticastPoll { group };
                ch.output.clear();
                ch.last_output.clear();
                if !ch.flags.get(ChannelFlags::STAGED) && ch.state == IoStatus::Active {
                    ch.state = IoStatus::Suspended;
                }
            }
        }
        self.schedule_pending = true;
    }

    fn work_at(&self, ch: &Channel<IO_CAP, ACK_CAP>) -> Option<u64> {
        if ch.flags.get(ChannelFlags::STAGED) {
            return None;
        }
        let t = ch.work_at(self.now)?;
        // Even standalone schedulers must stop using a lost anchor before
        // the controller can reprogram the group's consumed CAN ID.
        if let IoMode::MulticastPoll { group } = ch.config.mode
            && !self.active_multicast_anchor(group)
        {
            return None;
        }
        if ch.config.mode.is_shared()
            && self
                .channels
                .iter()
                .filter_map(ZeroSlot::as_ref)
                .any(|other| {
                    !other.flags.get(ChannelFlags::STAGED)
                        && other.config.mode == ch.config.mode
                        && other.state == IoStatus::Active
                        && other.flags.get(ChannelFlags::HAS_REPLY_BY)
                })
        {
            return None;
        }
        Some(t)
    }

    /// Returns whether the I/O contribution to Identity Status may have changed.
    pub(crate) fn receive(&mut self, frame: &CanFrame) -> bool {
        let changed = self.accept_input(frame);
        self.schedule();
        changed
    }

    fn accept_input(&mut self, frame: &CanFrame) -> bool {
        let Some((message, remote)) = can_id::parse_group1(frame.id()) else {
            return false;
        };
        let Some(message) = Group1Message::from_u8(message) else {
            return false;
        };
        let ports = self.routes.ports(remote);
        let (index, is_ack) = match ports.get(message) {
            Some(i) => (i, false),
            None if message == Group1Message::Poll => {
                let Some(i) = ports.get(Group1Message::CosCyclic) else {
                    return false;
                };
                (i, true)
            }
            None => return false,
        };
        let Some(ch) = self.channels.get_mut(index).and_then(ZeroSlot::as_mut) else {
            return false;
        };
        if ch.flags.get(ChannelFlags::STAGED) || ch.state != IoStatus::Active {
            return false;
        }
        let mode = ch.config.mode;
        if is_ack {
            // Vol. 3 §3-13: only bidirectional acknowledged event channels
            // consume the Poll reply ID. A real Poll always takes priority.
            if !mode.is_acknowledged() || !mode.produces() {
                return false;
            }
            let retry_in_driver = self
                .tx
                .as_ref()
                .is_some_and(|tx| tx.slot == index && tx.is_retry());
            if (ch.flags.get(ChannelFlags::HAS_REPLY_BY)
                || ch.flags.get(ChannelFlags::RETRY_PENDING)
                || retry_in_driver)
                && ch.ack_input.accept(ch.ack_sizes.consumed, frame)
            {
                ch.flags
                    .clear(ChannelFlags::HAS_REPLY_BY | ChannelFlags::RETRY_PENDING);
                self.schedule_pending = true;
                if let Some(tx) = &mut self.tx
                    && tx.slot == index
                    && let TxKind::Retry { late_ack } = &mut tx.kind
                {
                    *late_ack = true;
                }
            }
            return false;
        }
        if !mode.is_triggered() && !ch.flags.get(ChannelFlags::HAS_REPLY_BY) {
            return false;
        }
        let was_empty = ch.input.latest_is_empty();
        if !ch.input.accept(ch.config.input_size, frame) {
            return false;
        }
        ch.watch_input(self.now);
        if mode.is_triggered() {
            if mode.is_acknowledged() {
                ch.flags.set(ChannelFlags::ACK_DUE);
                self.schedule_pending = true;
            }
        } else {
            ch.flags.clear(ChannelFlags::HAS_REPLY_BY);
            self.schedule_pending = true;
        }
        was_empty != ch.input.latest_is_empty()
    }

    pub(crate) fn schedule(&mut self) {
        // At a fixed timestamp, an unrelated frame or a passive input
        // cannot make a producer due. Recheck only after a relevant change.
        if self.tx.is_some() || C == 0 || !self.schedule_pending {
            return;
        }
        self.schedule_pending = false;
        for offset in 0..C {
            let i = (self.cursor + offset) % C;
            if self
                .channels
                .get(i)
                .and_then(ZeroSlot::as_ref)
                .is_some_and(|ch| self.work_at(ch).is_some_and(|t| t <= self.now))
            {
                self.start(i);
                self.cursor = (i + 1) % C;
                break;
            }
        }
    }

    fn start(&mut self, i: usize) {
        let Some(ch) = self.channels.get_mut(i).and_then(ZeroSlot::as_mut) else {
            return;
        };
        let cfg = ch.config;
        let mut members = 1u64 << cfg.remote.get();
        self.tx = const { Some(Transmission::EMPTY) };
        let Some(tx) = self.tx.as_mut() else {
            return;
        };
        tx.slot = i;
        if ch.flags.get(ChannelFlags::ACK_DUE) {
            ch.flags.clear(ChannelFlags::ACK_DUE);
            tx.members = members;
            tx.kind = TxKind::Ack;
            tx.image.store(ch.ack_output.as_slice());
            let (frame, fragments) = begin_image(
                Group2Message::CosCyclicAck.can_id(cfg.remote),
                ch.ack_sizes.produced,
                tx.image.as_slice(),
            );
            tx.frame = frame;
            tx.fragments = fragments;
            self.tx_token = self.tx_token.next();
            return;
        }
        if ch.flags.get(ChannelFlags::RETRY_PENDING) {
            tx.kind = TxKind::Retry { late_ack: false };
            ch.flags.clear(ChannelFlags::RETRY_PENDING);
            tx.image.copy_from(&ch.last_output);
        } else {
            tx.kind = if ch.flags.get(ChannelFlags::DIRTY) {
                TxKind::Data
            } else {
                TxKind::Heartbeat
            };
            ch.flags.clear(ChannelFlags::DIRTY);
            ch.retries = 0;
            tx.image.copy_from(&ch.output);
        }
        if cfg.mode.is_shared() {
            for other in self
                .channels
                .iter_mut()
                .filter_map(ZeroSlot::as_mut)
                .filter(|c| {
                    !c.flags.get(ChannelFlags::STAGED)
                        && c.config.mode == cfg.mode
                        && c.state == IoStatus::Active
                })
            {
                members |= 1u64 << other.config.remote.get();
                other.flags.clear(ChannelFlags::DIRTY);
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
            begin_image(id, cfg.output_size, tx.image.as_slice())
        };
        tx.members = members;
        tx.frame = frame;
        tx.fragments = fragments;
        self.tx_token = self.tx_token.next();
    }
}

fn begin_image(id: CanId, size: u16, data: &[u8]) -> (CanFrame, Option<IoFragmenter>) {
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
        self.receive(frame);
        Ok(())
    }

    fn on_time(&mut self, now: u64) {
        self.now = self.now.max(now);
        self.schedule_pending = true;
        for ch in self
            .channels
            .iter_mut()
            .filter_map(ZeroSlot::as_mut)
            .filter(|c| !c.flags.get(ChannelFlags::STAGED))
        {
            ch.expire(self.now);
        }
        self.schedule();
    }

    fn next_deadline(&self) -> Option<u64> {
        self.channels
            .iter()
            .filter_map(ZeroSlot::as_ref)
            .filter(|c| !c.flags.get(ChannelFlags::STAGED) && c.state == IoStatus::Active)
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

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        let tx = self.tx.as_ref()?;
        Some(PendingTx {
            token: self.tx_token,
            frame: &tx.frame,
        })
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        if self.tx.is_none() || token != self.tx_token {
            return TxCompletion::Stale;
        }
        if outcome != TxOutcome::Sent {
            return TxCompletion::Applied;
        }
        // An in-flight frame retains its token, but an address that lost
        // its anchor must not produce more fragments (§3-12.3).
        if let Some((group, Group2Message::MulticastPollCommand)) = self
            .tx
            .as_ref()
            .and_then(|tx| can_id::parse_group2(tx.frame.id()))
            && !self.active_multicast_anchor(group)
        {
            self.tx = None;
            self.tx_token = self.tx_token.next();
            self.schedule_pending = true;
            self.schedule();
            return TxCompletion::Applied;
        }
        let Some(tx) = self.tx.as_mut() else {
            return TxCompletion::Stale;
        };
        self.schedule_pending = true;
        // The in-flight frame remains owned by the CAN driver even when its
        // peer is suspended. Only continue a series with surviving recipients.
        let Some(mode) = self
            .channels
            .get(tx.slot)
            .and_then(ZeroSlot::as_ref)
            .map(|ch| ch.config.mode)
        else {
            self.tx = None;
            self.tx_token = self.tx_token.next();
            self.schedule();
            return TxCompletion::Applied;
        };
        // Unicast completions already carry the exact slot. Only shared
        // transmissions need to visit other members of the frozen group.
        let members = tx.members;
        let candidates = if mode.is_shared() {
            self.channels.as_mut_slice()
        } else {
            self.channels.get_mut(tx.slot..=tx.slot).unwrap_or_default()
        };
        let mut recipients = candidates
            .iter_mut()
            .filter_map(ZeroSlot::as_mut)
            .filter(|ch| {
                !ch.flags.get(ChannelFlags::STAGED)
                    && ch.config.mode == mode
                    && ch.state == IoStatus::Active
                    && members & (1u64 << ch.config.remote.get()) != 0
            })
            .peekable();
        if let Some(cursor) = &mut tx.fragments
            && recipients.peek().is_some()
            && let Ok(Some(frame)) = cursor.next_frame(tx.frame.id(), tx.image.as_slice())
        {
            tx.frame = frame;
            self.tx_token = self.tx_token.next();
            return TxCompletion::Applied;
        }
        if tx.kind != TxKind::Ack {
            let late_ack = matches!(tx.kind, TxKind::Retry { late_ack: true });
            for ch in recipients {
                // CIP Vol. 1 §§3-4.6.3, 5A-31.6.3. A retry restarts
                // only the ACK timer. An unacknowledged heartbeat leaves
                // the production inhibit timer unchanged.
                if !tx.is_retry() {
                    ch.last_output.copy_from(&tx.image);
                    if tx.kind == TxKind::Data || mode.is_acknowledged() {
                        ch.inhibit_until = self.now.saturating_add(u64::from(ch.config.inhibit_ms));
                    }
                    if ch.config.interval_ms != 0 {
                        ch.due = self.now.saturating_add(u64::from(ch.config.interval_ms));
                        ch.flags.set(ChannelFlags::HAS_DUE);
                    } else {
                        ch.flags.clear(ChannelFlags::HAS_DUE);
                    }
                }
                if (!mode.is_triggered() || mode.is_acknowledged()) && !late_ack {
                    ch.reply_by = self
                        .now
                        .saturating_add(u64::from(ch.config.reply_timeout_ms));
                    ch.flags.set(ChannelFlags::HAS_REPLY_BY);
                }
            }
        }
        self.tx = None;
        self.tx_token = self.tx_token.next();
        self.schedule();
        TxCompletion::Applied
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{AckPolicy, TriggerDirection};

    fn mac(v: u8) -> MacId {
        MacId::new(v).unwrap()
    }

    fn send(node: &mut impl Node) -> CanFrame {
        let pending = node.pending_tx().unwrap();
        let frame = *pending.frame;
        let token = pending.token;
        assert_eq!(
            node.complete_tx(token, TxOutcome::Sent),
            TxCompletion::Applied
        );
        frame
    }

    #[test]
    fn routing_preserves_configuration_order_across_holes() {
        let remote = mac(63);
        let mut io = IoScanner::<4, 8>::new(mac(1));
        let poll = IoChannelConfig::poll(remote, 1, 1, 10, 10);
        let strobe = IoChannelConfig::bit_strobe(remote, 1, 10, 10);
        let event = IoChannelConfig::cyclic(
            remote,
            AckPolicy::Unacknowledged,
            TriggerDirection::InputOnly,
            1,
            0,
            10,
        );
        io.attach_established(poll).unwrap();
        io.attach_established(IoChannelConfig::poll(mac(2), 1, 1, 10, 10))
            .unwrap();
        io.attach_established(event).unwrap();
        io.attach_established(strobe).unwrap();
        assert!(io.indices_for(remote).eq([0, 2, 3]));
        io.detach(remote, IoKind::Poll).unwrap();
        assert!(io.indices_for(remote).eq([2, 3]));
        io.stage_channel(poll).unwrap();
        assert!(io.indices_for(remote).eq([0, 2, 3]));
        assert_eq!(io.status(remote, IoKind::Poll), None);
        io.activate_channel(0).unwrap();
        assert_eq!(io.status(remote, IoKind::Poll), Some(IoStatus::Active));
        assert!(io.remove_channels(remote));
        assert!(io.indices_for(remote).next().is_none());
        assert!(io.indices_for(mac(2)).eq([1]));
    }

    #[test]
    fn passive_inputs_signal_only_transitions_between_idle_and_run() {
        let mut io = IoScanner::<1, 8>::new(mac(0));
        io.attach_established(IoChannelConfig::cyclic(
            mac(63),
            AckPolicy::Unacknowledged,
            TriggerDirection::InputOnly,
            1,
            0,
            10,
        ))
        .unwrap();
        let data = |payload: &[u8]| {
            CanFrame::new(Group1Message::CosCyclic.can_id(mac(63)), payload).unwrap()
        };
        assert!(!io.receive(&data(&[])));
        assert!(io.receive(&data(&[1])));
        assert!(!io.receive(&data(&[2])));
        assert_eq!(io.input(mac(63), IoKind::Cyclic), Some(&[2][..]));
        assert!(!io.receive(&data(&[1, 2])));
        assert_eq!(io.extended_status(), IdentityExtStatus::IoRun);
        assert!(io.receive(&data(&[])));
        assert_eq!(io.extended_status(), IdentityExtStatus::IoIdle);
    }

    #[test]
    fn bit_strobe_uses_typed_api_and_reports_io_run_when_not_idle() {
        let mut io = IoScanner::<4, 16>::new(mac(1));
        let cfg = IoChannelConfig::bit_strobe(mac(2), 2, 50, 40);
        assert!(cfg.is_valid::<16>(mac(1)));
        io.attach_established(cfg).unwrap();
        assert_eq!(io.len(), 1);
        assert!(!io.is_empty());
        assert_eq!(io.extended_status(), IdentityExtStatus::IoIdle);

        // write_output rejects BitStrobe with InvalidConfig.
        assert_eq!(
            io.write_output(mac(2), IoKind::BitStrobe, &[1]),
            Err(IoError::InvalidConfig)
        );

        // Active Bit-Strobe reports IoRun even with zero-length peer input.
        io.write_bit_strobe(mac(2), StrobeOutput::Active).unwrap();
        assert_eq!(io.extended_status(), IdentityExtStatus::IoRun);
        io.on_time(0);
        let cmd = send(&mut io);
        assert_eq!(cmd.id().raw(), 0x400 | (1 << 3));
        assert_eq!(cmd.data(), &[0b0000_0100, 0, 0, 0, 0, 0, 0, 0]);

        io.set_bit_strobe_idle();
        assert_eq!(io.extended_status(), IdentityExtStatus::IoIdle);
    }

    #[test]
    fn link_loss_clears_the_shared_bit_strobe_command() {
        let mut io = IoScanner::<1, 16>::new(mac(1));
        let remote = mac(2);
        io.attach_established(IoChannelConfig::bit_strobe(remote, 2, 50, 40))
            .unwrap();
        io.write_bit_strobe(remote, StrobeOutput::Active).unwrap();
        io.suspend_all_to_staged();
        // A link-wide outage returns managed channels to their staging slots.
        io.activate_channel(0).unwrap();
        io.on_time(0);
        assert_eq!(io.extended_status(), IdentityExtStatus::IoIdle);
        assert!(send(&mut io).data().is_empty());
    }

    #[test]
    fn unacknowledged_and_input_only_cos_allow_zero_reply_timeout() {
        let unack = IoChannelConfig::change_of_state(
            mac(2),
            AckPolicy::Unacknowledged,
            TriggerDirection::Bidirectional,
            4,
            4,
            100,
        );
        assert!(unack.is_valid::<16>(mac(1)));

        let input_only_cos = IoChannelConfig::change_of_state(
            mac(3),
            AckPolicy::Acknowledged { retries: 0 },
            TriggerDirection::InputOnly,
            4,
            0,
            0,
        );
        assert!(input_only_cos.is_valid::<16>(mac(1)));

        // Cyclic InputOnly with interval_ms == 0 must be rejected; interval_ms > 0 is valid.
        let input_only_cyclic_zero = IoChannelConfig::cyclic(
            mac(3),
            AckPolicy::Acknowledged { retries: 0 },
            TriggerDirection::InputOnly,
            4,
            0,
            0,
        );
        assert!(!input_only_cyclic_zero.is_valid::<16>(mac(1)));
        let input_only_cyclic_nonzero = IoChannelConfig::cyclic(
            mac(3),
            AckPolicy::Acknowledged { retries: 0 },
            TriggerDirection::InputOnly,
            4,
            0,
            100,
        );
        assert!(input_only_cyclic_nonzero.is_valid::<16>(mac(1)));

        // Bidirectional acknowledged COS still requires non-zero reply_timeout_ms.
        let ack_bidir = IoChannelConfig::change_of_state(
            mac(4),
            AckPolicy::Acknowledged { retries: 1 },
            TriggerDirection::Bidirectional,
            4,
            4,
            100,
        );
        assert!(!ack_bidir.is_valid::<16>(mac(1)));
        assert!(ack_bidir.with_reply_timeout_ms(50).is_valid::<16>(mac(1)));
    }

    #[test]
    fn attached_ack_layout_locks_on_traffic_but_managed_recovery_can_resize() {
        let mut io = IoScanner::<1, 8, 4>::new(mac(1));
        let remote = mac(2);
        let kind = IoKind::ChangeOfState;
        let cfg = IoChannelConfig::change_of_state(
            remote,
            AckPolicy::Acknowledged { retries: 1 },
            TriggerDirection::Bidirectional,
            2,
            2,
            100,
        )
        .with_reply_timeout_ms(40);
        io.attach_established(cfg).unwrap();
        io.configure_ack_sizes(remote, kind, AckSizes::EMPTY)
            .unwrap();
        let resize = AckSizes {
            produced: 2,
            consumed: 1,
        };

        for flag in [
            ChannelFlags::HAS_REPLY_BY,
            ChannelFlags::RETRY_PENDING,
            ChannelFlags::ACK_DUE,
        ] {
            io.channels[0].as_mut().unwrap().flags.set(flag);
            assert_eq!(
                io.configure_ack_sizes(remote, kind, resize),
                Err(IoError::Busy)
            );
            io.channels[0].as_mut().unwrap().flags.clear(flag);
        }
        let empty = CanFrame::from_raw(0x342, &[]).unwrap();
        assert!(io.channels[0].as_mut().unwrap().input.accept(2, &empty));
        assert_eq!(
            io.configure_ack_sizes(remote, kind, resize),
            Err(IoError::Busy)
        );
        let channel = io.channels[0].as_mut().unwrap();
        channel.input.reset();
        assert!(channel.ack_input.accept(0, &empty));
        assert_eq!(
            io.configure_ack_sizes(remote, kind, resize),
            Err(IoError::Busy)
        );
        assert_eq!(io.channels[0].as_ref().unwrap().ack_sizes, AckSizes::EMPTY);
        io.configure_staged_ack_sizes(remote, kind, resize).unwrap();
        assert_eq!(io.channels[0].as_ref().unwrap().ack_sizes, resize);
    }

    #[test]
    fn ack_mode_and_in_flight_errors_keep_their_api_specific_priority() {
        let mut io = IoScanner::<1, 8>::new(mac(1));
        let remote = mac(2);
        io.attach_established(IoChannelConfig::poll(remote, 1, 1, 50, 40))
            .unwrap();
        io.on_time(0);
        assert!(io.pending_tx().is_some());
        assert_eq!(
            io.configure_ack_sizes(remote, IoKind::Poll, AckSizes::EMPTY),
            Err(IoError::Busy)
        );
        assert_eq!(
            io.configure_staged_ack_sizes(remote, IoKind::Poll, AckSizes::EMPTY),
            Err(IoError::InvalidConfig)
        );
    }

    #[test]
    fn resume_established_preserves_staged_output_and_ack_payload_in_place() {
        let mut io = IoScanner::<2, 16, 8>::new(mac(1));
        let cfg = IoChannelConfig::change_of_state(
            mac(2),
            AckPolicy::Acknowledged { retries: 0 },
            TriggerDirection::Bidirectional,
            2,
            2,
            100,
        )
        .with_reply_timeout_ms(40);
        io.attach_established(cfg).unwrap();
        io.configure_ack_sizes(
            mac(2),
            IoKind::ChangeOfState,
            AckSizes {
                produced: 2,
                consumed: 0,
            },
        )
        .unwrap();
        io.write_output(mac(2), IoKind::ChangeOfState, &[0x11, 0x22])
            .unwrap();
        io.write_ack(mac(2), IoKind::ChangeOfState, &[0xaa, 0xbb])
            .unwrap();

        io.suspend_remote(mac(2));
        assert_eq!(
            io.status(mac(2), IoKind::ChangeOfState),
            Some(IoStatus::Suspended)
        );
        io.resume_established(mac(2), IoKind::ChangeOfState)
            .unwrap();

        // Resumed channel sends preserved output and preserved ACK payload.
        io.on_time(10);
        let cmd = send(&mut io);
        assert_eq!(cmd.data(), &[0x11, 0x22]);
        // Peer sends COS input on Group 1 Msg 13 (0x342) -> host replies with preserved ACK.
        io.on_frame(&CanFrame::from_raw(0x342, &[0x55, 0x66]).unwrap())
            .unwrap();
        let ack = send(&mut io);
        assert_eq!(ack.data(), &[0xaa, 0xbb]);
    }
}
