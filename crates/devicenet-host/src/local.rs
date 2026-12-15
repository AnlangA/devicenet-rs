//! Local UCMM explicit-message server addressed to the controller itself (Vol. 3 Ed. 1.16 §§2-7.2, 3-15.4.2, 3-16.1).
//!
//! Exposes the controller's Identity (`0x01`), Message Router (`0x02`), `DeviceNet` (`0x03`),
//! and Connection (`0x05`) objects via [`LocalServer`].

use core::fmt;
use devicenet_core::objects::{dispatch_class_object, read_only, write_value};
use devicenet_core::protocol::{
    IdentityStatus, additional_status, attr, can_id, class_id,
    fragment::{EXPLICIT_FRAG_BIT, EXPLICIT_NO_XID_MASK, EXPLICIT_XID_BIT, KIND_ACK, KIND_SHIFT},
    identity_status, service,
};
use devicenet_core::{
    BaudRate, CanFrame, CipError, ConnectedRoute, ExplicitFragmentEngine, Identity, MacId, Node,
    ObjectPath, PendingTx, ReceiveBusy, Request, ResetKind, TxCompletion, TxOutcome, TxToken,
    UCMM_INSTANCE, UcmmResponder,
};

const LOCAL_EXPLICIT_CAP: usize = 64;
const LOCAL_EXPLICIT_CAP_U16: u16 = 64;
const _: () = assert!(
    LOCAL_EXPLICIT_CAP == LOCAL_EXPLICIT_CAP_U16 as usize,
    "LOCAL_EXPLICIT_CAP and LOCAL_EXPLICIT_CAP_U16 must match"
);
const DEFAULT_SCANNER_NAME: &str = "DeviceNet scanner";
const _: () = assert!(
    DEFAULT_SCANNER_NAME.len() <= identity_status::MAX_PRODUCT_NAME_LEN,
    "default scanner product name fits MAX_PRODUCT_NAME_LEN"
);
const DEFAULT_CLASS_REVISION: u16 = 1;
const DEVICENET_CLASS_REVISION: u16 = 2;
const LOCAL_NUMBER_AVAILABLE: u16 = 1;
const LOCAL_OBJECT_COUNT: u16 = 4;
const LOCAL_OBJECT_CLASSES: [u16; 4] = [
    class_id::IDENTITY,
    class_id::MESSAGE_ROUTER,
    class_id::DEVICENET,
    class_id::CONNECTION,
];

const fn build_object_list() -> [u8; 2 + LOCAL_OBJECT_CLASSES.len() * 2] {
    let [c0, c1] = LOCAL_OBJECT_COUNT.to_le_bytes();
    let [id0_lo, id0_hi] = LOCAL_OBJECT_CLASSES[0].to_le_bytes();
    let [id1_lo, id1_hi] = LOCAL_OBJECT_CLASSES[1].to_le_bytes();
    let [id2_lo, id2_hi] = LOCAL_OBJECT_CLASSES[2].to_le_bytes();
    let [id3_lo, id3_hi] = LOCAL_OBJECT_CLASSES[3].to_le_bytes();
    [
        c0, c1, id0_lo, id0_hi, id1_lo, id1_hi, id2_lo, id2_hi, id3_lo, id3_hi,
    ]
}

const LOCAL_OBJECT_LIST: [u8; 2 + LOCAL_OBJECT_CLASSES.len() * 2] = build_object_list();

#[derive(Clone, Copy, Eq, PartialEq)]
enum LocalTxSource {
    Management,
    Retired,
    Fragments,
}

