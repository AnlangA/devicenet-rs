//! `DeviceNet` 11-bit CAN identifier layout, codecs, and Duplicate MAC check constants
//! (Vol. 3 Ed. 1.16 §§2-2, 2-3).
//!
//! # Examples
//!
//! ```
//! use devicenet_core::{MacId, protocol::can_id::{Group2Message, parse_group2}};
//! let mac = MacId::new(2).unwrap();
//! let id = Group2Message::ExplicitRequest.can_id(mac);
//! assert_eq!(id.raw(), 0x414);
//! assert_eq!(parse_group2(id), Some((mac, Group2Message::ExplicitRequest)));
//! ```

use crate::{CanId, MacId};
use core::error::Error;
use core::fmt;

/// Maximum valid `DeviceNet` MAC ID (`0..=63`).
pub const MAX_MAC_ID: u8 = super::DEVICENET_MAC_ID_MAX;
/// 6-bit MAC ID mask.
pub const MAC_MASK: u8 = 0x3F;
/// Maximum 11-bit standard CAN identifier.
pub const MAX_CAN_ID: u16 = 0x7FF;
pub(crate) const MAX_DLC_U8: u8 = 8;
/// Maximum classic CAN frame data length code.
pub const MAX_DLC: usize = MAX_DLC_U8 as usize;
/// Wire sentinel for an unassigned CAN ID in Connection Object attributes `4`/`5`.
pub const UNASSIGNED: u16 = 0xFFFF;

/// Group 1 CAN ID base for Multicast Poll I/O responses (`0x300 | mac`).
pub const GROUP1_MULTICAST_BASE: u16 = 0x300;
/// Group 1 CAN ID base for Change-of-State / Cyclic I/O productions (`0x340 | mac`).
pub const GROUP1_COS_CYCLIC_BASE: u16 = 0x340;
/// Group 1 CAN ID base for Bit-Strobe I/O responses (`0x380 | mac`).
pub const GROUP1_BIT_STROBE_BASE: u16 = 0x380;
/// Group 1 CAN ID base for Polled I/O responses (`0x3C0 | mac`).
pub const GROUP1_POLL_BASE: u16 = 0x3C0;

/// Group 2 CAN ID base (`0x400 | (mac << 3) | msg_id`).
pub const GROUP2_BASE: u16 = 0x400;
/// Bit shift for the 6-bit MAC ID in Group 2 CAN identifiers (`0x400 | (mac << 3) | msg_id`).
pub const MAC_SHIFT: u16 = 3;
/// 3-bit Group 2 message ID mask (`0..=7`).
pub const GROUP2_MSG_MASK: u8 = 0x07;
/// Group 2 message ID `0`: Master Bit-Strobe I/O command.
pub const GROUP2_MSG_BIT_STROBE_CMD: u16 = 0;
/// Group 2 message ID `1`: Master Multicast Poll I/O command.
pub const GROUP2_MSG_MULTICAST_CMD: u16 = 1;
/// Group 2 message ID `2`: Master Change-of-State / Cyclic acknowledgment.
pub const GROUP2_MSG_COS_ACK: u16 = 2;
/// Group 2 message ID `3`: Slave Explicit / Unconnected response.
pub const GROUP2_MSG_EXPLICIT_RSP: u16 = 3;
/// Group 2 message ID `4`: Master Explicit request.
pub const GROUP2_MSG_EXPLICIT_REQ: u16 = 4;
/// Group 2 message ID `5`: Master Polled / COS / Cyclic I/O command.
pub const GROUP2_MSG_IO_CMD: u16 = 5;
/// Group 2 message ID `6`: Group 2 Only Unconnected Explicit request (allocation/release).
pub const GROUP2_MSG_ALLOC: u16 = 6;
/// Group 2 message ID `7`: Duplicate MAC ID check request and response.
pub const GROUP2_MSG_DUP_MAC: u16 = 7;
/// Group 2 CAN ID base for COS/Cyclic acknowledgments (`0x402 | (mac << 3)`).
pub const GROUP2_COS_ACK_BASE: u16 = GROUP2_BASE | GROUP2_MSG_COS_ACK;
/// Group 2 CAN ID base for Poll/COS/Cyclic commands (`0x405 | (mac << 3)`).
pub const GROUP2_POLL_CMD_BASE: u16 = GROUP2_BASE | GROUP2_MSG_IO_CMD;
/// Group 2 CAN ID base for Duplicate MAC ID check frames (`0x407 | (mac << 3)`).
pub const GROUP2_DUP_MAC_BASE: u16 = GROUP2_BASE | GROUP2_MSG_DUP_MAC;

