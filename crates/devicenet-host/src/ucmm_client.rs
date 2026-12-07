//! Dynamic explicit connection on the negotiated message group (`DeviceNet` Vol. 3 §2-7.2).

use crate::session::{UcmmMgmtReply, UcmmSession, matches_tagged_token, tag_token};
use crate::{ClientError, ExplicitExchange, MessageBodyFormat, UcmmGroupSpec, UcmmState};
use core::fmt;
use devicenet_core::protocol::{class_id, fragment::EXPLICIT_UNFRAG_MAX, service};
use devicenet_core::{
    CanFrame, MacId, Node, PendingTx, ReceiveBusy, Request, TxCompletion, TxOutcome, TxToken,
};

const TAG_SESSION: u8 = 0;
const TAG_EXPLICIT: u8 = 1;

/// Completed operation outcome returned by [`UcmmClient::take_result`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UcmmOutcome {
    /// UCMM Open succeeded and established a dynamic Connection Object instance.
    Opened {
        /// Negotiated short explicit message body format.
        format: MessageBodyFormat,
        /// Remote dynamic Connection Object instance ID (`>= 1`).
        instance: u16,
        /// Four raw UCMM Open reply payload bytes (`format`, `ids`, `instance_lo`, `instance_hi`).
        raw: [u8; 4],
    },
    /// UCMM Close succeeded and released the remote dynamic Connection Object instance.
    Closed {
        /// Remote Connection Object instance ID that was closed.
        instance: u16,
    },
    /// Connected explicit transaction completed; `len` reply payload bytes were copied to `out`.
    Explicit {
        /// CIP reply service code (request service with bit `0x80` set).
        service: u8,
        /// Number of payload bytes written into the caller's output buffer.
        len: usize,
        /// Remote Connection Object instance associated with this connection.
        instance: u16,
    },
}

const fn assert_exp_cap<const EXP_CAP: usize>() {
    const {
        assert!(
            EXP_CAP >= EXPLICIT_UNFRAG_MAX && EXP_CAP <= u16::MAX as usize,
            "UcmmClient explicit capacity EXP_CAP must be in 7..=65535"
        );
    }
}

/// Dynamic UCMM explicit-connection client on an admitted `DeviceNet` link (Vol. 3 §2-7.2).
///
/// Reserve a local Group 3 source message ID (`0..=4`) per session, serialize UCMM
/// handshakes to a given peer, and observe the source-ID reuse delay in Vol. 3 Ed. 1.16
/// §3-3. Supports single-frame and fragmented explicit messages up to `EXP_CAP` bytes
/// (including service byte); consume each operation's result before submitting the next.
pub struct UcmmClient<const EXP_CAP: usize = 64> {
    session: UcmmSession,
    explicit: ExplicitExchange<EXP_CAP>,
}

impl<const EXP_CAP: usize> fmt::Debug for UcmmClient<EXP_CAP> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UcmmClient")
            .field("local", &self.session.local())
            .field("remote", &self.session.remote())
            .field("source_id", &self.session.source_id())
            .field("group", &self.session.group())
            .field("state", &self.session.state())
            .field("instance", &self.session.instance())
            .field("format", &self.session.format())
            .finish_non_exhaustive()
    }
}

