//! Single-port network access, without QuickConnect (DeviceNet Vol. 3 Ed. 1.16 §2-3).

use crate::protocol::can_id::{
    DUP_MAC_FRAME_LEN, DUP_MAC_RESPONSE_BIT, GROUP2_DUP_MAC_BASE, MAC_SHIFT,
};
use crate::{CanFrame, MacId, Node, ReceiveBusy, TaggedNode, TxOutcome};

const DUPLICATE_WAIT_MS: u64 = 1_000;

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

#[derive(Clone, Copy, Debug)]
enum Access {
    AwaitingIdentity,
    Sending { second: bool },
    Waiting { second: bool, deadline: u64 },
    Online,
    Fault,
}

/// Duplicate MAC ID check and online address defense for one network attachment.
///
/// Drivers must exclude the local CAN controller's transmit echo from frames
/// passed to [`Self::receive_duplicate`] or [`Node::on_frame`].
///
/// # Examples
///
/// Complete the two 1 000 ms Duplicate MAC ID checks to bring a node online:
///
/// ```
/// use devicenet_core::{InvalidMacId, MacId, NetworkAccess, NetworkState, TxOutcome};
///
/// # fn main() -> Result<(), InvalidMacId> {
/// let mut access = NetworkAccess::new(MacId::try_from(10)?, Some((0x0005, 0x0102_0304)));
/// assert_eq!(access.state(), NetworkState::Checking);
/// assert!(access.pending_tx().is_some());
///
/// access.tx_result(TxOutcome::Sent);
/// access.on_time(1_000);
/// assert!(access.pending_tx().is_some());
///
/// access.tx_result(TxOutcome::Sent);
/// access.on_time(2_000);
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
    pending: Option<CanFrame>,
    generation: u32,
}

impl NetworkAccess {
    /// Constructs an offline attachment awaiting identity for static initialization.
    #[must_use]
    pub const fn awaiting_identity(mac: MacId) -> Self {
        Self {
            mac,
            identity: None,
            access: Access::AwaitingIdentity,
            now: 0,
            pending: None,
            generation: 0,
        }
    }

    /// Creates a network attachment with optional `(vendor_id, serial_number)` identity.
    ///
    /// When `identity` is `Some`, the first Duplicate MAC ID check frame is queued
    /// immediately and the 1 000 ms wait timer begins upon CAN transmission completion.
    #[must_use]
    pub fn new(mac: MacId, identity: Option<(u16, u32)>) -> Self {
        let mut network = Self::awaiting_identity(mac);
        if let Some((vendor, serial)) = identity {
            network.set_identity(vendor, serial);
        }
        network
    }

    /// Installs the local Vendor ID and Serial Number and restarts network admission.
    ///
    /// Retire any driver-owned transmit mailbox before replacing it with the new check.
    pub fn set_identity(&mut self, vendor: u16, serial: u32) {
        self.identity = Some((vendor, serial));
        self.reset();
    }

    /// Updates the local MAC ID and restarts duplicate MAC ID admission.
    pub fn set_mac(&mut self, mac: MacId) {
        self.mac = mac;
        self.reset();
    }

    /// Returns the current duplicate-MAC admission state.
    #[must_use]
    pub fn state(&self) -> NetworkState {
        match self.access {
            Access::AwaitingIdentity => NetworkState::AwaitingIdentity,
            Access::Sending { .. } | Access::Waiting { .. } => NetworkState::Checking,
            Access::Online => NetworkState::Online,
            Access::Fault => NetworkState::CommunicationFault,
        }
    }

    /// Returns the current transmit generation token.
    #[must_use]
    pub fn tx_generation(&self) -> u32 {
        self.generation
    }

    /// Restarts the duplicate-MAC state machine and increments the TX generation token.
    pub fn reset(&mut self) {
        self.pending = None;
        self.generation = self.generation.wrapping_add(1);
        if self.identity.is_some() {
            self.send_check(false);
        } else {
            self.access = Access::AwaitingIdentity;
        }
    }

