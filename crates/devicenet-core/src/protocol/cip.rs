//! Standard CIP general statuses, data types, identity status bitflags, and object constants.

use core::error::Error;
use core::fmt;
use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign};

/// Maximum valid `DeviceNet` MAC ID (`0..=63`, Vol. 3 §2-2).
pub const DEVICENET_MAC_ID_MAX: u8 = 63;

/// Standard `DeviceNet` out-of-box default MAC ID (`63`, Vol. 3 §5-4.2.1).
pub const DEVICENET_MAC_ID_OUT_OF_BOX: u8 = 63;

/// Error returned when converting an unrecognized byte into [`CipGeneralStatus`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidCipGeneralStatus(u8);

impl InvalidCipGeneralStatus {
    /// Returns the unrecognized raw CIP general status byte.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidCipGeneralStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown CIP general status 0x{:02x}", self.0)
    }
}

impl Error for InvalidCipGeneralStatus {}

/// Standard CIP General Status codes (CIP Vol. 1 Ed. 3.37 Appendix B Table B-1.1).
#[non_exhaustive]
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CipGeneralStatus {
    /// Service completed successfully (`0x00`).
    Success = 0x00,
    /// Connection-related service failed along the connection path (`0x01`).
    ConnectionFailure = 0x01,
    /// Resources needed to perform the requested service were unavailable (`0x02`).
    ResourceUnavailable = 0x02,
    /// Invalid parameter value detected in the service request (`0x03`).
    InvalidParameterValue = 0x03,
    /// Path segment identifier or syntax was not understood (`0x04`).
    PathSegmentError = 0x04,
    /// Path referenced an unknown object class, instance, or element (`0x05`).
    PathDestinationUnknown = 0x05,
    /// Only part of the expected data was transferred (`0x06`).
    PartialTransfer = 0x06,
    /// Messaging connection was lost (`0x07`).
    ConnectionLost = 0x07,
    /// Requested service is not implemented or defined for this class or instance (`0x08`).
    ServiceNotSupported = 0x08,
    /// Invalid attribute data was detected (`0x09`).
    InvalidAttributeValue = 0x09,
    /// An attribute in a Get/Set Attribute List response had a non-zero status (`0x0A`).
    AttributeListError = 0x0A,
    /// Object is already in the mode or state requested by the service (`0x0B`).
    AlreadyInRequestedMode = 0x0B,
    /// Object cannot perform the requested service in its current state (`0x0C`).
    ObjectStateConflict = 0x0C,
    /// Requested object instance already exists (`0x0D`).
    ObjectAlreadyExists = 0x0D,
    /// Request attempted to modify a non-modifiable attribute (`0x0E`).
    AttributeNotSettable = 0x0E,
    /// Permission or privilege check failed (`0x0F`).
    PrivilegeViolation = 0x0F,
    /// Device's current mode or state prohibits executing the requested service (`0x10`).
    DeviceStateConflict = 0x10,
    /// Response data exceeds the allocated reply buffer capacity (`0x11`).
    ReplyDataTooLarge = 0x11,
    /// Service specified an operation that would fragment a primitive value (`0x12`).
    FragmentationOfPrimitive = 0x12,
    /// Request did not supply enough data to perform the specified operation (`0x13`).
    NotEnoughData = 0x13,
    /// Attribute specified in the request is not supported (`0x14`).
    AttributeNotSupported = 0x14,
    /// Request supplied more data than expected (`0x15`).
    TooMuchData = 0x15,
    /// Specified object instance does not exist in the device (`0x16`).
    ObjectDoesNotExist = 0x16,
    /// Fragmentation sequence for this service is not currently active (`0x17`).
    FragmentationOutOfSeq = 0x17,
    /// Attribute data was not saved prior to the requested service (`0x18`).
    NoStoredAttributeData = 0x18,
    /// Non-volatile attribute storage failed before the service completed (`0x19`).
    StoreOperationFailure = 0x19,
    /// Request packet was too large for the destination network (`0x1A`).
    RoutingReqTooLarge = 0x1A,
    /// Response packet was too large for the originating network (`0x1B`).
    RoutingRspTooLarge = 0x1B,
    /// Attribute list did not contain a required attribute (`0x1C`).
    MissingAttrListEntry = 0x1C,
    /// Service is returning the list of attributes supplied with status information (`0x1D`).
    InvalidAttrValueList = 0x1D,
    /// An embedded service returned an error (`0x1E`).
    EmbeddedServiceError = 0x1E,
    /// Vendor-specific error occurred; see additional status for details (`0x1F`).
    VendorSpecificError = 0x1F,
    /// Parameter associated with the request was invalid (`0x20`).
    InvalidParameter = 0x20,
    /// Write-once value or medium has already been written (`0x21`).
    WriteOnceAlreadyWritten = 0x21,
    /// Invalid reply received; e.g., reply service code does not match request (`0x22`).
    InvalidReplyReceived = 0x22,
    /// Received message exceeded the destination buffer size (`0x23`).
    BufferOverflow = 0x23,
    /// Format of the received message is not supported (`0x24`).
    MessageFormatError = 0x24,
    /// Electronic key segment included in the path did not match (`0x25`).
    KeyFailureInPath = 0x25,
    /// Path size does not match the path segments supplied (`0x26`).
    PathSizeInvalid = 0x26,
    /// Attempt to set an attribute that is not settable at this time (`0x27`).
    UnexpectedAttrInList = 0x27,
    /// Member ID specified in the request does not exist (`0x28`).
    InvalidMemberId = 0x28,
    /// Request attempted to modify a non-modifiable member (`0x29`).
    MemberNotSettable = 0x29,
    /// General failure reported by a Group 2 Only server (`0x2A`).
    Group2OnlyGeneralFailure = 0x2A,
    /// CIP-to-Modbus translator received an unknown Modbus exception code (`0x2B`).
    UnknownModbusError = 0x2B,
    /// Request attempted to read a non-readable attribute (`0x2C`).
    AttributeNotGettable = 0x2C,
    /// Requested object instance cannot be deleted (`0x2D`).
    InstanceNotDeletable = 0x2D,
    /// Service is supported by the object, but not for the specified path (`0x2E`).
    SvcNotSupportedForPath = 0x2E,
}

