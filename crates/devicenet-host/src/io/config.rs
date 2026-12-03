use devicenet_core::{
    MacId,
    protocol::{can_id, connection},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IoKind {
    Poll,
    BitStrobe,
    MulticastPoll,
    ChangeOfState,
    Cyclic,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IoMode {
    Poll,
    BitStrobe,
    MulticastPoll {
        group: MacId,
    },
    /// Set produce=false for an input-only device or when Poll owns instance 2.
    ChangeOfState {
        acknowledged: bool,
        produce: bool,
    },
    Cyclic {
        acknowledged: bool,
        produce: bool,
    },
}

impl IoMode {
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
    pub fn connection_instances(self) -> &'static [u8] {
        match self {
            Self::Poll => &[connection::INSTANCE_POLL as u8],
            Self::BitStrobe => &[connection::INSTANCE_BIT_STROBE as u8],
            Self::MulticastPoll { .. } => &[connection::INSTANCE_MULTICAST_POLL as u8],
            Self::ChangeOfState { produce: true, .. } | Self::Cyclic { produce: true, .. } => {
                // Establish output before enabling unsolicited production from instance 4.
                &[
                    connection::INSTANCE_POLL as u8,
                    connection::INSTANCE_COS_CYCLIC as u8,
                ]
            }
            _ => &[connection::INSTANCE_COS_CYCLIC as u8],
        }
    }
    /// Write this CAN identifier to Connection 5 attribute 5 before applying EPR (§3-12.3).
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

/// Sizes are from the host's perspective. A strobe's command size is 8 and
/// its per-member API value is one bit. COS/Cyclic use zero-length ACKs by
/// default. Use an input-only channel alongside Poll on the same device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IoChannelConfig {
    pub remote: MacId,
    pub mode: IoMode,
    pub input_size: u16,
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
    /// Checks data-port uniqueness and the common production parameters of
    /// members consuming the same strobe or multicast command.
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IoFault {
    ResponseTimeout,
    InputTimeout,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IoStatus {
    Active,
    Suspended,
    TimedOut(IoFault),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IoError {
    Full,
    InvalidConfig,
    Conflict,
    Unknown,
    Busy,
    InvalidSize,
}
