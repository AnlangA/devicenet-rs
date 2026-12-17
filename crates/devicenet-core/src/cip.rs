//! CIP object paths, explicit requests/errors, I/O assembly mapping contracts, and object traits.

use crate::protocol::{
    AllocationChoice, CipGeneralStatus, IdentityStatus, additional_status, attr, class_id,
    connection, epath, service,
};
use core::error::Error;
use core::fmt;
use core::num::{NonZeroU8, NonZeroU16};

/// Direction of a CIP I/O assembly endpoint relative to this device.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IoDirection {
    /// Device-produced input assembly (sent to the scanner).
    Produced,
    /// Device-consumed output assembly (received from the scanner).
    Consumed,
}

impl fmt::Display for IoDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Produced => f.write_str("produced"),
            Self::Consumed => f.write_str("consumed"),
        }
    }
}

/// Error returned when a raw allocation choice byte does not identify one [`PredefinedConnection`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidPredefinedConnection(u8);

impl InvalidPredefinedConnection {
    /// Returns the unrecognized raw allocation choice byte.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidPredefinedConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid predefined connection choice 0x{:02x}", self.0)
    }
}

impl Error for InvalidPredefinedConnection {}

/// Individual connections in the `DeviceNet` Allocation Choice byte (Vol. 3 Ed. 1.16, Table 3-5.2).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum PredefinedConnection {
    /// Predefined explicit messaging connection (Connection Instance 1).
    Explicit = connection::ALLOC_EXPLICIT,
    /// Polled I/O connection (Connection Instance 2).
    Poll = connection::ALLOC_POLL,
    /// Bit-Strobe I/O connection (Connection Instance 3).
    BitStrobe = connection::ALLOC_BIT_STROBE,
    /// Multicast Poll I/O connection (Connection Instance 5).
    MulticastPoll = connection::ALLOC_MULTICAST_POLL,
    /// Change-of-State I/O connection (Connection Instance 4).
    ChangeOfState = connection::ALLOC_COS,
    /// Cyclic I/O connection (Connection Instance 4).
    Cyclic = connection::ALLOC_CYCLIC,
}

impl PredefinedConnection {
    /// Returns the single-bit allocation choice byte for this predefined connection.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Returns the single-bit [`AllocationChoice`] flag for this predefined connection.
    #[must_use]
    pub const fn allocation_choice(self) -> AllocationChoice {
        match self {
            Self::Explicit => AllocationChoice::EXPLICIT,
            Self::Poll => AllocationChoice::POLL,
            Self::BitStrobe => AllocationChoice::BIT_STROBE,
            Self::MulticastPoll => AllocationChoice::MULTICAST_POLL,
            Self::ChangeOfState => AllocationChoice::COS,
            Self::Cyclic => AllocationChoice::CYCLIC,
        }
    }

    /// Parses one connection bit. ACK suppression is a modifier on COS/Cyclic connections.
    #[must_use]
    pub const fn from_choice(choice: u8) -> Option<Self> {
        match choice {
            connection::ALLOC_EXPLICIT => Some(Self::Explicit),
            connection::ALLOC_POLL => Some(Self::Poll),
            connection::ALLOC_BIT_STROBE => Some(Self::BitStrobe),
            connection::ALLOC_MULTICAST_POLL => Some(Self::MulticastPoll),
            connection::ALLOC_COS => Some(Self::ChangeOfState),
            connection::ALLOC_CYCLIC => Some(Self::Cyclic),
            _ => None,
        }
    }
}

impl fmt::Display for PredefinedConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Explicit => "explicit",
            Self::Poll => "poll",
            Self::BitStrobe => "bit-strobe",
            Self::MulticastPoll => "multicast poll",
            Self::ChangeOfState => "change-of-state",
            Self::Cyclic => "cyclic",
        };
        f.write_str(label)
    }
}

impl From<PredefinedConnection> for u8 {
    fn from(conn: PredefinedConnection) -> Self {
        conn.as_u8()
    }
}

impl From<PredefinedConnection> for AllocationChoice {
    fn from(conn: PredefinedConnection) -> Self {
        conn.allocation_choice()
    }
}

impl TryFrom<u8> for PredefinedConnection {
    type Error = InvalidPredefinedConnection;

    fn try_from(choice: u8) -> Result<Self, Self::Error> {
        Self::from_choice(choice).ok_or(InvalidPredefinedConnection(choice))
    }
}

/// Validated non-zero CIP Assembly endpoint pairing an instance ID with a byte length.
///
/// Zero instance IDs and zero byte lengths are unrepresentable; absence of a direction
/// is represented as `None` inside [`IoMapping`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct AssemblyEndpoint {
    instance: NonZeroU16,
    size: NonZeroU16,
}

impl AssemblyEndpoint {
    /// Creates an endpoint when both `instance` and `size` are non-zero.
    #[must_use]
    pub const fn new(instance: u16, size: u16) -> Option<Self> {
        match (NonZeroU16::new(instance), NonZeroU16::new(size)) {
            (Some(instance), Some(size)) => Some(Self { instance, size }),
            _ => None,
        }
    }

    /// Infallibly creates an endpoint from already validated non-zero `instance` and `size` values.
    #[must_use]
    pub const fn from_non_zero(instance: NonZeroU16, size: NonZeroU16) -> Self {
        Self { instance, size }
    }

    /// Returns the non-zero CIP Assembly instance ID.
    #[must_use]
    pub const fn instance(self) -> u16 {
        self.instance.get()
    }

    /// Returns the non-zero byte length of the Assembly I/O image.
    #[must_use]
    pub const fn size(self) -> u16 {
        self.size.get()
    }
}

/// Pair of optional Assembly instance IDs for an active or proposed I/O connection.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct IoAssemblyPair {
    /// Device-produced input Assembly instance ID, if any.
    pub produced: Option<u16>,
    /// Device-consumed output Assembly instance ID, if any.
    pub consumed: Option<u16>,
}

impl IoAssemblyPair {
    /// Empty assembly pair (`produced: None`, `consumed: None`).
    pub const EMPTY: Self = Self {
        produced: None,
        consumed: None,
    };

    /// Constructs a pair from optional produced and consumed Assembly instance IDs.
    #[must_use]
    pub const fn new(produced: Option<u16>, consumed: Option<u16>) -> Self {
        Self { produced, consumed }
    }

