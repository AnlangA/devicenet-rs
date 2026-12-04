//! Local UCMM explicit-message server addressed to the controller itself (Vol. 3 Ed. 1.16 §§2-7.2, 3-15.4.2, 3-16.1).
//!
//! Exposes the controller's Identity (`0x01`), Message Router (`0x02`), DeviceNet (`0x03`),
//! and Connection (`0x05`) objects via [`LocalServer`].

use core::fmt;
pub use devicenet_core::Identity as LocalIdentity;
use devicenet_core::objects::{GET, SET, read_only, write_value};
use devicenet_core::protocol::{
    additional_status, attr, can_id, class_id,
    fragment::{EXPLICIT_FRAG_BIT, EXPLICIT_NO_XID_MASK, EXPLICIT_XID_BIT},
    identity_status, service,
};
use devicenet_core::{
    CanFrame, CipError, ExplicitFragmentEngine, MacId, MessageBodyFormat, Node, ObjectPath,
    ReceiveBusy, Request, TxOutcome, UCMM_INSTANCE, UcmmResponder,
};

const LOCAL_EXPLICIT_CAP: usize = 64;
const LOCAL_EXPLICIT_CAP_U16: u16 = {
    assert!(
        LOCAL_EXPLICIT_CAP <= u16::MAX as usize,
        "local explicit buffer capacity fits u16"
    );
    LOCAL_EXPLICIT_CAP as u16
};
const DEFAULT_SCANNER_NAME: &str = "DeviceNet scanner";
const _: () = assert!(
    DEFAULT_SCANNER_NAME.len() <= identity_status::MAX_PRODUCT_NAME_LEN,
    "default scanner product name fits MAX_PRODUCT_NAME_LEN"
);
const DEFAULT_CLASS_REVISION: u16 = 1;
const DEVICENET_CLASS_REVISION: u16 = 2;
const LOCAL_NUMBER_AVAILABLE: u16 = 1;
const LOCAL_OBJECT_CLASSES: [u16; 4] = [
    class_id::IDENTITY,
    class_id::MESSAGE_ROUTER,
    class_id::DEVICENET,
    class_id::CONNECTION,
];

const fn build_object_list() -> [u8; 2 + LOCAL_OBJECT_CLASSES.len() * 2] {
    let mut bytes = [0u8; 2 + LOCAL_OBJECT_CLASSES.len() * 2];
    let count = (LOCAL_OBJECT_CLASSES.len() as u16).to_le_bytes();
    bytes[0] = count[0];
    bytes[1] = count[1];
    let mut i = 0;
    while i < LOCAL_OBJECT_CLASSES.len() {
        let id = LOCAL_OBJECT_CLASSES[i].to_le_bytes();
        bytes[2 + i * 2] = id[0];
        bytes[2 + i * 2 + 1] = id[1];
        i += 1;
    }
    bytes
}

const LOCAL_OBJECT_LIST: [u8; 2 + LOCAL_OBJECT_CLASSES.len() * 2] = build_object_list();

/// Local UCMM explicit server handling requests addressed to the controller itself.
pub struct LocalServer {
    mac: MacId,
    identity: Option<LocalIdentity>,
    status: u16,
    reset_after_reply: bool,
    reset_requested: bool,
    name: [u8; identity_status::MAX_PRODUCT_NAME_LEN],
    name_len: usize,
    connection: UcmmResponder,
    fragments: ExplicitFragmentEngine<LOCAL_EXPLICIT_CAP>,
    management: Option<CanFrame>,
    retired: Option<CanFrame>,
    now: u64,
}

impl fmt::Debug for LocalServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalServer")
            .field("mac", &self.mac)
            .field("configured", &self.identity.is_some())
            .field("status", &self.status)
            .field("reset_after_reply", &self.reset_after_reply)
            .field("reset_requested", &self.reset_requested)
            .field("now", &self.now)
            .finish_non_exhaustive()
    }
}

