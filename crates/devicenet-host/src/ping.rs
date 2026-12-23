//! Serialized UCMM Node Ping inventory scanner (`DeviceNet` Vol. 3 Ed. 1.16 §2-7.2.1).

use crate::mac_index::{MacIndex, SlotId};
use crate::transaction::{RetryPolicy, Transaction};
use core::error::Error;
use core::fmt;
use devicenet_core::protocol::{
    can_id, fragment::EXPLICIT_XID_BIT, general_status, service, ucmm_status,
};
use devicenet_core::{
    CanFrame, MacId, Node, PendingTx, ReceiveBusy, TxCompletion, TxOutcome, TxToken,
};

const NODE_PING_GROUP_PORT: u8 = 0xF0;

/// Admission state of the underlying CAN/`DeviceNet` link.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LinkState {
    /// Local MAC ID has been admitted to the `DeviceNet` bus.
    Online,
    /// Link is offline or bus-off; driver TX mailboxes must be withdrawn.
    Offline,
}

/// Errors returned when modifying the [`HostPing`] scan list.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ScanError {
    /// Target MAC ID matches the scanner's own local MAC ID.
    LocalAddress,
    /// Target MAC ID is already present in the scan list.
    Duplicate,
    /// Scan list has reached its fixed capacity `N`.
    Full,
    /// Target MAC ID is not present in the scan list.
    Unknown,
    /// Target MAC ID currently has an active probe in flight.
    ProbeInProgress,
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LocalAddress => f.write_str("target matches local MAC ID"),
            Self::Duplicate => f.write_str("duplicate scan entry"),
            Self::Full => f.write_str("scan list full"),
            Self::Unknown => f.write_str("unknown scan entry"),
            Self::ProbeInProgress => f.write_str("probe already in progress"),
        }
    }
}

impl Error for ScanError {}

/// Probe state of one entry in [`HostPing`].
#[must_use]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ScanState {
    /// Waiting in the queue for the transmit mailbox.
    Queued,
    /// Ping frame staged for transmission.
    Sending,
    /// Awaiting a UCMM Node Ping error response.
    Waiting,
    /// Target replied with the expected Node Ping UCMM error response.
    UcmmResponded,
    /// Both ping attempts timed out without a UCMM response.
    NoResponse,
}

#[derive(Clone, Copy)]
struct Entry {
    mac: MacId,
    state: ScanState,
}

#[derive(Clone, Copy)]
struct ProbeOp {
    slot: usize,
    xid: u8,
}

/// Serializes Node Ping probes so there is at most one outstanding CAN transmission.
/// A 64-byte MAC index maps addresses to the `N` available scan slots without
/// changing probe order or resetting a removed target's transaction ID.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use devicenet_core::{CanFrame, MacId, Node, TxCompletion, TxOutcome};
/// use devicenet_host::{HostPing, LinkState, ScanState};
///
/// let local = MacId::try_from(1)?;
/// let remote = MacId::try_from(4)?;
/// let mut ping = HostPing::<4>::new(local);
/// ping.add(remote)?;
/// ping.set_link_state(LinkState::Online);
///
/// if let Some(tx) = ping.pending_tx() {
///     assert_eq!(tx.frame.id().raw(), 0x781);
///     let token = tx.token;
///     assert_eq!(ping.complete_tx(token, TxOutcome::Sent), TxCompletion::Applied);
/// }
/// let reply = CanFrame::from_raw(0x744, &[1, 0x94, 0x20, 0x01])?;
/// ping.on_frame(&reply)?;
/// assert_eq!(ping.status(remote), Some(ScanState::UcmmResponded));
/// # Ok(())
/// # }
/// ```
pub struct HostPing<const N: usize> {
    local: MacId,
    slots: [Option<Entry>; N],
    by_mac: MacIndex,
    active: Option<Transaction<ProbeOp>>,
    link: LinkState,
    now_ms: u64,
    tx_token: TxToken,
    // Alternate the one-bit transaction ID independently per destination,
    // including across removal and re-addition of a scan-list entry.
    xid_by_mac: u64,
}

impl<const N: usize> fmt::Debug for HostPing<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let active_mac = self.active.as_ref().and_then(|tx| {
            self.slots
                .get(tx.operation.slot)
                .copied()
                .flatten()
                .map(|entry| entry.mac)
        });
        f.debug_struct("HostPing")
            .field("local", &self.local)
            .field("link", &self.link)
            .field("now_ms", &self.now_ms)
            .field("active_target", &active_mac)
            .finish_non_exhaustive()
    }
}

impl<const N: usize> HostPing<N> {
    /// Creates an offline Node Ping scanner bound to `local`.
    #[must_use]
    pub const fn new(local: MacId) -> Self {
        Self {
            local,
            slots: [None; N],
            by_mac: MacIndex::EMPTY,
            active: None,
            link: LinkState::Offline,
            now_ms: 0,
            tx_token: TxToken::from_raw(0),
            xid_by_mac: 0,
        }
    }