    /// Returns `true` if neither direction carries an Assembly instance ID.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.produced.is_none() && self.consumed.is_none()
    }
}

/// Device-produced (input) and device-consumed (output) Assembly endpoints for an I/O connection.
///
/// Each direction's byte length determines whether raw (`<= 8` bytes) or fragmented I/O is used.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct IoMapping {
    /// Assembly produced by this device (scanner input).
    pub produced: Option<AssemblyEndpoint>,
    /// Assembly consumed by this device (scanner output).
    pub consumed: Option<AssemblyEndpoint>,
}

impl IoMapping {
    /// Empty I/O mapping with neither produced nor consumed endpoints.
    pub const EMPTY: Self = Self {
        produced: None,
        consumed: None,
    };

    /// Constructs an I/O mapping from optional produced and consumed endpoints.
    #[must_use]
    pub const fn new(
        produced: Option<AssemblyEndpoint>,
        consumed: Option<AssemblyEndpoint>,
    ) -> Self {
        Self { produced, consumed }
    }

    /// Returns the [`IoAssemblyPair`] of instance IDs for this mapping.
    #[must_use]
    pub const fn instances(self) -> IoAssemblyPair {
        IoAssemblyPair {
            produced: match self.produced {
                Some(ep) => Some(ep.instance()),
                None => None,
            },
            consumed: match self.consumed {
                Some(ep) => Some(ep.instance()),
                None => None,
            },
        }
    }

    /// Returns `true` if neither produced nor consumed endpoint is present.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.produced.is_none() && self.consumed.is_none()
    }
}

/// Resolves produced/consumed Assembly endpoints supported by an [`ObjectDictionary`].
///
/// Implementations must match the same layouts as explicit dispatch without sampling or
/// mutating process data, rejecting unknown instances and reversed directions.
pub trait IoAssemblyMap: ObjectDictionary {
    /// Resolves and validates a Poll I/O Assembly pair.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if either Assembly instance is unknown or has the wrong direction.
    fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError>;

    /// Resolves and validates an Assembly pair for a specific [`PredefinedConnection`] type.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the connection kind or Assembly pair is unsupported.
    fn predefined_mapping(
        &self,
        _kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        self.poll_mapping(pair)
    }
}

/// Error returned when converting an unrecognized byte into a [`ResetKind`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidResetKind(u8);

impl InvalidResetKind {
    /// Returns the rejected wire reset type byte.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidResetKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid reset kind {}", self.0)
    }
}

impl Error for InvalidResetKind {}

/// Decoded CIP object path targeting a class, instance, and optional attribute.
///
/// Instance `0` addresses the CIP class object itself rather than an instance.
///
/// # Examples
///
/// ```
/// use devicenet_core::{CipError, ObjectPath};
/// use devicenet_core::protocol::{attr, class_id};
///
/// # fn main() -> Result<(), CipError> {
/// let path = ObjectPath::attribute(class_id::ASSEMBLY, 7, attr::assembly::DATA);
/// let mut buf = [0u8; 12];
/// let len = path.encode_padded_epath(&mut buf)?;
/// assert_eq!(&buf[..len], &[0x20, 0x04, 0x24, 0x07, 0x30, 0x03]);
/// assert_eq!(ObjectPath::decode_padded_epath(&buf[..len])?, path);
/// assert_eq!(ObjectPath::decode_padded_epath(&[0x20, 4, 0x2c, 7])?, path);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ObjectPath {
    /// CIP class identifier.
    pub class: u16,
    /// CIP instance identifier (`0` addresses the class object).
    pub instance: u16,
    /// Optional CIP attribute identifier.
    pub attribute: Option<u16>,
}

#[derive(Clone, Copy)]
enum EpathFormat {
    Packed,
    Padded,
}

impl EpathFormat {
    // Vol. 1 Ed. 3.37 §C-1.4.2. A 16-bit logical value follows the segment
    // header immediately in packed paths and a required zero byte in padded paths.
    const fn segment(self, bytes: &[u8]) -> Option<(u8, u16, &[u8])> {
        match (self, bytes) {
            (_, [code, value, rest @ ..]) if *code & epath::WIDTH_16_BIT == 0 => {
                Some((*code, *value as u16, rest))
            }
            (Self::Packed, [code, lo, hi, rest @ ..])
            | (Self::Padded, [code, 0, lo, hi, rest @ ..]) => {
                Some((*code, u16::from_le_bytes([*lo, *hi]), rest))
            }
            _ => None,
        }
    }
}

impl ObjectPath {
    /// Constructs a path targeting a CIP class object (instance `0`, no attribute).
    #[must_use]
    pub const fn class(class: u16) -> Self {
        Self {
            class,
            instance: 0,
            attribute: None,
        }
    }

    /// Constructs a path targeting a CIP object instance without an attribute.
    #[must_use]
    pub const fn instance(class: u16, instance: u16) -> Self {
        Self {
            class,
            instance,
            attribute: None,
        }
    }

    /// Constructs a path targeting a specific CIP class, instance, and attribute.
    #[must_use]
    pub const fn attribute(class: u16, instance: u16, attribute: u16) -> Self {
        Self {
            class,
            instance,
            attribute: Some(attribute),
        }
    }

    /// Encodes this path as a CIP padded logical EPATH (`Class`, `Instance`, optional `Attribute`).
    ///
    /// Follows CIP Vol. 1 Ed. 3.37 Appendix C §C-1.4.2, choosing 8-bit or 16-bit
    /// padded logical segments automatically for each component.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ReplyDataTooLarge`] if `out` cannot hold the encoded path.
    pub fn encode_padded_epath(self, out: &mut [u8]) -> Result<usize, CipError> {
        self.encode_epath(EpathFormat::Padded, out)
    }

    /// Encodes the class, instance and optional attribute as a packed logical EPATH.
    ///
    /// Connection attributes 14 and 16 carry byte-sized packed paths (CIP Vol. 1
    /// Ed. 3.37 §§3-4.5.14, 3-4.5.16 and C-1.4.2).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ReplyDataTooLarge`] without partially updating `out`.
    pub fn encode_packed_epath(self, out: &mut [u8]) -> Result<usize, CipError> {
        self.encode_epath(EpathFormat::Packed, out)
    }

