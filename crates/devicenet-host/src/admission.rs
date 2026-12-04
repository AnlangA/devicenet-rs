use core::fmt;
use devicenet_core::{
    CanFrame, ExplicitGroup, MacId, Node, ReceiveBusy, TxOutcome,
    protocol::{
        additional_status, can_id,
        connection::UCMM_BODY_FORMAT_16_16,
        fragment::{EXPLICIT_NO_XID_MASK, EXPLICIT_XID_BIT},
        general_status, service,
    },
};

use crate::{ClientError, RESPONSE_WAIT_MS, UCMM_REQUEST, UCMM_RESPONSE};

/// The target responded on its UCMM port, or its response prevented admission.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum AdmissionError {
    /// The Open succeeded and its temporary connection has been closed.
    RemoteUcmm,
    /// A lower-numbered controller attempted to acquire the same server (§3-15.4.2).
    CompetingController,
    /// The peer rejected the UCMM Open request with a CIP Error Response.
    OpenRejected {
        /// CIP general status code.
        general: u8,
        /// DeviceNet additional status code.
        additional: u8,
    },
    /// The peer sent an unexpected or malformed UCMM reply.
    UnexpectedResponse,
    /// The target opened this connection. Its release was not confirmed.
    CloseUnconfirmed {
        /// Connection Object instance ID that remains open on the peer.
        instance: u16,
    },
}

impl fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RemoteUcmm => f.write_str("remote node responded on UCMM"),
            Self::CompetingController => f.write_str("competing controller with lower MAC ID"),
            Self::OpenRejected {
                general,
                additional,
            } => write!(
                f,
                "UCMM open rejected (general 0x{general:02x}, additional 0x{additional:02x})"
            ),
            Self::UnexpectedResponse => f.write_str("unexpected UCMM response"),
            Self::CloseUnconfirmed { instance } => {
                write!(f, "UCMM close unconfirmed for instance {instance}")
            }
        }
    }
}

impl core::error::Error for AdmissionError {}

pub(crate) fn management_request(local: MacId, data: [u8; 4]) -> CanFrame {
    CanFrame::new(UCMM_REQUEST | u16::from(local.get()), &data)
        .expect("UCMM requests use a standard CAN ID and four data bytes")
}

/// Build a UCMM Open Request (Vol. 3 Ed. 1.16 §2-7.2.1) requesting 16/16 format.
pub(crate) fn open_request(
    local: MacId,
    remote: MacId,
    group: ExplicitGroup,
    source_id: u8,
) -> CanFrame {
    management_request(
        local,
        [
            remote.get(),
            service::UCMM_OPEN,
            UCMM_BODY_FORMAT_16_16,
            ((group as u8) << can_id::UCMM_GROUP_SHIFT) | source_id,
        ],
    )
}

pub(crate) fn close_request(local: MacId, remote: MacId, xid: u8, instance: u16) -> CanFrame {
    let [lo, hi] = instance.to_le_bytes();
    management_request(local, [remote.get() | xid, service::UCMM_CLOSE, lo, hi])
}

/// Detect whether another controller with a strictly lower MAC ID is attempting
/// to acquire the same remote node via UCMM Open (Vol. 3 Ed. 1.16 §3-15.4.2).
pub(crate) fn is_competing_open(local: MacId, remote: MacId, frame: &CanFrame) -> bool {
    (UCMM_REQUEST..UCMM_REQUEST + u16::from(local.get())).contains(&frame.id())
        && matches!(frame.data(), [header, s, _, _] if *s == service::UCMM_OPEN && header & EXPLICIT_NO_XID_MASK == remote.get())
}

pub(crate) fn parse_open_instance(lo: u8, hi: u8) -> Option<u16> {
    let instance = u16::from_le_bytes([lo, hi]);
    (instance != 0).then_some(instance)
}

#[derive(Clone, Copy, Debug)]
enum Operation {
    Open,
    Close(u16),
}

enum Phase {
    Transmit,
    Waiting(u64),
    Complete(Option<Result<(), AdmissionError>>),
}

