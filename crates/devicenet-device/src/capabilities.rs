use crate::{Device, NonvolatileStore};
use devicenet_core::{ObjectDictionary, protocol::connection};

/// Individual connections in the Allocation Choice byte (Vol. 3 Ed. 1.16, Table 3-5.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum PredefinedConnection {
    Explicit = connection::ALLOC_EXPLICIT,
    Poll = connection::ALLOC_POLL,
    BitStrobe = connection::ALLOC_BIT_STROBE,
    MulticastPoll = connection::ALLOC_MULTICAST_POLL,
    ChangeOfState = connection::ALLOC_COS,
    Cyclic = connection::ALLOC_CYCLIC,
}

impl PredefinedConnection {
    /// Parses one connection bit. ACK suppression is a modifier on other connections.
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
    pub fn predefined_capability(&self, connection: PredefinedConnection) -> PredefinedCapability {
        use PredefinedCapability::*;
        use PredefinedConnection::*;
        let selected = match connection {
            Explicit => cfg!(any(feature = "group2-only", feature = "ucmm")),
            Poll => cfg!(feature = "poll"),
            BitStrobe => cfg!(feature = "bit-strobe"),
            MulticastPoll => cfg!(feature = "multicast-poll"),
            ChangeOfState => cfg!(feature = "cos"),
            Cyclic => cfg!(feature = "cyclic"),
        };
        if !selected {
            return Disabled;
        }
        if self.supported_choices() & connection as u8 != 0 {
            Allocatable
        } else {
            Unavailable
        }
    }
}
