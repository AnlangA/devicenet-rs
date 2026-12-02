//! DeviceNet Vol. 3 Ed. 1.16 §§2-7.2, 2-7.3 and 3-3. One dynamic explicit
//! connection with negotiated short-form addresses and a bounded source-ID pool.

use crate::objects::{GET, SET, read_only, write_value};
use crate::{CanFrame, CipError, ExplicitGroup, MacId, Request};

/// Connection Object instance owned by the UCMM server. IDs 1–5 are predefined.
pub const UCMM_INSTANCE: u16 = 6;
const DEFAULT_EPR_MS: u16 = 2_500;

struct Connection {
    client: MacId,
    group: ExplicitGroup,
    client_id: u8,
    server_id: u8,
    format: u8,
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
        self.deadline = (self.epr != 0).then(|| now.saturating_add(4 * u64::from(self.epr)));
    }
}

/// Server-side dynamic explicit connection and source identifier reservations.
pub struct UcmmResponder {
    scanner: bool,
    active: Option<Connection>,
    reusable_at: [u64; 5],
    formats: u8,
}

impl UcmmResponder {
    pub fn is_open(&self) -> bool {
        self.active.is_some()
    }

    /// Select supported short body formats before opening a connection. Bits
    /// 0–3 correspond to the four formats in DeviceNet Table 2-7.4.
    pub fn set_body_formats(&mut self, mask: u8) -> Result<(), CipError> {
        if mask == 0 || mask & !0x0f != 0 {
            return Err(CipError::InvalidParameter);
        }
        if self.is_open() {
            return Err(CipError::ObjectStateConflict);
        }
        self.formats = mask;
        Ok(())
    }

    /// Negotiated short format of the open connection, or zero when closed.
    pub fn body_format(&self) -> u8 {
        self.active.as_ref().map_or(0, |link| link.format)
    }

