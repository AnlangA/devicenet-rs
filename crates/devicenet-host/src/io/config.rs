use core::fmt;
use devicenet_core::{
    MacId,
    protocol::{can_id, connection},
};

const fn instance_u8(id: u16) -> u8 {
    assert!(
        id <= u8::MAX as u16,
        "predefined connection instance fits u8"
    );
    id as u8
}

const INSTANCE_POLL_U8: u8 = instance_u8(connection::INSTANCE_POLL);
const INSTANCE_BIT_STROBE_U8: u8 = instance_u8(connection::INSTANCE_BIT_STROBE);
const INSTANCE_COS_CYCLIC_U8: u8 = instance_u8(connection::INSTANCE_COS_CYCLIC);
const INSTANCE_MULTICAST_POLL_U8: u8 = instance_u8(connection::INSTANCE_MULTICAST_POLL);

/// Predefined I/O connection class handled by [`super::IoScanner`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IoKind {
    /// Polled I/O connection (Instance 2).
    Poll,
    /// Bit-Strobe I/O connection (Instance 3).
    BitStrobe,
    /// Multicast Poll I/O connection (Instance 5).
    MulticastPoll,
    /// Change-of-State I/O connection (Instance 4, optional Instance 2 output).
    ChangeOfState,
    /// Cyclic I/O connection (Instance 4, optional Instance 2 output).
    Cyclic,
}

/// Configured predefined I/O mode and transport options for one channel.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IoMode {
    /// Polled I/O.
    Poll,
    /// Bit-Strobe I/O.
    BitStrobe,
    /// Multicast Poll I/O consuming the shared command addressed to `group`.
    MulticastPoll {
        /// MAC ID anchoring the shared Multicast Poll command identifier.
        group: MacId,
    },
    /// Change-of-State I/O. Set `produce = false` for an input-only device or when Poll owns instance 2.
    ChangeOfState {
        /// Whether COS productions require explicit acknowledgement frames.
        acknowledged: bool,
        /// Whether the host produces outputs on Instance 2 in addition to consuming Instance 4 inputs.
        produce: bool,
    },
    /// Cyclic I/O. Set `produce = false` for an input-only device or when Poll owns instance 2.
    Cyclic {
        /// Whether Cyclic productions require explicit acknowledgement frames.
        acknowledged: bool,
        /// Whether the host produces outputs on Instance 2 in addition to consuming Instance 4 inputs.
        produce: bool,
    },
}

impl IoMode {
    /// Return the connection kind corresponding to this mode.
    #[must_use]
    pub fn kind(self) -> IoKind {
        match self {
            Self::Poll => IoKind::Poll,
            Self::BitStrobe => IoKind::BitStrobe,
            Self::MulticastPoll { .. } => IoKind::MulticastPoll,
            Self::ChangeOfState { .. } => IoKind::ChangeOfState,
            Self::Cyclic { .. } => IoKind::Cyclic,
        }
    }
    /// Contribution to the allocation choice (Vol. 3 Ed. 1.16 §3-5).
    #[must_use]
    pub fn allocation_bits(self) -> u8 {
        match self {
            Self::Poll => connection::ALLOC_POLL,
            Self::BitStrobe => connection::ALLOC_BIT_STROBE,
            Self::MulticastPoll { .. } => connection::ALLOC_MULTICAST_POLL,
            Self::ChangeOfState { acknowledged, .. } => {
                connection::IO_TRIGGER_COS
                    | if acknowledged {
                        0
                    } else {
                        connection::IO_UNACKNOWLEDGED
                    }
            }
            Self::Cyclic { acknowledged, .. } => {
                connection::IO_TRIGGER_CYCLIC
                    | if acknowledged {
                        0
                    } else {
                        connection::IO_UNACKNOWLEDGED
                    }
            }
        }
    }
    /// Connection instances to configure, including their EPR, before attachment.
    #[must_use]
    pub fn connection_instances(self) -> &'static [u8] {
        match self {
            Self::Poll => &[INSTANCE_POLL_U8],
            Self::BitStrobe => &[INSTANCE_BIT_STROBE_U8],
            Self::MulticastPoll { .. } => &[INSTANCE_MULTICAST_POLL_U8],
            Self::ChangeOfState { produce: true, .. } | Self::Cyclic { produce: true, .. } => {
                // Establish output before enabling unsolicited production from instance 4.
                &[INSTANCE_POLL_U8, INSTANCE_COS_CYCLIC_U8]
            }
            _ => &[INSTANCE_COS_CYCLIC_U8],
        }
    }
    /// Write this CAN identifier to Connection 5 attribute 5 before applying EPR (§3-12.3).
    #[must_use]
    pub fn multicast_consumed_id(self) -> Option<u16> {
        if let Self::MulticastPoll { group } = self {
            Some(group2(group, can_id::GROUP2_MSG_MULTICAST_CMD))
        } else {
            None
        }
    }
    pub(super) fn triggered(self) -> bool {
        matches!(self, Self::ChangeOfState { .. } | Self::Cyclic { .. })
    }
    pub(super) fn produces(self) -> bool {
        !matches!(
            self,
            Self::ChangeOfState { produce: false, .. } | Self::Cyclic { produce: false, .. }
        )
    }
    pub(super) fn acknowledged(self) -> bool {
        matches!(
            self,
            Self::ChangeOfState {
                acknowledged: true,
                ..
            } | Self::Cyclic {
                acknowledged: true,
                ..
            }
        )
    }
    pub(super) fn shared(self) -> bool {
        matches!(self, Self::BitStrobe | Self::MulticastPoll { .. })
    }
}

