//! Statically provisioned multi-node `DeviceNet` scanner engine.

use super::helpers::{
    AckSizeLimits, DYNAMIC_GROUP3_SOURCE_COUNT, DYNAMIC_SOURCE_ID_COUNT, allocation_choice,
    find_free_source, has_multicast_dependents, is_group_unavailable, next_config_step,
    validate_ack_sizes_slot, validate_app_explicit, validate_channel_slot,
};
use super::peer::{Control, ControlStep, Peer, PeerChannel, PeerFlags};
use super::types::{ConfiguredChannel, PeerConfig, PeerStatus, ScannerError};
use crate::io::{
    AckSizes, IoChannelConfig, IoError, IoKind, IoMode, IoScanner, IoStatus, StrobeOutput,
};
use crate::local::LocalServer;
use crate::{ClientError, LinkState, ZeroSlot};
use core::fmt;
use devicenet_core::protocol::IdentityStatus;
use devicenet_core::{
    CanFrame, DuplicateFrame, Identity, MacId, NetworkAccess, NetworkState, Node, PendingTx,
    ReceiveBusy, Request, TxCompletion, TxOutcome, TxToken,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Producer {
    Network,
    Local,
    Io,
    Control(usize),
    Application(usize),
    Proxy(usize),
}

const fn explicit_producer_at(index: usize) -> Producer {
    if index == 0 {
        Producer::Local
    } else {
        let n = (index - 1) / 3;
        match (index - 1) % 3 {
            0 => Producer::Control(n),
            1 => Producer::Application(n),
            _ => Producer::Proxy(n),
        }
    }
}

#[derive(Clone, Copy)]
struct ActiveWire {
    source: Producer,
    peer_epoch: u32,
    sub_token: TxToken,
    frame: CanFrame,
}

/// Statically provisioned multi-node `DeviceNet` scanner managing explicit and I/O sessions.
///
/// Supports up to `N` peers, `C` I/O channels, `EXP_CAP` explicit message-body bytes per
/// endpoint, `IO_CAP` I/O image bytes per channel, `T` simultaneous tool connections per
/// owned Group 2 Only server, and `ACK_CAP` optional COS/Cyclic ACK path bytes.
pub struct Scanner<
    const N: usize,
    const C: usize,
    const EXP_CAP: usize = 128,
    const IO_CAP: usize = 32,
    const T: usize = 2,
    const ACK_CAP: usize = 0,
> {
    local: MacId,
    now: u64,
    link: LinkState,
    reset_requested: bool,
    network: Option<NetworkAccess>,
    local_server: LocalServer,
    peers: [ZeroSlot<Peer<EXP_CAP, T>>; N],
    channels: [Option<ConfiguredChannel>; C],
    io: IoScanner<C, IO_CAP, ACK_CAP>,
    reusable_at: [u64; DYNAMIC_SOURCE_ID_COUNT as usize],
    cursor: usize,
    io_turn: bool,
    wire: Option<ActiveWire>,
    wire_token: TxToken,
}

impl<
    const N: usize,
    const C: usize,
    const EXP_CAP: usize,
    const IO_CAP: usize,
    const T: usize,
    const ACK_CAP: usize,
> fmt::Debug for Scanner<N, C, EXP_CAP, IO_CAP, T, ACK_CAP>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let peer_count = self.len();
        let channel_count = self.channels.iter().flatten().count();
        f.debug_struct("Scanner")
            .field("local", &self.local)
            .field("now", &self.now)
            .field("link", &self.link)
            .field("network_state", &self.network_state())
            .field("peer_count", &peer_count)
            .field("channel_count", &channel_count)
            .field("tx_pending", &self.wire.is_some())
            .finish_non_exhaustive()
    }
}

impl<
    const N: usize,
    const C: usize,
    const EXP_CAP: usize,
    const IO_CAP: usize,
    const T: usize,
    const ACK_CAP: usize,