    /// Enters [`NetworkState::CommunicationFault`] using the default Hold-in-Reset bus-off action (Vol. 3 §2-3.1, §5-4).
    pub fn bus_off(&mut self) {
        self.access = Access::Fault;
        self.pending = None;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Advances the duplicate-MAC wait timer to `now` milliseconds.
    pub fn on_time(&mut self, now: u64) {
        self.now = self.now.max(now);
        if let Access::Waiting { second, deadline } = self.access
            && self.now >= deadline
        {
            if second {
                self.access = Access::Online;
            } else {
                self.send_check(true);
            }
        }
    }

    /// Returns the next duplicate-MAC wait deadline in milliseconds, if waiting.
    #[must_use]
    pub fn next_deadline(&self) -> Option<u64> {
        match self.access {
            Access::Waiting { deadline, .. } => Some(deadline),
            _ => None,
        }
    }

    /// Returns the pending duplicate-MAC check or defense CAN frame, if any.
    #[must_use]
    pub fn pending_tx(&self) -> Option<&CanFrame> {
        self.pending.as_ref()
    }

    /// Reports the CAN transmission result for the pending duplicate-MAC frame.
    pub fn tx_result(&mut self, outcome: TxOutcome) {
        if outcome == TxOutcome::Sent && self.pending.take().is_some() {
            self.generation = self.generation.wrapping_add(1);
            if let Access::Sending { second } = self.access {
                self.access = Access::Waiting {
                    second,
                    deadline: self.now.saturating_add(DUPLICATE_WAIT_MS),
                };
            }
        }
    }

    /// Processes a received CAN frame for duplicate-MAC check traffic.
    ///
    /// Returns `Ok(true)` for traffic on this attachment's duplicate-check port,
    /// or `Ok(false)` for unrelated identifiers.
    /// The adapter supplies received bus traffic with local TX echoes removed.
    ///
    /// # Errors
    ///
    /// Returns [`ReceiveBusy`] when online and a duplicate-MAC check request
    /// arrives while a defense response is still pending transmission.
    pub fn receive_duplicate(&mut self, frame: &CanFrame) -> Result<bool, ReceiveBusy> {
        if frame.id() != self.identifier() {
            return Ok(false);
        }
        let data = frame.data();
        if data.len() == DUP_MAC_FRAME_LEN {
            match self.access {
                Access::Online if data[0] & DUP_MAC_RESPONSE_BIT == 0 => {
                    if self.pending.is_some() {
                        return Err(ReceiveBusy);
                    }
                    self.pending = self.duplicate_frame(true);
                }
                Access::Sending { .. } | Access::Waiting { .. } | Access::Online => {
                    self.bus_off();
                }
                Access::AwaitingIdentity | Access::Fault => {}
            }
        }
        Ok(true)
    }

    fn send_check(&mut self, second: bool) {
        self.pending = self.duplicate_frame(false);
        self.access = Access::Sending { second };
    }

    fn identifier(&self) -> u16 {
        GROUP2_DUP_MAC_BASE | (u16::from(self.mac.get()) << MAC_SHIFT)
    }

    fn duplicate_frame(&self, response: bool) -> Option<CanFrame> {
        let (vendor, serial) = self.identity?;
        let mut bytes = [0; DUP_MAC_FRAME_LEN];
        bytes[0] = if response { DUP_MAC_RESPONSE_BIT } else { 0 };
        bytes[1..3].copy_from_slice(&vendor.to_le_bytes());
        bytes[3..7].copy_from_slice(&serial.to_le_bytes());
        // The identifier is always 11 bits and a duplicate check is exactly 7 bytes.
        Some(CanFrame::new(self.identifier(), &bytes).expect("valid duplicate MAC ID frame"))
    }
}

impl Node for NetworkAccess {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        self.receive_duplicate(frame).map(|_| ())
    }
    fn on_time(&mut self, now_ms: u64) {
        Self::on_time(self, now_ms);
    }
    fn next_deadline(&self) -> Option<u64> {
        Self::next_deadline(self)
    }
    fn pending_tx(&self) -> Option<&CanFrame> {
        Self::pending_tx(self)
    }
    fn tx_result(&mut self, outcome: TxOutcome) {
        Self::tx_result(self, outcome);
    }
}

impl TaggedNode for NetworkAccess {
    fn pending_transmission(&self) -> Option<(u32, &CanFrame)> {
        self.pending.as_ref().map(|frame| (self.generation, frame))
    }