impl CipGeneralStatus {
    /// Returns the raw CIP general status byte.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a standard CIP general status byte (`0x00..=0x2E`).
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0x00 => Some(Self::Success),
            0x01 => Some(Self::ConnectionFailure),
            0x02 => Some(Self::ResourceUnavailable),
            0x03 => Some(Self::InvalidParameterValue),
            0x04 => Some(Self::PathSegmentError),
            0x05 => Some(Self::PathDestinationUnknown),
            0x06 => Some(Self::PartialTransfer),
            0x07 => Some(Self::ConnectionLost),
            0x08 => Some(Self::ServiceNotSupported),
            0x09 => Some(Self::InvalidAttributeValue),
            0x0A => Some(Self::AttributeListError),
            0x0B => Some(Self::AlreadyInRequestedMode),
            0x0C => Some(Self::ObjectStateConflict),
            0x0D => Some(Self::ObjectAlreadyExists),
            0x0E => Some(Self::AttributeNotSettable),
            0x0F => Some(Self::PrivilegeViolation),
            0x10 => Some(Self::DeviceStateConflict),
            0x11 => Some(Self::ReplyDataTooLarge),
            0x12 => Some(Self::FragmentationOfPrimitive),
            0x13 => Some(Self::NotEnoughData),
            0x14 => Some(Self::AttributeNotSupported),
            0x15 => Some(Self::TooMuchData),
            0x16 => Some(Self::ObjectDoesNotExist),
            0x17 => Some(Self::FragmentationOutOfSeq),
            0x18 => Some(Self::NoStoredAttributeData),
            0x19 => Some(Self::StoreOperationFailure),
            0x1A => Some(Self::RoutingReqTooLarge),
            0x1B => Some(Self::RoutingRspTooLarge),
            0x1C => Some(Self::MissingAttrListEntry),
            0x1D => Some(Self::InvalidAttrValueList),
            0x1E => Some(Self::EmbeddedServiceError),
            0x1F => Some(Self::VendorSpecificError),
            0x20 => Some(Self::InvalidParameter),
            0x21 => Some(Self::WriteOnceAlreadyWritten),
            0x22 => Some(Self::InvalidReplyReceived),
            0x23 => Some(Self::BufferOverflow),
            0x24 => Some(Self::MessageFormatError),
            0x25 => Some(Self::KeyFailureInPath),
            0x26 => Some(Self::PathSizeInvalid),
            0x27 => Some(Self::UnexpectedAttrInList),
            0x28 => Some(Self::InvalidMemberId),
            0x29 => Some(Self::MemberNotSettable),
            0x2A => Some(Self::Group2OnlyGeneralFailure),
            0x2B => Some(Self::UnknownModbusError),
            0x2C => Some(Self::AttributeNotGettable),
            0x2D => Some(Self::InstanceNotDeletable),
            0x2E => Some(Self::SvcNotSupportedForPath),
            _ => None,
        }
    }

    /// Converts a [`crate::CipError`] into its corresponding [`CipGeneralStatus`].
    #[must_use]
    pub const fn from_error(err: crate::CipError) -> Self {
        match err {
            crate::CipError::ConnectionFailure => Self::ConnectionFailure,
            crate::CipError::ResourceUnavailable => Self::ResourceUnavailable,
            crate::CipError::PathSegmentError => Self::PathSegmentError,
            crate::CipError::PathDestinationUnknown => Self::PathDestinationUnknown,
            crate::CipError::ServiceNotSupported => Self::ServiceNotSupported,
            crate::CipError::InvalidAttributeValue => Self::InvalidAttributeValue,
            crate::CipError::AlreadyInRequestedMode => Self::AlreadyInRequestedMode,
            crate::CipError::ObjectStateConflict => Self::ObjectStateConflict,
            crate::CipError::AttributeNotSettable => Self::AttributeNotSettable,
            crate::CipError::DeviceStateConflict => Self::DeviceStateConflict,
            crate::CipError::ReplyDataTooLarge => Self::ReplyDataTooLarge,
            crate::CipError::NotEnoughData => Self::NotEnoughData,
            crate::CipError::AttributeNotSupported => Self::AttributeNotSupported,
            crate::CipError::TooMuchData => Self::TooMuchData,
            crate::CipError::ObjectDoesNotExist => Self::ObjectDoesNotExist,
            crate::CipError::StoreOperationFailure => Self::StoreOperationFailure,
            crate::CipError::EmbeddedServiceError => Self::EmbeddedServiceError,
            crate::CipError::VendorSpecificError => Self::VendorSpecificError,
            crate::CipError::InvalidParameter => Self::InvalidParameter,
            crate::CipError::PathSizeInvalid => Self::PathSizeInvalid,
            crate::CipError::AttributeNotGettable => Self::AttributeNotGettable,
        }
    }
}

impl From<crate::CipError> for CipGeneralStatus {
    fn from(err: crate::CipError) -> Self {
        Self::from_error(err)
    }
}

impl From<CipGeneralStatus> for u8 {
    fn from(status: CipGeneralStatus) -> Self {
        status.as_u8()
    }
}

impl TryFrom<u8> for CipGeneralStatus {
    type Error = InvalidCipGeneralStatus;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(InvalidCipGeneralStatus(raw))
    }
}

/// Error returned when converting an unrecognized byte into [`CipDataType`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidCipDataType(u8);

impl InvalidCipDataType {
    /// Returns the unrecognized raw CIP elementary data type code.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidCipDataType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown CIP data type 0x{:02x}", self.0)
    }
}

impl Error for InvalidCipDataType {}

