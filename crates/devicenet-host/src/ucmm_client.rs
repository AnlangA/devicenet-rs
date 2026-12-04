//! Dynamic explicit connection on the negotiated message group, DeviceNet Vol. 3 §2-7.2.

use crate::admission::{close_request, open_request, parse_open_instance};
use crate::transaction::{Transaction, decode_format, matches_explicit};
use crate::{
    ClientError, ClientResponse, ExplicitExchange, ExplicitRoute, MessageBodyFormat, UCMM_RESPONSE,
};
use core::fmt;
use devicenet_core::{
    CanFrame, ExplicitGroup, MacId, Node, ReceiveBusy, Request, TxOutcome,
    protocol::{
        additional_status, can_id, class_id,
        fragment::{EXPLICIT_FRAG_BIT, EXPLICIT_XID_BIT},
        general_status, service,
    },
};

/// Lifecycle state of a [`UcmmClient`] dynamic explicit connection.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UcmmState {
    /// Waiting for the UCMM Open reply.
    Opening,
    /// Dynamic explicit connection is open and ready for requests.
    Open,
    /// Waiting for the UCMM Close reply.
    Closing,
    /// No further application transactions are permitted. When the instance
    /// is known, the caller can still request a Close.
    Uncertain,
    /// Connection is closed or link admission was lost.
    Closed,
}

#[derive(Clone, Copy)]
enum MgmtOperation {
    Open,
    Close,
}

#[derive(Clone, Copy)]
struct MgmtSuccess {
    service: u8,
    instance: u16,
    len: u8,
    data: [u8; 4],
}

/// Originator of one connection on an admitted link. Reserve a local Group 3
/// source message ID (0..=4) per session. Serialize UCMM handshakes to a given
/// peer and observe the source-ID reuse delay in Vol. 3 Ed. 1.16 §3-3.
/// Supports both single-frame and fragmented explicit messages up to `EXP_CAP`
/// bytes (including service byte). Consume each operation's result before
/// submitting the next request.
pub struct UcmmClient<const EXP_CAP: usize = 64> {
    local: MacId,
    remote: MacId,
    source_id: u8,
    group: ExplicitGroup,
    state: UcmmState,
    instance: Option<u16>,
    format: MessageBodyFormat,
    response_id: u16,
    next_xid: u8,
    now_ms: u64,
    transaction: Option<Transaction<MgmtOperation>>,
    explicit: ExplicitExchange<EXP_CAP>,
    result: Option<Result<MgmtSuccess, ClientError>>,
}

impl<const EXP_CAP: usize> fmt::Debug for UcmmClient<EXP_CAP> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UcmmClient")
            .field("local", &self.local)
            .field("remote", &self.remote)
            .field("source_id", &self.source_id)
            .field("group", &self.group)
            .field("state", &self.state)
            .field("instance", &self.instance)
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

impl<const EXP_CAP: usize> UcmmClient<EXP_CAP> {
    /// Open a dynamic Group 3 explicit connection to `remote` using local `source_id`.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidAddress`] when `local == remote`, or
    /// [`ClientError::InvalidRequest`] if `source_id` exceeds the Group 3 range.
    pub fn open(local: MacId, remote: MacId, source_id: u8) -> Result<Self, ClientError> {
        Self::open_in_group(local, remote, ExplicitGroup::Three, source_id)
    }

