//! DeviceNet Vol. 3 Ed. 1.16 §§2-7.2, 2-7.3 and 3-3. One dynamic explicit
//! connection with negotiated short-form addresses and a bounded source-ID pool.

use crate::objects::{GET, SET, read_only, write_value};
use crate::protocol::{additional_status, attr, can_id, class_id, connection, fragment, service};
use crate::{CanFrame, CipError, ExplicitError, ExplicitGroup, MacId, MessageBodyFormat, Request};

/// Connection Object instance owned by the UCMM server. IDs 1–5 are predefined.
pub const UCMM_INSTANCE: u16 = 6;
const DEFAULT_EPR_MS: u16 = connection::DEFAULT_EPR_MS;
const BODY_FORMAT_MASK: u8 = 0x0F;
const GROUP_SOURCE_ID_MASK: u8 = 0x0F;
const SCANNER_FIRST_ID: u8 = 4;
const SOURCE_ID_COUNT: usize = 5;
const SOURCE_ID_COUNT_U8: u8 = 5;
const DEFAULT_CONN_SIZE: u16 = 7;

#[derive(Debug)]
struct Connection {
    client: MacId,
    group: ExplicitGroup,
    client_id: u8,
    server_id: u8,
    format: MessageBodyFormat,
    epr: u16,
    timeout_action: u8,
    deadline: Option<u64>,
}

impl Connection {
    fn port_ids(&self, local: MacId) -> (u16, u16) {
        let client = self.client;
        let produced = self
            .group
            .identifier(local, local, self.server_id)
            .expect("allocated source ID");
        let consumed = self
            .group
            .identifier(client, local, self.client_id)
            .expect("negotiated source ID");
        (produced, consumed)
    }
    fn touch(&mut self, now: u64) {
        self.deadline = (self.epr != 0)
            .then(|| now.saturating_add(connection::WATCHDOG_MULTIPLIER * u64::from(self.epr)));
    }
}

/// Server-side dynamic explicit connection and source identifier reservations.
#[derive(Debug)]
pub struct UcmmResponder {
    scanner: bool,
    active: Option<Connection>,
    reusable_at: [u64; SOURCE_ID_COUNT],
    formats: u8,
}