/// Standard CIP Elementary Data Type codes (CIP Vol. 1 Ed. 3.37 Appendix C Table C-6.1).
#[non_exhaustive]
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CipDataType {
    /// 64-bit unsigned time value in microseconds (`0xC0`).
    Utime = 0xC0,
    /// Logical boolean (`0` = false, `1` = true, `0xC1`).
    Bool = 0xC1,
    /// Signed 8-bit integer (`i8`, `0xC2`).
    Sint = 0xC2,
    /// Signed 16-bit little-endian integer (`i16`, `0xC3`).
    Int = 0xC3,
    /// Signed 32-bit little-endian integer (`i32`, `0xC4`).
    Dint = 0xC4,
    /// Signed 64-bit little-endian integer (`i64`, `0xC5`).
    Lint = 0xC5,
    /// Unsigned 8-bit integer (`u8`, `0xC6`).
    Usint = 0xC6,
    /// Unsigned 16-bit little-endian integer (`u16`, `0xC7`).
    Uint = 0xC7,
    /// Unsigned 32-bit little-endian integer (`u32`, `0xC8`).
    Udint = 0xC8,
    /// Unsigned 64-bit little-endian integer (`u64`, `0xC9`).
    Ulint = 0xC9,
    /// 32-bit IEEE 754 single-precision floating point (`f32`, `0xCA`).
    Real = 0xCA,
    /// 64-bit IEEE 754 double-precision floating point (`f64`, `0xCB`).
    Lreal = 0xCB,
    /// Unsigned 64-bit system time in nanoseconds (`0xCC`).
    Stime = 0xCC,
    /// Date value (`0xCD`).
    Date = 0xCD,
    /// Time of day (`0xCE`).
    TimeOfDay = 0xCE,
    /// Combined date and time (`0xCF`).
    DateAndTime = 0xCF,
    /// Character string with 2-byte length prefix (`0xD0`).
    String = 0xD0,
    /// 8-bit bit string (`0xD1`).
    Byte = 0xD1,
    /// 16-bit bit string (`0xD2`).
    Word = 0xD2,
    /// 32-bit bit string (`0xD3`).
    Dword = 0xD3,
    /// 64-bit bit string (`0xD4`).
    Lword = 0xD4,
    /// 2-byte-per-character string (`0xD5`).
    String2 = 0xD5,
    /// High-resolution duration in microseconds (`0xD6`).
    Ftime = 0xD6,
    /// Signed 64-bit duration in microseconds (`0xD7`).
    Ltime = 0xD7,
    /// Signed 16-bit duration in milliseconds (`0xD8`).
    Itime = 0xD8,
    /// N-byte-per-character string (`0xD9`).
    StringN = 0xD9,
    /// Character string with 1-byte length prefix (`0xDA`).
    ShortString = 0xDA,
    /// Signed 32-bit duration in milliseconds (`0xDB`).
    Time = 0xDB,
    /// CIP encoded path segments (`0xDC`).
    Epath = 0xDC,
    /// Engineering unit code (`0xDD`).
    Engunit = 0xDD,
    /// International character string (`0xDE`).
    StringI = 0xDE,
    /// 64-bit signed time in nanoseconds (`0xDF`).
    Ntime = 0xDF,
}

impl CipDataType {
    /// Returns the raw CIP elementary data type code byte.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a standard CIP elementary data type code (`0xC0..=0xDF`).
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0xC0 => Some(Self::Utime),
            0xC1 => Some(Self::Bool),
            0xC2 => Some(Self::Sint),
            0xC3 => Some(Self::Int),
            0xC4 => Some(Self::Dint),
            0xC5 => Some(Self::Lint),
            0xC6 => Some(Self::Usint),
            0xC7 => Some(Self::Uint),
            0xC8 => Some(Self::Udint),
            0xC9 => Some(Self::Ulint),
            0xCA => Some(Self::Real),
            0xCB => Some(Self::Lreal),
            0xCC => Some(Self::Stime),
            0xCD => Some(Self::Date),
            0xCE => Some(Self::TimeOfDay),
            0xCF => Some(Self::DateAndTime),
            0xD0 => Some(Self::String),
            0xD1 => Some(Self::Byte),
            0xD2 => Some(Self::Word),
            0xD3 => Some(Self::Dword),
            0xD4 => Some(Self::Lword),
            0xD5 => Some(Self::String2),
            0xD6 => Some(Self::Ftime),
            0xD7 => Some(Self::Ltime),
            0xD8 => Some(Self::Itime),
            0xD9 => Some(Self::StringN),
            0xDA => Some(Self::ShortString),
            0xDB => Some(Self::Time),
            0xDC => Some(Self::Epath),
            0xDD => Some(Self::Engunit),
            0xDE => Some(Self::StringI),
            0xDF => Some(Self::Ntime),
            _ => None,
        }
    }
}

impl From<CipDataType> for u8 {
    fn from(ty: CipDataType) -> Self {
        ty.as_u8()
    }
}

impl TryFrom<u8> for CipDataType {
    type Error = InvalidCipDataType;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(InvalidCipDataType(raw))
    }
}

/// Error returned when converting an unrecognized Extended Device Status code (`> 8`).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidIdentityExtStatus(u16);

impl InvalidIdentityExtStatus {
    /// Returns the unrecognized 4-bit Extended Device Status value.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }
}

impl fmt::Display for InvalidIdentityExtStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown identity extended status {}", self.0)
    }
}

impl Error for InvalidIdentityExtStatus {}

/// Identity Object (`0x01/1/5`) Extended Device Status values (bits `4..=7`, CIP Vol. 1 Table 5A-2.6).
#[non_exhaustive]
#[repr(u16)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum IdentityExtStatus {
    /// Self-testing or unknown (`0`).
    #[default]
    SelfTesting = 0,
    /// Firmware update in progress (`1`).
    FirmwareUpdate = 1,
    /// At least one faulted I/O connection (`2`).
    IoFault = 2,
    /// No I/O connections established (`3`).
    NoIo = 3,
    /// Non-volatile configuration is invalid (`4`).
    NvmInvalid = 4,
    /// Major fault — bit 10 or bit 11 is set (`5`).
    MajorFault = 5,
    /// At least one I/O connection in run mode (`6`).
    IoRun = 6,
    /// At least one I/O connection established, all in idle mode (`7`).
    IoIdle = 7,
    /// Reserved / not applicable (`8`).
    NotApplicable = 8,
}

