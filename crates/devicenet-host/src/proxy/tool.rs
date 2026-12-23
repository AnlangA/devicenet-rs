//! Virtual Group 3 tool session and local CIP Connection (`0x05/1`) handling for [`super::Group2Proxy`].

use crate::u16_to_u8;
use devicenet_core::objects::{
    ExplicitConnectionView, ExplicitConnectionWrite, parse_explicit_connection_set,
    read_explicit_connection_attr,
};
use devicenet_core::protocol::{
    ConnectionState, WatchdogTimeoutAction, additional_status, can_id, connection, service,
};
use devicenet_core::{
    CanId, CipError, ExplicitFragmentEngine, ExplicitRoute, MacId, MessageBodyFormat,
};

const DEFAULT_EPR: u16 = connection::DEFAULT_EPR_MS;
const ZERO_MAC: MacId = MacId::new(0).expect("MAC ID 0 is valid");
pub(super) const PROXY_SERVER_PORT_ID: u8 = u16_to_u8(can_id::GROUP3_MSG_UCMM_SERVER);

pub(super) fn proxy_server_id(server: MacId) -> CanId {
    can_id::group3_id(PROXY_SERVER_PORT_ID, server).expect("Group 3 server message ID 4 is valid")
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum RequestSource {
    AwaitingFinalAck,
    Fragmented,
    Unfragmented,
}

pub(super) struct Tool<const B: usize> {
    pub(super) expires: u64,
    pub(super) port: ExplicitFragmentEngine<B>,
    pub(super) mac: MacId,
    pub(super) source: u8,
    pub(super) epr: u16,
    pub(super) timeout_action: WatchdogTimeoutAction,
    pub(super) len: u16,
    pub(super) xid: u8,
    pub(super) has_expires: bool,
    pub(super) retiring: bool,
    pub(super) request_source: RequestSource,
}

impl<const B: usize> Tool<B> {
    const EMPTY: Self = Self {
        expires: 0,
        port: ExplicitFragmentEngine::new(),
        mac: ZERO_MAC,
        source: 0,
        epr: DEFAULT_EPR,
        timeout_action: WatchdogTimeoutAction::AutoDelete,
        len: 0,
        xid: 0,
        has_expires: false,
        retiring: false,
        request_source: RequestSource::Fragmented,
    };

    pub(super) fn open(slot: &mut Option<Self>, mac: MacId, source: u8, now: u64) {
        *slot = const { Some(Self::EMPTY) };
        if let Some(tool) = slot.as_mut() {
            tool.mac = mac;
            tool.source = source;
            tool.touch(now);
        }
    }

    pub(super) fn route(&self, server: MacId) -> ExplicitRoute {
        ExplicitRoute::new(proxy_server_id(server), self.mac.get() | self.xid)
    }

    pub(super) fn touch(&mut self, now: u64) {
        if self.epr != 0 {
            self.expires =
                now.saturating_add(u64::from(self.epr) * connection::WATCHDOG_MULTIPLIER);
            self.has_expires = true;
        } else {
            self.has_expires = false;
        }
    }

    pub(super) fn request_slice(&mut self, len: usize) -> Option<&[u8]> {
        let (rx_buf, tx_buf) = self.port.buffers();
        match self.request_source {
            RequestSource::AwaitingFinalAck => None,
            RequestSource::Fragmented => rx_buf.get(..len),
            RequestSource::Unfragmented => tx_buf.get(..len),
        }
    }

    pub(super) fn reply(&mut self, server: MacId, payload: &[u8]) {
        let route = self.route(server);
        if let Some(dst) = self.port.response_buffer().get_mut(..payload.len()) {
            dst.copy_from_slice(payload);
            self.port.finish_response(payload.len(), route);
        } else {
            self.error(server, CipError::ReplyDataTooLarge.as_u8());
        }
    }

    pub(super) fn error(&mut self, server: MacId, code: u8) {
        let route = self.route(server);
        if let Some(dst) = self.port.response_buffer().get_mut(..3) {
            dst.copy_from_slice(&[service::ERROR_RESPONSE, code, additional_status::NONE]);
            self.port.finish_response(3, route);
        }
    }

    // Only complete, acknowledged requests may reach the local Connection
    // object or become eligible for forwarding (Vol. 3 §§2-9.3, 3-15.2).
    pub(super) fn dispatch(&mut self, server: MacId, format: MessageBodyFormat, now: u64) {
        let len = usize::from(self.len);
        let path = self
            .request_slice(len)
            .and_then(|slice| slice.get(1..))
            .and_then(|rest| format.decode_path(rest))
            .map(|(class, instance, _)| (class, instance));
        match path {
            Some((
                devicenet_core::protocol::class_id::CONNECTION,
                connection::INSTANCE_EXPLICIT,
            )) => {
                self.connection(server, format, now);
            }
            None => {
                self.len = 0;
                self.error(server, CipError::NotEnoughData.as_u8());
            }
            Some(_) => {} // The shared Group 2 scheduler owns this request.
        }
    }

    fn connection(&mut self, server: MacId, format: MessageBodyFormat, now: u64) {
        // Vol. 1 Ed. 3.37 §3-4 and Vol. 3 §3-2: each tool sees its own Connection instance 1.
        let len = usize::from(self.len);
        let route = self.route(server);
        let consumed_id =
            can_id::group3_id(self.source, self.mac).expect("validated Group 3 tool source ID");
        let buf_cap = u16::try_from(B).unwrap_or(u16::MAX);
        let view = ExplicitConnectionView {
            state: ConnectionState::Established,
            produced_id: proxy_server_id(server),
            consumed_id,
            initial_comm_char: connection::INIT_COMM_GROUP3,
            produced_size: buf_cap,
            consumed_size: buf_cap,
            expected_packet_rate: self.epr,
            timeout_action: self.timeout_action,
        };
        let mut data = [0u8; 2];
        let outcome = {
            let (rx_buf, tx_buf) = self.port.buffers();
            let raw = match self.request_source {
                RequestSource::AwaitingFinalAck => None,
                RequestSource::Fragmented => rx_buf.get(..len),
                RequestSource::Unfragmented => tx_buf.get(..len),
            };
            raw.ok_or(CipError::NotEnoughData)
                .and_then(|buf| format.decode_request(buf))
                .and_then(|req| match req.service {
                    service::DELETE => {
                        if req.path.attribute.is_some() || !req.data.is_empty() {
                            Err(CipError::TooMuchData)
                        } else {
                            self.retiring = true;
                            Ok((req.service, 0))
                        }
                    }
                    service::GET_ATTRIBUTE_SINGLE => {
                        read_explicit_connection_attr(&view, req, &mut data)
                            .map(|n| (req.service, n))
                    }
                    service::SET_ATTRIBUTE_SINGLE => parse_explicit_connection_set(req, &mut data)
                        .map(|(n, write)| {
                            match write {
                                ExplicitConnectionWrite::ExpectedPacketRate(epr) => self.epr = epr,
                                ExplicitConnectionWrite::WatchdogTimeoutAction(action) => {
                                    self.timeout_action = action;
                                }
                            }
                            (req.service, n)
                        }),
                    _ => Err(CipError::ServiceNotSupported),
                })
        };
        self.len = 0;
        match outcome {
            Ok((svc, n)) => {
                let total = 1 + n;
                if let Some((head, tail)) = self
                    .port
                    .response_buffer()
                    .get_mut(..total)
                    .and_then(|dst| dst.split_first_mut())
                    && let Some(src) = data.get(..n)
                {
                    *head = svc | service::REPLY_BIT;
                    tail.copy_from_slice(src);
                    self.port.finish_response(total, route);
                } else {
                    self.error(server, CipError::ReplyDataTooLarge.as_u8());
                }
            }
            Err(err) => self.error(server, err.as_u8()),
        }
        self.touch(now);
    }
}
