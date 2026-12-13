//! CIP Connection Object (`0x05`) enums, `AllocationChoice` bitflags, and domain-scoped additional statuses.

use core::error::Error;
use core::fmt;
use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign};

/// Error returned when converting an unrecognized byte into [`ConnectionState`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidConnectionState(u8);

impl InvalidConnectionState {
    /// Returns the rejected raw connection state byte.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidConnectionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid connection state {}", self.0)
    }
}

impl Error for InvalidConnectionState {}

/// Connection Object (`0x05/<inst>/1`) State values (CIP Vol. 1 Table 3-4.11).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ConnectionState {
    /// Connection instance has not been allocated (`0`).
    #[default]
    NonExistent = 0,
    /// Connection is allocated and awaiting configuration parameters (`1`).
    Configuring = 1,
    /// Connection is waiting for a transport connection ID (`2`).
    WaitingForId = 2,
    /// Connection is configured and actively exchanging messages (`3`).
    Established = 3,
    /// Connection inactivity/watchdog timer has expired (`4`).
    TimedOut = 4,
    /// Explicit connection awaiting deletion after associated I/O closes (`5`).
    DeferredDelete = 5,
    /// Connection is in the process of closing (`6`).
    Closing = 6,
}

impl ConnectionState {
    /// Returns the CIP wire connection state byte (`0..=6`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a CIP wire connection state byte (`0..=6`).
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::NonExistent),
            1 => Some(Self::Configuring),
            2 => Some(Self::WaitingForId),
            3 => Some(Self::Established),
            4 => Some(Self::TimedOut),
            5 => Some(Self::DeferredDelete),
            6 => Some(Self::Closing),
            _ => None,
        }
    }
}

impl fmt::Display for ConnectionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::NonExistent => "non-existent",
            Self::Configuring => "configuring",
            Self::WaitingForId => "waiting for ID",
            Self::Established => "established",
            Self::TimedOut => "timed out",
            Self::DeferredDelete => "deferred delete",
            Self::Closing => "closing",
        };
        f.write_str(label)
    }
}

impl From<ConnectionState> for u8 {
    fn from(state: ConnectionState) -> Self {
        state.as_u8()
    }
}

impl TryFrom<u8> for ConnectionState {
    type Error = InvalidConnectionState;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(InvalidConnectionState(raw))
    }
}

/// Error returned when converting an unrecognized byte into [`WatchdogTimeoutAction`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidWatchdogTimeoutAction(u8);

impl InvalidWatchdogTimeoutAction {
    /// Returns the rejected raw watchdog timeout action byte.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidWatchdogTimeoutAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid watchdog timeout action {}", self.0)
    }
}

impl Error for InvalidWatchdogTimeoutAction {}

/// Connection Object (`0x05/<inst>/12`) Watchdog Timeout Action values (CIP Vol. 1 Table 3-4.19).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum WatchdogTimeoutAction {
    /// Transition connection state to Timed Out (`0`).
    #[default]
    TimedOut = 0,
    /// Automatically delete the connection instance on timeout (`1`).
    AutoDelete = 1,
    /// Automatically reset the watchdog timer and remain Established (`2`).
    AutoReset = 2,
    /// Defer deletion until all associated I/O connections close (`3`).
    DeferredDelete = 3,
}

impl WatchdogTimeoutAction {
    /// Returns the CIP wire watchdog timeout action byte (`0..=3`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a CIP wire watchdog timeout action byte (`0..=3`).
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::TimedOut),
            1 => Some(Self::AutoDelete),
            2 => Some(Self::AutoReset),
            3 => Some(Self::DeferredDelete),
            _ => None,
        }
    }
}

impl fmt::Display for WatchdogTimeoutAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::TimedOut => "timed out",
            Self::AutoDelete => "auto delete",
            Self::AutoReset => "auto reset",
            Self::DeferredDelete => "deferred delete",
        };
        f.write_str(label)
    }
}

impl From<WatchdogTimeoutAction> for u8 {
    fn from(action: WatchdogTimeoutAction) -> Self {
        action.as_u8()
    }
}