> Scanner<N, C, EXP_CAP, IO_CAP, T, ACK_CAP>
{
    /// Creates an offline scanner bound to `local`.
    ///
    /// Enforces `7 <= EXP_CAP <= u16::MAX`, `IO_CAP <= u16::MAX`, and
    /// `ACK_CAP <= u16::MAX` at compile time.
    #[inline]
    #[must_use]
    pub const fn new(local: MacId) -> Self {
        const {
            assert!(
                EXP_CAP >= 7 && EXP_CAP <= u16::MAX as usize,
                "Scanner explicit capacity EXP_CAP must be in 7..=65535"
            );
            assert!(
                IO_CAP <= u16::MAX as usize,
                "Scanner I/O capacity IO_CAP must be <= 65535"
            );
            assert!(
                ACK_CAP <= u16::MAX as usize,
                "Scanner ACK capacity ACK_CAP must be <= 65535"
            );
        }
        Self {
            local,
            now: 0,
            link: LinkState::Offline,
            reset_requested: false,
            network: None,
            local_server: LocalServer::new(local),
            peers: Self::EMPTY_PEERS,
            channels: Self::EMPTY_CHANNELS,
            io: IoScanner::new(local),
            reusable_at: [0; DYNAMIC_SOURCE_ID_COUNT as usize],
            cursor: 0,
            io_turn: true,
            wire: None,
            wire_token: TxToken::from_raw(0),
        }
    }

    const EMPTY_PEERS: [ZeroSlot<Peer<EXP_CAP, T>>; N] = [const { ZeroSlot::Empty }; N];
    const EMPTY_CHANNELS: [Option<ConfiguredChannel>; C] = [None; C];

    /// Initializes directly into caller-owned [`core::mem::MaybeUninit`] storage.
    #[inline(never)]
    #[must_use]
    pub fn init_in_place(slot: &mut core::mem::MaybeUninit<Self>, local: MacId) -> &mut Self {
        const {
            assert!(
                EXP_CAP >= 7 && EXP_CAP <= u16::MAX as usize,
                "Scanner explicit capacity EXP_CAP must be in 7..=65535"
            );
            assert!(
                IO_CAP <= u16::MAX as usize,
                "Scanner I/O capacity IO_CAP must be <= 65535"
            );
            assert!(
                ACK_CAP <= u16::MAX as usize,
                "Scanner ACK capacity ACK_CAP must be <= 65535"
            );
        }
        let scanner = slot.write(Self {
            local,
            now: 0,
            link: LinkState::Offline,
            reset_requested: false,
            network: None,
            local_server: LocalServer::new(local),
            peers: Self::EMPTY_PEERS,
            channels: Self::EMPTY_CHANNELS,
            io: IoScanner::EMPTY,
            reusable_at: [0; DYNAMIC_SOURCE_ID_COUNT as usize],
            cursor: 0,
            io_turn: true,
            wire: None,
            wire_token: TxToken::from_raw(0),
        });
        scanner.io.set_empty_address(local);
        scanner
    }

    /// Returns the local controller MAC ID.
    #[must_use]
    pub const fn local_mac(&self) -> MacId {
        self.local
    }

    /// Returns the number of currently registered remote peers.
    #[must_use]
    pub fn len(&self) -> usize {
        self.peers.iter().filter_map(ZeroSlot::as_ref).count()
    }

    /// Returns `true` when no remote peers are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.peers.iter().all(ZeroSlot::is_empty)
    }

    /// Iterates over all registered peers and their current lifecycle statuses.
    #[must_use = "iterators are lazy and do nothing unless consumed"]
    pub fn peers(&self) -> impl Iterator<Item = (MacId, PeerStatus)> + '_ {
        self.peers.iter().filter_map(ZeroSlot::as_ref).map(|p| {
            let status = if p.flags.get(PeerFlags::WANT_REMOVE) {
                PeerStatus::Removing
            } else {
                p.status
            };
            (p.mac, status)
        })
    }

    /// Sets the address of a fresh, unconfigured scanner held in static storage.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Busy`] if the scanner is online, running network
    /// admission, holding a pending frame, or already has peers or channels configured.
    pub fn set_offline_address(&mut self, local: MacId) -> Result<(), ScannerError> {
        if self.link == LinkState::Online
            || self.network.is_some()
            || self.wire.is_some()
            || self.peers.iter().any(ZeroSlot::is_live)
            || self.channels.iter().any(Option::is_some)
        {
            return Err(ScannerError::Busy);
        }
        self.local = local;
        self.reset_requested = false;
        self.local_server.set_address(local);
        self.io.set_empty_address(local);
        self.reusable_at = [0; DYNAMIC_SOURCE_ID_COUNT as usize];
        Ok(())
    }

    fn index(&self, mac: MacId) -> Result<usize, ScannerError> {
        self.peers
            .iter()
            .position(|p| p.as_ref().is_some_and(|p| p.mac == mac))
            .ok_or(ScannerError::Unknown)
    }

    fn used_source_mask(&self) -> u16 {
        self.peers
            .iter()
            .filter_map(ZeroSlot::as_ref)
            .filter_map(|p| p.source)
            .fold(0u16, |mask, id| mask | (1u16 << id))
    }

    fn peer_epoch(&self, source: Producer) -> u32 {
        match source {
            Producer::Control(i) | Producer::Application(i) | Producer::Proxy(i) => self
                .peers
                .get(i)
                .and_then(ZeroSlot::as_ref)
                .map_or(0, |p| p.epoch),
            Producer::Network | Producer::Local | Producer::Io => 0,
        }
    }

    /// Adds a remote peer to the scanner's fixed-capacity scan list.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Invalid`] if `remote == local` or timers are zero,
    /// [`ScannerError::Duplicate`] if already registered, or [`ScannerError::Full`]
    /// if all `N` peer slots are occupied.
    pub fn add(&mut self, remote: MacId, config: PeerConfig) -> Result<(), ScannerError> {
        if remote == self.local || config.retry_ms == 0 || config.heartbeat_ms == 0 {
            return Err(ScannerError::Invalid);
        }
        if self.index(remote).is_ok() {
            return Err(ScannerError::Duplicate);
        }
        let slot = self
            .peers
            .iter_mut()
            .find(|p| p.is_empty())
            .ok_or(ScannerError::Full)?;
        Peer::insert(slot, remote, config);
        self.progress();
        Ok(())
    }

    /// Register a channel before the peer's predefined connection set is allocated.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if `cfg.remote` is not registered,
    /// [`ScannerError::Busy`] if the peer is already allocating or online,
    /// [`ScannerError::Invalid`] if timing/size limits fail validation,
    /// [`ScannerError::Duplicate`] if `cfg` conflicts with an existing channel,
    /// or [`ScannerError::Full`] if all `C` channel slots are occupied.
    pub fn configure_io(&mut self, cfg: IoChannelConfig) -> Result<(), ScannerError> {
        let status = self.status(cfg.remote).ok_or(ScannerError::Unknown)?;
        if !matches!(
            status,
            PeerStatus::Offline | PeerStatus::Discovering | PeerStatus::Recovering
        ) {
            return Err(ScannerError::Busy);
        }
        let slot_idx = validate_channel_slot(&self.channels, self.local, IO_CAP, cfg)?;
        self.io.stage_channel(cfg)?;
        if let Some(slot) = self.channels.get_mut(slot_idx) {
            *slot = Some(ConfiguredChannel {
                config: cfg,
                ack_sizes: AckSizes::EMPTY,
            });
        }
        Ok(())
    }

    /// Returns the current lifecycle status for `remote`, if registered.
    #[must_use]
    pub fn status(&self, remote: MacId) -> Option<PeerStatus> {
        let idx = self.index(remote).ok()?;
        let p = self.peers.get(idx)?.as_ref()?;
        Some(if p.flags.get(PeerFlags::WANT_REMOVE) {
            PeerStatus::Removing
        } else {
            p.status
        })
    }

    /// Returns the most recent [`ClientError`] observed for `remote`, if any.
    #[must_use]
    pub fn last_error(&self, remote: MacId) -> Option<ClientError> {
        let idx = self.index(remote).ok()?;
        self.peers.get(idx)?.as_ref()?.fault
    }

    /// Manually notify link admission state when not using [`Self::start_network`].
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Busy`] if built-in duplicate-MAC admission via
    /// [`Self::start_network`] is active.
    pub fn set_link_state(&mut self, state: LinkState) -> Result<(), ScannerError> {
        if self.network.is_some() {
            return Err(ScannerError::Busy);
        }
        self.transition_link(state);
        Ok(())
    }

    /// Consume a pending CIP Identity Reset (`0x05`) notification after its reply left the bus.
    ///
    /// In managed mode ([`Self::start_network`]), the scanner also automatically restarts its
    /// built-in duplicate-MAC check. In manual mode, the caller should perform its external
    /// reset/re-admission before calling [`Self::set_link_state`] again.
    #[must_use]
    pub const fn take_reset(&mut self) -> bool {
        core::mem::replace(&mut self.reset_requested, false)
    }

    /// Begin built-in duplicate-MAC address admission (Vol. 3 Ed. 1.16 §2-3).
    ///
    /// Withdraw any external driver-owned transmissions before switching from an already
    /// active link.
    pub fn start_network(&mut self, vendor: u16, serial: u32) {
        self.transition_link(LinkState::Offline);
        self.local_server.set_network_identity(vendor, serial);
        self.wire = None;
        self.wire_token = self.wire_token.next();
        let mut network = NetworkAccess::new(self.local, Some((vendor, serial)));
        network.on_time(self.now);
        self.network = Some(network);
        self.sync_local_status();
        self.select_wire();
    }

    /// Returns the built-in network-access state machine state, if started.
    #[must_use]
    pub fn network_state(&self) -> Option<NetworkState> {
        self.network.as_ref().map(NetworkAccess::state)
    }

    /// Configures the local explicit server's CIP Identity Object and product name.
    ///
    /// Copies `name` into fixed storage; on a managed link, `vendor_id` and `serial_number`
    /// must match the duplicate-MAC check identity passed to [`Self::start_network`].
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Invalid`] if `name` exceeds 32 bytes or if
    /// `vendor_id`/`serial_number` conflicts with an active managed network.
    pub fn configure_local(&mut self, identity: Identity, name: &str) -> Result<(), ScannerError> {
        if self.network.is_some()
            && self.local_server.identity().is_some_and(|old| {
                old.vendor_id != identity.vendor_id || old.serial_number != identity.serial_number
            })
        {
            return Err(ScannerError::Invalid);
        }
        self.local_server
            .configure(identity, name)
            .map_err(|_err| ScannerError::Invalid)
    }

    /// Notify CAN bus-off, withdrawing pending transmissions and taking the link offline.
    pub fn bus_off(&mut self) {
        // Vol. 3 Ed. 1.16 §2-3.1 Table 2-3.1, §5-4.2.4: only actual CAN bus-off transitions
        // from an active link/admission state increment 0x03/1/4.
        let active = match &mut self.network {
            Some(n) => {
                if !matches!(n.state(), NetworkState::Checking | NetworkState::Online) {
                    return;
                }
                n.bus_off();
                true
            }
            None => self.link == LinkState::Online,
        };
        if !active {
            return;
        }
        self.local_server.record_bus_off();
        self.withdraw_and_go_offline();
    }

    /// Resets the managed network-access state machine after a bus-off or Identity Reset.
    pub fn reset_network(&mut self) {
        if let Some(n) = &mut self.network {
            n.reset();
        }
        self.withdraw_and_go_offline();
        self.select_wire();
    }

    fn withdraw_and_go_offline(&mut self) {
        self.wire = None;
        self.wire_token = self.wire_token.next();
        self.transition_link(LinkState::Offline);
    }

    fn transition_link(&mut self, state: LinkState) {
        if state == self.link {
            return;
        }
        self.link = state;
        if state == LinkState::Offline {
            self.wire_token = self.wire_token.next();
            self.wire = None;
            self.io.suspend_all_to_staged();
            self.local_server.reset();
            for i in 0..N {
                if self.peers.get(i).is_some_and(ZeroSlot::is_live) {
                    self.recover(i, ClientError::LinkLost);
                }
            }
        }
        self.progress();
    }

    /// Asynchronously release ownership and close the remote endpoint, then remove this entry.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if `remote` is not registered, or
    /// [`ScannerError::Io`] (`IoError::Conflict`) if other peers still consume
    /// a multicast poll command anchored at `remote`.
    pub fn remove(&mut self, remote: MacId) -> Result<(), ScannerError> {
        let i = self.index(remote)?;
        // A multicast group using this peer's CAN address still needs an
        // allocated anchor until its other members have been removed (§3-12).
        if has_multicast_dependents(&self.channels, remote) {
            return Err(ScannerError::Io(IoError::Conflict));
        }
        let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut) else {
            return Err(ScannerError::Unknown);
        };
        p.flags.set(PeerFlags::WANT_REMOVE);
        self.progress();
        Ok(())
    }

    /// Stages the next output payload for an established `(remote, kind)` I/O channel.
    ///
    /// For Bit-Strobe members, use [`Self::write_bit_strobe`] and [`Self::set_bit_strobe_idle`].
    ///
    /// # Errors
    ///
    /// Propagates any [`IoError`] wrapped in [`ScannerError::Io`].
    pub fn write_output(
        &mut self,
        remote: MacId,
        kind: IoKind,
        data: &[u8],
    ) -> Result<(), ScannerError> {
        self.io.write_output(remote, kind, data)?;
        self.sync_local_status();
        Ok(())
    }

    /// Stages one member's logical bit in the shared Bit-Strobe command (`DeviceNet` Vol. 3 §3-10).
    ///
    /// # Errors
    ///
    /// Propagates any [`IoError`] wrapped in [`ScannerError::Io`].
    pub fn write_bit_strobe(
        &mut self,
        remote: MacId,
        state: StrobeOutput,
    ) -> Result<(), ScannerError> {
        self.io.write_bit_strobe(remote, state)?;
        self.sync_local_status();
        Ok(())
    }

    /// Places the shared Bit-Strobe command group into zero-length idle mode (Vol. 3 §3-10.2).
    pub const fn set_bit_strobe_idle(&mut self) {
        self.io.set_bit_strobe_idle();
        self.sync_local_status();
    }

    /// Returns the latest received input payload for `(remote, kind)`, if available.
    #[must_use]
    pub fn input(&self, remote: MacId, kind: IoKind) -> Option<&[u8]> {
        self.io.input(remote, kind)
    }

    /// Configures non-default COS/Cyclic ACK payload sizes before peer allocation.
    ///
    /// Setting `ACK_CAP = 0` selects empty acknowledgements.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if the peer or channel is unregistered,
    /// [`ScannerError::Busy`] if the peer is already allocating or online, or
    /// [`ScannerError::Invalid`] if the channel is unacknowledged or sizes exceed capacity.
    pub fn configure_ack_sizes(
        &mut self,
        remote: MacId,
        kind: IoKind,
        sizes: AckSizes,
    ) -> Result<(), ScannerError> {
        let status = self.status(remote).ok_or(ScannerError::Unknown)?;
        if !matches!(
            status,
            PeerStatus::Offline | PeerStatus::Discovering | PeerStatus::Recovering
        ) {
            return Err(ScannerError::Busy);
        }
        let slot_idx = validate_ack_sizes_slot(
            &self.channels,
            remote,
            kind,
            AckSizeLimits {
                sizes,
                io_cap: IO_CAP,
                ack_cap: ACK_CAP,
            },
        )?;
        self.io.configure_staged_ack_sizes(remote, kind, sizes)?;
        if let Some(Some(entry)) = self.channels.get_mut(slot_idx) {
            entry.ack_sizes = sizes;
        }
        Ok(())
    }

    /// Stages the outgoing acknowledgement payload for an acknowledged COS/Cyclic channel.
    ///
    /// # Errors
    ///
    /// Propagates any [`IoError`] wrapped in [`ScannerError::Io`].
    pub fn write_ack(
        &mut self,
        remote: MacId,
        kind: IoKind,
        bytes: &[u8],
    ) -> Result<(), ScannerError> {
        self.io.write_ack(remote, kind, bytes)?;
        Ok(())
    }

    /// Returns the latest received ACK payload for `(remote, kind)`, if available.
    #[must_use]
    pub fn ack_input(&self, remote: MacId, kind: IoKind) -> Option<&[u8]> {
        self.io.ack_input(remote, kind)
    }

    /// Returns the I/O scheduler status for `(remote, kind)`, if attached.
    #[must_use]
    pub fn io_status(&self, remote: MacId, kind: IoKind) -> Option<IoStatus> {
        self.io.status(remote, kind)
    }

    /// Submits an application explicit request to an online peer.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if `remote` is unregistered,
    /// [`ScannerError::Offline`] if not online or being removed,
    /// [`ScannerError::Busy`] if another transaction or unconsumed result is pending,
    /// [`ScannerError::Invalid`] for disallowed connection management services, or
    /// [`ScannerError::Protocol`] if encoding or reserving the route fails.
    pub fn explicit(&mut self, remote: MacId, request: Request<'_>) -> Result<(), ScannerError> {
        let i = self.index(remote)?;
        let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut) else {
            return Err(ScannerError::Unknown);
        };
        if !p.is_online() || p.flags.get(PeerFlags::WANT_REMOVE) {
            return Err(ScannerError::Offline);
        }
        if p.control != Control::Idle
            || p.flags.get(PeerFlags::APP_ACTIVE)
            || p.has_pending_response()
        {
            return Err(ScannerError::Busy);
        }
        validate_app_explicit(request)?;
        p.start_app_explicit(request, self.now)?;
        self.select_wire();
        Ok(())
    }

    /// Returns the byte length of a pending explicit response for `remote` without consuming it.
    #[must_use]
    pub fn peek_response_len(&self, remote: MacId) -> Option<usize> {
        let i = self.index(remote).ok()?;
        let p = self.peers.get(i)?.as_ref()?;
        p.peek_response_len()
    }

    /// Copies the completed explicit response payload for `remote` into `out`.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if `remote` is unregistered,
    /// [`ScannerError::BufferTooSmall`] without consuming the response if `out` is too
    /// small, or [`ScannerError::Protocol`] if the explicit request failed.
    pub fn take_response(
        &mut self,
        remote: MacId,
        out: &mut [u8],
    ) -> Result<Option<usize>, ScannerError> {
        let i = self.index(remote)?;
        let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut) else {
            return Err(ScannerError::Unknown);
        };
        p.take_response(out)
    }

    fn retire_source(&mut self, retired: Option<(u8, u64)>) {
        if let Some((id, deadline)) = retired
            && let Some(slot) = self.reusable_at.get_mut(usize::from(id))
        {
            *slot = deadline;
        }
    }

    fn recover(&mut self, i: usize, error: ClientError) {
        let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut) else {
            return;
        };
        let mac = p.mac;
        let retired = p.enter_recovery(self.link, self.now, error);
        self.io.suspend_remote(mac);
        self.retire_source(retired);
    }

    fn is_multicast_anchor_ready(&self, cfg: IoChannelConfig) -> bool {
        match cfg.mode {
            IoMode::MulticastPoll { group } if group != self.local && group != cfg.remote => {
                self.io.status(group, IoKind::MulticastPoll).is_some()
            }
            _ => true,
        }
    }

    fn attach_single_channel(&mut self, entry: ConfiguredChannel) -> Result<(), ClientError> {
        let cfg = entry.config;
        match self.io.status(cfg.remote, cfg.mode.kind()) {
            Some(IoStatus::Active) => {}
            Some(_) => {
                self.io
                    .resume_established(cfg.remote, cfg.mode.kind())
                    .map_err(|_err| ClientError::Busy)?;
            }
            None => {
                if !self.is_multicast_anchor_ready(cfg) {
                    return Ok(());
                }
                if self.io.is_staged(cfg.remote, cfg.mode.kind()) {
                    self.io
                        .activate_staged(cfg.remote, cfg.mode.kind())
                        .map_err(|_err| ClientError::InvalidRequest)?;
                } else {
                    self.io
                        .attach_established(cfg)
                        .map_err(|_err| ClientError::InvalidRequest)?;
                    if !entry.ack_sizes.is_empty()
                        && self
                            .io
                            .configure_ack_sizes(cfg.remote, cfg.mode.kind(), entry.ack_sizes)
                            .is_err()
                    {
                        self.io.detach(cfg.remote, cfg.mode.kind()).ok();
                        return Err(ClientError::InvalidRequest);
                    }
                }
            }
        }
        Ok(())
    }

    fn attach_peer_io(&mut self, mac: MacId) -> Result<(), ClientError> {
        let mut attached_anchor = false;
        for idx in 0..C {
            let Some(entry) = self.channels.get(idx).and_then(|s| *s) else {
                continue;
            };
            if entry.config.remote != mac {
                continue;
            }
            self.attach_single_channel(entry)?;
            if entry.config.mode == (IoMode::MulticastPoll { group: mac })
                && self.io.status(mac, IoKind::MulticastPoll).is_some()
            {
                attached_anchor = true;
            }
        }
        if attached_anchor {
            // Immediately attach any already-online members waiting for this multicast anchor.
            for idx in 0..C {
                let Some(entry) = self.channels.get(idx).and_then(|s| *s) else {
                    continue;
                };
                if entry.config.remote == mac
                    || entry.config.mode != (IoMode::MulticastPoll { group: mac })
                {
                    continue;
                }
                let member_idx = self.peers.iter().position(|slot| {
                    slot.as_ref().is_some_and(|p| {
                        p.mac == entry.config.remote
                            && p.is_online()
                            && !p.flags.get(PeerFlags::WANT_REMOVE)
                    })
                });
                if let Some(peer_idx) = member_idx
                    && let Err(err) = self.attach_single_channel(entry)
                {
                    self.recover(peer_idx, err);
                }
            }
        }
        self.io.schedule();
        Ok(())
    }

    fn handle_peer_control(
        &mut self,
        i: usize,
        op: Control,
        result: Result<(), ClientError>,
    ) -> Result<ControlStep, ClientError> {
        let mac = self
            .peers
            .get(i)
            .and_then(ZeroSlot::as_ref)
            .ok_or(ClientError::NotConnected)?
            .mac;
        let choice = allocation_choice(&self.channels, mac);
        // 02/01 reports that this server cannot provide the selected group.
        // Try another group without treating a known UCMM server as Group 2 Only.
        if matches!(op, Control::Open(_))
            && is_group_unavailable(result)
            && let Some(id) = self
                .peers
                .get(i)
                .and_then(ZeroSlot::as_ref)
                .and_then(|p| p.source)
        {
            let next = if id < DYNAMIC_GROUP3_SOURCE_COUNT {
                find_free_source(
                    DYNAMIC_GROUP3_SOURCE_COUNT,
                    self.now,
                    &self.reusable_at,
                    self.used_source_mask(),
                )
            } else {
                None
            };
            let p = self
                .peers
                .get_mut(i)
                .and_then(ZeroSlot::as_mut)
                .ok_or(ClientError::NotConnected)?;
            p.switch_open_group(self.local, next, self.now)?;
            return Ok(ControlStep::Continue);
        }
        let p = self
            .peers
            .get_mut(i)
            .and_then(ZeroSlot::as_mut)
            .ok_or(ClientError::NotConnected)?;
        p.handle_control_result(self.local, self.now, op, choice, result)
    }

    fn has_timed_out_io(&self, mac: MacId) -> bool {
        self.channels
            .iter()
            .flatten()
            .filter(|entry| entry.config.remote == mac)
            .any(|entry| {
                matches!(
                    self.io.status(mac, entry.config.mode.kind()),
                    Some(IoStatus::TimedOut(_))
                )
            })
    }

    fn service_peer(&mut self, i: usize) -> Result<(), ClientError> {
        let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut) else {
            return Ok(());
        };
        if let Some(result) = p
            .channel
            .as_mut()
            .and_then(PeerChannel::take_control_result)
        {
            let op = p.control;
            if self.handle_peer_control(i, op, result)? == ControlStep::Closed {
                if let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut) {
                    let mac = p.mac;
                    let retired = p.finish_close(self.now);
                    self.io.suspend_remote(mac);
                    self.retire_source(retired);
                }
                return Ok(());
            }
        }
        let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut) else {
            return Ok(());
        };
        p.poll_app_completion(self.now)?;
        if p.control != Control::Idle || p.flags.get(PeerFlags::APP_ACTIVE) {
            return Ok(());
        }
        if p.flags.get(PeerFlags::WANT_REMOVE) {
            let mac = p.mac;
            if p.begin_remove_teardown()? {
                self.io.suspend_remote(mac);
            }
            return Ok(());
        }
        let status = p.status;
        let mac = p.mac;
        let due = p.due;
        match status {
            PeerStatus::Offline | PeerStatus::Recovering if self.now >= due => {
                let source =
                    find_free_source(0, self.now, &self.reusable_at, self.used_source_mask());
                if let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut) {
                    p.begin_discovery(self.local, source, self.now)?;
                }
            }
            PeerStatus::Configuring => {
                let step = p.step;
                let heartbeat_ms = p.config.heartbeat_ms;
                let instance = p
                    .channel
                    .as_ref()
                    .ok_or(ClientError::NotConnected)?
                    .instance();
                if let Some((conn_inst, attribute, value)) =
                    next_config_step(mac, instance, heartbeat_ms, step, &self.channels)
                {
                    if let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut) {
                        p.send_config_attr(conn_inst, attribute, value)?;
                    }
                } else {
                    self.attach_peer_io(mac)?;
                    self.peers
                        .get_mut(i)
                        .and_then(ZeroSlot::as_mut)
                        .ok_or(ClientError::NotConnected)?
                        .finish_configuration(self.local, self.now)?;
                }
            }
            PeerStatus::OnlineGroup2 | PeerStatus::OnlineUcmm => {
                if self.has_timed_out_io(mac) {
                    return Err(ClientError::Timeout);
                }
                if self.now >= due
                    && let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut)
                {
                    p.send_heartbeat()?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn reclaim_peer(&mut self, i: usize) -> bool {
        let Some(p) = self.peers.get(i).and_then(ZeroSlot::as_ref) else {
            return true;
        };
        if !(p.flags.get(PeerFlags::WANT_REMOVE)
            && (self.link == LinkState::Offline
                || p.channel.is_none()
                || matches!(p.channel, Some(PeerChannel::Completed(_)))))
        {
            return false;
        }
        let remote = p.mac;
        let mut busy = false;
        for slot in &mut self.channels {
            if let Some(entry) = slot.filter(|e| e.config.remote == remote) {
                if matches!(
                    self.io.unstage(remote, entry.config.mode.kind()),
                    Err(IoError::Busy | IoError::Conflict)
                ) {
                    busy = true;
                } else {
                    *slot = None;
                }
            }
        }
        if busy {
            false
        } else {
            if let Some(slot) = self.peers.get_mut(i) {
                slot.clear();
            }
            true
        }
    }

    const fn sync_local_status(&mut self) {
        // The controller originates these I/O connections. They describe its
        // extended status without claiming a third party owns the controller.
        self.local_server
            .set_status(IdentityStatus::EMPTY.with_extended(self.io.extended_status()));
    }

    fn progress(&mut self) {
        for i in 0..N {
            if self.reclaim_peer(i) {
                continue;
            }
            if self.link == LinkState::Online
                && let Err(err) = self.service_peer(i)
            {
                self.recover(i, err);
            }
            self.reclaim_peer(i);
        }
        self.sync_local_status();
        self.select_wire();
    }

    fn node(&self, which: Producer) -> Option<&dyn Node> {
        match which {
            Producer::Network => Some(self.network.as_ref()?),
            Producer::Local => Some(&self.local_server),
            Producer::Io => Some(&self.io),
            Producer::Control(i) => self
                .peers
                .get(i)?
                .as_ref()?
                .channel
                .as_ref()?
                .control_node(),
            Producer::Application(i) => match self.peers.get(i)?.as_ref()?.channel.as_ref()? {
                PeerChannel::Ucmm { exchange, .. } => Some(exchange),
                PeerChannel::Group2 { .. } | PeerChannel::Completed(_) => None,
            },
            Producer::Proxy(i) => self
                .peers
                .get(i)?
                .as_ref()?
                .channel
                .as_ref()?
                .proxy()
                .map(|p| p as &dyn Node),
        }
    }

    fn node_mut(&mut self, which: Producer) -> Option<&mut dyn Node> {
        match which {
            Producer::Network => Some(self.network.as_mut()?),
            Producer::Local => Some(&mut self.local_server),
            Producer::Io => Some(&mut self.io),
            Producer::Control(i) => self
                .peers
                .get_mut(i)?
                .as_mut()?
                .channel
                .as_mut()?
                .control_node_mut(),
            Producer::Application(i) => match self.peers.get_mut(i)?.as_mut()?.channel.as_mut()? {
                PeerChannel::Ucmm { exchange, .. } => Some(exchange),
                PeerChannel::Group2 { .. } | PeerChannel::Completed(_) => None,
            },
            Producer::Proxy(i) => self
                .peers
                .get_mut(i)?
                .as_mut()?
                .channel
                .as_mut()?
                .proxy_mut()
                .map(|p| p as &mut dyn Node),
        }
    }

    fn stage_wire(&mut self, source: Producer, sub_token: TxToken, frame: CanFrame) {
        let peer_epoch = self.peer_epoch(source);
        self.wire_token = self.wire_token.next();
        self.wire = Some(ActiveWire {
            source,
            peer_epoch,
            sub_token,
            frame,
        });
    }

    fn select_wire(&mut self) {
        if self.wire.is_some() {
            return;
        }
        if let Some(pending) = self.network.as_ref().and_then(Node::pending_tx) {
            let (tok, frame) = (pending.token, *pending.frame);
            self.stage_wire(Producer::Network, tok, frame);
            return;
        }
        if self.link != LinkState::Online {
            return;
        }
        // Give `Producer::Io` fair 1:1 alternating turn-taking against the `1 + 3 * N`
        // explicit/proxy round-robin ring so peer explicit traffic cannot starve I/O.
        if self.io_turn
            && let Some(pending) = self.io.pending_tx()
        {
            let (tok, frame) = (pending.token, *pending.frame);
            self.stage_wire(Producer::Io, tok, frame);
            self.io_turn = false;
            return;
        }
        let explicit_producers = 1 + 3 * N;
        for offset in 0..explicit_producers {
            let index = (self.cursor + offset) % explicit_producers;
            let source = explicit_producer_at(index);
            if let Some(pending) = self.node(source).and_then(Node::pending_tx) {
                let (tok, frame) = (pending.token, *pending.frame);
                self.stage_wire(source, tok, frame);
                self.cursor = (index + 1) % explicit_producers;
                self.io_turn = true;
                return;
            }
        }
        if let Some(pending) = self.io.pending_tx() {
            let (tok, frame) = (pending.token, *pending.frame);
            self.stage_wire(Producer::Io, tok, frame);
            self.io_turn = false;
        }
    }
}