/// Local UCMM explicit server handling requests addressed to the controller itself.
pub struct LocalServer {
    mac: MacId,
    baud_rate: BaudRate,
    boi: bool,
    bus_off_counter: u8,
    identity: Option<Identity>,
    status: IdentityStatus,
    reset_after_reply: bool,
    reset_requested: bool,
    name: [u8; identity_status::MAX_PRODUCT_NAME_LEN],
    name_len: usize,
    connection: UcmmResponder,
    fragments: ExplicitFragmentEngine<LOCAL_EXPLICIT_CAP>,
    management: Option<CanFrame>,
    retired: Option<CanFrame>,
    head_tx: Option<LocalTxSource>,
    tx_token: TxToken,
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
    /// Creates an unconfigured local explicit server bound to `mac`.
    #[inline]
    #[must_use]
    pub const fn new(mac: MacId) -> Self {
        Self {
            mac,
            baud_rate: BaudRate::Baud125k,
            boi: false,
            bus_off_counter: 0,
            identity: None,
            status: IdentityStatus::EMPTY,
            reset_after_reply: false,
            reset_requested: false,
            name: [0; identity_status::MAX_PRODUCT_NAME_LEN],
            name_len: 0,
            connection: const { UcmmResponder::for_scanner() },
            fragments: ExplicitFragmentEngine::new(),
            management: None,
            retired: None,
            head_tx: None,
            tx_token: TxToken::from_raw(0),
            now: 0,
        }
    }

    /// Sets the controller's CIP Identity Object attributes and product name.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `name.len()` exceeds 32 bytes.
    pub fn configure(&mut self, identity: Identity, name: &str) -> Result<(), CipError> {
        let dst = self
            .name
            .get_mut(..name.len())
            .ok_or(CipError::InvalidAttributeValue)?;
        dst.copy_from_slice(name.as_bytes());
        self.name_len = name.len();
        self.identity = Some(identity);
        Ok(())
    }

    /// Returns `true` once [`Self::configure`] or [`Self::set_network_identity`] has populated Identity.
    #[must_use]
    pub const fn is_configured(&self) -> bool {
        self.identity.is_some()
    }

    /// Returns the configured [`Identity`], if set.
    #[must_use]
    pub const fn identity(&self) -> Option<Identity> {
        self.identity
    }

    /// Sets the controller's CIP Identity Status word derived from network and application state.
    pub const fn set_status(&mut self, status: IdentityStatus) {
        self.status = status;
    }

    #[cfg(test)]
    pub(crate) const fn status(&self) -> IdentityStatus {
        self.status
    }

    /// Returns the controller's configured CAN baud rate (`0x03/1/2`).
    #[must_use]
    pub const fn baud_rate(&self) -> BaudRate {
        self.baud_rate
    }

    /// Sets the CAN baud rate reported by `DeviceNet` Object attribute `2`.
    pub const fn set_baud_rate(&mut self, baud_rate: BaudRate) {
        self.baud_rate = baud_rate;
    }

    /// Returns the Bus-Off Interrupt behavior (`0x03/1/3`: `false` = hold in reset, `true` = reset & restart).
    #[must_use]
    pub const fn boi(&self) -> bool {
        self.boi
    }

