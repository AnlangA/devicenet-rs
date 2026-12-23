//! CIP Vol. 1 Ed. 3.37 & `DeviceNet` Vol. 3 Ed. 1.16 C-ABI protocol enums (`devicenet_cip.h`).

use devicenet_core::ResetKind;
use devicenet_core::protocol::{
    AllocationChoice, CipDataType, CipGeneralStatus, ConnectionState, DEVICENET_MAC_ID_MAX,
    DEVICENET_MAC_ID_OUT_OF_BOX, IdentityExtStatus, IdentityStatus, WatchdogTimeoutAction,
    additional_status, alloc_status, attr, class_id, conn_status, connection, service,
};

/// Bit shift of the Extended Device Status field inside `Identity.Status` (`0x01/1/5`).
pub const CIP_ID_STATUS_EXT_SHIFT: u16 = 4;
/// Reply bit bitwise-ORed with a CIP request service code in positive responses (`0x80`).
pub const CIP_SVC_REPLY_BIT: u8 = 0x80;
/// Maximum valid `DeviceNet` MAC ID (`0..=63`, Vol. 3 §2-2).
pub const DN_MAC_ID_MAX: u8 = 63;
/// Standard `DeviceNet` out-of-box default MAC ID (`63`, Vol. 3 §5-4.2.1).
pub const DN_MAC_ID_OUT_OF_BOX: u8 = 63;

/// Standard CIP Common Class IDs (CIP Vol. 1 Ed. 3.37 §5A-1 Table 5A-1.1).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CipClassId {
    /// Identity Object (CIP Vol. 1 §5A-2).
    Identity = 0x01,
    /// Message Router Object (CIP Vol. 1 §5A-3).
    MessageRouter = 0x02,
    /// `DeviceNet` Object (`DeviceNet` Vol. 3 §5-4).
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

/// Predefined Master/Slave Connection Object (`0x05`) Instance IDs (`DeviceNet` Vol. 3 §3-5).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PredefinedConnectionInstance {
    /// Predefined Explicit Messaging connection (`1`).
    Explicit = 1,
    /// Predefined Polled I/O connection (`2`).
    Poll = 2,
    /// Predefined Bit-Strobe I/O connection (`3`).
    BitStrobe = 3,
    /// Predefined Change-of-State / Cyclic I/O connection (`4`).
    CosCyclic = 4,
    /// Predefined Multicast Polled I/O connection (`5`).
    MulticastPoll = 5,
}

/// Standard CIP Common Service codes (CIP Vol. 1 Ed. 3.37 Appendix A Table A-3.1).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CipService {
    /// `Get_Attributes_All` (`0x01`).
    GetAttributesAll = 0x01,
    /// `Set_Attributes_All` (`0x02`).
    SetAttributesAll = 0x02,
    /// `Get_Attribute_List` (`0x03`).
    GetAttributeList = 0x03,
    /// `Set_Attribute_List` (`0x04`).
    SetAttributeList = 0x04,
    /// `Reset` (`0x05`).
    Reset = 0x05,
    /// `Start` (`0x06`).
    Start = 0x06,
    /// `Stop` (`0x07`).
    Stop = 0x07,
    /// `Create` (`0x08`).
    Create = 0x08,
    /// `Delete` (`0x09`).
    Delete = 0x09,
    /// `Multiple_Service_Packet` (`0x0A`).
    MultipleServicePacket = 0x0A,
    /// `Apply_Attributes` (`0x0D`).
    ApplyAttributes = 0x0D,
    /// `Get_Attribute_Single` (`0x0E`).
    GetAttributeSingle = 0x0E,
    /// `Set_Attribute_Single` (`0x10`).
    SetAttributeSingle = 0x10,
    /// `Find_Next_Object_Instance` (`0x11`).
    FindNextObjectInstance = 0x11,
    /// Unshifted `Error_Response` base service (`0x14`).
    ErrorResponseBase = 0x14,
    /// `Restore` (`0x15`).
    Restore = 0x15,
    /// `Save` (`0x16`).
    Save = 0x16,
    /// `No_Operation` (`0x17`).
    Nop = 0x17,
    /// `Get_Member` (`0x18`).
    GetMember = 0x18,
    /// `Set_Member` (`0x19`).
    SetMember = 0x19,
    /// `Insert_Member` (`0x1A`).
    InsertMember = 0x1A,
    /// `Remove_Member` (`0x1B`).
    RemoveMember = 0x1B,
    /// `Group_Sync` (`0x1C`).
    GroupSync = 0x1C,
    /// `Get_Connection_Point_Member_List` (`0x1D`).
    GetConnPointMemberList = 0x1D,
    /// `Error_Response` reply service (`0x94`).
    ErrorResponse = 0x94,
}

