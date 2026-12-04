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
    Success = 0x00,
    ConnectionFailure = 0x01,
    ResourceUnavailable = 0x02,
    InvalidParameterValue = 0x03,
    PathSegmentError = 0x04,
    PathDestinationUnknown = 0x05,
    PartialTransfer = 0x06,
    ConnectionLost = 0x07,
    ServiceNotSupported = 0x08,
    InvalidAttributeValue = 0x09,
    AttributeListError = 0x0A,
    AlreadyInRequestedMode = 0x0B,
    ObjectStateConflict = 0x0C,
    ObjectAlreadyExists = 0x0D,
    AttributeNotSettable = 0x0E,
    PrivilegeViolation = 0x0F,
    DeviceStateConflict = 0x10,
    ReplyDataTooLarge = 0x11,
    FragmentationOfPrimitive = 0x12,
    NotEnoughData = 0x13,
    AttributeNotSupported = 0x14,
    TooMuchData = 0x15,
    ObjectDoesNotExist = 0x16,
    FragmentationOutOfSeq = 0x17,
    NoStoredAttributeData = 0x18,
    StoreOperationFailure = 0x19,
    RoutingReqTooLarge = 0x1A,
    RoutingRspTooLarge = 0x1B,
    MissingAttrListEntry = 0x1C,
    InvalidAttrValueList = 0x1D,
    EmbeddedServiceError = 0x1E,
    VendorSpecificError = 0x1F,
    InvalidParameter = 0x20,
    WriteOnceAlreadyWritten = 0x21,
    InvalidReplyReceived = 0x22,
    BufferOverflow = 0x23,
    MessageFormatError = 0x24,
    KeyFailureInPath = 0x25,
    PathSizeInvalid = 0x26,
    UnexpectedAttrInList = 0x27,
    InvalidMemberId = 0x28,
    MemberNotSettable = 0x29,
    Group2OnlyGeneralFailure = 0x2A,
    UnknownModbusError = 0x2B,
    AttributeNotGettable = 0x2C,
    InstanceNotDeletable = 0x2D,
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
    Utime = 0xC0,
    Bool = 0xC1,
    Sint = 0xC2,
    Int = 0xC3,
    Dint = 0xC4,
    Lint = 0xC5,
    Usint = 0xC6,
    Uint = 0xC7,
    Udint = 0xC8,
    Ulint = 0xC9,
    Real = 0xCA,
    Lreal = 0xCB,
    Stime = 0xCC,
    Date = 0xCD,
    TimeOfDay = 0xCE,
    DateAndTime = 0xCF,
    String = 0xD0,
    Byte = 0xD1,
    Word = 0xD2,
    Dword = 0xD3,
    Lword = 0xD4,
    String2 = 0xD5,
    Ftime = 0xD6,
    Ltime = 0xD7,
    Itime = 0xD8,
    StringN = 0xD9,
    ShortString = 0xDA,
    Time = 0xDB,
    Epath = 0xDC,
    Engunit = 0xDD,
    StringI = 0xDE,
    Ntime = 0xDF,
}

/// Standard CIP Class (Instance `0`) attribute IDs (CIP Vol. 1 Ed. 3.37 §4-4.1 Table 4-4.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CipClassAttr {
    Revision = 1,
    MaxInstance = 2,
    NumInstances = 3,
    OptionalAttrList = 4,
    OptionalSvcList = 5,
    MaxClassAttrId = 6,
    MaxInstanceAttrId = 7,
    MaxInstanceUdint = 200,
    NumInstancesUdint = 201,
}

/// Identity Object (`0x01`) standard instance attribute IDs (CIP Vol. 1 §5A-2.3 Table 5A-2.3).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IdentityAttr {
    VendorId = 1,
    DeviceType = 2,
    ProductCode = 3,
    Revision = 4,
    Status = 5,
    SerialNumber = 6,
    ProductName = 7,
    State = 8,
    ConfigConsistency = 9,
    HeartbeatInterval = 10,
    ActiveLanguage = 11,
    SupportedLanguages = 12,
    IntlProductName = 13,
    Semaphore = 14,
    AssignedName = 15,
    AssignedDescription = 16,
    GeographicLocation = 17,
    ProtectionMode = 19,
}

