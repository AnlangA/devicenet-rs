//! `DeviceNet` Vol. 3 Ed. 1.16 §§2-7.2, 2-7.3 and 3-3.
//!
//! One dynamic explicit connection with negotiated short-form addresses and a bounded
//! per-group source-ID cooldown pool.

use crate::objects::{
    ExplicitConnectionView, ExplicitConnectionWrite, dispatch_class_object,
    parse_explicit_connection_set, read_explicit_connection_attr, write_value,
};
use crate::protocol::{
    ConnectionState, WatchdogTimeoutAction, can_id, class_id, connection, fragment, service,
    ucmm_status,
};
use crate::{
    CanFrame, CanId, CipError, ExplicitError, ExplicitGroup, ExplicitRoute, MacId,
    MessageBodyFormat, Request,
};
use core::error::Error;
use core::fmt;
use core::ops::{BitOr, BitOrAssign};

/// Connection Object instance owned by the UCMM server. IDs `1..=5` are predefined.
pub const UCMM_INSTANCE: u16 = 6;
const BODY_FORMAT_MASK: u8 = 0x0F;
// The device reserves the same five producer slots for Groups 1 and 3.
// A scanner offers only the last Group 3 slot to its local server.
const LAST_SERVER_ID: u8 = can_id::GROUP3_MAX_MSG_ID;
const SOURCE_ID_COUNT: usize = LAST_SERVER_ID as usize + 1;

/// Error returned when converting a raw bitmask into [`UcmmBodyFormats`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidUcmmBodyFormats(u8);

impl InvalidUcmmBodyFormats {
    /// Returns the rejected raw bitmask (`0x00` or bits outside `0x0F`).
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidUcmmBodyFormats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid UCMM body format mask 0x{:02x} (expected non-zero subset of 0x0f)",
            self.0
        )
    }
}

impl Error for InvalidUcmmBodyFormats {}

/// Validated non-empty set of supported UCMM short explicit message body formats.
///
/// Mirrors the four short body formats in `DeviceNet` Vol. 3 Ed. 1.16, Table 2-7.4
/// (`8/8`, `8/16`, `16/16`, `16/8`). Empty masks and reserved upper bits (`4..=7`)
/// are unrepresentable.
///
/// # Examples
///
/// ```
/// use devicenet_core::{MessageBodyFormat, UcmmBodyFormats};
///
/// let formats = UcmmBodyFormats::EIGHT_EIGHT | UcmmBodyFormats::SIXTEEN_SIXTEEN;
/// assert!(formats.contains(MessageBodyFormat::EightEight));
/// assert!(formats.contains(MessageBodyFormat::SixteenSixteen));
/// assert_eq!(formats.bits(), 0x05);
/// assert_eq!(UcmmBodyFormats::from_bits(0), None);
/// ```
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct UcmmBodyFormats(u8);

impl UcmmBodyFormats {
    /// Only 8-bit Class ID / 8-bit Instance ID (`0x01`).
    pub const EIGHT_EIGHT: Self = Self(1 << (MessageBodyFormat::EightEight as u8));
    /// Only 8-bit Class ID / 16-bit Instance ID (`0x02`).
    pub const EIGHT_SIXTEEN: Self = Self(1 << (MessageBodyFormat::EightSixteen as u8));
    /// Only 16-bit Class ID / 16-bit Instance ID (`0x04`).
    pub const SIXTEEN_SIXTEEN: Self = Self(1 << (MessageBodyFormat::SixteenSixteen as u8));
    /// Only 16-bit Class ID / 8-bit Instance ID (`0x08`).
    pub const SIXTEEN_EIGHT: Self = Self(1 << (MessageBodyFormat::SixteenEight as u8));
    /// All four short explicit message body formats (`0x0F`).
    pub const ALL: Self = Self(BODY_FORMAT_MASK);

    /// Creates a singleton format set containing only `format`.
    #[must_use]
    pub const fn single(format: MessageBodyFormat) -> Self {
        Self(1 << format.as_u8())
    }

    /// Validates a raw 4-bit mask (`0x01..=0x0F`), returning `None` if empty or out of range.
    #[must_use]
    pub const fn from_bits(bits: u8) -> Option<Self> {
        if bits == 0 || (bits & !BODY_FORMAT_MASK) != 0 {
            None
        } else {
            Some(Self(bits))
        }
    }

    /// Returns the raw non-zero bitmask (`0x01..=0x0F`).
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns a new set with `format` added.
    #[must_use]
    pub const fn with(self, format: MessageBodyFormat) -> Self {
        Self(self.0 | (1 << format.as_u8()))
    }

    /// Returns a new set with `format` removed, or `None` if the set would become empty.
    #[must_use]
    pub const fn without(self, format: MessageBodyFormat) -> Option<Self> {
        Self::from_bits(self.0 & !(1 << format.as_u8()))
    }

    /// Returns the union of two format sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns `true` if `format` is enabled in this set.
    #[must_use]
    pub const fn contains(self, format: MessageBodyFormat) -> bool {
        (self.0 & (1 << format.as_u8())) != 0
    }