/// `DeviceNet` Object (`0x03`) specific service codes (`DeviceNet` Vol. 3 §3-5, §5-4.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetService {
    /// `Allocate_Master/Slave_Connection_Set` (`0x4B`).
    AllocateMasterSlave = 0x4B,
    /// `Release_Group_2_Identifier_Set` (`0x4C`).
    ReleaseMasterSlave = 0x4C,
    /// `Clear_Diagnostics` (`0x4D`).
    ClearDiagnostics = 0x4D,
}

/// `DeviceNet` UCMM explicit management service codes (`DeviceNet` Vol. 3 §2-7.2).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UcmmService {
    /// UCMM Open Request (`0x4B`).
    Open = 0x4B,
    /// UCMM Close Request (`0x4C`).
    Close = 0x4C,
    /// Positive UCMM Open Reply (`0xCB`).
    OpenReply = 0xCB,
    /// Positive UCMM Close Reply (`0xCC`).
    CloseReply = 0xCC,
}

/// Acknowledge Handler Object (`0x2B`) specific service codes (CIP Vol. 1 §5A-31.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AckHandlerService {
    /// `Add_AckData_Path` (`0x4B`).
    AddAckdataPath = 0x4B,
    /// `Remove_AckData_Path` (`0x4C`).
    RemoveAckdataPath = 0x4C,
}

/// Standard CIP General Status codes (CIP Vol. 1 Ed. 3.37 Appendix B Table B-1.1).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CipGeneralStatusAbi {
    /// Service completed successfully (`0x00`).
    Success = 0x00,
    /// Connection failure (`0x01`).
    ConnectionFailure = 0x01,
    /// Resource unavailable (`0x02`).
    ResourceUnavailable = 0x02,
    /// Invalid parameter value (`0x03`).
    InvalidParameterValue = 0x03,
    /// Path segment error (`0x04`).
    PathSegmentError = 0x04,
    /// Path destination unknown (`0x05`).
    PathDestinationUnknown = 0x05,
    /// Partial transfer (`0x06`).
    PartialTransfer = 0x06,
    /// Connection lost (`0x07`).
    ConnectionLost = 0x07,
    /// Service not supported (`0x08`).
    ServiceNotSupported = 0x08,
    /// Invalid attribute value (`0x09`).
    InvalidAttributeValue = 0x09,
    /// Attribute list error (`0x0A`).
    AttributeListError = 0x0A,
    /// Already in requested mode/state (`0x0B`).
    AlreadyInRequestedMode = 0x0B,
    /// Object state conflict (`0x0C`).
    ObjectStateConflict = 0x0C,
    /// Object already exists (`0x0D`).
    ObjectAlreadyExists = 0x0D,
    /// Attribute not settable (`0x0E`).
    AttributeNotSettable = 0x0E,
    /// Privilege violation (`0x0F`).
    PrivilegeViolation = 0x0F,
    /// Device state conflict (`0x10`).
    DeviceStateConflict = 0x10,
    /// Reply data too large (`0x11`).
    ReplyDataTooLarge = 0x11,
    /// Fragmentation of a primitive value (`0x12`).
    FragmentationOfPrimitive = 0x12,
    /// Not enough data (`0x13`).
    NotEnoughData = 0x13,
    /// Attribute not supported (`0x14`).
    AttributeNotSupported = 0x14,
    /// Too much data (`0x15`).
    TooMuchData = 0x15,
    /// Object does not exist (`0x16`).
    ObjectDoesNotExist = 0x16,
    /// Service fragmentation sequence not in progress (`0x17`).
    FragmentationOutOfSeq = 0x17,
    /// No stored attribute data (`0x18`).
    NoStoredAttributeData = 0x18,
    /// Store operation failure (`0x19`).
    StoreOperationFailure = 0x19,
    /// Routing failure: request packet too large (`0x1A`).
    RoutingReqTooLarge = 0x1A,
    /// Routing failure: response packet too large (`0x1B`).
    RoutingRspTooLarge = 0x1B,
    /// Missing attribute list entry data (`0x1C`).
    MissingAttrListEntry = 0x1C,
    /// Invalid attribute value list (`0x1D`).
    InvalidAttrValueList = 0x1D,
    /// Embedded service error (`0x1E`).
    EmbeddedServiceError = 0x1E,
    /// Vendor-specific error (`0x1F`).
    VendorSpecificError = 0x1F,
    /// Invalid parameter (`0x20`).
    InvalidParameter = 0x20,
    /// Write-once value or medium already written (`0x21`).
    WriteOnceAlreadyWritten = 0x21,
    /// Invalid reply received (`0x22`).
    InvalidReplyReceived = 0x22,
    /// Buffer overflow (`0x23`).
    BufferOverflow = 0x23,
    /// Message format error (`0x24`).
    MessageFormatError = 0x24,
    /// Key failure in path (`0x25`).
    KeyFailureInPath = 0x25,
    /// Path size invalid (`0x26`).
    PathSizeInvalid = 0x26,
    /// Unexpected attribute in list (`0x27`).
    UnexpectedAttrInList = 0x27,
    /// Invalid member ID (`0x28`).
    InvalidMemberId = 0x28,
    /// Member not settable (`0x29`).
    MemberNotSettable = 0x29,
    /// Group 2 Only server general failure (`0x2A`).
    Group2OnlyGeneralFailure = 0x2A,
    /// Unknown Modbus error (`0x2B`).
    UnknownModbusError = 0x2B,
    /// Attribute not gettable (`0x2C`).
    AttributeNotGettable = 0x2C,
    /// Instance not deletable (`0x2D`).
    InstanceNotDeletable = 0x2D,
    /// Service not supported for specified path (`0x2E`).
    SvcNotSupportedForPath = 0x2E,
}