    fn encode_epath(self, format: EpathFormat, out: &mut [u8]) -> Result<usize, CipError> {
        let mut buf = [0u8; 12];
        let mut len = 0usize;

        let mut push_segment = |base_type: u8, value: u16| {
            if let Ok(byte) = u8::try_from(value) {
                if let Some(slot) = buf.get_mut(len..len + 2) {
                    slot.copy_from_slice(&[base_type, byte]);
                    len += 2;
                }
            } else {
                let code = base_type | epath::WIDTH_16_BIT;
                let [lo, hi] = value.to_le_bytes();
                let bytes: &[u8] = match format {
                    EpathFormat::Packed => &[code, lo, hi],
                    EpathFormat::Padded => &[code, 0, lo, hi],
                };
                if let Some(slot) = buf.get_mut(len..len + bytes.len()) {
                    slot.copy_from_slice(bytes);
                    len += bytes.len();
                }
            }
        };

        push_segment(epath::LOGICAL_CLASS_8, self.class);
        push_segment(epath::LOGICAL_INSTANCE_8, self.instance);
        if let Some(attr) = self.attribute {
            push_segment(epath::LOGICAL_ATTR_8, attr);
        }

        let dest = out.get_mut(..len).ok_or(CipError::ReplyDataTooLarge)?;
        if let Some(src) = buf.get(..len) {
            dest.copy_from_slice(src);
        }
        Ok(len)
    }

    /// Decodes a CIP padded logical EPATH (`Class`, `Instance`, optional `Attribute`).
    ///
    /// Follows CIP Vol. 1 Ed. 3.37 Appendix C §C-1.4.2, accepting 8-bit or 16-bit
    /// padded logical segments for each component and rejecting trailing bytes.
    /// An Assembly connection point denotes the corresponding instance's Data
    /// attribute (Vol. 1 §5A-5.3). A connection point must be nonzero and final.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::NotEnoughData`] if `bytes` is empty,
    /// [`CipError::PathSegmentError`] if segment headers or padding bytes are malformed,
    /// or [`CipError::TooMuchData`] if trailing bytes follow the attribute segment.
    pub const fn decode_padded_epath(bytes: &[u8]) -> Result<Self, CipError> {
        Self::decode_epath(EpathFormat::Padded, bytes)
    }

    /// Decodes a packed logical EPATH, including Assembly connection points.
    ///
    /// The 16-bit values are little endian with no padding (Vol. 1 §C-1.4.2).
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::decode_padded_epath`].
    pub const fn decode_packed_epath(bytes: &[u8]) -> Result<Self, CipError> {
        Self::decode_epath(EpathFormat::Packed, bytes)
    }

    const fn decode_epath(format: EpathFormat, bytes: &[u8]) -> Result<Self, CipError> {
        if bytes.is_empty() {
            return Err(CipError::NotEnoughData);
        }
        let Some((epath::LOGICAL_CLASS_8 | epath::LOGICAL_CLASS_16, class, after_class)) =
            format.segment(bytes)
        else {
            return Err(CipError::PathSegmentError);
        };
        let (instance, after_inst) = match format.segment(after_class) {
            Some((epath::LOGICAL_INSTANCE_8 | epath::LOGICAL_INSTANCE_16, id, rest)) => (id, rest),
            Some((
                epath::LOGICAL_CONNECTION_POINT_8 | epath::LOGICAL_CONNECTION_POINT_16,
                id,
                [],
            )) if class == class_id::ASSEMBLY && id != 0 => {
                return Ok(Self::attribute(class, id, attr::assembly::DATA));
            }
            _ => return Err(CipError::PathSegmentError),
        };
        if after_inst.is_empty() {
            return Ok(Self::instance(class, instance));
        }
        let Some((epath::LOGICAL_ATTR_8 | epath::LOGICAL_ATTR_16, attribute, trailing)) =
            format.segment(after_inst)
        else {
            return Err(CipError::PathSegmentError);
        };
        if !trailing.is_empty() {
            return Err(CipError::TooMuchData);
        }
        Ok(Self::attribute(class, instance, attribute))
    }
}

impl fmt::Display for ObjectPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.attribute {
            Some(attr) => write!(f, "0x{:02x}/{}/{}", self.class, self.instance, attr),
            None => write!(f, "0x{:02x}/{}", self.class, self.instance),
        }
    }
}

/// Decoded CIP explicit service request passed to an [`ObjectDictionary`] or [`CipClass`].
///
/// # Examples
///
/// ```
/// use devicenet_core::{CipError, Identity, Request};
/// use devicenet_core::protocol::{IdentityStatus, attr, class_id};
///
/// # fn main() -> Result<(), CipError> {
/// let id = Identity {
///     vendor_id: 1,
///     device_type: 0x1A,
///     product_code: 2,
///     major_revision: 1,
///     minor_revision: 0,
///     serial_number: 42,
/// };
/// let req = Request::get_attribute(class_id::IDENTITY, 1, attr::identity::REVISION);
/// let mut out = [0u8; 4];
/// let n = id.dispatch(req, &mut out, IdentityStatus::EMPTY, "MFC")?;
/// assert_eq!(&out[..n], &[1, 0]);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Request<'a> {
    /// CIP service code (`0x00..=0x7F`).
    pub service: u8,
    /// Decoded target object path.
    pub path: ObjectPath,
    /// Service request payload bytes.
    pub data: &'a [u8],
}

impl<'a> Request<'a> {
    /// Constructs an explicit request targeting `path` with `service` and payload `data`.
    #[must_use]
    pub const fn new(service: u8, path: ObjectPath, data: &'a [u8]) -> Self {
        Self {
            service,
            path,
            data,
        }
    }

    /// Constructs a `Get_Attribute_Single` (`0x0E`) request with an empty payload.
    #[must_use]
    pub const fn get_attribute(class: u16, instance: u16, attribute: u16) -> Self {
        Self {
            service: service::GET_ATTRIBUTE_SINGLE,
            path: ObjectPath::attribute(class, instance, attribute),
            data: &[],
        }
    }

    /// Constructs a `Set_Attribute_Single` (`0x10`) request carrying `data`.
    #[must_use]
    pub const fn set_attribute(class: u16, instance: u16, attribute: u16, data: &'a [u8]) -> Self {
        Self {
            service: service::SET_ATTRIBUTE_SINGLE,
            path: ObjectPath::attribute(class, instance, attribute),
            data,
        }
    }

    /// Constructs an instance-level service request (without an attribute segment).
    #[must_use]
    pub const fn service(service: u8, class: u16, instance: u16, data: &'a [u8]) -> Self {
        Self {
            service,
            path: ObjectPath::instance(class, instance),
            data,
        }
    }
}