/// Identity Object (`0x01/1/5`) Status word bitmasks (CIP Vol. 1 §5A-2.3.5 Table 5A-2.5).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IdentityStatusBit {
    Owned = 0x0001,
    Configured = 0x0004,
    ExtMask = 0x00F0,
    MinorRecovFault = 0x0100,
    MinorUnrecovFault = 0x0200,
    MajorRecovFault = 0x0400,
    MajorUnrecovFault = 0x0800,
}

/// Bit shift of the Extended Device Status field inside `Identity.Status` (`0x01/1/5`).
pub const IDENTITY_STATUS_EXT_SHIFT: u16 = 4;

/// Identity Object (`0x01/1/5`) Extended Device Status values (bits `4..=7`, CIP Vol. 1 Table 5A-2.6).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IdentityExtStatus {
    SelfTesting = 0,
    FirmwareUpdate = 1,
    IoFault = 2,
    NoIo = 3,
    NvmInvalid = 4,
    MinorFault = 5,
    IoRun = 6,
    IoIdle = 7,
    Na = 8,
}

/// Identity Reset (`0x05`) service Type parameter values (CIP Vol. 1 §5A-2.4.1, Vol. 3 Table 5-4.9).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IdentityResetType {
    PowerCycle = 0,
    RestoreOutOfBox = 1,
    RestoreKeepNet = 2,
}

/// Message Router Object (`0x02`) standard instance attribute IDs (CIP Vol. 1 §5A-3.2 Table 5A-3.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MessageRouterAttr {
    ObjectList = 1,
    NumberAvailable = 2,
    NumberActive = 3,
    ActiveConnections = 4,
}

/// DeviceNet Object (`0x03`) standard instance attribute IDs (Vol. 3 §5-4.2 Table 5-4.3).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetAttr {
    MacId = 1,
    BaudRate = 2,
    Boi = 3,
    BusOffCounter = 4,
    AllocationInfo = 5,
    MacSwitchChanged = 6,
    BaudSwitchChanged = 7,
    MacSwitchValue = 8,
    BaudSwitchValue = 9,
    QuickConnect = 10,
    DiagnosticCounters = 12,
    ActiveNodeTable = 13,
}

/// DeviceNet Object (`0x03/1/3`) Bus-Off Interrupt (`BOI`) values (Vol. 3 Table 5-4.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetBoi {
    Hold = 0,
    ResetAndResume = 1,
}

/// DeviceNet Allocation Choice (`0x4B`/`0x4C` and `0x03/1/5`) bitflags (Vol. 3 Table 3-5.2).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetAllocFlag {
    Explicit = 0x01,
    Poll = 0x02,
    BitStrobe = 0x04,
    MulticastPoll = 0x08,
    Cos = 0x10,
    Cyclic = 0x20,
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
    NumMembers = 1,
    MemberList = 2,
    Data = 3,
    Size = 4,
    MemberListSignature = 5,
}

/// Connection Object (`0x05`) standard instance attribute IDs (CIP Vol. 1 §3-4.5 Table 3-4.10).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConnectionAttr {
    State = 1,
    InstanceType = 2,
    TransportClassTrigger = 3,
    ProducedConnId = 4,
    ConsumedConnId = 5,
    InitialCommChar = 6,
    ProducedConnSize = 7,
    ConsumedConnSize = 8,
    ExpectedPacketRate = 9,
    CipProducedConnId = 10,
    CipConsumedConnId = 11,
    WatchdogTimeoutAction = 12,
    ProducedConnPathLen = 13,
    ProducedConnPath = 14,
    ConsumedConnPathLen = 15,
    ConsumedConnPath = 16,
    ProductionInhibitTime = 17,
    TimeoutMultiplier = 18,
    BindingList = 19,
}

/// Connection Object (`0x05/<inst>/1`) State values (CIP Vol. 1 Table 3-4.11).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConnectionState {
    NonExistent = 0,
    Configuring = 1,
    WaitingForId = 2,
    Established = 3,
    TimedOut = 4,
    DeferredDelete = 5,
    Closing = 6,
}

/// Connection Object (`0x05/<inst>/2`) Instance Type values (CIP Vol. 1 Table 3-4.12).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConnectionInstanceType {
    Explicit = 0,
    Io = 1,
    CipBridged = 2,
}

/// Connection Object (`0x05/<inst>/12`) Watchdog Timeout Action values (CIP Vol. 1 Table 3-4.19).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConnectionWatchdogAction {
    TimedOut = 0,
    AutoDelete = 1,
    AutoReset = 2,
    DeferredDelete = 3,
}