/// `DeviceNet` additional status codes (`DeviceNet` Vol. 3 §2-7.3.4, §3-5.5, CIP Vol. 1 §3-4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetAdditionalStatus {
    /// Predefined set allocated to another master / unsupported group (`0x01`).
    AllocConflict = 0x01,
    /// Invalid/unsupported/already-allocated choice (`0x02`).
    InvalidChoice = 0x02,
    /// Group 2 Only unsupported service / no identifiers (`0x03`).
    G2oInvalidMsg6 = 0x03,
    /// Connection instance conflict / duplicate open (`0x04`).
    ResourceUnavailable = 0x04,
    /// Multicast Poll `Consumed_Connection_ID` not configured (`0x05`).
    MulticastNoConsumedId = 0x05,
    /// `Production_Inhibit_Time` exceeds `Expected_Packet_Rate` (`0x11`).
    PitExceedsEpr = 0x11,
    /// Sentinel additional status when no extended code applies (`0xFF`).
    None = 0xFF,
}

/// Standard CIP Elementary Data Type codes (CIP Vol. 1 Ed. 3.37 Appendix C Table C-6.1).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CipDataTypeAbi {
    /// 64-bit unsigned time in microseconds (`0xC0`).
    Utime = 0xC0,
    /// Boolean (`0xC1`).
    Bool = 0xC1,
    /// Signed 8-bit integer (`0xC2`).
    Sint = 0xC2,
    /// Signed 16-bit integer (`0xC3`).
    Int = 0xC3,
    /// Signed 32-bit integer (`0xC4`).
    Dint = 0xC4,
    /// Signed 64-bit integer (`0xC5`).
    Lint = 0xC5,
    /// Unsigned 8-bit integer (`0xC6`).
    Usint = 0xC6,
    /// Unsigned 16-bit integer (`0xC7`).
    Uint = 0xC7,
    /// Unsigned 32-bit integer (`0xC8`).
    Udint = 0xC8,
    /// Unsigned 64-bit integer (`0xC9`).
    Ulint = 0xC9,
    /// 32-bit IEEE 754 float (`0xCA`).
    Real = 0xCA,
    /// 64-bit IEEE 754 double (`0xCB`).
    Lreal = 0xCB,
    /// 64-bit absolute time in nanoseconds since 1970-01-01 UTC (`0xCC`).
    Stime = 0xCC,
    /// Date (`0xCD`).
    Date = 0xCD,
    /// Time of day (`0xCE`).
    TimeOfDay = 0xCE,
    /// Date and time (`0xCF`).
    DateAndTime = 0xCF,
    /// 2-byte-prefixed string (`0xD0`).
    String = 0xD0,
    /// 8-bit bit string (`0xD1`).
    Byte = 0xD1,
    /// 16-bit bit string (`0xD2`).
    Word = 0xD2,
    /// 32-bit bit string (`0xD3`).
    Dword = 0xD3,
    /// 64-bit bit string (`0xD4`).
    Lword = 0xD4,
    /// 2-byte-per-char string (`0xD5`).
    String2 = 0xD5,
    /// High-resolution duration (`0xD6`).
    Ftime = 0xD6,
    /// Signed 64-bit duration in microseconds (`0xD7`).
    Ltime = 0xD7,
    /// Short signed duration (`0xD8`).
    Itime = 0xD8,
    /// N-byte-per-char string (`0xD9`).
    StringN = 0xD9,
    /// 1-byte-prefixed short string (`0xDA`).
    ShortString = 0xDA,
    /// Signed 32-bit millisecond duration (`0xDB`).
    Time = 0xDB,
    /// Encoded CIP path segments (`0xDC`).
    Epath = 0xDC,
    /// Engineering unit code (`0xDD`).
    Engunit = 0xDD,
    /// International string (`0xDE`).
    StringI = 0xDE,
    /// 64-bit nanosecond time (`0xDF`).
    Ntime = 0xDF,
}

