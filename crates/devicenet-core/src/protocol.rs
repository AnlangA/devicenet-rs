//! Canonical CIP and DeviceNet protocol constants and enumerations.
//!
//! References:
//! - CIP Vol. 1 Ed. 3.37 (Common Objects, Services, Status Codes, EPATH Encoding)
//! - DeviceNet Vol. 3 Ed. 1.16 (CAN IDs, Predefined Connection Set, Fragmentation)

/// Standard CIP Common Class IDs (CIP Vol. 1 Ed. 3.37 §5A-1 Table 5A-1.1).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CipClassId {
    /// Identity Object (CIP Vol. 1 §5A-2).
    Identity = 0x01,
    /// Message Router Object (CIP Vol. 1 §5A-3).
    MessageRouter = 0x02,
    /// DeviceNet Object (DeviceNet Vol. 3 §5-4).
    DeviceNet = 0x03,
    /// Assembly Object (CIP Vol. 1 §5A-5).
    Assembly = 0x04,
    /// Connection Object (CIP Vol. 1 §3-4).
    Connection = 0x05,
    /// Connection Manager Object (CIP Vol. 1 §3-5).
    ConnectionManager = 0x06,
    /// Acknowledge Handler Object (CIP Vol. 1 §5A-31).
    AckHandler = 0x2B,
}

/// Standard CIP Instance IDs (CIP Vol. 1 Ed. 3.37 §4-4.1).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CipInstanceId {
    /// Class object instance (`0`).
    Class = 0,
    /// Default single-instance object (`1`).
    Default = 1,
}

/// DeviceNet Predefined Master-Slave Connection Object (`0x05`) instance IDs (Vol. 3 §3-8.1 Table 3-8.1).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PredefinedConnectionInstance {
    /// Explicit Messaging connection (`1`).
    Explicit = 1,
    /// Poll I/O connection (`2`).
    Poll = 2,
    /// Bit-Strobe I/O connection (`3`).
    BitStrobe = 3,
    /// Change-of-State / Cyclic I/O connection (`4`).
    CosCyclic = 4,
    /// Multicast Poll I/O connection (`5`).
    MulticastPoll = 5,
}

/// Standard CIP Common Service codes and DeviceNet reply markers (CIP Vol. 1 Appendix A Table A-3.1, Vol. 3 §2-7.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CipService {
    /// Get_Attributes_All (CIP Vol. 1 §A-4.1).
    GetAttributesAll = 0x01,
    /// Set_Attributes_All (CIP Vol. 1 §A-4.2).
    SetAttributesAll = 0x02,
    /// Get_Attribute_List (CIP Vol. 1 §A-4.3).
    GetAttributeList = 0x03,
    /// Set_Attribute_List (CIP Vol. 1 §A-4.4).
    SetAttributeList = 0x04,
    /// Reset (CIP Vol. 1 §A-4.5).
    Reset = 0x05,
    /// Start (CIP Vol. 1 §A-4.6).
    Start = 0x06,
    /// Stop (CIP Vol. 1 §A-4.7).
    Stop = 0x07,
    /// Create (CIP Vol. 1 §A-4.8).
    Create = 0x08,
    /// Delete (CIP Vol. 1 §A-4.9).
    Delete = 0x09,
    /// Multiple_Service_Packet (CIP Vol. 1 §A-4.10).
    MultipleServicePacket = 0x0A,
    /// Apply_Attributes (CIP Vol. 1 §A-4.11).
    ApplyAttributes = 0x0D,
    /// Get_Attribute_Single (CIP Vol. 1 §A-4.12).
    GetAttributeSingle = 0x0E,
    /// Set_Attribute_Single (CIP Vol. 1 §A-4.13).
    SetAttributeSingle = 0x10,
    /// Find_Next_Object_Instance (CIP Vol. 1 §A-4.14).
    FindNextObjectInstance = 0x11,
    /// Error_Response unshifted service base (`0x14`, DeviceNet Vol. 3 §2-7.3.4).
    ErrorResponseBase = 0x14,
    /// Restore (CIP Vol. 1 §A-4.15).
    Restore = 0x15,
    /// Save (CIP Vol. 1 §A-4.16).
    Save = 0x16,
    /// No_Operation (CIP Vol. 1 §A-4.17).
    Nop = 0x17,
    /// Get_Member (CIP Vol. 1 §A-4.18).
    GetMember = 0x18,
    /// Set_Member (CIP Vol. 1 §A-4.19).
    SetMember = 0x19,
    /// Insert_Member (CIP Vol. 1 §A-4.20).
    InsertMember = 0x1A,
    /// Remove_Member (CIP Vol. 1 §A-4.21).
    RemoveMember = 0x1B,
    /// Group_Sync (CIP Vol. 1 §A-4.22).
    GroupSync = 0x1C,
    /// Get_Connection_Point_Member_List (CIP Vol. 1 §A-4.23).
    GetConnPointMemberList = 0x1D,
    /// Reply bit ORed onto the request service code in CIP responses (`0x80`, Vol. 3 §2-7.3.3).
    ReplyBit = 0x80,
    /// Error_Response service code (`0x14 | 0x80`, Vol. 3 §2-7.3.4).
    ErrorResponse = 0x94,
}

/// DeviceNet Object (`0x03`) specific service codes (Vol. 3 §5-4.4 Table 5-4.10).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetService {
    /// Allocate_Master/Slave_Connection_Set (`0x4B`, Vol. 3 §3-5.1).
    AllocateMasterSlave = 0x4B,
    /// Release_Group_2_Identifier_Set (`0x4C`, Vol. 3 §3-5.3).
    ReleaseMasterSlave = 0x4C,
    /// Clear_Diagnostics (`0x4D`, Vol. 3 §5-4.4).
    ClearDiagnostics = 0x4D,
}

/// DeviceNet UCMM Management service codes (Vol. 3 §2-7.2).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UcmmService {
    /// UCMM Open Request (`0x4B`, Vol. 3 §2-7.2.1).
    Open = 0x4B,
    /// UCMM Close Request (`0x4C`, Vol. 3 §2-7.2.4).
    Close = 0x4C,
    /// Positive UCMM Open Reply (`0xCB`, Vol. 3 §2-7.2.2).
    OpenReply = 0xCB,
    /// Positive UCMM Close Reply (`0xCC`, Vol. 3 §2-7.2.5).
    CloseReply = 0xCC,
}

/// Acknowledge Handler Object (`0x2B`) specific service codes (CIP Vol. 1 §5A-31.5 Table 5A-31.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AckHandlerService {
    /// Add_AckData_Path (`0x4B`).
    AddAckdataPath = 0x4B,
    /// Remove_AckData_Path (`0x4C`).
    RemoveAckdataPath = 0x4C,
}

/// Standard CIP General Status codes (CIP Vol. 1 Ed. 3.37 Appendix B Table B-1.1).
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
            crate::CipError::VendorSpecificError => Self::VendorSpecificError,
            crate::CipError::InvalidParameter => Self::InvalidParameter,
            crate::CipError::AttributeNotGettable => Self::AttributeNotGettable,
        }
    }
}

impl From<crate::CipError> for CipGeneralStatus {
    fn from(err: crate::CipError) -> Self {
        Self::from_error(err)
    }
}

