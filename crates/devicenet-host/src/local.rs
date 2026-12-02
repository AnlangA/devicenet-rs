//! The scanner's own explicit-message endpoint. DeviceNet Vol. 3 Ed. 1.16
//! §§2-7.2, 3-15.4.2, 3-16.1. This is addressed to the controller itself.

pub use devicenet_core::Identity as LocalIdentity;
use devicenet_core::objects::{GET, SET, read_only, write_value};
use devicenet_core::{
    CanFrame, CipError, ExplicitFragmentEngine, MacId, Node, ObjectPath, ReceiveBusy, Request,
    UCMM_INSTANCE, UcmmResponder, decode_explicit_path,
};

pub struct LocalServer {
    mac: MacId,
    identity: Option<LocalIdentity>,
    status: u16,
    reset_after_reply: bool,
    reset_requested: bool,
    name: [u8; 32],
    name_len: usize,
    connection: UcmmResponder,
    fragments: ExplicitFragmentEngine<64>,
    management: Option<CanFrame>,
    retired: Option<CanFrame>,
    now: u64,
}

impl LocalServer {
    pub const fn new(mac: MacId) -> Self {
        Self {
            mac,
            identity: None,
            status: 0,
            reset_after_reply: false,
            reset_requested: false,
            name: [0; 32],
            name_len: 0,
            connection: UcmmResponder::for_scanner(),
            fragments: ExplicitFragmentEngine::new(),
            management: None,
            retired: None,
            now: 0,
        }
    }
    pub fn configure(&mut self, identity: LocalIdentity, name: &str) -> Result<(), CipError> {
        if name.len() > self.name.len() {
            return Err(CipError::InvalidAttributeValue);
        }
        self.name[..name.len()].copy_from_slice(name.as_bytes());
        self.name_len = name.len();
        self.identity = Some(identity);
        Ok(())
    }
    pub fn configured(&self) -> bool {
        self.identity.is_some()
    }
    pub fn identity(&self) -> Option<LocalIdentity> {
        self.identity
    }
    /// Status of this controller from its network and application state.
    pub fn set_status(&mut self, status: u16) {
        self.status = status;
    }
    /// Identity Reset triggers the enclosing scanner only after the success
    /// response has left the CAN controller (Vol. 1 Ed. 3.37 §5A-2.4.1).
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
            self.configure(id, "DeviceNet scanner")
                .expect("fixed scanner name fits");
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
    pub fn set_address(&mut self, mac: MacId) {
        self.reset();
        self.mac = mac;
    }

