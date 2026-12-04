use crate::protocol::{can_id, epath, service};
use crate::{CipError, MacId, Request};

const FORMAT_NIBBLE_MASK: u8 = 0x0F;

/// Short explicit message body format selector (DeviceNet Vol. 3 Ed. 1.16, Table 2-7.4).
///
/// Selects the byte width of the Class ID and Instance ID fields in DeviceNet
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
/// let req = Request {
///     service: service::GET_ATTRIBUTE_SINGLE,
///     path: ObjectPath { class: 0x04, instance: 0x0102, attribute: Some(3) },
///     data: &[],
/// };
/// let mut wire = [0u8; 8];
/// let len = fmt.encode_request(req, &mut wire)?;
/// assert_eq!(&wire[..len], &[0x0E, 0x04, 0x02, 0x01, 0x03]);
/// assert_eq!(fmt.decode_path(&wire[1..len]), Some((0x04, 0x0102, &[0x03][..])));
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
    /// Decodes the low nibble of `byte`, ignoring the reserved high nibble (Vol. 3 §3-5.1.4).
    #[must_use]
    pub const fn decode_nibble(byte: u8) -> Option<Self> {
        match byte & FORMAT_NIBBLE_MASK {
            0 => Some(Self::EightEight),
            1 => Some(Self::EightSixteen),
            2 => Some(Self::SixteenSixteen),
            3 => Some(Self::SixteenEight),
            _ => None,
        }
    }

    /// Returns the 2-bit wire format selector (`0..=3`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Encodes the service byte, short explicit path, and service arguments into `out`.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidParameter`] for reply service codes or missing
    /// attributes on Get/Set Single, [`CipError::PathSegmentError`] if a class,
    /// instance, or attribute exceeds this format's field width, or
    /// [`CipError::ReplyDataTooLarge`] if `out` is too small.
    pub fn encode_request(&self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
        if req.service & service::REPLY_BIT != 0
            || (matches!(
                req.service,
                service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE
            ) && req.path.attribute.is_none())
        {
            return Err(CipError::InvalidParameter);
        }
        let class_wide = matches!(self, Self::SixteenSixteen | Self::SixteenEight);
        let instance_wide = matches!(self, Self::SixteenSixteen | Self::EightSixteen);
        let mut prefix = [0; 6];
        prefix[0] = req.service;
        let mut len = 1;
        for (value, wide) in [
            (req.path.class, class_wide),
            (req.path.instance, instance_wide),
        ] {
            if wide {
                prefix[len..len + 2].copy_from_slice(&value.to_le_bytes());
                len += 2;
            } else {
                prefix[len] = u8::try_from(value).map_err(|_| CipError::PathSegmentError)?;
                len += 1;
            }
        }
        if let Some(attr) = req.path.attribute {
            prefix[len] = u8::try_from(attr).map_err(|_| CipError::PathSegmentError)?;
            len += 1;
        }
        let end = len
            .checked_add(req.data.len())
            .ok_or(CipError::ReplyDataTooLarge)?;
        let dest = out.get_mut(..end).ok_or(CipError::ReplyDataTooLarge)?;
        dest[..len].copy_from_slice(&prefix[..len]);
        dest[len..].copy_from_slice(req.data);
        Ok(end)
    }

    /// Decodes `(class, instance, rest)` from a short explicit body after its service byte.
    #[must_use]
    pub fn decode_path<'a>(&self, body: &'a [u8]) -> Option<(u16, u16, &'a [u8])> {
        decode_explicit_path(self.as_u8(), body)
    }
}

/// Encodes a padded CIP logical EPATH (`Class`, `Instance`, optional `Attribute`).
///
/// Follows CIP Vol. 1 Ed. 3.37 Appendix C §C-1.4.2, choosing 8-bit or 16-bit
/// padded logical segments automatically for each component.
///
/// # Examples
///
/// ```
/// use devicenet_core::{CipError, encode_padded_epath};
///
/// # fn main() -> Result<(), CipError> {
/// let mut buf = [0u8; 12];
/// let len = encode_padded_epath(0x04, 0x0007, Some(3), &mut buf)?;
/// assert_eq!(&buf[..len], &[0x20, 0x04, 0x24, 0x07, 0x30, 0x03]);
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// Returns [`CipError::ReplyDataTooLarge`] if `out` cannot hold the encoded path.
pub fn encode_padded_epath(
    class: u16,
    instance: u16,
    attribute: Option<u16>,
    out: &mut [u8],
) -> Result<usize, CipError> {
    let mut buf = [0u8; 12];
    let mut len = 0;

    let mut push_segment = |base_type: u8, value: u16| {
        if let Ok(byte) = u8::try_from(value) {
            buf[len] = base_type;
            buf[len + 1] = byte;
            len += 2;
        } else {
            let [lo, hi] = value.to_le_bytes();
            buf[len] = base_type | epath::WIDTH_16_BIT;
            buf[len + 1] = 0;
            buf[len + 2] = lo;
            buf[len + 3] = hi;
            len += 4;
        }
    };

    push_segment(epath::LOGICAL_CLASS_8, class);
    push_segment(epath::LOGICAL_INSTANCE_8, instance);
    if let Some(attr) = attribute {
        push_segment(epath::LOGICAL_ATTR_8, attr);
    }

    let dest = out.get_mut(..len).ok_or(CipError::ReplyDataTooLarge)?;
    dest.copy_from_slice(&buf[..len]);
    Ok(len)
}

