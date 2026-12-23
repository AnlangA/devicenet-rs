//! Single-port network access, without `QuickConnect` (`DeviceNet` Vol. 3 Ed. 1.16 §2-3).

use crate::protocol::can_id::{DUP_MAC_FRAME_LEN, DUP_MAC_RESPONSE_BIT, Group2Message};
use crate::{
    CanFrame, CanId, CipError, Identity, MacId, Node, PendingTx, ReceiveBusy, TxCompletion,
    TxOutcome, TxSlot, TxToken,
};
use core::fmt;

const DUPLICATE_WAIT_MS: u64 = 1_000;

const _: () = {
    assert!(
        DUP_MAC_FRAME_LEN == 7,
        "Duplicate MAC ID check frame length must be 7 bytes (Vol. 3 §2-3)"
    );
};

/// Network access state visible to the driver or application.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum NetworkState {
    /// Offline until the local Vendor ID and Serial Number are supplied.
    AwaitingIdentity,
    /// Performing the two-stage Duplicate MAC ID check before going online.
    Checking,
    /// Duplicate MAC ID check succeeded; defending the local MAC ID on the bus.
    Online,
    /// Duplicate MAC ID conflict or bus-off fault; held in reset until [`NetworkAccess::reset`].
    CommunicationFault,
}

impl fmt::Display for NetworkState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::AwaitingIdentity => "awaiting identity",
            Self::Checking => "checking",
            Self::Online => "online",
            Self::CommunicationFault => "communication fault",
        };
        f.write_str(label)
    }
}