impl UcmmResponder {
    /// Returns `true` if a dynamic UCMM explicit connection is currently open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.active.is_some()
    }

    /// Selects supported short explicit body formats before opening a connection.
    ///
    /// Bits `0..=3` of `mask` correspond to the four [`MessageBodyFormat`] codes
    /// in DeviceNet Vol. 3 Ed. 1.16, Table 2-7.4.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidParameter`] if `mask` is zero or sets bits
    /// outside `0..=3`, or [`CipError::ObjectStateConflict`] if a connection is
    /// already open.
    pub fn set_body_formats(&mut self, mask: u8) -> Result<(), CipError> {
        if mask == 0 || mask & !BODY_FORMAT_MASK != 0 {
            return Err(CipError::InvalidParameter);
        }
        if self.is_open() {
            return Err(CipError::ObjectStateConflict);
        }
        self.formats = mask;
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
            .is_some_and(|connection| connection.group == ExplicitGroup::Two)
    }

    /// Creates a device UCMM responder supporting Groups 1, 2, and 3 with format `0` (`8/8`).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            scanner: false,
            active: None,
            reusable_at: [0; SOURCE_ID_COUNT],
            formats: 1 << (MessageBodyFormat::EightEight as u8),
        }
    }

    /// Creates a scanner UCMM responder reserving Group 3 producer ID `4` for local explicit traffic.
    #[must_use]
    pub const fn for_scanner() -> Self {
        Self {
            scanner: true,
            ..Self::new()
        }
    }

    /// Closes the active dynamic connection and starts the identifier reuse cooldown.
    pub fn close(&mut self, now: u64) {
        if let Some(connection) = self.active.take() {
            // Delay reuse of this produced identifier by one watchdog interval (§3-3).
            self.reusable_at[usize::from(connection.server_id)] =
                now.saturating_add(connection::WATCHDOG_MULTIPLIER * u64::from(connection.epr));
            if connection.group == ExplicitGroup::Two {
                self.reusable_at[usize::from(connection.client_id)] =
                    self.reusable_at[usize::from(connection.server_id)];
            }
        }
    }

    /// Expires the active dynamic connection if its watchdog deadline has elapsed.
    pub fn on_time(&mut self, now: u64) {
        if let Some(deadline) = self.next_deadline()
            && deadline <= now
        {
            self.close(deadline);
        }
    }

    /// Returns the watchdog expiration deadline in milliseconds, if armed.
    #[must_use]
    pub fn next_deadline(&self) -> Option<u64> {
        self.active
            .as_ref()
            .and_then(|connection| connection.deadline)
    }

    /// Processes a UCMM Open (`0x4B`) or Close (`0x4C`) management request payload.
    ///
    /// The caller validates the incoming CAN port, direction, destination MAC, and
    /// transmit capacity before calling. On success, writes reply bytes into `out`
    /// and returns the byte count written.
    ///
    /// # Errors
    ///
    /// Returns an [`ExplicitError`] when the peer MAC, service, argument length,
    /// requested group/source ID, resource availability, or reply buffer capacity
    /// rejects the management request.
    pub fn management(
        &mut self,
        peer: u8,
        service: u8,
        args: &[u8],
        now: u64,
        out: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let peer = MacId::new(peer).ok_or(ExplicitError::Standard(CipError::InvalidParameter))?;
        if !matches!(service, service::UCMM_OPEN | service::UCMM_CLOSE) {
            return Err(ExplicitError::Standard(CipError::ServiceNotSupported));
        }
        let [first, second] = *args else {
            let err = if args.len() < 2 {
                CipError::NotEnoughData
            } else {
                CipError::TooMuchData
            };
            return Err(ExplicitError::Standard(err));
        };
        if service == service::UCMM_CLOSE {
            if u16::from_le_bytes([first, second]) != UCMM_INSTANCE || self.active.is_none() {
                return Err(ExplicitError::Standard(CipError::ObjectDoesNotExist));
            }
            self.close(now);
            return Ok(0);
        }

        self.open_connection(peer, first, second, now, out)
    }

    fn open_connection(
        &mut self,
        peer: MacId,
        first: u8,
        second: u8,
        now: u64,
        out: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let group = ExplicitGroup::from_select(second >> can_id::UCMM_GROUP_SHIFT).ok_or(
            ExplicitError::with_additional(
                CipError::InvalidParameter,
                additional_status::INVALID_BODY_FORMAT,
            ),
        )?;
        if self.scanner && group != ExplicitGroup::Three {
            return Err(ExplicitError::with_additional(
                CipError::ResourceUnavailable,
                additional_status::UNSPECIFIED,
            ));
        }
        let requested_id = second & GROUP_SOURCE_ID_MASK;
        if group != ExplicitGroup::Two && requested_id > group.max_id() {
            return Err(ExplicitError::with_additional(
                CipError::InvalidParameter,
                additional_status::INVALID_PORT,
            ));
        }
        if let Some(existing) = &self.active {
            if existing.client == peer
                && existing.group == group
                && (group == ExplicitGroup::Two || existing.client_id == requested_id)
            {
                return Err(ExplicitError::with_additional(
                    CipError::ResourceUnavailable,
                    additional_status::COOLDOWN,
                ));
            }
            return Err(ExplicitError::with_additional(
                CipError::ResourceUnavailable,
                additional_status::ALREADY_ALLOCATED,
            ));
        }
        // Reserve Group 2 identifiers 2..7 for the predefined ports. The two
        // remaining identifiers form one dynamic bidirectional link.
        let (server_id, client_id) = if group == ExplicitGroup::Two {
            if self.reusable_at[..2].iter().any(|&at| at > now) {
                return Err(ExplicitError::with_additional(
                    CipError::ResourceUnavailable,
                    additional_status::NO_MORE_IDENTIFIERS,
                ));
            }
            (0, 1)
        } else {
            let first_id = if self.scanner { SCANNER_FIRST_ID } else { 0 };
            let available = (first_id..SOURCE_ID_COUNT_U8)
                .find(|&id| self.reusable_at[usize::from(id)] <= now)
                .ok_or(ExplicitError::with_additional(
                    CipError::ResourceUnavailable,
                    additional_status::NO_MORE_IDENTIFIERS,
                ))?;
            (available, requested_id)
        };
        // Vol. 3 Table 2-7.4. Accept a supported preference, or offer the lowest
        // supported short format, including when the client requests a CIP path.
        let format = MessageBodyFormat::decode_nibble(first)
            .filter(|fmt| self.formats & (1 << fmt.as_u8()) != 0)
            .or_else(|| {
                let lowest = u8::try_from(self.formats.trailing_zeros()).unwrap_or(0);
                MessageBodyFormat::decode_nibble(lowest)
            })
            .unwrap_or_default();
        let [lo, hi] = UCMM_INSTANCE.to_le_bytes();
        let ids = if group == ExplicitGroup::Two {
            (client_id << can_id::UCMM_GROUP_SHIFT) | server_id
        } else {
            server_id
        };
        write_value(out, &[format.as_u8(), ids, lo, hi])?;
        self.active = Some(Connection {
            client: peer,
            group,
            client_id,
            server_id,
            format,
            epr: DEFAULT_EPR_MS,
            timeout_action: connection::WTA_AUTO_DELETE,
            deadline: Some(
                now.saturating_add(connection::WATCHDOG_MULTIPLIER * u64::from(DEFAULT_EPR_MS)),
            ),
        });
        Ok(4)
    }

    /// Matches a received frame and explicit header against the active dynamic connection.
    ///
    /// Returns `Some((reply_can_id, reply_header))` when `frame` and `header`
    /// belong to the open connection, allowing fragmented transfers to recheck
    /// their saved return route.
    #[must_use]
    pub fn connected_route(&self, local: MacId, frame: &CanFrame, header: u8) -> Option<(u16, u8)> {
        let connection = self.active.as_ref()?;
        let (produced, consumed) = connection.port_ids(local);
        let client = connection.client;
        if frame.id() != consumed
            || (header & can_id::MAC_MASK) != connection.group.request_mac(client, local).get()
        {
            return None;
        }
        Some((produced, header & fragment::EXPLICIT_XID_BIT | client.get()))
    }

    /// Refreshes the open dynamic connection's inactivity watchdog timer.
    pub fn touch(&mut self, now: u64) {
        if let Some(link) = &mut self.active {
            link.touch(now);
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
        if !matches!(req.service, GET | SET) {
            return Err(CipError::ServiceNotSupported);
        }
        let value = match req.path.attribute {
            Some(attr::CLASS_REVISION) => 1,
            Some(attr::CLASS_MAX_INSTANCE) => {
                if self.is_open() {
                    UCMM_INSTANCE
                } else {
                    0
                }
            }
            Some(attr::CLASS_NUM_INSTANCES) => u16::from(self.is_open()),
            _ => return Err(CipError::AttributeNotSupported),
        };
        read_only(req)?;
        write_value(out, &value.to_le_bytes())
    }

    /// Handles CIP Connection Object (`0x05`) requests for Instance 0 and [`UCMM_INSTANCE`].
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the class, instance, service, attribute,
    /// payload, or output buffer capacity is invalid.
    pub fn object(
        &mut self,
        local: MacId,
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
        if self.active.is_none() {
            return Err(CipError::ObjectDoesNotExist);
        }
        if req.service == service::DELETE {
            // Delete the connection instance (Vol. 1 §3-4).
            if !req.data.is_empty() {
                return Err(CipError::TooMuchData);
            }
            self.close(now);
            return Ok(0);
        }
        let link = self.active.as_mut().ok_or(CipError::ObjectDoesNotExist)?;
        match req.service {
            GET => get_instance_attr(link, local, req, out),
            SET => set_instance_attr(link, req, out, now),
            _ => Err(CipError::ServiceNotSupported),
        }
    }
}