    /// `false` leaves frames for the scanner's originator and proxy routes.
    /// `ReceiveBusy` leaves this request unconsumed for driver retry.
    pub fn try_receive(&mut self, frame: &CanFrame) -> Result<bool, ReceiveBusy> {
        let &[header, service, ref data @ ..] = frame.data() else {
            return Ok(false);
        };
        if (0x780..=0x7bf).contains(&frame.id()) {
            if header & 0xbf != self.mac.get() || service & 0x80 != 0 {
                return Ok(false);
            }
            if self.pending_tx().is_some() {
                return Err(ReceiveBusy);
            }
            let peer = (frame.id() & 0x3f) as u8;
            let was_open = self.connection.is_open();
            let mut bytes = [0; 8];
            bytes[0] = (header & 0x40) | peer;
            let result = self
                .connection
                .management(peer, service, data, self.now, &mut bytes[2..]);
            let len = match result {
                Ok(n) => {
                    bytes[1] = service | 0x80;
                    n + 2
                }
                Err((general, additional)) => {
                    bytes[1..4].copy_from_slice(&[0x94, general, additional]);
                    4
                }
            };
            if self.connection.is_open() != was_open {
                self.fragments.reset();
            }
            self.management = CanFrame::new(0x740 | u16::from(self.mac.get()), &bytes[..len]).ok();
            return Ok(true);
        }
        if header & 0x80 == 0 && service & 0x80 != 0 {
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
        let ready = if header & 0x80 != 0 {
            let complete = self
                .fragments
                .receive_fragment(frame.data(), reply_id, reply_header, self.now)?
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
            let body = if header & 0x80 != 0 {
                assembled
            } else {
                &frame.data()[1..]
            };
            if let Some((&service, args)) = body.split_first()
                && service & 0x80 == 0
            {
                let name = core::str::from_utf8(&self.name[..self.name_len])
                    .expect("name copied from str");
                let result = parse(self.connection.body_format(), service, args).and_then(|req| {
                    if req.path.class == 1 && req.service == 5 && req.path.instance == 1 {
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
                        output[0] = service | 0x80;
                        n + 1
                    }
                    Err(e) => {
                        output[..3].copy_from_slice(&[0x94, e.code(), 0xff]);
                        3
                    }
                };
                self.fragments.finish_response(len, reply_id, reply_header);
            }
        }
        Ok(true)
    }
}

fn parse(format: u8, service: u8, args: &[u8]) -> Result<Request<'_>, CipError> {
    let (class, instance, args) =
        decode_explicit_path(format, args).ok_or(CipError::NotEnoughData)?;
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
        1 => {
            let (identity, status) = identity.ok_or(CipError::ResourceUnavailable)?;
            identity.dispatch(req, out, status, name)
        }
        // Vol. 1 §3-4.2 and §4: revision, highest instantiated number,
        // and count. This responder represents one UCMM connection slot.
        5 if instance == 0 => {
            read_only(req)?;
            let value = match attribute {
                Some(1) => 1,
                Some(2) => {
                    if link.is_open() {
                        UCMM_INSTANCE
                    } else {
                        0
                    }
                }
                Some(3) => u16::from(link.is_open()),
                _ => return Err(CipError::AttributeNotSupported),
            };
            write_value(out, &value.to_le_bytes())
        }
        5 if instance == UCMM_INSTANCE => {
            // Actual fixed-buffer message body capacity includes the service byte.
            if matches!(attribute, Some(7 | 8)) && req.service == GET {
                read_only(req)?;
                write_value(out, &64u16.to_le_bytes())
            } else {
                link.object(mac, req, out, now)
            }
        }
        5 => Err(CipError::ObjectDoesNotExist),
        2 | 3 if instance <= 1 => {
            read_only(req)?;
            match (class, instance, attribute) {
                (2, 0, Some(1..=3)) | (3, 0, Some(2 | 3)) => write_value(out, &1u16.to_le_bytes()),
                // Object list: a UINT count followed by UINT class IDs (§5A-3.2).
                (2, 1, Some(1)) => write_value(out, &[4, 0, 1, 0, 2, 0, 3, 0, 5, 0]),
                (2, 1, Some(2)) => write_value(out, &1u16.to_le_bytes()),
                (2, 1, Some(3)) => write_value(out, &u16::from(link.is_open()).to_le_bytes()),
                (2, 1, Some(4)) if link.is_open() => write_value(out, &UCMM_INSTANCE.to_le_bytes()),
                (2, 1, Some(4)) => Ok(0),
                (3, 0, Some(1)) => write_value(out, &2u16.to_le_bytes()),
                (3, 1, Some(1)) => write_value(out, &[mac.get()]),
                (3, 1, Some(5)) => write_value(out, &[0, 0xff]),
                _ => Err(CipError::AttributeNotSupported),
            }
        }
        2 | 3 => Err(CipError::ObjectDoesNotExist),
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
    fn tx_result(&mut self, sent: bool) {
        if !sent {
            return;
        }
        if self.reset_after_reply
            && self
                .pending_tx()
                .is_some_and(|f| matches!(f.data(),[header,0x85] if header&0x80==0))
        {
            self.reset();
            self.reset_requested = true;
            return;
        }
        if self.management.take().is_none() && self.retired.take().is_none() {
            self.fragments.tx_result(true, self.now);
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
        server.tx_result(true);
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
        node.tx_result(false);
        assert_eq!(node.try_receive(&original), Err(ReceiveBusy));
        node.tx_result(true);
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
            node.tx_result(false);
            assert!(!node.take_reset());
            node.tx_result(true);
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
}