/// Outcome of inspecting an incoming CAN frame on the Duplicate MAC ID check port.
#[must_use]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DuplicateFrame {
    /// The CAN identifier matched this port. A malformed length still matches
    /// the port but leaves the state unchanged.
    Matched,
    /// Frame carried an unrelated CAN identifier and was ignored.
    Ignored,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CheckStage {
    First,
    Second,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DuplicateKind {
    Request,
    Response,
}

#[derive(Clone, Copy, Debug)]
enum Access {
    AwaitingIdentity,
    Sending { stage: CheckStage },
    Waiting { stage: CheckStage, sent_at: u64 },
    Online,
    Fault,
}

/// Duplicate MAC ID check and online address defense for one network attachment.
///
/// Drivers must exclude the local CAN controller's transmit echo from frames
/// passed to [`Self::receive_duplicate`] or [`Node::on_frame`].
/// Each probe starts a one-second wait on successful CAN completion. A
/// [`TxOutcome::Retry`] keeps the same probe pending without arming a timer.
/// Once online, a duplicate check request queues a defense response. A
/// duplicate response places the node in [`NetworkState::CommunicationFault`].
///
/// # Examples
///
/// Drive admission using hardware completion timestamps and absolute deadlines.
///
/// ```
/// use devicenet_core::{InvalidMacId, MacId, NetworkAccess, NetworkState, TxOutcome};
///
/// # fn main() -> Result<(), InvalidMacId> {
/// let mut access = NetworkAccess::new(MacId::try_from(10)?, Some((0x0005, 0x0102_0304)));
/// assert_eq!(access.state(), NetworkState::Checking);
/// for sent_at in [20, 1_040] {
///     let probe = access.pending_tx().expect("probe queued");
///     assert!(access.next_deadline().is_none());
///     assert!(access.complete_tx_at(probe.token, TxOutcome::Sent, sent_at).is_applied());
///     assert_eq!(access.next_deadline(), Some(sent_at + 1_000));
///     access.on_time(sent_at + 1_000);
/// }
/// assert_eq!(access.state(), NetworkState::Online);
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct NetworkAccess {
    mac: MacId,
    identity: Option<(u16, u32)>,
    access: Access,
    now: u64,
    tx: TxSlot,
}

impl NetworkAccess {
    /// Constructs an offline attachment awaiting identity for static initialization.
    /// Supply the vendor ID and serial number with [`Self::set_identity`] to
    /// start admission.
    #[must_use]
    pub const fn awaiting_identity(mac: MacId) -> Self {
        Self::awaiting_identity_at(mac, 0)
    }

    /// Constructs an offline attachment awaiting identity at `boot_ms` milliseconds.
    #[must_use]
    pub const fn awaiting_identity_at(mac: MacId, boot_ms: u64) -> Self {
        Self {
            mac,
            identity: None,
            access: Access::AwaitingIdentity,
            now: boot_ms,
            tx: TxSlot::new(),
        }
    }

    /// Creates a network attachment with optional `(vendor_id, serial_number)` identity.
    ///
    /// A valid identity queues a Duplicate MAC ID check immediately. Missing
    /// or invalid identity leaves the attachment in [`NetworkState::AwaitingIdentity`].
    /// The 1 000 ms wait begins upon CAN transmission completion.
    #[must_use]
    pub fn new(mac: MacId, identity: Option<(u16, u32)>) -> Self {
        Self::new_at(mac, identity, 0)
    }

    /// Creates a network attachment anchored at monotonic time `boot_ms` milliseconds.
    ///
    /// Missing or invalid identity is handled as in [`Self::new`].
    /// Preserves the full 1 000 ms Duplicate MAC ID wait even when `boot_ms >= 1_000`
    /// and [`Self::complete_tx`] is invoked before the first [`Self::on_time`] tick.
    #[must_use]
    pub fn new_at(mac: MacId, identity: Option<(u16, u32)>, boot_ms: u64) -> Self {
        let mut network = Self::awaiting_identity_at(mac, boot_ms);
        if let Some((vendor, serial)) = identity {
            network.set_identity(vendor, serial);
        }
        network
    }

    /// Installs the local Vendor ID and Serial Number and restarts network admission.
    ///
    /// Invalid fields leave the current identity and admission state unchanged.
    /// Use [`Self::try_set_identity`] to observe validation failures.
    pub fn set_identity(&mut self, vendor: u16, serial: u32) {
        let _result = self.try_set_identity(vendor, serial);
    }

    /// Validates both fields before transmitting a new Duplicate MAC ID Check.
    ///
    /// Retire any driver-owned transmit mailbox before replacing it with the new check.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] for a reserved vendor ID
    /// or zero serial number. On error the current identity, mailbox and
    /// admission state remain unchanged.
    pub fn try_set_identity(&mut self, vendor: u16, serial: u32) -> Result<(), CipError> {
        Identity::validate_network(vendor, serial)?;
        self.identity = Some((vendor, serial));
        self.reset();
        Ok(())
    }

    /// Restarts duplicate MAC ID admission, even when the MAC ID is unchanged.
    pub fn set_mac(&mut self, mac: MacId) {
        self.mac = mac;
        self.reset();
    }

    /// Updates the monotonic clock and MAC ID, then restarts admission once.
    ///
    /// Even if `mac` is unchanged, this retires the old transmit token and
    /// starts a new check when the identity is available. Older timestamps
    /// cannot move the clock backwards.
    pub fn set_mac_at(&mut self, mac: MacId, now_ms: u64) {
        self.mac = mac;
        self.reset_at(now_ms);
    }

    /// Returns the current duplicate-MAC admission state.
    #[must_use]
    pub const fn state(&self) -> NetworkState {
        match self.access {
            Access::AwaitingIdentity => NetworkState::AwaitingIdentity,
            Access::Sending { .. } | Access::Waiting { .. } => NetworkState::Checking,
            Access::Online => NetworkState::Online,
            Access::Fault => NetworkState::CommunicationFault,
        }
    }

    /// Returns the current transmit generation token.
    ///
    /// A token exists even when the slot is empty. Use [`Self::pending_tx`]
    /// to obtain the matching frame and token together.
    #[must_use]
    pub const fn tx_token(&self) -> TxToken {
        self.tx.token()
    }

    /// Invalidates pending transmissions and restarts admission at the current time.
    ///
    /// A configured identity queues the first probe immediately. Otherwise
    /// the attachment remains in [`NetworkState::AwaitingIdentity`].
    pub fn reset(&mut self) {
        self.send_check(CheckStage::First);
    }

    /// Restarts the duplicate-MAC state machine at monotonic time `now_ms` milliseconds.
    pub fn reset_at(&mut self, now_ms: u64) {
        self.now = self.now.max(now_ms);
        self.reset();
    }

    /// Enters [`NetworkState::CommunicationFault`] using the default Hold-in-Reset bus-off action (Vol. 3 §2-3.1, §5-4).
    ///
    /// Has no effect while [`NetworkState::AwaitingIdentity`] or already in
    /// [`NetworkState::CommunicationFault`] (Vol. 3 Table 2-3.1).
    pub fn bus_off(&mut self) {
        if matches!(self.access, Access::AwaitingIdentity | Access::Fault) {
            return;
        }
        self.enter_fault();
    }

    /// Advances the duplicate-MAC wait timer to `now` milliseconds.
    ///
    /// Older timestamps cannot move this clock backwards. A late call can
    /// queue the second probe, but the next wait still starts when it is sent.
    pub fn on_time(&mut self, now: u64) {
        self.now = self.now.max(now);
        if let Access::Waiting { stage, sent_at } = self.access
            && self.now.saturating_sub(sent_at) >= DUPLICATE_WAIT_MS
        {
            match stage {
                CheckStage::Second => self.access = Access::Online,
                CheckStage::First => self.send_check(CheckStage::Second),
            }
        }
    }

    /// Returns the absolute monotonic deadline in milliseconds for the current wait.
    /// A queued probe has no deadline until [`TxOutcome::Sent`] is reported.
    /// A wait beyond the clock's range also returns `None`, preserving the
    /// minimum wait of one second (Vol. 3 §2-3.2).
    #[must_use]
    pub const fn next_deadline(&self) -> Option<u64> {
        match self.access {
            Access::Waiting { sent_at, .. } => sent_at.checked_add(DUPLICATE_WAIT_MS),
            _ => None,
        }
    }

    /// Returns the pending duplicate-MAC check or defense frame paired with its [`TxToken`].
    #[must_use]
    pub const fn pending_tx(&self) -> Option<PendingTx<'_>> {
        self.tx.pending()
    }

    /// Returns the pending duplicate-MAC check or defense CAN frame, if any.
    #[must_use]
    pub const fn pending_frame(&self) -> Option<&CanFrame> {
        self.tx.frame()
    }

    /// Reports a token-checked CAN transmission result for the pending duplicate-MAC frame.
    ///
    /// Uses the current clock value. Call [`Self::on_time`] first or use
    /// [`Self::complete_tx_at`] when a hardware timestamp is available.
    pub fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        let (completion, sent) = self.tx.complete(token, outcome);
        if sent.is_some()
            && let Access::Sending { stage } = self.access
        {
            self.access = Access::Waiting {
                stage,
                sent_at: self.now,
            };
        }
        completion
    }

    /// Reports a token-checked CAN transmission result at monotonic time `now_ms` milliseconds.
    ///
    /// This advances the clock even for a stale token. Service expired
    /// deadlines separately with [`Self::on_time`].
    pub fn complete_tx_at(
        &mut self,
        token: TxToken,
        outcome: TxOutcome,
        now_ms: u64,
    ) -> TxCompletion {
        self.now = self.now.max(now_ms);
        self.complete_tx(token, outcome)
    }

    /// Reports the CAN transmission result for the currently pending duplicate-MAC frame.
    ///
    /// This synchronous shortcut binds to the frame pending at call time.
    /// For asynchronous completions, use [`Self::complete_tx`] with the saved token.
    pub fn tx_result(&mut self, outcome: TxOutcome) {
        Node::tx_result(self, outcome);
    }

    /// Reports the CAN transmission result for the pending duplicate-MAC frame at `now_ms` milliseconds.
    /// Use [`Self::complete_tx_at`] if the mailbox can outlive a reset.
    pub fn tx_result_at(&mut self, outcome: TxOutcome, now_ms: u64) {
        self.now = self.now.max(now_ms);
        self.tx_result(outcome);
    }

    /// Processes a received CAN frame for duplicate-MAC check traffic.
    ///
    /// Returns `Ok(DuplicateFrame::Matched)` for traffic on this attachment's
    /// duplicate-check port, or `Ok(DuplicateFrame::Ignored)` for unrelated identifiers.
    /// The adapter supplies received bus traffic with local TX echoes removed.
    ///
    /// # Errors
    ///
    /// Returns [`ReceiveBusy`] when online and a duplicate-MAC check request
    /// arrives while a defense response is still pending transmission.
    pub fn receive_duplicate(&mut self, frame: &CanFrame) -> Result<DuplicateFrame, ReceiveBusy> {
        if frame.id() != self.identifier() {
            return Ok(DuplicateFrame::Ignored);
        }
        if let &[first, _, _, _, _, _, _] = frame.data() {
            match self.access {
                Access::Online if first & DUP_MAC_RESPONSE_BIT == 0 => {
                    if self.tx.is_occupied() {
                        return Err(ReceiveBusy);
                    }
                    if let Some(reply) = self.duplicate_frame(DuplicateKind::Response) {
                        self.tx.queue(reply);
                    }
                }
                Access::Sending { .. } | Access::Waiting { .. } | Access::Online => {
                    self.enter_fault();
                }
                Access::AwaitingIdentity | Access::Fault => {}
            }
        }
        Ok(DuplicateFrame::Matched)
    }

    fn enter_fault(&mut self) {
        self.access = Access::Fault;
        self.tx.clear();
    }

    fn send_check(&mut self, stage: CheckStage) {
        if let Some(frame) = self.duplicate_frame(DuplicateKind::Request) {
            // Queuing a replacement already invalidates any earlier token.
            self.tx.queue(frame);
            self.access = Access::Sending { stage };
        } else {
            self.tx.clear();
            self.access = Access::AwaitingIdentity;
        }
    }

    const fn identifier(&self) -> CanId {
        Group2Message::DuplicateMacCheck.can_id(self.mac)
    }

    fn duplicate_frame(&self, kind: DuplicateKind) -> Option<CanFrame> {
        let (vendor, serial) = self.identity?;
        let [v0, v1] = vendor.to_le_bytes();
        let [s0, s1, s2, s3] = serial.to_le_bytes();
        let flags = match kind {
            DuplicateKind::Request => 0,
            DuplicateKind::Response => DUP_MAC_RESPONSE_BIT,
        };
        Some(CanFrame::from_array(
            self.identifier(),
            [flags, v0, v1, s0, s1, s2, s3],
        ))
    }
}

