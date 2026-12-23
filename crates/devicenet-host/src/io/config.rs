//! Typed configuration, modes, status, and errors for [`super::IoScanner`].

use crate::u16_to_u8;
use core::fmt;
use devicenet_core::protocol::{
    AllocationChoice,
    can_id::{self, Group2Message},
    connection,
};
use devicenet_core::{CanId, MacId};

const INSTANCE_POLL_U8: u8 = u16_to_u8(connection::INSTANCE_POLL);
const INSTANCE_BIT_STROBE_U8: u8 = u16_to_u8(connection::INSTANCE_BIT_STROBE);
const INSTANCE_COS_CYCLIC_U8: u8 = u16_to_u8(connection::INSTANCE_COS_CYCLIC);
const INSTANCE_MULTICAST_POLL_U8: u8 = u16_to_u8(connection::INSTANCE_MULTICAST_POLL);
const BIT_STROBE_OUTPUT_BYTES: u16 = 8;
const _: () = assert!(
    BIT_STROBE_OUTPUT_BYTES as usize == can_id::MAX_DLC,
    "Bit-Strobe command payload size equals classic CAN MAX_DLC (8 bytes)"
);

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

/// Acknowledgement policy for Change-of-State (COS) and Cyclic I/O channels (Vol. 3 §§3-11, 3-13).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AckPolicy {
    /// Productions expect explicit acknowledgements and retry up to `retries` additional times.
    Acknowledged {
        /// Additional attempts after the initial transmission times out without an ACK.
        retries: u8,
    },
    /// Suppress acknowledgements (`AllocationChoice::ACK_SUPPRESS`).
    Unacknowledged,
}

impl AckPolicy {
    /// Returns `true` when productions require explicit acknowledgements.
    #[must_use]
    pub const fn is_acknowledged(self) -> bool {
        matches!(self, Self::Acknowledged { .. })
    }

    /// Returns the configured retry count (`0` when unacknowledged).
    #[must_use]
    pub const fn retries(self) -> u8 {
        match self {
            Self::Acknowledged { retries } => retries,
            Self::Unacknowledged => 0,
        }
    }
}

/// Directionality of a Change-of-State (COS) or Cyclic I/O channel (Vol. 3 §§3-11, 3-13).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TriggerDirection {
    /// Host consumes peer inputs on Instance 4 without owning Instance 2 outputs
    /// (use for input-only devices or when Poll owns Instance 2).
    InputOnly,
    /// Host both produces Instance 2 outputs and consumes Instance 4 inputs.
    Bidirectional,
}

/// Logical single-bit output state for one Bit-Strobe member (`DeviceNet` Vol. 3 §3-10).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum StrobeOutput {
    /// Member strobe bit cleared (`0`).
    #[default]
    Inactive,
    /// Member strobe bit set (`1`).
    Active,
}

/// Non-default COS/Cyclic ACK payload sizes in bytes (Vol. 3 §3-13.3/.5).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct AckSizes {
    /// Outgoing ACK payload size in bytes produced by the host.
    pub produced: u16,
    /// Incoming ACK payload size in bytes consumed from the peer.
    pub consumed: u16,
}

impl AckSizes {
    /// Zero-length acknowledgements in both directions (the `DeviceNet` default).
    pub const EMPTY: Self = Self {
        produced: 0,
        consumed: 0,
    };

    /// Returns `true` when both produced and consumed ACK sizes are zero.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.produced == 0 && self.consumed == 0
    }
}

/// Configured predefined I/O mode and transport options for one channel.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IoMode {
    /// Polled I/O (Instance 2).
    Poll,
    /// Bit-Strobe I/O (Instance 3).
    BitStrobe,
    /// Multicast Poll I/O consuming the shared command addressed to `group` (Instance 5).
    MulticastPoll {
        /// MAC ID anchoring the shared Multicast Poll command identifier.
        group: MacId,
    },
    /// Change-of-State I/O (Instance 4, optional Instance 2 output).
    ChangeOfState {
        /// Acknowledgement and retry policy for COS traffic.
        ack: AckPolicy,
        /// Whether the host produces Instance 2 outputs or only consumes Instance 4 inputs.
        direction: TriggerDirection,
    },
    /// Cyclic I/O (Instance 4, optional Instance 2 output).
    Cyclic {
        /// Acknowledgement and retry policy for Cyclic traffic.
        ack: AckPolicy,
        /// Whether the host produces Instance 2 outputs or only consumes Instance 4 inputs.
        direction: TriggerDirection,
    },
}