impl TryFrom<u8> for WatchdogTimeoutAction {
    type Error = InvalidWatchdogTimeoutAction;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(InvalidWatchdogTimeoutAction(raw))
    }
}

/// Error returned when a raw Allocation Choice byte has reserved bit 7 (`0x80`) set.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidAllocationChoice(u8);

impl InvalidAllocationChoice {
    /// Returns the rejected raw allocation choice byte.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidAllocationChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid allocation choice bits 0x{:02x}", self.0)
    }
}

impl Error for InvalidAllocationChoice {}

/// Validated `DeviceNet` Allocation Choice bitset (`0x4B`/`0x4C` and `0x03/1/5`, Vol. 3 Table 3-5.2).
///
/// Reserved bit `7` (`0x80`) is excluded by construction.
///
/// # Examples
///
/// ```
/// use devicenet_core::protocol::AllocationChoice;
///
/// let choice = AllocationChoice::EXPLICIT | AllocationChoice::POLL;
/// assert!(choice.contains(AllocationChoice::POLL));
/// assert_eq!(choice.bits(), 0x03);
/// assert!(AllocationChoice::from_bits(0x80).is_none());
/// ```
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct AllocationChoice(u8);

impl AllocationChoice {
    /// Empty allocation choice (`0x00`).
    pub const EMPTY: Self = Self(0x00);
    /// Bit `0`: Predefined Explicit Messaging connection (`0x01`).
    pub const EXPLICIT: Self = Self(0x01);
    /// Bit `1`: Predefined Polled I/O connection (`0x02`).
    pub const POLL: Self = Self(0x02);
    /// Bit `2`: Predefined Bit-Strobe I/O connection (`0x04`).
    pub const BIT_STROBE: Self = Self(0x04);
    /// Bit `3`: Predefined Multicast Polled I/O connection (`0x08`).
    pub const MULTICAST_POLL: Self = Self(0x08);
    /// Bit `4`: Predefined Change-of-State I/O connection (`0x10`).
    pub const COS: Self = Self(0x10);
    /// Bit `5`: Predefined Cyclic I/O connection (`0x20`).
    pub const CYCLIC: Self = Self(0x20);
    /// Bit `6`: Suppress acknowledgment on COS/Cyclic I/O connection (`0x40`).
    pub const ACK_SUPPRESS: Self = Self(0x40);
    /// Basic connections: Explicit, Poll, Bit-Strobe, and Multicast Poll (`0x0F`).
    pub const BASIC_MASK: Self = Self(0x0F);
    /// Event-triggered I/O connections: Change-of-State or Cyclic (`0x30`).
    pub const EVENT_MASK: Self = Self(0x30);
    /// All valid non-reserved allocation choice bits (`0x7F`).
    pub const VALID_MASK: Self = Self(0x7F);

    /// Validates a raw allocation choice byte, rejecting reserved bit `7` (`0x80`).
    #[must_use]
    pub const fn from_bits(bits: u8) -> Option<Self> {
        if bits & !Self::VALID_MASK.0 != 0 {
            None
        } else {
            Some(Self(bits))
        }
    }

    /// Returns the raw allocation choice byte (`0x00..=0x7F`).
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns the allocation choice byte for `Release_Group_2_Identifier_Set` (`0x4C`),
    /// stripping reserved bit `6` (`ACK_SUPPRESS = 0x40`, Vol. 3 Table 3-5.5).
    #[must_use]
    pub const fn release_bits(self) -> u8 {
        self.0 & !Self::ACK_SUPPRESS.0
    }

    /// Returns `true` when no allocation choice bits are set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` if every bit in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Returns `true` if any bit in `other` is set in `self`.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    /// Returns the union of `self` and `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns the intersection of `self` and `other`.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Returns `self` with all bits in `other` cleared.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl From<AllocationChoice> for u8 {
    fn from(choice: AllocationChoice) -> Self {
        choice.bits()
    }
}

impl TryFrom<u8> for AllocationChoice {
    type Error = InvalidAllocationChoice;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_bits(raw).ok_or(InvalidAllocationChoice(raw))
    }
}