/// Acknowledge Handler Object (`0x2B`) standard instance attribute IDs (CIP Vol. 1 §5A-31.3 Table 5A-31.3).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AckHandlerAttr {
    AckTimer = 1,
    RetryLimit = 2,
    CosProducingConnInst = 3,
    AckListSize = 4,
    AckList = 5,
    DataWithAckPathListSize = 6,
    DataWithAckPathList = 7,
}

/// Standard CIP Class IDs used across the DeviceNet core and device layers.
///
/// cbindgen:ignore
pub mod class_id {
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

/// Standard CIP and DeviceNet explicit service codes.
///
/// cbindgen:ignore
pub mod service {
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

/// DeviceNet / CIP additional status codes paired with a general status byte.
///
/// cbindgen:ignore
pub mod additional_status {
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

/// CIP General Status codes (CIP Vol. 1 Table B-1.1) matching [`crate::CipError`].
///
/// cbindgen:ignore
pub mod general_status {
    use super::CipGeneralStatus;

    pub const CONNECTION_FAILURE: u8 = CipGeneralStatus::ConnectionFailure as u8;
    pub const RESOURCE_UNAVAILABLE: u8 = CipGeneralStatus::ResourceUnavailable as u8;
    pub const PATH_SEGMENT_ERROR: u8 = CipGeneralStatus::PathSegmentError as u8;
    pub const PATH_DESTINATION_UNKNOWN: u8 = CipGeneralStatus::PathDestinationUnknown as u8;
    pub const SERVICE_NOT_SUPPORTED: u8 = CipGeneralStatus::ServiceNotSupported as u8;
    pub const INVALID_ATTRIBUTE_VALUE: u8 = CipGeneralStatus::InvalidAttributeValue as u8;
    pub const ALREADY_IN_REQUESTED_MODE: u8 = CipGeneralStatus::AlreadyInRequestedMode as u8;
    pub const OBJECT_STATE_CONFLICT: u8 = CipGeneralStatus::ObjectStateConflict as u8;
    pub const ATTRIBUTE_NOT_SETTABLE: u8 = CipGeneralStatus::AttributeNotSettable as u8;
    pub const DEVICE_STATE_CONFLICT: u8 = CipGeneralStatus::DeviceStateConflict as u8;
    pub const REPLY_DATA_TOO_LARGE: u8 = CipGeneralStatus::ReplyDataTooLarge as u8;
    pub const NOT_ENOUGH_DATA: u8 = CipGeneralStatus::NotEnoughData as u8;
    pub const ATTRIBUTE_NOT_SUPPORTED: u8 = CipGeneralStatus::AttributeNotSupported as u8;
    pub const TOO_MUCH_DATA: u8 = CipGeneralStatus::TooMuchData as u8;
    pub const OBJECT_DOES_NOT_EXIST: u8 = CipGeneralStatus::ObjectDoesNotExist as u8;
    pub const STORE_OPERATION_FAILURE: u8 = CipGeneralStatus::StoreOperationFailure as u8;
    pub const VENDOR_SPECIFIC_ERROR: u8 = CipGeneralStatus::VendorSpecificError as u8;
    pub const INVALID_PARAMETER: u8 = CipGeneralStatus::InvalidParameter as u8;
    pub const ATTRIBUTE_NOT_GETTABLE: u8 = CipGeneralStatus::AttributeNotGettable as u8;
}

/// Standard CIP object class and instance attribute IDs.
///
/// cbindgen:ignore
pub mod attr {
    use super::CipClassAttr;

    /// Class (instance 0) Revision attribute.
    pub const CLASS_REVISION: u16 = CipClassAttr::Revision as u16;
    /// Class (instance 0) Max Instance attribute.
    pub const CLASS_MAX_INSTANCE: u16 = CipClassAttr::MaxInstance as u16;
    /// Class (instance 0) Number of Instances attribute.
    pub const CLASS_NUM_INSTANCES: u16 = CipClassAttr::NumInstances as u16;

    /// Identity Object (`0x01`) instance attributes (CIP Vol. 1 §5A-2.3).
    pub mod identity {
        use super::super::IdentityAttr;