/// DeviceNet Group 2 allocation / response Additional Status codes (Vol. 3 §3-5.5 Table 3-5.6, Vol. 1 B-1).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetAdditionalStatus {
    /// Allocation conflict / invalid allocation choice (`0x01`).
    AllocConflict = 0x01,
    /// Invalid choice / already allocated (`0x02`).
    InvalidChoice = 0x02,
    /// Group 2 Only invalid MsgID 6 / no more identifiers (`0x03`).
    G2oInvalidMsg6 = 0x03,
    /// Resource unavailable / cooldown (`0x04`).
    ResourceUnavailable = 0x04,
    /// No additional status (`0xFF`).
    None = 0xFF,
}

/// Standard CIP Elementary Data Type codes (CIP Vol. 1 Ed. 3.37 Appendix C Table C-6.1).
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
    /// Synchronous time information (`0xCC`).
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
    /// Medium-resolution duration in nanoseconds (`0xD7`).
    Ltime = 0xD7,
    /// Short-duration signed time value (`0xD8`).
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

/// Standard CIP Class (Instance `0`) attribute IDs (CIP Vol. 1 Ed. 3.37 §4-4.1 Table 4-4.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CipClassAttr {
    /// Revision of this CIP object class (`1`).
    Revision = 1,
    /// Largest instance number currently created in this class (`2`).
    MaxInstance = 2,
    /// Number of object instances currently existing in this class (`3`).
    NumInstances = 3,
    /// List of optional instance attributes implemented (`4`).
    OptionalAttrList = 4,
    /// List of optional services implemented (`5`).
    OptionalSvcList = 5,
    /// Highest class attribute ID implemented (`6`).
    MaxClassAttrId = 6,
    /// Highest instance attribute ID implemented (`7`).
    MaxInstanceAttrId = 7,
    /// Largest 32-bit instance number currently created (`200`).
    MaxInstanceUdint = 200,
    /// 32-bit count of object instances currently existing (`201`).
    NumInstancesUdint = 201,
}

/// Identity Object (`0x01`) standard instance attribute IDs (CIP Vol. 1 §5A-2.3 Table 5A-2.3).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IdentityAttr {
    /// ODVA-assigned Vendor ID (`UINT`, attr `1`).
    VendorId = 1,
    /// CIP general device type code (`UINT`, attr `2`).
    DeviceType = 2,
    /// Vendor-assigned product identifier within the device type (`UINT`, attr `3`).
    ProductCode = 3,
    /// Major and minor revision bytes (`USINT`, `USINT`, attr `4`).
    Revision = 4,
    /// 16-bit summary of device status and fault flags (`WORD`, attr `5`).
    Status = 5,
    /// 32-bit device serial number (`UDINT`, attr `6`).
    SerialNumber = 6,
    /// Human-readable product name (`SHORT_STRING`, max 32 bytes, attr `7`).
    ProductName = 7,
    /// Present device state enumeration (`USINT`, attr `8`).
    State = 8,
    /// Configuration consistency value (`UINT`, attr `9`).
    ConfigConsistency = 9,
    /// Device heartbeat interval in seconds (`USINT`, attr `10`).
    HeartbeatInterval = 10,
    /// Currently active human-interface language (`STRUCT`, attr `11`).
    ActiveLanguage = 11,
    /// List of supported human-interface languages (`ARRAY`, attr `12`).
    SupportedLanguages = 12,
    /// Internationalized product name (`STRINGI`, attr `13`).
    IntlProductName = 13,
    /// Concurrency access semaphore (`STRUCT`, attr `14`).
    Semaphore = 14,
    /// User-assigned device name (`STRINGI`, attr `15`).
    AssignedName = 15,
    /// User-assigned device description (`STRINGI`, attr `16`).
    AssignedDescription = 16,
    /// User-assigned physical location string (`STRINGI`, attr `17`).
    GeographicLocation = 17,
    /// Device protection mode selector (`UINT`, attr `19`).
    ProtectionMode = 19,
}

/// Identity Object (`0x01/1/5`) Status word bitmasks (CIP Vol. 1 §5A-2.3.5 Table 5A-2.5).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IdentityStatusBit {
    /// Bit `0`: device currently has an owner (master allocation).
    Owned = 0x0001,
    /// Bit `2`: application has been configured beyond out-of-box defaults.
    Configured = 0x0004,
    /// Bits `4..=7`: mask for the Extended Device Status field.
    ExtMask = 0x00F0,
    /// Bit `8`: minor recoverable fault detected.
    MinorRecovFault = 0x0100,
    /// Bit `9`: minor unrecoverable fault detected.
    MinorUnrecovFault = 0x0200,
    /// Bit `10`: major recoverable fault detected.
    MajorRecovFault = 0x0400,
    /// Bit `11`: major unrecoverable fault detected.
    MajorUnrecovFault = 0x0800,
}

/// Bit shift of the Extended Device Status field inside `Identity.Status` (`0x01/1/5`).
pub const IDENTITY_STATUS_EXT_SHIFT: u16 = 4;

/// Identity Object (`0x01/1/5`) Extended Device Status values (bits `4..=7`, CIP Vol. 1 Table 5A-2.6).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IdentityExtStatus {
    /// Self-testing or unknown (`0`).
    SelfTesting = 0,
    /// Firmware update in progress (`1`).
    FirmwareUpdate = 1,
    /// At least one faulted I/O connection (`2`).
    IoFault = 2,
    /// No I/O connections established (`3`).
    NoIo = 3,
    /// Non-volatile configuration is invalid (`4`).
    NvmInvalid = 4,
    /// Major fault — either bit 10 or bit 11 is set (`5`).
    MinorFault = 5,
    /// At least one I/O connection in run mode (`6`).
    IoRun = 6,
    /// At least one I/O connection established, all in idle mode (`7`).
    IoIdle = 7,
    /// Reserved / not applicable (`8`).
    Na = 8,
}

/// Identity Reset (`0x05`) service Type parameter values (CIP Vol. 1 §5A-2.4.1, Vol. 3 Table 5-4.9).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IdentityResetType {
    /// Emulate cycling power as closely as possible (`0`).
    PowerCycle = 0,
    /// Restore out-of-box configuration and then emulate cycling power (`1`).
    RestoreOutOfBox = 1,
    /// Restore defaults except communication parameters, then emulate cycling power (`2`).
    RestoreKeepNet = 2,
}

/// Message Router Object (`0x02`) standard instance attribute IDs (CIP Vol. 1 §5A-3.2 Table 5A-3.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MessageRouterAttr {
    /// List of supported CIP object class IDs (attr `1`).
    ObjectList = 1,
    /// Maximum number of connections supported by the Message Router (attr `2`).
    NumberAvailable = 2,
    /// Number of currently active connections (attr `3`).
    NumberActive = 3,
    /// List of currently active connection instance IDs (attr `4`).
    ActiveConnections = 4,
}