/// Group 3 CAN ID base (`0x600 | (msg_id << 6) | producer_mac`).
pub const GROUP3_BASE: u16 = 0x600;
/// Bit shift for the source message ID in Group 1 and Group 3 CAN identifiers (`6`).
pub const GROUP3_MSG_SHIFT: u16 = 6;
/// Group 3 message ID `4`: scanner-reserved local explicit server port.
pub const GROUP3_MSG_UCMM_SERVER: u16 = 4;
/// Group 3 message ID `5`: UCMM management response port.
pub const GROUP3_MSG_UCMM_MGMT: u16 = 5;
/// Group 3 message ID `6`: UCMM management request port.
pub const GROUP3_MSG_UCMM_REQ: u16 = 6;
/// 4-bit source message ID mask in UCMM Open Request/Response byte 3.
pub const GROUP3_SOURCE_MASK: u8 = 0x0F;
/// Bit shift for the 4-bit Group Select nibble in UCMM Open Request/Response byte 3.
pub const UCMM_GROUP_SHIFT: u8 = 4;
/// UCMM Response CAN ID base (`Group 3 MsgID 5`).
pub const UCMM_RESPONSE_BASE: u16 = GROUP3_BASE | (GROUP3_MSG_UCMM_MGMT << GROUP3_MSG_SHIFT);
/// UCMM Request CAN ID base (`Group 3 MsgID 6`).
pub const UCMM_REQUEST_BASE: u16 = GROUP3_BASE | (GROUP3_MSG_UCMM_REQ << GROUP3_MSG_SHIFT);
/// Upper 5 bits (`id >> 6`) matching UCMM Request CAN IDs (`0x780..=0x7BF`).
pub const UCMM_REQUEST_PREFIX: u16 = UCMM_REQUEST_BASE >> GROUP3_MSG_SHIFT;
/// Inclusive end of UCMM Request CAN ID range.
pub const UCMM_REQUEST_END: u16 = UCMM_REQUEST_BASE | MAC_MASK as u16;

/// Maximum Group 1 message ID (`15`, Vol. 3 Fig. 2-2.2).
pub const GROUP1_MAX_MSG_ID: u8 = 15;
/// Maximum Group 2 dynamic message ID (`5`, Vol. 3 Fig. 2-2.3).
pub const GROUP2_MAX_MSG_ID: u8 = 5;
/// Maximum Group 3 dynamic message ID (`4`, Vol. 3 Fig. 2-2.4).
pub const GROUP3_MAX_MSG_ID: u8 = 4;
/// Maximum Group 3 port message ID including UCMM management (`6`).
pub const GROUP3_MAX_PORT_ID: u8 = 6;

/// Group 4 CAN ID base (`0x7C0..=0x7EF`, Vol. 3 Fig. 2-2.5).
pub const GROUP4_BASE: u16 = 0x7C0;
/// Inclusive end of Group 4 CAN ID range (`0x7EF`, message IDs `0x00..=0x2F`).
pub const GROUP4_END: u16 = 0x7EF;
/// Maximum Group 4 message ID (`0x2F`; `0x2C..=0x2F` are Offline Connection Set).
pub const GROUP4_MAX_MSG_ID: u8 = 0x2F;
/// Base of DeviceNet-invalid 11-bit CAN identifiers (`0x7F0..=0x7FF`, Vol. 3 Fig. 2-2.5).
pub const INVALID_CAN_ID_BASE: u16 = 0x7F0;