        pub const VENDOR_ID: u16 = IdentityAttr::VendorId as u16;
        pub const DEVICE_TYPE: u16 = IdentityAttr::DeviceType as u16;
        pub const PRODUCT_CODE: u16 = IdentityAttr::ProductCode as u16;
        pub const REVISION: u16 = IdentityAttr::Revision as u16;
        pub const STATUS: u16 = IdentityAttr::Status as u16;
        pub const SERIAL_NUMBER: u16 = IdentityAttr::SerialNumber as u16;
        pub const PRODUCT_NAME: u16 = IdentityAttr::ProductName as u16;
    }

    /// Message Router (`0x02`) instance attributes (CIP Vol. 1 §5A-3.3).
    pub mod message_router {
        use super::super::MessageRouterAttr;

        pub const OBJECT_LIST: u16 = MessageRouterAttr::ObjectList as u16;
        pub const NUMBER_AVAILABLE: u16 = MessageRouterAttr::NumberAvailable as u16;
        pub const NUMBER_ACTIVE: u16 = MessageRouterAttr::NumberActive as u16;
        pub const ACTIVE_CONNECTIONS: u16 = MessageRouterAttr::ActiveConnections as u16;
    }

    /// DeviceNet Object (`0x03`) instance attributes (Vol. 3 §5-4.2).
    pub mod devicenet {
        use super::super::DeviceNetAttr;

        pub const MAC_ID: u16 = DeviceNetAttr::MacId as u16;
        pub const BAUD_RATE: u16 = DeviceNetAttr::BaudRate as u16;
        pub const BOI: u16 = DeviceNetAttr::Boi as u16;
        pub const BUS_OFF_COUNTER: u16 = DeviceNetAttr::BusOffCounter as u16;
        pub const ALLOCATION_INFO: u16 = DeviceNetAttr::AllocationInfo as u16;
        pub const MAC_SWITCH_CHANGED: u16 = DeviceNetAttr::MacSwitchChanged as u16;
        pub const BAUD_SWITCH_CHANGED: u16 = DeviceNetAttr::BaudSwitchChanged as u16;
        pub const MAC_SWITCH_VALUE: u16 = DeviceNetAttr::MacSwitchValue as u16;
        pub const BAUD_SWITCH_VALUE: u16 = DeviceNetAttr::BaudSwitchValue as u16;
    }

    /// Assembly Object (`0x04`) instance attributes (CIP Vol. 1 §5A-5.3).
    pub mod assembly {
        use super::super::AssemblyAttr;

        pub const DATA: u16 = AssemblyAttr::Data as u16;
        pub const SIZE: u16 = AssemblyAttr::Size as u16;
    }

    /// Connection Object (`0x05`) instance attributes (CIP Vol. 1 §3-4.3).
    pub mod connection {
        use super::super::ConnectionAttr;

        pub const STATE: u16 = ConnectionAttr::State as u16;
        pub const INSTANCE_TYPE: u16 = ConnectionAttr::InstanceType as u16;
        pub const TRANSPORT_CLASS_TRIGGER: u16 = ConnectionAttr::TransportClassTrigger as u16;
        pub const PRODUCED_CONN_ID: u16 = ConnectionAttr::ProducedConnId as u16;
        pub const CONSUMED_CONN_ID: u16 = ConnectionAttr::ConsumedConnId as u16;
        pub const INITIAL_COMM_CHAR: u16 = ConnectionAttr::InitialCommChar as u16;
        pub const PRODUCED_CONN_SIZE: u16 = ConnectionAttr::ProducedConnSize as u16;
        pub const CONSUMED_CONN_SIZE: u16 = ConnectionAttr::ConsumedConnSize as u16;
        pub const EXPECTED_PACKET_RATE: u16 = ConnectionAttr::ExpectedPacketRate as u16;
        pub const WATCHDOG_TIMEOUT_ACTION: u16 = ConnectionAttr::WatchdogTimeoutAction as u16;
        pub const PRODUCED_CONN_PATH_LEN: u16 = ConnectionAttr::ProducedConnPathLen as u16;
        pub const PRODUCED_CONN_PATH: u16 = ConnectionAttr::ProducedConnPath as u16;
        pub const CONSUMED_CONN_PATH_LEN: u16 = ConnectionAttr::ConsumedConnPathLen as u16;
        pub const CONSUMED_CONN_PATH: u16 = ConnectionAttr::ConsumedConnPath as u16;
        pub const PRODUCED_INHIBIT_TIME: u16 = ConnectionAttr::ProductionInhibitTime as u16;
    }

    /// Acknowledge Handler (`0x2B`) instance attributes (CIP Vol. 1 §5A-31.3 Table 5A-31.3).
    pub mod ack_handler {
        use super::super::AckHandlerAttr;