impl IdentityExtStatus {
    /// Returns the unshifted 4-bit Extended Device Status code (`0..=8`).
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self as u16
    }

    /// Decodes an unshifted 4-bit Extended Device Status code (`0..=8`).
    #[must_use]
    pub const fn from_u16(raw: u16) -> Option<Self> {
        match raw {
            0 => Some(Self::SelfTesting),
            1 => Some(Self::FirmwareUpdate),
            2 => Some(Self::IoFault),
            3 => Some(Self::NoIo),
            4 => Some(Self::NvmInvalid),
            5 => Some(Self::MajorFault),
            6 => Some(Self::IoRun),
            7 => Some(Self::IoIdle),
            8 => Some(Self::NotApplicable),
            _ => None,
        }
    }
}

impl From<IdentityExtStatus> for u16 {
    fn from(status: IdentityExtStatus) -> Self {
        status.as_u16()
    }
}

impl TryFrom<u16> for IdentityExtStatus {
    type Error = InvalidIdentityExtStatus;

    fn try_from(raw: u16) -> Result<Self, Self::Error> {
        Self::from_u16(raw).ok_or(InvalidIdentityExtStatus(raw))
    }
}

/// Typed bitflags for the Identity Object (`0x01/1/5`) 16-bit Status word (CIP Vol. 1 §5A-2.3.5).
///
/// # Examples
///
/// ```
/// use devicenet_core::protocol::{IdentityExtStatus, IdentityStatus};
///
/// let status = (IdentityStatus::OWNED | IdentityStatus::CONFIGURED)
///     .with_extended(IdentityExtStatus::IoRun);
/// assert!(status.contains(IdentityStatus::OWNED));
/// assert_eq!(status.extended(), Some(IdentityExtStatus::IoRun));
/// assert_eq!(status.bits(), 0x0065);
/// ```
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct IdentityStatus(u16);

impl IdentityStatus {
    /// No status flags set (`0x0000`).
    pub const EMPTY: Self = Self(0x0000);
    /// Bit `0`: device currently has a master owner (`0x0001`).
    pub const OWNED: Self = Self(0x0001);
    /// Bit `2`: device application has been configured beyond out-of-box defaults (`0x0004`).
    pub const CONFIGURED: Self = Self(0x0004);
    /// Bits `4..=7`: mask for the Extended Device Status nibble (`0x00F0`).
    pub const EXTENDED_MASK: u16 = 0x00F0;
    /// Bit shift of the Extended Device Status nibble (`4`).
    pub const EXTENDED_SHIFT: u16 = 4;
    /// Bit `8`: minor recoverable fault detected (`0x0100`).
    pub const MINOR_RECOVERABLE_FAULT: Self = Self(0x0100);
    /// Bit `9`: minor unrecoverable fault detected (`0x0200`).
    pub const MINOR_UNRECOVERABLE_FAULT: Self = Self(0x0200);
    /// Bit `10`: major recoverable fault detected (`0x0400`).
    pub const MAJOR_RECOVERABLE_FAULT: Self = Self(0x0400);
    /// Bit `11`: major unrecoverable fault detected (`0x0800`).
    pub const MAJOR_UNRECOVERABLE_FAULT: Self = Self(0x0800);
    /// Mask of bits controllable by application dictionaries (`Configured` + fault bits `8..=11`).
    pub const APPLICATION_MASK: Self = Self(0x0F04);

    /// Wraps a raw 16-bit CIP `Identity.Status` word.
    #[must_use]
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    /// Returns the raw 16-bit CIP `Identity.Status` word.
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Returns `true` when no bits are set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` if every flag in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Returns `true` if any flag in `other` is set in `self`.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    /// Returns the bitwise OR of `self` and `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns the bitwise AND of `self` and `other`.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Returns `self` with all flags in `other` cleared.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Returns `self` with the Extended Device Status nibble (`bits 4..=7`) replaced by `ext`.
    #[must_use]
    pub const fn with_extended(self, ext: IdentityExtStatus) -> Self {
        Self((self.0 & !Self::EXTENDED_MASK) | (ext.as_u16() << Self::EXTENDED_SHIFT))
    }

    /// Returns the raw 4-bit Extended Device Status field (`bits 4..=7`).
    #[must_use]
    pub const fn extended_raw(self) -> u16 {
        (self.0 & Self::EXTENDED_MASK) >> Self::EXTENDED_SHIFT
    }

    /// Decodes the Extended Device Status nibble (`bits 4..=7`), or `None` if vendor/reserved.
    #[must_use]
    pub const fn extended(self) -> Option<IdentityExtStatus> {
        IdentityExtStatus::from_u16(self.extended_raw())
    }
}

impl From<IdentityStatus> for u16 {
    fn from(status: IdentityStatus) -> Self {
        status.bits()
    }
}

impl From<u16> for IdentityStatus {
    fn from(bits: u16) -> Self {
        Self::from_bits(bits)
    }
}

impl BitOr for IdentityStatus {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for IdentityStatus {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

impl BitAnd for IdentityStatus {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        self.intersection(rhs)
    }
}

impl BitAndAssign for IdentityStatus {
    fn bitand_assign(&mut self, rhs: Self) {
        *self = self.intersection(rhs);
    }
}

impl fmt::LowerHex for IdentityStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, f)
    }
}

impl fmt::UpperHex for IdentityStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::UpperHex::fmt(&self.0, f)
    }
}

impl fmt::Binary for IdentityStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Binary::fmt(&self.0, f)
    }
}

pub mod class_id {
    //! Standard CIP Class IDs used across the `DeviceNet` core and device layers.

    /// Identity Object (CIP Vol. 1 §5A-2).
    pub const IDENTITY: u16 = 0x01;
    /// Message Router Object (CIP Vol. 1 §5A-3).
    pub const MESSAGE_ROUTER: u16 = 0x02;
    /// `DeviceNet` Object (`DeviceNet` Vol. 3 §5-4).
    pub const DEVICENET: u16 = 0x03;
    /// Assembly Object (CIP Vol. 1 §5A-5).
    pub const ASSEMBLY: u16 = 0x04;
    /// Connection Object (CIP Vol. 1 §3-4).
    pub const CONNECTION: u16 = 0x05;
    /// Connection Manager Object (CIP Vol. 1 §3-5).
    pub const CONNECTION_MANAGER: u16 = 0x06;
    /// Acknowledge Handler Object (CIP Vol. 1 §5A-31).
    pub const ACK_HANDLER: u16 = 0x2B;
}