/// Decodes `(class, instance, rest)` from a short explicit body after its service byte.
///
/// `format` is the negotiated low-nibble code (`0..=3`, DeviceNet Vol. 3 Ed. 1.16, Table 2-7.4).
#[must_use]
pub fn decode_explicit_path(format: u8, body: &[u8]) -> Option<(u16, u16, &[u8])> {
    match (format, body) {
        (0, &[class, instance, ref rest @ ..]) => Some((class.into(), instance.into(), rest)),
        (1, &[class, instance_low, instance_high, ref rest @ ..]) => Some((
            class.into(),
            u16::from_le_bytes([instance_low, instance_high]),
            rest,
        )),
        (
            2,
            &[
                class_low,
                class_high,
                instance_low,
                instance_high,
                ref rest @ ..,
            ],
        ) => Some((
            u16::from_le_bytes([class_low, class_high]),
            u16::from_le_bytes([instance_low, instance_high]),
            rest,
        )),
        (3, &[class_low, class_high, instance, ref rest @ ..]) => Some((
            u16::from_le_bytes([class_low, class_high]),
            instance.into(),
            rest,
        )),
        _ => None,
    }
}

/// UCMM Open message group selector (DeviceNet Vol. 3, Tables 2-7.5 through 2-7.7).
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

    /// Builds the 11-bit CAN identifier for this group, or `None` if `id` exceeds [`Self::max_id`].
    ///
    /// Group 2 embeds `server`; Groups 1 and 3 embed `producer`.
    #[must_use]
    pub const fn identifier(self, producer: MacId, server: MacId, id: u8) -> Option<u16> {
        if id > self.max_id() {
            return None;
        }
        Some(match self {
            Self::One => ((id as u16) << can_id::GROUP3_MSG_SHIFT) | producer.get() as u16,
            Self::Two => {
                can_id::GROUP2_BASE | ((server.get() as u16) << can_id::MAC_SHIFT) | id as u16
            }
            Self::Three => {
                can_id::GROUP3_BASE
                    | ((id as u16) << can_id::GROUP3_MSG_SHIFT)
                    | producer.get() as u16
            }
        })
    }

    /// Returns the MAC ID expected in the explicit request header byte for this group.
    #[must_use]
    pub const fn request_mac(self, client: MacId, server: MacId) -> MacId {
        match self {
            Self::Two => client,
            _ => server,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ObjectPath;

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
            assert_eq!(
                decode_explicit_path(format, &data),
                Some((class, instance, &data[consumed..]))
            );
            assert_eq!(
                fmt.decode_path(&data),
                Some((class, instance, &data[consumed..]))
            );
            for length in 0..consumed {
                assert_eq!(decode_explicit_path(format, &data[..length]), None);
                assert_eq!(fmt.decode_path(&data[..length]), None);
            }
        }
        assert_eq!(decode_explicit_path(4, &data), None);
        assert_eq!(MessageBodyFormat::decode_nibble(0x04), None);
    }

    #[test]
    fn encode_request_round_trips_with_decode_path() {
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
            let (dec_class, dec_instance, rest) = fmt.decode_path(&buf[1..len]).unwrap();
            assert_eq!(dec_class, class);
            assert_eq!(dec_instance, instance);
            if let Some(attr) = attribute {
                assert_eq!(u16::from(rest[0]), attr);
                assert_eq!(&rest[1..], payload);
            } else {
                assert_eq!(rest, payload);
            }
            assert_eq!(
                fmt.encode_request(req, &mut buf[..len - 1]),
                Err(CipError::ReplyDataTooLarge)
            );
        }

        // Validation errors.
        let bad_service = Request {
            service: 0x8e,
            path: ObjectPath {
                class: 1,
                instance: 1,
                attribute: Some(1),
            },
            data: &[],
        };
        assert_eq!(
            MessageBodyFormat::EightEight.encode_request(bad_service, &mut [0; 8]),
            Err(CipError::InvalidParameter)
        );
        let missing_attr = Request {
            service: 0x0e,
            path: ObjectPath {
                class: 1,
                instance: 1,
                attribute: None,
            },
            data: &[],
        };
        assert_eq!(
            MessageBodyFormat::EightEight.encode_request(missing_attr, &mut [0; 8]),
            Err(CipError::InvalidParameter)
        );
        let wide_class = Request {
            service: 0x0e,
            path: ObjectPath {
                class: 0x100,
                instance: 1,
                attribute: Some(1),
            },
            data: &[],
        };
        assert_eq!(
            MessageBodyFormat::EightEight.encode_request(wide_class, &mut [0; 8]),
            Err(CipError::PathSegmentError)
        );
    }

    #[test]
    fn encode_padded_epath_handles_8bit_and_16bit_segments() {
        let mut buf = [0u8; 12];
        let n = encode_padded_epath(4, 7, Some(3), &mut buf).unwrap();
        assert_eq!(&buf[..n], &[0x20, 4, 0x24, 7, 0x30, 3]);

        let n = encode_padded_epath(4, 0x1234, Some(3), &mut buf).unwrap();
        assert_eq!(&buf[..n], &[0x20, 4, 0x25, 0, 0x34, 0x12, 0x30, 3]);

        let n = encode_padded_epath(0x1234, 0xabcd, Some(0x0102), &mut buf).unwrap();
        assert_eq!(
            &buf[..n],
            &[
                0x21, 0, 0x34, 0x12, 0x25, 0, 0xcd, 0xab, 0x31, 0, 0x02, 0x01
            ]
        );

        let n = encode_padded_epath(1, 1, None, &mut buf).unwrap();
        assert_eq!(&buf[..n], &[0x20, 1, 0x24, 1]);

        assert_eq!(
            encode_padded_epath(4, 7, Some(3), &mut buf[..5]),
            Err(CipError::ReplyDataTooLarge)
        );
    }
}