        pub const ACK_TIMER: u16 = AckHandlerAttr::AckTimer as u16;
        pub const RETRY_LIMIT: u16 = AckHandlerAttr::RetryLimit as u16;
        pub const COS_PRODUCING_CONN_INST: u16 = AckHandlerAttr::CosProducingConnInst as u16;
        pub const ACK_LIST_SIZE: u16 = AckHandlerAttr::AckListSize as u16;
        pub const ACK_LIST: u16 = AckHandlerAttr::AckList as u16;
        pub const DATA_WITH_ACK_PATH_LIST_SIZE: u16 =
            AckHandlerAttr::DataWithAckPathListSize as u16;
        pub const DATA_WITH_ACK_PATH_LIST: u16 = AckHandlerAttr::DataWithAckPathList as u16;
    }
}

/// Connection Object (`0x05`) protocol constants (CIP Vol. 1 §3-4, DeviceNet Vol. 3 §3-5).
///
/// cbindgen:ignore
pub mod connection {
    use super::{
        ConnectionInstanceType, ConnectionState, ConnectionWatchdogAction, DeviceNetAllocFlag,
        PredefinedConnectionInstance,
    };

    /// Predefined Connection Object instance IDs (Vol. 3 §3-5).
    pub const INSTANCE_EXPLICIT: u16 = PredefinedConnectionInstance::Explicit as u16;
    pub const INSTANCE_POLL: u16 = PredefinedConnectionInstance::Poll as u16;
    pub const INSTANCE_BIT_STROBE: u16 = PredefinedConnectionInstance::BitStrobe as u16;
    pub const INSTANCE_COS_CYCLIC: u16 = PredefinedConnectionInstance::CosCyclic as u16;
    pub const INSTANCE_MULTICAST_POLL: u16 = PredefinedConnectionInstance::MulticastPoll as u16;

    /// Connection `state` attribute (`0x05/*/1`) wire values.
    #[repr(u8)]
    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    pub enum State {
        Absent = ConnectionState::NonExistent as u8,
        Configuring = ConnectionState::Configuring as u8,
        Established = ConnectionState::Established as u8,
        TimedOut = ConnectionState::TimedOut as u8,
        Deferred = ConnectionState::DeferredDelete as u8,
    }

    /// Connection `instance_type` attribute (`0x05/*/2`).
    pub const TYPE_EXPLICIT: u8 = ConnectionInstanceType::Explicit as u8;
    pub const TYPE_IO: u8 = ConnectionInstanceType::Io as u8;

    /// Transport class & trigger (`0x05/*/3`) for server connections.
    pub const TRANSPORT_EXPLICIT_SERVER: u8 = 0x83;
    /// Initial communication characteristics (`0x05/*/6`) by message group.
    pub const INIT_COMM_GROUP1: u8 = 0x00;
    pub const INIT_COMM_PREDEF_IO: u8 = 0x01;
    pub const INIT_COMM_BIT_STROBE: u8 = 0x02;
    pub const INIT_COMM_GROUP2: u8 = 0x21;
    pub const INIT_COMM_GROUP3: u8 = 0x33;
    pub const INIT_COMM_EXPLICIT_PREDEF: u8 = 0x22;
    pub const INIT_COMM_POLL: u8 = 0x0F;
    pub const INIT_COMM_EVENT: u8 = 0xF1;

    /// Watchdog timeout action (`0x05/*/12`) wire values.
    pub const WTA_TIMED_OUT: u8 = ConnectionWatchdogAction::TimedOut as u8;
    pub const WTA_AUTO_DELETE: u8 = ConnectionWatchdogAction::AutoDelete as u8;
    pub const WTA_AUTO_RESET: u8 = ConnectionWatchdogAction::AutoReset as u8;
    pub const WTA_DEFERRED_DELETE: u8 = ConnectionWatchdogAction::DeferredDelete as u8;
    pub const WTA_MAX_IO_ACTION: u8 = WTA_AUTO_RESET;

    /// Watchdog interval multiplier applied to Expected Packet Rate (EPR).
    pub const WATCHDOG_MULTIPLIER: u64 = 4;
    /// Default Expected Packet Rate (ms) when a connection is allocated.
    pub const DEFAULT_EPR_MS: u16 = 2_500;
    /// Minimum initial pre-consumption timeout before first I/O command (ms).
    pub const PRE_CONSUMPTION_MS: u64 = 10_000;