    /// Open a dynamic explicit connection in the selected message group.
    /// Group 2 obtains both identifiers from the responder; pass zero as its source ID.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidAddress`] when `local == remote`, or
    /// [`ClientError::InvalidRequest`] if `source_id` is invalid for `group`.
    pub fn open_in_group(
        local: MacId,
        remote: MacId,
        group: ExplicitGroup,
        source_id: u8,
    ) -> Result<Self, ClientError> {
        const {
            assert!(
                EXP_CAP >= 7 && EXP_CAP <= u16::MAX as usize,
                "UcmmClient explicit capacity EXP_CAP must be in 7..=65535"
            );
        }
        if local == remote {
            return Err(ClientError::InvalidAddress);
        }
        if source_id > group.max_id() || (group == ExplicitGroup::Two && source_id != 0) {
            return Err(ClientError::InvalidRequest);
        }
        Ok(Self {
            local,
            remote,
            source_id,
            group,
            state: UcmmState::Opening,
            instance: None,
            format: MessageBodyFormat::SixteenSixteen,
            response_id: 0,
            next_xid: EXPLICIT_XID_BIT,
            now_ms: 0,
            transaction: Some(Transaction::new(
                MgmtOperation::Open,
                open_request(local, remote, group, source_id),
            )),
            explicit: ExplicitExchange::new(),
            result: None,
        })
    }

    /// Return the current lifecycle state of this UCMM connection.
    #[must_use]
    pub fn state(&self) -> UcmmState {
        self.state
    }

    /// Remote Connection Object instance, including during recovery.
    #[must_use]
    pub fn instance(&self) -> Option<u16> {
        self.instance
    }

    /// Return the negotiated short explicit message body format.
    #[must_use]
    pub fn message_format(&self) -> MessageBodyFormat {
        self.format
    }

    fn build_route(&self, xid: u8) -> Result<ExplicitRoute, ClientError> {
        Ok(ExplicitRoute {
            request_id: self
                .group
                .identifier(self.local, self.remote, self.source_id)
                .ok_or(ClientError::InvalidRequest)?,
            response_id: self.response_id,
            request_header: self.group.request_mac(self.local, self.remote).get() | xid,
            response_header: self.local.get() | xid,
            format: self.format,
        })
    }

    /// Reserve the next explicit transaction ID and return its route for an external [`ExplicitExchange`].
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if another transaction or result is pending,
    /// [`ClientError::NotConnected`] if not open, or [`ClientError::InvalidRequest`]
    /// if the negotiated CAN identifier cannot be constructed.
    pub fn reserve_explicit(&mut self) -> Result<ExplicitRoute, ClientError> {
        self.idle()?;
        if self.state != UcmmState::Open {
            return Err(ClientError::NotConnected);
        }
        let xid = self.next_xid;
        let route = self.build_route(xid)?;
        self.next_xid ^= EXPLICIT_XID_BIT;
        Ok(route)
    }

    /// Return `true` if a completed Open, explicit, or Close result is ready.
    #[must_use]
    pub fn has_result(&self) -> bool {
        self.explicit.has_result() || self.result.is_some()
    }

    /// Return the payload length in bytes of a pending successful result without consuming it.
    #[must_use]
    pub fn peek_result_len(&self) -> Option<usize> {
        if self.explicit.has_result() {
            self.explicit.peek_len()
        } else if let Some(Ok(res)) = &self.result {
            Some(usize::from(res.len))
        } else {
            None
        }
    }

    /// Copy the response payload for Open, connected explicit requests, or Close
    /// into `out`, returning response metadata. If `out` is too small, returns
    /// `Err(ClientError::TooLarge)` without consuming the pending result.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::TooLarge`] without consuming the result if `out`
    /// is too small, or returns any stored transport or CIP error.
    pub fn take_result(&mut self, out: &mut [u8]) -> Result<Option<ClientResponse>, ClientError> {
        if self.explicit.has_result() {
            let service = self.explicit.service() | service::REPLY_BIT;
            let instance = self.instance.unwrap_or(0);
            return self.explicit.take_response(out).map(|opt| {
                opt.map(|len| ClientResponse {
                    service,
                    len,
                    instance,
                })
            });
        }
        match self.result {
            None => Ok(None),
            Some(Ok(res)) if out.len() < usize::from(res.len) => Err(ClientError::TooLarge),
            Some(res) => {
                self.result = None;
                res.map(|ok| {
                    let len = usize::from(ok.len);
                    out[..len].copy_from_slice(&ok.data[..len]);
                    Some(ClientResponse {
                        service: ok.service,
                        len,
                        instance: ok.instance,
                    })
                })
            }
        }
    }