impl BitOr for AllocationChoice {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for AllocationChoice {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

impl BitAnd for AllocationChoice {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        self.intersection(rhs)
    }
}

impl BitAndAssign for AllocationChoice {
    fn bitand_assign(&mut self, rhs: Self) {
        *self = self.intersection(rhs);
    }
}

impl fmt::LowerHex for AllocationChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, f)
    }
}

impl fmt::UpperHex for AllocationChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::UpperHex::fmt(&self.0, f)
    }
}

impl fmt::Binary for AllocationChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Binary::fmt(&self.0, f)
    }
}

pub mod additional_status {
    //! Generic `DeviceNet` additional status sentinel (`0xFF`).

    /// Sentinel additional status when no extended code is present (`0xFF`, Vol. 3 §2-7.3.4).
    pub const NONE: u8 = 0xFF;
}

pub mod alloc_status {
    //! `DeviceNet` Predefined Master/Slave allocation & release additional status codes
    //! (Vol. 3 §3-5.5 Table 3-5.6, §3-14).

    /// Predefined set is already owned by another master (`(0x0C, 0x01)`).
    pub const ALLOCATED_TO_ANOTHER_MASTER: u8 = 0x01;
    /// Allocation choice byte is zero or logically invalid (`(0x09, 0x02)`).
    pub const INVALID_CHOICE: u8 = 0x02;
    /// Requested allocation choice is not supported by this device (`(0x02, 0x02)`).
    pub const UNSUPPORTED_CHOICE: u8 = 0x02;
    /// Requested connection is already allocated (`(0x0B, 0x02)`).
    pub const ALREADY_ALLOCATED: u8 = 0x02;
    /// Requested connection is not currently allocated on release (`(0x0B, 0x02)`).
    pub const NOT_ALLOCATED: u8 = 0x02;
    /// Unsupported service on Group 2 Only Unconnected Explicit port (`(0x02, 0x03)`).
    pub const G2O_UNSUPPORTED_SERVICE: u8 = 0x03;
    /// Connection instance conflict (e.g., Poll vs COS/Cyclic companion Instance 2, `(0x02, 0x04)`).
    pub const INSTANCE_CONFLICT: u8 = 0x04;
}

pub mod ucmm_status {
    //! `DeviceNet` UCMM Open/Close management additional status codes (Vol. 3 Table 2-7.8).

    /// Requested message group is unsupported by this responder (`(0x02, 0x01)`).
    pub const UNSUPPORTED_GROUP: u8 = 0x01;
    /// Invalid Group Select nibble in UCMM Open Request (`(0x20, 0x01)`).
    pub const INVALID_GROUP_SELECT: u8 = 0x01;
    /// Invalid Source Message ID in UCMM Open Request (`(0x20, 0x02)`).
    pub const INVALID_SOURCE_ID: u8 = 0x02;
    /// No more dynamic connection instances available (`(0x02, 0x02)`).
    pub const NO_MORE_CONNECTIONS: u8 = 0x02;
    /// No more source identifiers available or identifier in cooldown (`(0x02, 0x03)`).
    pub const NO_MORE_IDENTIFIERS: u8 = 0x03;
    /// Duplicate UCMM Open from the same peer, group, and source ID (`(0x02, 0x04)`).
    pub const DUPLICATE_OPEN: u8 = 0x04;
}

pub mod conn_status {
    //! Connection Object (`0x05`) attribute-conflict additional status codes (CIP Vol. 1 §3-4).

    /// Multicast Poll `Consumed_Connection_ID` (Attr `5`) has not been configured (`(0x09, 0x05)`).
    pub const MULTICAST_NO_CONSUMED_ID: u8 = 0x05;
    /// `Production_Inhibit_Time` (Attr `17`) exceeds `Expected_Packet_Rate` (`(0x09, 0x11)`).
    pub const PIT_EXCEEDS_EPR: u8 = 0x11;
}

pub mod connection {
    //! Connection Object (`0x05`) protocol constants (CIP Vol. 1 §3-4, `DeviceNet` Vol. 3 §3-5).