/// DeviceNet Object (`0x03`) standard instance attribute IDs (Vol. 3 §5-4.2 Table 5-4.3).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetAttr {
    /// Node MAC ID (`0..=63`, `USINT`, attr `1`).
    MacId = 1,
    /// CAN bit rate code (`0` = 125k, `1` = 250k, `2` = 500k, `USINT`, attr `2`).
    BaudRate = 2,
    /// Bus-Off Interrupt behavior (`0` = hold, `1` = reset and resume, `BOOL`, attr `3`).
    Boi = 3,
    /// Count of times the CAN controller entered bus-off (`USINT`, attr `4`).
    BusOffCounter = 4,
    /// Active Master/Slave allocation choice byte and master MAC ID (`STRUCT`, attr `5`).
    AllocationInfo = 5,
    /// Whether the MAC ID switch changed since power-up (`BOOL`, attr `6`).
    MacSwitchChanged = 6,
    /// Whether the baud-rate switch changed since power-up (`BOOL`, attr `7`).
    BaudSwitchChanged = 7,
    /// Live reading of the MAC ID hardware switch (`USINT`, attr `8`).
    MacSwitchValue = 8,
    /// Live reading of the baud-rate hardware switch (`USINT`, attr `9`).
    BaudSwitchValue = 9,
    /// QuickConnect enable flag (`BOOL`, attr `10`).
    QuickConnect = 10,
    /// DeviceNet diagnostic counters structure (attr `12`).
    DiagnosticCounters = 12,
    /// 64-bit active node table bitmap (attr `13`).
    ActiveNodeTable = 13,
}

/// DeviceNet Object (`0x03/1/3`) Bus-Off Interrupt (`BOI`) values (Vol. 3 Table 5-4.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetBoi {
    /// Hold CAN controller in bus-off reset until cleared (`0`).
    Hold = 0,
    /// Automatically reset CAN controller and resume communication (`1`).
    ResetAndResume = 1,
}

/// DeviceNet Allocation Choice (`0x4B`/`0x4C` and `0x03/1/5`) bitflags (Vol. 3 Table 3-5.2).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetAllocFlag {
    /// Bit `0`: Predefined Explicit Messaging connection (`0x01`).
    Explicit = 0x01,
    /// Bit `1`: Predefined Polled I/O connection (`0x02`).
    Poll = 0x02,
    /// Bit `2`: Predefined Bit-Strobe I/O connection (`0x04`).
    BitStrobe = 0x04,
    /// Bit `3`: Predefined Multicast Polled I/O connection (`0x08`).
    MulticastPoll = 0x08,
    /// Bit `4`: Predefined Change-of-State I/O connection (`0x10`).
    Cos = 0x10,
    /// Bit `5`: Predefined Cyclic I/O connection (`0x20`).
    Cyclic = 0x20,
    /// Bit `6`: Suppress acknowledgment on COS/Cyclic I/O connection (`0x40`).
    AckSuppress = 0x40,
}

/// Maximum valid DeviceNet MAC ID (`0..=63`, Vol. 3 §2-2).
pub const DEVICENET_MAC_ID_MAX: u8 = 63;

/// Standard DeviceNet out-of-box default MAC ID (`63`, Vol. 3 §5-4.2.1).
pub const DEVICENET_MAC_ID_OUT_OF_BOX: u8 = 63;

/// Assembly Object (`0x04`) standard instance attribute IDs (CIP Vol. 1 §5A-5.2 Table 5A-5.4).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AssemblyAttr {
    /// Number of members in the assembly member list (attr `1`).
    NumMembers = 1,
    /// Array of member bit-size and EPATH descriptors (attr `2`).
    MemberList = 2,
    /// Packed I/O assembly payload bytes (attr `3`).
    Data = 3,
    /// Byte length of the assembly `Data` attribute (attr `4`).
    Size = 4,
    /// Integrity signature of the assembly member list (attr `5`).
    MemberListSignature = 5,
}

/// Connection Object (`0x05`) standard instance attribute IDs (CIP Vol. 1 §3-4.5 Table 3-4.10).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConnectionAttr {
    /// Current connection state (`USINT`, attr `1`).
    State = 1,
    /// Connection instance type — Explicit, I/O, or CIP Bridged (`USINT`, attr `2`).
    InstanceType = 2,
    /// Direction, production trigger, and transport class (`BYTE`, attr `3`).
    TransportClassTrigger = 3,
    /// 11-bit CAN identifier produced by this connection (`UINT`, attr `4`).
    ProducedConnId = 4,
    /// 11-bit CAN identifier consumed by this connection (`UINT`, attr `5`).
    ConsumedConnId = 5,
    /// Initial communication characteristics specifying message groups (`BYTE`, attr `6`).
    InitialCommChar = 6,
    /// Maximum number of bytes produced across this connection (`UINT`, attr `7`).
    ProducedConnSize = 7,
    /// Maximum number of bytes consumed across this connection (`UINT`, attr `8`).
    ConsumedConnSize = 8,
    /// Expected Packet Rate (EPR) in milliseconds (`UINT`, attr `9`).
    ExpectedPacketRate = 9,
    /// 32-bit CIP produced connection identifier (`UDINT`, attr `10`).
    CipProducedConnId = 10,
    /// 32-bit CIP consumed connection identifier (`UDINT`, attr `11`).
    CipConsumedConnId = 11,
    /// Action taken when the inactivity/watchdog timer expires (`USINT`, attr `12`).
    WatchdogTimeoutAction = 12,
    /// Byte length of `produced_connection_path` (`UINT`, attr `13`).
    ProducedConnPathLen = 13,
    /// EPATH specifying the data source for produced frames (`EPATH`, attr `14`).
    ProducedConnPath = 14,
    /// Byte length of `consumed_connection_path` (`UINT`, attr `15`).
    ConsumedConnPathLen = 15,
    /// EPATH specifying the data sink for consumed frames (`EPATH`, attr `16`).
    ConsumedConnPath = 16,
    /// Minimum interval in milliseconds between consecutive productions (`UINT`, attr `17`).
    ProductionInhibitTime = 17,
    /// Connection timeout multiplier (`USINT`, attr `18`).
    TimeoutMultiplier = 18,
    /// List of connection instances bound to this connection (attr `19`).
    BindingList = 19,
}

/// Connection Object (`0x05/<inst>/1`) State values (CIP Vol. 1 Table 3-4.11).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConnectionState {
    /// Connection instance has not been allocated (`0`).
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

/// Connection Object (`0x05/<inst>/2`) Instance Type values (CIP Vol. 1 Table 3-4.12).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConnectionInstanceType {
    /// Explicit Messaging connection (`0`).
    Explicit = 0,
    /// I/O Messaging connection (`1`).
    Io = 1,
    /// CIP Bridged connection (`2`).
    CipBridged = 2,
}

/// Connection Object (`0x05/<inst>/12`) Watchdog Timeout Action values (CIP Vol. 1 Table 3-4.19).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConnectionWatchdogAction {
    /// Transition connection state to Timed Out (`0`).
    TimedOut = 0,
    /// Automatically delete the connection instance on timeout (`1`).
    AutoDelete = 1,
    /// Automatically reset the watchdog timer and remain Established (`2`).
    AutoReset = 2,
    /// Defer deletion until all associated I/O connections close (`3`).
    DeferredDelete = 3,
}

/// Acknowledge Handler Object (`0x2B`) standard instance attribute IDs (CIP Vol. 1 §5A-31.3 Table 5A-31.3).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AckHandlerAttr {
    /// Time in milliseconds to wait for an acknowledgment before retrying (`UINT`, attr `1`).
    AckTimer = 1,
    /// Maximum number of retry transmissions before faulting (`USINT`, attr `2`).
    RetryLimit = 2,
    /// Connection instance ID of the associated COS/Cyclic producer (`UINT`, attr `3`).
    CosProducingConnInst = 3,
    /// Maximum number of entries in `ack_list` (`USINT`, attr `4`).
    AckListSize = 4,
    /// List of pending acknowledgment entries (attr `5`).
    AckList = 5,
    /// Maximum number of entries in `data_with_ack_path_list` (`USINT`, attr `6`).
    DataWithAckPathListSize = 6,
    /// List of paths for data-with-acknowledgment messages (attr `7`).
    DataWithAckPathList = 7,
}