impl LocalServer {
    /// Create an unconfigured local explicit server bound to `mac`.
    #[must_use]
    pub const fn new(mac: MacId) -> Self {
        Self {
            mac,
            identity: None,
            status: 0,
            reset_after_reply: false,
            reset_requested: false,
            name: [0; identity_status::MAX_PRODUCT_NAME_LEN],
            name_len: 0,
            connection: UcmmResponder::for_scanner(),
            fragments: ExplicitFragmentEngine::new(),
            management: None,
            retired: None,
            now: 0,
        }
    }
    /// Set the controller's CIP Identity Object attributes and product name.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `name.len()` exceeds 32 bytes.
    pub fn configure(&mut self, identity: LocalIdentity, name: &str) -> Result<(), CipError> {
        if name.len() > self.name.len() {
            return Err(CipError::InvalidAttributeValue);
        }
        self.name[..name.len()].copy_from_slice(name.as_bytes());
        self.name_len = name.len();
        self.identity = Some(identity);
        Ok(())
    }
    /// Return `true` once [`Self::configure`] or [`Self::set_network_identity`] has populated Identity.
    #[must_use]
    pub fn configured(&self) -> bool {
        self.identity.is_some()
    }
    /// Return the configured [`LocalIdentity`], if set.
    #[must_use]
    pub fn identity(&self) -> Option<LocalIdentity> {
        self.identity
    }
    /// Status of this controller from its network and application state.
    pub fn set_status(&mut self, status: u16) {
        self.status = status;
    }
    /// Take the latched Identity Reset trigger after the reply has left the CAN controller.
    ///
    /// Per CIP Vol. 1 Ed. 3.37 §5A-2.4.1, reset fires only after the success response is
    /// confirmed transmitted.
    pub fn take_reset(&mut self) -> bool {
        core::mem::take(&mut self.reset_requested)
    }
    /// Keep Identity and Duplicate MAC ID Check parameters synchronized.
    pub fn set_network_identity(&mut self, vendor: u16, serial: u32) {
        if let Some(ref mut id) = self.identity {
            id.vendor_id = vendor;
            id.serial_number = serial;
        } else {
            let id = LocalIdentity {
                vendor_id: vendor,
                serial_number: serial,
                device_type: 0,
                product_code: 0,
                major_revision: 1,
                minor_revision: 0,
            };
            let _ = self.configure(id, DEFAULT_SCANNER_NAME);
        }
    }
    /// The adapter must withdraw any old driver-owned frame before resetting.
    pub fn reset(&mut self) {
        self.connection = UcmmResponder::for_scanner();
        self.fragments.reset();
        self.management = None;
        self.retired = None;
        self.reset_requested = false;
        self.reset_after_reply = false;
    }
    /// Reset the local explicit server and bind it to a new MAC address.
    pub fn set_address(&mut self, mac: MacId) {
        self.reset();
        self.mac = mac;
    }

