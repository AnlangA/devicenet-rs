//! Predefined connection endpoint state, Instance 2 slot ownership, and active I/O bindings.

use core::num::NonZeroU64;
use devicenet_core::protocol::{ConnectionState, WatchdogTimeoutAction, connection};
use devicenet_core::{CanId, IoAssemblyPair, ObjectDictionary, PredefinedConnection as Kind};

// DeviceNet Vol. 3 tables 3-8.4 through 3-8.6 and 3-8.10.
#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum ServerClass {
    ConsumeOnly = 0x80,
    Immediate = 0x82,
    Application = 0x83,
}

impl ServerClass {
    pub(super) const fn from_trigger(trigger: u8) -> Option<Self> {
        // Vol. 1 §3-4.5.3.10 Table 3-4.16: for Direction = Server (bit 7 = 1),
        // bits 6..4 (Production Trigger) are IGNORED.
        match trigger & 0x8F {
            0x80 => Some(Self::ConsumeOnly),
            0x82 => Some(Self::Immediate),
            0x83 => Some(Self::Application),
            _ => None,
        }
    }
}

pub(super) const DEFAULT_EPR_MS: u16 = connection::DEFAULT_EPR_MS;
const PRE_CONSUMPTION_MS: u64 = connection::PRE_CONSUMPTION_MS;
const WATCHDOG_MULTIPLIER: u64 = connection::WATCHDOG_MULTIPLIER;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WatchdogArm {
    Initial,
    Refresh,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AckSuppression {
    Acknowledged,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    Suppressed,
}

impl AckSuppression {
    pub(super) const fn is_suppressed(self) -> bool {
        match self {
            Self::Acknowledged => false,
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            Self::Suppressed => true,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Endpoint {
    pub(super) state: ConnectionState,
    pub(super) rate: u16,
    pub(super) action: WatchdogTimeoutAction,
    pub(super) deadline: Option<NonZeroU64>,
}

impl Endpoint {
    pub(super) const fn new(rate: u16, action: WatchdogTimeoutAction) -> Self {
        Self {
            state: ConnectionState::NonExistent,
            rate,
            action,
            deadline: None,
        }
    }

    pub(super) fn arm(&mut self, now: u64, mode: WatchdogArm) {
        self.deadline = if self.state == ConnectionState::Established && self.rate != 0 {
            let interval = u64::from(self.rate) * WATCHDOG_MULTIPLIER;
            let span = match mode {
                WatchdogArm::Initial => interval.max(PRE_CONSUMPTION_MS),
                WatchdogArm::Refresh => interval,
            };
            // A future deadline beyond the clock domain cannot be reached.
            // Saturation would retrigger AutoReset at every tick at u64::MAX.
            now.checked_add(span).and_then(NonZeroU64::new)
        } else {
            None
        };
    }

    pub(super) fn next_deadline(&self) -> Option<u64> {
        self.deadline.map(NonZeroU64::get)
    }

    fn expire_io(&mut self, now: u64, instance: u16, dict: &mut impl ObjectDictionary) {
        if self.next_deadline().is_none_or(|deadline| now < deadline) {
            return;
        }
        // Vol. 1 §3-4.6.2: indicate the timeout before applying the action,
        // including AutoReset, which never closes the I/O binding.
        dict.connection_timed_out(instance, self.action);
        match self.action {
            WatchdogTimeoutAction::AutoDelete => {
                *self = Self::new(0, WatchdogTimeoutAction::TimedOut);
            }
            WatchdogTimeoutAction::AutoReset => self.arm(now, WatchdogArm::Refresh),
            WatchdogTimeoutAction::TimedOut | WatchdogTimeoutAction::DeferredDelete => {
                self.state = ConnectionState::TimedOut;
                self.deadline = None;
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct IoEndpoint {
    pub(super) connection: Endpoint,
    pub(super) trigger: u8,
    pub(super) pit: u16,
    pub(super) consumed_id: Option<CanId>,
}

impl IoEndpoint {
    pub(super) const fn new() -> Self {
        Self {
            connection: Endpoint::new(0, WatchdogTimeoutAction::TimedOut),
            trigger: 0,
            pit: 0,
            consumed_id: None,
        }
    }

    pub(super) fn allocate(&mut self, trigger: u8) {
        *self = Self::new();
        self.trigger = trigger;
        self.connection.state = ConnectionState::Configuring;
    }

    pub(super) fn expire(&mut self, now: u64, instance: u16, dict: &mut impl ObjectDictionary) {
        self.connection.expire_io(now, instance, dict);
        if !self.is_present() {
            *self = Self::new();
        }
    }

    pub(super) const fn is_present(&self) -> bool {
        !matches!(self.connection.state, ConnectionState::NonExistent)
    }

    pub(super) const fn is_allocated(&self) -> bool {
        matches!(
            self.connection.state,
            ConnectionState::Configuring | ConnectionState::Established
        )
    }

    pub(super) const fn is_established(&self) -> bool {
        matches!(self.connection.state, ConnectionState::Established)
    }

    pub(super) const fn is_timed_out(&self) -> bool {
        matches!(self.connection.state, ConnectionState::TimedOut)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Instance2Owner {
    Poll,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    EventCompanion {
        ack: AckSuppression,
    },
}

/// Single source of truth for Connection Instance 2 (Poll or COS/Cyclic companion consumer).
pub(super) struct IoSlot<const IO_CAP: usize> {
    pub(super) endpoint: IoEndpoint,
    pub(super) owner: Option<Instance2Owner>,
    #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
    pub(super) io: crate::poll::PollIo<IO_CAP>,
}

impl<const IO_CAP: usize> IoSlot<IO_CAP> {
    pub(super) const fn new() -> Self {
        const {
            crate::assert_io_cap::<IO_CAP>();
        }
        Self {
            endpoint: IoEndpoint::new(),
            owner: None,
            #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
            io: crate::poll::PollIo::new(),
        }
    }

    pub(super) fn reset(&mut self) {
        self.endpoint = IoEndpoint::new();
        self.owner = None;
        #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
        self.io.reset();
    }

    pub(super) fn allocate(&mut self, owner: Instance2Owner, trigger: u8) {
        self.endpoint.allocate(trigger);
        self.owner = Some(owner);
        #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
        self.io.reset();
    }

    pub(super) fn expire(&mut self, now: u64, dict: &mut impl ObjectDictionary) {
        self.endpoint.expire(now, connection::INSTANCE_POLL, dict);
        if !self.endpoint.is_present() {
            self.owner = None;
        }
        #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
        if !self.endpoint.is_established() {
            self.io.reset();
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Bindings {
    pub(crate) poll: Option<IoAssemblyPair>,
    pub(crate) bit_strobe: Option<IoAssemblyPair>,
    pub(crate) cos: Option<IoAssemblyPair>,
    pub(crate) cyclic: Option<IoAssemblyPair>,
    pub(crate) multicast: Option<IoAssemblyPair>,
}

impl Bindings {
    pub(crate) const fn entries(self) -> [(Kind, Option<IoAssemblyPair>); 5] {
        [
            (Kind::Poll, self.poll),
            (Kind::BitStrobe, self.bit_strobe),
            (Kind::ChangeOfState, self.cos),
            (Kind::Cyclic, self.cyclic),
            (Kind::MulticastPoll, self.multicast),
        ]
    }

    pub(crate) fn has_active_output(self, instance: u16) -> bool {
        self.entries()
            .into_iter()
            .filter_map(|(_, pair)| pair)
            .any(|pair| pair.consumed == Some(instance))
    }
}