/// Identity Reset service type (CIP Vol. 1 Ed. 3.37 §5A-2.4.1).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum ResetKind {
    /// Emulate cycling power as closely as possible while retaining NV attributes.
    PowerCycle = 0,
    /// Restore out-of-box defaults and then emulate cycling power.
    RestoreDefaults = 1,
}

impl ResetKind {
    /// Returns the wire reset type byte (`0` or `1`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a wire reset type byte into a [`ResetKind`], or `None` if unsupported.
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::PowerCycle),
            1 => Some(Self::RestoreDefaults),
            _ => None,
        }
    }
}

impl fmt::Display for ResetKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PowerCycle => f.write_str("power cycle"),
            Self::RestoreDefaults => f.write_str("restore defaults"),
        }
    }
}

impl TryFrom<u8> for ResetKind {
    type Error = InvalidResetKind;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_u8(value).ok_or(InvalidResetKind(value))
    }
}

impl From<ResetKind> for u8 {
    fn from(value: ResetKind) -> Self {
        value.as_u8()
    }
}

/// Error returned when converting a [`CipGeneralStatus`] or raw byte with no [`CipError`] variant.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct UnmappedCipStatus(u8);

impl UnmappedCipStatus {
    /// Returns the unmapped CIP general status byte.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for UnmappedCipStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unmapped CIP general status 0x{:02x}", self.0)
    }
}

impl Error for UnmappedCipStatus {}

/// General status values emitted by the stack (CIP Vol. 1 Ed. 3.37, Table B-1.1).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum CipError {
    /// Connection-related service failed along the connection path (`0x01`).
    ConnectionFailure = CipGeneralStatus::ConnectionFailure.as_u8(),
    /// Needed resources for the object to perform the service were unavailable (`0x02`).
    ResourceUnavailable = CipGeneralStatus::ResourceUnavailable.as_u8(),
    /// Path segment identifier or syntax was not understood (`0x04`).
    PathSegmentError = CipGeneralStatus::PathSegmentError.as_u8(),
    /// Path referenced an unknown object class, instance, or attribute (`0x05`).
    PathDestinationUnknown = CipGeneralStatus::PathDestinationUnknown.as_u8(),
    /// Requested service is not implemented or defined for this class or instance (`0x08`).
    ServiceNotSupported = CipGeneralStatus::ServiceNotSupported.as_u8(),
    /// Invalid attribute data was detected (`0x09`).
    InvalidAttributeValue = CipGeneralStatus::InvalidAttributeValue.as_u8(),
    /// Object is already in the mode or state requested by the service (`0x0B`).
    AlreadyInRequestedMode = CipGeneralStatus::AlreadyInRequestedMode.as_u8(),
    /// Object cannot perform the requested service in its current state (`0x0C`).
    ObjectStateConflict = CipGeneralStatus::ObjectStateConflict.as_u8(),
    /// Request attempted to modify a non-modifiable attribute (`0x0E`).
    AttributeNotSettable = CipGeneralStatus::AttributeNotSettable.as_u8(),
    /// Device's current mode or state prohibits executing the requested service (`0x10`).
    DeviceStateConflict = CipGeneralStatus::DeviceStateConflict.as_u8(),
    /// Response data exceeds the allocated reply buffer capacity (`0x11`).
    ReplyDataTooLarge = CipGeneralStatus::ReplyDataTooLarge.as_u8(),
    /// Request did not supply enough data to perform the specified operation (`0x13`).
    NotEnoughData = CipGeneralStatus::NotEnoughData.as_u8(),
    /// Attribute specified in the request is not supported (`0x14`).
    AttributeNotSupported = CipGeneralStatus::AttributeNotSupported.as_u8(),
    /// Request supplied more data than expected (`0x15`).
    TooMuchData = CipGeneralStatus::TooMuchData.as_u8(),
    /// Specified object instance does not exist in the device (`0x16`).
    ObjectDoesNotExist = CipGeneralStatus::ObjectDoesNotExist.as_u8(),
    /// Non-volatile attribute storage failed before the service completed (`0x19`).
    StoreOperationFailure = CipGeneralStatus::StoreOperationFailure.as_u8(),
    /// An embedded service in `Multiple_Service_Packet` returned an error (`0x1E`).
    EmbeddedServiceError = CipGeneralStatus::EmbeddedServiceError.as_u8(),
    /// Vendor-specific error occurred; see additional status for details (`0x1F`).
    VendorSpecificError = CipGeneralStatus::VendorSpecificError.as_u8(),
    /// Service request parameter did not meet specification requirements (`0x20`).
    InvalidParameter = CipGeneralStatus::InvalidParameter.as_u8(),
    /// Request attempted to read a non-readable attribute (`0x2C`).
    AttributeNotGettable = CipGeneralStatus::AttributeNotGettable.as_u8(),
}

impl CipError {
    /// Returns the CIP general status byte.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Pairs this [`CipError`] with a `DeviceNet` additional status byte.
    #[must_use]
    pub const fn with_additional(self, additional: u8) -> ExplicitError {
        ExplicitError::from_cip(self).with_additional(additional)
    }

    /// Returns the corresponding [`CipGeneralStatus`] protocol enumeration variant.
    #[must_use]
    pub const fn general_status(self) -> CipGeneralStatus {
        CipGeneralStatus::from_error(self)
    }

    /// Maps a [`CipGeneralStatus`] into a stack [`CipError`], or `None` if unmapped.
    #[must_use]
    pub const fn from_general_status(status: CipGeneralStatus) -> Option<Self> {
        Self::from_code(status.as_u8())
    }

    /// Decodes a CIP general status byte emitted by the stack, or `None` if unmapped.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0x01 => Some(Self::ConnectionFailure),
            0x02 => Some(Self::ResourceUnavailable),
            0x04 => Some(Self::PathSegmentError),
            0x05 => Some(Self::PathDestinationUnknown),
            0x08 => Some(Self::ServiceNotSupported),
            0x09 => Some(Self::InvalidAttributeValue),
            0x0b => Some(Self::AlreadyInRequestedMode),
            0x0c => Some(Self::ObjectStateConflict),
            0x0e => Some(Self::AttributeNotSettable),
            0x10 => Some(Self::DeviceStateConflict),
            0x11 => Some(Self::ReplyDataTooLarge),
            0x13 => Some(Self::NotEnoughData),
            0x14 => Some(Self::AttributeNotSupported),
            0x15 => Some(Self::TooMuchData),
            0x16 => Some(Self::ObjectDoesNotExist),
            0x19 => Some(Self::StoreOperationFailure),
            0x1e => Some(Self::EmbeddedServiceError),
            0x1f => Some(Self::VendorSpecificError),
            0x20 => Some(Self::InvalidParameter),
            0x2c => Some(Self::AttributeNotGettable),
            _ => None,
        }
    }
}