    /// Returns the lowest-numbered [`MessageBodyFormat`] present in this set.
    #[must_use]
    pub const fn lowest(self) -> MessageBodyFormat {
        if self.contains(MessageBodyFormat::EightEight) {
            MessageBodyFormat::EightEight
        } else if self.contains(MessageBodyFormat::EightSixteen) {
            MessageBodyFormat::EightSixteen
        } else if self.contains(MessageBodyFormat::SixteenSixteen) {
            MessageBodyFormat::SixteenSixteen
        } else {
            MessageBodyFormat::SixteenEight
        }
    }
}

impl Default for UcmmBodyFormats {
    fn default() -> Self {
        Self::EIGHT_EIGHT
    }
}

impl BitOr for UcmmBodyFormats {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for UcmmBodyFormats {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

impl From<MessageBodyFormat> for UcmmBodyFormats {
    fn from(format: MessageBodyFormat) -> Self {
        Self::single(format)
    }
}

impl From<UcmmBodyFormats> for u8 {
    fn from(formats: UcmmBodyFormats) -> Self {
        formats.bits()
    }
}

impl TryFrom<u8> for UcmmBodyFormats {
    type Error = InvalidUcmmBodyFormats;

    fn try_from(bits: u8) -> Result<Self, Self::Error> {
        Self::from_bits(bits).ok_or(InvalidUcmmBodyFormats(bits))
    }
}

impl fmt::Display for UcmmBodyFormats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for fmt_kind in [
            MessageBodyFormat::EightEight,
            MessageBodyFormat::EightSixteen,
            MessageBodyFormat::SixteenSixteen,
            MessageBodyFormat::SixteenEight,
        ] {
            if self.contains(fmt_kind) {
                if !first {
                    f.write_str(", ")?;
                }
                fmt_kind.fmt(f)?;
                first = false;
            }
        }
        Ok(())
    }
}

impl fmt::LowerHex for UcmmBodyFormats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, f)
    }
}

impl fmt::UpperHex for UcmmBodyFormats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::UpperHex::fmt(&self.0, f)
    }
}

impl fmt::Binary for UcmmBodyFormats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Binary::fmt(&self.0, f)
    }
}

/// Whether any child I/O connections associated with a [`UcmmResponder`] are established.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ChildConnections {
    /// No associated child I/O connections are currently established.
    None,
    /// At least one associated child I/O connection is currently established.
    Established,
}

/// Matched return route and negotiated body format for an incoming dynamic UCMM frame.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ConnectedRoute {
    /// Return CAN ID and explicit header for responses and fragment ACKs.
    pub route: ExplicitRoute,
    /// Negotiated short explicit message body format for this dynamic connection.
    pub format: MessageBodyFormat,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ResponderRole {
    Device,
    Scanner,
}

fn watchdog_interval(epr: u16) -> u64 {
    connection::WATCHDOG_MULTIPLIER * u64::from(epr)
}

/// Last millisecond during which the identifier is blocked. Storing an
/// inclusive endpoint keeps a deadline beyond `u64::MAX` distinct from one
/// exactly at `u64::MAX` without adding memory to each ID in the pool.
#[derive(Clone, Copy, Debug)]
struct Cooldown(u64);

impl Cooldown {
    // Positive intervals are at least four milliseconds, so zero is never
    // the last blocked millisecond of an active interval.
    const READY: Self = Self(0);

    fn new(now: u64, epr: u16) -> Self {
        match watchdog_interval(epr) {
            0 => Self::READY,
            interval => Self(now.saturating_add(interval - 1)),
        }
    }

    const fn available(self, now: u64) -> bool {
        self.0 == 0 || self.0 < now
    }
}

#[derive(Debug)]
struct Cooldowns {
    group1: [Cooldown; SOURCE_ID_COUNT],
    // Group 2 dynamic explicit allocates (server_id = 0, client_id = 1) as one pair.
    group2: Cooldown,
    group3: [Cooldown; SOURCE_ID_COUNT],
}

impl Cooldowns {
    const fn new() -> Self {
        Self {
            group1: [Cooldown::READY; SOURCE_ID_COUNT],
            group2: Cooldown::READY,
            group3: [Cooldown::READY; SOURCE_ID_COUNT],
        }
    }

    fn record(&mut self, ids: MessageIds, cooldown: Cooldown) {
        let server = usize::from(ids.server);
        let slot = match ids.group {
            ExplicitGroup::One => self.group1.get_mut(server),
            ExplicitGroup::Two => Some(&mut self.group2),
            ExplicitGroup::Three => self.group3.get_mut(server),
        };
        if let Some(slot) = slot {
            *slot = cooldown;
        }
    }