/// Standard CIP Class-Level (Instance `0`) attribute IDs (CIP Vol. 1 §4-4.1).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CipClassAttr {
    /// Class Revision (`1`).
    Revision = 1,
    /// Max Instance (`2`).
    MaxInstance = 2,
    /// Number of Instances (`3`).
    NumInstances = 3,
    /// Optional Attribute List (`4`).
    OptionalAttrList = 4,
    /// Optional Service List (`5`).
    OptionalSvcList = 5,
    /// Maximum ID Number Class Attributes (`6`).
    MaxClassAttrId = 6,
    /// Maximum ID Number Instance Attributes (`7`).
    MaxInstanceAttrId = 7,
    /// Max Instance `UDINT` (`200`).
    MaxInstanceUdint = 200,
    /// Number of Instances `UDINT` (`201`).
    NumInstancesUdint = 201,
}

/// Identity Object (`0x01`) instance attribute IDs (CIP Vol. 1 §5A-2.3).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IdentityAttr {
    /// Vendor ID (`1`).
    VendorId = 1,
    /// Device Type (`2`).
    DeviceType = 2,
    /// Product Code (`3`).
    ProductCode = 3,
    /// Revision (`4`).
    Revision = 4,
    /// Status word (`5`).
    Status = 5,
    /// Serial Number (`6`).
    SerialNumber = 6,
    /// Product Name (`7`).
    ProductName = 7,
    /// State (`8`).
    State = 8,
    /// Configuration Consistency Value (`9`).
    ConfigConsistency = 9,
    /// Heartbeat Interval (`10`).
    HeartbeatInterval = 10,
    /// Active Language (`11`).
    ActiveLanguage = 11,
    /// Supported Language List (`12`).
    SupportedLanguages = 12,
    /// International Product Name (`13`).
    IntlProductName = 13,
    /// Semaphore (`14`).
    Semaphore = 14,
    /// Assigned Name (`15`).
    AssignedName = 15,
    /// Assigned Description (`16`).
    AssignedDescription = 16,
    /// Geographic Location (`17`).
    GeographicLocation = 17,
    /// Protection Mode (`19`).
    ProtectionMode = 19,
}

/// Identity Object (`0x01/1/5`) Status word bitmasks (CIP Vol. 1 §5A-2.3.5).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IdentityStatusBit {
    /// Bit `0`: Owned (`0x0001`).
    Owned = 0x0001,
    /// Bit `2`: Configured (`0x0004`).
    Configured = 0x0004,
    /// Bits `4..=7`: Extended Device Status mask (`0x00F0`).
    ExtMask = 0x00F0,
    /// Bit `8`: Minor Recoverable Fault (`0x0100`).
    MinorRecovFault = 0x0100,
    /// Bit `9`: Minor Unrecoverable Fault (`0x0200`).
    MinorUnrecovFault = 0x0200,
    /// Bit `10`: Major Recoverable Fault (`0x0400`).
    MajorRecovFault = 0x0400,
    /// Bit `11`: Major Unrecoverable Fault (`0x0800`).
    MajorUnrecovFault = 0x0800,
}