impl From<CipError> for u8 {
    fn from(err: CipError) -> Self {
        err.as_u8()
    }
}

impl TryFrom<u8> for CipError {
    type Error = UnmappedCipStatus;

    fn try_from(code: u8) -> Result<Self, Self::Error> {
        Self::from_code(code).ok_or(UnmappedCipStatus(code))
    }
}

impl TryFrom<CipGeneralStatus> for CipError {
    type Error = UnmappedCipStatus;

    fn try_from(status: CipGeneralStatus) -> Result<Self, Self::Error> {
        Self::from_general_status(status).ok_or(UnmappedCipStatus(status.as_u8()))
    }
}

impl fmt::Display for CipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::ConnectionFailure => "connection failure",
            Self::ResourceUnavailable => "resource unavailable",
            Self::PathSegmentError => "path segment error",
            Self::PathDestinationUnknown => "path destination unknown",
            Self::ServiceNotSupported => "service not supported",
            Self::InvalidAttributeValue => "invalid attribute value",
            Self::AlreadyInRequestedMode => "already in requested mode",
            Self::ObjectStateConflict => "object state conflict",
            Self::AttributeNotSettable => "attribute not settable",
            Self::DeviceStateConflict => "device state conflict",
            Self::ReplyDataTooLarge => "reply data too large",
            Self::NotEnoughData => "not enough data",
            Self::AttributeNotSupported => "attribute not supported",
            Self::TooMuchData => "too much data",
            Self::ObjectDoesNotExist => "object does not exist",
            Self::StoreOperationFailure => "store operation failure",
            Self::EmbeddedServiceError => "embedded service error",
            Self::VendorSpecificError => "vendor specific error",
            Self::InvalidParameter => "invalid parameter",
            Self::AttributeNotGettable => "attribute not gettable",
        };
        f.write_str(text)
    }
}

impl Error for CipError {}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum GeneralStatus {
    Standard(CipError),
    /// Invariant: `CipError::from_code(raw.get()).is_none()`.
    Raw(NonZeroU8),
}

/// Canonical `DeviceNet` explicit error status (`general`, `additional`) (Vol. 3 Ed. 1.16 §2-7.3.4).
///
/// Every `(general, additional)` wire pair has a single unique representation, so
/// `ExplicitError::from(CipError::InvalidParameter)` and
/// `ExplicitError::from_codes(0x20, 0xFF)` are equal, hash identically, and
/// preserve [`CipError`] formatting and [`Error::source`].
///
/// # Examples
///
/// ```
/// use devicenet_core::{CipError, ExplicitError};
/// use devicenet_core::protocol::additional_status;
///
/// let a = ExplicitError::from(CipError::InvalidParameter);
/// let b = ExplicitError::from_codes(0x20, additional_status::NONE);
/// assert_eq!(Some(a), b);
/// assert_eq!(a.cip_error(), Some(CipError::InvalidParameter));
/// assert_eq!(a.additional(), None);
///
/// let detailed = a.with_additional(0x02);
/// assert_eq!(detailed.codes(), (0x20, 0x02));
/// assert_eq!(detailed.additional(), Some(0x02));
/// ```
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ExplicitError {
    general: GeneralStatus,
    additional: u8,
}

impl ExplicitError {
    /// Creates an explicit error from a standard [`CipError`] with no additional status (`0xFF`).
    #[must_use]
    pub const fn from_cip(error: CipError) -> Self {
        Self {
            general: GeneralStatus::Standard(error),
            additional: additional_status::NONE,
        }
    }

    /// Constructs a canonical explicit error from raw `(general, additional)` wire status bytes.
    ///
    /// Supports vendor- and object-class-specific general status codes
    /// (CIP Vol. 1 Ed. 3.37, Appendix B). Returns `None` when `general == 0`,
    /// which denotes success rather than an error.
    #[must_use]
    pub const fn from_codes(general: u8, additional: u8) -> Option<Self> {
        let general = match CipError::from_code(general) {
            Some(err) => GeneralStatus::Standard(err),
            None => match NonZeroU8::new(general) {
                Some(raw) => GeneralStatus::Raw(raw),
                None => return None,
            },
        };
        Some(Self {
            general,
            additional,
        })
    }

    /// Replaces the `DeviceNet` additional status byte on this error.
    #[must_use]
    pub const fn with_additional(self, additional: u8) -> Self {
        Self { additional, ..self }
    }

    /// Returns the mapped standard [`CipError`], or `None` for vendor/unmapped general status codes.
    #[must_use]
    pub const fn cip_error(self) -> Option<CipError> {
        match self.general {
            GeneralStatus::Standard(err) => Some(err),
            GeneralStatus::Raw(_) => None,
        }
    }

    /// Returns the non-zero CIP general status wire byte.
    #[must_use]
    pub const fn general_status(self) -> u8 {
        match self.general {
            GeneralStatus::Standard(err) => err.as_u8(),
            GeneralStatus::Raw(raw) => raw.get(),
        }
    }

    /// Returns the raw `DeviceNet` additional status wire byte (`0xFF` when none).
    #[must_use]
    pub const fn additional_status(self) -> u8 {
        self.additional
    }

    /// Returns the `DeviceNet` additional status byte, or `None` when equal to `0xFF`.
    #[must_use]
    pub const fn additional(self) -> Option<u8> {
        if self.additional == additional_status::NONE {
            None
        } else {
            Some(self.additional)
        }
    }

    /// Returns `(general, additional)` `DeviceNet` wire status bytes.
    #[must_use]
    pub const fn codes(self) -> (u8, u8) {
        (self.general_status(), self.additional_status())
    }
}