impl IoMode {
    /// Returns the connection kind corresponding to this mode.
    #[must_use]
    pub const fn kind(self) -> IoKind {
        match self {
            Self::Poll => IoKind::Poll,
            Self::BitStrobe => IoKind::BitStrobe,
            Self::MulticastPoll { .. } => IoKind::MulticastPoll,
            Self::ChangeOfState { .. } => IoKind::ChangeOfState,
            Self::Cyclic { .. } => IoKind::Cyclic,
        }
    }

    /// Contribution to the predefined allocation choice bitset (Vol. 3 Ed. 1.16 §3-5).
    #[must_use]
    pub const fn allocation_choice(self) -> AllocationChoice {
        match self {
            Self::Poll => AllocationChoice::POLL,
            Self::BitStrobe => AllocationChoice::BIT_STROBE,
            Self::MulticastPoll { .. } => AllocationChoice::MULTICAST_POLL,
            Self::ChangeOfState { ack, .. } => {
                if ack.is_acknowledged() {
                    AllocationChoice::COS
                } else {
                    AllocationChoice::COS.union(AllocationChoice::ACK_SUPPRESS)
                }
            }
            Self::Cyclic { ack, .. } => {
                if ack.is_acknowledged() {
                    AllocationChoice::CYCLIC
                } else {
                    AllocationChoice::CYCLIC.union(AllocationChoice::ACK_SUPPRESS)
                }
            }
        }
    }

    /// Connection instances to configure, including their EPR, before attachment.
    #[must_use]
    pub const fn connection_instances(self) -> &'static [u8] {
        match self {
            Self::Poll => &[INSTANCE_POLL_U8],
            Self::BitStrobe => &[INSTANCE_BIT_STROBE_U8],
            Self::MulticastPoll { .. } => &[INSTANCE_MULTICAST_POLL_U8],
            Self::ChangeOfState {
                direction: TriggerDirection::Bidirectional,
                ..
            }
            | Self::Cyclic {
                direction: TriggerDirection::Bidirectional,
                ..
            } => {
                // Establish output before enabling unsolicited production from instance 4.
                &[INSTANCE_POLL_U8, INSTANCE_COS_CYCLIC_U8]
            }
            Self::ChangeOfState {
                direction: TriggerDirection::InputOnly,
                ..
            }
            | Self::Cyclic {
                direction: TriggerDirection::InputOnly,
                ..
            } => &[INSTANCE_COS_CYCLIC_U8],
        }
    }

    /// Write this CAN identifier to Connection 5 Attribute 5 before applying EPR (§3-12.3).
    #[must_use]
    pub const fn multicast_consumed_id(self) -> Option<CanId> {
        match self {
            Self::MulticastPoll { group } => {
                Some(Group2Message::MulticastPollCommand.can_id(group))
            }
            _ => None,
        }
    }

    /// Returns `true` for event-triggered COS or Cyclic modes.
    #[must_use]
    pub const fn is_triggered(self) -> bool {
        matches!(self, Self::ChangeOfState { .. } | Self::Cyclic { .. })
    }

    /// Returns `true` if the host produces outgoing commands or outputs on this mode.
    #[must_use]
    pub const fn produces(self) -> bool {
        !matches!(
            self,
            Self::ChangeOfState {
                direction: TriggerDirection::InputOnly,
                ..
            } | Self::Cyclic {
                direction: TriggerDirection::InputOnly,
                ..
            }
        )
    }

    /// Returns `true` if this mode uses explicit COS/Cyclic acknowledgements.
    #[must_use]
    pub const fn is_acknowledged(self) -> bool {
        match self {
            Self::ChangeOfState { ack, .. } | Self::Cyclic { ack, .. } => ack.is_acknowledged(),
            _ => false,
        }
    }

    pub(super) const fn ack_retries(self) -> u8 {
        match self {
            Self::ChangeOfState { ack, .. } | Self::Cyclic { ack, .. } => ack.retries(),
            _ => 0,
        }
    }

    pub(super) const fn is_shared(self) -> bool {
        matches!(self, Self::BitStrobe | Self::MulticastPoll { .. })
    }

    const fn eq_mode(self, other: Self) -> bool {
        match (self, other) {
            (Self::Poll, Self::Poll) | (Self::BitStrobe, Self::BitStrobe) => true,
            (Self::MulticastPoll { group: a }, Self::MulticastPoll { group: b }) => {
                a.get() == b.get()
            }
            (
                Self::ChangeOfState {
                    ack: a1,
                    direction: d1,
                },
                Self::ChangeOfState {
                    ack: a2,
                    direction: d2,
                },
            )
            | (
                Self::Cyclic {
                    ack: a1,
                    direction: d1,
                },
                Self::Cyclic {
                    ack: a2,
                    direction: d2,
                },
            ) => {
                a1.is_acknowledged() == a2.is_acknowledged()
                    && a1.retries() == a2.retries()
                    && matches!(
                        (d1, d2),
                        (TriggerDirection::InputOnly, TriggerDirection::InputOnly)
                            | (
                                TriggerDirection::Bidirectional,
                                TriggerDirection::Bidirectional
                            )
                    )
            }
            _ => false,
        }
    }
}