    fn select(
        &self,
        group: ExplicitGroup,
        requested: u8,
        role: ResponderRole,
        now: u64,
    ) -> Option<MessageIds> {
        let slots = match group {
            ExplicitGroup::One => &self.group1,
            ExplicitGroup::Three => &self.group3,
            // The predefined ports reserve 2..=7. The remaining two IDs
            // form one bidirectional link, independent of the requested ID.
            ExplicitGroup::Two => {
                return self.group2.available(now).then_some(MessageIds {
                    group,
                    client: 1,
                    server: 0,
                });
            }
        };
        let first = match role {
            ResponderRole::Device => 0,
            ResponderRole::Scanner => LAST_SERVER_ID,
        };
        let server = (first..=LAST_SERVER_ID).find(|&id| {
            slots
                .get(usize::from(id))
                .is_some_and(|slot| slot.available(now))
        })?;
        Some(MessageIds {
            group,
            client: requested,
            server,
        })
    }
}

/// Both directions of a dynamic connection always use the negotiated group.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MessageIds {
    group: ExplicitGroup,
    client: u8,
    server: u8,
}

impl MessageIds {
    const fn open_reply(self) -> u8 {
        match self.group {
            ExplicitGroup::Two => (self.client << can_id::UCMM_GROUP_SHIFT) | self.server,
            ExplicitGroup::One | ExplicitGroup::Three => self.server,
        }
    }
}

// CIP Vol. 1 Tables 3-4.25 and 3-4.28. A live explicit connection is
// Established (with or without a timer) or waiting for its last child.
#[derive(Clone, Copy, Debug)]
enum Watchdog {
    Disabled,
    ExpiresAt(u64),
    DeferredDelete,
}

impl Watchdog {
    fn start(now: u64, epr: u16) -> Self {
        if epr == 0 {
            Self::Disabled
        } else {
            // No representable clock tick may expire this timer early.
            now.checked_add(watchdog_interval(epr))
                .map_or(Self::Disabled, Self::ExpiresAt)
        }
    }

    const fn state(self) -> ConnectionState {
        match self {
            Self::Disabled | Self::ExpiresAt(_) => ConnectionState::Established,
            Self::DeferredDelete => ConnectionState::DeferredDelete,
        }
    }

    const fn deadline(self) -> Option<u64> {
        match self {
            Self::ExpiresAt(deadline) => Some(deadline),
            Self::Disabled | Self::DeferredDelete => None,
        }
    }
}

#[derive(Debug)]
struct Connection {
    client: MacId,
    ids: MessageIds,
    format: MessageBodyFormat,
    epr: u16,
    timeout_action: WatchdogTimeoutAction,
    watchdog: Watchdog,
}

impl Connection {
    fn port_ids(&self, local: MacId) -> Option<(CanId, CanId)> {
        let produced = self.ids.group.identifier(local, local, self.ids.server)?;
        let consumed = self
            .ids
            .group
            .identifier(self.client, local, self.ids.client)?;
        Some((produced, consumed))
    }
}

/// Server-side dynamic explicit connection and per-group source identifier cooldowns.
///
/// A responder holds one connection at [`UCMM_INSTANCE`]. Use [`Self::new`]
/// on an adapter or [`Self::for_scanner`] on a scanner that also handles
/// incoming explicit traffic. Pass monotonic milliseconds from the same clock
/// to management, watchdog and close operations.
///
/// After the open, route connected frames with [`Self::connected_route`] and
/// decode the body with the negotiated [`ConnectedRoute::format`]. Refresh
/// the watchdog with [`Self::touch`] for valid connection traffic.
///
/// # Examples
///
/// Negotiate a short format, address the active Connection object, then
/// close it using the instance ID returned by the Open response.
///
/// ```
/// use devicenet_core::{MacId, MessageBodyFormat, Request, UcmmBodyFormats, UcmmResponder};
/// use devicenet_core::protocol::{attr, class_id, service};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let local = MacId::try_from(7)?;
/// let peer = MacId::try_from(3)?;
/// let mut server = UcmmResponder::with_body_formats(UcmmBodyFormats::EIGHT_SIXTEEN);
/// let mut reply = [0; 4];
/// // Request 8/8 and Group 3, source message ID 2.
/// let n = server.management_for(local, peer, service::UCMM_OPEN, &[0, 0x32], &mut reply, 100)?;
/// assert_eq!(n, 4);
/// assert_eq!(server.body_format(), Some(MessageBodyFormat::EightSixteen));
/// let instance = u16::from_le_bytes([reply[2], reply[3]]);
/// assert_eq!(server.instance_stats().max, instance);
///
/// let read = Request::get_attribute(class_id::CONNECTION, instance, attr::connection::PRODUCED_CONN_SIZE);
/// let mut value = [0; 2];
/// assert_eq!(server.object(local, 64, read, &mut value, 101)?, 2);
/// assert_eq!(u16::from_le_bytes(value), 64);
/// server.management_for(local, peer, service::UCMM_CLOSE, &instance.to_le_bytes(), &mut [], 102)?;
/// assert!(!server.is_open());
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct UcmmResponder {
    role: ResponderRole,
    active: Option<Connection>,
    cooldowns: Cooldowns,
    formats: UcmmBodyFormats,
}

impl UcmmResponder {
    /// Creates a device UCMM responder supporting Groups 1, 2, and 3 with format `0` (`8/8`).
    #[must_use]
    pub const fn new() -> Self {
        Self::with_body_formats(UcmmBodyFormats::EIGHT_EIGHT)
    }