impl fmt::Display for ExplicitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.general, self.additional()) {
            (GeneralStatus::Standard(err), None) => err.fmt(f),
            (GeneralStatus::Standard(err), Some(add)) => {
                write!(f, "{err} (additional 0x{add:02x})")
            }
            (GeneralStatus::Raw(raw), _) => write!(
                f,
                "explicit CIP status 0x{:02x}/0x{:02x}",
                raw.get(),
                self.additional
            ),
        }
    }
}

impl Error for ExplicitError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.general {
            GeneralStatus::Standard(err) => Some(err),
            GeneralStatus::Raw(_) => None,
        }
    }
}

impl From<CipError> for ExplicitError {
    fn from(error: CipError) -> Self {
        Self::from_cip(error)
    }
}

/// Application-supplied CIP object dictionary for explicit requests and I/O hooks.
///
/// Implementations accept decoded [`Request`] values and write response service
/// data into the caller's buffer. Success returns the number of bytes written,
/// including zero for an empty response; the caller discards the buffer on error.
pub trait ObjectDictionary {
    /// Returns `true` if `Connection` (`0x05/2`) path attributes (`14`/`16`) may select assemblies.
    fn supports_io_path_config(&self) -> bool {
        false
    }

    /// Resolves the byte length of an I/O assembly endpoint for the given [`IoDirection`].
    ///
    /// Used when configuring `Connection` (`0x05/2`) path attributes `14..=16`.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if dynamic I/O path configuration is unsupported
    /// or the target assembly instance is invalid for the requested direction.
    fn resolve_io_assembly_size(
        &self,
        _instance: u16,
        _direction: IoDirection,
    ) -> Result<usize, CipError> {
        Err(CipError::AttributeNotSettable)
    }

    /// Validates both I/O assembly endpoint IDs before committing a connection.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the selected produced/consumed assembly pair is
    /// invalid or incompatible in the current device state.
    fn validate_io_assemblies(&self, _pair: IoAssemblyPair) -> Result<(), CipError> {
        Ok(())
    }

    /// Notifies the application that a valid consumed I/O image was delivered.
    fn io_data_received(&mut self) {}

    /// Notifies the application once after an I/O connection becomes established.
    fn io_connection_opened(&mut self, _pair: IoAssemblyPair) {}

    /// Notifies the application once after an I/O connection becomes established,
    /// returning an error if non-volatile state persistence fails.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] (such as [`CipError::StoreOperationFailure`]) if
    /// persisting connection-open state fails.
    fn try_io_connection_opened(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.io_connection_opened(pair);
        Ok(())
    }

    /// Notifies the application once when an established I/O connection closes or times out.
    fn io_connection_closed(&mut self, _pair: IoAssemblyPair) {}

    /// Returns the short product name for `Identity` (`0x01/1/7`), at most 32 bytes.
    #[expect(
        clippy::unnecessary_literal_bound,
        reason = "implementors such as FFI ProductInfo borrow dynamically stored names from self"
    )]
    fn product_name(&self) -> &str {
        "DeviceNet Device"
    }

    /// Returns the application-owned `Configured` (bit 2) and fault bits (`8..=11`) for `Identity.Status`.
    fn identity_status(&self) -> IdentityStatus {
        IdentityStatus::EMPTY
    }

    /// Resets application state according to `kind`.
    ///
    /// [`ResetKind::PowerCycle`] retains non-volatile parameters;
    /// [`ResetKind::RestoreDefaults`] restores factory defaults before resetting.
    fn reset_application(&mut self, _kind: ResetKind) {}

    /// Resets application state according to `kind`, returning any persistence failure.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] (such as [`CipError::StoreOperationFailure`]) if
    /// resetting or persisting non-volatile defaults fails.
    fn try_reset_application(&mut self, kind: ResetKind) -> Result<(), CipError> {
        self.reset_application(kind);
        Ok(())
    }

    /// Invokes `visit` for every CIP class ID implemented by this dictionary.
    ///
    /// Duplicate IDs and ordering are deduplicated and sorted by the caller.
    fn for_each_class_id(&self, _visit: &mut dyn FnMut(u16)) {}

    /// Reports whether this dictionary claims an operation extending built-in device classes.
    ///
    /// Opaque dictionaries continue to receive requests for application classes.
    /// Use [`crate::DeclaredDictionary`] to attach a matcher to an existing dictionary.
    fn claims_extension(&self, _path: ObjectPath, _service: u8) -> bool {
        false
    }

    /// Handles a decoded CIP explicit request and writes response data into `output`.
    ///
    /// Standard [`CipError`] values convert into [`ExplicitError`] via `From`,
    /// while services that require a `DeviceNet` additional status byte can return
    /// [`CipError::with_additional`] or [`ExplicitError::from_codes`].
    ///
    /// # Errors
    ///
    /// Returns an [`ExplicitError`] describing the CIP general and optional
    /// additional status codes when the target object, service, attribute,
    /// payload, state, or output buffer capacity rejects the request.
    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8])
    -> Result<usize, ExplicitError>;
}

/// Statically identifiable CIP object class for inline dispatch (CIP Vol. 1 Ed. 3.37, Ch. 4).
///
/// The class owns its own state and handles its class object (instance `0`),
/// instances, services and attributes. Use [`crate::ClassServer`] with
/// [`crate::class_set!`] for classes sharing a device context.
pub trait CipClass {
    /// CIP class identifier handled by this implementation.
    const CLASS_ID: u16;

    /// Validates both I/O assembly endpoint IDs before committing a connection.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the proposed I/O assembly pairing is rejected.
    fn validate_io_assemblies(&self, _pair: IoAssemblyPair) -> Result<(), CipError> {
        Ok(())
    }

    /// Notifies the class that a valid consumed I/O image was delivered.
    fn io_data_received(&mut self) {}

    /// Notifies the class once after an I/O connection becomes established.
    fn io_connection_opened(&mut self, _pair: IoAssemblyPair) {}

    /// Commits an I/O binding. Revert local changes before returning an error.
    /// The static dictionary closes previously committed classes in reverse order.
    ///
    /// # Errors
    /// Returns a persistence or application failure to the connection manager.
    fn try_io_connection_opened(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.io_connection_opened(pair);
        Ok(())
    }

    /// Notifies the class once when an established I/O connection closes or times out.
    fn io_connection_closed(&mut self, _pair: IoAssemblyPair) {}

    /// Reports whether this class owns the operation at `path` for `service`.
    ///
    /// A registered class owns the entire class by default; narrow this to
    /// individual operations when composing multiple implementations of the same class.
    fn declares(&self, path: ObjectPath, _service: u8) -> bool {
        path.class == Self::CLASS_ID
    }

