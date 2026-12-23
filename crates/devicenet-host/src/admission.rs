//! Group 2 Only controller prequalification handshake (`DeviceNet` Vol. 3 Ed. 1.16 §3-15.1).

use crate::ClientError;
use crate::transaction::{RetryPolicy, Transaction};
use core::error::Error;
use core::fmt;
use devicenet_core::protocol::{
    additional_status, can_id,
    connection::UCMM_BODY_FORMAT_16_16,
    fragment::{EXPLICIT_NO_XID_MASK, EXPLICIT_XID_BIT},
    general_status, service,
};
use devicenet_core::{
    CanFrame, ExplicitError, ExplicitGroup, MacId, Node, PendingTx, ReceiveBusy, TxCompletion,
    TxOutcome, TxToken,
};

/// Proof token witnessing that `remote` failed to respond to two UCMM Open attempts
/// without contention from a lower-MAC controller (`DeviceNet` Vol. 3 Ed. 1.16 §3-15.1).
///
/// Consumed by [`crate::Group2Client::allocate`] and [`crate::Group2Client::allocate_set`]
/// to enforce prequalification at compile time.
#[must_use]
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Group2Prequalified {
    local: MacId,
    remote: MacId,
}

impl Group2Prequalified {
    /// Returns the admitted local controller MAC ID.
    #[must_use]
    pub const fn local(&self) -> MacId {
        self.local
    }

    /// Returns the prequalified remote Group 2 Only server MAC ID.
    #[must_use]
    pub const fn remote(&self) -> MacId {
        self.remote
    }

    pub(crate) const fn into_parts(self) -> (MacId, MacId) {
        (self.local, self.remote)
    }

    /// Construct a prequalification proof when admission was verified externally.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidAddress`] when `local == remote`.
    pub const fn assume(local: MacId, remote: MacId) -> Result<Self, ClientError> {
        if local.get() == remote.get() {
            return Err(ClientError::InvalidAddress);
        }
        Ok(Self { local, remote })
    }
}

/// The target responded on its UCMM port, or its response prevented admission.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AdmissionError {
    /// The Open succeeded and its temporary connection has been closed.
    RemoteUcmm,
    /// A lower-numbered controller attempted to acquire the same server (§3-15.4.2).
    CompetingController,
    /// The peer rejected the UCMM Open request with a CIP Error Response.
    OpenRejected(ExplicitError),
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
            Self::OpenRejected(err) => write!(f, "UCMM open rejected: {err}"),
            Self::UnexpectedResponse => f.write_str("unexpected UCMM response"),
            Self::CloseUnconfirmed { instance } => {
                write!(f, "UCMM close unconfirmed for instance {instance}")
            }
        }
    }
}

impl Error for AdmissionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::OpenRejected(err) => Some(err),
            _ => None,
        }
    }
}

pub(crate) const fn management_request(local: MacId, data: [u8; 4]) -> CanFrame {
    CanFrame::from_array(can_id::ucmm_request_id(local), data)
}

/// Build a UCMM Open Request (Vol. 3 Ed. 1.16 §2-7.2.1) requesting 16/16 format.
pub(crate) const fn open_request(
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
            (group.as_u8() << can_id::UCMM_GROUP_SHIFT) | source_id,
        ],
    )
}

pub(crate) const fn close_request(local: MacId, remote: MacId, xid: u8, instance: u16) -> CanFrame {
    let [lo, hi] = instance.to_le_bytes();
    management_request(local, [remote.get() | xid, service::UCMM_CLOSE, lo, hi])
}

/// Detect whether another controller with a strictly lower MAC ID is attempting
/// to acquire the same remote node via UCMM Open (Vol. 3 Ed. 1.16 §3-15.4.2).
pub(crate) fn is_competing_open(local: MacId, remote: MacId, frame: &CanFrame) -> bool {
    can_id::parse_ucmm_request(frame.id()).is_some_and(|sender| sender < local)
        && matches!(
            frame.data(),
            [header, s, _, group_id]
                if *s == service::UCMM_OPEN
                    && header & EXPLICIT_NO_XID_MASK == remote.get()
                    && ExplicitGroup::from_select(*group_id >> can_id::UCMM_GROUP_SHIFT).is_some()
        )
}

pub(crate) const fn parse_open_instance(lo: u8, hi: u8) -> Option<u16> {
    let instance = u16::from_le_bytes([lo, hi]);
    if instance != 0 { Some(instance) } else { None }
}

#[derive(Clone, Copy, Debug)]
enum Operation {
    Open,
    Close(u16),
}

enum State {
    Active(Transaction<Operation>),
    Complete(Option<Result<Group2Prequalified, AdmissionError>>),
}

/// Normal (non-`QuickConnect`) Group 2 Only controller admission handshake (Vol. 3 Ed. 1.16 §3-15.1).
///
/// Operates on an already-online local MAC ID. Reserve local Group 3 source message ID `0`
/// and serialize UCMM requests to this peer while running, driving the handshake to
/// completion on the same link including cleanup of any temporary UCMM connection.
pub struct Group2Admission {
    local: MacId,
    remote: MacId,
    now_ms: u64,
    tx_token: TxToken,
    state: State,
    contested: bool,
}