pub mod service {
    //! Standard CIP and `DeviceNet` explicit service codes (CIP Vol. 1 Appendix A, Vol. 3 §2-7.3).

    /// `Get_Attributes_All` (`0x01`, CIP Vol. 1 §A-4.1).
    pub const GET_ATTRIBUTES_ALL: u8 = 0x01;
    /// `Set_Attributes_All` (`0x02`, CIP Vol. 1 §A-4.2).
    pub const SET_ATTRIBUTES_ALL: u8 = 0x02;
    /// `Get_Attribute_List` (`0x03`, CIP Vol. 1 §A-4.3).
    pub const GET_ATTRIBUTE_LIST: u8 = 0x03;
    /// `Set_Attribute_List` (`0x04`, CIP Vol. 1 §A-4.4).
    pub const SET_ATTRIBUTE_LIST: u8 = 0x04;
    /// Reset (`0x05`, CIP Vol. 1 §A-4.5).
    pub const RESET: u8 = 0x05;
    /// Start (`0x06`, CIP Vol. 1 §A-4.6).
    pub const START: u8 = 0x06;
    /// Stop (`0x07`, CIP Vol. 1 §A-4.7).
    pub const STOP: u8 = 0x07;
    /// Create (`0x08`, CIP Vol. 1 §A-4.8).
    pub const CREATE: u8 = 0x08;
    /// Delete (`0x09`, CIP Vol. 1 §A-4.9).
    pub const DELETE: u8 = 0x09;
    /// `Multiple_Service_Packet` (`0x0A`, CIP Vol. 1 §A-4.10).
    pub const MULTIPLE_SERVICE_PACKET: u8 = 0x0A;
    /// `Apply_Attributes` (`0x0D`, CIP Vol. 1 §A-4.11).
    pub const APPLY_ATTRIBUTES: u8 = 0x0D;
    /// `Get_Attribute_Single` (`0x0E`, CIP Vol. 1 §A-4.12).
    pub const GET_ATTRIBUTE_SINGLE: u8 = 0x0E;
    /// `Set_Attribute_Single` (`0x10`, CIP Vol. 1 §A-4.13).
    pub const SET_ATTRIBUTE_SINGLE: u8 = 0x10;
    /// `Find_Next_Object_Instance` (`0x11`, CIP Vol. 1 §A-4.14).
    pub const FIND_NEXT_OBJECT_INSTANCE: u8 = 0x11;
    /// `Error_Response` unshifted service base (`0x14`, `DeviceNet` Vol. 3 §2-7.3.4).
    pub const ERROR_RESPONSE_BASE: u8 = 0x14;
    /// Restore (`0x15`, CIP Vol. 1 §A-4.15).
    pub const RESTORE: u8 = 0x15;
    /// Save (`0x16`, CIP Vol. 1 §A-4.16).
    pub const SAVE: u8 = 0x16;
    /// `No_Operation` (`0x17`, CIP Vol. 1 §A-4.17).
    pub const NOP: u8 = 0x17;
    /// `Get_Member` (`0x18`, CIP Vol. 1 §A-4.18).
    pub const GET_MEMBER: u8 = 0x18;
    /// `Set_Member` (`0x19`, CIP Vol. 1 §A-4.19).
    pub const SET_MEMBER: u8 = 0x19;
    /// `Insert_Member` (`0x1A`, CIP Vol. 1 §A-4.20).
    pub const INSERT_MEMBER: u8 = 0x1A;
    /// `Remove_Member` (`0x1B`, CIP Vol. 1 §A-4.21).
    pub const REMOVE_MEMBER: u8 = 0x1B;
    /// `Group_Sync` (`0x1C`, CIP Vol. 1 §A-4.22).
    pub const GROUP_SYNC: u8 = 0x1C;
    /// `Get_Connection_Point_Member_List` (`0x1D`, CIP Vol. 1 §A-4.23).
    pub const GET_CONN_POINT_MEMBER_LIST: u8 = 0x1D;
    /// `Allocate_Master/Slave_Connection_Set` (`0x4B`, Vol. 3 §3-5.1).
    pub const ALLOCATE_MASTER_SLAVE: u8 = 0x4B;
    /// `Release_Group_2_Identifier_Set` (`0x4C`, Vol. 3 §3-5.3).
    pub const RELEASE_MASTER_SLAVE: u8 = 0x4C;
    /// `Clear_Diagnostics` (`0x4D`, Vol. 3 §5-4.4).
    pub const CLEAR_DIAGNOSTICS: u8 = 0x4D;
    /// UCMM Open Request service code (`0x4B`, Vol. 3 §2-7.2.1).
    pub const UCMM_OPEN: u8 = 0x4B;
    /// UCMM Close Request service code (`0x4C`, Vol. 3 §2-7.2.4).
    pub const UCMM_CLOSE: u8 = 0x4C;
    /// `Perform_Diagnostics` (`0x4E`, CIP Vol. 1 §5A-35.4.5).
    pub const PERFORM_DIAGNOSTICS: u8 = 0x4E;
    /// Reply bit set on the request service code in CIP responses (`0x80`, Vol. 3 §2-7.3.3).
    pub const REPLY_BIT: u8 = 0x80;
    /// `Error_Response` service code (`0x14 | 0x80`, Vol. 3 §2-7.3.4).
    pub const ERROR_RESPONSE: u8 = ERROR_RESPONSE_BASE | REPLY_BIT;
    /// Positive UCMM Open reply service code (`0x4B | 0x80`, Vol. 3 §2-7.2.2).
    pub const UCMM_OPEN_REPLY: u8 = UCMM_OPEN | REPLY_BIT;
    /// Positive UCMM Close reply service code (`0x4C | 0x80`, Vol. 3 §2-7.2.5).
    pub const UCMM_CLOSE_REPLY: u8 = UCMM_CLOSE | REPLY_BIT;
}