pub mod class_id {
    //! Standard CIP Class IDs used across the DeviceNet core and device layers.
    //!
    //! cbindgen:ignore

    use super::CipClassId;

    /// Identity Object (CIP Vol. 1 §5A-2).
    pub const IDENTITY: u16 = CipClassId::Identity as u16;
    /// Message Router Object (CIP Vol. 1 §5A-3).
    pub const MESSAGE_ROUTER: u16 = CipClassId::MessageRouter as u16;
    /// DeviceNet Object (DeviceNet Vol. 3 §5-4).
    pub const DEVICENET: u16 = CipClassId::DeviceNet as u16;
    /// Assembly Object (CIP Vol. 1 §5A-5).
    pub const ASSEMBLY: u16 = CipClassId::Assembly as u16;
    /// Connection Object (CIP Vol. 1 §3-4).
    pub const CONNECTION: u16 = CipClassId::Connection as u16;
    /// Connection Manager Object (CIP Vol. 1 §3-5).
    pub const CONNECTION_MANAGER: u16 = CipClassId::ConnectionManager as u16;
    /// Acknowledge Handler Object (CIP Vol. 1 §5A-31).
    pub const ACK_HANDLER: u16 = CipClassId::AckHandler as u16;
}

pub mod service {
    //! Standard CIP and DeviceNet explicit service codes.
    //!
    //! cbindgen:ignore

    use super::{CipService, DeviceNetService, UcmmService};

    /// Get_Attributes_All (CIP Vol. 1 Appendix A).
    pub const GET_ATTRIBUTES_ALL: u8 = CipService::GetAttributesAll as u8;
    /// Reset (CIP Vol. 1 Appendix A).
    pub const RESET: u8 = CipService::Reset as u8;
    /// Start (CIP Vol. 1 Appendix A).
    pub const START: u8 = CipService::Start as u8;
    /// Stop (CIP Vol. 1 Appendix A).
    pub const STOP: u8 = CipService::Stop as u8;
    /// Create (CIP Vol. 1 Appendix A).
    pub const CREATE: u8 = CipService::Create as u8;
    /// Delete (CIP Vol. 1 Appendix A).
    pub const DELETE: u8 = CipService::Delete as u8;
    /// Apply_Attributes (CIP Vol. 1 Appendix A).
    pub const APPLY_ATTRIBUTES: u8 = CipService::ApplyAttributes as u8;
    /// Get_Attribute_Single (CIP Vol. 1 Appendix A).
    pub const GET_ATTRIBUTE_SINGLE: u8 = CipService::GetAttributeSingle as u8;
    /// Set_Attribute_Single (CIP Vol. 1 Appendix A).
    pub const SET_ATTRIBUTE_SINGLE: u8 = CipService::SetAttributeSingle as u8;
    /// Allocate_Master/Slave_Connection_Set / UCMM Open (Vol. 3 §2-7.2, §3-5.1).
    pub const ALLOCATE_MASTER_SLAVE: u8 = DeviceNetService::AllocateMasterSlave as u8;
    /// Release_Group_2_Identifier_Set / UCMM Close (Vol. 3 §2-7.2, §3-5.1).
    pub const RELEASE_MASTER_SLAVE: u8 = DeviceNetService::ReleaseMasterSlave as u8;
    /// UCMM Open Request service code (Vol. 3 §2-7.2.1).
    pub const UCMM_OPEN: u8 = UcmmService::Open as u8;
    /// UCMM Close Request service code (Vol. 3 §2-7.2.2).
    pub const UCMM_CLOSE: u8 = UcmmService::Close as u8;
    /// Perform_Diagnostics (CIP Vol. 1 §5A-35.4.5).
    pub const PERFORM_DIAGNOSTICS: u8 = 0x4E;
    /// Reply bit ORed onto the request service code in CIP responses.
    pub const REPLY_BIT: u8 = CipService::ReplyBit as u8;
    /// Error_Response service code (`0x14 | 0x80`, Vol. 3 §2-7.3.4).
    pub const ERROR_RESPONSE: u8 = CipService::ErrorResponse as u8;
    /// Positive UCMM Open reply service code (`0x4B | 0x80`).
    pub const UCMM_OPEN_REPLY: u8 = UcmmService::OpenReply as u8;
    /// Positive UCMM Close reply service code (`0x4C | 0x80`).
    pub const UCMM_CLOSE_REPLY: u8 = UcmmService::CloseReply as u8;
}

pub mod additional_status {
    //! DeviceNet and CIP additional status codes paired with a general status byte.
    //!
    //! cbindgen:ignore

    use super::DeviceNetAdditionalStatus;

    /// Sentinel additional status when no extended code is present.
    pub const NONE: u8 = DeviceNetAdditionalStatus::None as u8;
    /// Unspecified connection/resource error (`0x01`).
    pub const UNSPECIFIED: u8 = DeviceNetAdditionalStatus::AllocConflict as u8;
    /// Invalid Message Body Format in UCMM Open (`(0x20, 0x01)`).
    pub const INVALID_BODY_FORMAT: u8 = DeviceNetAdditionalStatus::AllocConflict as u8;
    /// Invalid Group/Source Message ID in UCMM Open (`(0x20, 0x02)`).
    pub const INVALID_PORT: u8 = DeviceNetAdditionalStatus::InvalidChoice as u8;
    /// Invalid Allocation Choice in `0x4B` (`(0x0C, 0x01)` / `(0x0B, ...)`).
    pub const INVALID_ALLOCATION_CHOICE: u8 = DeviceNetAdditionalStatus::AllocConflict as u8;
    /// Connection or allocation already owned (`(0x02, 0x02)`).
    pub const ALREADY_ALLOCATED: u8 = DeviceNetAdditionalStatus::InvalidChoice as u8;
    /// No more connection instances / identifiers available (`(0x02, 0x03)`).
    pub const NO_MORE_IDENTIFIERS: u8 = DeviceNetAdditionalStatus::G2oInvalidMsg6 as u8;
    /// Connection identifier in post-close reuse cooldown (`(0x02, 0x04)`).
    pub const COOLDOWN: u8 = DeviceNetAdditionalStatus::ResourceUnavailable as u8;
    /// Multicast Poll consumed CAN ID not configured (`(0x0C, 0x05)`).
    pub const MULTICAST_NO_CID: u8 = 0x05;
    /// Production Inhibit Time exceeds Expected Packet Rate (`(0x0C, 0x11)`).
    pub const PIT_EXCEEDS_EPR: u8 = 0x11;
    /// Invalid or already-released choice on `0x4C` (`(0x0B, 0x02)`).
    pub const INVALID_RELEASE_CHOICE: u8 = DeviceNetAdditionalStatus::InvalidChoice as u8;
}

pub mod general_status {
    //! CIP General Status byte constants (CIP Vol. 1 Table B-1.1) matching [`crate::CipError`].
    //!
    //! cbindgen:ignore

    use super::CipGeneralStatus;

