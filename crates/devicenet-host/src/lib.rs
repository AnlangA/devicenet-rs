#![no_std]
#![forbid(unsafe_code)]

//! Fixed-capacity DeviceNet scanner on a link admitted by the application.
//! [`HostPing`] uses Node Ping for inventory. [`Group2Admission`] implements
//! the UCMM Open checks for a controller seeking ownership. After both Open
//! attempts time out, [`Group2Client::allocate_prequalified`] requests the
//! predefined explicit + Poll connections. Each transaction uses [`Node`]
//! and a single driver-owned transmit mailbox.

use devicenet_core::{CanFrame, MacId, Node, ReceiveBusy};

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
pub use transaction::{ClientError, ClientError as Group2Error, ClientResponse};
pub use ucmm_client::{UcmmClient, UcmmState};

const UCMM_REQUEST: u16 = devicenet_core::protocol::can_id::UCMM_REQUEST_BASE;
const UCMM_RESPONSE: u16 = devicenet_core::protocol::can_id::UCMM_RESPONSE_BASE;
// Scanner policy: wait one second after transmission and retry once.
const RESPONSE_WAIT_MS: u64 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanError {
    LocalAddress,
    Duplicate,
    Full,
    Unknown,
    ProbeInProgress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanState {
    Queued,
    Sending,
    Waiting,
    UcmmResponded,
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

impl<const N: usize> HostPing<N> {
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

    /// Set true only after the local network-access state machine admits this
    /// MAC ID (DeviceNet Vol. 3 Ed. 1.16 §2-3). On bus-off, first withdraw
    /// driver-owned TX work, then set false. A new admission reprobes the list.
    pub fn set_link_online(&mut self, online: bool) {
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

    pub fn remove(&mut self, mac: MacId) -> Result<(), ScanError> {
        let slot = self.idle_slot(mac)?;
        self.slots[slot] = None;
        Ok(())
    }

    /// Queue another ping without disturbing a probe for a different node.
    pub fn rescan(&mut self, mac: MacId) -> Result<(), ScanError> {
        let slot = self.idle_slot(mac)?;
        self.slots[slot] = Some(Entry {
            mac,
            state: ScanState::Queued,
        });
        self.schedule();
        Ok(())
    }

    pub fn status(&self, mac: MacId) -> Option<ScanState> {
        self.nodes()
            .find(|(id, _)| *id == mac)
            .map(|(_, state)| state)
    }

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
    fn tx_result(&mut self, sent: bool) {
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
        } else if sent {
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

    #[test]
    fn host_ping_probes_and_marks_responders_and_timeouts() {
        let mut ping = HostPing::<2>::new(MacId::new(1).unwrap());
        ping.add(MacId::new(4).unwrap()).unwrap();
        ping.add(MacId::new(5).unwrap()).unwrap();
        ping.set_link_online(true);

        let frame = *ping.pending_tx().unwrap();
        assert_eq!(frame.id(), 0x781);
        assert_eq!(frame.data(), &[4, 0x4b, 0, 0xf0]);
        ping.tx_result(true);
        ping.on_frame(&CanFrame::new(0x744, &[1, 0x94, 0x20, 0x01]).unwrap())
            .unwrap();
        assert_eq!(
            ping.status(MacId::new(4).unwrap()),
            Some(ScanState::UcmmResponded)
        );

        assert_eq!(ping.pending_tx().unwrap().data(), &[5, 0x4b, 0, 0xf0]);
        ping.tx_result(true);
        ping.on_time(1_000);
        ping.tx_result(true);
        ping.on_time(2_000);
        assert_eq!(
            ping.status(MacId::new(5).unwrap()),
            Some(ScanState::NoResponse)
        );
    }
}