    fn complete_transmission(&mut self, token: u32, outcome: TxOutcome) -> bool {
        if self.pending.is_none() || token != self.generation {
            return false;
        }
        self.tx_result(outcome);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> NetworkAccess {
        NetworkAccess::new(MacId::new(10).unwrap(), Some((5, 0x0102_0304)))
    }

    fn duplicate(id: u16, response: bool) -> CanFrame {
        let mut data = [0, 80, 0, 1, 2, 3, 4];
        data[0] = if response { 0x80 } else { 0 };
        CanFrame::new(id, &data).unwrap()
    }

    fn bring_online(node: &mut NetworkAccess) {
        node.tx_result(TxOutcome::Sent);
        node.on_time(1_000);
        node.tx_result(TxOutcome::Sent);
        node.on_time(2_000);
        assert_eq!(node.state(), NetworkState::Online);
    }

    // DeviceNet Vol. 3 Ed. 1.16 Table 2-3.1 and §2-3.3.2, including its wire example.
    #[test]
    fn both_checks_wait_one_second_from_successful_transmission() {
        let mut node = node();
        assert_eq!(node.pending_tx().unwrap().id(), 0x457);
        assert_eq!(node.pending_tx().unwrap().data(), [0, 5, 0, 4, 3, 2, 1]);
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

    // Vol. 3 Ed. 1.16 §2-3.2: filter by MAC; request and response both conflict at startup.
    #[test]
    fn conflicting_peer_prevents_online_transition() {
        for response in [false, true] {
            let mut node = node();
            assert_eq!(
                node.receive_duplicate(&duplicate(0x45f, response)),
                Ok(false)
            );
            assert_eq!(
                node.receive_duplicate(&CanFrame::new(0x457, &[]).unwrap()),
                Ok(true)
            );
            assert_eq!(node.state(), NetworkState::Checking);
            assert_eq!(
                node.receive_duplicate(&duplicate(0x457, response)),
                Ok(true)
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
        assert_eq!(node.receive_duplicate(&duplicate(0x457, false)), Ok(true));
        let defense = [0x80, 5, 0, 4, 3, 2, 1];
        assert_eq!(node.pending_tx().unwrap().data(), defense);
        // A second duplicate request while defense TX is still pending returns ReceiveBusy
        // without clobbering the pending frame.
        assert_eq!(
            node.receive_duplicate(&duplicate(0x457, false)),
            Err(ReceiveBusy)
        );
        assert_eq!(node.on_frame(&duplicate(0x457, false)), Err(ReceiveBusy));
        assert_eq!(node.pending_tx().unwrap().data(), defense);

        node.tx_result(TxOutcome::Retry);
        assert!(node.pending_tx().is_some());
        node.tx_result(TxOutcome::Sent);
        assert_eq!(node.receive_duplicate(&duplicate(0x457, false)), Ok(true));
        assert_eq!(node.pending_tx().unwrap().data(), defense);
        assert_eq!(node.receive_duplicate(&duplicate(0x457, true)), Ok(true));
        assert_eq!(node.state(), NetworkState::CommunicationFault);
        assert!(node.pending_tx().is_none());
    }

    #[test]
    fn tx_generation_bumps_on_reset_bus_off_and_completion() {
        let mut node = node();
        let (t0, _) = node.pending_transmission().unwrap();
        assert_eq!(t0, node.tx_generation());
        assert!(!node.complete_transmission(t0.wrapping_add(1), TxOutcome::Sent));
        assert!(node.pending_tx().is_some());

        node.reset();
        let (t1, _) = node.pending_transmission().unwrap();
        assert_ne!(t1, t0);
        assert!(!node.complete_transmission(t0, TxOutcome::Sent));
        assert!(node.complete_transmission(t1, TxOutcome::Retry));
        assert!(node.pending_tx().is_some());
        assert!(node.complete_transmission(t1, TxOutcome::Sent));
        assert!(node.pending_tx().is_none());

        node.on_time(1_000);
        let (t2, _) = node.pending_transmission().unwrap();
        assert_ne!(t2, t1);
        node.bus_off();
        assert_ne!(node.tx_generation(), t2);
        assert!(!node.complete_transmission(t2, TxOutcome::Sent));
    }

    #[test]
    fn identity_is_required_and_bus_off_uses_hold_in_reset() {
        let mut node = NetworkAccess::new(MacId::new(10).unwrap(), None);
        assert_eq!(node.state(), NetworkState::AwaitingIdentity);
        assert!(node.pending_tx().is_none());
        node.set_identity(5, 0x1122_3344);
        node.tx_result(TxOutcome::Sent);
        node.bus_off();
        assert_eq!(node.next_deadline(), None);
        assert_eq!(node.state(), NetworkState::CommunicationFault);
        node.reset();
        assert_eq!(
            node.pending_tx().unwrap().data(),
            [0, 5, 0, 0x44, 0x33, 0x22, 0x11]
        );
    }
}