/// Identity Object (`0x01/1/5`) Extended Device Status values (bits `4..=7`, CIP Vol. 1 Table 5A-2.6).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IdentityExtStatusAbi {
    /// Self-testing or unknown (`0`).
    SelfTesting = 0,
    /// Firmware update in progress (`1`).
    FirmwareUpdate = 1,
    /// At least one faulted I/O connection (`2`).
    IoFault = 2,
    /// No I/O connections established (`3`).
    NoIo = 3,
    /// Non-volatile configuration invalid (`4`).
    NvmInvalid = 4,
    /// Major fault — bit 10 or bit 11 set (`5`).
    MajorFault = 5,
    /// At least one I/O connection in run mode (`6`).
    IoRun = 6,
    /// At least one I/O connection established, all idle (`7`).
    IoIdle = 7,
    /// Reserved / not applicable (`8`).
    NotApplicable = 8,
}

/// Identity Object (`0x01`) Reset (`0x05`) service type codes (CIP Vol. 1 §5A-2.4.1).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IdentityResetType {
    /// Type `0`: emulate power cycle (`0`).
    PowerCycle = 0,
    /// Type `1`: return to out-of-box factory defaults (`1`).
    RestoreOutOfBox = 1,
    /// Type `2`: restore defaults while preserving communication parameters (`2`).
    RestoreKeepNet = 2,
}

/// Message Router Object (`0x02`) instance attribute IDs (CIP Vol. 1 §5A-3.3).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MessageRouterAttr {
    /// Supported class ID list (`1`).
    ObjectList = 1,
    /// Maximum available connections (`2`).
    NumberAvailable = 2,
    /// Number of currently active connections (`3`).
    NumberActive = 3,
    /// Active connection instance list (`4`).
    ActiveConnections = 4,
}

/// `DeviceNet` Object (`0x03`) instance attribute IDs (`DeviceNet` Vol. 3 §5-4.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetAttr {
    /// Node MAC ID (`1`).
    MacId = 1,
    /// CAN bit rate (`2`).
    BaudRate = 2,
    /// Bus-Off Interrupt behavior (`3`).
    Boi = 3,
    /// Bus-Off Counter (`4`).
    BusOffCounter = 4,
    /// Master/Slave Allocation Information (`5`).
    AllocationInfo = 5,
    /// MAC ID Switch Changed (`6`).
    MacSwitchChanged = 6,
    /// Baud Rate Switch Changed (`7`).
    BaudSwitchChanged = 7,
    /// MAC ID Switch Value (`8`).
    MacSwitchValue = 8,
    /// Baud Rate Switch Value (`9`).
    BaudSwitchValue = 9,
    /// `QuickConnect` (`10`).
    QuickConnect = 10,
    /// Diagnostic Counters (`12`).
    DiagnosticCounters = 12,
    /// Active Node Table (`13`).
    ActiveNodeTable = 13,
}

/// `DeviceNet` Object (`0x03/1/3`) Bus-Off Interrupt (BOI) values (Vol. 3 §5-4.2.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetBoi {
    /// Hold CAN controller in bus-off reset state (`0`).
    Hold = 0,
    /// Reset CAN controller and resume communication (`1`).
    ResetAndResume = 1,
}

/// `DeviceNet` Allocation Choice bitflags (`0x4B`/`0x4C` and `0x03/1/5`, Vol. 3 Table 3-5.2).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceNetAllocFlag {
    /// Bit `0`: Predefined Explicit Messaging (`0x01`).
    Explicit = 0x01,
    /// Bit `1`: Predefined Polled I/O (`0x02`).
    Poll = 0x02,
    /// Bit `2`: Predefined Bit-Strobe I/O (`0x04`).
    BitStrobe = 0x04,
    /// Bit `3`: Predefined Multicast Polled I/O (`0x08`).
    MulticastPoll = 0x08,
    /// Bit `4`: Predefined Change-of-State I/O (`0x10`).
    Cos = 0x10,
    /// Bit `5`: Predefined Cyclic I/O (`0x20`).
    Cyclic = 0x20,
    /// Bit `6`: Suppress COS/Cyclic acknowledgments (`0x40`).
    AckSuppress = 0x40,
}

/// Assembly Object (`0x04`) instance attribute IDs (CIP Vol. 1 §5A-5.3).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AssemblyAttr {
    /// Number of Members in List (`1`).
    NumMembers = 1,
    /// Member List (`2`).
    MemberList = 2,
    /// Packed Assembly Data (`3`).
    Data = 3,
    /// Data Byte Size (`4`).
    Size = 4,
    /// Member List Signature (`5`).
    MemberListSignature = 5,
}

