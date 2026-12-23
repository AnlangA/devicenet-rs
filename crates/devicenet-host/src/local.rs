//! Local UCMM explicit-message server addressed to the controller itself (Vol. 3 Ed. 1.16 §§2-7.2..2-7.3, 3-15.2, 3-16.1).
//!
//! Exposes the controller's Identity (`0x01`), Message Router (`0x02`), `DeviceNet` (`0x03`),
//! and Connection (`0x05`) objects via [`LocalServer`]. One static class set
//! routes connected requests and supplies the Message Router's `Object_list`.

mod objects;

use core::fmt;
use devicenet_core::protocol::{
    IdentityStatus, can_id,
    fragment::{EXPLICIT_FRAG_BIT, EXPLICIT_NO_XID_MASK, EXPLICIT_XID_BIT, KIND_ACK, KIND_SHIFT},
    identity_status, service,
};
use devicenet_core::{
    BaudRate, CanFrame, CipError, ConnectedRoute, ExplicitError, ExplicitFragmentEngine, Identity,
    MacId, Node, ObjectDictionary, PendingTx, ReceiveBusy, TxCompletion, TxOutcome, TxToken,
    UcmmResponder,
};

// Latin-1 characters take at most two bytes in the Rust UTF-8 string.
const NAME_BYTES: usize = identity_status::MAX_PRODUCT_NAME_LEN * 2;
const LOCAL_EXPLICIT_CAP_U16: u16 = 64;
const LOCAL_EXPLICIT_CAP: usize = LOCAL_EXPLICIT_CAP_U16 as usize;

#[derive(Clone, Copy, Eq, PartialEq)]
enum LocalTxSource {
    Management,
    Retired,
    Fragments,
}

// Keep the application state separate so the class servers can borrow it while
// their request and response payloads live in the fragment engine.
struct LocalObjects {
    mac: MacId,
    baud_rate: BaudRate,
    boi: bool,
    bus_off_counter: u8,
    identity: Option<Identity>,
    status: IdentityStatus,
    reset_after_reply: bool,
    name: [u8; NAME_BYTES],
    name_len: u8,
    connection: UcmmResponder,
    now: u64,
}

/// Local UCMM explicit server handling requests addressed to the controller itself.
///
/// This endpoint supports one dynamic explicit connection with a 64-byte
/// message body. It reports Identity, Message Router, `DeviceNet` and Connection
/// objects. Configure the identity before accepting requests. The scanner
/// already owns a server, so use this type directly only when composing your
/// own controller from independent nodes.
///
/// # Examples
///
/// A configuration tool at MAC 5 requests an explicit connection to MAC 3.
/// Preserve the token until the driver confirms the CAN transmission.
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use devicenet_core::{CanFrame, MacId, Node, TxCompletion, TxOutcome};
/// use devicenet_host::local::LocalServer;
///
/// let mut server = LocalServer::new(MacId::try_from(3)?);
/// server.set_network_identity(0x1234, 0x5678_abcd);
/// let open = CanFrame::from_raw(0x785, &[3, 0x4b, 0, 0x32])?;
/// assert!(server.try_receive(&open)?);
/// let reply = server.pending_tx().ok_or("missing Open response")?;
/// assert_eq!(reply.frame.id().raw(), 0x743);
/// assert_eq!(reply.frame.data(), &[5, 0xcb, 0, 4, 6, 0]);
/// let token = reply.token;
/// assert_eq!(server.complete_tx(token, TxOutcome::Sent), TxCompletion::Applied);
/// assert!(server.pending_tx().is_none());
/// # Ok(())
/// # }
/// ```
pub struct LocalServer {
    objects: LocalObjects,
    reset_requested: bool,
    fragments: ExplicitFragmentEngine<LOCAL_EXPLICIT_CAP>,
    pending_dispatch: Option<ConnectedRoute>,
    management: Option<CanFrame>,
    retired: Option<CanFrame>,
    head_tx: Option<LocalTxSource>,
    tx_token: TxToken,
}