impl<const EXP_CAP: usize> UcmmClient<EXP_CAP> {
    /// Opens a dynamic Group 3 explicit connection to `remote` using local `source_id` (`0..=4`).
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidAddress`] when `local == remote`, or
    /// [`ClientError::InvalidRequest`] if `source_id` exceeds the Group 3 range.
    pub fn open_group3(local: MacId, remote: MacId, source_id: u8) -> Result<Self, ClientError> {
        Self::open(local, remote, UcmmGroupSpec::Group3 { source_id })
    }

    /// Opens a dynamic explicit connection in the message group selected by `group`.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidAddress`] when `local == remote`, or
    /// [`ClientError::InvalidRequest`] if the group's `source_id` is out of range.
    pub fn open(local: MacId, remote: MacId, group: UcmmGroupSpec) -> Result<Self, ClientError> {
        assert_exp_cap::<EXP_CAP>();
        let session = UcmmSession::open(local, remote, group)?;
        Ok(Self {
            session,
            explicit: ExplicitExchange::new(),
        })
    }

    /// Returns the current lifecycle state of this UCMM connection.
    #[must_use]
    pub const fn state(&self) -> UcmmState {
        self.session.state()
    }

    /// Remote Connection Object instance, including during recovery.
    #[must_use]
    pub const fn instance(&self) -> Option<u16> {
        self.session.instance()
    }

    /// Returns the negotiated short explicit message body format.
    #[must_use]
    pub const fn message_format(&self) -> MessageBodyFormat {
        self.session.format()
    }

    /// Returns `true` if a completed Open, explicit, or Close result is ready.
    #[must_use]
    pub const fn has_result(&self) -> bool {
        self.explicit.has_result() || self.session.has_result()
    }

    /// Returns the payload length in bytes of a pending successful explicit response without consuming it.
    #[must_use]
    pub const fn peek_result_len(&self) -> Option<usize> {
        if self.explicit.has_result() {
            self.explicit.peek_len()
        } else {
            None
        }
    }

    /// Copies any completed explicit response payload into `out` and returns the typed [`UcmmOutcome`].
    ///
    /// If `out` is too small for an explicit response, returns `Err(ClientError::BufferTooSmall { required })`
    /// without consuming the pending result.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::BufferTooSmall`] without consuming the result if `out`
    /// is too small, or returns any stored transport or CIP error.
    pub fn take_result(&mut self, out: &mut [u8]) -> Result<Option<UcmmOutcome>, ClientError> {
        if self.explicit.has_result() {
            let service = self.explicit.service() | service::REPLY_BIT;
            let instance = self.session.instance().unwrap_or(0);
            return self.explicit.take_response(out).map(|opt| {
                opt.map(|len| UcmmOutcome::Explicit {
                    service,
                    len,
                    instance,
                })
            });
        }
        match self.session.take_result() {
            None => Ok(None),
            Some(Ok(UcmmMgmtReply::Opened {
                format,
                instance,
                raw,
            })) => Ok(Some(UcmmOutcome::Opened {
                format,
                instance,
                raw,
            })),
            Some(Ok(UcmmMgmtReply::Closed { instance })) => {
                self.explicit.reset();
                Ok(Some(UcmmOutcome::Closed { instance }))
            }
            Some(Ok(UcmmMgmtReply::Explicit)) => Err(ClientError::MalformedResponse),
            Some(Err(err)) => {
                if self.session.state() == UcmmState::Closed {
                    self.explicit.reset();
                }
                Err(err)
            }
        }
    }

    fn idle(&self) -> Result<(), ClientError> {
        if self.session.is_busy() || self.explicit.is_busy() || self.explicit.has_result() {
            Err(ClientError::Busy)
        } else {
            Ok(())
        }
    }

    /// Sends a connected explicit request over this open UCMM session.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if another transaction or result is pending,
    /// [`ClientError::NotConnected`] if not open, [`ClientError::InvalidRequest`]
    /// if attempting to delete this session's own Connection instance or encode an
    /// invalid path, or [`ClientError::TooLarge`] if the request exceeds `EXP_CAP`.
    pub fn explicit(&mut self, request: Request<'_>) -> Result<(), ClientError> {
        self.idle()?;
        if self.session.state() != UcmmState::Open {
            return Err(ClientError::NotConnected);
        }
        // Use Close so deletion of this session's Connection Object updates the local state.
        if request.path.class == class_id::CONNECTION
            && Some(request.path.instance) == self.session.instance()
            && request.service == service::DELETE
        {
            return Err(ClientError::InvalidRequest);
        }
        let route = self.session.reserve_route()?;
        self.explicit.start(route, request)?;
        self.explicit.on_time(self.session.now_ms());
        Ok(())
    }

    /// Closes the remote dynamic Connection Object instance via UCMM Close.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Busy`] if another transaction or result is pending,
    /// or [`ClientError::NotConnected`] if the session has no closable instance.
    pub fn close(&mut self) -> Result<(), ClientError> {
        self.idle()?;
        self.session.close()
    }

    /// Call after the driver withdraws pending transmissions on a lost link.
    pub fn link_lost(&mut self) {
        if self.explicit.is_busy() {
            self.explicit.abort(ClientError::LinkLost);
        } else {
            self.explicit.reset();
        }
        self.session.link_lost();
    }

    fn sync_explicit_state(&mut self) {
        if self.explicit.has_result() && self.explicit.transport_failure().is_some() {
            self.session.set_uncertain();
        }
    }
}