    use super::{AllocationChoice, WatchdogTimeoutAction};

    /// Predefined Explicit Messaging Connection Object instance ID (`1`, Vol. 3 §3-5).
    pub const INSTANCE_EXPLICIT: u16 = 1;
    /// Predefined Polled I/O Connection Object instance ID (`2`, Vol. 3 §3-5).
    pub const INSTANCE_POLL: u16 = 2;
    /// Predefined Bit-Strobe I/O Connection Object instance ID (`3`, Vol. 3 §3-5).
    pub const INSTANCE_BIT_STROBE: u16 = 3;
    /// Predefined Change-of-State / Cyclic I/O Connection Object instance ID (`4`, Vol. 3 §3-5).
    pub const INSTANCE_COS_CYCLIC: u16 = 4;
    /// Predefined Multicast Poll I/O Connection Object instance ID (`5`, Vol. 3 §3-5).
    pub const INSTANCE_MULTICAST_POLL: u16 = 5;

    /// Connection `instance_type` attribute (`0x05/*/2`) value for Explicit Messaging (`0`).
    pub const TYPE_EXPLICIT: u8 = 0;
    /// Connection `instance_type` attribute (`0x05/*/2`) value for I/O Messaging (`1`).
    pub const TYPE_IO: u8 = 1;

    /// Transport class & trigger (`0x05/*/3`) for server explicit connections (`0x83`).
    pub const TRANSPORT_EXPLICIT_SERVER: u8 = 0x83;
    /// Initial communication characteristics (`0x05/*/6`): Group 1 produce and consume (`0x00`).
    pub const INIT_COMM_GROUP1: u8 = 0x00;
    /// Initial communication characteristics (`0x05/*/6`): Group 1 produce, Group 2 consume (`0x01`).
    pub const INIT_COMM_PREDEF_IO: u8 = 0x01;
    /// Initial communication characteristics (`0x05/*/6`): Group 1 produce, Bit-Strobe consume (`0x02`).
    pub const INIT_COMM_BIT_STROBE: u8 = 0x02;
    /// Initial communication characteristics (`0x05/*/6`): Group 2 explicit messaging (`0x21`).
    pub const INIT_COMM_GROUP2: u8 = 0x21;
    /// Initial communication characteristics (`0x05/*/6`): Group 3 explicit messaging (`0x33`).
    pub const INIT_COMM_GROUP3: u8 = 0x33;
    /// Initial communication characteristics (`0x05/1/6`): Group 2 predefined explicit (`0x21`, Vol. 3 Table 3-8.7).
    pub const INIT_COMM_EXPLICIT_PREDEF: u8 = 0x21;
    /// Initial communication characteristics (`0x05/*/6`): Group 1 produce only, no consume (`0x0F`).
    pub const INIT_COMM_GROUP1_PRODUCE_ONLY: u8 = 0x0F;
    /// Initial communication characteristics (`0x05/*/6`): no produce, Group 2 consume only (`0xF1`).
    pub const INIT_COMM_GROUP2_CONSUME_ONLY: u8 = 0xF1;

    /// Watchdog timeout action (`0x05/*/12`): transition to Timed Out (`0`).
    pub const WTA_TIMED_OUT: u8 = WatchdogTimeoutAction::TimedOut.as_u8();
    /// Watchdog timeout action (`0x05/*/12`): automatically delete connection (`1`).
    pub const WTA_AUTO_DELETE: u8 = WatchdogTimeoutAction::AutoDelete.as_u8();
    /// Watchdog timeout action (`0x05/*/12`): automatically reset watchdog timer (`2`).
    pub const WTA_AUTO_RESET: u8 = WatchdogTimeoutAction::AutoReset.as_u8();
    /// Watchdog timeout action (`0x05/*/12`): defer deletion until I/O closes (`3`).
    pub const WTA_DEFERRED_DELETE: u8 = WatchdogTimeoutAction::DeferredDelete.as_u8();
    /// Highest watchdog timeout action value permitted on predefined I/O connections (`2`).
    pub const WTA_MAX_IO_ACTION: u8 = WTA_AUTO_RESET;