/// Duplicate MAC ID check frame length in bytes (Vol. 3 §2-3).
pub const DUP_MAC_FRAME_LEN: usize = 7;
/// Duplicate MAC ID response flag in byte 0.
pub const DUP_MAC_RESPONSE_BIT: u8 = 0x80;

/// Error returned when converting an unrecognized Group 1 predefined message ID.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidGroup1Message(u8);

impl InvalidGroup1Message {
    /// Returns the rejected Group 1 message ID byte.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidGroup1Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid predefined Group 1 message ID {}", self.0)
    }
}

impl Error for InvalidGroup1Message {}

/// Predefined Group 1 device I/O message classes (`DeviceNet` Vol. 3 Ed. 1.16, Fig. 3-7.1).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum Group1Message {
    /// Multicast Poll I/O response (`0x300 | mac`, message ID `12`).
    MulticastPoll = 12,
    /// Change-of-State / Cyclic I/O production (`0x340 | mac`, message ID `13`).
    CosCyclic = 13,
    /// Bit-Strobe I/O response (`0x380 | mac`, message ID `14`).
    BitStrobe = 14,
    /// Polled I/O response (`0x3C0 | mac`, message ID `15`).
    Poll = 15,
}

impl Group1Message {
    /// Returns the 4-bit Group 1 message ID (`12..=15`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a 4-bit Group 1 message ID into a predefined [`Group1Message`].
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            12 => Some(Self::MulticastPoll),
            13 => Some(Self::CosCyclic),
            14 => Some(Self::BitStrobe),
            15 => Some(Self::Poll),
            _ => None,
        }
    }

    /// Builds the 11-bit Group 1 [`CanId`] for `producer`.
    #[must_use]
    pub const fn can_id(self, producer: MacId) -> CanId {
        CanId::from_masked(((self as u16) << GROUP3_MSG_SHIFT) | (producer.get() as u16))
    }
}

impl From<Group1Message> for u8 {
    fn from(msg: Group1Message) -> Self {
        msg.as_u8()
    }
}

impl TryFrom<u8> for Group1Message {
    type Error = InvalidGroup1Message;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(InvalidGroup1Message(raw))
    }
}

/// Error returned when converting an unrecognized Group 2 message ID (`> 7`).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidGroup2Message(u8);

impl InvalidGroup2Message {
    /// Returns the rejected Group 2 message ID byte.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidGroup2Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid Group 2 message ID {}", self.0)
    }
}

impl Error for InvalidGroup2Message {}

/// Predefined Group 2 message classes (`DeviceNet` Vol. 3 Ed. 1.16, Fig. 3-7.1).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum Group2Message {
    /// Master Bit-Strobe I/O command (message ID `0`).
    BitStrobeCommand = 0,
    /// Master Multicast Poll I/O command (message ID `1`).
    MulticastPollCommand = 1,
    /// Master Change-of-State / Cyclic acknowledgment (message ID `2`).
    CosCyclicAck = 2,
    /// Slave Explicit / Unconnected response (message ID `3`).
    ExplicitResponse = 3,
    /// Master Explicit request (message ID `4`).
    ExplicitRequest = 4,
    /// Master Polled / COS / Cyclic I/O command (message ID `5`).
    IoCommand = 5,
    /// Group 2 Only Unconnected Explicit request — allocation/release (message ID `6`).
    UnconnectedRequest = 6,
    /// Duplicate MAC ID check request and response (message ID `7`).
    DuplicateMacCheck = 7,
}

impl Group2Message {
    /// Returns the 3-bit Group 2 message ID (`0..=7`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a 3-bit Group 2 message ID (`0..=7`) into a [`Group2Message`].
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::BitStrobeCommand),
            1 => Some(Self::MulticastPollCommand),
            2 => Some(Self::CosCyclicAck),
            3 => Some(Self::ExplicitResponse),
            4 => Some(Self::ExplicitRequest),
            5 => Some(Self::IoCommand),
            6 => Some(Self::UnconnectedRequest),
            7 => Some(Self::DuplicateMacCheck),
            _ => None,
        }
    }

    /// Builds the 11-bit Group 2 [`CanId`] for `mac`.
    #[must_use]
    pub const fn can_id(self, mac: MacId) -> CanId {
        CanId::from_masked(GROUP2_BASE | ((mac.get() as u16) << MAC_SHIFT) | (self as u16))
    }
}