impl<const EXP_CAP: usize> Node for UcmmClient<EXP_CAP> {
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        self.session.on_frame(frame)?;
        self.explicit.on_frame(frame)?;
        self.sync_explicit_state();
        Ok(())
    }

    fn on_time(&mut self, now_ms: u64) {
        self.session.on_time(now_ms);
        self.explicit.on_time(self.session.now_ms());
        self.sync_explicit_state();
    }

    fn next_deadline(&self) -> Option<u64> {
        self.session
            .next_deadline()
            .into_iter()
            .chain(self.explicit.next_deadline())
            .min()
    }

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        if let Some(tx) = self.explicit.pending_tx() {
            return Some(PendingTx {
                token: tag_token(TAG_EXPLICIT, tx.token),
                frame: tx.frame,
            });
        }
        self.session.pending_tx().map(|tx| PendingTx {
            token: tag_token(TAG_SESSION, tx.token),
            frame: tx.frame,
        })
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        if let Some(pending) = self.explicit.pending_tx() {
            if !matches_tagged_token(token, TAG_EXPLICIT, pending.token) {
                return TxCompletion::Stale;
            }
            let completion = self.explicit.complete_tx(pending.token, outcome);
            self.sync_explicit_state();
            return completion;
        }
        let Some(pending) = self.session.pending_tx() else {
            return TxCompletion::Stale;
        };
        if !matches_tagged_token(token, TAG_SESSION, pending.token) {
            return TxCompletion::Stale;
        }
        self.session.complete_tx(pending.token, outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::size_of;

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
    fn ucmm_client_footprint_fits_ffi_storage() {
        let sz = size_of::<UcmmClient<64>>();
        assert!(sz <= 448, "UcmmClient<64>={sz}");
    }

    #[test]
    fn ucmm_client_supports_fragmented_explicit_requests_and_responses() {
        // Vol. 3 Ed. 1.16 §§2-7.2, 2-9.3.
        let local = MacId::new(1).unwrap();
        let remote = MacId::new(5).unwrap();
        let mut client = UcmmClient::<32>::open_group3(local, remote, 2).unwrap();
        let open = send(&mut client);
        assert_eq!(open.id().raw(), 0x781);
        client
            .on_frame(&CanFrame::from_raw(0x745, &[1, 0xcb, 0, 4, 6, 0]).unwrap())
            .unwrap();
        let mut buf = [0u8; 32];
        assert_eq!(
            client.take_result(&mut buf),
            Ok(Some(UcmmOutcome::Opened {
                format: MessageBodyFormat::EightEight,
                instance: 6,
                raw: [0, 4, 6, 0],
            }))
        );
        assert_eq!(client.state(), UcmmState::Open);

        let payload = [10, 11, 12, 13, 14, 15, 16];
        client
            .explicit(Request::set_attribute(4, 7, 3, &payload))
            .unwrap();
        let f0 = send(&mut client);
        assert_eq!(f0.id().raw(), 0x681);
        assert_eq!(f0.data(), &[0x85 | 0x40, 0x00, 0x10, 4, 7, 3, 10, 11]);
        client
            .on_frame(&CanFrame::from_raw(0x705, &[0x81 | 0x40, 0xc0, 0]).unwrap())
            .unwrap();
        let f1 = send(&mut client);
        assert_eq!(f1.data(), &[0x85 | 0x40, 0x81, 12, 13, 14, 15, 16]);
        client
            .on_frame(&CanFrame::from_raw(0x705, &[0x81 | 0x40, 0xc1, 0]).unwrap())
            .unwrap();

        client
            .on_frame(
                &CanFrame::from_raw(0x705, &[0x81 | 0x40, 0x00, 0x90, 1, 2, 3, 4, 5]).unwrap(),
            )
            .unwrap();
        assert_eq!(send(&mut client).data(), &[0x85 | 0x40, 0xc0, 0]);
        client
            .on_frame(&CanFrame::from_raw(0x705, &[0x81 | 0x40, 0x81, 6, 7, 8]).unwrap())
            .unwrap();
        assert_eq!(send(&mut client).data(), &[0x85 | 0x40, 0xc1, 0]);

        assert_eq!(client.peek_result_len(), Some(8));
        assert_eq!(
            client.take_result(&mut buf[..4]),
            Err(ClientError::BufferTooSmall { required: 8 })
        );
        assert!(client.has_result());

        assert_eq!(
            client.take_result(&mut buf),
            Ok(Some(UcmmOutcome::Explicit {
                service: 0x90,
                len: 8,
                instance: 6,
            }))
        );
        assert_eq!(&buf[..8], &[1, 2, 3, 4, 5, 6, 7, 8]);

        client.close().unwrap();
        let close = send(&mut client);
        assert_eq!(close.data(), &[5, 0x4c, 6, 0]);
        client
            .on_frame(&CanFrame::from_raw(0x745, &[1, 0xcc]).unwrap())
            .unwrap();
        assert_eq!(
            client.take_result(&mut buf),
            Ok(Some(UcmmOutcome::Closed { instance: 6 }))
        );
        assert_eq!(client.state(), UcmmState::Closed);
    }
}