impl<
    const N: usize,
    const C: usize,
    const EXP_CAP: usize,
    const IO_CAP: usize,
    const T: usize,
    const ACK_CAP: usize,
> Node for Scanner<N, C, EXP_CAP, IO_CAP, T, ACK_CAP>
{
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if let Some(net) = &mut self.network
            && net.receive_duplicate(frame)? == DuplicateFrame::Matched
        {
            let link = if net.state() == NetworkState::Online {
                LinkState::Online
            } else {
                LinkState::Offline
            };
            if self.wire.is_some_and(|w| {
                w.source == Producer::Network
                    && net.pending_tx().is_none_or(|p| p.token != w.sub_token)
            }) {
                self.wire = None;
                self.wire_token = self.wire_token.next();
            }
            self.transition_link(link);
            self.select_wire();
            return Ok(());
        }
        if self.link != LinkState::Online {
            return Ok(());
        }
        self.sync_local_status();
        if self.local_server.try_receive(frame)? {
            self.progress();
            return Ok(());
        }
        self.io.on_frame(frame)?;
        for p in self.peers.iter_mut().filter_map(ZeroSlot::as_mut) {
            p.on_frame(self.local, frame)?;
        }
        self.progress();
        Ok(())
    }

    fn on_time(&mut self, now: u64) {
        self.now = self.now.max(now);
        if let Some(net) = &mut self.network {
            net.on_time(self.now);
            let link = if net.state() == NetworkState::Online {
                LinkState::Online
            } else {
                LinkState::Offline
            };
            self.transition_link(link);
            self.select_wire();
        }
        if self.link != LinkState::Online {
            return;
        }
        self.io.on_time(self.now);
        self.local_server.on_time(self.now);
        for p in self.peers.iter_mut().filter_map(ZeroSlot::as_mut) {
            p.on_time(self.now);
        }
        self.progress();
    }

    fn next_deadline(&self) -> Option<u64> {
        let net = self.network.as_ref().and_then(NetworkAccess::next_deadline);
        if self.link != LinkState::Online {
            return net;
        }
        let base = self
            .io
            .next_deadline()
            .into_iter()
            .chain(net)
            .chain(self.local_server.next_deadline());
        let peers = self
            .peers
            .iter()
            .filter_map(ZeroSlot::as_ref)
            .filter_map(Peer::next_deadline);
        base.chain(peers).min()
    }

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        let active = self.wire.as_ref()?;
        Some(PendingTx {
            token: self.wire_token,
            frame: &active.frame,
        })
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        let Some(active) = self.wire else {
            return TxCompletion::Stale;
        };
        if token != self.wire_token {
            return TxCompletion::Stale;
        }
        let forwarded = if self.peer_epoch(active.source) == active.peer_epoch
            && let Some(node) = self.node_mut(active.source)
        {
            node.complete_tx(active.sub_token, outcome)
        } else {
            TxCompletion::Stale
        };
        if active.source == Producer::Local && self.local_server.take_reset() {
            self.reset_requested = true;
            self.reset_network();
            return TxCompletion::Applied;
        }
        let still_same = self.peer_epoch(active.source) == active.peer_epoch
            && self
                .node(active.source)
                .and_then(Node::pending_tx)
                .is_some_and(|p| p.token == active.sub_token);
        if outcome == TxOutcome::Sent || forwarded == TxCompletion::Stale || !still_same {
            self.wire = None;
            self.wire_token = self.wire_token.next();
        }
        self.progress();
        forwarded
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Group2Proxy;
    use crate::io::{AckPolicy, TriggerDirection};
    use core::mem::{MaybeUninit, size_of};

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
    fn default_scanner_footprint_is_compact_for_mcu_targets() {
        let sz = size_of::<Scanner<4, 8, 128, 32, 2, 16>>();
        let peer_sz = size_of::<Option<Peer<128, 2>>>();
        let proxy_sz = size_of::<Option<Group2Proxy<2, 128>>>();
        let io_sz = size_of::<IoScanner<8, 32, 16>>();
        let local_sz = size_of::<LocalServer>();
        let g2_sz = size_of::<crate::Group2Client<64, 16>>();
        let ucmm_sz = size_of::<crate::UcmmClient<64>>();
        assert!(g2_sz <= 512, "Group2Client<64,16>={g2_sz}");
        assert!(ucmm_sz <= 448, "UcmmClient<64>={ucmm_sz}");
        // Must stay comfortably below DN_SCANNER_STORAGE_BYTES (10,240 bytes)
        // and within <= 8.5 KiB on 64-bit.
        assert!(
            sz <= 10_232,
            "Scanner={sz} exceeds FFI DN_SCANNER_STORAGE_BYTES payload (10232)"
        );
        assert!(
            sz <= 8_704,
            "Scanner={sz} (Peer={peer_sz}, Proxy={proxy_sz}, Io={io_sz}, Local={local_sz}, Group2Client={g2_sz}, UcmmClient={ucmm_sz})"
        );
    }

    fn bring_up_mixed_peers(scanner: &mut Scanner<2, 0, 32, 0, 1, 0>) -> u16 {
        bring_up_mixed_peers_with_epr(scanner, [0xe8, 0x03])
    }

    fn bring_up_mixed_peers_with_epr(
        scanner: &mut Scanner<2, 0, 32, 0, 1, 0>,
        epr_le: [u8; 2],
    ) -> u16 {
        let mut ucmm_opened = false;
        let mut group2_allocated = false;
        let mut ucmm_req_id = 0u16;
        for _ in 0..32 {
            if scanner.status(mac(2)) == Some(PeerStatus::OnlineGroup2)
                && scanner.status(mac(3)) == Some(PeerStatus::OnlineUcmm)
            {
                break;
            }
            if let Some(pending) = scanner.pending_tx() {
                let frame = *pending.frame;
                let token = pending.token;
                assert_eq!(
                    scanner.complete_tx(token, TxOutcome::Sent),
                    TxCompletion::Applied
                );
                if frame.id().raw() == 0x781 && frame.data()[0] & 0x3f == 3 && !ucmm_opened {
                    ucmm_opened = true;
                    let src_id = u16::from(frame.data()[3] & 0x0f);
                    ucmm_req_id = 0x600 | (src_id << 6) | 1;
                    scanner
                        .on_frame(&CanFrame::from_raw(0x743, &[1, 0xcb, 0, 4, 6, 0]).unwrap())
                        .unwrap();
                } else if frame.id().raw() == 0x416 && frame.data()[1] == 0x4b && !group2_allocated
                {
                    group2_allocated = true;
                    scanner
                        .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
                        .unwrap();
                } else if frame.id().raw() == ucmm_req_id && frame.data()[1] == 0x10 {
                    scanner
                        .on_frame(
                            &CanFrame::from_raw(
                                0x703,
                                &[frame.data()[0] & 0x40 | 1, 0x90, epr_le[0], epr_le[1]],
                            )
                            .unwrap(),
                        )
                        .unwrap();
                } else if frame.id().raw() == ucmm_req_id && frame.data()[1] == 0x0e {
                    scanner
                        .on_frame(
                            &CanFrame::from_raw(0x703, &[frame.data()[0] & 0x40 | 1, 0x8e, 1, 0])
                                .unwrap(),
                        )
                        .unwrap();
                } else if frame.id().raw() == 0x414 && frame.data()[1] == 0x10 {
                    scanner
                        .on_frame(
                            &CanFrame::from_raw(
                                0x413,
                                &[frame.data()[0], 0x90, epr_le[0], epr_le[1]],
                            )
                            .unwrap(),
                        )
                        .unwrap();
                }
            } else if let Some(dl) = scanner.next_deadline() {
                scanner.on_time(dl);
            } else {
                break;
            }
        }
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineGroup2));
        assert_eq!(scanner.status(mac(3)), Some(PeerStatus::OnlineUcmm));
        ucmm_req_id
    }

    #[test]
    fn scanner_explicit_supports_fragmented_exchange_on_group2_and_ucmm() {
        let mut scanner = Scanner::<2, 0, 32, 0, 1, 0>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.add(mac(3), PeerConfig::default()).unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();
        let ucmm_req_id = bring_up_mixed_peers(&mut scanner);

        // Issue fragmented explicit read on Group 2 peer (MAC 2).
        scanner
            .explicit(mac(2), Request::get_attribute(1, 1, 7))
            .unwrap();
        let g2_req = send(&mut scanner);
        assert_eq!(g2_req.id().raw(), 0x414);
        let hdr = g2_req.data()[0];
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[hdr | 0x80, 0x00, 0x8e, 1, 2, 3, 4, 5]).unwrap())
            .unwrap();
        assert_eq!(send(&mut scanner).data(), &[hdr | 0x80, 0xc0, 0]);
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[hdr | 0x80, 0x81, 6, 7, 8]).unwrap())
            .unwrap();
        assert_eq!(send(&mut scanner).data(), &[hdr | 0x80, 0xc1, 0]);

        assert_eq!(scanner.peek_response_len(mac(2)), Some(8));
        let mut tiny = [0u8; 4];
        assert_eq!(
            scanner.take_response(mac(2), &mut tiny),
            Err(ScannerError::BufferTooSmall { required: 8 })
        );
        let mut out = [0u8; 16];
        assert_eq!(scanner.take_response(mac(2), &mut out), Ok(Some(8)));
        assert_eq!(&out[..8], &[1, 2, 3, 4, 5, 6, 7, 8]);

        // Issue unfragmented explicit read on UCMM peer (MAC 3).
        scanner
            .explicit(mac(3), Request::get_attribute(1, 1, 1))
            .unwrap();
        let ucmm_req = send(&mut scanner);
        assert_eq!(ucmm_req.id().raw(), ucmm_req_id);
        scanner
            .on_frame(
                &CanFrame::from_raw(0x703, &[ucmm_req.data()[0] & 0x40 | 1, 0x8e, 0x34, 0x12])
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(scanner.take_response(mac(3), &mut out), Ok(Some(2)));
        assert_eq!(&out[..2], &[0x34, 0x12]);
    }

    #[test]
    fn init_in_place_and_unified_node_token_invalidation() {
        let mut slot = MaybeUninit::<Scanner<2, 2, 64, 16, 2, 0>>::uninit();
        let scanner = Scanner::init_in_place(&mut slot, mac(3));
        scanner.start_network(0x1234, 0x0102_0304);
        assert_eq!(
            scanner.set_link_state(LinkState::Online),
            Err(ScannerError::Busy)
        );

        let p0 = scanner.pending_tx().unwrap();
        let (t0, f0) = (p0.token, *p0.frame);
        assert_eq!(f0.id().raw(), 0x41f);
        assert_eq!(
            scanner.complete_tx(t0.next(), TxOutcome::Sent),
            TxCompletion::Stale
        );
        scanner.bus_off();
        assert_eq!(scanner.local_server.bus_off_counter(), 1);
        assert_eq!(
            scanner.complete_tx(t0, TxOutcome::Sent),
            TxCompletion::Stale
        );
        scanner.reset_network();
        assert_eq!(
            scanner.local_server.bus_off_counter(),
            1,
            "restarting admission must not count the same bus-off twice"
        );
        let p1 = scanner.pending_tx().unwrap();
        let t1 = p1.token;
        assert_ne!(t1, t0);
        assert_eq!(
            scanner.complete_tx(t1, TxOutcome::Sent),
            TxCompletion::Applied
        );
    }

    #[test]
    fn group2_reconcile_0b_02_immediately_reallocates_after_release() {
        // Vol. 3 Ed. 1.16 §3-5.2: 0x0B/0x02 during Group 2 Allocate releases
        // prior ownership and immediately issues a fresh Allocate without
        // waiting a retry_ms recovery interval.
        let mut scanner = Scanner::<1, 1, 32, 8, 1, 0>::new(mac(1));
        scanner
            .add(
                mac(2),
                PeerConfig {
                    retry_ms: 5_000,
                    heartbeat_ms: 500,
                },
            )
            .unwrap();
        scanner
            .configure_io(IoChannelConfig::poll(mac(2), 2, 2, 50, 50))
            .unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();

        // Two unanswered UCMM Opens -> Group 2 Allocate.
        let open0 = send(&mut scanner);
        assert_eq!(open0.id().raw(), 0x781);
        scanner.on_time(1_000);
        let open1 = send(&mut scanner);
        assert_eq!(open1.id().raw(), 0x781);
        scanner.on_time(2_000);

        let alloc1 = send(&mut scanner);
        assert_eq!(
            alloc1,
            CanFrame::from_raw(0x416, &[1, 0x4b, 3, 1, 3, 1]).unwrap()
        );
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Allocating));

        // Target replies 0x0B / 0x02 (Already In Requested Mode).
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0x94, 0x0b, 0x02]).unwrap())
            .unwrap();

        // Scanner immediately sends Release on Group 2 Port 6.
        let release = send(&mut scanner);
        assert_eq!(release.id().raw(), 0x416);
        assert_eq!(&release.data()[1..], &[0x4c, 3, 1, 3]);

        // Release succeeds -> Scanner immediately sends fresh Allocate at t=2000 (no 5000ms wait!).
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[release.data()[0], 0xcc]).unwrap())
            .unwrap();
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Allocating));
        let alloc2 = send(&mut scanner);
        assert_eq!(
            alloc2,
            CanFrame::from_raw(0x416, &[1, 0x4b, 3, 1, 3, 1]).unwrap()
        );

        // Second Allocate succeeds -> moves directly to Configuring.
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Configuring));
    }

    #[test]
    fn remove_immediately_reclaims_peer_slot_and_clears_deadline_after_release() {
        let mut scanner = Scanner::<1, 0, 32, 0, 1, 0>::new(mac(1));
        let cfg = PeerConfig {
            retry_ms: 5_000,
            heartbeat_ms: 500,
        };
        scanner.add(mac(2), cfg).unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();

        let _ = send(&mut scanner);
        scanner.on_time(1_000);
        let _ = send(&mut scanner);
        scanner.on_time(2_000);
        let _ = send(&mut scanner);
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        let set_epr = send(&mut scanner);
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[set_epr.data()[0], 0x90, 0xf4, 1]).unwrap())
            .unwrap();
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineGroup2));

        // Remove MAC 2 -> sends Release, then receives 0xCC.
        scanner.remove(mac(2)).unwrap();
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Removing));
        let release = send(&mut scanner);
        assert_eq!(release.id().raw(), 0x416);
        assert_eq!(&release.data()[1..], &[0x4c, 3, 1, 1]);

        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[release.data()[0], 0xcc]).unwrap())
            .unwrap();

        // Slot must be reclaimed immediately without waiting retry_ms.
        assert_eq!(scanner.status(mac(2)), None);
        assert_eq!(scanner.next_deadline(), None);
        assert_eq!(scanner.add(mac(3), cfg), Ok(()));
    }

    #[test]
    fn group2_peer_online_at_nonzero_clock_initializes_proxy_clock() {
        // Regression for stale clock on proxy construction inside Scanner (Vol. 3 §3-15.2).
        let mut scanner = Scanner::<1, 0, 32, 0, 1, 0>::new(mac(1));
        scanner.on_time(50_000);
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();

        let _ = send(&mut scanner);
        scanner.on_time(51_000);
        let _ = send(&mut scanner);
        scanner.on_time(52_000);
        let _ = send(&mut scanner);
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        let set_epr = send(&mut scanner);
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[set_epr.data()[0], 0x90, 0xe8, 3]).unwrap())
            .unwrap();
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineGroup2));

        // Tool opens immediately before any subsequent scanner.on_time tick.
        scanner
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        assert_eq!(send(&mut scanner).data()[1], 0xcb);

        // Next tick at 52_001 must NOT expire the tool session.
        scanner.on_time(52_001);
        scanner
            .on_frame(&CanFrame::from_raw(0x60a, &[2, 0x0e, 5, 1, 9]).unwrap())
            .unwrap();
        assert_eq!(send(&mut scanner).data(), &[10, 0x8e, 0xc4, 0x09]);
    }

    #[test]
    fn peer_recovery_preserves_staged_cos_ack_payload() {
        // Vol. 3 §3-13.3: reconnecting a peer must resume its COS channel without wiping ack_output.
        let mut scanner = Scanner::<1, 1, 32, 8, 1, 4>::new(mac(1));
        scanner
            .add(
                mac(2),
                PeerConfig {
                    retry_ms: 100,
                    heartbeat_ms: 1_000,
                },
            )
            .unwrap();
        let cos = IoChannelConfig::change_of_state(
            mac(2),
            AckPolicy::Acknowledged { retries: 0 },
            TriggerDirection::InputOnly,
            2,
            0,
            100,
        )
        .with_input_watchdog_ms(200);
        scanner.configure_io(cos).unwrap();
        scanner
            .configure_ack_sizes(
                mac(2),
                IoKind::ChangeOfState,
                AckSizes {
                    produced: 2,
                    consumed: 0,
                },
            )
            .unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();

        // Bring UCMM peer MAC 2 online.
        let open = send(&mut scanner);
        let src = u16::from(open.data()[3] & 0x0f);
        let req_id = 0x600 | (src << 6) | 1;
        scanner
            .on_frame(&CanFrame::from_raw(0x742, &[1, 0xcb, 0, 4, 6, 0]).unwrap())
            .unwrap();
        let alloc = send(&mut scanner);
        assert_eq!(alloc.id().raw(), req_id);
        scanner
            .on_frame(&CanFrame::from_raw(0x702, &[alloc.data()[0] & 0x40 | 1, 0xcb, 0]).unwrap())
            .unwrap();
        // Set explicit EPR (inst 6) and COS EPR (inst 4).
        for _ in 0..2 {
            let set = send(&mut scanner);
            scanner
                .on_frame(
                    &CanFrame::from_raw(0x702, &[set.data()[0] & 0x40 | 1, 0x90, 0x64, 0]).unwrap(),
                )
                .unwrap();
        }
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineUcmm));
        scanner
            .write_ack(mac(2), IoKind::ChangeOfState, &[0xde, 0xad])
            .unwrap();

        // Trigger input watchdog timeout -> peer recovers.
        scanner.on_time(200);
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Recovering));
        // Complete Release + Close teardown.
        let rel = send(&mut scanner);
        scanner
            .on_frame(&CanFrame::from_raw(0x702, &[rel.data()[0] & 0x40 | 1, 0xcc]).unwrap())
            .unwrap();
        let close = send(&mut scanner);
        scanner
            .on_frame(&CanFrame::from_raw(0x742, &[close.data()[0] & 0x40 | 1, 0xcc]).unwrap())
            .unwrap();

        // Advance past retry_ms and reconnect MAC 2.
        scanner.on_time(300);
        let open2 = send(&mut scanner);
        let src2 = u16::from(open2.data()[3] & 0x0f);
        let req_id2 = 0x600 | (src2 << 6) | 1;
        scanner
            .on_frame(&CanFrame::from_raw(0x742, &[1, 0xcb, 0, 4, 6, 0]).unwrap())
            .unwrap();
        let alloc2 = send(&mut scanner);
        assert_eq!(alloc2.id().raw(), req_id2);
        scanner
            .on_frame(&CanFrame::from_raw(0x702, &[alloc2.data()[0] & 0x40 | 1, 0xcb, 0]).unwrap())
            .unwrap();
        for _ in 0..2 {
            let set = send(&mut scanner);
            scanner
                .on_frame(
                    &CanFrame::from_raw(0x702, &[set.data()[0] & 0x40 | 1, 0x90, 0x64, 0]).unwrap(),
                )
                .unwrap();
        }
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineUcmm));

        // Incoming COS input must receive the preserved [0xde, 0xad] ACK payload.
        scanner
            .on_frame(&CanFrame::from_raw(0x342, &[0x11, 0x22]).unwrap())
            .unwrap();
        let ack = send(&mut scanner);
        assert_eq!(ack.id().raw(), 0x412);
        assert_eq!(ack.data(), &[0xde, 0xad]);
    }

    #[test]
    fn manual_mode_identity_reset_latches_take_reset_and_goes_offline() {
        // CIP Vol. 1 §5A-2.4.1: Identity Reset on manual-mode scanner reports reset via take_reset().
        let mut scanner = Scanner::<1, 0, 32, 0, 1, 0>::new(mac(1));
        scanner
            .configure_local(
                Identity {
                    vendor_id: 0x1234,
                    device_type: 12,
                    product_code: 1,
                    major_revision: 1,
                    minor_revision: 0,
                    serial_number: 42,
                },
                "Scanner",
            )
            .unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();
        scanner.bus_off();
        assert_eq!(scanner.local_server.bus_off_counter(), 1);
        scanner.set_link_state(LinkState::Online).unwrap();

        // Tool (MAC 10) opens local UCMM connection to scanner (MAC 1).
        scanner
            .on_frame(&CanFrame::from_raw(0x78a, &[1, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        assert_eq!(send(&mut scanner).data()[1], 0xcb);

        // Tool sends CIP Identity Reset (0x05) to 0x01/1.
        scanner
            .on_frame(&CanFrame::from_raw(0x60a, &[1, 0x05, 1, 1, 0]).unwrap())
            .unwrap();
        assert!(!scanner.take_reset());
        assert_eq!(scanner.local_server.bus_off_counter(), 1);
        let reply = send(&mut scanner);
        assert_eq!(reply.data(), &[10, 0x85]);
        assert_eq!(
            scanner.local_server.bus_off_counter(),
            0,
            "Identity Reset clears the counter after confirming the reply"
        );
        assert!(
            scanner.take_reset(),
            "manual-mode scanner must latch CIP Reset"
        );
        assert!(!scanner.take_reset());
    }

    #[test]
    fn multicast_non_anchor_attaches_automatically_when_anchor_comes_online() {
        // Vol. 3 §3-12: non-anchor member finishing config before anchor attaches once anchor comes online.
        let mut scanner = Scanner::<2, 2, 32, 8, 1, 0>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.add(mac(3), PeerConfig::default()).unwrap();
        scanner
            .configure_io(IoChannelConfig::multicast_poll(
                mac(2),
                mac(2),
                2,
                2,
                50,
                50,
            ))
            .unwrap();
        scanner
            .configure_io(IoChannelConfig::multicast_poll(
                mac(3),
                mac(2),
                2,
                2,
                50,
                50,
            ))
            .unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();

        // Drive MAC 3 (non-anchor) online first via UCMM, leaving MAC 2 open unanswered until later.
        let mut req2 = None;
        let mut req3 = None;
        for _ in 0..16 {
            if scanner.status(mac(3)) == Some(PeerStatus::OnlineUcmm) {
                break;
            }
            let f = send(&mut scanner);
            if f.id().raw() == 0x781 && f.data()[0] & 0x3f == 3 {
                let src = u16::from(f.data()[3] & 0x0f);
                req3 = Some(0x600 | (src << 6) | 1);
                scanner
                    .on_frame(&CanFrame::from_raw(0x743, &[1, 0xcb, 0, 4, 6, 0]).unwrap())
                    .unwrap();
            } else if f.id().raw() == 0x781 && f.data()[0] & 0x3f == 2 {
                let src = u16::from(f.data()[3] & 0x0f);
                req2 = Some(0x600 | (src << 6) | 1);
                // Hold off replying to MAC 2 until MAC 3 is online.
            } else if Some(f.id().raw()) == req3 {
                let xid = f.data()[0] & 0x40;
                if f.data()[1] == 0x4b {
                    scanner
                        .on_frame(&CanFrame::from_raw(0x703, &[xid | 1, 0xcb, 0]).unwrap())
                        .unwrap();
                } else if f.data()[1] == 0x10 {
                    scanner
                        .on_frame(&CanFrame::from_raw(0x703, &[xid | 1, 0x90, 0, 0]).unwrap())
                        .unwrap();
                }
            }
        }
        assert_eq!(scanner.status(mac(3)), Some(PeerStatus::OnlineUcmm));
        assert_eq!(scanner.io_status(mac(3), IoKind::MulticastPoll), None);

        // Now reply to MAC 2 (the anchor) and drive it online.
        scanner
            .on_frame(&CanFrame::from_raw(0x742, &[1, 0xcb, 0, 4, 6, 0]).unwrap())
            .unwrap();
        for _ in 0..16 {
            if scanner.status(mac(2)) == Some(PeerStatus::OnlineUcmm) {
                break;
            }
            let f = send(&mut scanner);
            if Some(f.id().raw()) == req2 {
                let xid = f.data()[0] & 0x40;
                if f.data()[1] == 0x4b {
                    scanner
                        .on_frame(&CanFrame::from_raw(0x702, &[xid | 1, 0xcb, 0]).unwrap())
                        .unwrap();
                } else if f.data()[1] == 0x10 {
                    scanner
                        .on_frame(&CanFrame::from_raw(0x702, &[xid | 1, 0x90, 0, 0]).unwrap())
                        .unwrap();
                }
            }
        }
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineUcmm));
        assert_eq!(
            scanner.io_status(mac(2), IoKind::MulticastPoll),
            Some(IoStatus::Active)
        );
        assert_eq!(
            scanner.io_status(mac(3), IoKind::MulticastPoll),
            Some(IoStatus::Active)
        );
    }

    #[test]
    fn scanner_explicit_timeout_and_completed_response_survive_recovery() {
        // Case 1: explicit request times out -> enter_recovery must preserve ClientError::Timeout.
        let mut scanner = Scanner::<2, 0, 32, 0, 1, 0>::new(mac(1));
        let cfg = PeerConfig {
            retry_ms: 5_000,
            heartbeat_ms: 5_000,
        };
        scanner.add(mac(2), cfg).unwrap();
        scanner.add(mac(3), cfg).unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();
        let ucmm_req_id = bring_up_mixed_peers_with_epr(&mut scanner, [0x88, 0x13]);

        scanner
            .explicit(mac(2), Request::get_attribute(1, 1, 1))
            .unwrap();
        let req = send(&mut scanner);
        assert_eq!(req.id().raw(), 0x414);
        scanner.on_time(scanner.now + 1_000);
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Recovering));
        // Drain MAC 2's recovery Release frame (0x416) before issuing Case 2 on MAC 3.
        let release_frame = send(&mut scanner);
        assert_eq!(release_frame.id().raw(), 0x416);
        let mut out = [0u8; 16];
        assert_eq!(
            scanner.take_response(mac(2), &mut out),
            Err(ScannerError::Protocol(ClientError::Timeout))
        );
        assert_eq!(scanner.take_response(mac(2), &mut out), Ok(None));

        // Case 2: explicit response completes on UCMM peer, then link drops before take_response.
        scanner
            .explicit(mac(3), Request::get_attribute(1, 1, 1))
            .unwrap();
        let ucmm_req = send(&mut scanner);
        assert_eq!(ucmm_req.id().raw(), ucmm_req_id);
        scanner
            .on_frame(
                &CanFrame::from_raw(0x703, &[ucmm_req.data()[0] & 0x40 | 1, 0x8e, 0xab, 0xcd])
                    .unwrap(),
            )
            .unwrap();
        // Trigger offline recovery BEFORE consuming the response.
        scanner.set_link_state(LinkState::Offline).unwrap();
        assert_eq!(scanner.peek_response_len(mac(3)), Some(2));
        let mut tiny = [0u8; 1];
        assert_eq!(
            scanner.take_response(mac(3), &mut tiny),
            Err(ScannerError::BufferTooSmall { required: 2 })
        );
        assert_eq!(scanner.take_response(mac(3), &mut out), Ok(Some(2)));
        assert_eq!(&out[..2], &[0xab, 0xcd]);
        assert_eq!(scanner.take_response(mac(3), &mut out), Ok(None));
    }

    #[test]
    fn scanner_group2_completed_response_survives_recovery() {
        let mut scanner = Scanner::<1, 0, 32, 0, 1, 0>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();
        let mut g2_alloc = false;
        for _ in 0..32 {
            if scanner.status(mac(2)) == Some(PeerStatus::OnlineGroup2) {
                break;
            }
            if let Some(p) = scanner.pending_tx() {
                let f = *p.frame;
                let tok = p.token;
                assert_eq!(
                    scanner.complete_tx(tok, TxOutcome::Sent),
                    TxCompletion::Applied
                );
                if f.id().raw() == 0x416 && f.data()[1] == 0x4b && !g2_alloc {
                    g2_alloc = true;
                    scanner
                        .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
                        .unwrap();
                } else if f.id().raw() == 0x414 && f.data()[1] == 0x10 {
                    scanner
                        .on_frame(
                            &CanFrame::from_raw(0x413, &[f.data()[0], 0x90, 0x88, 0x13]).unwrap(),
                        )
                        .unwrap();
                }
            } else if let Some(dl) = scanner.next_deadline() {
                scanner.on_time(dl);
            }
        }
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineGroup2));
        scanner
            .explicit(mac(2), Request::get_attribute(1, 1, 1))
            .unwrap();
        let g2_req = send(&mut scanner);
        assert_eq!(g2_req.id().raw(), 0x414);
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[g2_req.data()[0], 0x8e, 0x12, 0x34]).unwrap())
            .unwrap();
        // Force peer recovery while Group 2 explicit response is still unconsumed.
        scanner.recover(0, ClientError::Timeout);
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Recovering));
        scanner.set_link_state(LinkState::Offline).unwrap();
        assert_eq!(scanner.peek_response_len(mac(2)), Some(2));
        let mut out = [0u8; 16];
        assert_eq!(scanner.take_response(mac(2), &mut out), Ok(Some(2)));
        assert_eq!(&out[..2], &[0x12, 0x34]);
    }

    #[test]
    fn early_write_output_and_write_ack_staging_before_attach_peer_io() {
        let mut scanner = Scanner::<1, 2, 32, 8, 1, 4>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        let poll = IoChannelConfig::poll(mac(2), 2, 2, 50, 50);
        let cos = IoChannelConfig::change_of_state(
            mac(2),
            AckPolicy::Acknowledged { retries: 0 },
            TriggerDirection::InputOnly,
            2,
            0,
            100,
        );
        scanner.configure_io(poll).unwrap();
        scanner.configure_io(cos).unwrap();
        scanner
            .configure_ack_sizes(
                mac(2),
                IoKind::ChangeOfState,
                AckSizes {
                    produced: 2,
                    consumed: 0,
                },
            )
            .unwrap();

        // Still not attached yet -> io_status is None, but staged writes succeed and validate sizes.
        assert_eq!(scanner.io_status(mac(2), IoKind::Poll), None);
        assert_eq!(
            scanner.write_output(mac(2), IoKind::Poll, &[1, 2, 3]),
            Err(ScannerError::Io(IoError::InvalidSize))
        );
        assert_eq!(
            scanner.write_ack(mac(2), IoKind::ChangeOfState, &[1, 2, 3]),
            Err(ScannerError::Io(IoError::InvalidSize))
        );
        scanner
            .write_output(mac(2), IoKind::Poll, &[0x12, 0x34])
            .unwrap();
        scanner
            .write_ack(mac(2), IoKind::ChangeOfState, &[0xbe, 0xef])
            .unwrap();

        // Offline -> Online cycle before attachment must preserve staged payloads.
        scanner.set_link_state(LinkState::Online).unwrap();
        scanner.set_link_state(LinkState::Offline).unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();
        // Peer entered Recovering (retry_ms = 1_000) on Offline; advance to retry deadline.
        scanner.on_time(1_000);

        // Bring Group 2 peer online and verify staged Poll output & COS ACK are emitted.
        let _ = send(&mut scanner);
        scanner.on_time(2_000);
        let _ = send(&mut scanner);
        scanner.on_time(3_000);
        let alloc = send(&mut scanner);
        assert_eq!(alloc.id().raw(), 0x416);
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        // Config steps: instance 1 EPR, Poll EPR, COS EPR (3 steps).
        for _ in 0..3 {
            let set = send(&mut scanner);
            scanner
                .on_frame(&CanFrame::from_raw(0x413, &[set.data()[0], 0x90, 50, 0]).unwrap())
                .unwrap();
        }
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineGroup2));
        let poll_cmd = send(&mut scanner);
        assert_eq!(poll_cmd.id().raw(), 0x415);
        assert_eq!(poll_cmd.data(), &[0x12, 0x34]);

        scanner
            .on_frame(&CanFrame::from_raw(0x342, &[0x55, 0x66]).unwrap())
            .unwrap();
        let cos_ack = send(&mut scanner);
        assert_eq!(cos_ack.id().raw(), 0x412);
        assert_eq!(cos_ack.data(), &[0xbe, 0xef]);
    }

    fn bring_up_three_peers_for_io_test(scanner: &mut Scanner<3, 1, 32, 8, 1, 0>) {
        let mut g2_alloc = false;
        let mut ucmm_req = [0u16; 5];
        for _ in 0..48 {
            if scanner.status(mac(2)) == Some(PeerStatus::OnlineGroup2)
                && scanner.status(mac(3)) == Some(PeerStatus::OnlineUcmm)
                && scanner.status(mac(4)) == Some(PeerStatus::OnlineUcmm)
            {
                break;
            }
            if let Some(p) = scanner.pending_tx() {
                let f = *p.frame;
                let tok = p.token;
                assert_eq!(
                    scanner.complete_tx(tok, TxOutcome::Sent),
                    TxCompletion::Applied
                );
                if f.id().raw() == 0x781 {
                    let target = f.data()[0] & 0x3f;
                    if target == 3 || target == 4 {
                        let src = u16::from(f.data()[3] & 0x0f);
                        ucmm_req[usize::from(target)] = 0x600 | (src << 6) | 1;
                        scanner
                            .on_frame(
                                &CanFrame::from_raw(
                                    0x740 | u16::from(target),
                                    &[1, 0xcb, 0, 4, 6, 0],
                                )
                                .unwrap(),
                            )
                            .unwrap();
                    }
                } else if f.id().raw() == 0x416 && !g2_alloc {
                    g2_alloc = true;
                    scanner
                        .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
                        .unwrap();
                } else if f.id().raw() == 0x414 && f.data()[1] == 0x10 {
                    scanner
                        .on_frame(&CanFrame::from_raw(0x413, &[f.data()[0], 0x90, 10, 0]).unwrap())
                        .unwrap();
                } else {
                    for m in [3usize, 4usize] {
                        if f.id().raw() == ucmm_req[m] {
                            let rsp_id = 0x700 | u16::try_from(m).unwrap();
                            let hdr = (f.data()[0] & 0x40) | 1;
                            let reply_svc = f.data()[1] | 0x80;
                            let payload = if f.data()[1] == 0x0e {
                                &[hdr, reply_svc, 1, 0][..]
                            } else {
                                &[hdr, reply_svc, 0xe8, 3][..]
                            };
                            scanner
                                .on_frame(&CanFrame::from_raw(rsp_id, payload).unwrap())
                                .unwrap();
                        }
                    }
                }
            } else if let Some(dl) = scanner.next_deadline() {
                scanner.on_time(dl);
            }
        }
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineGroup2));
        assert_eq!(scanner.status(mac(3)), Some(PeerStatus::OnlineUcmm));
        assert_eq!(scanner.status(mac(4)), Some(PeerStatus::OnlineUcmm));
    }

    #[test]
    fn producer_io_fair_scheduling_prevents_starvation_by_peer_explicit_traffic() {
        let mut scanner = Scanner::<3, 1, 32, 8, 1, 0>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.add(mac(3), PeerConfig::default()).unwrap();
        scanner.add(mac(4), PeerConfig::default()).unwrap();
        scanner
            .configure_io(IoChannelConfig::poll(mac(2), 2, 2, 10, 50))
            .unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();
        bring_up_three_peers_for_io_test(&mut scanner);

        // Drain the initial Poll frame so we start from a known alternating baseline.
        let init_poll = send(&mut scanner);
        assert_eq!(init_poll.id().raw(), 0x415);
        scanner
            .on_frame(&CanFrame::from_raw(0x3c2, &[1, 2]).unwrap())
            .unwrap();

        // Simultaneously trigger Poll (Io) AND two peer explicit requests (MAC 3, MAC 4).
        scanner.on_time(scanner.now + 10);
        scanner
            .explicit(mac(3), Request::get_attribute(1, 1, 1))
            .unwrap();
        scanner
            .explicit(mac(4), Request::get_attribute(1, 1, 1))
            .unwrap();

        // Explicit ran after initial Poll so `io_turn` is true; Io MUST go first, then explicit, then Io!
        let f0 = send(&mut scanner);
        assert_eq!(
            f0.id().raw(),
            0x415,
            "Io must not be queued behind all peer explicit slots"
        );
        scanner
            .on_frame(&CanFrame::from_raw(0x3c2, &[1, 2]).unwrap())
            .unwrap();
        scanner.on_time(scanner.now + 10);

        let f1 = send(&mut scanner);
        assert_ne!(
            f1.id().raw(),
            0x415,
            "Explicit must get a fair turn after Io"
        );

        let f2 = send(&mut scanner);
        assert_eq!(
            f2.id().raw(),
            0x415,
            "Io must alternate 1:1 with peer explicit traffic"
        );
    }

    #[test]
    fn local_server_extended_status_updates_on_on_time_and_transition_without_on_frame() {
        let mut scanner = Scanner::<1, 1, 32, 8, 1, 0>::new(mac(1));
        scanner
            .configure_local(
                Identity {
                    vendor_id: 1,
                    device_type: 12,
                    product_code: 2,
                    major_revision: 1,
                    minor_revision: 0,
                    serial_number: 3,
                },
                "Scanner",
            )
            .unwrap();
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner
            .configure_io(IoChannelConfig::poll(mac(2), 2, 2, 50, 20))
            .unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();

        // Bring MAC 2 online (Group 2).
        let _ = send(&mut scanner);
        scanner.on_time(1_000);
        let _ = send(&mut scanner);
        scanner.on_time(2_000);
        let _ = send(&mut scanner);
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        for _ in 0..2 {
            let set = send(&mut scanner);
            scanner
                .on_frame(&CanFrame::from_raw(0x413, &[set.data()[0], 0x90, 50, 0]).unwrap())
                .unwrap();
        }
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineGroup2));

        // Send Poll command so channel enters waiting-for-reply, then expire it via on_time ONLY.
        let poll_cmd = send(&mut scanner);
        assert_eq!(poll_cmd.id().raw(), 0x415);
        scanner.on_time(2_020);
        assert_eq!(
            scanner.io_status(mac(2), IoKind::Poll),
            Some(IoStatus::Suspended)
        );
        // local_server.status() must reflect IoFault immediately on on_time without an incoming frame.
        assert_eq!(
            scanner.local_server.status(),
            IdentityStatus::EMPTY
                .with_extended(devicenet_core::protocol::IdentityExtStatus::IoFault)
        );
        // Going offline updates local_server.status() to NoIo immediately as well.
        scanner.set_link_state(LinkState::Offline).unwrap();
        assert_eq!(
            scanner.local_server.status(),
            IdentityStatus::EMPTY.with_extended(devicenet_core::protocol::IdentityExtStatus::NoIo)
        );
    }

    #[test]
    fn configure_io_rejects_cyclic_input_only_with_zero_interval() {
        let mut scanner = Scanner::<1, 1, 32, 8, 1, 0>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        let invalid = IoChannelConfig::cyclic(
            mac(2),
            AckPolicy::Unacknowledged,
            TriggerDirection::InputOnly,
            2,
            0,
            0,
        );
        assert_eq!(scanner.configure_io(invalid), Err(ScannerError::Invalid));
    }

    #[test]
    fn bus_off_ignores_offline_manual_and_already_faulted_managed_states() {
        // Vol. 3 Ed. 1.16 §2-3.1 Table 2-3.1, §5-4.2.4: only active-state transitions count.
        let mut manual = Scanner::<1, 0, 32, 0, 1, 0>::new(mac(1));
        manual.bus_off();
        assert_eq!(
            manual.local_server.bus_off_counter(),
            0,
            "manual offline bus_off must not increment 0x03/1/4"
        );
        manual.set_link_state(LinkState::Online).unwrap();
        manual.bus_off();
        assert_eq!(
            manual.local_server.bus_off_counter(),
            1,
            "manual online bus_off must increment 0x03/1/4 once"
        );
        manual.bus_off();
        assert_eq!(
            manual.local_server.bus_off_counter(),
            1,
            "repeated manual bus_off while offline must not increment 0x03/1/4"
        );

        let mut managed = Scanner::<1, 0, 32, 0, 1, 0>::new(mac(2));
        managed.start_network(0x1234, 0x0102_0304);
        assert_eq!(
            managed.network_state(),
            Some(NetworkState::Checking),
            "managed scanner starts in Checking"
        );
        managed.bus_off();
        assert_eq!(
            managed.network_state(),
            Some(NetworkState::CommunicationFault),
            "bus_off from Checking enters CommunicationFault"
        );
        assert_eq!(
            managed.local_server.bus_off_counter(),
            1,
            "bus_off from Checking increments 0x03/1/4"
        );
        managed.bus_off();
        assert_eq!(
            managed.local_server.bus_off_counter(),
            1,
            "repeated bus_off while CommunicationFault must not increment 0x03/1/4"
        );

        managed.reset_network();
        for ts in [1_000u64, 2_000] {
            let _ = send(&mut managed);
            managed.on_time(ts);
        }
        assert_eq!(
            managed.network_state(),
            Some(NetworkState::Online),
            "managed scanner reaches Online after DupMAC checks"
        );
        managed.bus_off();
        assert_eq!(
            managed.network_state(),
            Some(NetworkState::CommunicationFault),
            "bus_off from Online enters CommunicationFault"
        );
        assert_eq!(
            managed.local_server.bus_off_counter(),
            2,
            "bus_off from Online increments 0x03/1/4"
        );
        managed.bus_off();
        assert_eq!(
            managed.local_server.bus_off_counter(),
            2,
            "second bus_off while CommunicationFault must not increment 0x03/1/4"
        );
    }

    #[test]
    fn complete_tx_returns_stale_when_inner_producer_expires() {
        let mut scanner = Scanner::<1, 1, 32, 8, 1, 0>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner
            .configure_io(IoChannelConfig::poll(mac(2), 2, 2, 50, 20))
            .unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();

        // Bring MAC 2 online via Group 2 Only fallback with Poll attached so a proxy is active.
        let _ = send(&mut scanner);
        scanner.on_time(1_000);
        let _ = send(&mut scanner);
        scanner.on_time(2_000);
        let alloc = send(&mut scanner);
        assert_eq!(alloc.id().raw(), 0x416, "Group 2 allocate request");
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0]).unwrap())
            .unwrap();
        for _ in 0..2 {
            let set = send(&mut scanner);
            scanner
                .on_frame(&CanFrame::from_raw(0x413, &[set.data()[0], 0x90, 50, 0]).unwrap())
                .unwrap();
        }
        assert_eq!(
            scanner.status(mac(2)),
            Some(PeerStatus::OnlineGroup2),
            "peer must be OnlineGroup2"
        );

        // Transmit Poll #1 with no response so its I/O watchdog is armed.
        let poll_cmd = send(&mut scanner);
        assert_eq!(poll_cmd.id().raw(), 0x415, "initial Poll command");

        // A third-party tool opens a Group 2 Proxy session -> `Producer::Proxy(0)` is staged
        // in `self.wire`.
        scanner
            .on_frame(&CanFrame::from_raw(0x78a, &[2, 0x4b, 0, 0x30]).unwrap())
            .unwrap();
        let staged = scanner.pending_tx().unwrap();
        let stale_tok = staged.token;
        assert_eq!(staged.frame.data()[1], 0xcb, "proxy Open reply staged");

        // Before `complete_tx` arrives, the Poll watchdog expires and triggers peer recovery,
        // dropping `Producer::Proxy(0)` while `self.wire` still holds its stale entry.
        scanner.on_time(2_500);
        assert_eq!(
            scanner.status(mac(2)),
            Some(PeerStatus::Recovering),
            "Poll timeout must move peer to Recovering and drop Group2Proxy"
        );
        assert_eq!(
            scanner.complete_tx(stale_tok, TxOutcome::Sent),
            TxCompletion::Stale,
            "complete_tx must propagate Stale when inner Proxy producer was retired"
        );

        // Scanner must immediately advance to the teardown Group 2 Release frame on a fresh token.
        let next = scanner.pending_tx().unwrap();
        let next_tok = next.token;
        assert_ne!(next_tok, stale_tok, "next frame must carry a new token");
        assert_eq!(next.frame.id().raw(), 0x416, "teardown Release staged");
        assert_eq!(
            scanner.complete_tx(next_tok, TxOutcome::Sent),
            TxCompletion::Applied,
            "fresh teardown frame completion must apply"
        );
    }

    #[test]
    fn configure_io_rejects_removing_peer_and_stays_atomic_on_stage_failure() {
        // Part A: Removing a peer in Discovering keeps raw peer.status == Discovering while
        // status(remote) == Removing; configure_io must reject with Busy.
        let mut scanner = Scanner::<2, 1, 32, 8, 1, 0>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();
        let open = send(&mut scanner);
        assert_eq!(open.id().raw(), 0x781, "UCMM Open sent for MAC 2");
        scanner.remove(mac(2)).unwrap();
        assert_eq!(
            scanner.status(mac(2)),
            Some(PeerStatus::Removing),
            "peer must report Removing"
        );
        let removing_poll = IoChannelConfig::poll(mac(2), 2, 2, 50, 50);
        assert_eq!(
            scanner.configure_io(removing_poll),
            Err(ScannerError::Busy),
            "configure_io must reject a peer in Removing state"
        );
        assert!(
            scanner.channels[0].is_none(),
            "rejected configure_io must not mutate scanner.channels"
        );

        // Part B: If IoScanner::stage_channel fails (Full), scanner.channels must stay untouched.
        let mut atomic = Scanner::<2, 1, 32, 8, 1, 0>::new(mac(1));
        atomic.add(mac(2), PeerConfig::default()).unwrap();
        atomic.add(mac(3), PeerConfig::default()).unwrap();
        atomic
            .io
            .attach_established(IoChannelConfig::poll(mac(2), 2, 2, 50, 50))
            .unwrap();
        let overflow_poll = IoChannelConfig::poll(mac(3), 2, 2, 50, 50);
        assert_eq!(
            atomic.configure_io(overflow_poll),
            Err(ScannerError::Io(IoError::Full)),
            "stage_channel failure must propagate IoError::Full"
        );
        assert!(
            atomic.channels[0].is_none(),
            "failed stage_channel must leave scanner.channels untouched"
        );
    }

    #[test]
    fn configure_ack_sizes_rejects_in_flight_tx_and_preserves_channel_state() {
        let mut scanner = Scanner::<1, 1, 32, 8, 1, 4>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        let cos = IoChannelConfig::change_of_state(
            mac(2),
            AckPolicy::Acknowledged { retries: 0 },
            TriggerDirection::Bidirectional,
            2,
            2,
            100,
        )
        .with_reply_timeout_ms(50)
        .with_input_watchdog_ms(10);
        scanner.configure_io(cos).unwrap();
        let initial_ack = AckSizes {
            produced: 2,
            consumed: 0,
        };
        scanner
            .configure_ack_sizes(mac(2), IoKind::ChangeOfState, initial_ack)
            .unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();

        // Bring MAC 2 online via UCMM (explicit EPR + Poll/COS output EPR + COS input EPR = 3 steps).
        let open = send(&mut scanner);
        let src = u16::from(open.data()[3] & 0x0f);
        let req_id = 0x600 | (src << 6) | 1;
        scanner
            .on_frame(&CanFrame::from_raw(0x742, &[1, 0xcb, 0, 4, 6, 0]).unwrap())
            .unwrap();
        let alloc = send(&mut scanner);
        assert_eq!(alloc.id().raw(), req_id, "UCMM allocate request");
        scanner
            .on_frame(&CanFrame::from_raw(0x702, &[alloc.data()[0] & 0x40 | 1, 0xcb, 0]).unwrap())
            .unwrap();
        for _ in 0..3 {
            let set = send(&mut scanner);
            scanner
                .on_frame(
                    &CanFrame::from_raw(0x702, &[set.data()[0] & 0x40 | 1, 0x90, 100, 0]).unwrap(),
                )
                .unwrap();
        }
        assert_eq!(
            scanner.status(mac(2)),
            Some(PeerStatus::OnlineUcmm),
            "peer must be OnlineUcmm with COS attached"
        );
        // Initial COS production is in flight in IoScanner; expire input watchdog before TX completes.
        assert!(
            scanner.io.pending_tx().is_some(),
            "COS production must be in flight"
        );
        scanner.on_time(10);
        assert_eq!(
            scanner.status(mac(2)),
            Some(PeerStatus::Recovering),
            "input watchdog moves peer to Recovering while TX remains in flight"
        );

        let updated_ack = AckSizes {
            produced: 4,
            consumed: 2,
        };
        assert_eq!(
            scanner.configure_ack_sizes(mac(2), IoKind::ChangeOfState, updated_ack),
            Err(ScannerError::Io(IoError::Busy)),
            "configure_ack_sizes must fail with Busy while channel TX is in flight"
        );
        assert_eq!(
            scanner.channels[0].unwrap().ack_sizes,
            initial_ack,
            "failed configure_ack_sizes must not mutate scanner.channels ack_sizes"
        );
        assert_eq!(
            scanner.write_ack(mac(2), IoKind::ChangeOfState, &[1, 2, 3]),
            Err(ScannerError::Io(IoError::InvalidSize)),
            "IoScanner ack_output_size must remain 2 bytes"
        );
    }

    #[test]
    fn attach_single_channel_detaches_on_ack_sizes_failure() {
        let mut scanner = Scanner::<1, 1, 32, 8, 1, 4>::new(mac(1));
        let cos = IoChannelConfig::change_of_state(
            mac(2),
            AckPolicy::Acknowledged { retries: 0 },
            TriggerDirection::Bidirectional,
            2,
            2,
            100,
        )
        .with_reply_timeout_ms(50);
        let bad_entry = ConfiguredChannel {
            config: cos,
            ack_sizes: AckSizes {
                produced: 5,
                consumed: 0,
            },
        };
        assert_eq!(
            scanner.attach_single_channel(bad_entry),
            Err(ClientError::InvalidRequest),
            "oversized ack_sizes must fail attach_single_channel"
        );
        assert_eq!(
            scanner.io.status(mac(2), IoKind::ChangeOfState),
            None,
            "failed attach_single_channel must roll back attach_established"
        );
        assert!(
            scanner.io.is_empty(),
            "rolled-back IoScanner must not retain detached channel"
        );
    }
}