    /// Watchdog interval multiplier applied to Expected Packet Rate (EPR).
    pub const WATCHDOG_MULTIPLIER: u64 = 4;
    /// Default Expected Packet Rate (ms) when a connection is allocated.
    pub const DEFAULT_EPR_MS: u16 = 2_500;
    /// Minimum initial pre-consumption timeout before first I/O command (ms).
    pub const PRE_CONSUMPTION_MS: u64 = 10_000;

    /// Allocation choice bit `0`: Predefined Explicit Messaging (`0x01`).
    pub const ALLOC_EXPLICIT: u8 = AllocationChoice::EXPLICIT.bits();
    /// Allocation choice bit `1`: Predefined Polled I/O (`0x02`).
    pub const ALLOC_POLL: u8 = AllocationChoice::POLL.bits();
    /// Allocation choice bit `2`: Predefined Bit-Strobe I/O (`0x04`).
    pub const ALLOC_BIT_STROBE: u8 = AllocationChoice::BIT_STROBE.bits();
    /// Allocation choice bit `3`: Predefined Multicast Polled I/O (`0x08`).
    pub const ALLOC_MULTICAST_POLL: u8 = AllocationChoice::MULTICAST_POLL.bits();
    /// Allocation choice bit `4`: Predefined Change-of-State I/O (`0x10`).
    pub const ALLOC_COS: u8 = AllocationChoice::COS.bits();
    /// Allocation choice bit `5`: Predefined Cyclic I/O (`0x20`).
    pub const ALLOC_CYCLIC: u8 = AllocationChoice::CYCLIC.bits();
    /// Allocation choice bit `6`: Suppress COS/Cyclic acknowledgment (`0x40`).
    pub const ALLOC_SUPPRESS_ACK: u8 = AllocationChoice::ACK_SUPPRESS.bits();
    /// Allocation choice mask covering Explicit, Poll, Bit-Strobe, and Multicast Poll (`0x0F`).
    pub const ALLOC_BASIC_MASK: u8 = AllocationChoice::BASIC_MASK.bits();
    /// Reserved bit `7` (`0x80`) disallowed in `DeviceNet` Allocation Choice bytes.
    pub const ALLOC_DISALLOWED_MASK: u8 = 0x80;
    /// UCMM Open Request message body format byte for 16-bit class / 16-bit instance (`16/16`).
    pub const UCMM_BODY_FORMAT_16_16: u8 = 2;
    /// Produced-connection transport trigger bit for Change-of-State (`0x10`).
    pub const IO_TRIGGER_COS: u8 = 0x10;
    /// Produced-connection transport trigger bit for Cyclic (`0x20`).
    pub const IO_TRIGGER_CYCLIC: u8 = 0x20;
    /// Produced-connection flag suppressing COS/Cyclic acknowledgments (`0x40`).
    pub const IO_UNACKNOWLEDGED: u8 = 0x40;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_predef_initial_comm_and_release_bits_match_vol3() {
        // Vol. 3 Ed. 1.16 Table 3-8.7: Group 2 predefined explicit uses 0x21.
        assert_eq!(connection::INIT_COMM_EXPLICIT_PREDEF, 0x21);

        // Vol. 3 Ed. 1.16 Table 3-5.5: RELEASE_MASTER_SLAVE (0x4C) must clear reserved bit 6 (0x40).
        let cos_suppressed =
            AllocationChoice::EXPLICIT | AllocationChoice::COS | AllocationChoice::ACK_SUPPRESS;
        assert_eq!(cos_suppressed.bits(), 0x51);
        assert_eq!(cos_suppressed.release_bits(), 0x11);

        let cyclic_suppressed =
            AllocationChoice::EXPLICIT | AllocationChoice::CYCLIC | AllocationChoice::ACK_SUPPRESS;
        assert_eq!(cyclic_suppressed.bits(), 0x61);
        assert_eq!(cyclic_suppressed.release_bits(), 0x21);

        let all = AllocationChoice::VALID_MASK;
        assert_eq!(all.release_bits(), 0x3F);
    }
}