pub(super) fn group2(mac: MacId, message: u16) -> u16 {
    can_id::GROUP2_BASE | (u16::from(mac.get()) << can_id::MAC_SHIFT) | message
}

/// Timing, size, and mode parameters for one predefined I/O channel.
///
/// Sizes are from the host's perspective. A Bit-Strobe command size is `8` bytes while
/// its per-member API value is one bit. COS/Cyclic channels use zero-length ACKs by
/// default; use an input-only channel alongside Poll on the same device.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct IoChannelConfig {
    /// Target remote peer MAC ID.
    pub remote: MacId,
    /// Predefined I/O mode and transport options.
    pub mode: IoMode,
    /// Input payload size in bytes consumed from the peer.
    pub input_size: u16,
    /// Output payload size in bytes produced to the peer.
    pub output_size: u16,
    /// Scan/heartbeat interval. Zero disables the COS heartbeat.
    pub interval_ms: u32,
    /// Minimum spacing between COS productions.
    pub inhibit_ms: u32,
    /// Response/ACK timeout from actual transmission of the last frame.
    pub reply_timeout_ms: u32,
    /// Supervise unsolicited COS/Cyclic input. Zero disables that watchdog.
    pub input_watchdog_ms: u32,
    /// Additional attempts for acknowledged COS/Cyclic output.
    pub ack_retries: u8,
}

impl IoChannelConfig {
    /// Validate channel sizes, timers, and addressing against capacity `B` and `local` MAC ID.
    #[must_use]
    pub fn valid<const B: usize>(self, local: MacId) -> bool {
        if self.remote == local || usize::from(self.input_size) > B || self.reply_timeout_ms == 0 {
            return false;
        }
        match self.mode {
            IoMode::BitStrobe => {
                usize::from(self.output_size) == can_id::MAX_DLC
                    && usize::from(self.input_size) <= can_id::MAX_DLC
                    && self.interval_ms != 0
            }
            mode => {
                usize::from(self.output_size) <= B
                    && (mode.produces() || self.output_size == 0)
                    && (self.interval_ms != 0
                        || !mode.produces()
                        || matches!(mode, IoMode::ChangeOfState { .. }))
                    && (self.interval_ms == 0 || self.inhibit_ms <= self.interval_ms)
            }
        }
    }
    /// Return `true` if `self` conflicts with `other` on port ownership or shared parameters.
    ///
    /// Checks data-port uniqueness and verifies that members consuming the same Bit-Strobe
    /// or Multicast Poll command agree on `interval_ms` and `output_size`.
    #[must_use]
    pub fn conflicts(self, other: Self) -> bool {
        let same_remote = self.remote == other.remote;
        let port_overlap = self.mode.kind() == other.mode.kind()
            || (self.mode.triggered() && other.mode.triggered())
            || (self.mode == IoMode::Poll && other.mode.triggered() && other.mode.produces())
            || (other.mode == IoMode::Poll && self.mode.triggered() && self.mode.produces());
        (same_remote && port_overlap)
            || (self.mode.shared()
                && self.mode == other.mode
                && (self.interval_ms != other.interval_ms || self.output_size != other.output_size))
    }
    pub(super) fn command_id(self, local: MacId) -> u16 {
        match self.mode {
            IoMode::BitStrobe => group2(local, can_id::GROUP2_MSG_BIT_STROBE_CMD),
            IoMode::MulticastPoll { group } => group2(group, can_id::GROUP2_MSG_MULTICAST_CMD),
            _ => group2(self.remote, can_id::GROUP2_MSG_IO_CMD),
        }
    }
    pub(super) fn input_id(self) -> u16 {
        let base = match self.mode {
            IoMode::Poll => can_id::GROUP1_POLL_BASE,
            IoMode::BitStrobe => can_id::GROUP1_BIT_STROBE_BASE,
            IoMode::MulticastPoll { .. } => can_id::GROUP1_MULTICAST_BASE,
            _ => can_id::GROUP1_COS_CYCLIC_BASE,
        };
        base | u16::from(self.remote.get())
    }
}

/// Cause of an I/O channel timeout fault.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IoFault {
    /// Expected Poll/Strobe/Multicast response or COS/Cyclic ACK did not arrive in time.
    ResponseTimeout,
    /// Expected unsolicited COS/Cyclic input did not arrive within the input watchdog window.
    InputTimeout,
}

/// Lifecycle state of an attached I/O channel.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IoStatus {
    /// Channel is actively scheduled and exchanging I/O frames.
    Active,
    /// Channel was explicitly suspended (for example during peer recovery).
    Suspended,
    /// Channel stopped after a response or input watchdog timeout.
    TimedOut(IoFault),
}

/// Errors returned by [`super::IoScanner`] operations.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IoError {
    /// No free channel slot remains in the scanner table.
    Full,
    /// Channel configuration parameters or mode are invalid.
    InvalidConfig,
    /// Channel conflicts with an existing channel, multicast anchor, or active state.
    Conflict,
    /// Referenced `(remote, kind)` channel is not attached.
    Unknown,
    /// Channel currently has a frame in flight or pending state preventing modification.
    Busy,
    /// Output or ACK payload size does not match the configured channel limits.
    InvalidSize,
}

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Full => f.write_str("I/O channel table full"),
            Self::InvalidConfig => f.write_str("invalid I/O channel configuration"),
            Self::Conflict => f.write_str("conflicting I/O channel configuration"),
            Self::Unknown => f.write_str("unknown I/O channel"),
            Self::Busy => f.write_str("I/O channel busy"),
            Self::InvalidSize => f.write_str("invalid I/O payload size"),
        }
    }
}

impl core::error::Error for IoError {}