    /// Process a CAN frame if it targets this controller's UCMM or connected explicit port.
    ///
    /// `Ok(false)` leaves frames for the scanner's originator and proxy routes.
    ///
    /// # Errors
    ///
    /// Returns [`ReceiveBusy`] if a previous reply occupies the transmit mailbox,
    /// leaving the frame unconsumed for driver retry.
    pub fn try_receive(&mut self, frame: &CanFrame) -> Result<bool, ReceiveBusy> {
        let &[header, service, ref data @ ..] = frame.data() else {
            return Ok(false);
        };
        if (can_id::UCMM_REQUEST_BASE..=can_id::UCMM_REQUEST_END).contains(&frame.id()) {
            if header & EXPLICIT_NO_XID_MASK != self.mac.get() || service & service::REPLY_BIT != 0
            {
                return Ok(false);
            }
            if self.pending_tx().is_some() {
                return Err(ReceiveBusy);
            }
            let peer = u8::try_from(frame.id() & u16::from(can_id::MAC_MASK)).unwrap_or(0);
            let was_open = self.connection.is_open();
            let mut bytes = [0; 8];
            bytes[0] = (header & EXPLICIT_XID_BIT) | peer;
            let result = self
                .connection
                .management(peer, service, data, self.now, &mut bytes[2..]);
            let len = match result {
                Ok(n) => {
                    bytes[1] = service | service::REPLY_BIT;
                    n + 2
                }
                Err(err) => {
                    let (general, additional) = err.codes();
                    bytes[1..4].copy_from_slice(&[service::ERROR_RESPONSE, general, additional]);
                    4
                }
            };
            if self.connection.is_open() != was_open {
                self.fragments.reset();
            }
            self.management = CanFrame::new(
                can_id::UCMM_RESPONSE_BASE | u16::from(self.mac.get()),
                &bytes[..len],
            )
            .ok();
            return Ok(true);
        }
        if header & EXPLICIT_FRAG_BIT == 0 && service & service::REPLY_BIT != 0 {
            return Ok(false);
        }
        let Some((reply_id, reply_header)) =
            self.connection.connected_route(self.mac, frame, header)
        else {
            return Ok(false);
        };
        if self.management.is_some() || self.retired.is_some() {
            return Err(ReceiveBusy);
        }
        let ready = if header & EXPLICIT_FRAG_BIT != 0 {
            let complete = self
                .fragments
                .receive_fragment(frame.data(), reply_id, reply_header)?
                .is_some();
            if self.fragments.take_received_activity() {
                self.connection.touch(self.now);
            }
            complete
        } else {
            self.fragments.accept_unfragmented()?;
            self.connection.touch(self.now);
            true
        };
        if ready {
            let (assembled, output) = self.fragments.buffers();
            let body = if header & EXPLICIT_FRAG_BIT != 0 {
                assembled
            } else {
                &frame.data()[1..]
            };
            match body.split_first() {
                Some((&service, args)) if service & service::REPLY_BIT == 0 => {
                    let name = core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("");
                    let result = self
                        .connection
                        .body_format()
                        .ok_or(CipError::ObjectStateConflict)
                        .and_then(|format| parse(format, service, args))
                        .and_then(|req| {
                            if req.path.class == class_id::IDENTITY
                                && req.service == service::RESET
                                && req.path.instance == 1
                            {
                                match req.data {
                                    [] | [0] => {
                                        self.reset_after_reply = true;
                                        return Ok(0);
                                    }
                                    [_] => return Err(CipError::InvalidParameter),
                                    _ => return Err(CipError::TooMuchData),
                                }
                            }
                            dispatch(
                                self.mac,
                                self.now,
                                self.identity.map(|id| (id, self.status)),
                                name,
                                &mut self.connection,
                                req,
                                &mut output[1..],
                            )
                        });
                    let len = match result {
                        Ok(n) => {
                            output[0] = service | service::REPLY_BIT;
                            n + 1
                        }
                        Err(e) => {
                            output[..3].copy_from_slice(&[
                                service::ERROR_RESPONSE,
                                e.code(),
                                additional_status::NONE,
                            ]);
                            3
                        }
                    };
                    let _ = self.fragments.finish_response(len, reply_id, reply_header);
                }
                None if header & EXPLICIT_FRAG_BIT != 0 => {
                    output[..3].copy_from_slice(&[
                        service::ERROR_RESPONSE,
                        CipError::NotEnoughData.code(),
                        additional_status::NONE,
                    ]);
                    let _ = self.fragments.finish_response(3, reply_id, reply_header);
                }
                _ => {}
            }
        }
        Ok(true)
    }
}

fn parse(format: MessageBodyFormat, service: u8, args: &[u8]) -> Result<Request<'_>, CipError> {
    let (class, instance, args) = format.decode_path(args).ok_or(CipError::NotEnoughData)?;
    let (attribute, data) = if matches!(service, GET | SET) {
        let (&a, d) = args.split_first().ok_or(CipError::NotEnoughData)?;
        (Some(u16::from(a)), d)
    } else {
        (None, args)
    };
    Ok(Request {
        service,
        path: ObjectPath {
            class,
            instance,
            attribute,
        },
        data,
    })
}

