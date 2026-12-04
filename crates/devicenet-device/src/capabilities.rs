use crate::{Device, NonvolatileStore};
use core::fmt;
use devicenet_core::{ObjectDictionary, protocol::connection};

/// Error returned when a raw allocation choice byte does not identify one
/// [`PredefinedConnection`].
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

impl core::error::Error for InvalidPredefinedConnection {}

/// Individual connections in the Allocation Choice byte (Vol. 3 Ed. 1.16, Table 3-5.2).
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
    /// Parses one connection bit. ACK suppression is a modifier on other connections.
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

impl From<PredefinedConnection> for u8 {
    fn from(connection: PredefinedConnection) -> Self {
        connection as Self
    }
}

impl TryFrom<u8> for PredefinedConnection {
    type Error = InvalidPredefinedConnection;

    fn try_from(choice: u8) -> Result<Self, Self::Error> {
        Self::from_choice(choice).ok_or(InvalidPredefinedConnection(choice))
    }
}

/// Availability status of a [`PredefinedConnection`] on a [`Device`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum PredefinedCapability {
    /// Its Cargo feature is disabled.
    Disabled = 0,
    /// Reserved ABI value for a future connection capability.
    Reserved = 1,
    /// The transport is implemented but this mode or Assembly configuration cannot allocate it.
    Unavailable = 2,
    /// This instance accepts this connection type in an otherwise valid allocation request.
    Allocatable = 3,
}

impl<D: ObjectDictionary, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    Device<D, S, EXP_CAP, IO_CAP>
{
    /// Reports support for a connection type independently of online state or current owner.
    #[must_use]
    pub fn predefined_capability(&self, connection: PredefinedConnection) -> PredefinedCapability {
        let selected = match connection {
            PredefinedConnection::Explicit => cfg!(any(feature = "group2-only", feature = "ucmm")),
            PredefinedConnection::Poll => cfg!(feature = "poll"),
            PredefinedConnection::BitStrobe => cfg!(feature = "bit-strobe"),
            PredefinedConnection::MulticastPoll => cfg!(feature = "multicast-poll"),
            PredefinedConnection::ChangeOfState => cfg!(feature = "cos"),
            PredefinedConnection::Cyclic => cfg!(feature = "cyclic"),
        };
        if !selected {
            return PredefinedCapability::Disabled;
        }
        if self.supported_choices() & u8::from(connection) != 0 {
            PredefinedCapability::Allocatable
        } else {
            PredefinedCapability::Unavailable
        }
    }
}
