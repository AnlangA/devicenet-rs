//! Short explicit message body formats and UCMM message group selectors
//! (`DeviceNet` Vol. 3 Ed. 1.16 §§2-7.2, 2-7.3).

use crate::protocol::{can_id, service};
use crate::{CanId, CipError, MacId, ObjectPath, Request};
use core::error::Error;
use core::fmt;

const FORMAT_NIBBLE_MASK: u8 = 0x0F;

/// Error returned when converting an unrecognized byte into a [`MessageBodyFormat`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidMessageBodyFormat(u8);

impl InvalidMessageBodyFormat {
    /// Returns the rejected raw format byte outside `0..=3`.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidMessageBodyFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid explicit message body format 0x{:02x}", self.0)
    }
}

impl Error for InvalidMessageBodyFormat {}

/// Short explicit message body format selector (`DeviceNet` Vol. 3 Ed. 1.16, Table 2-7.4).
///
/// Selects the byte width of the Class ID and Instance ID fields in `DeviceNet`
/// explicit message bodies.
///
/// # Examples
///
/// ```
/// use devicenet_core::{CipError, MessageBodyFormat, ObjectPath, Request};
/// use devicenet_core::protocol::service;
///
/// # fn main() -> Result<(), CipError> {
/// let fmt = MessageBodyFormat::EightSixteen;
/// let req = Request::get_attribute(0x04, 0x0102, 3);
/// let mut wire = [0u8; 8];
/// let len = fmt.encode_request(req, &mut wire)?;
/// assert_eq!(&wire[..len], &[0x0E, 0x04, 0x02, 0x01, 0x03]);
/// assert_eq!(fmt.decode_request(&wire[..len])?, req);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum MessageBodyFormat {
    /// 8-bit Class ID and 8-bit Instance ID (`0`).
    #[default]
    EightEight = 0,
    /// 8-bit Class ID and 16-bit little-endian Instance ID (`1`).
    EightSixteen = 1,
    /// 16-bit little-endian Class ID and 16-bit little-endian Instance ID (`2`).
    SixteenSixteen = 2,
    /// 16-bit little-endian Class ID and 8-bit Instance ID (`3`).
    SixteenEight = 3,
}