    /// Returns the local MAC ID bound to this scanner.
    #[must_use]
    pub const fn local_mac(&self) -> MacId {
        self.local
    }

    /// Returns the number of targets currently registered in the scan list.
    #[must_use]
    pub fn len(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    /// Returns `true` when no targets are registered in the scan list.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Transition the scanner's link admission state.
    ///
    /// Set [`LinkState::Online`] only after the local network-access state machine admits
    /// this MAC ID (`DeviceNet` Vol. 3 Ed. 1.16 §2-3). On bus-off, first withdraw
    /// driver-owned TX work, then set [`LinkState::Offline`]. A new admission reprobes the list.
    pub fn set_link_state(&mut self, state: LinkState) {
        if self.link == state {
            return;
        }
        self.link = state;
        match state {
            LinkState::Online => self.schedule(),
            LinkState::Offline => {
                self.active = None;
                self.tx_token = self.tx_token.next();
                for entry in self.slots.iter_mut().flatten() {
                    entry.state = ScanState::Queued;
                }
            }
        }
    }

    /// Adds `mac` to the scan list and schedules a probe if the link is online.
    ///
    /// # Errors
    ///
    /// Returns [`ScanError::LocalAddress`] if `mac` equals the local address,
    /// [`ScanError::Duplicate`] if already listed, or [`ScanError::Full`] if
    /// all `N` slots are occupied.
    pub fn add(&mut self, mac: MacId) -> Result<(), ScanError> {
        if mac == self.local {
            return Err(ScanError::LocalAddress);
        }
        if self.by_mac.get(mac).is_some() {
            return Err(ScanError::Duplicate);
        }
        let (index, slot) = self
            .slots
            .iter_mut()
            .enumerate()
            .find(|(_, entry)| entry.is_none())
            .ok_or(ScanError::Full)?;
        let id = SlotId::new(index).ok_or(ScanError::Full)?;
        self.by_mac.set(mac, Some(id));
        *slot = Some(Entry {
            mac,
            state: ScanState::Queued,
        });
        self.schedule();
        Ok(())
    }

    /// Removes an idle entry from the scan list.
    ///
    /// # Errors
    ///
    /// Returns [`ScanError::Unknown`] if `mac` is not in the scan list, or
    /// [`ScanError::ProbeInProgress`] if `mac` is currently being probed.
    pub fn remove(&mut self, mac: MacId) -> Result<(), ScanError> {
        let slot = self.idle_slot(mac)?;
        if let Some(entry) = self.slots.get_mut(slot) {
            *entry = None;
            self.by_mac.set(mac, None);
        }
        Ok(())
    }

    /// Queues another ping without disturbing a probe for a different node.
    ///
    /// # Errors
    ///
    /// Returns [`ScanError::Unknown`] if `mac` is not in the scan list, or
    /// [`ScanError::ProbeInProgress`] if `mac` is currently being probed.
    pub fn rescan(&mut self, mac: MacId) -> Result<(), ScanError> {
        let slot = self.idle_slot(mac)?;
        if let Some(entry) = self.slots.get_mut(slot) {
            *entry = Some(Entry {
                mac,
                state: ScanState::Queued,
            });
        }
        self.schedule();
        Ok(())
    }

    /// Returns the current probe state for `mac`, if present in the scan list.
    #[must_use]
    pub fn status(&self, mac: MacId) -> Option<ScanState> {
        Some(self.slots.get(self.by_mac.get(mac)?)?.as_ref()?.state)
    }

    /// Iterates over all configured scan targets and their current probe states.
    #[must_use = "iterators are lazy and do nothing unless consumed"]
    pub fn nodes(&self) -> impl Iterator<Item = (MacId, ScanState)> + '_ {
        self.slots
            .iter()
            .flatten()
            .map(|entry| (entry.mac, entry.state))
    }

    fn idle_slot(&self, mac: MacId) -> Result<usize, ScanError> {
        let slot = self.by_mac.get(mac).ok_or(ScanError::Unknown)?;
        if self
            .active
            .as_ref()
            .is_some_and(|tx| tx.operation.slot == slot)
        {
            return Err(ScanError::ProbeInProgress);
        }
        Ok(slot)
    }

    fn finish_active(&mut self, slot: usize, final_state: ScanState) {
        if let Some(Some(entry)) = self.slots.get_mut(slot) {
            entry.state = final_state;
        }
        self.active = None;
        self.schedule();
    }