    /// Allocation choice byte requires Explicit Messaging bit (`0x01`) and rejects reserved bit 7 (`0x80`).
    pub const ALLOC_EXPLICIT: u8 = DeviceNetAllocFlag::Explicit as u8;
    pub const ALLOC_POLL: u8 = DeviceNetAllocFlag::Poll as u8;
    pub const ALLOC_BIT_STROBE: u8 = DeviceNetAllocFlag::BitStrobe as u8;
    pub const ALLOC_MULTICAST_POLL: u8 = DeviceNetAllocFlag::MulticastPoll as u8;
    pub const ALLOC_COS: u8 = DeviceNetAllocFlag::Cos as u8;
    pub const ALLOC_CYCLIC: u8 = DeviceNetAllocFlag::Cyclic as u8;
    pub const ALLOC_SUPPRESS_ACK: u8 = DeviceNetAllocFlag::AckSuppress as u8;
    pub const ALLOC_BASIC_MASK: u8 =
        ALLOC_EXPLICIT | ALLOC_POLL | ALLOC_BIT_STROBE | ALLOC_MULTICAST_POLL;
    pub const ALLOC_EXPLICIT_BIT: u8 = ALLOC_EXPLICIT;
    pub const ALLOC_DISALLOWED_MASK: u8 = 0x80;
    /// UCMM Open Request message body format byte for 16-bit class / 16-bit instance (`16/16`).
    pub const UCMM_BODY_FORMAT_16_16: u8 = 2;
    /// COS/Cyclic produced-connection trigger and acknowledgment flags (`0x10`/`0x20`/`0x40`).
    pub const IO_TRIGGER_COS: u8 = 0x10;
    pub const IO_TRIGGER_CYCLIC: u8 = 0x20;
    pub const IO_UNACKNOWLEDGED: u8 = 0x40;
}

/// Identity Object (`0x01/1/5`) Status word bitmasks (CIP Vol. 1 §5A-2.3.5).
///
/// cbindgen:ignore
pub mod identity_status {
    use super::{IDENTITY_STATUS_EXT_SHIFT, IdentityExtStatus, IdentityStatusBit};

    pub const OWNED: u16 = IdentityStatusBit::Owned as u16;
    pub const CONFIGURED: u16 = IdentityStatusBit::Configured as u16;
    pub const EXTENDED_MASK: u16 = IdentityStatusBit::ExtMask as u16;
    pub const EXTENDED_SHIFT: u16 = IDENTITY_STATUS_EXT_SHIFT;
    pub const MINOR_RECOVERABLE_FAULT: u16 = IdentityStatusBit::MinorRecovFault as u16;
    pub const MINOR_UNRECOVERABLE_FAULT: u16 = IdentityStatusBit::MinorUnrecovFault as u16;
    pub const MAJOR_RECOVERABLE_FAULT: u16 = IdentityStatusBit::MajorRecovFault as u16;
    pub const MAJOR_UNRECOVERABLE_FAULT: u16 = IdentityStatusBit::MajorUnrecovFault as u16;
    /// Bits controllable by application dictionaries (`Configured` + fault bits `8..=11`).
    pub const APPLICATION_MASK: u16 = CONFIGURED
        | MINOR_RECOVERABLE_FAULT
        | MINOR_UNRECOVERABLE_FAULT
        | MAJOR_RECOVERABLE_FAULT
        | MAJOR_UNRECOVERABLE_FAULT;

    /// Extended Device Status values encoded in bits `4..=7`.
    pub const EXT_SELF_TESTING: u16 = IdentityExtStatus::SelfTesting as u16;
    pub const EXT_FIRMWARE_UPDATE: u16 = IdentityExtStatus::FirmwareUpdate as u16;
    pub const EXT_IO_FAULT: u16 = IdentityExtStatus::IoFault as u16;
    pub const EXT_NO_IO: u16 = IdentityExtStatus::NoIo as u16;
    pub const EXT_NVM_INVALID: u16 = IdentityExtStatus::NvmInvalid as u16;
    pub const EXT_MINOR_FAULT: u16 = IdentityExtStatus::MinorFault as u16;
    pub const EXT_IO_RUN: u16 = IdentityExtStatus::IoRun as u16;
    pub const EXT_IO_IDLE: u16 = IdentityExtStatus::IoIdle as u16;