    fn idle(&self) -> Result<(), ClientError> {
        if self.transaction.is_some()
            || self.result.is_some()
            || self.explicit.busy()
            || self.explicit.has_result()
        {
            Err(ClientError::Busy)
        } else {
            Ok(())
        }
    }

    /// Send a connected explicit request over this open UCMM session.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if another transaction or result is pending,
    /// [`ClientError::NotConnected`] if not open, [`ClientError::InvalidRequest`]
    /// if attempting to delete this session's own Connection instance or encode an
    /// invalid path, or [`ClientError::TooLarge`] if the request exceeds `EXP_CAP`.
    pub fn explicit(&mut self, request: Request<'_>) -> Result<(), ClientError> {
        self.idle()?;
        if self.state != UcmmState::Open {
            return Err(ClientError::NotConnected);
        }
        // Use Close so deletion of this session's Connection Object updates the local state.
        if request.path.class == class_id::CONNECTION
            && Some(request.path.instance) == self.instance
            && request.service == service::DELETE
        {
            return Err(ClientError::InvalidRequest);
        }
        let route = self.build_route(self.next_xid)?;
        self.explicit.start(route, request)?;
        self.next_xid ^= EXPLICIT_XID_BIT;
        self.explicit.on_time(self.now_ms);
        Ok(())
    }

    /// Close the remote dynamic Connection Object instance via UCMM Close.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if another transaction or result is pending,
    /// or [`ClientError::NotConnected`] if the session has no closable instance.
    pub fn close(&mut self) -> Result<(), ClientError> {
        self.idle()?;
        if !matches!(self.state, UcmmState::Open | UcmmState::Uncertain) {
            return Err(ClientError::NotConnected);
        }
        let instance = self.instance.ok_or(ClientError::NotConnected)?;
        let frame = close_request(self.local, self.remote, self.next_xid, instance);
        self.next_xid ^= EXPLICIT_XID_BIT;
        self.transaction = Some(Transaction::new(MgmtOperation::Close, frame));
        self.state = UcmmState::Closing;
        Ok(())
    }

    /// Call after the driver withdraws pending transmissions on a lost link.
    pub fn link_lost(&mut self) {
        if self.explicit.busy() {
            self.explicit.abort(ClientError::LinkLost);
        } else {
            self.explicit.reset();
        }
        if self.transaction.take().is_some() {
            self.result = Some(Err(ClientError::LinkLost));
        }
        self.state = UcmmState::Closed;
    }

    fn sync_explicit_state(&mut self) {
        if self.explicit.has_result() && self.explicit.transport_failure().is_some() {
            self.state = UcmmState::Uncertain;
        }
    }

    fn accept_open(&mut self, data: &[u8]) -> Result<MgmtSuccess, ClientError> {
        self.state = UcmmState::Uncertain;
        let &[_, _, format, ids, lo, hi] = data else {
            return Err(ClientError::MalformedResponse);
        };
        let instance = parse_open_instance(lo, hi).ok_or(ClientError::MalformedResponse)?;
        // The instance can be closed even if negotiation of the data port failed.
        self.instance = Some(instance);
        self.format = decode_format(format)?;
        let remote_source = ids & can_id::GROUP3_SOURCE_MASK;
        if remote_source > self.group.max_id() {
            return Err(ClientError::MalformedResponse);
        }
        if self.group == ExplicitGroup::Two {
            let dest = ids >> can_id::UCMM_GROUP_SHIFT;
            if dest > self.group.max_id() || dest == remote_source {
                return Err(ClientError::MalformedResponse);
            }
            self.source_id = dest;
        }
        self.response_id = self
            .group
            .identifier(self.remote, self.remote, remote_source)
            .ok_or(ClientError::MalformedResponse)?;
        self.state = UcmmState::Open;
        Ok(MgmtSuccess {
            service: service::UCMM_OPEN_REPLY,
            instance,
            len: 4,
            data: [format, ids, lo, hi],
        })
    }