/// Connection Object (`0x05`) instance attribute IDs (CIP Vol. 1 §3-4.3).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConnectionAttr {
    /// Connection State (`1`).
    State = 1,
    /// Instance Type (`2`).
    InstanceType = 2,
    /// Transport Class & Trigger (`3`).
    TransportClassTrigger = 3,
    /// Produced Connection ID (`4`).
    ProducedConnId = 4,
    /// Consumed Connection ID (`5`).
    ConsumedConnId = 5,
    /// Initial Comm Characteristics (`6`).
    InitialCommChar = 6,
    /// Produced Connection Size (`7`).
    ProducedConnSize = 7,
    /// Consumed Connection Size (`8`).
    ConsumedConnSize = 8,
    /// Expected Packet Rate (`9`).
    ExpectedPacketRate = 9,
    /// CIP Produced Connection ID (`10`).
    CipProducedConnId = 10,
    /// CIP Consumed Connection ID (`11`).
    CipConsumedConnId = 11,
    /// Watchdog Timeout Action (`12`).
    WatchdogTimeoutAction = 12,
    /// Produced Connection Path Length (`13`).
    ProducedConnPathLen = 13,
    /// Produced Connection Path (`14`).
    ProducedConnPath = 14,
    /// Consumed Connection Path Length (`15`).
    ConsumedConnPathLen = 15,
    /// Consumed Connection Path (`16`).
    ConsumedConnPath = 16,
    /// Production Inhibit Time (`17`).
    ProductionInhibitTime = 17,
    /// Connection Timeout Multiplier (`18`).
    TimeoutMultiplier = 18,
    /// Connection Binding List (`19`).
    BindingList = 19,
}

/// Connection Object (`0x05/<inst>/1`) State values (CIP Vol. 1 Table 3-4.11).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConnectionStateAbi {
    /// Non-existent (`0`).
    NonExistent = 0,
    /// Configuring (`1`).
    Configuring = 1,
    /// Waiting for connection ID (`2`).
    WaitingForId = 2,
    /// Established (`3`).
    Established = 3,
    /// Timed out (`4`).
    TimedOut = 4,
    /// Deferred delete (`5`).
    DeferredDelete = 5,
    /// Closing (`6`).
    Closing = 6,
}

/// Connection Object (`0x05/<inst>/2`) Instance Type values (CIP Vol. 1 Table 3-4.12).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConnectionInstanceType {
    /// Explicit Messaging (`0`).
    Explicit = 0,
    /// I/O Messaging (`1`).
    Io = 1,
    /// CIP Bridged (`2`).
    CipBridged = 2,
}

/// Connection Object (`0x05/<inst>/12`) Watchdog Timeout Action values (CIP Vol. 1 Table 3-4.19).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConnectionWatchdogActionAbi {
    /// Transition to Timed Out (`0`).
    TimedOut = 0,
    /// Auto-delete (`1`).
    AutoDelete = 1,
    /// Auto-reset (`2`).
    AutoReset = 2,
    /// Deferred delete (`3`).
    DeferredDelete = 3,
}

/// Acknowledge Handler Object (`0x2B`) instance attribute IDs (CIP Vol. 1 §5A-31.3).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AckHandlerAttr {
    /// Acknowledge Timer (`1`).
    AckTimer = 1,
    /// Retry Limit (`2`).
    RetryLimit = 2,
    /// COS Producing Connection Instance (`3`).
    CosProducingConnInst = 3,
    /// Ack List Size (`4`).
    AckListSize = 4,
    /// Ack List (`5`).
    AckList = 5,
    /// Data With Ack Path List Size (`6`).
    DataWithAckPathListSize = 6,
    /// Data With Ack Path List (`7`).
    DataWithAckPathList = 7,
}