impl MessageBodyFormat {
    /// Decodes an exact wire format selector (`0..=3`), rejecting non-zero upper bits.
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::EightEight),
            1 => Some(Self::EightSixteen),
            2 => Some(Self::SixteenSixteen),
            3 => Some(Self::SixteenEight),
            _ => None,
        }
    }

    /// Decodes the low nibble of `byte`, ignoring the reserved high nibble (Vol. 3 §3-5.1.4).
    #[must_use]
    pub const fn decode_nibble(byte: u8) -> Option<Self> {
        Self::from_u8(byte & FORMAT_NIBBLE_MASK)
    }

    /// Returns the 2-bit wire format selector (`0..=3`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Encodes the service byte, short explicit path, and service arguments into `out`.
    ///
    /// Returns the message body length, excluding the CAN explicit header and
    /// any fragmentation control bytes. The attribute ID on Single services
    /// occupies one byte even when both class and instance occupy two.
    /// All validation precedes the write, so an error leaves `out` untouched.
    ///
    /// # Examples
    ///
    /// ```
    /// use devicenet_core::{CipError, MessageBodyFormat, Request};
    ///
    /// let format = MessageBodyFormat::SixteenSixteen;
    /// let mut bytes = [0xaa; 8];
    /// let req = Request::get_attribute(0x300, 0x123, 0x900);
    /// assert_eq!(format.encode_request(req, &mut bytes), Err(CipError::PathSegmentError));
    /// assert_eq!(bytes, [0xaa; 8]);
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidParameter`] for reply service codes, missing
    /// attributes on Get/Set Single, or unexpected attributes on other services,
    /// [`CipError::PathSegmentError`] if a class, instance, or attribute exceeds
    /// this format's field width, or [`CipError::ReplyDataTooLarge`] if `out`
    /// is too small.
    pub fn encode_request(self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
        let is_single_attr = matches!(
            req.service,
            service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE
        );
        if req.service & service::REPLY_BIT != 0 || is_single_attr != req.path.attribute.is_some() {
            return Err(CipError::InvalidParameter);
        }
        let [class_lo, class_hi] = req.path.class.to_le_bytes();
        let [inst_lo, inst_hi] = req.path.instance.to_le_bytes();
        let prefix: &[u8] = match self {
            Self::EightEight if class_hi == 0 && inst_hi == 0 => &[req.service, class_lo, inst_lo],
            Self::EightSixteen if class_hi == 0 => &[req.service, class_lo, inst_lo, inst_hi],
            Self::SixteenSixteen => &[req.service, class_lo, class_hi, inst_lo, inst_hi],
            Self::SixteenEight if inst_hi == 0 => &[req.service, class_lo, class_hi, inst_lo],
            _ => return Err(CipError::PathSegmentError),
        };
        let attribute = req
            .path
            .attribute
            .map(u8::try_from)
            .transpose()
            .map_err(|_out_of_range| CipError::PathSegmentError)?;
        let attribute = attribute.as_slice();
        let len = prefix.len() + attribute.len() + req.data.len();
        let dest = out.get_mut(..len).ok_or(CipError::ReplyDataTooLarge)?;
        let (head, rest) = dest.split_at_mut(prefix.len());
        let (attr, data) = rest.split_at_mut(attribute.len());
        head.copy_from_slice(prefix);
        attr.copy_from_slice(attribute);
        data.copy_from_slice(req.data);
        Ok(len)
    }

    /// Decodes `(class, instance, rest)` from a short explicit body after its service byte.
    ///
    /// Returns `None` for a truncated path. `rest` starts with the attribute
    /// byte for Get/Set Single. Use [`Self::decode_request`] to extract it
    /// from a body that still includes the service byte.
    #[must_use]
    pub const fn decode_path(self, body: &[u8]) -> Option<(u16, u16, &[u8])> {
        match (self, body) {
            (Self::EightEight, &[class, instance, ref rest @ ..]) => {
                Some((class as u16, instance as u16, rest))
            }
            (Self::EightSixteen, &[class, instance_lo, instance_hi, ref rest @ ..]) => Some((
                class as u16,
                u16::from_le_bytes([instance_lo, instance_hi]),
                rest,
            )),
            (
                Self::SixteenSixteen,
                &[class_lo, class_hi, instance_lo, instance_hi, ref rest @ ..],
            ) => Some((
                u16::from_le_bytes([class_lo, class_hi]),
                u16::from_le_bytes([instance_lo, instance_hi]),
                rest,
            )),
            (Self::SixteenEight, &[class_lo, class_hi, instance, ref rest @ ..]) => Some((
                u16::from_le_bytes([class_lo, class_hi]),
                instance as u16,
                rest,
            )),
            _ => None,
        }
    }

    /// Decodes a complete short explicit request body (service byte + path + arguments).
    ///
    /// For `Get_Attribute_Single` (`0x0E`) and `Set_Attribute_Single` (`0x10`),
    /// extracts the leading 8-bit attribute ID into [`ObjectPath::attribute`].
    ///
    /// # Errors
    ///
    /// Returns [`CipError::NotEnoughData`] if `body` is truncated before the service,
    /// class/instance path, or required attribute byte, or
    /// [`CipError::InvalidParameter`] if the service byte has reply bit `0x80` set.
    pub const fn decode_request(self, body: &[u8]) -> Result<Request<'_>, CipError> {
        let &[svc, ref after_service @ ..] = body else {
            return Err(CipError::NotEnoughData);
        };
        self.decode_request_parts(svc, after_service)
    }

    /// Decodes a short request when the transport has already read the service byte.
    ///
    /// `body` starts with the Class ID. The returned request borrows its arguments
    /// directly from `body`, as in [`Self::decode_request`].
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidParameter`] for a reply service code or
    /// [`CipError::NotEnoughData`] for a truncated path or missing single attribute ID.
    pub const fn decode_request_parts(self, svc: u8, body: &[u8]) -> Result<Request<'_>, CipError> {
        if svc & service::REPLY_BIT != 0 {
            return Err(CipError::InvalidParameter);
        }
        let Some((class, instance, args)) = self.decode_path(body) else {
            return Err(CipError::NotEnoughData);
        };
        let (attribute, data) = match svc {
            service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE => {
                let &[attr, ref rest @ ..] = args else {
                    return Err(CipError::NotEnoughData);
                };
                (Some(attr as u16), rest)
            }
            _ => (None, args),
        };
        Ok(Request {
            service: svc,
            path: ObjectPath {
                class,
                instance,
                attribute,
            },
            data,
        })
    }
}