    /// Maximum Identity product name length in bytes (CIP Vol. 1 §5A-2.3.7).
    pub const MAX_PRODUCT_NAME_LEN: usize = 32;
}

/// DeviceNet CAN 11-bit identifier layout and Duplicate MAC check constants (Vol. 3 §2-2, §2-3).
///
/// cbindgen:ignore
pub mod can_id {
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

    /// Group 1 CAN ID bases (slave/producer MAC in bits `0..=5`).
    pub const GROUP1_MULTICAST_BASE: u16 = 0x300;
    pub const GROUP1_COS_CYCLIC_BASE: u16 = 0x340;
    pub const GROUP1_BIT_STROBE_BASE: u16 = 0x380;
    pub const GROUP1_POLL_BASE: u16 = 0x3C0;

    /// Group 2 CAN ID base (`0x400 | (mac << 3) | msg_id`).
    pub const GROUP2_BASE: u16 = 0x400;
    /// Bit shift for the 6-bit MAC ID in Group 2 CAN identifiers (`0x400 | (mac << 3) | msg_id`).
    pub const MAC_SHIFT: u16 = 3;
    pub const GROUP2_MSG_BIT_STROBE_CMD: u16 = 0;
    pub const GROUP2_MSG_MULTICAST_CMD: u16 = 1;
    pub const GROUP2_MSG_COS_ACK: u16 = 2;
    pub const GROUP2_MSG_EXPLICIT_RSP: u16 = 3;
    pub const GROUP2_MSG_EXPLICIT_REQ: u16 = 4;
    pub const GROUP2_MSG_IO_CMD: u16 = 5;
    pub const GROUP2_MSG_ALLOC: u16 = 6;
    pub const GROUP2_MSG_DUP_MAC: u16 = 7;
    pub const GROUP2_COS_ACK_BASE: u16 = GROUP2_BASE | GROUP2_MSG_COS_ACK;
    pub const GROUP2_POLL_CMD_BASE: u16 = GROUP2_BASE | GROUP2_MSG_IO_CMD;
    pub const GROUP2_DUP_MAC_BASE: u16 = GROUP2_BASE | GROUP2_MSG_DUP_MAC;

    /// Group 3 CAN ID base (`0x600 | (msg_id << 6) | producer_mac`).
    pub const GROUP3_BASE: u16 = 0x600;
    pub const GROUP3_MSG_SHIFT: u16 = 6;
    pub const GROUP3_MSG_UCMM_SERVER: u16 = 4;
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

    /// Maximum message IDs per group (Vol. 3 Table 2-2.1).
    pub const GROUP1_MAX_MSG_ID: u8 = 15;
    pub const GROUP2_MAX_MSG_ID: u8 = 5;
    pub const GROUP3_MAX_MSG_ID: u8 = 4;

    /// Duplicate MAC ID check frame length in bytes (Vol. 3 §2-3).
    pub const DUP_MAC_FRAME_LEN: usize = 7;
    /// Duplicate MAC ID response flag in byte 0.
    pub const DUP_MAC_RESPONSE_BIT: u8 = 0x80;
}

/// DeviceNet Explicit and I/O fragmentation constants (Vol. 3 §2-9).
///
/// cbindgen:ignore
pub mod fragment {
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

    /// Fragment kind values (bits `6..=7`).
    pub const KIND_FIRST: u8 = 0;
    pub const KIND_MIDDLE: u8 = 1;
    pub const KIND_LAST: u8 = 2;
    pub const KIND_ACK: u8 = 3;

    pub const KIND_FIRST_BITS: u8 = KIND_FIRST << KIND_SHIFT;
    pub const KIND_MIDDLE_BITS: u8 = KIND_MIDDLE << KIND_SHIFT;
    pub const KIND_LAST_BITS: u8 = KIND_LAST << KIND_SHIFT;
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

/// CIP padded logical EPATH segment codes (CIP Vol. 1 Appendix C §C-1.4.2).
///
/// cbindgen:ignore
pub mod epath {
    pub const WIDTH_16_BIT: u8 = 0x01;
    pub const LOGICAL_CLASS_8: u8 = 0x20;
    pub const LOGICAL_CLASS_16: u8 = 0x21;
    pub const LOGICAL_INSTANCE_8: u8 = 0x24;
    pub const LOGICAL_INSTANCE_16: u8 = 0x25;
    pub const LOGICAL_ATTR_8: u8 = 0x30;
    pub const LOGICAL_ATTR_16: u8 = 0x31;
}