impl fmt::Debug for Group2Admission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (phase, operation) = match &self.state {
            State::Active(tx) => ("Active", Some(tx.operation)),
            State::Complete(_) => ("Complete", None),
        };
        f.debug_struct("Group2Admission")
            .field("local", &self.local)
            .field("remote", &self.remote)
            .field("phase", &phase)
            .field("operation", &operation)
            .field("contested", &self.contested)
            .finish_non_exhaustive()
    }
}

impl Group2Admission {
    /// Starts a Group 2 Only UCMM admission handshake targeting `remote`.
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
        let token = TxToken::from_raw(1);
        Ok(Self {
            local,
            remote,
            now_ms: 0,
            tx_token: token,
            state: State::Active(Transaction::new(Operation::Open, frame, token)),
            contested: false,
        })
    }

    /// Consume the completed admission outcome once both UCMM Open attempts finish.
    ///
    /// `Ok(proof)` means two Open response windows elapsed without UCMM reply or
    /// lower-MAC contention; pass `proof` to [`crate::Group2Client::allocate`].
    #[must_use]
    pub fn take_result(&mut self) -> Option<Result<Group2Prequalified, AdmissionError>> {
        match &mut self.state {
            State::Complete(result) => result.take(),
            State::Active(_) => None,
        }
    }

    /// Returns an opened remote UCMM instance whose Close request is still in flight.
    ///
    /// Retain this instance ID for recovery if link admission is lost during this window.
    #[must_use]
    pub const fn pending_close_instance(&self) -> Option<u16> {
        match &self.state {
            State::Active(tx) => match tx.operation {
                Operation::Close(id) => Some(id),
                Operation::Open => None,
            },
            State::Complete(_) => None,
        }
    }

    fn receive(&mut self, operation: Operation, frame: &CanFrame) {
        let result = match (operation, frame.data()) {
            (Operation::Open, &[_, s, _, _, lo, hi]) if s == service::UCMM_OPEN_REPLY => {
                let Some(instance) = parse_open_instance(lo, hi) else {
                    self.state = State::Complete(Some(Err(AdmissionError::UnexpectedResponse)));
                    return;
                };
                // §2-7.2.2 and §2-7.2.4: the instance is always little-endian
                // UINT, independent of the negotiated explicit body format.
                let frame = close_request(self.local, self.remote, EXPLICIT_XID_BIT, instance);
                self.tx_token = self.tx_token.next();
                self.state = State::Active(Transaction::new(
                    Operation::Close(instance),
                    frame,
                    self.tx_token,
                ));
                return;
            }
            (Operation::Open, &[_, s, general, additional]) if s == service::ERROR_RESPONSE => {
                match ExplicitError::from_codes(general, additional) {
                    Some(err) => AdmissionError::OpenRejected(err),
                    None => AdmissionError::UnexpectedResponse,
                }
            }
            (Operation::Open, _) => AdmissionError::UnexpectedResponse,
            (Operation::Close(_), &[_, s]) if s == service::UCMM_CLOSE_REPLY => {
                AdmissionError::RemoteUcmm
            }
            (Operation::Close(_), &[_, s, g, a])
                if s == service::ERROR_RESPONSE
                    && g == general_status::OBJECT_DOES_NOT_EXIST
                    && a == additional_status::NONE =>
            {
                // A repeated Close may report that the instance no longer exists.
                AdmissionError::RemoteUcmm
            }
            (Operation::Close(instance), _) => AdmissionError::CloseUnconfirmed { instance },
        };
        self.state = State::Complete(Some(Err(result)));
    }
}