pub mod general_status {
    //! CIP General Status byte constants (CIP Vol. 1 Table B-1.1) matching [`crate::CipError`].

    use super::CipGeneralStatus;

    /// Service completed successfully (`0x00`).
    pub const SUCCESS: u8 = CipGeneralStatus::Success.as_u8();
    /// Connection-related service failed (`0x01`).
    pub const CONNECTION_FAILURE: u8 = CipGeneralStatus::ConnectionFailure.as_u8();
    /// Needed resources for the service were unavailable (`0x02`).
    pub const RESOURCE_UNAVAILABLE: u8 = CipGeneralStatus::ResourceUnavailable.as_u8();
    /// Path segment identifier or syntax was not understood (`0x04`).
    pub const PATH_SEGMENT_ERROR: u8 = CipGeneralStatus::PathSegmentError.as_u8();
    /// Referenced class, instance, or attribute was not found (`0x05`).
    pub const PATH_DESTINATION_UNKNOWN: u8 = CipGeneralStatus::PathDestinationUnknown.as_u8();
    /// Requested service is not supported for this class or instance (`0x08`).
    pub const SERVICE_NOT_SUPPORTED: u8 = CipGeneralStatus::ServiceNotSupported.as_u8();
    /// Invalid attribute data was detected (`0x09`).
    pub const INVALID_ATTRIBUTE_VALUE: u8 = CipGeneralStatus::InvalidAttributeValue.as_u8();
    /// Object is already in the requested mode or state (`0x0B`).
    pub const ALREADY_IN_REQUESTED_MODE: u8 = CipGeneralStatus::AlreadyInRequestedMode.as_u8();
    /// Object cannot perform the requested service in its current state (`0x0C`).
    pub const OBJECT_STATE_CONFLICT: u8 = CipGeneralStatus::ObjectStateConflict.as_u8();
    /// Request attempted to modify a non-modifiable attribute (`0x0E`).
    pub const ATTRIBUTE_NOT_SETTABLE: u8 = CipGeneralStatus::AttributeNotSettable.as_u8();
    /// Device state prohibits executing the requested service (`0x10`).
    pub const DEVICE_STATE_CONFLICT: u8 = CipGeneralStatus::DeviceStateConflict.as_u8();
    /// Response data exceeds the reply buffer capacity (`0x11`).
    pub const REPLY_DATA_TOO_LARGE: u8 = CipGeneralStatus::ReplyDataTooLarge.as_u8();
    /// Request did not supply enough data for the operation (`0x13`).
    pub const NOT_ENOUGH_DATA: u8 = CipGeneralStatus::NotEnoughData.as_u8();
    /// Specified attribute is not supported (`0x14`).
    pub const ATTRIBUTE_NOT_SUPPORTED: u8 = CipGeneralStatus::AttributeNotSupported.as_u8();
    /// Request supplied more data than expected (`0x15`).
    pub const TOO_MUCH_DATA: u8 = CipGeneralStatus::TooMuchData.as_u8();
    /// Specified object instance does not exist (`0x16`).
    pub const OBJECT_DOES_NOT_EXIST: u8 = CipGeneralStatus::ObjectDoesNotExist.as_u8();
    /// Non-volatile attribute storage failed (`0x19`).
    pub const STORE_OPERATION_FAILURE: u8 = CipGeneralStatus::StoreOperationFailure.as_u8();
    /// An embedded service returned an error (`0x1E`).
    pub const EMBEDDED_SERVICE_ERROR: u8 = CipGeneralStatus::EmbeddedServiceError.as_u8();
    /// Vendor-specific error occurred (`0x1F`).
    pub const VENDOR_SPECIFIC_ERROR: u8 = CipGeneralStatus::VendorSpecificError.as_u8();
    /// Service request parameter was invalid (`0x20`).
    pub const INVALID_PARAMETER: u8 = CipGeneralStatus::InvalidParameter.as_u8();
    /// Request path size is invalid (`0x26`).
    pub const PATH_SIZE_INVALID: u8 = CipGeneralStatus::PathSizeInvalid.as_u8();
    /// Request attempted to read a non-readable attribute (`0x2C`).
    pub const ATTRIBUTE_NOT_GETTABLE: u8 = CipGeneralStatus::AttributeNotGettable.as_u8();
}

pub mod attr {
    //! Standard CIP object class and instance attribute ID constants.

    /// Class (instance 0) Revision attribute (`1`).
    pub const CLASS_REVISION: u16 = 1;
    /// Class (instance 0) Max Instance attribute (`2`).
    pub const CLASS_MAX_INSTANCE: u16 = 2;
    /// Class (instance 0) Number of Instances attribute (`3`).
    pub const CLASS_NUM_INSTANCES: u16 = 3;

    pub mod identity {
        //! Identity Object (`0x01`) instance attribute IDs (CIP Vol. 1 §5A-2.3).

        /// ODVA-assigned Vendor ID (`1`).
        pub const VENDOR_ID: u16 = 1;
        /// CIP general device type code (`2`).
        pub const DEVICE_TYPE: u16 = 2;
        /// Vendor-assigned product code (`3`).
        pub const PRODUCT_CODE: u16 = 3;
        /// Major and minor revision bytes (`4`).
        pub const REVISION: u16 = 4;
        /// 16-bit device status word (`5`).
        pub const STATUS: u16 = 5;
        /// 32-bit device serial number (`6`).
        pub const SERIAL_NUMBER: u16 = 6;
        /// Short product name string (`7`).
        pub const PRODUCT_NAME: u16 = 7;
    }

    pub mod message_router {
        //! Message Router (`0x02`) instance attribute IDs (CIP Vol. 1 §5A-3.3).

        /// Supported CIP object class ID list (`1`).
        pub const OBJECT_LIST: u16 = 1;
        /// Maximum number of connections supported (`2`).
        pub const NUMBER_AVAILABLE: u16 = 2;
        /// Number of currently active connections (`3`).
        pub const NUMBER_ACTIVE: u16 = 3;
        /// List of currently active connection instance IDs (`4`).
        pub const ACTIVE_CONNECTIONS: u16 = 4;
    }