    /// Connection-related service failed (`0x01`).
    pub const CONNECTION_FAILURE: u8 = CipGeneralStatus::ConnectionFailure as u8;
    /// Needed resources for the service were unavailable (`0x02`).
    pub const RESOURCE_UNAVAILABLE: u8 = CipGeneralStatus::ResourceUnavailable as u8;
    /// Path segment identifier or syntax was not understood (`0x04`).
    pub const PATH_SEGMENT_ERROR: u8 = CipGeneralStatus::PathSegmentError as u8;
    /// Referenced class, instance, or attribute was not found (`0x05`).
    pub const PATH_DESTINATION_UNKNOWN: u8 = CipGeneralStatus::PathDestinationUnknown as u8;
    /// Requested service is not supported for this class or instance (`0x08`).
    pub const SERVICE_NOT_SUPPORTED: u8 = CipGeneralStatus::ServiceNotSupported as u8;
    /// Invalid attribute data was detected (`0x09`).
    pub const INVALID_ATTRIBUTE_VALUE: u8 = CipGeneralStatus::InvalidAttributeValue as u8;
    /// Object is already in the requested mode or state (`0x0B`).
    pub const ALREADY_IN_REQUESTED_MODE: u8 = CipGeneralStatus::AlreadyInRequestedMode as u8;
    /// Object cannot perform the requested service in its current state (`0x0C`).
    pub const OBJECT_STATE_CONFLICT: u8 = CipGeneralStatus::ObjectStateConflict as u8;
    /// Request attempted to modify a non-modifiable attribute (`0x0E`).
    pub const ATTRIBUTE_NOT_SETTABLE: u8 = CipGeneralStatus::AttributeNotSettable as u8;
    /// Device state prohibits executing the requested service (`0x10`).
    pub const DEVICE_STATE_CONFLICT: u8 = CipGeneralStatus::DeviceStateConflict as u8;
    /// Response data exceeds the reply buffer capacity (`0x11`).
    pub const REPLY_DATA_TOO_LARGE: u8 = CipGeneralStatus::ReplyDataTooLarge as u8;
    /// Request did not supply enough data for the operation (`0x13`).
    pub const NOT_ENOUGH_DATA: u8 = CipGeneralStatus::NotEnoughData as u8;
    /// Specified attribute is not supported (`0x14`).
    pub const ATTRIBUTE_NOT_SUPPORTED: u8 = CipGeneralStatus::AttributeNotSupported as u8;
    /// Request supplied more data than expected (`0x15`).
    pub const TOO_MUCH_DATA: u8 = CipGeneralStatus::TooMuchData as u8;
    /// Specified object instance does not exist (`0x16`).
    pub const OBJECT_DOES_NOT_EXIST: u8 = CipGeneralStatus::ObjectDoesNotExist as u8;
    /// Non-volatile attribute storage failed (`0x19`).
    pub const STORE_OPERATION_FAILURE: u8 = CipGeneralStatus::StoreOperationFailure as u8;
    /// Vendor-specific error occurred (`0x1F`).
    pub const VENDOR_SPECIFIC_ERROR: u8 = CipGeneralStatus::VendorSpecificError as u8;
    /// Service request parameter was invalid (`0x20`).
    pub const INVALID_PARAMETER: u8 = CipGeneralStatus::InvalidParameter as u8;
    /// Request attempted to read a non-readable attribute (`0x2C`).
    pub const ATTRIBUTE_NOT_GETTABLE: u8 = CipGeneralStatus::AttributeNotGettable as u8;
}

pub mod attr {
    //! Standard CIP object class and instance attribute ID constants.
    //!
    //! cbindgen:ignore

    use super::CipClassAttr;

    /// Class (instance 0) Revision attribute.
    pub const CLASS_REVISION: u16 = CipClassAttr::Revision as u16;
    /// Class (instance 0) Max Instance attribute.
    pub const CLASS_MAX_INSTANCE: u16 = CipClassAttr::MaxInstance as u16;
    /// Class (instance 0) Number of Instances attribute.
    pub const CLASS_NUM_INSTANCES: u16 = CipClassAttr::NumInstances as u16;

    pub mod identity {
        //! Identity Object (`0x01`) instance attribute IDs (CIP Vol. 1 §5A-2.3).

        use super::super::IdentityAttr;

        /// ODVA-assigned Vendor ID (`1`).
        pub const VENDOR_ID: u16 = IdentityAttr::VendorId as u16;
        /// CIP general device type code (`2`).
        pub const DEVICE_TYPE: u16 = IdentityAttr::DeviceType as u16;
        /// Vendor-assigned product code (`3`).
        pub const PRODUCT_CODE: u16 = IdentityAttr::ProductCode as u16;
        /// Major and minor revision bytes (`4`).
        pub const REVISION: u16 = IdentityAttr::Revision as u16;
        /// 16-bit device status word (`5`).
        pub const STATUS: u16 = IdentityAttr::Status as u16;
        /// 32-bit device serial number (`6`).
        pub const SERIAL_NUMBER: u16 = IdentityAttr::SerialNumber as u16;
        /// Short product name string (`7`).
        pub const PRODUCT_NAME: u16 = IdentityAttr::ProductName as u16;
    }

    pub mod message_router {
        //! Message Router (`0x02`) instance attribute IDs (CIP Vol. 1 §5A-3.3).

        use super::super::MessageRouterAttr;

        /// Supported CIP object class ID list (`1`).
        pub const OBJECT_LIST: u16 = MessageRouterAttr::ObjectList as u16;
        /// Maximum number of connections supported (`2`).
        pub const NUMBER_AVAILABLE: u16 = MessageRouterAttr::NumberAvailable as u16;
        /// Number of currently active connections (`3`).
        pub const NUMBER_ACTIVE: u16 = MessageRouterAttr::NumberActive as u16;
        /// List of currently active connection instance IDs (`4`).
        pub const ACTIVE_CONNECTIONS: u16 = MessageRouterAttr::ActiveConnections as u16;
    }

    pub mod devicenet {
        //! DeviceNet Object (`0x03`) instance attribute IDs (Vol. 3 §5-4.2).

        use super::super::DeviceNetAttr;

        /// Node MAC ID (`0..=63`, attr `1`).
        pub const MAC_ID: u16 = DeviceNetAttr::MacId as u16;
        /// CAN bit rate code (`0..=2`, attr `2`).
        pub const BAUD_RATE: u16 = DeviceNetAttr::BaudRate as u16;
        /// Bus-Off Interrupt behavior selector (`3`).
        pub const BOI: u16 = DeviceNetAttr::Boi as u16;
        /// Bus-off event counter (`4`).
        pub const BUS_OFF_COUNTER: u16 = DeviceNetAttr::BusOffCounter as u16;
        /// Master/Slave allocation choice and master MAC ID (`5`).
        pub const ALLOCATION_INFO: u16 = DeviceNetAttr::AllocationInfo as u16;
        /// MAC ID hardware switch changed flag (`6`).
        pub const MAC_SWITCH_CHANGED: u16 = DeviceNetAttr::MacSwitchChanged as u16;
        /// Baud-rate hardware switch changed flag (`7`).
        pub const BAUD_SWITCH_CHANGED: u16 = DeviceNetAttr::BaudSwitchChanged as u16;
        /// Live MAC ID hardware switch value (`8`).
        pub const MAC_SWITCH_VALUE: u16 = DeviceNetAttr::MacSwitchValue as u16;
        /// Live baud-rate hardware switch value (`9`).
        pub const BAUD_SWITCH_VALUE: u16 = DeviceNetAttr::BaudSwitchValue as u16;
    }