fn get_instance_attr(
    link: &Connection,
    local: MacId,
    req: Request<'_>,
    out: &mut [u8],
) -> Result<usize, CipError> {
    let attr = req.path.attribute.ok_or(CipError::NotEnoughData)?;
    if !req.data.is_empty() {
        return Err(CipError::TooMuchData);
    }
    match attr {
        attr::connection::STATE => write_value(out, &[connection::State::Established as u8]),
        attr::connection::INSTANCE_TYPE => write_value(out, &[connection::TYPE_EXPLICIT]),
        attr::connection::TRANSPORT_CLASS_TRIGGER => {
            write_value(out, &[connection::TRANSPORT_EXPLICIT_SERVER])
        }
        attr::connection::PRODUCED_CONN_ID => {
            write_value(out, &link.port_ids(local).0.to_le_bytes())
        }
        attr::connection::CONSUMED_CONN_ID => {
            write_value(out, &link.port_ids(local).1.to_le_bytes())
        }
        attr::connection::INITIAL_COMM_CHAR => write_value(
            out,
            &[match link.group {
                ExplicitGroup::One => connection::INIT_COMM_GROUP1,
                ExplicitGroup::Two => connection::INIT_COMM_GROUP2,
                ExplicitGroup::Three => connection::INIT_COMM_GROUP3,
            }],
        ),
        attr::connection::PRODUCED_CONN_SIZE | attr::connection::CONSUMED_CONN_SIZE => {
            write_value(out, &DEFAULT_CONN_SIZE.to_le_bytes())
        }
        attr::connection::EXPECTED_PACKET_RATE => write_value(out, &link.epr.to_le_bytes()),
        attr::connection::WATCHDOG_TIMEOUT_ACTION => write_value(out, &[link.timeout_action]),
        attr::connection::PRODUCED_CONN_PATH_LEN
        | attr::connection::CONSUMED_CONN_PATH_LEN
        | attr::connection::PRODUCED_INHIBIT_TIME => write_value(out, &0u16.to_le_bytes()),
        attr::connection::PRODUCED_CONN_PATH | attr::connection::CONSUMED_CONN_PATH => Ok(0),
        _ => Err(CipError::AttributeNotSupported),
    }
}