impl From<MessageBodyFormat> for u8 {
    fn from(format: MessageBodyFormat) -> Self {
        format.as_u8()
    }
}

impl TryFrom<u8> for MessageBodyFormat {
    type Error = InvalidMessageBodyFormat;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(InvalidMessageBodyFormat(raw))
    }
}

impl fmt::Display for MessageBodyFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::EightEight => "8/8",
            Self::EightSixteen => "8/16",
            Self::SixteenSixteen => "16/16",
            Self::SixteenEight => "16/8",
        };
        f.write_str(label)
    }
}

/// Error returned when converting an unrecognized nibble into an [`ExplicitGroup`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidExplicitGroup(u8);

impl InvalidExplicitGroup {
    /// Returns the rejected group selector byte.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidExplicitGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid UCMM explicit message group selector 0x{:02x}",
            self.0
        )
    }
}

impl Error for InvalidExplicitGroup {}

/// UCMM Open message group selector (`DeviceNet` Vol. 3, Tables 2-7.5 through 2-7.7).
///
/// # Examples
///
/// Group 2 puts the server MAC in the CAN identifier and the client MAC
/// in the header. Group 3 uses the opposite arrangement for requests.
///
/// ```
/// use devicenet_core::{ExplicitGroup, MacId};
///
/// let client = MacId::try_new(3).unwrap();
/// let server = MacId::try_new(7).unwrap();
/// assert_eq!(ExplicitGroup::Two.identifier(client, server, 1).unwrap().raw(), 0x439);
/// assert_eq!(ExplicitGroup::Two.request_mac(client, server), client);
/// assert_eq!(ExplicitGroup::Three.identifier(client, server, 2).unwrap().raw(), 0x683);
/// assert_eq!(ExplicitGroup::Three.request_mac(client, server), server);
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum ExplicitGroup {
    /// Message Group 1 (`0x000..=0x3FF`), selected by nibble `0`.
    One = 0,
    /// Message Group 2 (`0x400..=0x5FF`), selected by nibble `1`.
    Two = 1,
    /// Message Group 3 (`0x600..=0x7BF`), selected by nibble `3`.
    Three = 3,
}

impl ExplicitGroup {
    /// Returns the 4-bit wire group selector (`0`, `1`, or `3`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes the 4-bit group selector nibble from a UCMM Open request.
    #[must_use]
    pub const fn from_select(select: u8) -> Option<Self> {
        match select {
            0 => Some(Self::One),
            1 => Some(Self::Two),
            3 => Some(Self::Three),
            _ => None,
        }
    }

    /// Returns the maximum valid source message ID for this message group.
    #[must_use]
    pub const fn max_id(self) -> u8 {
        match self {
            Self::One => can_id::GROUP1_MAX_MSG_ID,
            Self::Two => can_id::GROUP2_MAX_MSG_ID,
            Self::Three => can_id::GROUP3_MAX_MSG_ID,
        }
    }

    /// Builds the 11-bit [`CanId`] for this group, or `None` if `id` exceeds [`Self::max_id`].
    ///
    /// Group 2 embeds `server`; Groups 1 and 3 embed `producer`.
    #[must_use]
    pub const fn identifier(self, producer: MacId, server: MacId, id: u8) -> Option<CanId> {
        if id > self.max_id() {
            return None;
        }
        match self {
            Self::One => can_id::group1_id(id, producer),
            Self::Two => can_id::group2_id(server, id),
            Self::Three => can_id::group3_id(id, producer),
        }
    }

