//! Statically provisioned multi-node `DeviceNet` scanner engine.

use super::helpers::{
    DYNAMIC_GROUP3_SOURCE_COUNT, DYNAMIC_SOURCE_ID_COUNT, find_free_source, is_group_unavailable,
    next_config_step,
};
use super::peer::{Control, ControlStep, Peer, PeerChannel, PeerFlags};
use super::types::{PeerConfig, PeerStatus, ScannerError};
use crate::io::{
    AckSizes, IoChannelConfig, IoError, IoKind, IoMode, IoScanner, IoStatus, StrobeOutput,
};
use crate::local::LocalServer;
use crate::mac_index::{MacIndex, SlotId};
use crate::{ClientError, LinkState, ZeroSlot};
use core::fmt;
use devicenet_core::protocol::{AllocationChoice, IdentityStatus, attr, can_id, connection};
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

// Vol. 3 §§2-2, 2-7 and 3-15. Each incoming explicit frame belongs to at
// most one of our peers. Group 1/2 responses identify the remote server in
// the CAN ID. A Group 3 tool addressing a proxied server uses the destination
// in the header, while a UCMM response also detects a duplicate proxy by
// source, even if it was addressed to a different controller.
fn explicit_peer(local: MacId, frame: &CanFrame) -> Option<MacId> {
    let id = frame.id();
    if let Some((message, producer)) = can_id::parse_group3(id) {
        if u16::from(message) == can_id::GROUP3_MSG_UCMM_MGMT {
            return Some(producer);
        }
        let target = MacId::new(frame.data().first()? & can_id::MAC_MASK)?;
        return Some(if target == local { producer } else { target });
    }
    if frame.data().len() < 2 || frame.data().first()? & can_id::MAC_MASK != local.get() {
        return None;
    }
    can_id::parse_group1(id)
        .map(|(_, producer)| producer)
        .or_else(|| can_id::parse_group2(id).map(|(remote, _)| remote))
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
/// Address lookups use a fixed 64-byte MAC index. Peers retain their stable
/// allocation slots, including during teardown. The embedded [`IoScanner`]
/// maintains a separate index for the channels associated with each peer.
///
/// # Lifecycle
///
/// 1. Register peers with [`Self::add`], then call [`Self::configure_io`] for
///    each desired connection. Explicit-only scanners may use `C = 0`.
/// 2. Choose [`Self::start_network`] for built-in Duplicate MAC ID checks, or
///    [`Self::set_link_state`] if another component owns network admission.
/// 3. Drive [`Node`] on the CAN mailbox. Deliver receive frames and timer
///    events, then confirm each transmitted frame using its original token.
/// 4. Check [`Self::status`] for explicit availability and [`Self::io_status`]
///    for each I/O channel. A multicast member can wait for its group anchor
///    after the explicit connection has come online.
///
/// See [the scanner example](crate::scanner) for discovery and
/// [`Self::configure_io`] for staging before admission.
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
    peer_by_mac: MacIndex,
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
        let channel_count = self.io.configurations().count();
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
        let mut scanner = Self::offline(local);
        scanner.io.set_empty_address(local);
        scanner
    }

    // Write the I/O scheduler as a constant template, then bind its address
    // directly in the destination. IoScanner::EMPTY checks both I/O capacities.
    #[inline]
    const fn offline(local: MacId) -> Self {
        const {
            assert!(
                EXP_CAP >= 7 && EXP_CAP <= u16::MAX as usize,
                "Scanner explicit capacity EXP_CAP must be in 7..=65535"
            );
        }
        Self {
            local,
            now: 0,
            link: LinkState::Offline,
            reset_requested: false,
            network: None,
            local_server: LocalServer::new(local),
            peers: [const { ZeroSlot::Empty }; N],
            peer_by_mac: MacIndex::EMPTY,
            io: IoScanner::EMPTY,
            reusable_at: [0; DYNAMIC_SOURCE_ID_COUNT as usize],
            cursor: 0,
            io_turn: true,
            wire: None,
            wire_token: TxToken::from_raw(0),
        }
    }

    /// Initializes an offline scanner in caller-owned [`core::mem::MaybeUninit`] storage.
    ///
    /// Uses the same capacity checks as [`Self::new`]. The returned scanner borrows
    /// the slot exclusively. Reinitializing it discards all peers and I/O images.
    #[inline(never)]
    #[must_use]
    pub fn init_in_place(slot: &mut core::mem::MaybeUninit<Self>, local: MacId) -> &mut Self {
        let scanner = slot.write(Self::offline(local));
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
        self.peers
            .iter()
            .filter_map(ZeroSlot::as_ref)
            .map(|p| (p.mac, p.visible_status()))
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
            || self.io.configurations().next().is_some()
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

    fn peer(&self, remote: MacId) -> Option<&Peer<EXP_CAP, T>> {
        self.peers.get(self.peer_by_mac.get(remote)?)?.as_ref()
    }

    fn peer_mut(&mut self, remote: MacId) -> Result<&mut Peer<EXP_CAP, T>, ScannerError> {
        let index = self.peer_by_mac.get(remote).ok_or(ScannerError::Unknown)?;
        self.peers
            .get_mut(index)
            .and_then(ZeroSlot::as_mut)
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
        if self.peer_by_mac.get(remote).is_some() {
            return Err(ScannerError::Duplicate);
        }
        let (index, slot) = self
            .peers
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.is_empty())
            .ok_or(ScannerError::Full)?;
        let id = SlotId::new(index).ok_or(ScannerError::Full)?;
        Peer::insert(slot, remote, config);
        self.peer_by_mac.set(remote, Some(id));
        self.progress();
        Ok(())
    }

    /// Reserves a channel before the peer's predefined connection set is allocated.
    ///
    /// The remote peer must be [`Offline`](PeerStatus::Offline),
    /// [`Discovering`](PeerStatus::Discovering), or [`Recovering`](PeerStatus::Recovering).
    /// Configuration, staged output images and ACK data survive link loss.
    /// Bit-Strobe returns to idle with all bits clear. Call [`Self::write_bit_strobe`]
    /// again to resume sending a bit string. [`Self::io_status`]
    /// stays `None` until the channel attaches, even though the slot counts
    /// toward `C`. A failed call leaves all existing channels intact.
    ///
    /// # Examples
    ///
    /// Stage a Poll output before the first discovery request. A second peer
    /// fits the peer table but needs another channel slot for its own Poll.
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use devicenet_core::MacId;
    /// use devicenet_host::io::{IoChannelConfig, IoKind};
    /// use devicenet_host::scanner::{PeerConfig, Scanner, ScannerError};
    ///
    /// let mut scanner = Scanner::<2, 1>::new(MacId::try_from(1)?);
    /// let a = MacId::try_from(2)?;
    /// let b = MacId::try_from(3)?;
    /// for peer in [a, b] {
    ///     scanner.add(peer, PeerConfig::default())?;
    /// }
    /// scanner.configure_io(IoChannelConfig::poll(a, 2, 2, 50, 40))?;
    /// scanner.write_output(a, IoKind::Poll, &[0x12, 0x34])?;
    /// assert_eq!(scanner.io_status(a, IoKind::Poll), None);
    /// assert_eq!(scanner.configure_io(IoChannelConfig::poll(b, 2, 2, 50, 40)),
    ///            Err(ScannerError::Full));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if `cfg.remote` is not registered,
    /// [`ScannerError::Busy`] if allocating, configuring, online or being removed,
    /// [`ScannerError::Invalid`] if timing/size limits fail validation,
    /// [`ScannerError::Duplicate`] if `cfg` conflicts with an existing channel,
    /// or [`ScannerError::Full`] if all `C` channel slots are occupied.
    pub fn configure_io(&mut self, cfg: IoChannelConfig) -> Result<(), ScannerError> {
        self.require_configurable(cfg.remote)?;
        // Vol. 1 §§3-4.5.9, 3-4.5.17: the negotiated EPR and PIT are UINTs.
        if cfg.interval_ms > u32::from(u16::MAX) || cfg.inhibit_ms > u32::from(u16::MAX) {
            return Err(ScannerError::Invalid);
        }
        self.io
            .stage_channel(cfg)
            .map_err(Self::configuration_error)
    }

    fn require_configurable(&self, remote: MacId) -> Result<(), ScannerError> {
        match self.status(remote).ok_or(ScannerError::Unknown)? {
            PeerStatus::Offline | PeerStatus::Discovering | PeerStatus::Recovering => Ok(()),
            _ => Err(ScannerError::Busy),
        }
    }

    fn configuration_error(err: IoError) -> ScannerError {
        match err {
            IoError::InvalidConfig | IoError::InvalidSize => ScannerError::Invalid,
            IoError::Unknown => ScannerError::Unknown,
            IoError::Conflict => ScannerError::Duplicate,
            IoError::Full => ScannerError::Full,
            IoError::Busy => ScannerError::Io(err),
        }
    }

    fn peer_channels(&self, remote: MacId) -> impl Iterator<Item = &IoChannelConfig> {
        self.io
            .indices_for(remote)
            .filter_map(|index| self.io.config_ref(index))
    }

    /// Returns the current lifecycle status for `remote`, if registered.
    #[must_use]
    pub fn status(&self, remote: MacId) -> Option<PeerStatus> {
        self.peer(remote).map(Peer::visible_status)
    }

    /// Returns the most recent [`ClientError`] observed for `remote`, if any.
    #[must_use]
    pub fn last_error(&self, remote: MacId) -> Option<ClientError> {
        self.peer(remote)?.fault
    }

    /// Returns the actual Expected Packet Rate (ms) accepted by an online
    /// peer for the given Connection Object instance, or `None` if unavailable.
    ///
    /// Servers may round the requested interval up (CIP Vol. 1 §3-4.5.9).
    /// A disabled COS heartbeat returns `Some(0)`. Local transmission periods
    /// and input watchdog limits remain those selected by the application.
    #[must_use]
    pub fn negotiated_epr_ms(&self, remote: MacId, instance: u16) -> Option<u16> {
        let peer = self.peer(remote).filter(|p| p.is_online())?;
        peer.negotiated_epr_ms(instance)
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
    /// active link. Invalid identity fields leave the previous link unchanged.
    /// Use [`Self::try_start_network`] to observe validation failures.
    pub fn start_network(&mut self, vendor: u16, serial: u32) {
        let _result = self.try_start_network(vendor, serial);
    }

    /// Starts duplicate-MAC admission after validating the full network identity.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Invalid`] for a reserved vendor or serial number.
    pub fn try_start_network(&mut self, vendor: u16, serial: u32) -> Result<(), ScannerError> {
        self.local_server
            .try_set_network_identity(vendor, serial)
            .map_err(|_invalid| ScannerError::Invalid)?;
        self.transition_link(LinkState::Offline);
        self.wire = None;
        self.wire_token = self.wire_token.next();
        let mut network = NetworkAccess::new(self.local, Some((vendor, serial)));
        network.on_time(self.now);
        self.network = Some(network);
        self.sync_local_status();
        self.select_wire();
        Ok(())
    }

    /// Returns the state of built-in network admission, or `None` in manual mode.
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
    /// Returns [`ScannerError::Invalid`] for invalid identity fields, an invalid Latin-1 product name, or if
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

    /// Records CAN bus-off once for the current admission attempt or online link.
    ///
    /// Withdraw the driver's pending frame before calling. Subsequent completion
    /// for its token returns [`TxCompletion::Stale`]. Resume managed admission
    /// with [`Self::reset_network`], or re-admit externally and call
    /// [`Self::set_link_state`] in manual mode.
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

    /// Restarts managed network admission and invalidates any pending transmission.
    ///
    /// In manual mode this takes the scanner offline. The peer and channel
    /// configuration is retained in both modes.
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

    /// Requests release of the remote endpoint and its channel slots.
    ///
    /// A successful request may complete immediately. Otherwise, keep driving
    /// [`Node`] while [`Self::status`] reports [`PeerStatus::Removing`]. The
    /// address and its slots are reusable when [`Self::status`] returns `None`.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if `remote` is not registered, or
    /// [`ScannerError::Io`] (`IoError::Conflict`) if other peers still consume
    /// a multicast poll command anchored at `remote`.
    pub fn remove(&mut self, remote: MacId) -> Result<(), ScannerError> {
        let index = self.peer_by_mac.get(remote).ok_or(ScannerError::Unknown)?;
        let peer = self
            .peers
            .get_mut(index)
            .and_then(ZeroSlot::as_mut)
            .ok_or(ScannerError::Unknown)?;
        // A multicast group using this peer's CAN address still needs an
        // allocated anchor until its other members have been removed (§3-12).
        if self
            .io
            .configurations()
            .any(|cfg| cfg.remote != remote && cfg.mode == IoMode::MulticastPoll { group: remote })
        {
            return Err(ScannerError::Io(IoError::Conflict));
        }
        peer.flags.set(PeerFlags::WANT_REMOVE);
        self.progress();
        Ok(())
    }

    /// Stages the next output payload for a configured `(remote, kind)` pair.
    ///
    /// Call this after [`Self::configure_io`] to supply the first image before
    /// establishing the connection. All members of a multicast group share
    /// their output. Updating the image leaves an in-flight command intact.
    /// If a multicast anchor is lost, the scanner selects the lowest active
    /// member MAC and rewrites the consumed IDs. It clears the previous group
    /// image to idle. Call this method again to authorize fresh output.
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
        // The staged image affects Identity Status only after transmission.
        self.io.write_output(remote, kind, data)?;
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

    /// Returns the latest complete input payload for `(remote, kind)`.
    ///
    /// `None` means no attached channel or no completed input. `Some(&[])`
    /// means a zero-length input arrived. Check [`Self::io_status`] before
    /// using a retained image from a suspended or timed-out channel.
    #[must_use]
    pub fn input(&self, remote: MacId, kind: IoKind) -> Option<&[u8]> {
        self.io.input(remote, kind)
    }

    /// Configures non-default COS/Cyclic ACK payload sizes before peer allocation.
    ///
    /// Zero-length ACKs are the default (Vol. 3 §§3-13.3, 3-13.5). Configure
    /// the channel first with [`Self::configure_io`], then set these limits before
    /// calling [`Self::write_ack`]. Outgoing ACKs must fit both `IO_CAP` and
    /// `ACK_CAP`. Incoming ACKs must fit `ACK_CAP`. A successful resize clears
    /// the outgoing ACK image.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if the peer or channel is unregistered,
    /// [`ScannerError::Busy`] if allocating, configuring, online or being removed, or
    /// [`ScannerError::Invalid`] for an unacknowledged channel or excessive sizes,
    /// or [`ScannerError::Io`] with [`IoError::Busy`] for an in-flight frame
    /// during recovery. Errors preserve the prior limits and ACK image.
    pub fn configure_ack_sizes(
        &mut self,
        remote: MacId,
        kind: IoKind,
        sizes: AckSizes,
    ) -> Result<(), ScannerError> {
        self.require_configurable(remote)?;
        self.io
            .configure_staged_ack_sizes(remote, kind, sizes)
            .map_err(Self::configuration_error)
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
    /// The request data is encoded during this call. Drive [`Node`] until
    /// [`Self::take_response`] yields the payload or the transaction error.
    /// Each peer permits one application request or unconsumed result at a time.
    /// The scanner owns allocation, release and Connection Delete.
    ///
    /// # Errors
    ///
    /// Returns [`ScannerError::Unknown`] if `remote` is unregistered,
    /// [`ScannerError::Offline`] if not online or being removed,
    /// [`ScannerError::Busy`] if another transaction or unconsumed result is pending,
    /// [`ScannerError::Invalid`] for disallowed connection management services, or
    /// [`ScannerError::Protocol`] if encoding or reserving the route fails.
    pub fn explicit(&mut self, remote: MacId, request: Request<'_>) -> Result<(), ScannerError> {
        let now = self.now;
        self.peer_mut(remote)?.start_app_explicit(request, now)?;
        self.select_wire();
        Ok(())
    }

    /// Returns the length of a successful explicit response without consuming it.
    ///
    /// A zero-length success returns `Some(0)`. An unknown peer, unfinished
    /// request and pending error all yield `None`. Use [`Self::take_response`]
    /// to distinguish them and consume any error.
    #[must_use]
    pub fn peek_response_len(&self, remote: MacId) -> Option<usize> {
        self.peer(remote)?.peek_response_len()
    }

    /// Copies the completed explicit response payload for `remote` into `out`.
    ///
    /// Returns `Ok(None)` until a result is available. On `Ok(Some(n))`,
    /// `out[..n]` contains the service data, excluding the service code. A
    /// completed result survives peer recovery. Consume it before issuing
    /// another [`Self::explicit`] request.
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
        let peer = self.peer_mut(remote)?;
        let result = peer.take_response(out);
        // The application and forwarded requests share the Group 2 buffer.
        // Freeing a reply may unblock a tool, even without a new CAN/timer event.
        if let Some(proxy) = peer.channel.as_mut().and_then(PeerChannel::proxy_mut) {
            proxy.schedule();
            self.select_wire();
        }
        result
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
        if self.link != LinkState::Online || !self.io.is_multicast_anchor(mac) {
            return;
        }

        // Vol. 3 §3-12.3. A lost anchor can no longer supply the command
        // MAC. Pick a live member, never an unrelated device or a peer
        // that is being removed. If none remain, the scheduler stays idle.
        let replacement = self
            .io
            .configurations()
            .filter(|cfg| cfg.mode == IoMode::MulticastPoll { group: mac } && cfg.remote != mac)
            .map(|cfg| cfg.remote)
            .filter(|&remote| {
                matches!(
                    self.io.status(remote, IoKind::MulticastPoll),
                    Some(IoStatus::Active | IoStatus::Suspended)
                ) && self.peer(remote).is_some_and(Peer::is_online)
            })
            .min();
        let Some(new_anchor) = replacement else {
            return;
        };
        self.io.reassign_multicast(mac, new_anchor);
        let now = self.now;
        // Preserve unrelated channels and outstanding application results.
        // Each member rewrites only its multicast consumed ID when idle.
        for idx in 0..C {
            if let Some(cfg) = self.io.configuration_at(idx)
                && cfg.remote != mac
                && cfg.mode == (IoMode::MulticastPoll { group: new_anchor })
                && let Ok(peer) = self.peer_mut(cfg.remote)
                && (peer.is_online() || peer.status == PeerStatus::Configuring)
            {
                peer.flags.set(PeerFlags::REASSIGN_MULTICAST);
                // A peer earlier in the table has already been serviced.
                peer.due = now;
            }
        }
    }

    fn activate_waiting_members(&mut self, mac: MacId) {
        for idx in 0..C {
            let Some(cfg) = self.io.configuration_at(idx) else {
                continue;
            };
            if cfg.remote == mac || cfg.mode != (IoMode::MulticastPoll { group: mac }) {
                continue;
            }
            if let Some(peer_idx) = self.peer_by_mac.get(cfg.remote)
                && self
                    .peer(cfg.remote)
                    .is_some_and(|p| p.is_online() && !p.flags.get(PeerFlags::REASSIGN_MULTICAST))
                && self.io.activate_channel(idx).is_err()
            {
                self.recover(peer_idx, ClientError::Busy);
            }
        }
    }

    fn finish_reassignment(&mut self, mac: MacId, requested: u16) -> Result<(), ClientError> {
        let Some((index, group)) = self.io.multicast_binding(mac) else {
            return Err(ClientError::NotConnected);
        };
        // An old SET can complete after another anchor failure.
        if can_id::Group2Message::MulticastPollCommand
            .can_id(group)
            .raw()
            != requested
        {
            return Ok(());
        }
        let now = self.now;
        let peer = self
            .peer_mut(mac)
            .map_err(|_unknown| ClientError::NotConnected)?;
        peer.flags.clear(PeerFlags::REASSIGN_MULTICAST);
        peer.heartbeat_due(now);
        if group == mac || self.io.active_multicast_anchor(group) {
            self.io
                .activate_channel(index)
                .map_err(|_err| ClientError::Busy)?;
            if group == mac {
                self.activate_waiting_members(mac);
            }
            self.io.schedule();
        }
        Ok(())
    }

    fn attach_peer_io(&mut self, mac: MacId) -> Result<(), ClientError> {
        // Check the unsolicited producer before attaching *any* channel.
        // Never silently extend the caller's watchdog to suit the remote clock.
        if let Some(cfg) = self.peer_channels(mac).find(|cfg| cfg.mode.is_triggered()) {
            self.peer(mac)
                .ok_or(ClientError::NotConnected)?
                .check_input_watchdog(cfg.input_watchdog_ms)?;
        }
        let reassign = self
            .peer(mac)
            .is_some_and(|p| p.flags.get(PeerFlags::REASSIGN_MULTICAST));
        let mut attached_anchor = false;
        for idx in self.io.indices_for(mac) {
            let Some(cfg) = self.io.configuration_at(idx) else {
                continue;
            };
            // Vol. 3 §3-12: a group's address must belong to the controller
            // or to an allocated anchor. Keep early members staged until then.
            if let IoMode::MulticastPoll { group } = cfg.mode {
                if reassign || (group != mac && !self.io.active_multicast_anchor(group)) {
                    continue;
                }
                attached_anchor = group == mac;
            }
            self.io
                .activate_channel(idx)
                .map_err(|_err| ClientError::Busy)?;
        }
        if attached_anchor {
            self.activate_waiting_members(mac);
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
        if let Control::SetAttribute {
            instance: connection::INSTANCE_MULTICAST_POLL,
            attribute: attr::connection::CONSUMED_CONN_ID,
            requested,
        } = op
            && let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut)
            && p.is_online()
            && p.flags.get(PeerFlags::REASSIGN_MULTICAST)
        {
            p.control = Control::Idle;
            result?;
            self.finish_reassignment(mac, requested)?;
            return Ok(ControlStep::Continue);
        }
        let choice = self
            .peer_channels(mac)
            .fold(AllocationChoice::EMPTY, |choice, cfg| {
                choice.union(cfg.mode.allocation_choice())
            });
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

    fn service_peer(&mut self, i: usize) -> Result<(), ClientError> {
        let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut) else {
            return Ok(());
        };
        if let Some(result) = p.take_control_result() {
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
                let next = next_config_step(instance, heartbeat_ms, step, self.peer_channels(mac));
                if let Some((conn_inst, attribute, value)) = next {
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
                if self.io.has_timed_out_io(mac) {
                    return Err(ClientError::Timeout);
                }
                if p.flags.get(PeerFlags::REASSIGN_MULTICAST)
                    && let Some((_, group)) = self.io.multicast_binding(mac)
                {
                    let id = can_id::Group2Message::MulticastPollCommand.can_id(group);
                    match p.send_config_attr(
                        connection::INSTANCE_MULTICAST_POLL,
                        attr::connection::CONSUMED_CONN_ID,
                        id.raw(),
                    ) {
                        Ok(()) | Err(ClientError::Busy) => return Ok(()),
                        Err(err) => return Err(err),
                    }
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
        if !self.io.remove_channels(p.mac) {
            return false;
        }
        // A removing peer keeps its MAC until all its channels have drained.
        let remote = p.mac;
        if let Some(slot) = self.peers.get_mut(i) {
            slot.clear();
            self.peer_by_mac.set(remote, None);
        }
        true
    }

    const fn sync_local_status(&mut self) {
        // The controller originates these I/O connections. They describe its
        // extended status without claiming a third party owns the controller.
        self.local_server
            .set_status(IdentityStatus::EMPTY.with_extended(self.io.extended_status()));
    }

    fn progress_peer(&mut self, i: usize) {
        if self.reclaim_peer(i) {
            return;
        }
        if self.link == LinkState::Online
            && let Err(err) = self.service_peer(i)
        {
            self.recover(i, err);
        }
        self.reclaim_peer(i);
    }

    fn progress(&mut self) {
        for i in 0..N {
            self.progress_peer(i);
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
        if self.local_server.try_receive(frame)? {
            self.select_wire();
            return Ok(());
        }
        // Predefined I/O responses all use Group 1 IDs 12..=15. Route
        // independently of the payload. The same IDs can also be assigned
        // to explicit connections by servers without that I/O service.
        let raw = frame.id().raw();
        let mut status_changed = self.io.receive(frame);
        // RX does not advance time or expire channels. Only the addressed
        // peer can complete a transaction. Timers and shared TX completions
        // still call progress() over the full table.
        if let Some(peer) = explicit_peer(self.local, frame)
            && let Some(i) = self.peer_by_mac.get(peer)
            && let Some(p) = self.peers.get_mut(i).and_then(ZeroSlot::as_mut)
            && (raw >= can_id::GROUP2_BASE || matches!(p.channel, Some(PeerChannel::Ucmm { .. })))
        {
            p.on_frame(self.local, frame)?;
            self.progress_peer(i);
            status_changed = true;
            self.select_wire();
        } else if self.io.pending_tx().is_some() {
            self.select_wire();
        }
        if status_changed {
            self.sync_local_status();
        }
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
    fn dispatch_distinguishes_tool_target_and_response_producer() {
        let local = mac(1);
        let server = mac(2);
        let tool = mac(3);
        let target =
            |raw, data: &[u8]| explicit_peer(local, &CanFrame::from_raw(raw, data).unwrap());
        // Open from tool, proxied fragment and UCMM collision, respectively.
        assert_eq!(target(0x783, &[0x42, 0x4b, 0, 0x30]), Some(server));
        assert_eq!(target(0x603, &[0xc2, 0xc0, 0]), Some(server));
        assert_eq!(target(0x742, &[tool.get(), 0xcb, 0, 4, 6, 0]), Some(server));
        // Dynamic explicit replies from that same tool acting as another peer.
        for id in [0x003, 0x41b, 0x603] {
            assert_eq!(target(id, &[0xc1, 0xc0, 0]), Some(tool));
        }
        assert_eq!(target(0x41b, &[0x42, 0x8e, 0]), None);
        assert_eq!(target(0x7c3, &[0x41, 0x8e, 0]), None);
    }

    #[test]
    fn group_one_explicit_responses_can_use_an_unallocated_poll_identifier() {
        let mut scanner = Scanner::<1, 0>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();
        assert_eq!(send(&mut scanner).data()[3], 0x30);
        scanner
            .on_frame(&CanFrame::from_raw(0x742, &[1, 0x94, 2, 1]).unwrap())
            .unwrap();
        assert_eq!(send(&mut scanner).data()[3], 0);
        scanner
            .on_frame(&CanFrame::from_raw(0x742, &[1, 0xcb, 0, 15, 6, 0]).unwrap())
            .unwrap();
        let set = send(&mut scanner);
        assert_eq!(set.id().raw(), 1);
        let reply = [1 | (set.data()[0] & 0x40), 0x90, 0xe8, 3];
        scanner
            .on_frame(&CanFrame::from_raw(0x3c2, &reply).unwrap())
            .unwrap();
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::OnlineUcmm));
    }

    // Echo the requested UINT for EPR/PIT. Setting the consumed CAN ID
    // is an ordinary Set and therefore has an empty success payload.
    fn setup_reply(id: u16, tx: &CanFrame) -> CanFrame {
        let &[header, 0x10, 5, _, attribute, lo, hi] = tx.data() else {
            panic!("expected an 8/8 connection attribute write")
        };
        let hdr = (header & 0x40) | 1;
        let data: &[u8] = match attribute {
            9 | 17 => &[hdr, 0x90, lo, hi],
            5 => &[hdr, 0x90],
            _ => panic!("unexpected connection attribute"),
        };
        CanFrame::from_raw(id, data).unwrap()
    }

    #[test]
    fn channel_capacity_only_grows_the_embedded_io_scheduler() {
        let scanner_growth =
            size_of::<Scanner<4, 8, 128, 32, 2, 16>>() - size_of::<Scanner<4, 0, 128, 32, 2, 16>>();
        let scheduler_growth =
            size_of::<IoScanner<8, 32, 16>>() - size_of::<IoScanner<0, 32, 16>>();
        assert_eq!(
            scanner_growth, scheduler_growth,
            "configuration must share the scheduler slots"
        );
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

        // A failed local encoding cannot discard the previous ACK receipt.
        assert!(
            scanner
                .explicit(mac(2), Request::get_attribute(0x1234, 1, 1))
                .is_err()
        );
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[hdr | 0x80, 0x81, 6, 7, 8]).unwrap())
            .unwrap();
        assert_eq!(send(&mut scanner).data(), &[hdr | 0x80, 0xc1, 0]);
        assert_eq!(scanner.take_response(mac(2), &mut out), Ok(None));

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
    fn collecting_local_reply_unblocks_queued_tool_immediately() {
        let mut scanner = Scanner::<2, 0, 32, 0, 1, 0>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.add(mac(3), PeerConfig::default()).unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();
        bring_up_mixed_peers(&mut scanner);
        scanner
            .on_frame(&CanFrame::from_raw(0x78b, &[2, 0x4b, 2, 0x30]).unwrap())
            .unwrap();
        assert_eq!(send(&mut scanner).data(), &[11, 0xcb, 0, 4, 1, 0]);
        scanner
            .explicit(mac(2), Request::get_attribute(1, 1, 1))
            .unwrap();
        let hdr = send(&mut scanner).data()[0];
        scanner
            .on_frame(&CanFrame::from_raw(0x60b, &[2, 0x0e, 1, 1, 3]).unwrap())
            .unwrap();
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[hdr, 0x8e, 1, 2]).unwrap())
            .unwrap();
        assert_eq!(
            scanner.take_response(mac(2), &mut []),
            Err(ScannerError::BufferTooSmall { required: 2 })
        );
        assert!(scanner.pending_tx().is_none());
        assert_eq!(scanner.take_response(mac(2), &mut [0; 2]), Ok(Some(2)));
        assert_eq!(send(&mut scanner).data(), &[1, 0x0e, 1, 1, 3]);
    }

    #[test]
    fn duplicate_proxy_retires_peer_without_discarding_fragmented_app_result() {
        let mut scanner = Scanner::<2, 0, 32, 0, 1, 0>::new(mac(1));
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.add(mac(3), PeerConfig::default()).unwrap();
        scanner.set_link_state(LinkState::Online).unwrap();
        bring_up_mixed_peers(&mut scanner);
        scanner
            .explicit(mac(2), Request::get_attribute(1, 1, 7))
            .unwrap();
        let hdr = send(&mut scanner).data()[0] | 0x80;
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[hdr, 0, 0x8e, 6, 1, 2, 3, 4]).unwrap())
            .unwrap();
        send(&mut scanner);
        scanner
            .on_frame(&CanFrame::from_raw(0x413, &[hdr, 0x81, 5, 6]).unwrap())
            .unwrap();
        send(&mut scanner);
        scanner
            .on_frame(&CanFrame::from_raw(0x742, &[4, 0x94, 2, 1]).unwrap())
            .unwrap();
        assert_eq!(scanner.status(mac(2)), Some(PeerStatus::Recovering));
        assert_eq!(scanner.last_error(mac(2)), Some(ClientError::LinkLost));
        assert_eq!(scanner.status(mac(3)), Some(PeerStatus::OnlineUcmm));
        let mut out = [0; 7];
        assert_eq!(scanner.take_response(mac(2), &mut out), Ok(Some(7)));
        assert_eq!(out, [6, 1, 2, 3, 4, 5, 6]);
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
            scanner.on_frame(&setup_reply(0x702, &set)).unwrap();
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
            scanner.on_frame(&setup_reply(0x702, &set)).unwrap();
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
                    minor_revision: 1,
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
    fn multicast_rebinds_two_group2_members_and_uses_the_lowest_live_mac() {
        let mut s = Scanner::<3, 3, 32, 8, 1, 0>::new(mac(1));
        for remote in [4, 2, 3] {
            s.add(mac(remote), PeerConfig::default()).unwrap();
            s.configure_io(IoChannelConfig::multicast_poll(
                mac(remote),
                mac(2),
                1,
                1,
                50,
                20,
            ))
            .unwrap();
        }
        s.set_link_state(LinkState::Online).unwrap();
        for time in [0, 1_000, 2_000] {
            s.on_time(time);
            while let Some(tx) = s.pending_tx() {
                if tx.frame.id().raw() == 0x411 {
                    break;
                }
                let f = send(&mut s);
                if f.id().raw() == 0x781 {
                    continue;
                }
                let reply = (f.id().raw() & !7) | 3;
                let response = if f.data()[1] == 0x4b {
                    CanFrame::from_raw(reply, &[f.data()[0], 0xcb, 0]).unwrap()
                } else {
                    setup_reply(reply, &f)
                };
                s.on_frame(&response).unwrap();
            }
        }
        s.write_output(mac(4), IoKind::MulticastPoll, &[0x55])
            .unwrap();
        // The first production may contain fewer members than the full group.
        while s.pending_tx().is_some() {
            let f = send(&mut s);
            let reply = (f.id().raw() & !7) | 3;
            if f.id().raw() == 0x411 {
                for remote in [2, 3, 4] {
                    s.on_frame(&CanFrame::from_raw(0x300 | remote, &[1]).unwrap())
                        .unwrap();
                }
            } else {
                s.on_frame(&setup_reply(reply, &f)).unwrap();
            }
        }
        s.on_time(2050);
        assert_eq!(send(&mut s).id().raw(), 0x411);
        for remote in [3, 4] {
            s.on_frame(&CanFrame::from_raw(0x300 | remote, &[2]).unwrap())
                .unwrap();
        }
        s.on_time(2070);
        let mut changed = 0;
        for _ in 0..12 {
            if s.pending_frame().is_none() {
                s.on_time(2070);
            }
            let f = send(&mut s);
            match f.id().raw() {
                0x416 => {} // release of the lost peer
                id @ (0x41c | 0x424) => {
                    assert_eq!(&f.data()[1..], &[0x10, 5, 5, 5, 0x19, 4]);
                    changed |= if id == 0x41c { 1 } else { 2 };
                    s.on_frame(&setup_reply((id & !7) | 3, &f)).unwrap();
                }
                0x419 => {
                    assert!(f.data().is_empty());
                    if changed == 3 {
                        break;
                    }
                }
                _ => panic!("unexpected control frame {f:?}"),
            }
        }
        assert_eq!(changed, 3);
        for remote in [3, 4] {
            assert_eq!(s.status(mac(remote)), Some(PeerStatus::OnlineGroup2));
            assert_eq!(
                s.io_status(mac(remote), IoKind::MulticastPoll),
                Some(IoStatus::Active)
            );
        }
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
                    scanner.on_frame(&setup_reply(0x703, &f)).unwrap();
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
                    scanner.on_frame(&setup_reply(0x702, &f)).unwrap();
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
            scanner.on_frame(&setup_reply(0x413, &set)).unwrap();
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
                    scanner.on_frame(&setup_reply(0x413, &f)).unwrap();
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
                    minor_revision: 1,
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
            scanner.on_frame(&setup_reply(0x413, &set)).unwrap();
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
            scanner.on_frame(&setup_reply(0x413, &set)).unwrap();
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
        assert_eq!(scanner.io.configurations().count(), 0, "no slot reserved");

        // Exercise capacity and overlap through the public API. The same
        // channel holds its configuration and image before and after allocation.
        let mut atomic = Scanner::<2, 1, 32, 8, 1, 0>::new(mac(1));
        atomic.add(mac(2), PeerConfig::default()).unwrap();
        atomic.add(mac(3), PeerConfig::default()).unwrap();
        let first = IoChannelConfig::poll(mac(2), 2, 2, 50, 50);
        atomic.configure_io(first).unwrap();
        assert_eq!(atomic.configure_io(first), Err(ScannerError::Duplicate));
        let other = IoChannelConfig::poll(mac(3), 2, 2, 50, 50);
        assert_eq!(atomic.configure_io(other), Err(ScannerError::Full));
        assert_eq!(atomic.io.configuration_at(0), Some(first));
        assert_eq!(
            atomic.write_output(mac(3), IoKind::Poll, &[1]),
            Err(ScannerError::Io(IoError::Unknown))
        );
        atomic.write_output(mac(2), IoKind::Poll, &[0x11]).unwrap();
        atomic.remove(mac(2)).unwrap();
        atomic.configure_io(other).unwrap();
        assert_eq!(atomic.io.configuration_at(0), Some(other));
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
        .with_input_watchdog_ms(110);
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
            scanner.on_frame(&setup_reply(0x702, &set)).unwrap();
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
        scanner.on_time(110);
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
            scanner.write_ack(mac(2), IoKind::ChangeOfState, &[1, 2]),
            Ok(())
        );
        assert_eq!(
            scanner.write_ack(mac(2), IoKind::ChangeOfState, &[1, 2, 3]),
            Err(ScannerError::Io(IoError::InvalidSize)),
            "outgoing ACK size must remain 2 bytes"
        );
    }

    #[test]
    fn staged_ack_limits_are_validated_before_activation_and_do_not_leak_across_reuse() {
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
        .with_reply_timeout_ms(50);
        scanner.configure_io(cos).unwrap();
        let kind = IoKind::ChangeOfState;
        scanner
            .configure_ack_sizes(
                mac(2),
                kind,
                AckSizes {
                    produced: 2,
                    consumed: 1,
                },
            )
            .unwrap();
        for invalid in [
            AckSizes {
                produced: 5,
                consumed: 0,
            },
            AckSizes {
                produced: 1,
                consumed: 5,
            },
        ] {
            assert_eq!(
                scanner.configure_ack_sizes(mac(2), kind, invalid),
                Err(ScannerError::Invalid)
            );
            assert_eq!(scanner.io_status(mac(2), kind), None);
            assert_eq!(scanner.write_ack(mac(2), kind, &[1, 2]), Ok(()));
            assert_eq!(
                scanner.write_ack(mac(2), kind, &[1, 2, 3]),
                Err(ScannerError::Io(IoError::InvalidSize))
            );
        }
        scanner.remove(mac(2)).unwrap();
        scanner.add(mac(2), PeerConfig::default()).unwrap();
        scanner.configure_io(cos).unwrap();
        assert_eq!(
            scanner.write_ack(mac(2), kind, &[1]),
            Err(ScannerError::Io(IoError::InvalidSize)),
            "reused slot defaults to empty ACKs"
        );
    }
}