    /// Sets the Bus-Off Interrupt behavior reported by `DeviceNet` Object attribute `3`.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "DeviceNet BOI attribute 0x03/1/3 models a single boolean selector"
    )]
    pub const fn set_boi(&mut self, boi: bool) {
        self.boi = boi;
    }

    /// Returns the saturating bus-off event counter (`0x03/1/4`).
    #[must_use]
    pub const fn bus_off_counter(&self) -> u8 {
        self.bus_off_counter
    }

    /// Increments the saturating bus-off event counter (`0x03/1/4`).
    pub const fn record_bus_off(&mut self) {
        self.bus_off_counter = self.bus_off_counter.saturating_add(1);
    }

    /// Take the latched Identity Reset trigger after the reply has left the CAN controller.
    ///
    /// Per CIP Vol. 1 Ed. 3.37 §5A-2.4.1, reset fires only after the success response is
    /// confirmed transmitted.
    #[must_use]
    pub const fn take_reset(&mut self) -> bool {
        let requested = self.reset_requested;
        self.reset_requested = false;
        requested
    }

    /// Keep Identity and Duplicate MAC ID Check parameters synchronized.
    pub fn set_network_identity(&mut self, vendor: u16, serial: u32) {
        if let Some(id) = &mut self.identity {
            id.vendor_id = vendor;
            id.serial_number = serial;
        } else {
            let id = Identity {
                vendor_id: vendor,
                serial_number: serial,
                device_type: 0,
                product_code: 0,
                major_revision: 1,
                minor_revision: 0,
            };
            let configured = self.configure(id, DEFAULT_SCANNER_NAME);
            debug_assert!(
                configured.is_ok(),
                "DEFAULT_SCANNER_NAME length is checked at compile time"
            );
        }
    }

    /// Resets all connection and buffer state.
    ///
    /// The adapter must withdraw any old driver-owned frame before resetting.
    pub fn reset(&mut self) {
        self.connection = UcmmResponder::for_scanner();
        self.fragments.reset();
        self.management = None;
        self.retired = None;
        self.head_tx = None;
        self.tx_token = self.tx_token.next();
        self.reset_requested = false;
        self.reset_after_reply = false;
    }

    /// Resets the local explicit server and binds it to a new MAC address.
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
        if let Some(peer) = can_id::parse_ucmm_request(frame.id()) {
            return self.handle_management(peer, header, service, data);
        }
        self.handle_connected(frame, header, service)
    }

    fn handle_management(
        &mut self,
        peer: MacId,
        header: u8,
        service: u8,
        data: &[u8],
    ) -> Result<bool, ReceiveBusy> {
        if header & EXPLICIT_NO_XID_MASK != self.mac.get() || service & service::REPLY_BIT != 0 {
            return Ok(false);
        }
        if self.pending_frame_inner().is_some() {
            return Err(ReceiveBusy);
        }
        let was_open = self.connection.is_open();
        let mut bytes = [0u8; 8];
        let [b0, b1, rest @ ..] = &mut bytes;
        *b0 = (header & EXPLICIT_XID_BIT) | peer.get();
        let result = self
            .connection
            .management(peer, service, data, rest, self.now);
        let len = match result {
            Ok(n) => {
                *b1 = service | service::REPLY_BIT;
                n + 2
            }
            Err(err) => {
                let (general, additional) = err.codes();
                *b1 = service::ERROR_RESPONSE;
                if let Some(dst) = rest.get_mut(..2) {
                    dst.copy_from_slice(&[general, additional]);
                }
                4
            }
        };
        if self.connection.is_open() != was_open {
            self.fragments.reset();
        }
        let slice = bytes.get(..len).unwrap_or(&[]);
        self.management = Some(
            CanFrame::new(can_id::ucmm_response_id(self.mac), slice)
                .expect("UCMM management reply always fits 8 classic CAN bytes"),
        );
        self.sync_head_tx();
        Ok(true)
    }

    fn handle_connected(
        &mut self,
        frame: &CanFrame,
        header: u8,
        service: u8,
    ) -> Result<bool, ReceiveBusy> {
        let fragmented = header & EXPLICIT_FRAG_BIT != 0;
        // CT31.5 CCommonObjTest::UnusedServices (RVA 0x099ec0 / 0x3af390): explicit requests
        // with service > 0x7F must be dropped silently (and unfragmented/frag0 REPLY_BIT frames
        // stay unconsumed for scanner originator routes sharing Group 3 IDs).
        if (!fragmented && service & service::REPLY_BIT != 0)
            || (fragmented
                && service == 0
                && frame
                    .data()
                    .get(2)
                    .is_some_and(|s| s & service::REPLY_BIT != 0))
        {
            return Ok(false);
        }
        let Some(connected) = self.connection.connected_route(self.mac, frame, header) else {
            return Ok(false);
        };
        if self.management.is_some() || self.retired.is_some() {
            return Err(ReceiveBusy);
        }
        let ready = if fragmented {
            let is_ack = service >> KIND_SHIFT == KIND_ACK;
            let rx = self
                .fragments
                .receive_fragment(frame.data(), connected.route)?;
            let refreshes = rx.refreshes_watchdog();
            let completed = rx.completed().is_some();
            if !is_ack
                && self
                    .fragments
                    .input_data()
                    .first()
                    .is_some_and(|s| s & service::REPLY_BIT != 0)
            {
                self.fragments.reset();
                self.sync_head_tx();
                return Ok(true);
            }
            if refreshes {
                self.connection.touch(self.now);
            }
            completed
        } else {
            self.fragments.accept_unfragmented()?;
            self.connection.touch(self.now);
            true
        };
        if ready {
            if fragmented {
                self.dispatch_connected(connected, None);
            } else {
                self.dispatch_connected(connected, frame.data().get(1..));
            }
        }
        self.sync_head_tx();
        Ok(true)
    }

    fn dispatch_connected(&mut self, connected: ConnectedRoute, unfragmented_body: Option<&[u8]>) {
        let (assembled, output) = self.fragments.buffers();
        let body = unfragmented_body.unwrap_or(assembled);
        let len = match body.split_first() {
            Some((&svc, _)) if svc & service::REPLY_BIT == 0 => {
                let name = self
                    .name
                    .get(..self.name_len)
                    .and_then(|s| core::str::from_utf8(s).ok())
                    .unwrap_or("");
                let result = connected.format.decode_request(body).and_then(|req| {
                    if req.path.class == class_id::IDENTITY
                        && req.service == service::RESET
                        && req.path.instance == 1
                    {
                        if self.identity.is_none() {
                            return Err(CipError::ResourceUnavailable);
                        }
                        return match Identity::parse_reset(req.data)? {
                            ResetKind::PowerCycle => {
                                self.reset_after_reply = true;
                                Ok(0)
                            }
                            // Only Type 0 (PowerCycle) reset is supported on the local controller.
                            _ => Err(CipError::InvalidParameter),
                        };
                    }
                    let out_payload = output.get_mut(1..).ok_or(CipError::ReplyDataTooLarge)?;
                    dispatch(
                        self.mac,
                        self.baud_rate,
                        &mut self.boi,
                        &mut self.bus_off_counter,
                        self.now,
                        self.identity.map(|id| (id, self.status)),
                        name,
                        &mut self.connection,
                        req,
                        out_payload,
                    )
                });
                match result {
                    Ok(n) => {
                        if let Some(first) = output.first_mut() {
                            *first = svc | service::REPLY_BIT;
                        }
                        n + 1
                    }
                    Err(e) => write_error_body(output, e),
                }
            }
            None if unfragmented_body.is_none() => {
                write_error_body(output, CipError::NotEnoughData)
            }
            _ => return,
        };
        self.fragments.finish_response(len, connected.route);
    }

    fn pending_frame_for(&self, src: LocalTxSource) -> Option<&CanFrame> {
        match src {
            LocalTxSource::Management => self.management.as_ref(),
            LocalTxSource::Retired => self.retired.as_ref(),
            LocalTxSource::Fragments => self.fragments.pending(),
        }
    }

    fn pending_frame_inner(&self) -> Option<&CanFrame> {
        self.management
            .as_ref()
            .or(self.retired.as_ref())
            .or_else(|| self.fragments.pending())
    }

    fn sync_head_tx(&mut self) {
        if let Some(src) = self.head_tx
            && self.pending_frame_for(src).is_some()
        {
            return;
        }
        self.head_tx = if self.management.is_some() {
            Some(LocalTxSource::Management)
        } else if self.retired.is_some() {
            Some(LocalTxSource::Retired)
        } else if self.fragments.pending().is_some() {
            Some(LocalTxSource::Fragments)
        } else {
            None
        };
        if self.head_tx.is_some() {
            self.tx_token = self.tx_token.next();
        }
    }
}