    pub mod assembly {
        //! Assembly Object (`0x04`) instance attribute IDs (CIP Vol. 1 §5A-5.3).

        use super::super::AssemblyAttr;

        /// Packed assembly I/O payload bytes (`3`).
        pub const DATA: u16 = AssemblyAttr::Data as u16;
        /// Byte length of the assembly `Data` attribute (`4`).
        pub const SIZE: u16 = AssemblyAttr::Size as u16;
    }

    pub mod connection {
        //! Connection Object (`0x05`) instance attribute IDs (CIP Vol. 1 §3-4.3).

        use super::super::ConnectionAttr;

        /// Current connection state (`1`).
        pub const STATE: u16 = ConnectionAttr::State as u16;
        /// Connection instance type (`2`).
        pub const INSTANCE_TYPE: u16 = ConnectionAttr::InstanceType as u16;
        /// Transport class and production trigger (`3`).
        pub const TRANSPORT_CLASS_TRIGGER: u16 = ConnectionAttr::TransportClassTrigger as u16;
        /// Produced 11-bit CAN connection identifier (`4`).
        pub const PRODUCED_CONN_ID: u16 = ConnectionAttr::ProducedConnId as u16;
        /// Consumed 11-bit CAN connection identifier (`5`).
        pub const CONSUMED_CONN_ID: u16 = ConnectionAttr::ConsumedConnId as u16;
        /// Initial communication characteristics byte (`6`).
        pub const INITIAL_COMM_CHAR: u16 = ConnectionAttr::InitialCommChar as u16;
        /// Maximum produced data size in bytes (`7`).
        pub const PRODUCED_CONN_SIZE: u16 = ConnectionAttr::ProducedConnSize as u16;
        /// Maximum consumed data size in bytes (`8`).
        pub const CONSUMED_CONN_SIZE: u16 = ConnectionAttr::ConsumedConnSize as u16;
        /// Expected Packet Rate (EPR) in milliseconds (`9`).
        pub const EXPECTED_PACKET_RATE: u16 = ConnectionAttr::ExpectedPacketRate as u16;
        /// Watchdog timeout action selector (`12`).
        pub const WATCHDOG_TIMEOUT_ACTION: u16 = ConnectionAttr::WatchdogTimeoutAction as u16;
        /// Byte length of `produced_connection_path` (`13`).
        pub const PRODUCED_CONN_PATH_LEN: u16 = ConnectionAttr::ProducedConnPathLen as u16;
        /// Produced connection EPATH (`14`).
        pub const PRODUCED_CONN_PATH: u16 = ConnectionAttr::ProducedConnPath as u16;
        /// Byte length of `consumed_connection_path` (`15`).
        pub const CONSUMED_CONN_PATH_LEN: u16 = ConnectionAttr::ConsumedConnPathLen as u16;
        /// Consumed connection EPATH (`16`).
        pub const CONSUMED_CONN_PATH: u16 = ConnectionAttr::ConsumedConnPath as u16;
        /// Production inhibit time in milliseconds (`17`).
        pub const PRODUCED_INHIBIT_TIME: u16 = ConnectionAttr::ProductionInhibitTime as u16;
    }

    pub mod ack_handler {
        //! Acknowledge Handler (`0x2B`) instance attribute IDs (CIP Vol. 1 §5A-31.3 Table 5A-31.3).

        use super::super::AckHandlerAttr;

        /// Acknowledgment retry timeout in milliseconds (`1`).
        pub const ACK_TIMER: u16 = AckHandlerAttr::AckTimer as u16;
        /// Maximum retry count before faulting (`2`).
        pub const RETRY_LIMIT: u16 = AckHandlerAttr::RetryLimit as u16;
        /// Associated COS/Cyclic producing connection instance ID (`3`).
        pub const COS_PRODUCING_CONN_INST: u16 = AckHandlerAttr::CosProducingConnInst as u16;
        /// Maximum number of entries in `ack_list` (`4`).
        pub const ACK_LIST_SIZE: u16 = AckHandlerAttr::AckListSize as u16;
        /// List of pending acknowledgment entries (`5`).
        pub const ACK_LIST: u16 = AckHandlerAttr::AckList as u16;
        /// Maximum number of entries in `data_with_ack_path_list` (`6`).
        pub const DATA_WITH_ACK_PATH_LIST_SIZE: u16 =
            AckHandlerAttr::DataWithAckPathListSize as u16;
        /// List of paths for data-with-acknowledgment messages (`7`).
        pub const DATA_WITH_ACK_PATH_LIST: u16 = AckHandlerAttr::DataWithAckPathList as u16;
    }
}

pub mod connection {
    //! Connection Object (`0x05`) protocol constants (CIP Vol. 1 §3-4, DeviceNet Vol. 3 §3-5).
    //!
    //! cbindgen:ignore

    use super::{
        ConnectionInstanceType, ConnectionState, ConnectionWatchdogAction, DeviceNetAllocFlag,
        PredefinedConnectionInstance,
    };

    /// Predefined Explicit Messaging Connection Object instance ID (`1`, Vol. 3 §3-5).
    pub const INSTANCE_EXPLICIT: u16 = PredefinedConnectionInstance::Explicit as u16;
    /// Predefined Polled I/O Connection Object instance ID (`2`, Vol. 3 §3-5).
    pub const INSTANCE_POLL: u16 = PredefinedConnectionInstance::Poll as u16;
    /// Predefined Bit-Strobe I/O Connection Object instance ID (`3`, Vol. 3 §3-5).
    pub const INSTANCE_BIT_STROBE: u16 = PredefinedConnectionInstance::BitStrobe as u16;
    /// Predefined Change-of-State / Cyclic I/O Connection Object instance ID (`4`, Vol. 3 §3-5).
    pub const INSTANCE_COS_CYCLIC: u16 = PredefinedConnectionInstance::CosCyclic as u16;
    /// Predefined Multicast Poll I/O Connection Object instance ID (`5`, Vol. 3 §3-5).
    pub const INSTANCE_MULTICAST_POLL: u16 = PredefinedConnectionInstance::MulticastPoll as u16;

    /// Connection `state` attribute (`0x05/*/1`) wire values used by the core state machine.
    #[repr(u8)]
    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    pub enum State {
        /// Connection instance does not exist (`0`).
        Absent = ConnectionState::NonExistent as u8,
        /// Connection is allocated and awaiting configuration (`1`).
        Configuring = ConnectionState::Configuring as u8,
        /// Connection is established and actively exchanging frames (`3`).
        Established = ConnectionState::Established as u8,
        /// Connection inactivity/watchdog timer has expired (`4`).
        TimedOut = ConnectionState::TimedOut as u8,
        /// Explicit connection deferred for deletion after I/O closes (`5`).
        Deferred = ConnectionState::DeferredDelete as u8,
    }