    fn finish_mgmt(&mut self, frame: CanFrame) {
        let Some(tx) = self.transaction.take() else {
            return;
        };
        let data = frame.data();
        let outcome = if data[0] & EXPLICIT_FRAG_BIT != 0 {
            self.state = UcmmState::Uncertain;
            Err(ClientError::FragmentedResponse)
        } else if let &[_, s, general, additional] = data
            && s == service::ERROR_RESPONSE
        {
            match tx.operation {
                MgmtOperation::Open => self.state = UcmmState::Closed,
                MgmtOperation::Close
                    if general == general_status::OBJECT_DOES_NOT_EXIST
                        && additional == additional_status::NONE =>
                {
                    self.instance = None;
                    self.state = UcmmState::Closed;
                    self.explicit.reset();
                }
                MgmtOperation::Close => self.state = UcmmState::Uncertain,
            }
            Err(ClientError::Remote {
                general,
                additional,
            })
        } else {
            match tx.operation {
                MgmtOperation::Open => self.accept_open(data),
                MgmtOperation::Close if data.len() == 2 => {
                    let instance = self.instance.take().unwrap_or(0);
                    self.state = UcmmState::Closed;
                    self.explicit.reset();
                    Ok(MgmtSuccess {
                        service: service::UCMM_CLOSE_REPLY,
                        instance,
                        len: 0,
                        data: [0; 4],
                    })
                }
                MgmtOperation::Close => {
                    self.state = UcmmState::Uncertain;
                    Err(ClientError::MalformedResponse)
                }
            }
        };
        self.result = Some(outcome);
    }
}