impl Node for NetworkAccess {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        match self.receive_duplicate(frame)? {
            DuplicateFrame::Matched | DuplicateFrame::Ignored => Ok(()),
        }
    }

    fn on_time(&mut self, now_ms: u64) {
        Self::on_time(self, now_ms);
    }

    fn next_deadline(&self) -> Option<u64> {
        Self::next_deadline(self)
    }

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        Self::pending_tx(self)
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        Self::complete_tx(self, token, outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> NetworkAccess {
        NetworkAccess::new(MacId::new(10).unwrap(), Some((5, 0x0102_0304)))
    }

    fn duplicate(id: u16, kind: DuplicateKind) -> CanFrame {
        let flags = match kind {
            DuplicateKind::Request => 0,
            DuplicateKind::Response => DUP_MAC_RESPONSE_BIT,
        };
        CanFrame::from_raw(id, &[flags, 80, 0, 1, 2, 3, 4]).unwrap()
    }

    fn bring_online(node: &mut NetworkAccess) {
        node.tx_result(TxOutcome::Sent);
        node.on_time(1_000);
        node.tx_result(TxOutcome::Sent);
        node.on_time(2_000);
        assert_eq!(node.state(), NetworkState::Online);
    }

    #[test]
    fn invalid_network_identity_never_queues_a_duplicate_check() {
        // Vol. 1 Table 5A-2.4, §5A-2.3.1.6 and Vol. 3 §2-3.3.1.
        for (vendor, serial) in [(0, 1), (0xff00, 1), (0xfffa, 1), (0xffff, 1), (5, 0)] {
            let mut access = NetworkAccess::new(MacId::MAX, Some((vendor, serial)));
            assert_eq!(access.state(), NetworkState::AwaitingIdentity);
            assert!(access.pending_tx().is_none());
            access.reset_at(5_000);
            assert!(access.pending_tx().is_none());
            access.try_set_identity(5, 1).unwrap();
            assert_eq!(
                access.pending_frame().unwrap().data(),
                &[0, 5, 0, 1, 0, 0, 0]
            );
            let token = access.tx_token();
            assert_eq!(
                access.try_set_identity(vendor, serial),
                Err(CipError::InvalidAttributeValue)
            );
            access.set_identity(vendor, serial);
            assert_eq!(access.tx_token(), token);
            assert_eq!(
                access.pending_frame().unwrap().data(),
                &[0, 5, 0, 1, 0, 0, 0]
            );
        }
    }

    #[test]
    fn duplicate_check_routes_every_mac_port_and_direction_by_id_and_length() {
        // Vol. 3 §§2-3.2 and 2-3.3. A bad identity in a received check
        // cannot hide an address conflict. Validate our own identity only.
        for raw in 0..=63 {
            let local = MacId::new(raw).unwrap();
            let mut original = NetworkAccess::new(local, Some((0x1234, 0x1234_5678)));
            let id = CanId::new(0x407 | (u16::from(raw) << 3)).unwrap();
            let probe = original.pending_frame().unwrap();
            assert_eq!(probe.id(), id);
            assert_eq!(probe.data(), &[0, 0x34, 0x12, 0x78, 0x56, 0x34, 0x12]);
            for len in 0..=8 {
                if len != DUP_MAC_FRAME_LEN {
                    let malformed = CanFrame::new(id, &[0x80; 8][..len]).unwrap();
                    original.on_frame(&malformed).unwrap();
                    assert_eq!(original.state(), NetworkState::Checking);
                }
            }
            for flags in 0..=u8::MAX {
                let frame = CanFrame::from_array(id, [flags, 0, 0, 0, 0, 0, 0]);
                let mut access = NetworkAccess::new(local, Some((0x1234, 0x1234_5678)));
                access.on_frame(&frame).unwrap();
                assert_eq!(access.state(), NetworkState::CommunicationFault);
                access.reset();
                bring_online(&mut access);
                access.on_frame(&frame).unwrap();
                if flags & 0x80 == 0 {
                    assert_eq!(access.state(), NetworkState::Online);
                    assert_eq!(
                        access.pending_frame().unwrap().data(),
                        &[0x80, 0x34, 0x12, 0x78, 0x56, 0x34, 0x12]
                    );
                } else {
                    assert_eq!(access.state(), NetworkState::CommunicationFault);
                    assert!(access.pending_tx().is_none());
                }
            }
        }
    }

    // DeviceNet Vol. 3 Ed. 1.16 Table 2-3.1 and §2-3.3.2, including its wire example.
    #[test]
    fn both_checks_wait_one_second_from_successful_transmission() {
        let mut node = node();
        assert_eq!(node.pending_frame().unwrap().id().raw(), 0x457);
        assert_eq!(node.pending_frame().unwrap().data(), [0, 5, 0, 4, 3, 2, 1]);
        node.tx_result(TxOutcome::Retry);
        node.on_time(5_000);
        assert!(node.pending_tx().is_some());
        assert_eq!(node.next_deadline(), None);
        node.tx_result(TxOutcome::Sent);
        assert_eq!(node.next_deadline(), Some(6_000));
        node.on_time(5_999);
        assert!(node.pending_tx().is_none());
        node.on_time(6_000);
        assert!(node.pending_tx().is_some());
        node.on_time(9_000);
        node.tx_result(TxOutcome::Sent);
        node.on_time(9_999);
        assert_eq!(node.state(), NetworkState::Checking);
        node.on_time(10_000);
        assert_eq!(node.state(), NetworkState::Online);
        assert!(node.pending_tx().is_none());
        assert_eq!(node.next_deadline(), None);
    }

    #[test]
    fn fresh_admission_retires_old_tokens_even_when_the_address_is_unchanged() {
        let mut node = node();
        for (mac, now, deadline) in [(MacId::MAX, 9_000, 10_000), (MacId::MAX, 8_000, 10_000)] {
            let previous = node.pending_tx().unwrap().token;
            node.set_mac_at(mac, now);
            assert_eq!(
                node.complete_tx(previous, TxOutcome::Sent),
                TxCompletion::Stale
            );
            assert_eq!(node.pending_frame().unwrap().id().raw(), 0x5ff);
            node.tx_result(TxOutcome::Sent);
            assert_eq!(node.next_deadline(), Some(deadline));
            node.reset();
        }
    }

    #[test]
    fn clock_exhaustion_never_shortens_duplicate_detection() {
        // Vol. 3 §2-3.2. The first full wait fits but the second cannot expire.
        let mut node = node();
        node.tx_result_at(TxOutcome::Sent, u64::MAX - 1_000);
        assert_eq!(node.next_deadline(), Some(u64::MAX));
        node.on_time(u64::MAX);
        node.tx_result(TxOutcome::Sent);
        node.on_time(u64::MAX);
        assert_eq!(node.state(), NetworkState::Checking);
        assert_eq!(node.next_deadline(), None);
    }

    #[test]
    fn remote_physical_port_does_not_filter_conflicts_or_leak_into_defense() {
        // Vol. 3 §2-3.3.1. A second physical attachment can share an identity.
        let mut node = node();
        let request = CanFrame::from_array(node.identifier(), [0x7f, 5, 0, 4, 3, 2, 1]);
        node.tx_result(TxOutcome::Sent);
        node.on_frame(&request).unwrap();
        assert_eq!(node.state(), NetworkState::CommunicationFault);

        node.reset();
        bring_online(&mut node);
        node.on_frame(&request).unwrap();
        assert_eq!(
            node.pending_frame().unwrap().data(),
            [0x80, 5, 0, 4, 3, 2, 1]
        );
        let response = CanFrame::from_array(node.identifier(), [0xff, 5, 0, 4, 3, 2, 1]);
        node.on_frame(&response).unwrap();
        assert_eq!(node.state(), NetworkState::CommunicationFault);
    }

    // Vol. 3 Ed. 1.16 §2-3.2: filter by MAC; request and response both conflict at startup.
    #[test]
    fn conflicting_peer_prevents_online_transition() {
        for kind in [DuplicateKind::Request, DuplicateKind::Response] {
            let mut node = node();
            assert_eq!(
                node.receive_duplicate(&duplicate(0x45f, kind)),
                Ok(DuplicateFrame::Ignored)
            );
            assert_eq!(
                node.receive_duplicate(&CanFrame::from_raw(0x457, &[]).unwrap()),
                Ok(DuplicateFrame::Matched)
            );
            assert_eq!(node.state(), NetworkState::Checking);
            assert_eq!(
                node.receive_duplicate(&duplicate(0x457, kind)),
                Ok(DuplicateFrame::Matched)
            );
            assert_eq!(node.state(), NetworkState::CommunicationFault);
            assert!(node.pending_tx().is_none());
            node.tx_result(TxOutcome::Sent);
            node.on_time(20_000);
            assert_eq!(node.next_deadline(), None);
            node.reset();
            assert_eq!(node.state(), NetworkState::Checking);
            assert!(node.pending_tx().is_some());
        }
    }

    // Vol. 3 Ed. 1.16 §2-3.1: online requests elicit a reply; incoming responses fault.
    #[test]
    fn online_node_defends_its_address_using_its_own_identity() {
        let mut node = node();
        bring_online(&mut node);
        assert_eq!(
            node.receive_duplicate(&duplicate(0x457, DuplicateKind::Request)),
            Ok(DuplicateFrame::Matched)
        );
        let defense = [0x80, 5, 0, 4, 3, 2, 1];
        assert_eq!(node.pending_frame().unwrap().data(), defense);
        // A second duplicate request while defense TX is still pending returns ReceiveBusy
        // without clobbering the pending frame.
        assert_eq!(
            node.receive_duplicate(&duplicate(0x457, DuplicateKind::Request)),
            Err(ReceiveBusy)
        );
        assert_eq!(
            node.on_frame(&duplicate(0x457, DuplicateKind::Request)),
            Err(ReceiveBusy)
        );
        assert_eq!(node.pending_frame().unwrap().data(), defense);

        node.tx_result(TxOutcome::Retry);
        assert!(node.pending_tx().is_some());
        node.tx_result(TxOutcome::Sent);
        assert_eq!(
            node.receive_duplicate(&duplicate(0x457, DuplicateKind::Request)),
            Ok(DuplicateFrame::Matched)
        );
        assert_eq!(node.pending_frame().unwrap().data(), defense);
        assert_eq!(
            node.receive_duplicate(&duplicate(0x457, DuplicateKind::Response)),
            Ok(DuplicateFrame::Matched)
        );
        assert_eq!(node.state(), NetworkState::CommunicationFault);
        assert!(node.pending_tx().is_none());
    }

    #[test]
    fn tx_token_bumps_on_reset_bus_off_and_completion() {
        let mut node = node();
        let t0 = node.pending_tx().unwrap().token;
        assert_eq!(t0, node.tx_token());
        assert_eq!(
            node.complete_tx(t0.next(), TxOutcome::Sent),
            TxCompletion::Stale
        );
        assert!(node.pending_tx().is_some());

        node.reset();
        let t1 = node.pending_tx().unwrap().token;
        assert_ne!(t1, t0);
        assert_eq!(node.complete_tx(t0, TxOutcome::Sent), TxCompletion::Stale);
        assert_eq!(
            node.complete_tx(t1, TxOutcome::Retry),
            TxCompletion::Applied
        );
        assert!(node.pending_tx().is_some());
        assert_eq!(node.complete_tx(t1, TxOutcome::Sent), TxCompletion::Applied);
        assert!(node.pending_tx().is_none());

        node.on_time(1_000);
        let t2 = node.pending_tx().unwrap().token;
        assert_ne!(t2, t1);
        node.bus_off();
        assert_ne!(node.tx_token(), t2);
        assert_eq!(node.complete_tx(t2, TxOutcome::Sent), TxCompletion::Stale);
    }

    #[test]
    fn tx_token_observed_while_waiting_cannot_confirm_second_dupmac_check() {
        let mut node = node();
        let t1 = node.pending_tx().unwrap().token;
        assert_eq!(
            node.complete_tx(t1, TxOutcome::Sent),
            TxCompletion::Applied,
            "first DupMAC check token must be accepted"
        );
        assert!(
            node.pending_tx().is_none(),
            "slot must be empty while waiting for second DupMAC check"
        );
        let idle_tok = node.tx_token();

        node.on_time(1_000);
        let t2 = node.pending_tx().unwrap().token;
        assert_ne!(
            t2, idle_tok,
            "queueing the second DupMAC check must advance the TX token"
        );
        assert_eq!(
            node.complete_tx(idle_tok, TxOutcome::Sent),
            TxCompletion::Stale,
            "token observed while waiting must not confirm the second DupMAC check"
        );
        assert!(
            node.pending_tx().is_some(),
            "stale completion must leave the second DupMAC check pending"
        );
        assert_eq!(
            node.complete_tx(t2, TxOutcome::Sent),
            TxCompletion::Applied,
            "current token must confirm the second DupMAC check"
        );
    }

    #[test]
    fn identity_is_required_and_bus_off_uses_hold_in_reset() {
        let mut node = NetworkAccess::new(MacId::new(10).unwrap(), None);
        assert_eq!(node.state(), NetworkState::AwaitingIdentity);
        assert!(node.pending_tx().is_none());
        let awaiting_tok = node.tx_token();
        // Vol. 3 Table 2-3.1: bus_off while AwaitingIdentity is a no-op.
        node.bus_off();
        assert_eq!(
            node.state(),
            NetworkState::AwaitingIdentity,
            "bus_off while AwaitingIdentity must not enter CommunicationFault"
        );
        assert_eq!(
            node.tx_token(),
            awaiting_tok,
            "no-op bus_off while AwaitingIdentity must not bump tx_token"
        );
        node.set_identity(5, 0x1122_3344);
        node.tx_result(TxOutcome::Sent);
        node.bus_off();
        assert_eq!(node.next_deadline(), None);
        assert_eq!(node.state(), NetworkState::CommunicationFault);
        let fault_tok = node.tx_token();
        node.bus_off();
        assert_eq!(
            node.state(),
            NetworkState::CommunicationFault,
            "repeated bus_off while Fault must remain CommunicationFault"
        );
        assert_eq!(
            node.tx_token(),
            fault_tok,
            "repeated bus_off while Fault must not bump tx_token"
        );
        node.reset();
        assert_eq!(
            node.pending_frame().unwrap().data(),
            [0, 5, 0, 0x44, 0x33, 0x22, 0x11]
        );
    }

    #[test]
    fn network_state_display_labels() {
        let mut buf = [0u8; 32];
        assert_eq!(
            crate::test_support::fmt_to_buf(&mut buf, format_args!("{}", NetworkState::Online)),
            "online"
        );
        assert_eq!(
            crate::test_support::fmt_to_buf(
                &mut buf,
                format_args!("{}", NetworkState::CommunicationFault)
            ),
            "communication fault"
        );
    }

    #[test]
    fn nonzero_boot_ms_enforces_full_one_second_waits_even_before_on_time() {
        // Boot at t = 5_000 ms (>= 1_000 ms) and report Sent before any on_time() call.
        let mut node =
            NetworkAccess::new_at(MacId::new(10).unwrap(), Some((5, 0x0102_0304)), 5_000);
        let t1 = node.pending_tx().unwrap().token;
        assert_eq!(node.complete_tx(t1, TxOutcome::Sent), TxCompletion::Applied);
        assert_eq!(node.next_deadline(), Some(6_000));

        node.on_time(5_000);
        assert_eq!(node.state(), NetworkState::Checking);
        assert!(node.pending_tx().is_none());

        node.on_time(5_999);
        assert_eq!(node.state(), NetworkState::Checking);
        assert!(node.pending_tx().is_none());

        node.on_time(6_000);
        assert_eq!(node.state(), NetworkState::Checking);
        assert!(node.pending_tx().is_some());

        // Second DupMAC frame sent at 6_050 ms via tx_result_at before on_time(6_050).
        node.tx_result_at(TxOutcome::Sent, 6_050);
        assert_eq!(node.next_deadline(), Some(7_050));
        node.on_time(7_049);
        assert_eq!(node.state(), NetworkState::Checking);
        node.on_time(7_050);
        assert_eq!(node.state(), NetworkState::Online);

        // reset_at anchors the new DupMAC check at now_ms as well.
        node.reset_at(20_000);
        assert_eq!(node.state(), NetworkState::Checking);
        let t2 = node.pending_tx().unwrap().token;
        assert_eq!(
            node.complete_tx_at(t2, TxOutcome::Sent, 20_000),
            TxCompletion::Applied
        );
        assert_eq!(node.next_deadline(), Some(21_000));
    }
}