fn dispatch(
    mac: MacId,
    now: u64,
    identity: Option<(LocalIdentity, u16)>,
    name: &str,
    link: &mut UcmmResponder,
    req: Request<'_>,
    out: &mut [u8],
) -> Result<usize, CipError> {
    let ObjectPath {
        class,
        instance,
        attribute,
    } = req.path;
    match class {
        class_id::IDENTITY => {
            let (identity, status) = identity.ok_or(CipError::ResourceUnavailable)?;
            identity.dispatch(req, out, status, name)
        }
        // Vol. 1 §3-4.2 and §4: revision, highest instantiated number,
        // and count. This responder represents one UCMM connection slot.
        class_id::CONNECTION if instance == 0 => {
            read_only(req)?;
            let value = match attribute {
                Some(attr::CLASS_REVISION) => DEFAULT_CLASS_REVISION,
                Some(attr::CLASS_MAX_INSTANCE) => {
                    if link.is_open() {
                        UCMM_INSTANCE
                    } else {
                        0
                    }
                }
                Some(attr::CLASS_NUM_INSTANCES) => u16::from(link.is_open()),
                _ => return Err(CipError::AttributeNotSupported),
            };
            write_value(out, &value.to_le_bytes())
        }
        class_id::CONNECTION if instance == UCMM_INSTANCE => {
            // Actual fixed-buffer message body capacity includes the service byte.
            if matches!(
                attribute,
                Some(attr::connection::PRODUCED_CONN_SIZE | attr::connection::CONSUMED_CONN_SIZE)
            ) && req.service == GET
            {
                read_only(req)?;
                write_value(out, &LOCAL_EXPLICIT_CAP_U16.to_le_bytes())
            } else {
                link.object(mac, req, out, now)
            }
        }
        class_id::MESSAGE_ROUTER | class_id::DEVICENET if instance <= 1 => {
            read_only(req)?;
            match (class, instance, attribute) {
                (
                    class_id::MESSAGE_ROUTER,
                    0,
                    Some(attr::CLASS_REVISION..=attr::CLASS_NUM_INSTANCES),
                )
                | (
                    class_id::DEVICENET,
                    0,
                    Some(attr::CLASS_MAX_INSTANCE | attr::CLASS_NUM_INSTANCES),
                ) => write_value(out, &DEFAULT_CLASS_REVISION.to_le_bytes()),
                // Object list: a UINT count followed by UINT class IDs (§5A-3.2).
                (class_id::MESSAGE_ROUTER, 1, Some(attr::message_router::OBJECT_LIST)) => {
                    write_value(out, &LOCAL_OBJECT_LIST)
                }
                (class_id::MESSAGE_ROUTER, 1, Some(attr::message_router::NUMBER_AVAILABLE)) => {
                    write_value(out, &LOCAL_NUMBER_AVAILABLE.to_le_bytes())
                }
                (class_id::MESSAGE_ROUTER, 1, Some(attr::message_router::NUMBER_ACTIVE)) => {
                    write_value(out, &u16::from(link.is_open()).to_le_bytes())
                }
                (class_id::MESSAGE_ROUTER, 1, Some(attr::message_router::ACTIVE_CONNECTIONS))
                    if link.is_open() =>
                {
                    write_value(out, &UCMM_INSTANCE.to_le_bytes())
                }
                (class_id::MESSAGE_ROUTER, 1, Some(attr::message_router::ACTIVE_CONNECTIONS)) => {
                    Ok(0)
                }
                (class_id::DEVICENET, 0, Some(attr::CLASS_REVISION)) => {
                    write_value(out, &DEVICENET_CLASS_REVISION.to_le_bytes())
                }
                (class_id::DEVICENET, 1, Some(attr::devicenet::MAC_ID)) => {
                    write_value(out, &[mac.get()])
                }
                (class_id::DEVICENET, 1, Some(attr::devicenet::ALLOCATION_INFO)) => {
                    write_value(out, &[0, additional_status::NONE])
                }
                _ => Err(CipError::AttributeNotSupported),
            }
        }
        class_id::CONNECTION | class_id::MESSAGE_ROUTER | class_id::DEVICENET => {
            Err(CipError::ObjectDoesNotExist)
        }
        _ => Err(CipError::PathDestinationUnknown),
    }
}