impl<const EXP_CAP: usize> Node for UcmmClient<EXP_CAP> {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if let Some(tx) = &mut self.transaction {
            let management_id = UCMM_RESPONSE | u16::from(self.remote.get());
            let service = match tx.operation {
                MgmtOperation::Open => service::UCMM_OPEN_REPLY,
                MgmtOperation::Close => service::UCMM_CLOSE_REPLY,
            };
            // Group 3 uses each producer's MAC in the CAN ID and the consumer's
            // in the header; only the transaction ID is echoed (Vol. 3 §2-7.1.1).
            let header = self.local.get() | (tx.frame.data()[0] & EXPLICIT_XID_BIT);
            if matches_explicit(frame, management_id, header, service)
                && let Some(reply) = tx.receive(*frame)
            {
                self.finish_mgmt(reply);
            }
        }
        self.explicit.on_frame(frame)?;
        self.sync_explicit_state();
        Ok(())
    }

    fn on_time(&mut self, now_ms: u64) {
        self.now_ms = self.now_ms.max(now_ms);
        if let Some(tx) = &mut self.transaction
            && tx.timed_out(self.now_ms, false)
        {
            self.transaction = None;
            self.state = UcmmState::Uncertain;
            self.result = Some(Err(ClientError::Timeout));
        }
        self.explicit.on_time(self.now_ms);
        self.sync_explicit_state();
    }

    fn next_deadline(&self) -> Option<u64> {
        self.transaction
            .as_ref()
            .and_then(Transaction::deadline)
            .into_iter()
            .chain(self.explicit.next_deadline())
            .min()
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        self.explicit
            .pending_tx()
            .or_else(|| self.transaction.as_ref()?.pending_tx())
    }

    fn tx_result(&mut self, outcome: TxOutcome) {
        if self.explicit.pending_tx().is_some() {
            self.explicit.tx_result(outcome);
            self.sync_explicit_state();
        } else if let Some(tx) = &mut self.transaction
            && let Some(reply) = tx.tx_result(self.now_ms, outcome)
        {
            self.finish_mgmt(reply);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devicenet_core::ObjectPath;

    fn send(node: &mut impl Node) -> CanFrame {
        let f = *node.pending_tx().unwrap();
        node.tx_result(TxOutcome::Sent);
        f
    }

    #[test]
    fn ucmm_client_supports_fragmented_explicit_requests_and_responses() {
        // Vol. 3 Ed. 1.16 §§2-7.2, 2-9.3.
        let local = MacId::new(1).unwrap();
        let remote = MacId::new(5).unwrap();
        let mut client = UcmmClient::<32>::open(local, remote, 2).unwrap();
        let open = send(&mut client);
        assert_eq!(open.id(), 0x781);
        client
            .on_frame(&CanFrame::new(0x745, &[1, 0xcb, 0, 4, 6, 0]).unwrap())
            .unwrap();
        let mut buf = [0u8; 32];
        assert_eq!(
            client.take_result(&mut buf),
            Ok(Some(ClientResponse {
                service: 0xcb,
                len: 4,
                instance: 6
            }))
        );
        assert_eq!(client.state(), UcmmState::Open);

        // Send a 10-byte explicit write request (fragments into 2 frames).
        let payload = [10, 11, 12, 13, 14, 15, 16];
        client
            .explicit(Request {
                service: 0x10,
                path: ObjectPath {
                    class: 4,
                    instance: 7,
                    attribute: Some(3),
                },
                data: &payload,
            })
            .unwrap();
        let f0 = send(&mut client);
        assert_eq!(f0.id(), 0x681); // Group 3 source ID 2 -> 0x600 | (2<<6) | 1
        assert_eq!(f0.data(), &[0x85 | 0x40, 0x00, 0x10, 4, 7, 3, 10, 11]);
        // Server ACKs fragment 0 on 0x600 | (4<<6) | 5 = 0x705.
        client
            .on_frame(&CanFrame::new(0x705, &[0x81 | 0x40, 0xc0, 0]).unwrap())
            .unwrap();
        let f1 = send(&mut client);
        assert_eq!(f1.data(), &[0x85 | 0x40, 0x81, 12, 13, 14, 15, 16]);
        client
            .on_frame(&CanFrame::new(0x705, &[0x81 | 0x40, 0xc1, 0]).unwrap())
            .unwrap();

        // Server sends fragmented response (9 bytes total -> 2 fragments).
        client
            .on_frame(&CanFrame::new(0x705, &[0x81 | 0x40, 0x00, 0x90, 1, 2, 3, 4, 5]).unwrap())
            .unwrap();
        assert_eq!(send(&mut client).data(), &[0x85 | 0x40, 0xc0, 0]);
        client
            .on_frame(&CanFrame::new(0x705, &[0x81 | 0x40, 0x81, 6, 7, 8]).unwrap())
            .unwrap();
        assert_eq!(send(&mut client).data(), &[0x85 | 0x40, 0xc1, 0]);

        // Too small buffer retains result.
        assert_eq!(client.peek_result_len(), Some(8));
        assert_eq!(
            client.take_result(&mut buf[..4]),
            Err(ClientError::TooLarge)
        );
        assert!(client.has_result());

        assert_eq!(
            client.take_result(&mut buf),
            Ok(Some(ClientResponse {
                service: 0x90,
                len: 8,
                instance: 6
            }))
        );
        assert_eq!(&buf[..8], &[1, 2, 3, 4, 5, 6, 7, 8]);

        client.close().unwrap();
        let close = send(&mut client);
        assert_eq!(close.data(), &[5, 0x4c, 6, 0]);
        client
            .on_frame(&CanFrame::new(0x745, &[1, 0xcc]).unwrap())
            .unwrap();
        assert_eq!(
            client.take_result(&mut buf),
            Ok(Some(ClientResponse {
                service: 0xcc,
                len: 0,
                instance: 6
            }))
        );
        assert_eq!(client.state(), UcmmState::Closed);
    }
}