/// Timing, size, and mode parameters for one predefined I/O channel.
///
/// Sizes are from the host's perspective. A Bit-Strobe command size is always `8` bytes
/// while its per-member API value is staged via [`super::IoScanner::write_bit_strobe`].
/// COS/Cyclic channels use zero-length ACKs by default; use [`TriggerDirection::InputOnly`]
/// alongside Poll on the same device.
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
    /// Scan/heartbeat interval in milliseconds. Zero disables the COS heartbeat.
    pub interval_ms: u32,
    /// Minimum spacing between COS productions in milliseconds.
    pub inhibit_ms: u32,
    /// Response/ACK timeout in milliseconds from actual transmission of the last frame.
    pub reply_timeout_ms: u32,
    /// Unsolicited COS/Cyclic input watchdog in milliseconds. Zero disables the watchdog.
    pub input_watchdog_ms: u32,
}

impl IoChannelConfig {
    /// Construct a Polled I/O channel configuration.
    #[must_use]
    pub const fn poll(
        remote: MacId,
        input_size: u16,
        output_size: u16,
        interval_ms: u32,
        reply_timeout_ms: u32,
    ) -> Self {
        Self {
            remote,
            mode: IoMode::Poll,
            input_size,
            output_size,
            interval_ms,
            inhibit_ms: 0,
            reply_timeout_ms,
            input_watchdog_ms: 0,
        }
    }

    /// Construct a Bit-Strobe I/O channel configuration (command output size is fixed at 8 bytes).
    #[must_use]
    pub const fn bit_strobe(
        remote: MacId,
        input_size: u16,
        interval_ms: u32,
        reply_timeout_ms: u32,
    ) -> Self {
        Self {
            remote,
            mode: IoMode::BitStrobe,
            input_size,
            output_size: BIT_STROBE_OUTPUT_BYTES,
            interval_ms,
            inhibit_ms: 0,
            reply_timeout_ms,
            input_watchdog_ms: 0,
        }
    }

    /// Construct a Multicast Poll I/O channel configuration consuming `group`'s shared command.
    #[must_use]
    pub const fn multicast_poll(
        remote: MacId,
        group: MacId,
        input_size: u16,
        output_size: u16,
        interval_ms: u32,
        reply_timeout_ms: u32,
    ) -> Self {
        Self {
            remote,
            mode: IoMode::MulticastPoll { group },
            input_size,
            output_size,
            interval_ms,
            inhibit_ms: 0,
            reply_timeout_ms,
            input_watchdog_ms: 0,
        }
    }

    /// Construct a Change-of-State (COS) I/O channel configuration.
    #[must_use]
    pub const fn change_of_state(
        remote: MacId,
        ack: AckPolicy,
        direction: TriggerDirection,
        input_size: u16,
        output_size: u16,
        interval_ms: u32,
    ) -> Self {
        Self {
            remote,
            mode: IoMode::ChangeOfState { ack, direction },
            input_size,
            output_size,
            interval_ms,
            inhibit_ms: 0,
            reply_timeout_ms: 0,
            input_watchdog_ms: 0,
        }
    }

    /// Construct a Cyclic I/O channel configuration.
    #[must_use]
    pub const fn cyclic(
        remote: MacId,
        ack: AckPolicy,
        direction: TriggerDirection,
        input_size: u16,
        output_size: u16,
        interval_ms: u32,
    ) -> Self {
        Self {
            remote,
            mode: IoMode::Cyclic { ack, direction },
            input_size,
            output_size,
            interval_ms,
            inhibit_ms: 0,
            reply_timeout_ms: 0,
            input_watchdog_ms: 0,
        }
    }