    /// Connection `instance_type` attribute (`0x05/*/2`) value for Explicit Messaging (`0`).
    pub const TYPE_EXPLICIT: u8 = ConnectionInstanceType::Explicit as u8;
    /// Connection `instance_type` attribute (`0x05/*/2`) value for I/O Messaging (`1`).
    pub const TYPE_IO: u8 = ConnectionInstanceType::Io as u8;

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
    /// Initial communication characteristics (`0x05/*/6`): Group 2 predefined explicit (`0x22`).
    pub const INIT_COMM_EXPLICIT_PREDEF: u8 = 0x22;
    /// Initial communication characteristics (`0x05/*/6`): Group 1 produce only, no consume (`0x0F`).
    pub const INIT_COMM_POLL: u8 = 0x0F;
    /// Initial communication characteristics (`0x05/*/6`): no produce, Group 2 consume only (`0xF1`).
    pub const INIT_COMM_EVENT: u8 = 0xF1;

    /// Watchdog timeout action (`0x05/*/12`): transition to Timed Out (`0`).
    pub const WTA_TIMED_OUT: u8 = ConnectionWatchdogAction::TimedOut as u8;
    /// Watchdog timeout action (`0x05/*/12`): automatically delete connection (`1`).
    pub const WTA_AUTO_DELETE: u8 = ConnectionWatchdogAction::AutoDelete as u8;
    /// Watchdog timeout action (`0x05/*/12`): automatically reset watchdog timer (`2`).
    pub const WTA_AUTO_RESET: u8 = ConnectionWatchdogAction::AutoReset as u8;
    /// Watchdog timeout action (`0x05/*/12`): defer deletion until I/O closes (`3`).
    pub const WTA_DEFERRED_DELETE: u8 = ConnectionWatchdogAction::DeferredDelete as u8;
    /// Highest watchdog timeout action value permitted on predefined I/O connections (`2`).
    pub const WTA_MAX_IO_ACTION: u8 = WTA_AUTO_RESET;

    /// Watchdog interval multiplier applied to Expected Packet Rate (EPR).
    pub const WATCHDOG_MULTIPLIER: u64 = 4;
    /// Default Expected Packet Rate (ms) when a connection is allocated.
    pub const DEFAULT_EPR_MS: u16 = 2_500;
    /// Minimum initial pre-consumption timeout before first I/O command (ms).
    pub const PRE_CONSUMPTION_MS: u64 = 10_000;

    /// Allocation choice bit `0`: Predefined Explicit Messaging (`0x01`).
    pub const ALLOC_EXPLICIT: u8 = DeviceNetAllocFlag::Explicit as u8;
    /// Allocation choice bit `1`: Predefined Polled I/O (`0x02`).
    pub const ALLOC_POLL: u8 = DeviceNetAllocFlag::Poll as u8;
    /// Allocation choice bit `2`: Predefined Bit-Strobe I/O (`0x04`).
    pub const ALLOC_BIT_STROBE: u8 = DeviceNetAllocFlag::BitStrobe as u8;
    /// Allocation choice bit `3`: Predefined Multicast Poll I/O (`0x08`).
    pub const ALLOC_MULTICAST_POLL: u8 = DeviceNetAllocFlag::MulticastPoll as u8;
    /// Allocation choice bit `4`: Predefined Change-of-State I/O (`0x10`).
    pub const ALLOC_COS: u8 = DeviceNetAllocFlag::Cos as u8;
    /// Allocation choice bit `5`: Predefined Cyclic I/O (`0x20`).
    pub const ALLOC_CYCLIC: u8 = DeviceNetAllocFlag::Cyclic as u8;
    /// Allocation choice bit `6`: Suppress COS/Cyclic acknowledgment (`0x40`).
    pub const ALLOC_SUPPRESS_ACK: u8 = DeviceNetAllocFlag::AckSuppress as u8;
    /// Allocation choice mask covering Explicit, Poll, Bit-Strobe, and Multicast Poll (`0x0F`).
    pub const ALLOC_BASIC_MASK: u8 =
        ALLOC_EXPLICIT | ALLOC_POLL | ALLOC_BIT_STROBE | ALLOC_MULTICAST_POLL;
    /// Alias for [`ALLOC_EXPLICIT`] representing the required Explicit Messaging bit (`0x01`).
    pub const ALLOC_EXPLICIT_BIT: u8 = ALLOC_EXPLICIT;
    /// Reserved bit `7` (`0x80`) disallowed in DeviceNet Allocation Choice bytes.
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

pub mod identity_status {
    //! Identity Object (`0x01/1/5`) Status word bitmasks (CIP Vol. 1 §5A-2.3.5).
    //!
    //! cbindgen:ignore

    use super::{IDENTITY_STATUS_EXT_SHIFT, IdentityExtStatus, IdentityStatusBit};

    /// Bit `0`: device currently has a master owner (`0x0001`).
    pub const OWNED: u16 = IdentityStatusBit::Owned as u16;
    /// Bit `2`: device application is configured (`0x0004`).
    pub const CONFIGURED: u16 = IdentityStatusBit::Configured as u16;
    /// Bits `4..=7`: mask for the Extended Device Status field (`0x00F0`).
    pub const EXTENDED_MASK: u16 = IdentityStatusBit::ExtMask as u16;
    /// Bit shift for the Extended Device Status field (`4`).
    pub const EXTENDED_SHIFT: u16 = IDENTITY_STATUS_EXT_SHIFT;
    /// Bit `8`: minor recoverable fault (`0x0100`).
    pub const MINOR_RECOVERABLE_FAULT: u16 = IdentityStatusBit::MinorRecovFault as u16;
    /// Bit `9`: minor unrecoverable fault (`0x0200`).
    pub const MINOR_UNRECOVERABLE_FAULT: u16 = IdentityStatusBit::MinorUnrecovFault as u16;
    /// Bit `10`: major recoverable fault (`0x0400`).
    pub const MAJOR_RECOVERABLE_FAULT: u16 = IdentityStatusBit::MajorRecovFault as u16;
    /// Bit `11`: major unrecoverable fault (`0x0800`).
    pub const MAJOR_UNRECOVERABLE_FAULT: u16 = IdentityStatusBit::MajorUnrecovFault as u16;
    /// Bits controllable by application dictionaries (`Configured` + fault bits `8..=11`).
    pub const APPLICATION_MASK: u16 = CONFIGURED
        | MINOR_RECOVERABLE_FAULT
        | MINOR_UNRECOVERABLE_FAULT
        | MAJOR_RECOVERABLE_FAULT
        | MAJOR_UNRECOVERABLE_FAULT;

    /// Extended Device Status (bits `4..=7`): self-testing or unknown (`0`).
    pub const EXT_SELF_TESTING: u16 = IdentityExtStatus::SelfTesting as u16;
    /// Extended Device Status (bits `4..=7`): firmware update in progress (`1`).
    pub const EXT_FIRMWARE_UPDATE: u16 = IdentityExtStatus::FirmwareUpdate as u16;
    /// Extended Device Status (bits `4..=7`): at least one faulted I/O connection (`2`).
    pub const EXT_IO_FAULT: u16 = IdentityExtStatus::IoFault as u16;
    /// Extended Device Status (bits `4..=7`): no I/O connections established (`3`).
    pub const EXT_NO_IO: u16 = IdentityExtStatus::NoIo as u16;
    /// Extended Device Status (bits `4..=7`): non-volatile configuration invalid (`4`).
    pub const EXT_NVM_INVALID: u16 = IdentityExtStatus::NvmInvalid as u16;
    /// Extended Device Status (bits `4..=7`): major fault — bit 10 or bit 11 set (`5`).
    pub const EXT_MINOR_FAULT: u16 = IdentityExtStatus::MinorFault as u16;
    /// Extended Device Status (bits `4..=7`): at least one I/O connection in run mode (`6`).
    pub const EXT_IO_RUN: u16 = IdentityExtStatus::IoRun as u16;
    /// Extended Device Status (bits `4..=7`): I/O connections established, all idle (`7`).
    pub const EXT_IO_IDLE: u16 = IdentityExtStatus::IoIdle as u16;