fn set_instance_attr(
    link: &mut Connection,
    req: Request<'_>,
    out: &mut [u8],
    now: u64,
) -> Result<usize, CipError> {
    match req.path.attribute.ok_or(CipError::NotEnoughData)? {
        attr::connection::EXPECTED_PACKET_RATE => {
            let [lo, hi] = *req.data else {
                return Err(if req.data.len() < 2 {
                    CipError::NotEnoughData
                } else {
                    CipError::TooMuchData
                });
            };
            let length = write_value(out, req.data)?;
            link.epr = u16::from_le_bytes([lo, hi]);
            link.touch(now);
            Ok(length)
        }
        attr::connection::WATCHDOG_TIMEOUT_ACTION => {
            let [action] = *req.data else {
                return Err(if req.data.is_empty() {
                    CipError::NotEnoughData
                } else {
                    CipError::TooMuchData
                });
            };
            if !matches!(
                action,
                connection::WTA_AUTO_DELETE | connection::WTA_DEFERRED_DELETE
            ) {
                return Err(CipError::InvalidAttributeValue);
            }
            link.timeout_action = action;
            Ok(0)
        }
        attr::connection::STATE..=attr::connection::CONSUMED_CONN_SIZE
        | attr::connection::PRODUCED_CONN_PATH_LEN..=attr::connection::PRODUCED_INHIBIT_TIME => {
            Err(CipError::AttributeNotSettable)
        }
        _ => Err(CipError::AttributeNotSupported),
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
    use crate::ObjectPath;

    #[test]
    fn instance_zero_tracks_ucmm_connection_open_and_close() {
        let mut ucmm = UcmmResponder::new();
        let mac = MacId::new(5).unwrap();
        let read_attr = |attribute| Request {
            service: GET,
            path: ObjectPath {
                class: 5,
                instance: 0,
                attribute: Some(attribute),
            },
            data: &[],
        };
        let mut out = [0u8; 4];
        assert_eq!(ucmm.object(mac, read_attr(1), &mut out, 0), Ok(2));
        assert_eq!(&out[..2], &1u16.to_le_bytes());
        assert_eq!(ucmm.object(mac, read_attr(2), &mut out, 0), Ok(2));
        assert_eq!(&out[..2], &0u16.to_le_bytes());
        assert_eq!(ucmm.object(mac, read_attr(3), &mut out, 0), Ok(2));
        assert_eq!(&out[..2], &0u16.to_le_bytes());
        assert_eq!(
            ucmm.object(mac, read_attr(4), &mut out, 0),
            Err(CipError::AttributeNotSupported)
        );

        ucmm.management(0, 0x4b, &[0, 0x30], 10, &mut out).unwrap();
        assert_eq!(ucmm.class_object(read_attr(2), &mut out), Ok(2));
        assert_eq!(&out[..2], &UCMM_INSTANCE.to_le_bytes());
        assert_eq!(ucmm.class_object(read_attr(3), &mut out), Ok(2));
        assert_eq!(&out[..2], &1u16.to_le_bytes());

        ucmm.close(20);
        assert_eq!(ucmm.class_object(read_attr(2), &mut out), Ok(2));
        assert_eq!(&out[..2], &0u16.to_le_bytes());
        assert_eq!(ucmm.class_object(read_attr(3), &mut out), Ok(2));
        assert_eq!(&out[..2], &0u16.to_le_bytes());

        let unsupported_set = Request {
            service: SET,
            path: ObjectPath {
                class: 5,
                instance: 0,
                attribute: Some(99),
            },
            data: &[0],
        };
        assert_eq!(
            ucmm.class_object(unsupported_set, &mut out),
            Err(CipError::AttributeNotSupported)
        );
        let ro_set = Request {
            service: SET,
            path: ObjectPath {
                class: 5,
                instance: 0,
                attribute: Some(1),
            },
            data: &[0],
        };
        assert_eq!(
            ucmm.class_object(ro_set, &mut out),
            Err(CipError::AttributeNotSettable)
        );
    }
}