// Compile-time value parity checks against `devicenet-core`.
const _: () = {
    assert!(
        CIP_ID_STATUS_EXT_SHIFT == IdentityStatus::EXTENDED_SHIFT,
        "EXTENDED_SHIFT drift"
    );
    assert!(CIP_SVC_REPLY_BIT == service::REPLY_BIT, "REPLY_BIT drift");
    assert!(DN_MAC_ID_MAX == DEVICENET_MAC_ID_MAX, "MAC_ID_MAX drift");
    assert!(
        DN_MAC_ID_OUT_OF_BOX == DEVICENET_MAC_ID_OUT_OF_BOX,
        "MAC_ID_OUT_OF_BOX drift"
    );

    assert!(
        CipClassId::Identity as u16 == class_id::IDENTITY,
        "class Identity drift"
    );
    assert!(
        CipClassId::MessageRouter as u16 == class_id::MESSAGE_ROUTER,
        "class MR drift"
    );
    assert!(
        CipClassId::DeviceNet as u16 == class_id::DEVICENET,
        "class DeviceNet drift"
    );
    assert!(
        CipClassId::Assembly as u16 == class_id::ASSEMBLY,
        "class Assembly drift"
    );
    assert!(
        CipClassId::Connection as u16 == class_id::CONNECTION,
        "class Connection drift"
    );
    assert!(
        CipClassId::ConnectionManager as u16 == class_id::CONNECTION_MANAGER,
        "class ConnectionManager drift"
    );
    assert!(
        CipClassId::AckHandler as u16 == class_id::ACK_HANDLER,
        "class AckHandler drift"
    );

    assert!(
        PredefinedConnectionInstance::Explicit as u16 == connection::INSTANCE_EXPLICIT,
        "conn Explicit drift"
    );
    assert!(
        PredefinedConnectionInstance::Poll as u16 == connection::INSTANCE_POLL,
        "conn Poll drift"
    );
    assert!(
        PredefinedConnectionInstance::BitStrobe as u16 == connection::INSTANCE_BIT_STROBE,
        "conn BitStrobe drift"
    );
    assert!(
        PredefinedConnectionInstance::CosCyclic as u16 == connection::INSTANCE_COS_CYCLIC,
        "conn CosCyclic drift"
    );
    assert!(
        PredefinedConnectionInstance::MulticastPoll as u16 == connection::INSTANCE_MULTICAST_POLL,
        "conn MulticastPoll drift"
    );

    assert!(
        CipService::GetAttributeSingle as u8 == service::GET_ATTRIBUTE_SINGLE,
        "svc GET drift"
    );
    assert!(
        CipService::SetAttributeSingle as u8 == service::SET_ATTRIBUTE_SINGLE,
        "svc SET drift"
    );
    assert!(CipService::Reset as u8 == service::RESET, "svc RESET drift");
    assert!(
        CipService::MultipleServicePacket as u8 == service::MULTIPLE_SERVICE_PACKET,
        "svc MULTIPLE_SERVICE_PACKET drift"
    );
    assert!(
        CipService::ErrorResponse as u8 == service::ERROR_RESPONSE,
        "svc ERROR_RESPONSE drift"
    );
    assert!(
        DeviceNetService::AllocateMasterSlave as u8 == service::ALLOCATE_MASTER_SLAVE,
        "svc ALLOC drift"
    );
    assert!(
        DeviceNetService::ReleaseMasterSlave as u8 == service::RELEASE_MASTER_SLAVE,
        "svc RELEASE drift"
    );
    assert!(
        DeviceNetService::ClearDiagnostics as u8 == service::CLEAR_DIAGNOSTICS,
        "svc CLEAR_DIAG drift"
    );
    assert!(
        UcmmService::Open as u8 == service::UCMM_OPEN,
        "UCMM open drift"
    );
    assert!(
        UcmmService::Close as u8 == service::UCMM_CLOSE,
        "UCMM close drift"
    );
    assert!(
        UcmmService::OpenReply as u8 == service::UCMM_OPEN_REPLY,
        "UCMM open reply drift"
    );
    assert!(
        UcmmService::CloseReply as u8 == service::UCMM_CLOSE_REPLY,
        "UCMM close reply drift"
    );

    assert!(
        CipGeneralStatusAbi::Success as u8 == CipGeneralStatus::Success.as_u8(),
        "status Success drift"
    );
    assert!(
        CipGeneralStatusAbi::EmbeddedServiceError as u8
            == CipGeneralStatus::EmbeddedServiceError.as_u8(),
        "status EmbeddedServiceError drift"
    );
    assert!(
        CipGeneralStatusAbi::SvcNotSupportedForPath as u8
            == CipGeneralStatus::SvcNotSupportedForPath.as_u8(),
        "status SvcNotSupportedForPath drift"
    );
    assert!(
        CipDataTypeAbi::Int as u8 == CipDataType::Int.as_u8(),
        "type Int drift"
    );
    assert!(
        CipDataTypeAbi::Real as u8 == CipDataType::Real.as_u8(),
        "type Real drift"
    );
    assert!(
        DeviceNetAdditionalStatus::AllocConflict as u8 == alloc_status::ALLOCATED_TO_ANOTHER_MASTER,
        "ext status alloc conflict drift"
    );
    assert!(
        DeviceNetAdditionalStatus::MulticastNoConsumedId as u8
            == conn_status::MULTICAST_NO_CONSUMED_ID,
        "ext status multicast drift"
    );
    assert!(
        DeviceNetAdditionalStatus::PitExceedsEpr as u8 == conn_status::PIT_EXCEEDS_EPR,
        "ext status pit drift"
    );
    assert!(
        DeviceNetAdditionalStatus::None as u8 == additional_status::NONE,
        "ext status none drift"
    );

    assert!(
        IdentityStatusBit::Owned as u16 == IdentityStatus::OWNED.bits(),
        "id status Owned drift"
    );
    assert!(
        IdentityStatusBit::Configured as u16 == IdentityStatus::CONFIGURED.bits(),
        "id status Configured drift"
    );
    assert!(
        IdentityStatusBit::ExtMask as u16 == IdentityStatus::EXTENDED_MASK,
        "id status ExtMask drift"
    );
    assert!(
        IdentityStatusBit::MinorRecovFault as u16 == IdentityStatus::MINOR_RECOVERABLE_FAULT.bits(),
        "id status MinorRecovFault drift"
    );
    assert!(
        IdentityStatusBit::MajorUnrecovFault as u16
            == IdentityStatus::MAJOR_UNRECOVERABLE_FAULT.bits(),
        "id status MajorUnrecovFault drift"
    );

    assert!(
        IdentityExtStatusAbi::MajorFault as u16 == IdentityExtStatus::MajorFault.as_u16(),
        "id ext MajorFault drift"
    );
    assert!(
        IdentityExtStatusAbi::NotApplicable as u16 == IdentityExtStatus::NotApplicable.as_u16(),
        "id ext NotApplicable drift"
    );
    assert!(
        IdentityResetType::PowerCycle as u8 == ResetKind::PowerCycle.as_u8(),
        "reset PowerCycle drift"
    );
    assert!(
        IdentityResetType::RestoreOutOfBox as u8 == ResetKind::RestoreDefaults.as_u8(),
        "reset RestoreOutOfBox drift"
    );

    assert!(
        DeviceNetAllocFlag::Explicit as u8 == AllocationChoice::EXPLICIT.bits(),
        "alloc Explicit drift"
    );
    assert!(
        DeviceNetAllocFlag::Poll as u8 == AllocationChoice::POLL.bits(),
        "alloc Poll drift"
    );
    assert!(
        DeviceNetAllocFlag::BitStrobe as u8 == AllocationChoice::BIT_STROBE.bits(),
        "alloc BitStrobe drift"
    );
    assert!(
        DeviceNetAllocFlag::MulticastPoll as u8 == AllocationChoice::MULTICAST_POLL.bits(),
        "alloc MulticastPoll drift"
    );
    assert!(
        DeviceNetAllocFlag::Cos as u8 == AllocationChoice::COS.bits(),
        "alloc Cos drift"
    );
    assert!(
        DeviceNetAllocFlag::Cyclic as u8 == AllocationChoice::CYCLIC.bits(),
        "alloc Cyclic drift"
    );
    assert!(
        DeviceNetAllocFlag::AckSuppress as u8 == AllocationChoice::ACK_SUPPRESS.bits(),
        "alloc AckSuppress drift"
    );

    assert!(
        ConnectionStateAbi::Closing as u8 == ConnectionState::Closing.as_u8(),
        "conn state Closing drift"
    );
    assert!(
        ConnectionWatchdogActionAbi::DeferredDelete as u8
            == WatchdogTimeoutAction::DeferredDelete.as_u8(),
        "conn WTA DeferredDelete drift"
    );
    assert!(
        DeviceNetAttr::Boi as u16 == attr::devicenet::BOI,
        "DeviceNet BOI attr drift"
    );
    assert!(
        AckHandlerAttr::DataWithAckPathList as u16 == attr::ack_handler::DATA_WITH_ACK_PATH_LIST,
        "AckHandler attr drift"
    );
};