impl Node for Group2Admission {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let open_phase = matches!(
            &self.state,
            State::Active(tx) if matches!(tx.operation, Operation::Open)
        ) || matches!(&self.state, State::Complete(Some(Ok(_))));
        if open_phase && is_competing_open(self.local, self.remote, frame) {
            self.contested = true;
            if matches!(&self.state, State::Complete(Some(Ok(_)))) {
                self.state = State::Complete(Some(Err(AdmissionError::CompetingController)));
            }
        }
        let operation = match &self.state {
            State::Active(tx) => tx.operation,
            State::Complete(Some(Ok(_))) => Operation::Open,
            State::Complete(_) => return Ok(()),
        };
        let xid = match operation {
            Operation::Open => 0,
            Operation::Close(_) => EXPLICIT_XID_BIT,
        };
        let [header, svc, ..] = frame.data() else {
            return Ok(());
        };
        if frame.id() != can_id::ucmm_response_id(self.remote)
            || *header != (self.local.get() | xid)
            || svc & service::REPLY_BIT == 0
        {
            return Ok(());
        }
        match &mut self.state {
            State::Active(tx) => {
                if let Some(reply) = tx.receive(*frame) {
                    self.receive(operation, &reply);
                }
            }
            // The adapter may deliver RX at the same time as a timeout. Until
            // the caller collects the result, a response can still supersede it.
            State::Complete(Some(Ok(_))) => self.receive(Operation::Open, frame),
            State::Complete(_) => {}
        }
        Ok(())
    }

    fn on_time(&mut self, now_ms: u64) {
        self.now_ms = self.now_ms.max(now_ms);
        let State::Active(tx) = &mut self.state else {
            return;
        };
        let operation = tx.operation;
        if tx.timed_out(self.now_ms, RetryPolicy::Once, &mut self.tx_token) {
            let result = match operation {
                Operation::Open if self.contested => Err(AdmissionError::CompetingController),
                Operation::Open => Ok(Group2Prequalified {
                    local: self.local,
                    remote: self.remote,
                }),
                Operation::Close(instance) => Err(AdmissionError::CloseUnconfirmed { instance }),
            };
            self.state = State::Complete(Some(result));
        }
    }

    fn next_deadline(&self) -> Option<u64> {
        match &self.state {
            State::Active(tx) => tx.deadline(),
            State::Complete(_) => None,
        }
    }

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        match &self.state {
            State::Active(tx) => tx.pending_tx(),
            State::Complete(_) => None,
        }
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        let State::Active(tx) = &mut self.state else {
            return TxCompletion::Stale;
        };
        let operation = tx.operation;
        let (completion, late) = tx.complete_tx(token, self.now_ms, outcome, &mut self.tx_token);
        if completion.is_stale() {
            return TxCompletion::Stale;
        }
        if let Some(reply) = late {
            self.receive(operation, &reply);
        }
        TxCompletion::Applied
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devicenet_core::CipError;

    fn admission() -> Group2Admission {
        Group2Admission::new(MacId::new(1).unwrap(), MacId::new(2).unwrap()).unwrap()
    }

    fn reply(node: &mut Group2Admission, id: u16, data: &[u8]) {
        node.on_frame(&CanFrame::from_raw(id, data).unwrap())
            .unwrap();
    }

    #[test]
    fn two_open_timeouts_count_only_confirmed_transmissions() {
        // Vol. 3 Ed. 1.16 §3-15.1. CT31.4 GT-1000-D.log, records 32/35.
        let mut node = admission();
        let open = CanFrame::from_raw(0x781, &[2, 0x4b, 2, 0x30]).unwrap();
        node.tx_result(TxOutcome::Retry);
        node.on_time(10_000);
        assert_eq!(node.pending_frame(), Some(&open));
        assert_eq!(node.next_deadline(), None);
        node.tx_result(TxOutcome::Sent);
        assert_eq!(node.next_deadline(), Some(11_000));
        node.on_time(11_000);
        assert_eq!(node.pending_frame(), Some(&open));
        node.on_time(13_000);
        assert_eq!(node.take_result(), None);
        node.tx_result(TxOutcome::Sent);
        node.on_time(13_999);
        assert_eq!(node.take_result(), None);
        node.on_time(14_000);
        let proof = node.take_result().unwrap().unwrap();
        assert_eq!(proof.local().get(), 1);
        assert_eq!(proof.remote().get(), 2);
        assert_eq!(node.take_result(), None);
    }

    #[test]
    fn closes_the_instance_from_a_late_open_response() {
        // Vol. 3 Ed. 1.16 §2-7.2.2, §2-7.2.4 and §2-7.2.5.
        let mut node = admission();
        node.tx_result(TxOutcome::Sent);
        node.on_time(1_000);
        reply(&mut node, 0x742, &[1, 0xcb, 2, 0, 0x34, 0x12]);
        assert_eq!(node.pending_frame().unwrap().data()[1], 0x4b);
        node.tx_result(TxOutcome::Retry);
        assert_eq!(
            node.pending_frame().unwrap().data(),
            [0x42, 0x4c, 0x34, 0x12]
        );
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
            Some(Err(AdmissionError::OpenRejected(
                CipError::ResourceUnavailable.with_additional(1)
            )))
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
        // Lower-MAC controller (MAC 2) targeting MAC 10 with Node Ping (Group Select 0xF) does not contest.
        reply(&mut node, 0x782, &[10, 0x4b, 0, 0xf0]);
        // Lower-MAC controller (MAC 2) targeting MAC 10 contests.
        reply(&mut node, 0x782, &[0x0a | 0x40, 0x4b, 2, 0x30]);
        node.on_time(1_000);
        node.tx_result(TxOutcome::Sent);
        node.on_time(2_000);
        assert_eq!(
            node.take_result(),
            Some(Err(AdmissionError::CompetingController))
        );

        // Node Ping alone from a lower-MAC tool must not block Group 2 admission.
        let mut ping_only =
            Group2Admission::new(MacId::new(5).unwrap(), MacId::new(10).unwrap()).unwrap();
        ping_only.tx_result(TxOutcome::Sent);
        reply(&mut ping_only, 0x782, &[10, 0x4b, 0, 0xf0]);
        ping_only.on_time(1_000);
        ping_only.tx_result(TxOutcome::Sent);
        ping_only.on_time(2_000);
        assert!(ping_only.take_result().unwrap().is_ok());
    }
}