    pub mod devicenet {
        //! `DeviceNet` Object (`0x03`) instance attribute IDs (Vol. 3 §5-4.2).

        /// Node MAC ID (`0..=63`, attr `1`).
        pub const MAC_ID: u16 = 1;
        /// CAN bit rate code (`0..=2`, attr `2`).
        pub const BAUD_RATE: u16 = 2;
        /// Bus-Off Interrupt behavior selector (`3`).
        pub const BOI: u16 = 3;
        /// Bus-off event counter (`4`).
        pub const BUS_OFF_COUNTER: u16 = 4;
        /// Master/Slave allocation choice and master MAC ID (`5`).
        pub const ALLOCATION_INFO: u16 = 5;
        /// MAC ID hardware switch changed flag (`6`).
        pub const MAC_SWITCH_CHANGED: u16 = 6;
        /// Baud-rate hardware switch changed flag (`7`).
        pub const BAUD_SWITCH_CHANGED: u16 = 7;
        /// Live MAC ID hardware switch value (`8`).
        pub const MAC_SWITCH_VALUE: u16 = 8;
        /// Live baud-rate hardware switch value (`9`).
        pub const BAUD_SWITCH_VALUE: u16 = 9;
    }

    pub mod assembly {
        //! Assembly Object (`0x04`) instance attribute IDs (CIP Vol. 1 §5A-5.3).

        /// Packed assembly I/O payload bytes (`3`).
        pub const DATA: u16 = 3;
        /// Byte length of the assembly `Data` attribute (`4`).
        pub const SIZE: u16 = 4;
    }

    pub mod connection {
        //! Connection Object (`0x05`) instance attribute IDs (CIP Vol. 1 §3-4.3).

        /// Current connection state (`1`).
        pub const STATE: u16 = 1;
        /// Connection instance type (`2`).
        pub const INSTANCE_TYPE: u16 = 2;
        /// Transport class and production trigger (`3`).
        pub const TRANSPORT_CLASS_TRIGGER: u16 = 3;
        /// Produced 11-bit CAN connection identifier (`4`).
        pub const PRODUCED_CONN_ID: u16 = 4;
        /// Consumed 11-bit CAN connection identifier (`5`).
        pub const CONSUMED_CONN_ID: u16 = 5;
        /// Initial communication characteristics byte (`6`).
        pub const INITIAL_COMM_CHAR: u16 = 6;
        /// Maximum produced data size in bytes (`7`).
        pub const PRODUCED_CONN_SIZE: u16 = 7;
        /// Maximum consumed data size in bytes (`8`).
        pub const CONSUMED_CONN_SIZE: u16 = 8;
        /// Expected Packet Rate (EPR) in milliseconds (`9`).
        pub const EXPECTED_PACKET_RATE: u16 = 9;
        /// Watchdog timeout action selector (`12`).
        pub const WATCHDOG_TIMEOUT_ACTION: u16 = 12;
        /// Byte length of `produced_connection_path` (`13`).
        pub const PRODUCED_CONN_PATH_LEN: u16 = 13;
        /// Produced connection EPATH (`14`).
        pub const PRODUCED_CONN_PATH: u16 = 14;
        /// Byte length of `consumed_connection_path` (`15`).
        pub const CONSUMED_CONN_PATH_LEN: u16 = 15;
        /// Consumed connection EPATH (`16`).
        pub const CONSUMED_CONN_PATH: u16 = 16;
        /// Production inhibit time in milliseconds (`17`).
        pub const PRODUCED_INHIBIT_TIME: u16 = 17;
    }

    pub mod ack_handler {
        //! Acknowledge Handler (`0x2B`) instance attribute IDs (CIP Vol. 1 §5A-31.3 Table 5A-31.3).

        /// Acknowledgment retry timeout in milliseconds (`1`).
        pub const ACK_TIMER: u16 = 1;
        /// Maximum retry count before faulting (`2`).
        pub const RETRY_LIMIT: u16 = 2;
        /// Associated COS/Cyclic producing connection instance ID (`3`).
        pub const COS_PRODUCING_CONN_INST: u16 = 3;
        /// Maximum number of entries in `ack_list` (`4`).
        pub const ACK_LIST_SIZE: u16 = 4;
        /// List of pending acknowledgment entries (`5`).
        pub const ACK_LIST: u16 = 5;
        /// Maximum number of entries in `data_with_ack_path_list` (`6`).
        pub const DATA_WITH_ACK_PATH_LIST_SIZE: u16 = 6;
        /// List of paths for data-with-acknowledgment messages (`7`).
        pub const DATA_WITH_ACK_PATH_LIST: u16 = 7;
    }
}

pub mod identity_status {
    //! Identity Object (`0x01/1/5`) Status word bitmasks and limits (CIP Vol. 1 §5A-2.3.5).

    use super::{IdentityExtStatus, IdentityStatus};

    /// Bit `0`: device currently has a master owner (`0x0001`).
    pub const OWNED: u16 = IdentityStatus::OWNED.bits();
    /// Bit `2`: device application is configured (`0x0004`).
    pub const CONFIGURED: u16 = IdentityStatus::CONFIGURED.bits();
    /// Bits `4..=7`: mask for the Extended Device Status field (`0x00F0`).
    pub const EXTENDED_MASK: u16 = IdentityStatus::EXTENDED_MASK;
    /// Bit shift for the Extended Device Status field (`4`).
    pub const EXTENDED_SHIFT: u16 = IdentityStatus::EXTENDED_SHIFT;
    /// Bit `8`: minor recoverable fault (`0x0100`).
    pub const MINOR_RECOVERABLE_FAULT: u16 = IdentityStatus::MINOR_RECOVERABLE_FAULT.bits();
    /// Bit `9`: minor unrecoverable fault (`0x0200`).
    pub const MINOR_UNRECOVERABLE_FAULT: u16 = IdentityStatus::MINOR_UNRECOVERABLE_FAULT.bits();
    /// Bit `10`: major recoverable fault (`0x0400`).
    pub const MAJOR_RECOVERABLE_FAULT: u16 = IdentityStatus::MAJOR_RECOVERABLE_FAULT.bits();
    /// Bit `11`: major unrecoverable fault (`0x0800`).
    pub const MAJOR_UNRECOVERABLE_FAULT: u16 = IdentityStatus::MAJOR_UNRECOVERABLE_FAULT.bits();
    /// Bits controllable by application dictionaries (`Configured` + fault bits `8..=11`).
    pub const APPLICATION_MASK: u16 = IdentityStatus::APPLICATION_MASK.bits();