/// Normal (non-QuickConnect) Group 2 Only controller admission handshake (Vol. 3 Ed. 1.16 §3-15.1).
///
/// Operates on an already-online local MAC ID. Reserve local Group 3 source message ID `0`
/// and serialize UCMM requests to this peer while running, driving the handshake to
/// completion on the same link including cleanup of any temporary UCMM connection.
pub struct Group2Admission {
    local: MacId,
    remote: MacId,
    now_ms: u64,
    operation: Operation,
    frame: CanFrame,
    phase: Phase,
    retried: bool,
    contested: bool,
    late_reply: Option<CanFrame>,
}

impl fmt::Debug for Group2Admission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let phase = match &self.phase {
            Phase::Transmit => "Transmit",
            Phase::Waiting(_) => "Waiting",
            Phase::Complete(_) => "Complete",
        };
        f.debug_struct("Group2Admission")
            .field("local", &self.local)
            .field("remote", &self.remote)
            .field("operation", &self.operation)
            .field("phase", &phase)
            .field("retried", &self.retried)
            .field("contested", &self.contested)
            .finish_non_exhaustive()
    }
}

impl Group2Admission {
    /// Start a Group 2 Only UCMM admission handshake targeting `remote`.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidAddress`] when `local == remote`.
    pub fn new(local: MacId, remote: MacId) -> Result<Self, ClientError> {
        if local == remote {
            return Err(ClientError::InvalidAddress);
        }
        // §2-7.2.1: request body format 16/16, group 3, source message ID 0.
        let frame = open_request(local, remote, ExplicitGroup::Three, 0);
        Ok(Self {
            local,
            remote,
            now_ms: 0,
            operation: Operation::Open,
            frame,
            phase: Phase::Transmit,
            retried: false,
            contested: false,
            late_reply: None,
        })
    }

    /// Consume the completed admission outcome once both UCMM Open attempts finish.
    ///
    /// `Ok(())` means two Open response windows elapsed and the controller may attempt a
    /// Group 2 Only allocation; only its Allocate reply establishes ownership or presence.
    pub fn take_result(&mut self) -> Option<Result<(), AdmissionError>> {
        match &mut self.phase {
            Phase::Complete(result) => result.take(),
            _ => None,
        }
    }

    /// Return an opened remote UCMM instance whose Close request is still in flight.
    ///
    /// Retain this instance ID for recovery if link admission is lost during this window.
    #[must_use]
    pub fn pending_close_instance(&self) -> Option<u16> {
        match (&self.operation, &self.phase) {
            (Operation::Close(id), Phase::Transmit | Phase::Waiting(_)) => Some(*id),
            _ => None,
        }
    }

    fn receive(&mut self, frame: &CanFrame) {
        let result = match (self.operation, frame.data()) {
            (Operation::Open, &[_, s, _, _, lo, hi]) if s == service::UCMM_OPEN_REPLY => {
                let Some(instance) = parse_open_instance(lo, hi) else {
                    self.phase = Phase::Complete(Some(Err(AdmissionError::UnexpectedResponse)));
                    return;
                };
                // §2-7.2.2 and §2-7.2.4: the instance is always little-endian
                // UINT, independent of the negotiated explicit body format.
                self.operation = Operation::Close(instance);
                self.frame = close_request(self.local, self.remote, EXPLICIT_XID_BIT, instance);
                self.phase = Phase::Transmit;
                self.retried = false;
                return;
            }
            (Operation::Open, &[_, s, general, additional]) if s == service::ERROR_RESPONSE => {
                AdmissionError::OpenRejected {
                    general,
                    additional,
                }
            }
            (Operation::Open, _) => AdmissionError::UnexpectedResponse,
            (Operation::Close(_), [_, s]) if *s == service::UCMM_CLOSE_REPLY => {
                // A repeated Close may report that the instance no longer exists.
                AdmissionError::RemoteUcmm
            }
            (Operation::Close(_), [_, s, g, a])
                if *s == service::ERROR_RESPONSE
                    && *g == general_status::OBJECT_DOES_NOT_EXIST
                    && *a == additional_status::NONE =>
            {
                // A repeated Close may report that the instance no longer exists.
                AdmissionError::RemoteUcmm
            }
            (Operation::Close(instance), _) => AdmissionError::CloseUnconfirmed { instance },
        };
        self.phase = Phase::Complete(Some(Err(result)));
    }
}