    /// Handles a decoded CIP explicit request targeting this class.
    ///
    /// # Errors
    ///
    /// Returns an [`ExplicitError`] describing the wire error response when the
    /// request cannot be satisfied.
    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8])
    -> Result<usize, ExplicitError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fmt_to_buf;

    const _: () = {
        const fn assert_error_bounds<T: Error + Send + Sync + 'static>() {}
        assert_error_bounds::<InvalidPredefinedConnection>();
        assert_error_bounds::<InvalidResetKind>();
        assert_error_bounds::<UnmappedCipStatus>();
        assert_error_bounds::<CipError>();
        assert_error_bounds::<ExplicitError>();
    };

    const CIP_ERROR_CASES: &[(u8, CipError, CipGeneralStatus)] = &[
        (
            0x01,
            CipError::ConnectionFailure,
            CipGeneralStatus::ConnectionFailure,
        ),
        (
            0x02,
            CipError::ResourceUnavailable,
            CipGeneralStatus::ResourceUnavailable,
        ),
        (
            0x04,
            CipError::PathSegmentError,
            CipGeneralStatus::PathSegmentError,
        ),
        (
            0x05,
            CipError::PathDestinationUnknown,
            CipGeneralStatus::PathDestinationUnknown,
        ),
        (
            0x08,
            CipError::ServiceNotSupported,
            CipGeneralStatus::ServiceNotSupported,
        ),
        (
            0x09,
            CipError::InvalidAttributeValue,
            CipGeneralStatus::InvalidAttributeValue,
        ),
        (
            0x0b,
            CipError::AlreadyInRequestedMode,
            CipGeneralStatus::AlreadyInRequestedMode,
        ),
        (
            0x0c,
            CipError::ObjectStateConflict,
            CipGeneralStatus::ObjectStateConflict,
        ),
        (
            0x0e,
            CipError::AttributeNotSettable,
            CipGeneralStatus::AttributeNotSettable,
        ),
        (
            0x10,
            CipError::DeviceStateConflict,
            CipGeneralStatus::DeviceStateConflict,
        ),
        (
            0x11,
            CipError::ReplyDataTooLarge,
            CipGeneralStatus::ReplyDataTooLarge,
        ),
        (
            0x13,
            CipError::NotEnoughData,
            CipGeneralStatus::NotEnoughData,
        ),
        (
            0x14,
            CipError::AttributeNotSupported,
            CipGeneralStatus::AttributeNotSupported,
        ),
        (0x15, CipError::TooMuchData, CipGeneralStatus::TooMuchData),
        (
            0x16,
            CipError::ObjectDoesNotExist,
            CipGeneralStatus::ObjectDoesNotExist,
        ),
        (
            0x19,
            CipError::StoreOperationFailure,
            CipGeneralStatus::StoreOperationFailure,
        ),
        (
            0x1e,
            CipError::EmbeddedServiceError,
            CipGeneralStatus::EmbeddedServiceError,
        ),
        (
            0x1f,
            CipError::VendorSpecificError,
            CipGeneralStatus::VendorSpecificError,
        ),
        (
            0x20,
            CipError::InvalidParameter,
            CipGeneralStatus::InvalidParameter,
        ),
        (
            0x2c,
            CipError::AttributeNotGettable,
            CipGeneralStatus::AttributeNotGettable,
        ),
    ];

    #[test]
    fn cip_error_and_general_status_round_trip() {
        for &(code, variant, status) in CIP_ERROR_CASES {
            assert_eq!(variant.as_u8(), code);
            assert_eq!(u8::from(variant), code);
            assert_eq!(CipError::try_from(code), Ok(variant));
            assert_eq!(variant.general_status(), status);
            assert_eq!(CipGeneralStatus::from(variant), status);
            assert_eq!(status.as_u8(), code);
            assert_eq!(CipGeneralStatus::try_from(code), Ok(status));
            assert_eq!(CipError::from_code(code), Some(variant));
            assert_eq!(CipError::from_general_status(status), Some(variant));
            assert_eq!(CipError::try_from(status), Ok(variant));
            assert!(variant.source().is_none());
        }
        assert_eq!(CipError::from_code(0x00), None);
        assert_eq!(CipError::from_code(0xff), None);
        assert_eq!(
            CipError::try_from(CipGeneralStatus::Success),
            Err(UnmappedCipStatus(0x00))
        );
        assert_eq!(
            CipError::try_from(CipGeneralStatus::ConnectionLost),
            Err(UnmappedCipStatus(0x07))
        );
        assert!(UnmappedCipStatus(0x00).source().is_none());
    }

    #[test]
    fn explicit_error_is_canonical_across_standard_and_wire_constructors() {
        let std_err = ExplicitError::from(CipError::InvalidParameter);
        let from_wire_none = ExplicitError::from_codes(0x20, additional_status::NONE).unwrap();
        assert_eq!(std_err, from_wire_none);
        assert_eq!(std_err.cip_error(), Some(CipError::InvalidParameter));
        assert_eq!(std_err.additional(), None);
        assert!(std_err.source().is_some());
        assert_eq!(std_err.codes(), (0x20, 0xff));

        let detailed = ExplicitError::from_codes(0x20, 0x02).unwrap();
        assert_eq!(CipError::InvalidParameter.with_additional(0x02), detailed);
        assert_eq!(std_err.with_additional(0x02), detailed);
        assert_eq!(detailed.cip_error(), Some(CipError::InvalidParameter));
        assert_eq!(detailed.additional(), Some(0x02));
        assert!(detailed.source().is_some());
        assert_eq!(detailed.codes(), (0x20, 0x02));

        let vendor = ExplicitError::from_codes(0xD2, 0x47).unwrap();
        assert_eq!(vendor.cip_error(), None);
        assert!(vendor.source().is_none());
        assert_eq!(vendor.codes(), (0xD2, 0x47));
        assert_eq!(ExplicitError::from_codes(0x00, 0xFF), None);

        let mut buf = [0u8; 64];
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{std_err}")),
            "invalid parameter"
        );
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{detailed}")),
            "invalid parameter (additional 0x02)"
        );
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{vendor}")),
            "explicit CIP status 0xd2/0x47"
        );
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{}", InvalidResetKind(7))),
            "invalid reset kind 7"
        );
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{}", UnmappedCipStatus(0x07))),
            "unmapped CIP general status 0x07"
        );
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{}", ResetKind::PowerCycle)),
            "power cycle"
        );
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{}", ResetKind::RestoreDefaults)),
            "restore defaults"
        );

        assert_eq!(ResetKind::try_from(0), Ok(ResetKind::PowerCycle));
        assert_eq!(ResetKind::try_from(1), Ok(ResetKind::RestoreDefaults));
        assert_eq!(ResetKind::try_from(2), Err(InvalidResetKind(2)));
        assert_eq!(u8::from(ResetKind::PowerCycle), 0);
        assert_eq!(u8::from(ResetKind::RestoreDefaults), 1);
    }

    #[test]
    fn object_path_epath_round_trips_and_rejects_malformed_segments() {
        let mut buf = [0u8; 12];
        for (path, expected) in [
            (
                ObjectPath::attribute(4, 7, 3),
                &[0x20u8, 4, 0x24, 7, 0x30, 3][..],
            ),
            (
                ObjectPath::attribute(4, 0x1234, 3),
                &[0x20, 4, 0x25, 0, 0x34, 0x12, 0x30, 3],
            ),
            (
                ObjectPath::attribute(0x1234, 0xabcd, 0x0102),
                &[
                    0x21, 0, 0x34, 0x12, 0x25, 0, 0xcd, 0xab, 0x31, 0, 0x02, 0x01,
                ],
            ),
            (ObjectPath::instance(1, 1), &[0x20, 1, 0x24, 1]),
        ] {
            let n = path.encode_padded_epath(&mut buf).unwrap();
            assert_eq!(&buf[..n], expected);
            assert_eq!(ObjectPath::decode_padded_epath(&buf[..n]), Ok(path));
        }

        assert_eq!(
            ObjectPath::attribute(4, 7, 3).encode_padded_epath(&mut buf[..5]),
            Err(CipError::ReplyDataTooLarge)
        );
        assert_eq!(
            ObjectPath::decode_padded_epath(&[]),
            Err(CipError::NotEnoughData)
        );
        assert_eq!(
            ObjectPath::decode_padded_epath(&[0x21, 1, 4, 0, 0x24, 7]),
            Err(CipError::PathSegmentError)
        );
        assert_eq!(
            ObjectPath::decode_padded_epath(&[0x20, 4, 0x24, 7, 0x30, 3, 0x99]),
            Err(CipError::TooMuchData)
        );

        let mut text = [0u8; 32];
        assert_eq!(
            fmt_to_buf(
                &mut text,
                format_args!("{}", ObjectPath::attribute(3, 1, 3))
            ),
            "0x03/1/3"
        );
        assert_eq!(
            fmt_to_buf(&mut text, format_args!("{}", ObjectPath::instance(1, 1))),
            "0x01/1"
        );
    }

    #[test]
    fn assembly_connection_points_are_complete_data_paths() {
        // CIP Vol. 1 Ed. 3.37 §§5A-5.3, C-1.4.2. Only the Assembly
        // object gives a Connection Point this instance/attribute meaning.
        let short = ObjectPath::attribute(4, 7, 3);
        let long = ObjectPath::attribute(4, 0x1234, 3);
        assert_eq!(
            ObjectPath::decode_padded_epath(&[0x20, 4, 0x2c, 7]),
            Ok(short)
        );
        assert_eq!(
            ObjectPath::decode_packed_epath(&[0x20, 4, 0x2c, 7]),
            Ok(short)
        );
        assert_eq!(
            ObjectPath::decode_padded_epath(&[0x21, 0, 4, 0, 0x2d, 0, 0x34, 0x12]),
            Ok(long)
        );
        assert_eq!(
            ObjectPath::decode_packed_epath(&[0x21, 4, 0, 0x2d, 0x34, 0x12]),
            Ok(long)
        );
        for malformed in [
            &[0x20, 4, 0x2c, 0][..],
            &[0x20, 4, 0x2d, 0, 0, 0],
            &[0x20, 4, 0x2d, 1, 7, 0],
            &[0x20, 4, 0x2d, 0x34, 0x12],
            &[0x20, 4, 0x2c, 7, 0x30, 3],
            &[0x20, 4, 0x2d, 0, 7, 0, 0x2c, 1],
            &[0x20, 5, 0x2c, 7],
            &[0x20, 4, 0x2e, 0, 7, 0, 0, 0],
        ] {
            assert_eq!(
                ObjectPath::decode_padded_epath(malformed),
                Err(CipError::PathSegmentError)
            );
        }
        for malformed in [
            &[0x20, 4, 0x2d, 0, 0][..],
            &[0x20, 4, 0x2d, 0, 7, 0],
            &[0x20, 4, 0x2c, 7, 0x30, 3],
            &[0x20, 5, 0x2c, 7],
        ] {
            assert_eq!(
                ObjectPath::decode_packed_epath(malformed),
                Err(CipError::PathSegmentError)
            );
        }
    }

    #[test]
    fn packed_paths_encode_each_wide_component_without_padding() {
        let path = ObjectPath::attribute(0x1234, 0xabcd, 0x0102);
        let mut out = [0xa5; 9];
        assert_eq!(
            path.encode_packed_epath(&mut out[..8]),
            Err(CipError::ReplyDataTooLarge)
        );
        assert_eq!(out, [0xa5; 9]);
        assert_eq!(path.encode_packed_epath(&mut out), Ok(9));
        assert_eq!(out, [0x21, 0x34, 0x12, 0x25, 0xcd, 0xab, 0x31, 2, 1]);
        assert_eq!(ObjectPath::decode_packed_epath(&out), Ok(path));
    }

    #[test]
    fn assembly_endpoint_and_io_mapping_reject_zero_sentinels() {
        assert_eq!(AssemblyEndpoint::new(0, 4), None);
        assert_eq!(AssemblyEndpoint::new(4, 0), None);
        let ep = AssemblyEndpoint::new(6, 4).unwrap();
        assert_eq!(ep.instance(), 6);
        assert_eq!(ep.size(), 4);
        let map = IoMapping::new(Some(ep), None);
        assert!(!map.is_empty());
        assert_eq!(map.instances(), IoAssemblyPair::new(Some(6), None));
        assert!(IoMapping::EMPTY.is_empty());
        assert!(IoAssemblyPair::EMPTY.is_empty());
    }
}