    /// Maximum Identity product name length in bytes (CIP Vol. 1 §5A-2.3.7).
    pub const MAX_PRODUCT_NAME_LEN: usize = 32;
}

pub mod can_id {
    //! DeviceNet 11-bit CAN identifier layout and Duplicate MAC check constants (Vol. 3 §2-2, §2-3).
    //!
    //! cbindgen:ignore

    /// Maximum valid DeviceNet MAC ID (`0..=63`).
    pub const MAX_MAC_ID: u8 = super::DEVICENET_MAC_ID_MAX;
    /// 6-bit MAC ID mask.
    pub const MAC_MASK: u8 = 0x3F;
    /// Maximum 11-bit standard CAN identifier.
    pub const MAX_CAN_ID: u16 = 0x7FF;
    /// Maximum classic CAN frame data length code.
    pub const MAX_DLC: usize = 8;
    /// Sentinel value for an unassigned CAN ID in Connection Object attributes `4`/`5`.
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
    /// 4-bit source message ID mask in UCMM Open Request/Response byte 3.
    pub const GROUP3_SOURCE_MASK: u8 = 0x0F;
    /// Bit shift for the 4-bit Group Select nibble in UCMM Open Request/Response byte 3.
    pub const UCMM_GROUP_SHIFT: u8 = 4;
    /// UCMM Response CAN ID base (`Group 3 MsgID 5`).
    pub const UCMM_RESPONSE_BASE: u16 = 0x740;
    /// UCMM Request CAN ID base (`Group 3 MsgID 6`).
    pub const UCMM_REQUEST_BASE: u16 = 0x780;
    /// Upper 5 bits (`id >> 6`) matching UCMM Request CAN IDs (`0x780..=0x7BF`).
    pub const UCMM_REQUEST_PREFIX: u16 = UCMM_REQUEST_BASE >> GROUP3_MSG_SHIFT;
    /// Inclusive end of UCMM Request CAN ID range.
    pub const UCMM_REQUEST_END: u16 = 0x7BF;

    /// Maximum Group 1 message ID (`15`, Vol. 3 Table 2-2.1).
    pub const GROUP1_MAX_MSG_ID: u8 = 15;
    /// Maximum Group 2 dynamic message ID (`5`, Vol. 3 Table 2-2.1).
    pub const GROUP2_MAX_MSG_ID: u8 = 5;
    /// Maximum Group 3 dynamic message ID (`4`, Vol. 3 Table 2-2.1).
    pub const GROUP3_MAX_MSG_ID: u8 = 4;

    /// Duplicate MAC ID check frame length in bytes (Vol. 3 §2-3).
    pub const DUP_MAC_FRAME_LEN: usize = 7;
    /// Duplicate MAC ID response flag in byte 0.
    pub const DUP_MAC_RESPONSE_BIT: u8 = 0x80;
}

pub mod fragment {
    //! DeviceNet Explicit and I/O fragmentation constants (Vol. 3 §2-9).
    //!
    //! cbindgen:ignore

    /// Fragmentation indicator bit in Explicit message header byte 0.
    pub const EXPLICIT_FRAG_BIT: u8 = 0x80;
    /// Transaction ID (XID) bit in Explicit message header byte 0.
    pub const EXPLICIT_XID_BIT: u8 = 0x40;
    /// Header mask stripping the `FRAG` bit (keeping XID + 6-bit MAC ID).
    pub const EXPLICIT_HEADER_MASK: u8 = 0x7F;
    /// Header mask stripping the `XID` bit (keeping `FRAG` + 6-bit MAC ID).
    pub const EXPLICIT_NO_XID_MASK: u8 = 0xBF;
    /// 6-bit fragment sequence counter mask.
    pub const COUNT_MASK: u8 = 0x3F;
    /// Bit shift for 2-bit fragment kind field (`control >> 6`).
    pub const KIND_SHIFT: u8 = 6;

    /// Unshifted fragment kind value for the first fragment (`0`).
    pub const KIND_FIRST: u8 = 0;
    /// Unshifted fragment kind value for a middle fragment (`1`).
    pub const KIND_MIDDLE: u8 = 1;
    /// Unshifted fragment kind value for the final fragment (`2`).
    pub const KIND_LAST: u8 = 2;
    /// Unshifted fragment kind value for an explicit fragment acknowledgment (`3`).
    pub const KIND_ACK: u8 = 3;

    /// Pre-shifted control bits (`0x00`) for the first fragment.
    pub const KIND_FIRST_BITS: u8 = KIND_FIRST << KIND_SHIFT;
    /// Pre-shifted control bits (`0x40`) for a middle fragment.
    pub const KIND_MIDDLE_BITS: u8 = KIND_MIDDLE << KIND_SHIFT;
    /// Pre-shifted control bits (`0x80`) for the final fragment.
    pub const KIND_LAST_BITS: u8 = KIND_LAST << KIND_SHIFT;
    /// Pre-shifted control bits (`0xC0`) for an explicit fragment acknowledgment.
    pub const KIND_ACK_BITS: u8 = KIND_ACK << KIND_SHIFT;

    /// Single-fragment I/O header marker (`0x3F`, Vol. 3 Table 2-9.2).
    pub const IO_SINGLE_HEADER: u8 = 0x3F;
    /// Maximum unfragmented explicit body length in bytes (including service byte).
    pub const EXPLICIT_UNFRAG_MAX: usize = 7;
    /// Explicit multi-fragment payload bytes per CAN frame.
    pub const EXPLICIT_FRAG_CHUNK: usize = 6;
    /// I/O multi-fragment payload bytes per CAN frame.
    pub const IO_FRAG_CHUNK: usize = 7;

    /// Fragment ACK status: fragment accepted (`0`).
    pub const ACK_OK: u8 = 0;
    /// Fragment ACK status: message exceeded reassembly buffer (`1`).
    pub const ACK_TOO_MUCH_DATA: u8 = 1;
}

pub mod epath {
    //! CIP padded logical EPATH segment codes (CIP Vol. 1 Appendix C §C-1.4.2).
    //!
    //! cbindgen:ignore

    /// Segment format bit (`0x01`) switching an 8-bit logical segment to 16-bit padded width.
    pub const WIDTH_16_BIT: u8 = 0x01;
    /// 8-bit Logical Class ID segment header (`0x20`).
    pub const LOGICAL_CLASS_8: u8 = 0x20;
    /// 16-bit padded Logical Class ID segment header (`0x21`).
    pub const LOGICAL_CLASS_16: u8 = 0x21;
    /// 8-bit Logical Instance ID segment header (`0x24`).
    pub const LOGICAL_INSTANCE_8: u8 = 0x24;
    /// 16-bit padded Logical Instance ID segment header (`0x25`).
    pub const LOGICAL_INSTANCE_16: u8 = 0x25;
    /// 8-bit Logical Attribute ID segment header (`0x30`).
    pub const LOGICAL_ATTR_8: u8 = 0x30;
    /// 16-bit padded Logical Attribute ID segment header (`0x31`).
    pub const LOGICAL_ATTR_16: u8 = 0x31;
}
