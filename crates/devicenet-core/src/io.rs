//! Assembly endpoint resolution and predefined connection limits.

use crate::protocol::{AllocationChoice, can_id, connection};
use crate::{CipError, ObjectDictionary};
use core::error::Error;
use core::fmt;
use core::num::NonZeroU16;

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
    /// Resolves an Assembly pair and applies the limits of this connection.
    ///
    /// Explicit messaging has no Assembly endpoints and skips `resolve`. For
    /// I/O, `resolve` runs once. A Bit-Strobe command carries 64 bits on the
    /// wire, but only this device's bit reaches the application as a byte.
    /// A response fits one classic CAN frame (Vol. 3 Ed. 1.16 §3-10).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidParameter`] for endpoints on an explicit
    /// connection or a Bit-Strobe mapping over 8 produced or 1 consumed bytes.
    /// Other errors come from the supplied mapping resolver.
    ///
    /// # Examples
    ///
    /// ```
    /// use devicenet_core::{CipError, IoAssemblyPair, PredefinedConnection};
    ///
    /// let pair = IoAssemblyPair::new(Some(2), None);
    /// let resolve = |pair: IoAssemblyPair| pair.try_resolve(|_, _| Ok(12));
    /// assert!(PredefinedConnection::Poll.resolve_mapping(pair, resolve).is_ok());
    /// assert_eq!(PredefinedConnection::BitStrobe.resolve_mapping(pair, resolve),
    ///            Err(CipError::InvalidParameter));
    /// ```
    pub fn resolve_mapping(
        self,
        pair: IoAssemblyPair,
        resolve: impl FnOnce(IoAssemblyPair) -> Result<IoMapping, CipError>,
    ) -> Result<IoMapping, CipError> {
        if self == Self::Explicit {
            return if pair.is_empty() {
                Ok(IoMapping::EMPTY)
            } else {
                Err(CipError::InvalidParameter)
            };
        }
        let mapping = resolve(pair)?;
        if self == Self::BitStrobe
            && (mapping
                .produced
                .is_some_and(|ep| usize::from(ep.size()) > can_id::MAX_DLC)
                || mapping.consumed.is_some_and(|ep| ep.size() > 1))
        {
            return Err(CipError::InvalidParameter);
        }
        Ok(mapping)
    }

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

    /// Resolves the byte sizes of the requested endpoints, produced first.
    ///
    /// Absent directions skip the callback. The resolver should use the same
    /// layout as explicit access to Assembly Data without sampling process data.
    ///
    /// # Errors
    ///
    /// Stops at the first resolver error. A zero instance ID or a size outside
    /// `1..=65535` returns [`CipError::InvalidAttributeValue`].
    ///
    /// # Examples
    ///
    /// ```
    /// use devicenet_core::{AssemblyEndpoint, CipError, IoAssemblyPair, IoDirection};
    /// # fn main() -> Result<(), CipError> {
    /// let input = IoAssemblyPair::new(Some(6), None);
    /// let mapping = input.try_resolve(|id, direction| match (id, direction) {
    ///     (6, IoDirection::Produced) => Ok(8),
    ///     _ => Err(CipError::InvalidAttributeValue),
    /// })?;
    /// assert_eq!(mapping.produced, AssemblyEndpoint::new(6, 8));
    /// assert_eq!(mapping.instances(), input);
    /// # Ok(())
    /// # }
    /// ```
    pub fn try_resolve(
        self,
        mut resolve: impl FnMut(u16, IoDirection) -> Result<usize, CipError>,
    ) -> Result<IoMapping, CipError> {
        let mut endpoint = |id: u16, direction| -> Result<_, CipError> {
            let instance = NonZeroU16::new(id).ok_or(CipError::InvalidAttributeValue)?;
            let size = u16::try_from(resolve(id, direction)?)
                .ok()
                .and_then(NonZeroU16::new)
                .ok_or(CipError::InvalidAttributeValue)?;
            Ok(AssemblyEndpoint::from_non_zero(instance, size))
        };
        let produced = self
            .produced
            .map(|id| endpoint(id, IoDirection::Produced))
            .transpose()?;
        let consumed = self
            .consumed
            .map(|id| endpoint(id, IoDirection::Consumed))
            .transpose()?;
        Ok(IoMapping::new(produced, consumed))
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
    /// The default applies [`PredefinedConnection::resolve_mapping`] to
    /// [`Self::poll_mapping`]. Override this for profile-specific restrictions.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the connection kind or Assembly pair is unsupported.
    fn predefined_mapping(
        &self,
        kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        kind.resolve_mapping(pair, |pair| self.poll_mapping(pair))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_short_circuits_and_keeps_absent_directions_distinct_from_invalid_ones() {
        let invalid = Err(CipError::InvalidAttributeValue);
        let both = IoAssemblyPair::new(Some(6), Some(7));
        let never = |_, _| unreachable!("no endpoint should be queried");
        assert_eq!(
            IoAssemblyPair::EMPTY.try_resolve(never),
            Ok(IoMapping::EMPTY)
        );
        assert_eq!(
            IoAssemblyPair::new(Some(0), None).try_resolve(never),
            invalid
        );
        for size in [0, usize::from(u16::MAX) + 1] {
            assert_eq!(
                both.try_resolve(|id, direction| {
                    assert_eq!((id, direction), (6, IoDirection::Produced));
                    Ok(size)
                }),
                invalid
            );
        }
        let mut calls = 0;
        let result = both.try_resolve(|_, direction| {
            calls += 1;
            match direction {
                IoDirection::Produced => Ok(usize::from(u16::MAX)),
                IoDirection::Consumed => Err(CipError::StoreOperationFailure),
            }
        });
        assert_eq!((calls, result), (2, Err(CipError::StoreOperationFailure)));
    }

    #[test]
    fn explicit_skips_layout_lookup_and_bit_strobe_checks_both_directions() {
        let pair = IoAssemblyPair::new(Some(6), Some(7));
        let no_io = |_| unreachable!("explicit connections have no Assembly endpoints");
        let explicit = PredefinedConnection::Explicit;
        assert_eq!(
            explicit.resolve_mapping(IoAssemblyPair::EMPTY, no_io),
            Ok(IoMapping::EMPTY)
        );
        assert_eq!(
            explicit.resolve_mapping(pair, no_io),
            Err(CipError::InvalidParameter)
        );
        for (produced, consumed) in [(8, 1), (9, 1), (8, 2)] {
            let resolve = |pair: IoAssemblyPair| {
                pair.try_resolve(|_, direction| {
                    Ok(match direction {
                        IoDirection::Produced => produced,
                        IoDirection::Consumed => consumed,
                    })
                })
            };
            let result = PredefinedConnection::BitStrobe.resolve_mapping(pair, resolve);
            if (produced, consumed) == (8, 1) {
                assert_eq!(result, resolve(pair));
            } else {
                assert_eq!(result, Err(CipError::InvalidParameter));
            }
        }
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