fn write_error_body(output: &mut [u8], err: CipError) -> usize {
    if let Some(dst) = output.get_mut(..3) {
        dst.copy_from_slice(&[
            service::ERROR_RESPONSE,
            err.as_u8(),
            additional_status::NONE,
        ]);
    }
    3
}

fn is_reset_reply(frame: &CanFrame) -> bool {
    matches!(
        frame.data(),
        [header, s]
            if header & EXPLICIT_FRAG_BIT == 0 && *s == (service::RESET | service::REPLY_BIT)
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal dispatch helper carries DeviceNet 0x03/1 state alongside identity and UCMM responder"
)]
fn dispatch(
    mac: MacId,
    baud_rate: BaudRate,
    boi: &mut bool,
    bus_off_counter: &mut u8,
    now: u64,
    identity: Option<(Identity, IdentityStatus)>,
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
        // Delegate both Instance 0 class attributes and UCMM_INSTANCE to UcmmResponder.
        class_id::CONNECTION => link.object(mac, LOCAL_EXPLICIT_CAP_U16, req, out, now),
        class_id::MESSAGE_ROUTER if instance == 0 => {
            dispatch_class_object(DEFAULT_CLASS_REVISION, 1, 1, req, out)
        }
        class_id::DEVICENET if instance == 0 => {
            dispatch_class_object(DEVICENET_CLASS_REVISION, 1, 1, req, out)
        }
        class_id::MESSAGE_ROUTER if instance == 1 => {
            dispatch_message_router(link, req, attribute, out)
        }
        class_id::DEVICENET if instance == 1 => {
            dispatch_devicenet(mac, baud_rate, boi, bus_off_counter, req, attribute, out)
        }
        class_id::MESSAGE_ROUTER | class_id::DEVICENET => Err(CipError::ObjectDoesNotExist),
        _ => Err(CipError::PathDestinationUnknown),
    }
}