    /// Creates a device UCMM responder supporting Groups 1, 2, and 3 with `formats`.
    #[must_use]
    pub const fn with_body_formats(formats: UcmmBodyFormats) -> Self {
        Self::with_role(ResponderRole::Device, formats)
    }

    /// Creates a scanner UCMM responder reserving Group 3 producer ID `4` for local explicit traffic.
    #[must_use]
    pub const fn for_scanner() -> Self {
        Self::for_scanner_with_body_formats(UcmmBodyFormats::EIGHT_EIGHT)
    }

    /// Creates a scanner UCMM responder reserving Group 3 producer ID `4` with `formats`.
    /// This role rejects requests for other message groups.
    #[must_use]
    pub const fn for_scanner_with_body_formats(formats: UcmmBodyFormats) -> Self {
        Self::with_role(ResponderRole::Scanner, formats)
    }

    const fn with_role(role: ResponderRole, formats: UcmmBodyFormats) -> Self {
        Self {
            role,
            active: None,
            cooldowns: Cooldowns::new(),
            formats,
        }
    }

    /// Returns `true` while the responder owns a dynamic connection, including
    /// [`ConnectionState::DeferredDelete`]. Use [`Self::state`] for the exact state.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.active.is_some()
    }

    /// Returns the CIP [`ConnectionState`] of the active dynamic connection, if open.
    #[must_use]
    pub fn state(&self) -> Option<ConnectionState> {
        self.active.as_ref().map(|link| link.watchdog.state())
    }

    /// Returns the currently configured set of supported short explicit body formats.
    #[must_use]
    pub const fn body_formats(&self) -> UcmmBodyFormats {
        self.formats
    }

    /// Selects supported short explicit body formats before opening a connection.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ObjectStateConflict`] if a dynamic connection is
    /// already open.
    pub fn set_body_formats(&mut self, formats: UcmmBodyFormats) -> Result<(), CipError> {
        if self.is_open() {
            return Err(CipError::ObjectStateConflict);
        }
        self.formats = formats;
        Ok(())
    }

    /// Negotiated short format of the open connection, or `None` when closed.
    #[must_use]
    pub fn body_format(&self) -> Option<MessageBodyFormat> {
        self.active.as_ref().map(|link| link.format)
    }

    /// Returns `true` if the open dynamic connection uses Group 2 identifiers.
    #[must_use]
    pub fn dynamic_group2_in_use(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|link| link.ids.group == ExplicitGroup::Two)
    }

    /// Closes the active dynamic connection and starts the identifier reuse cooldown.
    ///
    /// The cooldown lasts one watchdog interval for this group's produced
    /// identifier. The slot can immediately accept another Open if the
    /// requested group has a different identifier available.
    pub fn close(&mut self, now: u64) {
        if let Some(link) = self.active.take() {
            // Delay reuse of this produced identifier by one watchdog interval (§3-3).
            self.cooldowns
                .record(link.ids, Cooldown::new(now, link.epr));
        }
    }

    /// Expires the active dynamic connection if its watchdog deadline has elapsed.
    ///
    /// Assumes there are no child I/O connections. Use [`Self::on_time_with_children`]
    /// instead when the explicit connection owns predefined I/O.
    pub fn on_time(&mut self, now: u64) {
        self.on_time_with_children(now, ChildConnections::None);
    }

    /// Returns the watchdog action due at `now`, without processing the timeout.
    ///
    /// A caller that reports connection timeouts can sample this immediately
    /// before [`Self::on_time_with_children`]. The result is `None` for a closed,
    /// disabled or already deferred connection and before the deadline.
    #[must_use]
    pub fn expired_action(&self, now: u64) -> Option<WatchdogTimeoutAction> {
        let link = self.active.as_ref()?;
        (link.watchdog.deadline()? <= now).then_some(link.timeout_action)
    }

    /// Advances the UCMM watchdog timer, transitioning `DeferredDelete` connections to
    /// [`ConnectionState::DeferredDelete`] when `children` is [`ChildConnections::Established`]
    /// (CIP Vol. 1 Table 3-4.25).
    pub fn on_time_with_children(&mut self, now: u64, children: ChildConnections) {
        if let Some(link) = self.active.as_mut()
            && let Watchdog::ExpiresAt(deadline) = link.watchdog
            && deadline <= now
        {
            if link.timeout_action == WatchdogTimeoutAction::DeferredDelete
                && children == ChildConnections::Established
            {
                link.watchdog = Watchdog::DeferredDelete;
            } else {
                self.close(deadline);
            }
        }
        self.reconcile_children(now, children);
    }

    /// Closes a dynamic connection in [`ConnectionState::DeferredDelete`] once no
    /// established child I/O connections remain (CIP Vol. 1 Table 3-4.25).
    pub fn reconcile_children(&mut self, now: u64, children: ChildConnections) {
        if children == ChildConnections::None
            && self.state() == Some(ConnectionState::DeferredDelete)
        {
            self.close(now);
        }
    }

    /// Returns the absolute watchdog expiration deadline in milliseconds.
    ///
    /// `None` can mean closed, deferred deletion, or an expected packet rate
    /// of zero, or a deadline beyond the clock's range. Identifier reuse
    /// cooldowns do not produce deadlines here.
    #[must_use]
    pub fn next_deadline(&self) -> Option<u64> {
        self.active.as_ref()?.watchdog.deadline()
    }

    /// Processes a UCMM Open (`0x4B`) or Close (`0x4C`) management request addressed
    /// to `local`, rejecting requests whose source `peer` equals `local` (Vol. 3 §2-7.2.1).
    ///
    /// Use this entry point after validating the incoming CAN port and
    /// direction. [`Self::management`] describes the request and reply buffers.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidParameter`] when `peer == local`, or any
    /// [`ExplicitError`] returned by [`Self::management`].
    pub fn management_for(
        &mut self,
        local: MacId,
        peer: MacId,
        service: u8,
        args: &[u8],
        out: &mut [u8],
        now: u64,
    ) -> Result<usize, ExplicitError> {
        if peer == local {
            return Err(CipError::InvalidParameter.into());
        }
        self.management(peer, service, args, out, now)
    }

    /// Processes a UCMM Open (`0x4B`) or Close (`0x4C`) management request payload.
    ///
    /// The caller validates the incoming CAN port, direction, destination MAC,
    /// peer and transmit capacity. Pass the two service data bytes in `args`,
    /// excluding the header and service code. The return value counts only
    /// service data bytes written to `out`.
    ///
    /// * Open takes a preferred body format and a group/source selector. The
    ///   four-byte reply contains the selected format, assigned message IDs
    ///   and a little-endian instance ID. An unsupported valid preference
    ///   falls back to [`UcmmBodyFormats::lowest`].
    /// * Close takes the little-endian instance ID and returns zero bytes.
    ///   This operation selects the connection by instance ID alone.
    ///
    /// # Errors
    ///
    /// Returns an [`ExplicitError`] when the service, argument length, requested
    /// group/source ID, resource availability, or reply buffer capacity rejects
    /// the management request.
    pub fn management(
        &mut self,
        peer: MacId,
        service: u8,
        args: &[u8],
        out: &mut [u8],
        now: u64,
    ) -> Result<usize, ExplicitError> {
        if !matches!(service, service::UCMM_OPEN | service::UCMM_CLOSE) {
            return Err(CipError::ServiceNotSupported.into());
        }
        let [first, second] = *args else {
            let err = if args.len() < 2 {
                CipError::NotEnoughData
            } else {
                CipError::TooMuchData
            };
            return Err(err.into());
        };
        if service == service::UCMM_CLOSE {
            if u16::from_le_bytes([first, second]) != UCMM_INSTANCE || self.active.is_none() {
                return Err(CipError::ObjectDoesNotExist.into());
            }
            self.close(now);
            return Ok(0);
        }

        self.open_connection(peer, first, second, out, now)
    }

    fn open_connection(
        &mut self,
        peer: MacId,
        first: u8,
        second: u8,
        out: &mut [u8],
        now: u64,
    ) -> Result<usize, ExplicitError> {
        // Table 2-7.5 note 2 mandates 20/01 for a node ping (selector F)
        // regardless of the preferred body format or available resources.
        let group = ExplicitGroup::from_select(second >> can_id::UCMM_GROUP_SHIFT)
            .ok_or(CipError::InvalidParameter.with_additional(ucmm_status::INVALID_GROUP_SELECT))?;
        if first & BODY_FORMAT_MASK > 4 {
            return Err(CipError::InvalidParameter.into());
        }
        if self.role == ResponderRole::Scanner && group != ExplicitGroup::Three {
            return Err(
                CipError::ResourceUnavailable.with_additional(ucmm_status::UNSUPPORTED_GROUP)
            );
        }
        let requested_id = second & can_id::GROUP3_SOURCE_MASK;
        if group != ExplicitGroup::Two && requested_id > group.max_id() {
            return Err(CipError::InvalidParameter.with_additional(ucmm_status::INVALID_SOURCE_ID));
        }
        if let Some(existing) = &self.active {
            if group != ExplicitGroup::Two
                && existing.client == peer
                && existing.ids.group == group
                && existing.ids.client == requested_id
            {
                return Err(
                    CipError::ResourceUnavailable.with_additional(ucmm_status::DUPLICATE_OPEN)
                );
            }
            return Err(
                CipError::ResourceUnavailable.with_additional(ucmm_status::NO_MORE_CONNECTIONS)
            );
        }
        let ids = self
            .cooldowns
            .select(group, requested_id, self.role, now)
            .ok_or(
                CipError::ResourceUnavailable.with_additional(ucmm_status::NO_MORE_IDENTIFIERS),
            )?;
        // Vol. 3 Table 2-7.4. Accept a supported preference, or offer the lowest
        // supported short format, including when the client requests a CIP path.
        let format = MessageBodyFormat::decode_nibble(first)
            .filter(|&fmt| self.formats.contains(fmt))
            .unwrap_or_else(|| self.formats.lowest());
        let [lo, hi] = UCMM_INSTANCE.to_le_bytes();
        write_value(out, &[format.as_u8(), ids.open_reply(), lo, hi])?;
        self.active = Some(Connection {
            client: peer,
            ids,
            format,
            epr: connection::DEFAULT_EPR_MS,
            timeout_action: WatchdogTimeoutAction::AutoDelete,
            watchdog: Watchdog::start(now, connection::DEFAULT_EPR_MS),
        });
        Ok(4)
    }

    /// Matches a received frame and explicit header against the active dynamic connection.
    ///
    /// Returns [`ConnectedRoute`] containing the return [`ExplicitRoute`] and
    /// negotiated [`MessageBodyFormat`] when `frame` and `header` belong to the
    /// open connection.
    ///
    /// Supply the first byte of `frame.data()` as `header`. Matching verifies
    /// that byte, the CAN identifier and the MAC bits (Vol. 3 §2-7.1.1).
    /// A service or fragment-control byte must follow the header (Table 2-7.1).
    /// It does not parse the request or refresh the watchdog.
    #[must_use]
    pub fn connected_route(
        &self,
        local: MacId,
        frame: &CanFrame,
        header: u8,
    ) -> Option<ConnectedRoute> {
        let &[first, _, ..] = frame.data() else {
            return None;
        };
        let link = self.active.as_ref()?;
        let (produced, consumed) = link.port_ids(local)?;
        let client = link.client;
        if frame.id() != consumed
            || first != header
            || (header & can_id::MAC_MASK) != link.ids.group.request_mac(client, local).get()
        {
            return None;
        }
        Some(ConnectedRoute {
            route: ExplicitRoute::new(
                produced,
                (header & fragment::EXPLICIT_XID_BIT) | client.get(),
            ),
            format: link.format,
        })
    }

    /// Refreshes the open dynamic connection's inactivity watchdog timer.
    ///
    /// Restores [`ConnectionState::Established`] even from deferred deletion.
    /// For fragmented traffic use [`crate::FragmentRx::refreshes_watchdog`]
    /// to decide whether a received frame qualifies.
    pub fn touch(&mut self, now: u64) {
        if let Some(link) = &mut self.active {
            link.watchdog = Watchdog::start(now, link.epr);
        }
    }

    /// Connection class statistics for a responder without the predefined set.
    #[must_use]
    pub const fn instance_stats(&self) -> crate::InstanceStats {
        if self.is_open() {
            crate::InstanceStats {
                max: UCMM_INSTANCE,
                count: 1,
            }
        } else {
            crate::InstanceStats { max: 0, count: 0 }
        }
    }

    /// Handles Connection Object (`0x05`) Instance `0` class attributes `1..=3` (CIP Vol. 1 Ed. 3.37 §3-4.2).
    ///
    /// Intended for a standalone UCMM responder without a predefined connection set.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the path does not address `0x05/0`, the
    /// service or attribute is unsupported, or `out` is too small.
    pub fn class_object(&self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
        if req.path.class != class_id::CONNECTION {
            return Err(CipError::PathDestinationUnknown);
        }
        if req.path.instance != 0 {
            return Err(CipError::ObjectDoesNotExist);
        }
        let stats = self.instance_stats();
        dispatch_class_object(
            crate::classes::CONNECTION.revision,
            stats.max,
            stats.count,
            req,
            out,
        )
    }

    /// Handles CIP Connection Object (`0x05`) requests for Instance `0` and [`UCMM_INSTANCE`].
    ///
    /// `body_capacity` is reported in Attributes `7` (`produced_connection_size`)
    /// and `8` (`consumed_connection_size`) to match the caller's explicit buffer capacity.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the class, instance, service, attribute,
    /// payload, or output buffer capacity is invalid.
    pub fn object(
        &mut self,
        local: MacId,
        body_capacity: u16,
        req: Request<'_>,
        out: &mut [u8],
        now: u64,
    ) -> Result<usize, CipError> {
        if req.path.class != class_id::CONNECTION {
            return Err(CipError::PathDestinationUnknown);
        }
        if req.path.instance == 0 {
            return self.class_object(req, out);
        }
        if req.path.instance != UCMM_INSTANCE {
            return Err(CipError::ObjectDoesNotExist);
        }
        let link = self.active.as_mut().ok_or(CipError::ObjectDoesNotExist)?;
        match req.service {
            service::DELETE => {
                if req.path.attribute.is_some() {
                    return Err(CipError::PathSegmentError);
                }
                if !req.data.is_empty() {
                    return Err(CipError::TooMuchData);
                }
                self.close(now);
                Ok(0)
            }
            service::GET_ATTRIBUTE_SINGLE => {
                let (produced_id, consumed_id) =
                    link.port_ids(local).ok_or(CipError::ResourceUnavailable)?;
                let view = ExplicitConnectionView {
                    state: link.watchdog.state(),
                    produced_id,
                    consumed_id,
                    initial_comm_char: match link.ids.group {
                        ExplicitGroup::One => connection::INIT_COMM_GROUP1,
                        ExplicitGroup::Two => connection::INIT_COMM_GROUP2,
                        ExplicitGroup::Three => connection::INIT_COMM_GROUP3,
                    },
                    produced_size: body_capacity,
                    consumed_size: body_capacity,
                    expected_packet_rate: link.epr,
                    timeout_action: link.timeout_action,
                };
                read_explicit_connection_attr(&view, req, out)
            }
            service::SET_ATTRIBUTE_SINGLE => {
                let (written, change) = parse_explicit_connection_set(req, out)?;
                match change {
                    ExplicitConnectionWrite::ExpectedPacketRate(epr) => {
                        link.epr = epr;
                        // A Set arriving through another port is not Receive_Data
                        // on this connection (Vol. 1 Table 3-4.28, note 1).
                        if link.watchdog.state() == ConnectionState::Established {
                            link.watchdog = Watchdog::start(now, epr);
                        }
                    }
                    ExplicitConnectionWrite::WatchdogTimeoutAction(action) => {
                        link.timeout_action = action;
                    }
                }
                Ok(written)
            }
            _ => Err(CipError::ServiceNotSupported),
        }
    }
}