impl Node for LocalServer {
    fn on_time(&mut self, now: u64) {
        self.now = self.now.max(now);
        let was_open = self.connection.is_open();
        self.connection.on_time(self.now);
        if was_open && !self.connection.is_open() {
            // A CAN mailbox already advertised to the outer scanner remains
            // stable until its completion, even as the watchdog discards state.
            self.retired = self.fragments.pending().copied();
            self.fragments.reset();
        } else {
            self.fragments.on_time(self.now);
        }
    }
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        self.try_receive(frame).map(|_| ())
    }
    fn pending_tx(&self) -> Option<&CanFrame> {
        self.management
            .as_ref()
            .or(self.retired.as_ref())
            .or(self.fragments.pending())
    }
    fn tx_result(&mut self, outcome: TxOutcome) {
        if outcome != TxOutcome::Sent {
            return;
        }
        if self.reset_after_reply
            && self.pending_tx().is_some_and(|f| {
                matches!(
                    f.data(),
                    [header, s]
                        if header & devicenet_core::protocol::fragment::EXPLICIT_FRAG_BIT == 0
                            && *s
                                == (devicenet_core::protocol::service::RESET
                                    | devicenet_core::protocol::service::REPLY_BIT)
                )
            })
        {
            self.reset();
            self.reset_requested = true;
            return;
        }
        if self.management.take().is_none() && self.retired.take().is_none() {
            self.fragments.tx_result(TxOutcome::Sent, self.now);
        }
    }
    fn next_deadline(&self) -> Option<u64> {
        self.connection
            .next_deadline()
            .into_iter()
            .chain(self.fragments.next_deadline())
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(id: u16, data: &[u8]) -> CanFrame {
        CanFrame::new(id, data).unwrap()
    }
    fn request(server: &mut LocalServer, id: u16, data: &[u8]) -> CanFrame {
        assert_eq!(server.try_receive(&frame(id, data)), Ok(true));
        let reply = *server.pending_tx().unwrap();
        server.tx_result(TxOutcome::Sent);
        reply
    }
    fn online() -> LocalServer {
        let mut server = LocalServer::new(MacId::new(3).unwrap());
        server.set_network_identity(0x1234, 0x5678abcd);
        server
            .configure(
                LocalIdentity {
                    device_type: 12,
                    product_code: 0x1819,
                    ..server.identity().unwrap()
                },
                "test controller",
            )
            .unwrap();
        let open = request(&mut server, 0x785, &[3, 0x4b, 0, 0x32]);
        assert_eq!(open, frame(0x743, &[5, 0xcb, 0, 4, UCMM_INSTANCE as u8, 0]));
        server
    }
    #[test]
    fn local_and_proxy_destinations_keep_distinct_headers() {
        // DeviceNet Vol. 3 Ed. 1.16 §3-15.4.2, §3-16.1.
        let mut node = online();
        assert!(
            !node
                .try_receive(&frame(0x785, &[16, 0x4b, 0, 0x32]))
                .unwrap()
        );
        assert!(
            !node
                .try_receive(&frame(0x685, &[16, 0x0e, 1, 1, 2]))
                .unwrap()
        );
        assert!(
            !node
                .try_receive(&frame(0x685, &[3, 0x8e, 1, 1, 2]))
                .unwrap()
        );
        assert_eq!(
            request(&mut node, 0x685, &[0x43, 0x0e, 1, 1, 3]),
            frame(0x703, &[0x45, 0x8e, 0x19, 0x18])
        );
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x0e, 5, UCMM_INSTANCE as u8, 4]),
            frame(0x703, &[5, 0x8e, 3, 7])
        );
        assert_eq!(
            request(&mut node, 0x785, &[0x43, 0x4c, UCMM_INSTANCE as u8, 0]),
            frame(0x743, &[0x45, 0xcc])
        );
        assert!(
            !node
                .try_receive(&frame(0x685, &[3, 0x0e, 1, 1, 3]))
                .unwrap()
        );
    }
    #[test]
    fn identity_name_fragments_use_reserved_id_and_hold_the_driver_mailbox() {
        // Vol. 1 Ed. 3.37 §5A-2; Vol. 3 Ed. 1.16 §§2-9.3, 3-3.
        let mut node = online();
        let original = frame(0x685, &[3, 0x0e, 1, 1, 7]);
        assert!(node.try_receive(&original).unwrap());
        let first = frame(0x703, &[0x85, 0, 0x8e, 15, b't', b'e', b's', b't']);
        assert_eq!(node.pending_tx(), Some(&first));
        node.tx_result(TxOutcome::Retry);
        assert_eq!(node.try_receive(&original), Err(ReceiveBusy));
        node.tx_result(TxOutcome::Sent);
        assert_eq!(
            request(&mut node, 0x685, &[0x83, 0xc0, 0]),
            frame(0x703, &[0x85, 0x41, b' ', b'c', b'o', b'n', b't', b'r'])
        );
        assert_eq!(
            request(&mut node, 0x685, &[0x83, 0xc1, 0]),
            frame(0x703, &[0x85, 0x82, b'o', b'l', b'l', b'e', b'r'])
        );
        assert!(node.try_receive(&frame(0x685, &[0x83, 0xc2, 0])).unwrap());
        assert!(node.pending_tx().is_none());
        node.on_time(10_000);
        assert!(!node.try_receive(&original).unwrap());
    }

    #[test]
    fn controller_status_and_connection_object_attributes_reflect_the_live_endpoint() {
        // CIP Vol. 1 Ed. 3.37 §3-4.2, §§5A-2.3, 5A-3.2; Vol. 3 §5-4.
        let mut node = online();
        node.set_status(0x0064);
        for (class, instance, attribute, answer) in [
            (1, 1, 5, &[0x64, 0][..]),
            (2, 1, 3, &[1, 0]),
            (2, 1, 4, &[UCMM_INSTANCE as u8, 0]),
            (3, 0, 1, &[2, 0]),
            (3, 1, 5, &[0, 0xff]),
            (5, 0, 1, &[1, 0]),
            (5, 0, 2, &[UCMM_INSTANCE as u8, 0]),
            (5, 0, 3, &[1, 0]),
        ] {
            let reply = request(&mut node, 0x685, &[3, 0x0e, class, instance, attribute]);
            assert_eq!(&reply.data()[2..], answer);
        }
    }

    #[test]
    fn reset_is_emitted_once_after_the_successful_response_leaves_can() {
        // CIP Vol. 1 Ed. 3.37 §5A-2.4.1 table 5A-2.15 (Instance 1 only).
        for req in [&[3, 5, 1, 1][..], &[3, 5, 1, 1, 0]] {
            let mut node = online();
            assert_eq!(
                request(&mut node, 0x685, &[3, 5, 1, 1, 1]).data(),
                [5, 0x94, 0x20, 0xff]
            );
            assert_eq!(
                request(&mut node, 0x685, &[3, 5, 1, 1, 0, 0]).data(),
                [5, 0x94, 0x15, 0xff]
            );
            assert!(!node.take_reset());
            assert_eq!(node.try_receive(&frame(0x685, req)), Ok(true));
            assert_eq!(node.pending_tx(), Some(&frame(0x703, &[5, 0x85])));
            node.tx_result(TxOutcome::Retry);
            assert!(!node.take_reset());
            node.tx_result(TxOutcome::Sent);
            assert!(node.take_reset());
            assert!(!node.take_reset());
            assert!(
                !node
                    .try_receive(&frame(0x685, &[3, 0x0e, 1, 1, 3]))
                    .unwrap()
            );
        }
    }

    #[test]
    fn reset_on_identity_instance_zero_returns_service_not_supported() {
        // CIP Vol. 1 Ed. 3.37 §§5A-2.2, 5A-2.4.1: Reset applies to Instance 1 only.
        let mut node = online();
        assert_eq!(
            request(&mut node, 0x685, &[3, 5, 1, 0]).data(),
            [5, 0x94, 0x08, 0xff]
        );
        assert!(!node.take_reset());
    }

    #[test]
    fn fragmented_empty_explicit_request_returns_not_enough_data() {
        let mut node = online();
        assert_eq!(
            request(&mut node, 0x685, &[0x83, 0x00]),
            frame(0x703, &[0x85, 0xc0, 0])
        );
        assert!(node.try_receive(&frame(0x685, &[0x83, 0x81])).unwrap());
        assert_eq!(node.pending_tx(), Some(&frame(0x703, &[0x85, 0xc1, 0])));
        node.tx_result(TxOutcome::Sent);
        assert_eq!(
            node.pending_tx(),
            Some(&frame(0x703, &[5, 0x94, 0x13, 0xff]))
        );
        node.tx_result(TxOutcome::Sent);
        assert!(node.pending_tx().is_none());
    }
}