    /// Sets the COS production inhibit time in milliseconds.
    #[must_use]
    pub const fn with_inhibit_ms(mut self, inhibit_ms: u32) -> Self {
        self.inhibit_ms = inhibit_ms;
        self
    }

    /// Sets the response/ACK timeout in milliseconds.
    #[must_use]
    pub const fn with_reply_timeout_ms(mut self, reply_timeout_ms: u32) -> Self {
        self.reply_timeout_ms = reply_timeout_ms;
        self
    }

    /// Sets the unsolicited COS/Cyclic input watchdog in milliseconds.
    #[must_use]
    pub const fn with_input_watchdog_ms(mut self, input_watchdog_ms: u32) -> Self {
        self.input_watchdog_ms = input_watchdog_ms;
        self
    }

    /// Validate channel sizes, timers, and addressing against capacity `B` and `local` MAC ID.
    #[must_use]
    pub const fn is_valid<const B: usize>(self, local: MacId) -> bool {
        self.is_valid_for_capacity(local, B)
    }

    pub(crate) const fn is_valid_for_capacity(self, local: MacId, capacity: usize) -> bool {
        let needs_reply_timeout =
            !self.mode.is_triggered() || (self.mode.produces() && self.mode.is_acknowledged());
        if self.remote.get() == local.get()
            || (self.input_size as usize) > capacity
            || (needs_reply_timeout && self.reply_timeout_ms == 0)
            || (!matches!(self.mode, IoMode::ChangeOfState { .. }) && self.inhibit_ms != 0)
        {
            return false;
        }
        match self.mode {
            IoMode::BitStrobe => {
                (self.output_size as usize) == can_id::MAX_DLC
                    && (self.input_size as usize) <= can_id::MAX_DLC
                    && self.interval_ms != 0
            }
            mode => {
                (self.output_size as usize) <= capacity
                    && (mode.produces() || self.output_size == 0)
                    && (self.interval_ms != 0 || matches!(mode, IoMode::ChangeOfState { .. }))
                    && (self.interval_ms == 0 || self.inhibit_ms <= self.interval_ms)
            }
        }
    }

    /// Returns `true` if `self` conflicts with `other` on port ownership or shared parameters.
    ///
    /// Checks data-port uniqueness and verifies that members consuming the same Bit-Strobe
    /// or Multicast Poll command agree on `interval_ms` and `output_size`.
    #[must_use]
    pub const fn conflicts(self, other: Self) -> bool {
        // A device whose address anchors a multicast group must itself
        // consume that group's command, never a different group's ID.
        if let (IoMode::MulticastPoll { group: a }, IoMode::MulticastPoll { group: b }) =
            (self.mode, other.mode)
            && a.get() != b.get()
            && (a.get() == other.remote.get() || b.get() == self.remote.get())
        {
            return true;
        }
        let same_remote = self.remote.get() == other.remote.get();
        let port_overlap = matches!(
            (self.mode.kind(), other.mode.kind()),
            (IoKind::Poll, IoKind::Poll)
                | (IoKind::BitStrobe, IoKind::BitStrobe)
                | (IoKind::MulticastPoll, IoKind::MulticastPoll)
                | (
                    IoKind::ChangeOfState | IoKind::Cyclic,
                    IoKind::ChangeOfState | IoKind::Cyclic
                )
        ) || (matches!(self.mode, IoMode::Poll)
            && other.mode.is_triggered()
            && other.mode.produces())
            || (matches!(other.mode, IoMode::Poll)
                && self.mode.is_triggered()
                && self.mode.produces());
        (same_remote && port_overlap)
            || (self.mode.is_shared()
                && self.mode.eq_mode(other.mode)
                && (self.interval_ms != other.interval_ms || self.output_size != other.output_size))
    }

    pub(super) const fn command_id(self, local: MacId) -> CanId {
        match self.mode {
            IoMode::BitStrobe => Group2Message::BitStrobeCommand.can_id(local),
            IoMode::MulticastPoll { group } => Group2Message::MulticastPollCommand.can_id(group),
            _ => Group2Message::IoCommand.can_id(self.remote),
        }
    }
}

/// Cause of an I/O channel timeout fault.
#[must_use]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IoFault {
    /// Expected Poll/Strobe/Multicast response or COS/Cyclic ACK did not arrive in time.
    ResponseTimeout,
    /// Expected unsolicited COS/Cyclic input did not arrive within the input watchdog window.
    InputTimeout,
}

/// Lifecycle state of an attached I/O channel.
#[must_use]
#[non_exhaustive]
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