impl From<Group2Message> for u8 {
    fn from(msg: Group2Message) -> Self {
        msg.as_u8()
    }
}

impl TryFrom<u8> for Group2Message {
    type Error = InvalidGroup2Message;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(InvalidGroup2Message(raw))
    }
}

/// Builds an 11-bit Group 1 [`CanId`] (`0x000..=0x3FF`), or `None` if `msg_id > 15`.
#[must_use]
pub const fn group1_id(msg_id: u8, producer: MacId) -> Option<CanId> {
    if msg_id > GROUP1_MAX_MSG_ID {
        return None;
    }
    Some(CanId::from_masked(
        ((msg_id as u16) << GROUP3_MSG_SHIFT) | (producer.get() as u16),
    ))
}

/// Parses an 11-bit Group 1 [`CanId`] (`0x000..=0x3FF`) into `(msg_id, producer)`.
#[must_use]
pub const fn parse_group1(id: CanId) -> Option<(u8, MacId)> {
    let raw = id.raw();
    if raw >= GROUP2_BASE {
        return None;
    }
    let msg_id = (raw >> GROUP3_MSG_SHIFT).to_le_bytes()[0];
    let Some(producer) = MacId::new(raw.to_le_bytes()[0] & MAC_MASK) else {
        return None;
    };
    Some((msg_id, producer))
}

/// Builds an 11-bit Group 2 [`CanId`] (`0x400..=0x5FF`), or `None` if `msg_id > 7`.
#[must_use]
pub const fn group2_id(mac: MacId, msg_id: u8) -> Option<CanId> {
    if msg_id > GROUP2_MSG_MASK {
        return None;
    }
    Some(CanId::from_masked(
        GROUP2_BASE | ((mac.get() as u16) << MAC_SHIFT) | (msg_id as u16),
    ))
}

/// Parses an 11-bit Group 2 [`CanId`] (`0x400..=0x5FF`) into `(mac, message)`.
#[must_use]
pub const fn parse_group2(id: CanId) -> Option<(MacId, Group2Message)> {
    let raw = id.raw();
    if raw < GROUP2_BASE || raw >= GROUP3_BASE {
        return None;
    }
    let mac_raw = ((raw - GROUP2_BASE) >> MAC_SHIFT).to_le_bytes()[0];
    let msg_raw = raw.to_le_bytes()[0] & GROUP2_MSG_MASK;
    let Some(mac) = MacId::new(mac_raw) else {
        return None;
    };
    let Some(msg) = Group2Message::from_u8(msg_raw) else {
        return None;
    };
    Some((mac, msg))
}

/// Builds an 11-bit Group 3 [`CanId`] (`0x600..=0x7BF`), or `None` if `msg_id > 6`.
///
/// Message IDs `0..=4` address dynamic explicit ports, `5` is UCMM response,
/// and `6` is UCMM request. Value `7` covers Group 4 (`0x7C0..=0x7EF`)
/// and the invalid range (`0x7F0..=0x7FF`).
#[must_use]
pub const fn group3_id(msg_id: u8, producer: MacId) -> Option<CanId> {
    if msg_id > GROUP3_MAX_PORT_ID {
        return None;
    }
    Some(CanId::from_masked(
        GROUP3_BASE | ((msg_id as u16) << GROUP3_MSG_SHIFT) | (producer.get() as u16),
    ))
}

/// Parses an 11-bit Group 3 [`CanId`] (`0x600..=0x7BF`) into `(msg_id, producer)`.
#[must_use]
pub const fn parse_group3(id: CanId) -> Option<(u8, MacId)> {
    let raw = id.raw();
    if raw < GROUP3_BASE || raw > UCMM_REQUEST_END {
        return None;
    }
    let msg_id = ((raw - GROUP3_BASE) >> GROUP3_MSG_SHIFT).to_le_bytes()[0];
    let Some(producer) = MacId::new(raw.to_le_bytes()[0] & MAC_MASK) else {
        return None;
    };
    Some((msg_id, producer))
}