    fn schedule(&mut self) {
        if self.link != LinkState::Online || self.active.is_some() {
            return;
        }
        let Some((slot, entry)) = self.slots.iter_mut().enumerate().find_map(|(i, s)| {
            s.as_mut()
                .filter(|e| e.state == ScanState::Queued)
                .map(|e| (i, e))
        }) else {
            return;
        };
        let bit = 1u64 << entry.mac.get();
        let xid = if self.xid_by_mac & bit == 0 {
            0
        } else {
            EXPLICIT_XID_BIT
        };
        self.xid_by_mac ^= bit;
        entry.state = ScanState::Sending;
        self.tx_token = self.tx_token.next();
        self.active = Some(Transaction::new(
            ProbeOp { slot, xid },
            ping_frame(self.local, entry.mac, xid),
            self.tx_token,
        ));
    }
}

const fn ping_frame(local: MacId, target: MacId, xid: u8) -> CanFrame {
    // Vol. 3 Ed. 1.16 §2-7.2.1, table 2-7.5: Group Select F is Node Ping.
    CanFrame::from_array(
        can_id::ucmm_request_id(local),
        [
            target.get() | xid,
            service::UCMM_OPEN,
            0,
            NODE_PING_GROUP_PORT,
        ],
    )
}

impl<const N: usize> Node for HostPing<N> {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let Some(tx) = &mut self.active else {
            return Ok(());
        };
        let slot = tx.operation.slot;
        let xid = tx.operation.xid;
        let Some(entry) = self.slots.get(slot).copied().flatten() else {
            return Ok(());
        };
        // Vol. 3 Ed. 1.16 §2-7.2.7 and §2-7.3.4. Match both MAC IDs, XID,
        // service, error and length before accepting the ping response.
        if frame.id() == can_id::ucmm_response_id(entry.mac)
            && frame.data()
                == [
                    self.local.get() | xid,
                    service::ERROR_RESPONSE,
                    general_status::INVALID_PARAMETER,
                    ucmm_status::INVALID_GROUP_SELECT,
                ]
            && tx.receive(*frame).is_some()
        {
            self.finish_active(slot, ScanState::UcmmResponded);
        }
        Ok(())
    }

    fn on_time(&mut self, now_ms: u64) {
        self.now_ms = self.now_ms.max(now_ms);
        let Some(tx) = &mut self.active else {
            return;
        };
        let slot = tx.operation.slot;
        if tx.timed_out(self.now_ms, RetryPolicy::Once, &mut self.tx_token) {
            self.finish_active(slot, ScanState::NoResponse);
        } else if tx.pending_tx().is_some()
            && let Some(Some(entry)) = self.slots.get_mut(slot)
        {
            entry.state = ScanState::Sending;
        }
    }

    fn next_deadline(&self) -> Option<u64> {
        self.active.as_ref()?.deadline()
    }

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        self.active.as_ref()?.pending_tx()
    }

    /// Feed current monotonic time before reporting actual bus transmission.
    /// The response timer runs from that confirmation (Vol. 3 §2-10.1).
    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        let Some(tx) = &mut self.active else {
            return TxCompletion::Stale;
        };
        let slot = tx.operation.slot;
        let (completion, late) = tx.complete_tx(token, self.now_ms, outcome, &mut self.tx_token);
        if completion.is_stale() {
            return TxCompletion::Stale;
        }
        if late.is_some() {
            self.finish_active(slot, ScanState::UcmmResponded);
        } else if outcome == TxOutcome::Sent
            && let Some(Some(entry)) = self.slots.get_mut(slot)
        {
            entry.state = ScanState::Waiting;
        }
        TxCompletion::Applied
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_ping_probes_and_marks_responders_and_timeouts() {
        let mut ping = HostPing::<2>::new(MacId::new(1).unwrap());
        assert!(ping.is_empty());
        assert_eq!(ping.local_mac().get(), 1);
        ping.add(MacId::new(4).unwrap()).unwrap();
        ping.add(MacId::new(5).unwrap()).unwrap();
        assert_eq!(ping.len(), 2);
        ping.set_link_state(LinkState::Online);

        let pending = ping.pending_tx().unwrap();
        assert_eq!(pending.frame.id().raw(), 0x781);
        assert_eq!(pending.frame.data(), &[4, 0x4b, 0, 0xf0]);
        let token = pending.token;
        assert_eq!(
            ping.complete_tx(token.next(), TxOutcome::Sent),
            TxCompletion::Stale
        );
        assert_eq!(
            ping.complete_tx(token, TxOutcome::Sent),
            TxCompletion::Applied
        );
        ping.on_frame(&CanFrame::from_raw(0x744, &[1, 0x94, 0x20, 0x01]).unwrap())
            .unwrap();
        assert_eq!(
            ping.status(MacId::new(4).unwrap()),
            Some(ScanState::UcmmResponded)
        );

        assert_eq!(ping.pending_frame().unwrap().data(), &[5, 0x4b, 0, 0xf0]);
        ping.tx_result(TxOutcome::Sent);
        ping.on_time(1_000);
        ping.tx_result(TxOutcome::Sent);
        ping.on_time(2_000);
        assert_eq!(
            ping.status(MacId::new(5).unwrap()),
            Some(ScanState::NoResponse)
        );
    }
}
