#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Fixed-capacity, zero-heap DeviceNet scanner and explicit/I/O client for controller nodes.
//!
//! Provides composable, event-driven state machines implementing [`Node`] for a single
//! driver-owned CAN transmit mailbox (DeviceNet Vol. 3 Ed. 1.16 §§2-7, 3-5..3-16):
//! - [`scanner::Scanner`]: multi-node scanner combining duplicate-MAC admission, automatic
//!   UCMM vs. Group 2 Only discovery, predefined I/O scheduling, [`local::LocalServer`], and
//!   [`Group2Proxy`].
//! - [`HostPing`]: serialized UCMM Node Ping inventory prober.
//! - [`Group2Admission`] and [`Group2Client`]: controller prequalification (Vol. 3 §3-15.1)
//!   and predefined explicit + Poll sessions with automatic fragmentation.
//! - [`UcmmClient`] and [`ExplicitExchange`]: dynamic UCMM explicit connections and
//!   fragmented explicit transactions.
//! - [`io::IoScanner`]: scheduler for Poll, Bit-Strobe, Multicast Poll, COS, and Cyclic I/O.
//!
//! # Examples
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use devicenet_core::{CanFrame, MacId, Node, TxOutcome};
//! use devicenet_host::{HostPing, LinkState, ScanState};
//!
//! let local = MacId::try_from(1)?;
//! let remote = MacId::try_from(4)?;
//! let mut ping = HostPing::<4>::new(local);
//! ping.add(remote)?;
//! ping.set_link_state(LinkState::Online);
//!
//! if let Some(frame) = ping.pending_tx().copied() {
//!     assert_eq!(frame.id(), 0x781);
//!     ping.tx_result(TxOutcome::Sent);
//! }
//! let reply = CanFrame::new(0x744, &[1, 0x94, 0x20, 0x01])?;
//! ping.on_frame(&reply)?;
//! assert_eq!(ping.status(remote), Some(ScanState::UcmmResponded));
//! # Ok(())
//! # }
//! ```

use core::fmt;
use devicenet_core::{CanFrame, MacId, Node, ReceiveBusy, TxOutcome};

mod admission;
mod explicit;
pub use explicit::{ExplicitExchange, ExplicitRoute};
mod group2;
pub mod io;
pub mod local;
mod proxy;
pub mod scanner;
pub use proxy::Group2Proxy;
mod transaction;
mod ucmm_client;
pub use admission::{AdmissionError, Group2Admission};
pub use devicenet_core::MessageBodyFormat;
pub use group2::{Group2Client, Group2State};
pub use transaction::{ClientError, ClientResponse};
pub use ucmm_client::{UcmmClient, UcmmState};

const UCMM_REQUEST: u16 = devicenet_core::protocol::can_id::UCMM_REQUEST_BASE;
const UCMM_RESPONSE: u16 = devicenet_core::protocol::can_id::UCMM_RESPONSE_BASE;
// Scanner policy: wait one second after transmission and retry once.
const RESPONSE_WAIT_MS: u64 = 1_000;

/// Admission state of the underlying CAN/DeviceNet link.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LinkState {
    /// Local MAC ID has been admitted to the DeviceNet bus.
    Online,
    /// Link is offline or bus-off; driver TX mailboxes must be withdrawn.
    Offline,
}

/// Errors returned when modifying the [`HostPing`] scan list.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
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

impl core::error::Error for ScanError {}

/// Probe state of one entry in [`HostPing`].
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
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

enum Phase {
    Transmit(CanFrame),
    AwaitResponse { deadline: u64 },
}

struct Probe {
    slot: usize,
    xid: u8,
    retry: bool,
    late_reply: bool,
    phase: Phase,
}

/// Serializes Node Ping probes so there is at most one outstanding CAN transmission.
pub struct HostPing<const N: usize> {
    local: MacId,
    slots: [Option<Entry>; N],
    active: Option<Probe>,
    online: bool,
    now_ms: u64,
    // Alternate the one-bit transaction ID independently per destination,
    // including across removal and re-addition of a scan-list entry.
    xid_by_mac: u64,
}