impl fmt::Debug for LocalServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalServer")
            .field("mac", &self.objects.mac)
            .field("configured", &self.objects.identity.is_some())
            .field("status", &self.objects.status)
            .field("reset_after_reply", &self.objects.reset_after_reply)
            .field("reset_requested", &self.reset_requested)
            .field("now", &self.objects.now)
            .finish_non_exhaustive()
    }
}

impl LocalServer {
    /// Creates an unconfigured local explicit server bound to `mac`.
    #[inline]
    #[must_use]
    pub const fn new(mac: MacId) -> Self {
        Self {
            objects: LocalObjects {
                mac,
                baud_rate: BaudRate::Baud125k,
                boi: false,
                bus_off_counter: 0,
                identity: None,
                status: IdentityStatus::EMPTY,
                reset_after_reply: false,
                name: [0; NAME_BYTES],
                name_len: 0,
                connection: const { UcmmResponder::for_scanner() },
                now: 0,
            },
            reset_requested: false,
            fragments: ExplicitFragmentEngine::new(),
            pending_dispatch: None,
            management: None,
            retired: None,
            head_tx: None,
            tx_token: TxToken::from_raw(0),
        }
    }

    /// Sets the controller's CIP Identity Object attributes and product name.
    ///
    /// Copies `name` as UTF-8 into inline storage. A failed update preserves
    /// both the previous name and the previous identity.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] for invalid numeric fields
    /// or a product name that cannot be encoded in 32 Latin-1 octets.
    pub fn configure(&mut self, identity: Identity, name: &str) -> Result<(), CipError> {
        identity.validate()?;
        Identity::product_name_len(name)?;
        let name_len =
            u8::try_from(name.len()).map_err(|_too_long| CipError::InvalidAttributeValue)?;
        let dst = self
            .objects
            .name
            .get_mut(..name.len())
            .ok_or(CipError::InvalidAttributeValue)?;
        dst.copy_from_slice(name.as_bytes());
        self.objects.name_len = name_len;
        self.objects.identity = Some(identity);
        Ok(())
    }

    /// Returns `true` once [`Self::configure`] or [`Self::set_network_identity`] has populated Identity.
    #[must_use]
    pub const fn is_configured(&self) -> bool {
        self.objects.identity.is_some()
    }

    /// Returns the configured [`Identity`], if set. When only network admission
    /// is configured, unavailable product fields are zero and are not sent on CAN.
    #[must_use]
    pub const fn identity(&self) -> Option<Identity> {
        self.objects.identity
    }

    /// Sets the controller's CIP Identity Status word derived from network and application state.
    pub const fn set_status(&mut self, status: IdentityStatus) {
        self.objects.status = status;
    }

    #[cfg(test)]
    pub(crate) const fn status(&self) -> IdentityStatus {
        self.objects.status
    }

    /// Returns the controller's configured CAN baud rate (`0x03/1/2`).
    #[must_use]
    pub const fn baud_rate(&self) -> BaudRate {
        self.objects.baud_rate
    }

    /// Sets the CAN baud rate reported by `DeviceNet` Object attribute `2`.
    pub const fn set_baud_rate(&mut self, baud_rate: BaudRate) {
        self.objects.baud_rate = baud_rate;
    }

    /// Returns the Bus-Off Interrupt behavior (`0x03/1/3`: `false` = hold in reset, `true` = reset & restart).
    #[must_use]
    pub const fn boi(&self) -> bool {
        self.objects.boi
    }