fn dispatch_message_router(
    link: &UcmmResponder,
    req: Request<'_>,
    attribute: Option<u16>,
    out: &mut [u8],
) -> Result<usize, CipError> {
    if !matches!(
        req.service,
        service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE
    ) {
        return Err(CipError::ServiceNotSupported);
    }
    // Validate attribute existence before `read_only` so SET on unknown attributes returns
    // `AttributeNotSupported` (0x14) rather than `AttributeNotSettable` (0x0E).
    match attribute {
        // Object list: a UINT count followed by UINT class IDs (§5A-3.2).
        Some(attr::message_router::OBJECT_LIST) => {
            read_only(req)?;
            write_value(out, &LOCAL_OBJECT_LIST)
        }
        Some(attr::message_router::NUMBER_AVAILABLE) => {
            read_only(req)?;
            write_value(out, &LOCAL_NUMBER_AVAILABLE.to_le_bytes())
        }
        Some(attr::message_router::NUMBER_ACTIVE) => {
            read_only(req)?;
            write_value(out, &u16::from(link.is_open()).to_le_bytes())
        }
        Some(attr::message_router::ACTIVE_CONNECTIONS) => {
            read_only(req)?;
            if link.is_open() {
                write_value(out, &UCMM_INSTANCE.to_le_bytes())
            } else {
                Ok(0)
            }
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

fn dispatch_devicenet(
    mac: MacId,
    baud_rate: BaudRate,
    boi: &mut bool,
    bus_off_counter: &mut u8,
    req: Request<'_>,
    attribute: Option<u16>,
    out: &mut [u8],
) -> Result<usize, CipError> {
    if !matches!(
        req.service,
        service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE
    ) {
        return Err(CipError::ServiceNotSupported);
    }
    match attribute {
        Some(attr::devicenet::MAC_ID) => {
            read_only(req)?;
            write_value(out, &[mac.get()])
        }
        Some(attr::devicenet::BAUD_RATE) => {
            read_only(req)?;
            write_value(out, &[baud_rate.as_u8()])
        }
        Some(attr::devicenet::BOI) => {
            if req.service == service::SET_ATTRIBUTE_SINGLE {
                let value = match req.data {
                    [] => return Err(CipError::NotEnoughData),
                    [value @ 0..=1] => *value,
                    [_] => return Err(CipError::InvalidAttributeValue),
                    _ => return Err(CipError::TooMuchData),
                };
                *boi = value == 1;
                return Ok(0);
            }
            read_only(req)?;
            write_value(out, &[u8::from(*boi)])
        }
        Some(attr::devicenet::BUS_OFF_COUNTER) => {
            if req.service == service::SET_ATTRIBUTE_SINGLE {
                match req.data {
                    [] => return Err(CipError::NotEnoughData),
                    [_] => {
                        *bus_off_counter = 0;
                        return Ok(0);
                    }
                    _ => return Err(CipError::TooMuchData),
                }
            }
            read_only(req)?;
            write_value(out, &[*bus_off_counter])
        }
        Some(attr::devicenet::ALLOCATION_INFO) => {
            read_only(req)?;
            write_value(out, &[0, additional_status::NONE])
        }
        _ => Err(CipError::AttributeNotSupported),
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
            if !self.retired.as_ref().is_some_and(is_reset_reply) {
                self.reset_after_reply = false;
            }
            self.fragments.reset();
            if self.head_tx == Some(LocalTxSource::Fragments) {
                self.head_tx = self.retired.as_ref().map(|_| LocalTxSource::Retired);
            }
        } else {
            self.fragments.on_time(self.now);
        }
        self.sync_head_tx();
    }

    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        self.try_receive(frame).map(|_| ())
    }

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        let frame = self.pending_frame_for(self.head_tx?)?;
        Some(PendingTx {
            token: self.tx_token,
            frame,
        })
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        let Some(src) = self.head_tx else {
            return TxCompletion::Stale;
        };
        let Some(current) = self.pending_frame_for(src).copied() else {
            return TxCompletion::Stale;
        };
        if token != self.tx_token {
            return TxCompletion::Stale;
        }
        if outcome != TxOutcome::Sent {
            return TxCompletion::Applied;
        }
        if self.reset_after_reply && is_reset_reply(&current) {
            self.reset();
            self.bus_off_counter = 0;
            self.reset_requested = true;
            return TxCompletion::Applied;
        }
        match src {
            LocalTxSource::Management => self.management = None,
            LocalTxSource::Retired => self.retired = None,
            LocalTxSource::Fragments => {
                self.fragments.tx_result(TxOutcome::Sent, self.now);
            }
        }
        self.head_tx = None;
        self.tx_token = self.tx_token.next();
        self.sync_head_tx();
        TxCompletion::Applied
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
    const UCMM_INST_U8: u8 = crate::u16_to_u8(UCMM_INSTANCE);

    fn frame(id: u16, data: &[u8]) -> CanFrame {
        CanFrame::from_raw(id, data).unwrap()
    }

    fn request(server: &mut LocalServer, id: u16, data: &[u8]) -> CanFrame {
        assert_eq!(server.try_receive(&frame(id, data)), Ok(true));
        let pending = server.pending_tx().unwrap();
        let reply = *pending.frame;
        let token = pending.token;
        assert_eq!(
            server.complete_tx(token, TxOutcome::Sent),
            TxCompletion::Applied
        );
        reply
    }

    fn online() -> LocalServer {
        let mut server = LocalServer::new(MacId::new(3).unwrap());
        server.set_network_identity(0x1234, 0x5678_abcd);
        server
            .configure(
                Identity {
                    device_type: 12,
                    product_code: 0x1819,
                    ..server.identity().unwrap()
                },
                "test controller",
            )
            .unwrap();
        let open = request(&mut server, 0x785, &[3, 0x4b, 0, 0x32]);
        assert_eq!(open, frame(0x743, &[5, 0xcb, 0, 4, UCMM_INST_U8, 0]));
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
            request(&mut node, 0x685, &[3, 0x0e, 5, UCMM_INST_U8, 4]),
            frame(0x703, &[5, 0x8e, 3, 7])
        );
        assert_eq!(
            request(&mut node, 0x785, &[0x43, 0x4c, UCMM_INST_U8, 0]),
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
        assert_eq!(node.pending_frame(), Some(&first));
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
        node.set_status(IdentityStatus::from_bits(0x0064));
        for (class, instance, attribute, answer) in [
            (1, 1, 5, &[0x64, 0][..]),
            (2, 1, 3, &[1, 0]),
            (2, 1, 4, &[UCMM_INST_U8, 0]),
            (3, 0, 1, &[2, 0]),
            (3, 1, 5, &[0, 0xff]),
            (5, 0, 1, &[1, 0]),
            (5, 0, 2, &[UCMM_INST_U8, 0]),
            (5, 0, 3, &[1, 0]),
            (5, UCMM_INST_U8, 7, &[64, 0]),
        ] {
            let reply = request(&mut node, 0x685, &[3, 0x0e, class, instance, attribute]);
            assert_eq!(&reply.data()[2..], answer);
        }
    }

    #[test]
    fn set_on_unknown_attribute_returns_attribute_not_supported_before_not_settable() {
        // CIP Vol. 1 Ed. 3.37 §4-4.1: unknown attribute (0x14) takes precedence over read-only (0x0E).
        let mut node = online();
        for (class, instance) in [(2, 0), (2, 1), (3, 0), (3, 1), (5, 0)] {
            assert_eq!(
                request(&mut node, 0x685, &[3, 0x10, class, instance, 99, 0]).data(),
                [5, 0x94, 0x14, 0xff]
            );
            assert_eq!(
                request(&mut node, 0x685, &[3, 0x10, class, instance, 1, 0]).data(),
                [5, 0x94, 0x0e, 0xff]
            );
        }
    }

    #[test]
    fn unconfigured_server_rejects_identity_reset() {
        let mut server = LocalServer::new(MacId::new(3).unwrap());
        let open = request(&mut server, 0x785, &[3, 0x4b, 0, 0x32]);
        assert_eq!(open, frame(0x743, &[5, 0xcb, 0, 4, UCMM_INST_U8, 0]));
        assert_eq!(
            request(&mut server, 0x685, &[3, 5, 1, 1, 0]).data(),
            [5, 0x94, 0x02, 0xff]
        );
        assert!(!server.take_reset());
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
            assert_eq!(node.pending_frame(), Some(&frame(0x703, &[5, 0x85])));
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
    fn watchdog_expiry_clears_abandoned_fragmented_reset_latch() {
        let mut node = online();
        // Send fragmented Identity Reset so final ACK precedes the 0x85 reply.
        assert_eq!(
            request(&mut node, 0x685, &[0x83, 0x00, 0x05, 0x01]),
            frame(0x703, &[0x85, 0xc0, 0])
        );
        assert!(
            node.try_receive(&frame(0x685, &[0x83, 0x81, 0x01, 0x00]))
                .unwrap()
        );
        assert_eq!(node.pending_frame(), Some(&frame(0x703, &[0x85, 0xc1, 0])));
        // Watchdog expires while ACK is pinned, discarding the unqueued 0x85 reply.
        node.on_time(10_000);
        assert_eq!(node.pending_frame(), Some(&frame(0x703, &[0x85, 0xc1, 0])));
        node.tx_result(TxOutcome::Sent);
        assert!(!node.take_reset());
        // Reopen connection and verify no stale reset_after_reply remains.
        node.on_time(25_000);
        assert_eq!(
            request(&mut node, 0x785, &[3, 0x4b, 0, 0x32]),
            frame(0x743, &[5, 0xcb, 0, 4, UCMM_INST_U8, 0])
        );
        assert!(!node.take_reset());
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
        assert_eq!(node.pending_frame(), Some(&frame(0x703, &[0x85, 0xc1, 0])));
        node.tx_result(TxOutcome::Sent);
        assert_eq!(
            node.pending_frame(),
            Some(&frame(0x703, &[5, 0x94, 0x13, 0xff]))
        );
        node.tx_result(TxOutcome::Sent);
        assert!(node.pending_tx().is_none());
    }

    #[test]
    fn connected_service_above_0x7f_drops_silently_unfragmented_and_fragmented() {
        // CT31.5 CCommonObjTest::UnusedServices (RVA 0x099ec0 / 0x3af390): explicit service
        // requests > 0x7F must be dropped silently across unfragmented and fragmented inputs.
        let mut node = online();
        for svc in [0x80u8, 0x8e, 0xff] {
            assert_eq!(
                node.try_receive(&frame(0x685, &[3, svc, 1, 1, 1])),
                Ok(false)
            );
            assert!(node.pending_tx().is_none());
            assert_eq!(
                node.try_receive(&frame(0x685, &[0x83, 0x00, svc, 1, 1, 1])),
                Ok(false)
            );
            assert!(node.pending_tx().is_none());
        }

        // 2-byte empty fragment 0 ACKs, then fragment 1 carrying service 0x80 drops with 0 TX.
        assert_eq!(
            request(&mut node, 0x685, &[0x83, 0x00]),
            frame(0x703, &[0x85, 0xc0, 0])
        );
        assert_eq!(
            node.try_receive(&frame(0x685, &[0x83, 0x81, 0x80, 1, 1])),
            Ok(true)
        );
        assert!(node.pending_tx().is_none());

        // Subsequent valid request still succeeds on the same connection.
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x0e, 1, 1, 1]),
            frame(0x703, &[5, 0x8e, 0x34, 0x12])
        );
    }

    #[test]
    fn tx_head_pinning_preserves_token_across_watchdog_retirement_and_invalidates_after_send() {
        let mut node = online();
        // Start a fragmented reply whose fragment 0 is handed out.
        assert!(
            node.try_receive(&frame(0x685, &[3, 0x0e, 1, 1, 7]))
                .unwrap()
        );
        let p0 = node.pending_tx().unwrap();
        let t0 = p0.token;
        // Watchdog expires while t0 is in flight; frame moves to `retired` with same token.
        node.on_time(10_000);
        let p_ret = node.pending_tx().unwrap();
        assert_eq!(p_ret.token, t0);
        assert_eq!(node.complete_tx(t0, TxOutcome::Sent), TxCompletion::Applied);
        assert_eq!(node.complete_tx(t0, TxOutcome::Sent), TxCompletion::Stale);
        assert!(node.pending_tx().is_none());
    }

    #[test]
    fn devicenet_object_exposes_baud_boi_and_bus_off_counter() {
        let mut node = online();
        node.set_baud_rate(BaudRate::Baud500k);
        node.record_bus_off();
        node.record_bus_off();

        // Attr 2: BAUD_RATE (RO on LocalServer)
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x0e, 3, 1, 2]),
            frame(0x703, &[5, 0x8e, 2])
        );
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x10, 3, 1, 2, 0]),
            frame(0x703, &[5, 0x94, 0x0e, 0xff])
        );

        // Attr 3: BOI (Get/Set 0..=1)
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x0e, 3, 1, 3]),
            frame(0x703, &[5, 0x8e, 0])
        );
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x10, 3, 1, 3, 1]),
            frame(0x703, &[5, 0x90])
        );
        assert!(node.boi());
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x0e, 3, 1, 3]),
            frame(0x703, &[5, 0x8e, 1])
        );
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x10, 3, 1, 3, 2]),
            frame(0x703, &[5, 0x94, 0x09, 0xff])
        );

        // Attr 4: BUS_OFF_COUNTER (Get + 1-byte SET resets to 0)
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x0e, 3, 1, 4]),
            frame(0x703, &[5, 0x8e, 2])
        );
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x10, 3, 1, 4, 99]),
            frame(0x703, &[5, 0x90])
        );
        assert_eq!(node.bus_off_counter(), 0);
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x0e, 3, 1, 4]),
            frame(0x703, &[5, 0x8e, 0])
        );
    }
}