impl<const N: usize> fmt::Debug for HostPing<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let active_mac = self
            .active
            .as_ref()
            .and_then(|probe| self.slots[probe.slot].map(|entry| entry.mac));
        f.debug_struct("HostPing")
            .field("local", &self.local)
            .field("online", &self.online)
            .field("now_ms", &self.now_ms)
            .field("active_target", &active_mac)
            .finish_non_exhaustive()
    }
}

impl<const N: usize> HostPing<N> {
    /// Create an offline Node Ping scanner bound to `local`.
    #[must_use]
    pub const fn new(local: MacId) -> Self {
        Self {
            local,
            slots: [None; N],
            active: None,
            online: false,
            now_ms: 0,
            xid_by_mac: 0,
        }
    }

    /// Transition the scanner's link admission state.
    ///
    /// Set [`LinkState::Online`] only after the local network-access state machine admits
    /// this MAC ID (DeviceNet Vol. 3 Ed. 1.16 §2-3). On bus-off, first withdraw
    /// driver-owned TX work, then set [`LinkState::Offline`]. A new admission reprobes the list.
    pub fn set_link_state(&mut self, state: LinkState) {
        let online = state == LinkState::Online;
        if self.online == online {
            return;
        }
        self.online = online;
        if online {
            self.schedule();
        } else {
            self.active = None;
            for entry in self.slots.iter_mut().flatten() {
                entry.state = ScanState::Queued;
            }
        }
    }

    /// Add `mac` to the scan list and schedule a probe if the link is online.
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
        if self.status(mac).is_some() {
            return Err(ScanError::Duplicate);
        }
        let slot = self
            .slots
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(ScanError::Full)?;
        *slot = Some(Entry {
            mac,
            state: ScanState::Queued,
        });
        self.schedule();
        Ok(())
    }

    /// Remove an idle entry from the scan list.
    ///
    /// # Errors
    ///
    /// Returns [`ScanError::Unknown`] if `mac` is not in the scan list, or
    /// [`ScanError::ProbeInProgress`] if `mac` is currently being probed.
    pub fn remove(&mut self, mac: MacId) -> Result<(), ScanError> {
        let slot = self.idle_slot(mac)?;
        self.slots[slot] = None;
        Ok(())
    }

    /// Queue another ping without disturbing a probe for a different node.
    ///
    /// # Errors
    ///
    /// Returns [`ScanError::Unknown`] if `mac` is not in the scan list, or
    /// [`ScanError::ProbeInProgress`] if `mac` is currently being probed.
    pub fn rescan(&mut self, mac: MacId) -> Result<(), ScanError> {
        let slot = self.idle_slot(mac)?;
        self.slots[slot] = Some(Entry {
            mac,
            state: ScanState::Queued,
        });
        self.schedule();
        Ok(())
    }

    /// Return the current probe state for `mac`, if present in the scan list.
    #[must_use]
    pub fn status(&self, mac: MacId) -> Option<ScanState> {
        self.nodes()
            .find(|(id, _)| *id == mac)
            .map(|(_, state)| state)
    }

    /// Iterate over all configured scan targets and their current probe states.
    pub fn nodes(&self) -> impl Iterator<Item = (MacId, ScanState)> + '_ {
        self.slots
            .iter()
            .flatten()
            .map(|entry| (entry.mac, entry.state))
    }

    fn idle_slot(&self, mac: MacId) -> Result<usize, ScanError> {
        let slot = self
            .slots
            .iter()
            .position(|s| s.is_some_and(|e| e.mac == mac))
            .ok_or(ScanError::Unknown)?;
        if self.active.as_ref().is_some_and(|probe| probe.slot == slot) {
            return Err(ScanError::ProbeInProgress);
        }
        Ok(slot)
    }

    fn schedule(&mut self) {
        if !self.online || self.active.is_some() {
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
            devicenet_core::protocol::fragment::EXPLICIT_XID_BIT
        };
        self.xid_by_mac ^= bit;
        entry.state = ScanState::Sending;
        self.active = Some(Probe {
            slot,
            xid,
            retry: false,
            late_reply: false,
            phase: Phase::Transmit(ping(self.local, entry.mac, xid)),
        });
    }
}