    /// Sets the Bus-Off Interrupt behavior reported by `DeviceNet` Object attribute `3`.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "DeviceNet BOI attribute 0x03/1/3 models a single boolean selector"
    )]
    pub const fn set_boi(&mut self, boi: bool) {
        self.objects.boi = boi;
    }

    /// Returns the saturating bus-off event counter (`0x03/1/4`).
    #[must_use]
    pub const fn bus_off_counter(&self) -> u8 {
        self.objects.bus_off_counter
    }

    /// Increments the saturating bus-off event counter (`0x03/1/4`).
    pub const fn record_bus_off(&mut self) {
        self.objects.bus_off_counter = self.objects.bus_off_counter.saturating_add(1);
    }

    /// Take the latched Identity Reset trigger after the reply has left the CAN controller.
    ///
    /// Per CIP Vol. 1 Ed. 3.37 §5A-2.4.1, reset fires only after the success response is
    /// confirmed transmitted.
    #[must_use]
    pub const fn take_reset(&mut self) -> bool {
        core::mem::replace(&mut self.reset_requested, false)
    }

    /// Synchronizes the Vendor ID and Serial Number with Duplicate MAC ID Check.
    ///
    /// No product code or firmware revision is inferred from a MAC check.
    /// Invalid network credentials leave the current identity unchanged.
    /// Use [`Self::try_set_network_identity`] to inspect the error.
    pub fn set_network_identity(&mut self, vendor: u16, serial: u32) {
        let _result = self.try_set_network_identity(vendor, serial);
    }

    /// Updates the network fields while preserving explicitly configured product fields.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] for invalid network fields.
    pub fn try_set_network_identity(&mut self, vendor: u16, serial: u32) -> Result<(), CipError> {
        Identity::validate_network(vendor, serial)?;
        let identity = self.objects.identity.get_or_insert(Identity {
            vendor_id: vendor,
            serial_number: serial,
            device_type: 0,
            product_code: 0,
            major_revision: 0,
            minor_revision: 0,
        });
        identity.vendor_id = vendor;
        identity.serial_number = serial;
        Ok(())
    }

    /// Resets all connection and buffer state.
    ///
    /// The adapter must withdraw any old driver-owned frame before resetting.
    /// Identity, baud rate, BOI and the bus-off counter are retained. A driver
    /// completion using an old token returns [`TxCompletion::Stale`].
    pub fn reset(&mut self) {
        self.objects.connection = UcmmResponder::for_scanner();
        self.fragments.reset();
        self.pending_dispatch = None;
        self.management = None;
        self.retired = None;
        self.head_tx = None;
        self.tx_token = self.tx_token.next();
        self.reset_requested = false;
        self.objects.reset_after_reply = false;
    }

    /// Resets the local explicit server and binds it to a new MAC address.
    pub fn set_address(&mut self, mac: MacId) {
        self.reset();
        self.objects.mac = mac;
    }

    /// Process a CAN frame if it targets this controller's UCMM or connected explicit port.
    ///
    /// `Ok(true)` means this endpoint consumed the frame, including requests
    /// awaiting more fragments. Pass an `Ok(false)` frame to the scanner's
    /// originator or proxy routes. [`Node::on_frame`] discards this distinction.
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
        if header & EXPLICIT_NO_XID_MASK != self.objects.mac.get()
            || service & service::REPLY_BIT != 0
        {
            return Ok(false);
        }
        if self.pending_tx().is_some() {
            return Err(ReceiveBusy);
        }
        let was_open = self.objects.connection.is_open();
        let mut bytes = [0u8; 8];
        let [b0, b1, rest @ ..] = &mut bytes;
        *b0 = (header & EXPLICIT_XID_BIT) | peer.get();
        let result = self.objects.connection.management_for(
            self.objects.mac,
            peer,
            service,
            data,
            rest,
            self.objects.now,
        );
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
        if self.objects.connection.is_open() != was_open {
            self.fragments.reset();
            self.pending_dispatch = None;
        }
        let slice = bytes.get(..len).unwrap_or(&[]);
        self.management = Some(
            CanFrame::new(can_id::ucmm_response_id(self.objects.mac), slice)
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
        let Some(connected) =
            self.objects
                .connection
                .connected_route(self.objects.mac, frame, header)
        else {
            return Ok(false);
        };
        if self.management.is_some() || self.retired.is_some() {
            return Err(ReceiveBusy);
        }
        if fragmented {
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
                self.objects.connection.touch(self.objects.now);
            }
            // Vol. 3 §2-9.3.1, Table 2-9.6. Queue the service only
            // after the final ACK actually leaves the driver's mailbox.
            if completed {
                self.pending_dispatch = Some(connected);
            }
        } else {
            self.fragments.accept_unfragmented()?;
            self.objects.connection.touch(self.objects.now);
            self.dispatch_connected(connected, frame.data().get(1..));
        }
        self.sync_head_tx();
        Ok(true)
    }

    fn dispatch_connected(&mut self, connected: ConnectedRoute, unfragmented_body: Option<&[u8]>) {
        let (assembled, output) = self.fragments.buffers();
        let body = unfragmented_body.unwrap_or(assembled);
        let len = match body.split_first() {
            Some((&svc, _)) if svc & service::REPLY_BIT == 0 => {
                let result = connected
                    .format
                    .decode_request(body)
                    .map_err(ExplicitError::from)
                    .and_then(|req| {
                        let payload = output.get_mut(1..).ok_or(CipError::ReplyDataTooLarge)?;
                        self.objects.dispatch(req, payload)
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
                write_error_body(output, CipError::NotEnoughData.into())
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

    fn sync_head_tx(&mut self) {
        if let Some(src) = self.head_tx
            && self.pending_frame_for(src).is_some()
        {
            return;
        }
        self.head_tx = [
            LocalTxSource::Management,
            LocalTxSource::Retired,
            LocalTxSource::Fragments,
        ]
        .into_iter()
        .find(|&src| self.pending_frame_for(src).is_some());
        if self.head_tx.is_some() {
            self.tx_token = self.tx_token.next();
        }
    }
}

// Vol. 3 Ed. 1.16 §2-7.3.4, Figure 2-7.14. Preserve class-specific additional status.
fn write_error_body(output: &mut [u8], err: ExplicitError) -> usize {
    if let Some(dst) = output.get_mut(..3) {
        let (general, additional) = err.codes();
        dst.copy_from_slice(&[service::ERROR_RESPONSE, general, additional]);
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

impl Node for LocalServer {
    fn on_time(&mut self, now: u64) {
        self.objects.now = self.objects.now.max(now);
        let was_open = self.objects.connection.is_open();
        self.objects.connection.on_time(self.objects.now);
        if was_open && !self.objects.connection.is_open() {
            // A CAN mailbox already advertised to the outer scanner remains
            // stable until its completion, even as the watchdog discards state.
            self.retired = self.fragments.pending().copied();
            self.pending_dispatch = None;
            if !self.retired.as_ref().is_some_and(is_reset_reply) {
                self.objects.reset_after_reply = false;
            }
            self.fragments.reset();
            if self.head_tx == Some(LocalTxSource::Fragments) {
                self.head_tx = self.retired.as_ref().map(|_| LocalTxSource::Retired);
            }
        } else {
            self.fragments.on_time(self.objects.now);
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
        if self.objects.reset_after_reply && is_reset_reply(&current) {
            self.reset();
            self.objects.bus_off_counter = 0;
            self.reset_requested = true;
            return TxCompletion::Applied;
        }
        match src {
            LocalTxSource::Management => self.management = None,
            LocalTxSource::Retired => self.retired = None,
            LocalTxSource::Fragments => {
                self.fragments.tx_result(TxOutcome::Sent, self.objects.now);
                if let Some(route) = self.pending_dispatch.take() {
                    self.dispatch_connected(route, None);
                }
            }
        }
        self.head_tx = None;
        self.tx_token = self.tx_token.next();
        self.sync_head_tx();
        TxCompletion::Applied
    }

    fn next_deadline(&self) -> Option<u64> {
        self.objects
            .connection
            .next_deadline()
            .into_iter()
            .chain(self.fragments.next_deadline())
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devicenet_core::UCMM_INSTANCE;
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
                    major_revision: 1,
                    minor_revision: 1,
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
    fn partial_network_identity_never_fabricates_product_data() {
        let mut node = LocalServer::new(MacId::new(3).unwrap());
        node.try_set_network_identity(123, 456).unwrap();
        let partial = node.identity().unwrap();
        assert_eq!(
            node.try_set_network_identity(0, 456),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            node.configure(partial, "unknown"),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(node.identity(), Some(partial));
        request(&mut node, 0x785, &[3, 0x4b, 0, 0x32]);
        for attr in [2, 3, 4, 7] {
            assert_eq!(
                request(&mut node, 0x685, &[3, 0x0e, 1, 1, attr]).data(),
                &[5, 0x94, 2, 0xff]
            );
        }
        assert_eq!(
            request(&mut node, 0x685, &[3, 1, 1, 1]).data(),
            &[5, 0x94, 2, 0xff]
        );
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x0e, 1, 1, 1]).data(),
            &[5, 0x8e, 123, 0]
        );
        let identity = Identity {
            device_type: 12,
            product_code: 1,
            major_revision: 1,
            minor_revision: 1,
            ..partial
        };
        node.configure(identity, "éééééééééééééééééééééééééééééééé")
            .unwrap();
        assert_eq!(
            node.configure(identity, "中文"),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x0e, 1, 1, 7]).data(),
            &[0x85, 0, 0x8e, 32, 0xe9, 0xe9, 0xe9, 0xe9]
        );
    }

    #[test]
    fn local_set_commits_only_when_final_fragment_ack_is_sent() {
        let mut node = online();
        request(&mut node, 0x685, &[0x83, 0, 0x10, 3, 1]);
        node.on_frame(&frame(0x685, &[0x83, 0x81, 3, 1])).unwrap();
        assert!(!node.boi());
        node.tx_result(TxOutcome::Retry);
        assert!(!node.boi());
        node.tx_result(TxOutcome::Sent);
        assert!(node.boi());
        assert_eq!(node.pending_frame(), Some(&frame(0x703, &[5, 0x90])));
    }

    #[test]
    fn a_self_addressed_open_cannot_create_a_local_session() {
        let mut server = LocalServer::new(MacId::new(3).unwrap());
        assert_eq!(
            request(&mut server, 0x783, &[3, 0x4b, 0, 0x32]),
            frame(0x743, &[3, 0x94, 0x20, 0xff])
        );
        assert_eq!(
            request(&mut server, 0x785, &[3, 0x4b, 0, 0x32]),
            frame(0x743, &[5, 0xcb, 0, 4, UCMM_INST_U8, 0])
        );
    }

    #[test]
    fn local_and_proxy_destinations_keep_distinct_headers() {
        // DeviceNet Vol. 3 Ed. 1.16 §§3-15.2..3-15.3, 3-16.1.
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
    fn object_list_and_class_services_agree_on_the_wire() {
        // Vol. 1 Ed. 3.37 Table 5A-3.2, Vol. 3 Ed. 1.16 §2-9.3.
        // One UINT count, four UINT class IDs, spread over two fragments.
        let mut node = online();
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x0e, 2, 1, 1]),
            frame(0x703, &[0x85, 0, 0x8e, 4, 0, 1, 0, 2])
        );
        assert_eq!(
            request(&mut node, 0x685, &[0x83, 0xc0, 0]),
            frame(0x703, &[0x85, 0x81, 0, 3, 0, 5, 0])
        );
        assert!(node.try_receive(&frame(0x685, &[0x83, 0xc1, 0])).unwrap());
        assert!(node.pending_tx().is_none());
        for (class, revision) in [(1, 1), (2, 1), (3, 2), (5, 1)] {
            assert_eq!(
                request(&mut node, 0x685, &[3, 0x0e, class, 0, 1]),
                frame(0x703, &[5, 0x8e, revision, 0])
            );
            assert_eq!(
                request(&mut node, 0x685, &[3, 0x0e, class, 42, 1]),
                frame(0x703, &[5, 0x94, 0x16, 0xff])
            );
        }
        assert_eq!(
            request(&mut node, 0x685, &[3, 0x0e, 4, 1, 1]),
            frame(0x703, &[5, 0x94, 0x05, 0xff])
        );
    }

    #[test]
    fn class_and_router_statistics_follow_the_ucmm_lifetime() {
        use devicenet_core::Request;
        // Vol. 1 Ed. 3.37 §§3-4.2, 4-4.1 and Table 5A-3.2. The only
        // local connection is sparse, so its instance number differs from its count.
        let mut node = online();
        let mut output = [0; 2];
        for (max, count) in [(UCMM_INSTANCE, 1u16), (0, 0)] {
            for (class, instance, attribute, expected) in [
                (5, 0, 2, max),
                (5, 0, 3, count),
                (2, 1, 2, 1),
                (2, 1, 3, count),
            ] {
                let req = Request::get_attribute(class, instance, attribute);
                assert_eq!(node.objects.dispatch(req, &mut output), Ok(2));
                assert_eq!(u16::from_le_bytes(output), expected);
            }
            let active = Request::get_attribute(2, 1, 4);
            assert_eq!(
                node.objects.dispatch(active, &mut output),
                Ok(usize::from(count) * 2)
            );
            node.reset();
        }
        let missing = Request::get_attribute(5, UCMM_INSTANCE, 1);
        assert_eq!(
            node.objects.dispatch(missing, &mut output),
            Err(CipError::ObjectDoesNotExist.into())
        );
    }

    #[test]
    fn set_requires_a_supported_service_before_checking_attribute_access() {
        // Vol. 1 Ed. 3.37 §4-6 and Table 5A-3.3, Vol. 3 Table 5-4.7.
        let mut node = online();
        for (class, instance, unknown, known) in [
            (2, 0, 8, 8),
            (2, 1, 8, 8),
            (3, 0, 8, 8),
            (3, 1, 0x14, 0x0e),
            (5, 0, 8, 8),
        ] {
            assert_eq!(
                request(&mut node, 0x685, &[3, 0x10, class, instance, 99, 0]).data(),
                [5, 0x94, unknown, 0xff]
            );
            assert_eq!(
                request(&mut node, 0x685, &[3, 0x10, class, instance, 1, 0]).data(),
                [5, 0x94, known, 0xff]
            );
        }
    }

    #[test]
    fn single_attribute_services_validate_targets_before_payload_and_preserve_state() {
        // Vol. 1 Ed. 3.37 Appendix B, Vol. 3 Ed. 1.16 §§5-4.2.3..5-4.2.4.
        let mut node = online();
        node.set_boi(true);
        node.record_bus_off();
        for (request_bytes, status) in [
            (&[3, 0x0e, 2, 1, 5, 0][..], 0x14),
            (&[3, 0x0e, 2, 1, 4, 0], 0x15),
            (&[3, 0x10, 2, 1, 4], 0x08),
            (&[3, 0x0e, 3, 1, 6, 0], 0x14),
            (&[3, 0x0e, 3, 1, 5, 0], 0x15),
            (&[3, 0x10, 3, 1, 5], 0x0e),
            (&[3, 0x10, 3, 1, 3], 0x13),
            (&[3, 0x10, 3, 1, 4], 0x13),
            (&[3, 0x10, 3, 1, 3, 0, 0], 0x15),
            (&[3, 0x10, 3, 1, 4, 0, 0], 0x15),
        ] {
            assert_eq!(
                request(&mut node, 0x685, request_bytes),
                frame(0x703, &[5, 0x94, status, 0xff]),
                "request {request_bytes:02x?}"
            );
        }
        assert!(node.boi());
        assert_eq!(node.bus_off_counter(), 1);
    }

    #[test]
    fn unconfigured_server_rejects_identity_reset() {
        let mut server = LocalServer::new(MacId::new(3).unwrap());
        let open = request(&mut server, 0x785, &[3, 0x4b, 0, 0x32]);
        assert_eq!(open, frame(0x743, &[5, 0xcb, 0, 4, UCMM_INST_U8, 0]));
        for instance in [0, 1] {
            assert_eq!(
                request(&mut server, 0x685, &[3, 0x0e, 1, instance, 1]).data(),
                [5, 0x94, 0x02, 0xff]
            );
        }
        assert_eq!(
            request(&mut server, 0x685, &[3, 5, 1, 1, 0]).data(),
            [5, 0x94, 0x02, 0xff]
        );
        assert!(!server.take_reset());
    }

    #[test]
    fn reset_is_emitted_once_after_the_successful_response_leaves_can() {
        // CIP Vol. 1 Ed. 3.37 §5A-2.4.1, Tables 5A-2.13..15. This scanner supports Type 0.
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
        // CIP Vol. 1 Ed. 3.37 Table 5A-2.13. The scanner omits the optional class Reset.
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