    /// Extended Device Status (bits `4..=7`): self-testing or unknown (`0`).
    pub const EXT_SELF_TESTING: u16 = IdentityExtStatus::SelfTesting.as_u16();
    /// Extended Device Status (bits `4..=7`): firmware update in progress (`1`).
    pub const EXT_FIRMWARE_UPDATE: u16 = IdentityExtStatus::FirmwareUpdate.as_u16();
    /// Extended Device Status (bits `4..=7`): at least one faulted I/O connection (`2`).
    pub const EXT_IO_FAULT: u16 = IdentityExtStatus::IoFault.as_u16();
    /// Extended Device Status (bits `4..=7`): no I/O connections established (`3`).
    pub const EXT_NO_IO: u16 = IdentityExtStatus::NoIo.as_u16();
    /// Extended Device Status (bits `4..=7`): non-volatile configuration invalid (`4`).
    pub const EXT_NVM_INVALID: u16 = IdentityExtStatus::NvmInvalid.as_u16();
    /// Extended Device Status (bits `4..=7`): major fault — bit 10 or bit 11 set (`5`).
    pub const EXT_MAJOR_FAULT: u16 = IdentityExtStatus::MajorFault.as_u16();
    /// Extended Device Status (bits `4..=7`): at least one I/O connection in run mode (`6`).
    pub const EXT_IO_RUN: u16 = IdentityExtStatus::IoRun.as_u16();
    /// Extended Device Status (bits `4..=7`): I/O connections established, all idle (`7`).
    pub const EXT_IO_IDLE: u16 = IdentityExtStatus::IoIdle.as_u16();

    /// Maximum Identity Product Name in ISO-8859-1 octets, excluding the
    /// length prefix (CIP Vol. 1 §§5A-2.3.1.7 and C-2.1.2).
    pub const MAX_PRODUCT_NAME_LEN: usize = 32;
}

pub mod epath {
    //! CIP packed and padded logical EPATH segment codes (CIP Vol. 1 Appendix C §C-1.4.2).

    /// Segment format bit (`0x01`) switching an 8-bit logical segment to 16-bit width.
    pub const WIDTH_16_BIT: u8 = 0x01;
    /// 8-bit Logical Class ID segment header (`0x20`).
    pub const LOGICAL_CLASS_8: u8 = 0x20;
    /// 16-bit Logical Class ID segment header (`0x21`).
    pub const LOGICAL_CLASS_16: u8 = 0x21;
    /// 8-bit Logical Instance ID segment header (`0x24`).
    pub const LOGICAL_INSTANCE_8: u8 = 0x24;
    /// 16-bit Logical Instance ID segment header (`0x25`).
    pub const LOGICAL_INSTANCE_16: u8 = 0x25;
    /// 32-bit Logical Instance ID segment header (`0x26`).
    pub const LOGICAL_INSTANCE_32: u8 = 0x26;
    /// 8-bit Logical Connection Point segment header (`0x2C`).
    pub const LOGICAL_CONNECTION_POINT_8: u8 = 0x2c;
    /// 16-bit Logical Connection Point segment header (`0x2D`).
    pub const LOGICAL_CONNECTION_POINT_16: u8 = 0x2d;
    /// 32-bit Logical Connection Point segment header (`0x2E`).
    pub const LOGICAL_CONNECTION_POINT_32: u8 = 0x2e;
    /// 8-bit Logical Attribute ID segment header (`0x30`).
    pub const LOGICAL_ATTR_8: u8 = 0x30;
    /// 16-bit Logical Attribute ID segment header (`0x31`).
    pub const LOGICAL_ATTR_16: u8 = 0x31;
}

#[cfg(test)]
mod tests {
    use super::{CipDataType, CipGeneralStatus};

    #[test]
    fn elementary_type_codes_follow_table_c_6_1() {
        use CipDataType::{
            Bool, Byte, Date, DateAndTime, Dint, Dword, Engunit, Epath, Ftime, Int, Itime, Lint,
            Lreal, Ltime, Lword, Ntime, Real, ShortString, Sint, Stime, String, String2, StringI,
            StringN, Time, TimeOfDay, Udint, Uint, Ulint, Usint, Utime, Word,
        };
        let expected = [
            Utime,
            Bool,
            Sint,
            Int,
            Dint,
            Lint,
            Usint,
            Uint,
            Udint,
            Ulint,
            Real,
            Lreal,
            Stime,
            Date,
            TimeOfDay,
            DateAndTime,
            String,
            Byte,
            Word,
            Dword,
            Lword,
            String2,
            Ftime,
            Ltime,
            Itime,
            StringN,
            ShortString,
            Time,
            Epath,
            Engunit,
            StringI,
            Ntime,
        ];
        for byte in 0u8..=u8::MAX {
            let value = byte
                .checked_sub(0xc0)
                .and_then(|i| expected.get(usize::from(i)))
                .copied();
            assert_eq!(CipDataType::from_u8(byte), value);
            if let Some(kind) = value {
                assert_eq!(kind.as_u8(), byte);
            }
        }
    }

    #[test]
    fn general_status_domain_excludes_reserved_and_object_specific_codes() {
        for byte in 0u8..=u8::MAX {
            let status = CipGeneralStatus::from_u8(byte);
            assert_eq!(status.is_some(), byte <= 0x2e);
            if let Some(status) = status {
                assert_eq!(status.as_u8(), byte);
            }
        }
    }
}