    /// Returns the MAC ID expected in the explicit request header byte for this group.
    #[must_use]
    pub const fn request_mac(self, client: MacId, server: MacId) -> MacId {
        match self {
            Self::Two => client,
            Self::One | Self::Three => server,
        }
    }
}

impl From<ExplicitGroup> for u8 {
    fn from(group: ExplicitGroup) -> Self {
        group.as_u8()
    }
}

impl TryFrom<u8> for ExplicitGroup {
    type Error = InvalidExplicitGroup;

    fn try_from(select: u8) -> Result<Self, Self::Error> {
        Self::from_select(select).ok_or(InvalidExplicitGroup(select))
    }
}

impl fmt::Display for ExplicitGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::One => "Group 1",
            Self::Two => "Group 2",
            Self::Three => "Group 3",
        };
        f.write_str(label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_message_format_sets_each_id_width() {
        // Vol. 3 Ed. 1.16 §2-7.3.1 and Table 2-7.4.
        let data = [0x34, 0x12, 0xcd, 0xab, 0x78];
        for (format, class, instance, consumed) in [
            (0, 0x34, 0x12, 2),
            (1, 0x34, 0xcd12, 3),
            (2, 0x1234, 0xabcd, 4),
            (3, 0x1234, 0xcd, 3),
        ] {
            let fmt = MessageBodyFormat::decode_nibble(format | 0xf0).unwrap();
            assert_eq!(fmt.as_u8(), format);
            assert_eq!(MessageBodyFormat::try_from(format), Ok(fmt));
            assert_eq!(
                MessageBodyFormat::try_from(format | 0xf0),
                Err(InvalidMessageBodyFormat(format | 0xf0))
            );
            assert_eq!(
                fmt.decode_path(&data),
                Some((class, instance, &data[consumed..]))
            );
            for length in 0..consumed {
                assert_eq!(fmt.decode_path(&data[..length]), None);
            }
        }
        assert_eq!(MessageBodyFormat::decode_nibble(0x04), None);
        assert_eq!(
            MessageBodyFormat::try_from(4),
            Err(InvalidMessageBodyFormat(4))
        );
    }

    #[test]
    fn encode_request_round_trips_with_decode_request_and_decode_path() {
        let cases = [
            (
                MessageBodyFormat::EightEight,
                0x04,
                0x06,
                Some(3),
                &[0xaa][..],
            ),
            (
                MessageBodyFormat::EightSixteen,
                0x04,
                0x1234,
                Some(3),
                &[0xaa, 0xbb],
            ),
            (
                MessageBodyFormat::SixteenSixteen,
                0x0123,
                0x4567,
                Some(9),
                &[1, 2],
            ),
            (
                MessageBodyFormat::SixteenEight,
                0x0123,
                0x05,
                None,
                &[0x11, 0x22],
            ),
        ];
        for (fmt, class, instance, attribute, payload) in cases {
            let service = if attribute.is_some() { 0x10 } else { 0x05 };
            let req = Request {
                service,
                path: ObjectPath {
                    class,
                    instance,
                    attribute,
                },
                data: payload,
            };
            let mut buf = [0u8; 16];
            let len = fmt.encode_request(req, &mut buf).unwrap();
            assert_eq!(buf[0], service);
            assert_eq!(fmt.decode_request(&buf[..len]), Ok(req));
            assert_eq!(fmt.decode_request_parts(service, &buf[1..len]), Ok(req));
            let (dec_class, dec_instance, rest) = fmt.decode_path(&buf[1..len]).unwrap();
            assert_eq!(dec_class, class);
            assert_eq!(dec_instance, instance);
            if let Some(attr) = attribute {
                assert_eq!(u16::from(rest[0]), attr);
                assert_eq!(&rest[1..], payload);
            } else {
                assert_eq!(rest, payload);
            }
            buf.fill(0xab);
            assert_eq!(
                fmt.encode_request(req, &mut buf[..len - 1]),
                Err(CipError::ReplyDataTooLarge)
            );
            assert_eq!(buf, [0xab; 16]);
        }
    }

    #[test]
    fn short_requests_reject_truncated_paths_and_overwide_ids_without_partial_writes() {
        assert_eq!(
            MessageBodyFormat::EightEight.decode_request(&[]),
            Err(CipError::NotEnoughData)
        );
        assert_eq!(
            MessageBodyFormat::EightEight.decode_request(&[0x0e, 0x01]),
            Err(CipError::NotEnoughData)
        );
        assert_eq!(
            MessageBodyFormat::EightEight.decode_request(&[0x0e, 0x01, 0x01]),
            Err(CipError::NotEnoughData)
        );

        // Validation errors.
        let bad_service = Request {
            service: 0x8e,
            path: ObjectPath::attribute(1, 1, 1),
            data: &[],
        };
        assert_eq!(
            MessageBodyFormat::EightEight.encode_request(bad_service, &mut [0; 8]),
            Err(CipError::InvalidParameter)
        );
        let missing_attr = Request {
            service: 0x0e,
            path: ObjectPath::instance(1, 1),
            data: &[],
        };
        assert_eq!(
            MessageBodyFormat::EightEight.encode_request(missing_attr, &mut [0; 8]),
            Err(CipError::InvalidParameter)
        );
        for (format, req) in [
            (
                MessageBodyFormat::EightEight,
                Request::get_attribute(0x100, 1, 1),
            ),
            (
                MessageBodyFormat::EightEight,
                Request::get_attribute(1, 0x100, 1),
            ),
            (
                MessageBodyFormat::EightSixteen,
                Request::get_attribute(0x100, 1, 1),
            ),
            (
                MessageBodyFormat::SixteenEight,
                Request::get_attribute(1, 0x100, 1),
            ),
            (
                MessageBodyFormat::SixteenSixteen,
                Request::get_attribute(1, 1, 0x100),
            ),
        ] {
            let mut buf = [0xab; 8];
            assert_eq!(
                format.encode_request(req, &mut buf),
                Err(CipError::PathSegmentError)
            );
            assert_eq!(buf, [0xab; 8]);
        }
    }

    #[test]
    fn decode_request_rejects_reply_services_and_encode_rejects_unexpected_attributes() {
        let unexpected_attr = Request::new(0x05, ObjectPath::attribute(1, 1, 1), &[]);
        assert_eq!(
            MessageBodyFormat::EightEight.encode_request(unexpected_attr, &mut [0; 8]),
            Err(CipError::InvalidParameter)
        );
        for reply in [
            &[0x8eu8][..],
            &[0x8e, 0x01, 0x01, 0x01],
            &[0x90, 0x01, 0x01, 0x01, 0x00],
            &[0x94, 0x08, 0xff],
            &[0xff, 0x01, 0x01],
        ] {
            assert_eq!(
                MessageBodyFormat::EightEight.decode_request(reply),
                Err(CipError::InvalidParameter)
            );
        }
    }

    #[test]
    fn explicit_group_conversions_and_identifiers() {
        assert_eq!(ExplicitGroup::try_from(0), Ok(ExplicitGroup::One));
        assert_eq!(ExplicitGroup::try_from(1), Ok(ExplicitGroup::Two));
        assert_eq!(ExplicitGroup::try_from(2), Err(InvalidExplicitGroup(2)));
        assert_eq!(ExplicitGroup::try_from(3), Ok(ExplicitGroup::Three));
        assert_eq!(u8::from(ExplicitGroup::Three), 3);

        let producer = MacId::new(3).unwrap();
        let server = MacId::new(7).unwrap();
        assert_eq!(
            ExplicitGroup::Three.identifier(producer, server, 2),
            CanId::new(0x683)
        );
        assert_eq!(ExplicitGroup::Three.identifier(producer, server, 5), None);
    }
}