fn ping(local: MacId, target: MacId, xid: u8) -> CanFrame {
    use devicenet_core::protocol::service;
    const NODE_PING_GROUP_PORT: u8 = 0xf0;
    // Vol. 3 Ed. 1.16 §2-7.2.1, table 2-7.5: Group Select F is Node Ping.
    let data = [
        target.get() | xid,
        service::UCMM_OPEN,
        0,
        NODE_PING_GROUP_PORT,
    ];
    CanFrame::new(UCMM_REQUEST | u16::from(local.get()), &data)
        .expect("group 3 request identifier and four data bytes fit classic CAN")
}

impl<const N: usize> Node for HostPing<N> {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let Some(probe) = &mut self.active else {
            return Ok(());
        };
        if matches!(probe.phase, Phase::Transmit(_)) && !probe.retry {
            return Ok(());
        }
        let Some(entry) = &mut self.slots[probe.slot] else {
            return Ok(());
        };
        // Vol. 3 Ed. 1.16 §2-7.2.7 and §2-7.3.4. Match both MAC IDs, XID,
        // service, error and length before accepting the ping response.
        if frame.id() == (UCMM_RESPONSE | u16::from(entry.mac.get()))
            && frame.data()
                == [
                    self.local.get() | probe.xid,
                    devicenet_core::protocol::service::ERROR_RESPONSE,
                    devicenet_core::protocol::general_status::INVALID_PARAMETER,
                    devicenet_core::protocol::additional_status::INVALID_BODY_FORMAT,
                ]
        {
            // The first reply can arrive while the driver owns a retry. Keep
            // the mailbox stable until its completion (or rejection).
            if matches!(probe.phase, Phase::Transmit(_)) {
                probe.late_reply = true;
                return Ok(());
            }
            entry.state = ScanState::UcmmResponded;
            self.active = None;
            self.schedule();
        }
        Ok(())
    }

    fn on_time(&mut self, now_ms: u64) {
        self.now_ms = self.now_ms.max(now_ms);
        let Some(probe) = &mut self.active else {
            return;
        };
        let Phase::AwaitResponse { deadline } = probe.phase else {
            return;
        };
        if self.now_ms < deadline {
            return;
        }
        let Some(entry) = &mut self.slots[probe.slot] else {
            return;
        };
        if probe.retry {
            entry.state = ScanState::NoResponse;
            self.active = None;
            self.schedule();
        } else {
            probe.retry = true;
            probe.phase = Phase::Transmit(ping(self.local, entry.mac, probe.xid));
            entry.state = ScanState::Sending;
        }
    }

    fn next_deadline(&self) -> Option<u64> {
        match &self.active.as_ref()?.phase {
            Phase::AwaitResponse { deadline } => Some(*deadline),
            Phase::Transmit(_) => None,
        }
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        match &self.active.as_ref()?.phase {
            Phase::Transmit(frame) => Some(frame),
            Phase::AwaitResponse { .. } => None,
        }
    }

    /// Feed current monotonic time before reporting actual bus transmission.
    /// The response timer runs from that confirmation (Vol. 3 §2-10.1).
    fn tx_result(&mut self, outcome: TxOutcome) {
        let Some(probe) = &mut self.active else {
            return;
        };
        if !matches!(probe.phase, Phase::Transmit(_)) {
            return;
        }
        if probe.late_reply {
            if let Some(entry) = &mut self.slots[probe.slot] {
                entry.state = ScanState::UcmmResponded;
            }
            self.active = None;
            self.schedule();
        } else if outcome == TxOutcome::Sent {
            probe.phase = Phase::AwaitResponse {
                deadline: self.now_ms.saturating_add(RESPONSE_WAIT_MS),
            };
            if let Some(entry) = &mut self.slots[probe.slot] {
                entry.state = ScanState::Waiting;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::error::Error;
    use core::fmt::Write;

    struct FixedString {
        buf: [u8; 128],
        len: usize,
    }

    impl FixedString {
        const fn new() -> Self {
            Self {
                buf: [0; 128],
                len: 0,
            }
        }

        fn as_str(&self) -> &str {
            core::str::from_utf8(&self.buf[..self.len]).unwrap()
        }
    }

    impl Write for FixedString {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            let bytes = s.as_bytes();
            let end = self.len + bytes.len();
            if end > self.buf.len() {
                return Err(fmt::Error);
            }
            self.buf[self.len..end].copy_from_slice(bytes);
            self.len = end;
            Ok(())
        }
    }

    fn render(value: impl fmt::Display) -> FixedString {
        let mut out = FixedString::new();
        write!(&mut out, "{value}").unwrap();
        out
    }

    #[test]
    fn host_ping_probes_and_marks_responders_and_timeouts() {
        let mut ping = HostPing::<2>::new(MacId::new(1).unwrap());
        ping.add(MacId::new(4).unwrap()).unwrap();
        ping.add(MacId::new(5).unwrap()).unwrap();
        ping.set_link_state(LinkState::Online);

        let frame = *ping.pending_tx().unwrap();
        assert_eq!(frame.id(), 0x781);
        assert_eq!(frame.data(), &[4, 0x4b, 0, 0xf0]);
        ping.tx_result(TxOutcome::Sent);
        ping.on_frame(&CanFrame::new(0x744, &[1, 0x94, 0x20, 0x01]).unwrap())
            .unwrap();
        assert_eq!(
            ping.status(MacId::new(4).unwrap()),
            Some(ScanState::UcmmResponded)
        );

        assert_eq!(ping.pending_tx().unwrap().data(), &[5, 0x4b, 0, 0xf0]);
        ping.tx_result(TxOutcome::Sent);
        ping.on_time(1_000);
        ping.tx_result(TxOutcome::Sent);
        ping.on_time(2_000);
        assert_eq!(
            ping.status(MacId::new(5).unwrap()),
            Some(ScanState::NoResponse)
        );
    }

    #[test]
    fn all_host_error_types_implement_display_error_and_source() {
        const fn assert_error<T: Error + Send + Sync + 'static>() {}
        assert_error::<ScanError>();
        assert_error::<AdmissionError>();
        assert_error::<ClientError>();
        assert_error::<io::IoError>();
        assert_error::<scanner::ScannerError>();

        assert_eq!(render(ScanError::Full).as_str(), "scan list full");
        assert!(ScanError::Full.source().is_none());

        let adm = AdmissionError::OpenRejected {
            general: 0x02,
            additional: 0x01,
        };
        assert_eq!(
            render(adm).as_str(),
            "UCMM open rejected (general 0x02, additional 0x01)"
        );
        assert!(adm.source().is_none());

        let cli = ClientError::Remote {
            general: 0x0b,
            additional: 0x02,
        };
        assert_eq!(
            render(cli).as_str(),
            "remote error (general 0x0b, additional 0x02)"
        );
        assert!(cli.source().is_none());

        assert_eq!(
            render(io::IoError::InvalidSize).as_str(),
            "invalid I/O payload size"
        );
        assert!(io::IoError::InvalidSize.source().is_none());

        let proto = scanner::ScannerError::Protocol(ClientError::Timeout);
        assert_eq!(
            render(proto).as_str(),
            "protocol error: transaction timed out"
        );
        let proto_src = proto
            .source()
            .expect("ScannerError::Protocol exposes source");
        assert_eq!(render(proto_src).as_str(), "transaction timed out");

        let io_err = scanner::ScannerError::Io(io::IoError::Conflict);
        assert_eq!(
            render(io_err).as_str(),
            "I/O error: conflicting I/O channel configuration"
        );
        let io_src = io_err.source().expect("ScannerError::Io exposes source");
        assert_eq!(
            render(io_src).as_str(),
            "conflicting I/O channel configuration"
        );

        assert!(scanner::ScannerError::Busy.source().is_none());
    }
}