impl Default for UcmmResponder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiated_identifiers_match_connection_attributes_and_connected_routes() {
        // Vol. 3 Ed. 1.16 §§2-2, 2-7.2.1 and 2-7.2.2. Groups 1 and 3
        // preserve the requested client ID. Group 2 assigns both IDs.
        let local = MacId::new(7).unwrap();
        let peer = MacId::new(3).unwrap();
        for (selector, assigned, consumed, produced, header, initial) in [
            (0x0f, 0x00, 0x3c3u16, 0x007u16, 7, 0x00),
            (0x1f, 0x10, 0x439, 0x438, 3, 0x21),
            (0x34, 0x00, 0x703, 0x607, 7, 0x33),
        ] {
            let mut server = UcmmResponder::new();
            let mut out = [0; 4];
            server
                .management_for(local, peer, service::UCMM_OPEN, &[0, selector], &mut out, 0)
                .unwrap();
            assert_eq!(out, [0, assigned, 6, 0]);
            for (attr, id) in [(4, produced), (5, consumed)] {
                let get = Request::get_attribute(class_id::CONNECTION, UCMM_INSTANCE, attr);
                assert_eq!(server.object(local, 64, get, &mut out, 1), Ok(2));
                assert_eq!(&out[..2], &id.to_le_bytes());
            }
            // Vol. 3 tables 3-2.3 and 3-2.4. Group 2 produces using the
            // source address but consumes messages using the destination.
            for (attr, bytes) in [
                (1, &[3][..]),
                (2, &[0]),
                (3, &[0x83]),
                (6, &[initial]),
                (7, &[64, 0]),
                (8, &[64, 0]),
                (9, &[0xc4, 0x09]),
                (12, &[1]),
                (13, &[0, 0]),
                (14, &[]),
                (15, &[0, 0]),
                (16, &[]),
                (17, &[0, 0]),
            ] {
                let get = Request::get_attribute(class_id::CONNECTION, UCMM_INSTANCE, attr);
                assert_eq!(server.object(local, 64, get, &mut out, 1), Ok(bytes.len()));
                assert_eq!(&out[..bytes.len()], bytes, "connection attribute {attr}");
            }
            let incoming = CanFrame::from_raw(consumed, &[header, 0x0e, 1, 1, 1]).unwrap();
            let route = server.connected_route(local, &incoming, header).unwrap();
            assert_eq!(route.route.id().raw(), produced);
        }
    }

    #[test]
    fn instance_zero_tracks_ucmm_connection_open_and_close() {
        let mut ucmm = UcmmResponder::new();
        let mac = MacId::new(5).unwrap();
        let read_attr = |attribute| Request::get_attribute(5, 0, attribute);
        let mut out = [0u8; 4];
        assert_eq!(ucmm.object(mac, 64, read_attr(1), &mut out, 0), Ok(2));
        assert_eq!(&out[..2], &1u16.to_le_bytes());
        assert_eq!(ucmm.object(mac, 64, read_attr(2), &mut out, 0), Ok(2));
        assert_eq!(&out[..2], &0u16.to_le_bytes());
        assert_eq!(ucmm.object(mac, 64, read_attr(3), &mut out, 0), Ok(2));
        assert_eq!(&out[..2], &0u16.to_le_bytes());
        assert_eq!(
            ucmm.object(mac, 64, read_attr(4), &mut out, 0),
            Err(CipError::AttributeNotSupported)
        );

        let peer = MacId::new(0).unwrap();
        ucmm.management(peer, 0x4b, &[0, 0x30], &mut out, 10)
            .unwrap();
        assert_eq!(ucmm.class_object(read_attr(2), &mut out), Ok(2));
        assert_eq!(&out[..2], &UCMM_INSTANCE.to_le_bytes());
        assert_eq!(ucmm.class_object(read_attr(3), &mut out), Ok(2));
        assert_eq!(&out[..2], &1u16.to_le_bytes());

        // Attributes 7 and 8 report the caller-supplied explicit body capacity.
        let read_size = Request::get_attribute(5, UCMM_INSTANCE, 7);
        assert_eq!(ucmm.object(mac, 256, read_size, &mut out, 15), Ok(2));
        assert_eq!(&out[..2], &256u16.to_le_bytes());

        ucmm.close(20);
        assert_eq!(ucmm.class_object(read_attr(2), &mut out), Ok(2));
        assert_eq!(&out[..2], &0u16.to_le_bytes());
        assert_eq!(ucmm.class_object(read_attr(3), &mut out), Ok(2));
        assert_eq!(&out[..2], &0u16.to_le_bytes());

        let unsupported_set = Request::set_attribute(5, 0, 99, &[0]);
        assert_eq!(
            ucmm.class_object(unsupported_set, &mut out),
            Err(CipError::ServiceNotSupported)
        );
        let ro_set = Request::set_attribute(5, 0, 1, &[0]);
        assert_eq!(
            ucmm.class_object(ro_set, &mut out),
            Err(CipError::ServiceNotSupported)
        );
    }

    #[test]
    fn ucmm_body_formats_operators_and_try_from() {
        let mut combined = UcmmBodyFormats::EIGHT_EIGHT | UcmmBodyFormats::SIXTEEN_EIGHT;
        assert_eq!(combined.bits(), 0x09);
        combined |= UcmmBodyFormats::EIGHT_SIXTEEN;
        assert_eq!(combined.bits(), 0x0B);
        assert_eq!(UcmmBodyFormats::try_from(0x0B), Ok(combined));
        assert_eq!(UcmmBodyFormats::try_from(0), Err(InvalidUcmmBodyFormats(0)));
        assert_eq!(
            UcmmBodyFormats::try_from(0x10),
            Err(InvalidUcmmBodyFormats(0x10))
        );
        let mut buf = [0u8; 16];
        assert_eq!(
            crate::test_support::fmt_to_buf(&mut buf, format_args!("{combined:#04x}")),
            "0x0b"
        );
    }

    #[test]
    fn group2_open_conflict_returns_no_more_connections_or_identifiers_never_duplicate_open() {
        let mut ucmm = UcmmResponder::new();
        let peer = MacId::new(0).unwrap();
        let mut out = [0u8; 4];

        // Open a Group 2 dynamic explicit connection (group=2 -> selector nibble 1 -> 0x10).
        assert_eq!(ucmm.management(peer, 0x4b, &[0, 0x10], &mut out, 0), Ok(4));

        // Second Group 2 Open from the same peer must return NO_MORE_CONNECTIONS (0x02, 0x02),
        // never DUPLICATE_OPEN (0x02, 0x04).
        let err = ucmm
            .management(peer, 0x4b, &[0, 0x10], &mut out, 10)
            .unwrap_err();
        assert_eq!(
            err,
            CipError::ResourceUnavailable.with_additional(ucmm_status::NO_MORE_CONNECTIONS)
        );

        // Close and immediately reopen within cooldown -> NO_MORE_IDENTIFIERS (0x02, 0x03).
        ucmm.close(20);
        let cooldown_err = ucmm
            .management(peer, 0x4b, &[0, 0x10], &mut out, 25)
            .unwrap_err();
        assert_eq!(
            cooldown_err,
            CipError::ResourceUnavailable.with_additional(ucmm_status::NO_MORE_IDENTIFIERS)
        );

        // Meanwhile Group 3 duplicate open from the same peer/source ID still returns DUPLICATE_OPEN.
        let mut g3 = UcmmResponder::new();
        assert_eq!(g3.management(peer, 0x4b, &[0, 0x31], &mut out, 0), Ok(4));
        assert_eq!(
            g3.management(peer, 0x4b, &[0, 0x31], &mut out, 10),
            Err(CipError::ResourceUnavailable.with_additional(ucmm_status::DUPLICATE_OPEN))
        );
    }

    #[test]
    fn reserved_body_formats_rejected_with_invalid_parameter_while_cip_path_falls_back() {
        let peer = MacId::new(0).unwrap();
        let mut out = [0u8; 4];

        // Format 4 (CIP Path) still falls back to the lowest supported short format.
        let mut ucmm = UcmmResponder::new();
        assert_eq!(ucmm.management(peer, 0x4b, &[4, 0x30], &mut out, 0), Ok(4));
        assert_eq!(out[0], MessageBodyFormat::EightEight.as_u8());

        // Reserved formats 5..=0x0F must return InvalidParameter (0x20).
        for reserved in 5u8..=0x0f {
            let mut resp = UcmmResponder::new();
            assert_eq!(
                resp.management(peer, 0x4b, &[reserved, 0x30], &mut out, 0),
                Err(ExplicitError::from(CipError::InvalidParameter)),
                "reserved format {reserved} must be rejected"
            );
            assert!(!resp.is_open());
        }
    }
}