impl Node for Group2Admission {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if matches!(self.operation, Operation::Open)
            && is_competing_open(self.local, self.remote, frame)
        {
            self.contested = true;
            if matches!(self.phase, Phase::Complete(Some(Ok(())))) {
                self.phase = Phase::Complete(Some(Err(AdmissionError::CompetingController)));
            }
        }
        let xid = match self.operation {
            Operation::Open => 0,
            Operation::Close(_) => EXPLICIT_XID_BIT,
        };
        let [header, service, ..] = frame.data() else {
            return Ok(());
        };
        if frame.id() != (UCMM_RESPONSE | u16::from(self.remote.get()))
            || *header != (self.local.get() | xid)
            || service & service::REPLY_BIT == 0
        {
            return Ok(());
        }
        match self.phase {
            // The adapter may deliver RX at the same time as a timeout. Until
            // the caller collects the result, a response can still supersede it.
            Phase::Waiting(_) | Phase::Complete(Some(Ok(()))) => self.receive(frame),
            Phase::Transmit if self.retried && self.late_reply.is_none() => {
                // A late response must not overwrite a retry which the CAN
                // driver may already own. Process it at the mailbox handoff.
                self.late_reply = Some(*frame);
            }
            _ => {}
        }
        Ok(())
    }

    fn on_time(&mut self, now_ms: u64) {
        self.now_ms = self.now_ms.max(now_ms);
        let Phase::Waiting(deadline) = self.phase else {
            return;
        };
        if self.now_ms < deadline {
            return;
        }
        if self.retried {
            let result = match self.operation {
                Operation::Open if self.contested => Err(AdmissionError::CompetingController),
                Operation::Open => Ok(()),
                Operation::Close(instance) => Err(AdmissionError::CloseUnconfirmed { instance }),
            };
            self.phase = Phase::Complete(Some(result));
        } else {
            self.retried = true;
            self.phase = Phase::Transmit;
        }
    }

    fn next_deadline(&self) -> Option<u64> {
        match self.phase {
            Phase::Waiting(deadline) => Some(deadline),
            _ => None,
        }
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        matches!(self.phase, Phase::Transmit).then_some(&self.frame)
    }

    fn tx_result(&mut self, outcome: TxOutcome) {
        if !matches!(self.phase, Phase::Transmit) {
            return;
        }
        if let Some(reply) = self.late_reply.take() {
            self.receive(&reply);
        } else if outcome == TxOutcome::Sent {
            self.phase = Phase::Waiting(self.now_ms.saturating_add(RESPONSE_WAIT_MS));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn admission() -> Group2Admission {
        Group2Admission::new(MacId::new(1).unwrap(), MacId::new(2).unwrap()).unwrap()
    }

    fn reply(node: &mut Group2Admission, id: u16, data: &[u8]) {
        node.on_frame(&CanFrame::new(id, data).unwrap()).unwrap();
    }

    #[test]
    fn two_open_timeouts_count_only_confirmed_transmissions() {
        // Vol. 3 Ed. 1.16 §3-15.1. CT31.4 GT-1000-D.log, records 32/35.
        let mut node = admission();
        let open = CanFrame::new(0x781, &[2, 0x4b, 2, 0x30]).unwrap();
        node.tx_result(TxOutcome::Retry);
        node.on_time(10_000);
        assert_eq!(node.pending_tx(), Some(&open));
        assert_eq!(node.next_deadline(), None);
        node.tx_result(TxOutcome::Sent);
        assert_eq!(node.next_deadline(), Some(11_000));
        node.on_time(11_000);
        assert_eq!(node.pending_tx(), Some(&open));
        node.on_time(13_000);
        assert_eq!(node.take_result(), None);
        node.tx_result(TxOutcome::Sent);
        node.on_time(13_999);
        assert_eq!(node.take_result(), None);
        node.on_time(14_000);
        assert_eq!(node.take_result(), Some(Ok(())));
        assert_eq!(node.take_result(), None);
    }

    #[test]
    fn closes_the_instance_from_a_late_open_response() {
        // Vol. 3 Ed. 1.16 §2-7.2.2, §2-7.2.4 and §2-7.2.5.
        let mut node = admission();
        node.tx_result(TxOutcome::Sent);
        node.on_time(1_000);
        reply(&mut node, 0x742, &[1, 0xcb, 2, 0, 0x34, 0x12]);
        assert_eq!(node.pending_tx().unwrap().data()[1], 0x4b);
        node.tx_result(TxOutcome::Retry);
        assert_eq!(node.pending_tx().unwrap().data(), [0x42, 0x4c, 0x34, 0x12]);
        node.tx_result(TxOutcome::Sent);
        reply(&mut node, 0x742, &[0x41, 0xcc]);
        assert_eq!(node.take_result(), Some(Err(AdmissionError::RemoteUcmm)));
    }

    #[test]
    fn rejects_correlated_errors_and_filters_unrelated_traffic() {
        let mut node = admission();
        node.tx_result(TxOutcome::Sent);
        for (id, data) in [
            (0x743, [1, 0x94, 2, 1]),    // different server
            (0x742, [2, 0x94, 2, 1]),    // different destination
            (0x742, [0x41, 0x94, 2, 1]), // different transaction
            (0x742, [0x81, 0x94, 2, 1]), // fragmented
        ] {
            reply(&mut node, id, &data);
        }
        assert_eq!(node.next_deadline(), Some(1_000));
        reply(&mut node, 0x742, &[1, 0x94, 2, 1]);
        assert_eq!(
            node.take_result(),
            Some(Err(AdmissionError::OpenRejected {
                general: 2,
                additional: 1,
            }))
        );
        let mut node = admission();
        node.tx_result(TxOutcome::Sent);
        reply(&mut node, 0x742, &[1, 0xcb, 0]);
        assert_eq!(
            node.take_result(),
            Some(Err(AdmissionError::UnexpectedResponse))
        );
    }

    #[test]
    fn lost_close_reports_the_instance_to_recover() {
        let mut node = admission();
        node.tx_result(TxOutcome::Sent);
        reply(&mut node, 0x742, &[1, 0xcb, 0, 1, 2, 1]);
        node.tx_result(TxOutcome::Sent);
        node.on_time(1_000);
        node.tx_result(TxOutcome::Sent);
        node.on_time(2_000);
        assert_eq!(
            node.take_result(),
            Some(Err(AdmissionError::CloseUnconfirmed { instance: 0x0102 }))
        );
    }

    #[test]
    fn competing_controller_with_lower_mac_blocks_admission() {
        // Vol. 3 Ed. 1.16 §3-15.4.2.
        let mut node =
            Group2Admission::new(MacId::new(5).unwrap(), MacId::new(10).unwrap()).unwrap();
        node.tx_result(TxOutcome::Sent);
        // Higher-MAC controller (MAC 6) does not contest.
        reply(&mut node, 0x786, &[10, 0x4b, 2, 0x30]);
        // Lower-MAC controller (MAC 2) to a different target does not contest.
        reply(&mut node, 0x782, &[11, 0x4b, 2, 0x30]);
        // Lower-MAC controller (MAC 2) targeting MAC 10 contests.
        reply(&mut node, 0x782, &[10 | 0x40, 0x4b, 2, 0x30]);
        node.on_time(1_000);
        node.tx_result(TxOutcome::Sent);
        node.on_time(2_000);
        assert_eq!(
            node.take_result(),
            Some(Err(AdmissionError::CompetingController))
        );
    }
}