/// Builds the UCMM management request [`CanId`] (`0x780 | producer`).
#[must_use]
pub const fn ucmm_request_id(producer: MacId) -> CanId {
    CanId::from_masked(UCMM_REQUEST_BASE | (producer.get() as u16))
}

/// Parses a UCMM management request [`CanId`] (`0x780..=0x7BF`) into the producer [`MacId`].
#[must_use]
pub const fn parse_ucmm_request(id: CanId) -> Option<MacId> {
    let raw = id.raw();
    if raw < UCMM_REQUEST_BASE || raw > UCMM_REQUEST_END {
        return None;
    }
    MacId::new(raw.to_le_bytes()[0] & MAC_MASK)
}

/// Builds the UCMM management response [`CanId`] (`0x740 | producer`).
#[must_use]
pub const fn ucmm_response_id(producer: MacId) -> CanId {
    CanId::from_masked(UCMM_RESPONSE_BASE | (producer.get() as u16))
}

/// Parses a UCMM management response [`CanId`] (`0x740..=0x77F`) into the producer [`MacId`].
#[must_use]
pub const fn parse_ucmm_response(id: CanId) -> Option<MacId> {
    let raw = id.raw();
    if raw < UCMM_RESPONSE_BASE || raw >= UCMM_REQUEST_BASE {
        return None;
    }
    MacId::new(raw.to_le_bytes()[0] & MAC_MASK)
}

/// Builds an 11-bit Group 4 [`CanId`] (`0x7C0..=0x7EF`), or `None` if `msg_id > 0x2F`.
#[must_use]
pub const fn group4_id(msg_id: u8) -> Option<CanId> {
    if msg_id > GROUP4_MAX_MSG_ID {
        return None;
    }
    Some(CanId::from_masked(GROUP4_BASE | (msg_id as u16)))
}

/// Parses an 11-bit Group 4 [`CanId`] (`0x7C0..=0x7EF`) into its 6-bit message ID (`0x00..=0x2F`).
#[must_use]
pub const fn parse_group4(id: CanId) -> Option<u8> {
    let raw = id.raw();
    if raw < GROUP4_BASE || raw > GROUP4_END {
        return None;
    }
    Some((raw - GROUP4_BASE).to_le_bytes()[0])
}

/// Returns `true` when `id` falls in the `DeviceNet` Group 4 range (`0x7C0..=0x7EF`).
#[must_use]
pub const fn is_group4(id: CanId) -> bool {
    let raw = id.raw();
    raw >= GROUP4_BASE && raw <= GROUP4_END
}

