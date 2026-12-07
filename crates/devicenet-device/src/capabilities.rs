//! Compile-time and runtime capability queries for predefined `DeviceNet` connections.

use crate::Device;
use devicenet_core::PredefinedConnection;

/// Availability status of a [`PredefinedConnection`] on a [`Device`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum PredefinedCapability {
    /// Its Cargo feature is disabled.
    Disabled = 0,
    /// The transport is implemented but this mode or Assembly configuration cannot allocate it.
    Unavailable = 1,
    /// This instance accepts this connection type in an otherwise valid allocation request.
    Allocatable = 2,
}

impl<D, S, const EXP_CAP: usize, const IO_CAP: usize> Device<D, S, EXP_CAP, IO_CAP> {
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
        if self
            .core
            .supported_choices()
            .contains(connection.allocation_choice())
        {
            PredefinedCapability::Allocatable
        } else {
            PredefinedCapability::Unavailable
        }
    }
}