    pub fn dynamic_group2_in_use(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|connection| connection.group == ExplicitGroup::Two)
    }

    /// Create a device server supporting Groups 1, 2 and 3, with short format 0.
    pub const fn new() -> Self {
        Self {
            scanner: false,
            active: None,
            reusable_at: [0; 5],
            formats: 1,
        }
    }

    /// Reserve Group 3 producer ID 4 for the scanner’s local explicit server.
    pub const fn for_scanner() -> Self {
        Self {
            scanner: true,
            ..Self::new()
        }
    }

    pub fn close(&mut self, now: u64) {
        if let Some(connection) = self.active.take() {
            // Delay reuse of this produced identifier by one watchdog interval (§3-3).
            self.reusable_at[usize::from(connection.server_id)] =
                now.saturating_add(4 * u64::from(connection.epr));
            if connection.group == ExplicitGroup::Two {
                self.reusable_at[usize::from(connection.client_id)] =
                    self.reusable_at[usize::from(connection.server_id)];
            }
        }
    }

    pub fn on_time(&mut self, now: u64) {
        if let Some(deadline) = self.next_deadline()
            && deadline <= now
        {
            self.close(deadline);
        }
    }

    pub fn next_deadline(&self) -> Option<u64> {
        self.active
            .as_ref()
            .and_then(|connection| connection.deadline)
    }

    /// Process the service and payload following the unconnected message header.
    /// The caller checks the incoming port, direction, destination and transmit
    /// capacity. Returns success data or the DeviceNet general and additional codes.
    pub fn management(
        &mut self,
        peer: u8,
        service: u8,
        args: &[u8],
        now: u64,
        out: &mut [u8],
    ) -> Result<usize, (u8, u8)> {
        let peer = MacId::new(peer).ok_or((0x20, 0xff))?;
        if !matches!(service, 0x4b | 0x4c) {
            return Err((0x08, 0xff));
        }
        let [first, second] = *args else {
            return Err((if args.len() < 2 { 0x13 } else { 0x15 }, 0xff));
        };
        if service == 0x4c {
            if u16::from_le_bytes([first, second]) != UCMM_INSTANCE || self.active.is_none() {
                return Err((0x16, 0xff));
            }
            self.close(now);
            return Ok(0);
        }

        let group = ExplicitGroup::from_select(second >> 4).ok_or((0x20, 1))?;
        if self.scanner && group != ExplicitGroup::Three {
            return Err((0x02, 1));
        }
        let requested_id = second & 0x0f;
        if group != ExplicitGroup::Two && requested_id > group.max_id() {
            return Err((0x20, 2));
        }
        if let Some(existing) = &self.active {
            if existing.client == peer
                && existing.group == group
                && (group == ExplicitGroup::Two || existing.client_id == requested_id)
            {
                return Err((0x02, 4));
            }
            return Err((0x02, 2));
        }
        // Reserve Group 2 identifiers 2..7 for the predefined ports. The two
        // remaining identifiers form one dynamic bidirectional link.
        let (server_id, client_id) = if group == ExplicitGroup::Two {
            if self.reusable_at[..2].iter().any(|&at| at > now) {
                return Err((0x02, 3));
            }
            (0, 1)
        } else {
            let first = if self.scanner { 4 } else { 0 };
            let available = (first..self.reusable_at.len())
                .find(|&id| self.reusable_at[id] <= now)
                .ok_or((0x02, 3))?;
            (available as u8, requested_id)
        };
        // Vol. 3 Table 2-7.4. Accept a supported preference, or offer the lowest
        // supported short format, including when the client requests a CIP path.
        let requested_format = first & 0x0f;
        let format = if requested_format < 4 && self.formats & (1 << requested_format) != 0 {
            requested_format
        } else {
            self.formats.trailing_zeros() as u8
        };
        let [lo, hi] = UCMM_INSTANCE.to_le_bytes();
        let ids = if group == ExplicitGroup::Two {
            (client_id << 4) | server_id
        } else {
            server_id
        };
        write_value(out, &[format, ids, lo, hi]).map_err(|error| (error.code(), 0xff))?;
        self.active = Some(Connection {
            client: peer,
            group,
            client_id,
            server_id,
            format,
            epr: DEFAULT_EPR_MS,
            timeout_action: 1,
            deadline: Some(now.saturating_add(4 * u64::from(DEFAULT_EPR_MS))),
        });
        Ok(4)
    }

    /// Match the CAN identifier and given request header, returning the response
    /// port and header. A fragment transaction can recheck its saved route this way.
    pub fn connected_route(&self, local: MacId, frame: &CanFrame, header: u8) -> Option<(u16, u8)> {
        let connection = self.active.as_ref()?;
        let (produced, consumed) = connection.port_ids(local);
        let client = connection.client;
        if frame.id() != consumed
            || (header & 0x3f) != connection.group.request_mac(client, local).get()
        {
            return None;
        }
        Some((produced, header & 0x40 | client.get()))
    }

    pub fn touch(&mut self, now: u64) {
        if let Some(link) = &mut self.active {
            link.touch(now);
        }
    }

    /// Connection Object (Class 0x05) Instance 0 class attributes 1..=3 for a
    /// standalone UCMM responder (CIP Vol. 1 Ed. 3.37 §3-4.2).
    pub fn class_object(&self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
        if req.path.class != 5 {
            return Err(CipError::PathDestinationUnknown);
        }
        if req.path.instance != 0 {
            return Err(CipError::ObjectDoesNotExist);
        }
        read_only(req)?;
        let value = match req.path.attribute {
            Some(1) => 1,
            Some(2) => {
                if self.is_open() {
                    UCMM_INSTANCE
                } else {
                    0
                }
            }
            Some(3) => u16::from(self.is_open()),
            _ => return Err(CipError::AttributeNotSupported),
        };
        write_value(out, &value.to_le_bytes())
    }

    pub fn object(
        &mut self,
        local: MacId,
        req: Request<'_>,
        out: &mut [u8],
        now: u64,
    ) -> Result<usize, CipError> {
        if req.path.class != 5 {
            return Err(CipError::PathDestinationUnknown);
        }
        if req.path.instance == 0 {
            return self.class_object(req, out);
        }
        if req.path.instance != UCMM_INSTANCE {
            return Err(CipError::ObjectDoesNotExist);
        }
        let link = self.active.as_mut().ok_or(CipError::ObjectDoesNotExist)?;
        if req.service == 0x09 {
            // Delete the connection instance (Vol. 1 §3-4).
            if !req.data.is_empty() {
                return Err(CipError::TooMuchData);
            }
            self.close(now);
            return Ok(0);
        }
        match req.service {
            GET => {
                let attr = req.path.attribute.ok_or(CipError::NotEnoughData)?;
                if !req.data.is_empty() {
                    return Err(CipError::TooMuchData);
                }
                match attr {
                    1 => write_value(out, &[3]), // Established
                    2 => write_value(out, &[0]), // Explicit
                    3 => write_value(out, &[0x83]),
                    4 => write_value(out, &link.port_ids(local).0.to_le_bytes()),
                    5 => write_value(out, &link.port_ids(local).1.to_le_bytes()),
                    6 => write_value(
                        out,
                        &[match link.group {
                            ExplicitGroup::One => 0x00,
                            ExplicitGroup::Two => 0x21,
                            ExplicitGroup::Three => 0x33,
                        }],
                    ),
                    7 | 8 => write_value(out, &7u16.to_le_bytes()),
                    9 => write_value(out, &link.epr.to_le_bytes()),
                    12 => write_value(out, &[link.timeout_action]),
                    13 | 15 | 17 => write_value(out, &0u16.to_le_bytes()),
                    14 | 16 => Ok(0),
                    _ => Err(CipError::AttributeNotSupported),
                }
            }
            SET => match req.path.attribute.ok_or(CipError::NotEnoughData)? {
                9 => {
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
                12 => {
                    let [action] = *req.data else {
                        return Err(if req.data.is_empty() {
                            CipError::NotEnoughData
                        } else {
                            CipError::TooMuchData
                        });
                    };
                    if !matches!(action, 1 | 3) {
                        return Err(CipError::InvalidAttributeValue);
                    }
                    link.timeout_action = action;
                    Ok(0)
                }
                1..=8 | 13..=17 => Err(CipError::AttributeNotSettable),
                _ => Err(CipError::AttributeNotSupported),
            },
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
    }
}