/// Returns `true` when `id` falls in the `DeviceNet`-invalid 11-bit range (`0x7F0..=0x7FF`).
#[must_use]
pub const fn is_invalid_devicenet_id(id: CanId) -> bool {
    id.raw() >= INVALID_CAN_ID_BASE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn can_id_codecs_round_trip_entire_11bit_space() {
        // DeviceNet Vol. 3 Ed. 1.16 §2-2, Fig. 2-2.1.
        for raw in 0u16..=MAX_CAN_ID {
            let id = CanId::new(raw).expect("11-bit ID");
            let g1 = parse_group1(id);
            let g2 = parse_group2(id);
            let g3 = parse_group3(id);
            match raw {
                0x000..=0x3FF => {
                    let (msg_id, producer) = g1.expect("group 1 ID");
                    assert_eq!(group1_id(msg_id, producer), Some(id));
                    assert_eq!(g2, None);
                    assert_eq!(g3, None);
                }
                0x400..=0x5FF => {
                    let (mac, msg) = g2.expect("group 2 ID");
                    assert_eq!(msg.can_id(mac), id);
                    assert_eq!(group2_id(mac, msg.as_u8()), Some(id));
                    assert_eq!(g1, None);
                    assert_eq!(g3, None);
                }
                0x600..=0x7BF => {
                    let (msg_id, producer) = g3.expect("group 3 ID");
                    assert_eq!(group3_id(msg_id, producer), Some(id));
                    assert_eq!(g1, None);
                    assert_eq!(g2, None);
                }
                0x7C0..=0x7EF => {
                    // Group 4 (0x7C0..=0x7EF, including Offline Connection Set 0x7EC..=0x7EF).
                    assert_eq!(g1, None);
                    assert_eq!(g2, None);
                    assert_eq!(g3, None);
                    assert!(is_group4(id));
                    assert!(!is_invalid_devicenet_id(id));
                    let msg_id = parse_group4(id).expect("group 4 ID");
                    assert_eq!(group4_id(msg_id), Some(id));
                }
                0x7F0..=0x7FF => {
                    // DeviceNet-invalid CAN identifiers (Vol. 3 Fig. 2-2.5).
                    assert_eq!(g1, None);
                    assert_eq!(g2, None);
                    assert_eq!(g3, None);
                    assert!(!is_group4(id));
                    assert!(is_invalid_devicenet_id(id));
                    assert_eq!(parse_group4(id), None);
                }
                _ => unreachable!("loop range is bounded by MAX_CAN_ID"),
            }
        }
        assert_eq!(parse_ucmm_request(CanId::new(0x77F).unwrap()), None);
        assert_eq!(parse_ucmm_request(CanId::new(0x7C0).unwrap()), None);
        assert_eq!(parse_ucmm_response(CanId::new(0x73F).unwrap()), None);
        assert_eq!(parse_ucmm_response(CanId::new(0x780).unwrap()), None);
    }

    #[test]
    fn predefined_group_messages_and_ucmm_ids_match_wire_constants() {
        let mac = MacId::new(0x0A).expect("valid MAC ID");
        assert_eq!(
            Group1Message::MulticastPoll.can_id(mac).raw(),
            GROUP1_MULTICAST_BASE | 0x0A
        );
        assert_eq!(
            Group1Message::CosCyclic.can_id(mac).raw(),
            GROUP1_COS_CYCLIC_BASE | 0x0A
        );
        assert_eq!(
            Group1Message::BitStrobe.can_id(mac).raw(),
            GROUP1_BIT_STROBE_BASE | 0x0A
        );
        assert_eq!(
            Group1Message::Poll.can_id(mac).raw(),
            GROUP1_POLL_BASE | 0x0A
        );
        assert_eq!(
            Group2Message::CosCyclicAck.can_id(mac).raw(),
            GROUP2_COS_ACK_BASE | (0x0A << 3)
        );
        assert_eq!(
            Group2Message::IoCommand.can_id(mac).raw(),
            GROUP2_POLL_CMD_BASE | (0x0A << 3)
        );
        assert_eq!(
            Group2Message::DuplicateMacCheck.can_id(mac).raw(),
            GROUP2_DUP_MAC_BASE | (0x0A << 3)
        );

        let req_id = ucmm_request_id(mac);
        let rsp_id = ucmm_response_id(mac);
        assert_eq!(req_id.raw(), UCMM_REQUEST_BASE | 0x0A);
        assert_eq!(rsp_id.raw(), UCMM_RESPONSE_BASE | 0x0A);
        assert_eq!(parse_ucmm_request(req_id), Some(mac));
        assert_eq!(parse_ucmm_response(rsp_id), Some(mac));

        assert_eq!(group1_id(16, mac), None);
        assert_eq!(group2_id(mac, 8), None);
        assert_eq!(group3_id(7, mac), None);
        assert_eq!(Group1Message::try_from(11), Err(InvalidGroup1Message(11)));
        assert_eq!(Group1Message::try_from(15), Ok(Group1Message::Poll));
        assert_eq!(Group2Message::try_from(8), Err(InvalidGroup2Message(8)));
        assert_eq!(
            Group2Message::try_from(7),
            Ok(Group2Message::DuplicateMacCheck)
        );
    }
}
