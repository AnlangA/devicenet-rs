//! Unified predefined Master/Slave connection set (`DeviceNet` Vol. 3 Ed. 1.16 §§3-5, 3-8..=3-13).

mod allocation;
mod connection_obj;
mod endpoint;
#[cfg(test)]
mod tests;

pub(crate) use allocation::AllocationParent;
pub(crate) use endpoint::Bindings;
#[cfg(any(
    feature = "poll",
    feature = "multicast-poll",
    feature = "bit-strobe",
    feature = "cos",
    feature = "cyclic"
))]
pub(crate) use endpoint::ServerClass;

#[cfg(any(feature = "cos", feature = "cyclic"))]
use crate::cos_cyclic::AckConsumeOutcome;
#[cfg(feature = "diagnostics")]
use crate::diagnostics::DeviceDiagnostics;
#[cfg(any(
    feature = "poll",
    feature = "multicast-poll",
    feature = "cos",
    feature = "cyclic"
))]
use crate::poll::{IoRunState, PollRxOutcome};
#[cfg(any(
    feature = "poll",
    feature = "multicast-poll",
    feature = "cos",
    feature = "cyclic"
))]
use devicenet_core::CanId;
#[cfg(any(feature = "cos", feature = "cyclic"))]
use devicenet_core::TxOutcome;
#[cfg(any(
    feature = "poll",
    feature = "bit-strobe",
    feature = "multicast-poll",
    feature = "cos",
    feature = "cyclic"
))]
use devicenet_core::protocol::can_id;
use devicenet_core::protocol::{
    AllocationChoice, ConnectionState, IdentityExtStatus, WatchdogTimeoutAction, additional_status,
    connection,
};
use devicenet_core::{
    AssemblyEndpoint, CanFrame, CipError, IoDirection, IoMapping, MacId, ObjectDictionary,
    PredefinedConnection as Kind, ReceiveBusy,
};
#[cfg(any(feature = "cos", feature = "cyclic"))]
use endpoint::AckSuppression;
use endpoint::{DEFAULT_EPR_MS, Endpoint, Instance2Owner, IoEndpoint, IoSlot, WatchdogArm};

const MAX_BIT_STROBE_INPUT_BYTES: u16 = 8;

/// Check the exact CIP service data width before changing connection state.
pub(crate) fn read_fixed<const N: usize>(data: &[u8]) -> Result<[u8; N], CipError> {
    data.try_into().map_err(|_width| {
        if data.len() < N {
            CipError::NotEnoughData
        } else {
            CipError::TooMuchData
        }
    })
}

/// Whether the device's single TX slot can currently accept a synchronous I/O reply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TxAvailability {
    Ready,
    Busy,
}

pub(crate) struct PredefinedSet<const IO_CAP: usize> {
    owner: Option<MacId>,
    dynamic_parent: bool,
    explicit: Endpoint,
    #[cfg(feature = "poll")]
    poll_config: Option<IoMapping>,
    #[cfg(feature = "poll")]
    default_poll_config: Option<IoMapping>,
    instance2: IoSlot<IO_CAP>,
    #[cfg(feature = "bit-strobe")]
    strobe_config: Option<IoMapping>,
    #[cfg(feature = "bit-strobe")]
    strobe: IoEndpoint,
    #[cfg(feature = "multicast-poll")]
    multicast_config: Option<IoMapping>,
    #[cfg(feature = "multicast-poll")]
    multicast: IoEndpoint,
    #[cfg(feature = "multicast-poll")]
    multicast_io: crate::poll::PollIo<IO_CAP>,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    cos_config: Option<IoMapping>,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    cyclic_config: Option<IoMapping>,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    ack_config: Option<IoMapping>,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    producer_kind: Option<Kind>,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    producer_ack: AckSuppression,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    producer_ep: IoEndpoint,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    producer: crate::cos_cyclic::CosCyclic<IO_CAP>,
    run_bits: u8,
}

impl<const IO_CAP: usize> PredefinedSet<IO_CAP> {
    pub(crate) const fn new() -> Self {
        const {
            crate::assert_io_cap::<IO_CAP>();
        }
        Self {
            owner: None,
            dynamic_parent: false,
            explicit: Endpoint::new(DEFAULT_EPR_MS, WatchdogTimeoutAction::AutoDelete),
            #[cfg(feature = "poll")]
            poll_config: None,
            #[cfg(feature = "poll")]
            default_poll_config: None,
            instance2: IoSlot::new(),
            #[cfg(feature = "bit-strobe")]
            strobe_config: None,
            #[cfg(feature = "bit-strobe")]
            strobe: IoEndpoint::new(),
            #[cfg(feature = "multicast-poll")]
            multicast_config: None,
            #[cfg(feature = "multicast-poll")]
            multicast: IoEndpoint::new(),
            #[cfg(feature = "multicast-poll")]
            multicast_io: crate::poll::PollIo::new(),
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            cos_config: None,
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            cyclic_config: None,
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            ack_config: None,
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            producer_kind: None,
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            producer_ack: AckSuppression::Acknowledged,
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            producer_ep: IoEndpoint::new(),
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            producer: crate::cos_cyclic::CosCyclic::new(),
            run_bits: 0,
        }
    }

    /// Release all connections. The preinstantiated ACK Handler has its own
    /// lifetime (Vol. 3 §3-13 and Vol. 1 Table 5A-31.7).
    pub(crate) fn reset(&mut self) {
        self.owner = None;
        self.dynamic_parent = false;
        self.explicit = Endpoint::new(DEFAULT_EPR_MS, WatchdogTimeoutAction::AutoDelete);
        self.instance2.reset();
        #[cfg(feature = "bit-strobe")]
        {
            self.strobe = IoEndpoint::new();
        }
        #[cfg(feature = "multicast-poll")]
        {
            self.multicast = IoEndpoint::new();
            self.multicast_io.reset();
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        {
            self.producer_kind = None;
            self.producer_ack = AckSuppression::Acknowledged;
            self.producer_ep = IoEndpoint::new();
            self.producer.stop();
        }
        self.run_bits = 0;
    }

    /// Restores the initial factory-default Poll [`IoMapping`] on Identity Reset Type 1
    /// (`ResetKind::RestoreDefaults`, CIP Vol. 1 Ed. 3.37 §5A-2.4.1).
    #[cfg_attr(
        not(feature = "poll"),
        expect(
            clippy::unused_self,
            reason = "restores default_poll_config when poll feature is enabled"
        )
    )]
    pub(crate) fn restore_defaults(&mut self) {
        #[cfg(feature = "poll")]
        if let Some(default_poll) = self.default_poll_config {
            self.poll_config = Some(default_poll);
        }
    }

    pub(crate) const fn owner(&self) -> Option<MacId> {
        self.owner
    }

    #[cfg(feature = "poll")]
    pub(crate) const fn poll_mapping(&self) -> Option<IoMapping> {
        self.poll_config
    }

    #[cfg(feature = "ucmm")]
    pub(crate) fn dynamic_parent_closed(&mut self) {
        self.dynamic_parent = false;
        self.reap();
    }

    pub(crate) const fn explicit_available(&self) -> bool {
        !matches!(self.explicit.state, ConnectionState::NonExistent)
    }

    pub(crate) const fn instance_present(&self, instance: u16) -> bool {
        match instance {
            connection::INSTANCE_EXPLICIT => self.explicit_available(),
            connection::INSTANCE_POLL => self.instance2.endpoint.is_present(),
            #[cfg(feature = "bit-strobe")]
            connection::INSTANCE_BIT_STROBE => self.strobe.is_present(),
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            connection::INSTANCE_COS_CYCLIC => self.producer_ep.is_present(),
            #[cfg(feature = "multicast-poll")]
            connection::INSTANCE_MULTICAST_POLL => self.multicast.is_present(),
            _ => false,
        }
    }

    pub(crate) fn allocation(&self) -> AllocationChoice {
        let mut choice = AllocationChoice::EMPTY;
        if self.explicit.state == ConnectionState::Established {
            choice |= AllocationChoice::EXPLICIT;
        }
        if self.instance2.owner == Some(Instance2Owner::Poll)
            && self.instance2.endpoint.is_allocated()
        {
            choice |= AllocationChoice::POLL;
        }
        #[cfg(feature = "bit-strobe")]
        if self.strobe.is_allocated() {
            choice |= AllocationChoice::BIT_STROBE;
        }
        #[cfg(feature = "multicast-poll")]
        if self.multicast.is_allocated() {
            choice |= AllocationChoice::MULTICAST_POLL;
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if let Some(kind) = self.producer_kind
            // §§3-13 and 5-4.2.5.1: one event choice controls both halves.
            // Instance 2 may still consume after instance 4 times out or is
            // deleted. A normal Poll, by contrast, has its own choice bit.
            && (self.producer_ep.is_allocated()
                || (self.has_event_companion() && self.instance2.endpoint.is_allocated()))
        {
            choice |= kind.allocation_choice();
            if self.producer_ack.is_suppressed() {
                choice |= AllocationChoice::ACK_SUPPRESS;
            }
        }
        choice
    }

    fn present(&self) -> AllocationChoice {
        let mut choice = AllocationChoice::EMPTY;
        if self.explicit_available() {
            choice |= AllocationChoice::EXPLICIT;
        }
        if self.instance2.owner == Some(Instance2Owner::Poll)
            && self.instance2.endpoint.is_present()
        {
            choice |= AllocationChoice::POLL;
        }
        #[cfg(feature = "bit-strobe")]
        if self.strobe.is_present() {
            choice |= AllocationChoice::BIT_STROBE;
        }
        #[cfg(feature = "multicast-poll")]
        if self.multicast.is_present() {
            choice |= AllocationChoice::MULTICAST_POLL;
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if let Some(kind) = self.producer_kind
            && (self.producer_ep.is_present() || self.has_event_companion())
        {
            choice |= kind.allocation_choice();
        }
        choice
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    fn has_event_companion(&self) -> bool {
        matches!(
            self.instance2.owner,
            Some(Instance2Owner::EventCompanion { .. })
        ) && self.instance2.endpoint.is_present()
    }

    #[cfg_attr(
        not(any(
            feature = "poll",
            feature = "bit-strobe",
            feature = "multicast-poll",
            feature = "cos",
            feature = "cyclic"
        )),
        expect(
            clippy::unused_self,
            reason = "reads feature-gated I/O mapping slots when any predefined I/O feature is enabled"
        )
    )]
    pub(crate) fn supported_choices(&self) -> AllocationChoice {
        let mut choice = AllocationChoice::EXPLICIT;
        #[cfg(feature = "poll")]
        if self.poll_config.is_some() {
            choice |= AllocationChoice::POLL;
        }
        #[cfg(feature = "bit-strobe")]
        if self.strobe_config.is_some() {
            choice |= AllocationChoice::BIT_STROBE;
        }
        #[cfg(feature = "multicast-poll")]
        if self.multicast_config.is_some() {
            choice |= AllocationChoice::MULTICAST_POLL;
        }
        #[cfg(feature = "cos")]
        if self.cos_config.is_some() {
            choice |= AllocationChoice::COS;
        }
        #[cfg(feature = "cyclic")]
        if self.cyclic_config.is_some() {
            choice |= AllocationChoice::CYCLIC;
        }
        if choice.intersects(AllocationChoice::EVENT_MASK) {
            choice |= AllocationChoice::ACK_SUPPRESS;
        }
        choice
    }

    pub(crate) fn capacity_slots(&self) -> u16 {
        let choices = self.supported_choices();
        let slots = choices
            .intersection(AllocationChoice::BASIC_MASK)
            .bits()
            .count_ones()
            + u32::from(choices.intersects(AllocationChoice::EVENT_MASK));
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let slots = slots
            + u32::from(
                !choices.contains(AllocationChoice::POLL)
                    && choices.intersects(AllocationChoice::EVENT_MASK)
                    && (self.ack_config.is_some_and(|ack| ack.produced.is_some())
                        || [self.cos_config, self.cyclic_config]
                            .into_iter()
                            .flatten()
                            .any(|map| map.consumed.is_some())),
            );
        #[expect(
            clippy::cast_possible_truncation,
            reason = "predefined connection count is at most 6, which always fits in u16"
        )]
        {
            slots as u16
        }
    }

    pub(crate) fn allocation_information(&self) -> [u8; 2] {
        [
            self.allocation().bits(),
            self.owner.map_or(additional_status::NONE, MacId::get),
        ]
    }

    pub(crate) fn configure(&mut self, kind: Kind, mapping: IoMapping) -> Result<(), CipError> {
        if self.owner.is_some() {
            return Err(CipError::ObjectStateConflict);
        }
        if mapping
            .produced
            .is_some_and(|ep| usize::from(ep.size()) > IO_CAP)
            || mapping
                .consumed
                .is_some_and(|ep| usize::from(ep.size()) > IO_CAP)
            || (kind == Kind::BitStrobe
                && (mapping
                    .produced
                    .is_some_and(|ep| ep.size() > MAX_BIT_STROBE_INPUT_BYTES)
                    || mapping.consumed.is_some_and(|ep| ep.size() > 1)))
        {
            return Err(CipError::InvalidParameter);
        }
        match kind {
            #[cfg(feature = "poll")]
            Kind::Poll => {
                if self.default_poll_config.is_none() {
                    self.default_poll_config = Some(mapping);
                }
                self.poll_config = Some(mapping);
                Ok(())
            }
            #[cfg(feature = "bit-strobe")]
            Kind::BitStrobe => {
                self.strobe_config = Some(mapping);
                Ok(())
            }
            #[cfg(feature = "multicast-poll")]
            Kind::MulticastPoll => {
                self.multicast_config = Some(mapping);
                Ok(())
            }
            #[cfg(feature = "cos")]
            Kind::ChangeOfState => {
                self.cos_config = Some(mapping);
                Ok(())
            }
            #[cfg(feature = "cyclic")]
            Kind::Cyclic => {
                self.cyclic_config = Some(mapping);
                Ok(())
            }
            _ => Err(CipError::ServiceNotSupported),
        }
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    pub(crate) fn configure_ack(&mut self, mapping: IoMapping) -> Result<(), CipError> {
        if self.owner.is_some() {
            return Err(CipError::ObjectStateConflict);
        }
        if mapping
            .produced
            .is_some_and(|ep| usize::from(ep.size()) > IO_CAP)
            || mapping
                .consumed
                .is_some_and(|ep| usize::from(ep.size()) > IO_CAP)
        {
            return Err(CipError::InvalidParameter);
        }
        self.ack_config = (!mapping.is_empty()).then_some(mapping);
        self.producer.configure_ack(self.ack_config);
        Ok(())
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    pub(crate) fn set_cos_sample_period_ms(&mut self, period_ms: u64, now: u64) {
        self.producer.set_sample_period_ms(period_ms, now);
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    pub(crate) fn mark_cos_dirty(&mut self) {
        self.producer.mark_dirty();
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    pub(crate) fn take_retry_limit_reached(&mut self) -> bool {
        self.producer.take_retry_limit_reached()
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    pub(crate) fn ack_handler(&mut self) -> &mut crate::cos_cyclic::CosCyclic<IO_CAP> {
        &mut self.producer
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    pub(crate) fn reset_ack_handler(&mut self) {
        self.producer.reset_ack_handler();
    }

    /// Resolve the ACK path using the configured event mode. Before either
    /// event is bound, try each compiled option, retaining the first error.
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    pub(crate) fn ack_mapping(
        &self,
        dictionary: &impl devicenet_core::IoAssemblyMap,
        pair: devicenet_core::IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        let resolve = |kind| dictionary.predefined_mapping(kind, pair);
        if cfg!(not(feature = "cyclic")) || self.event_config(Kind::ChangeOfState).is_some() {
            return resolve(Kind::ChangeOfState);
        }
        if cfg!(not(feature = "cos")) || self.event_config(Kind::Cyclic).is_some() {
            return resolve(Kind::Cyclic);
        }
        resolve(Kind::ChangeOfState)
            .or_else(|cos_error| resolve(Kind::Cyclic).map_err(|_cyclic_error| cos_error))
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    fn event_config(&self, kind: Kind) -> Option<IoMapping> {
        match kind {
            #[cfg(feature = "cos")]
            Kind::ChangeOfState => self.cos_config,
            #[cfg(feature = "cyclic")]
            Kind::Cyclic => self.cyclic_config,
            _ => None,
        }
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    fn event_needs_companion(&self, kind: Kind, ack: AckSuppression) -> bool {
        // Vol. 3 §3-13: only devices without Poll and without output data
        // may omit instance 2, even when the event itself is input-only.
        #[cfg(feature = "poll")]
        if self.poll_config.is_some() {
            return true;
        }
        self.event_config(kind)
            .is_some_and(|cfg| cfg.consumed.is_some())
            || (!ack.is_suppressed()
                && self
                    .ack_config
                    .is_some_and(|ack_cfg| ack_cfg.produced.is_some()))
    }

    fn effective_mapping(&self, instance: u16) -> Option<IoMapping> {
        match instance {
            connection::INSTANCE_POLL => match self.instance2.owner? {
                #[cfg(feature = "poll")]
                Instance2Owner::Poll => self.poll_config,
                #[cfg(not(feature = "poll"))]
                Instance2Owner::Poll => None,
                #[cfg(any(feature = "cos", feature = "cyclic"))]
                Instance2Owner::EventCompanion { ack } => {
                    let mut map = self.event_config(self.producer_kind?)?;
                    let ack_cfg = if ack.is_suppressed() {
                        None
                    } else {
                        self.ack_config
                    };
                    map.produced = ack_cfg.and_then(|a| a.produced);
                    Some(map)
                }
            },
            #[cfg(feature = "bit-strobe")]
            connection::INSTANCE_BIT_STROBE => self.strobe_config,
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            connection::INSTANCE_COS_CYCLIC => {
                let mut map = self.event_config(self.producer_kind?)?;
                let ack_cfg = if self.producer_ack.is_suppressed() {
                    None
                } else {
                    self.ack_config
                };
                map.consumed = ack_cfg.and_then(|a| a.consumed);
                Some(map)
            }
            #[cfg(feature = "multicast-poll")]
            connection::INSTANCE_MULTICAST_POLL => self.multicast_config,
            _ => None,
        }
    }

    #[cfg(all(
        test,
        feature = "poll",
        feature = "bit-strobe",
        feature = "multicast-poll",
        feature = "cos",
        feature = "cyclic"
    ))]
    pub(crate) fn mapping_for_instance(&self, instance: u16) -> Option<IoMapping> {
        if !self.instance_present(instance) {
            return None;
        }
        self.effective_mapping(instance)
    }

    pub(crate) fn is_poll_owner(&self) -> bool {
        self.instance2.owner == Some(Instance2Owner::Poll)
    }

    pub(crate) fn poll_is_configuring(&self) -> bool {
        self.instance_present(connection::INSTANCE_POLL)
            && self.is_poll_owner()
            && self.instance2.endpoint.connection.state == ConnectionState::Configuring
    }

    pub(crate) fn update_poll_endpoint(
        &mut self,
        direction: IoDirection,
        endpoint: AssemblyEndpoint,
    ) -> Result<(), CipError> {
        if !self.instance_present(connection::INSTANCE_POLL) {
            return Err(CipError::ObjectDoesNotExist);
        }
        if !self.is_poll_owner() {
            return Err(CipError::AttributeNotSettable);
        }
        if self.instance2.endpoint.connection.state != ConnectionState::Configuring {
            return Err(CipError::ObjectStateConflict);
        }
        if usize::from(endpoint.size()) > IO_CAP {
            return Err(CipError::InvalidAttributeValue);
        }
        #[cfg(feature = "poll")]
        {
            let Some(cfg) = self.poll_config.as_mut() else {
                return Err(CipError::ObjectDoesNotExist);
            };
            match direction {
                IoDirection::Produced => cfg.produced = Some(endpoint),
                IoDirection::Consumed => cfg.consumed = Some(endpoint),
            }
            Ok(())
        }
        #[cfg(not(feature = "poll"))]
        {
            let _ = direction;
            Err(CipError::ObjectDoesNotExist)
        }
    }

    const fn has_established_io(&self) -> bool {
        if self.instance2.endpoint.is_established() {
            return true;
        }
        #[cfg(feature = "bit-strobe")]
        if self.strobe.is_established() {
            return true;
        }
        #[cfg(feature = "multicast-poll")]
        if self.multicast.is_established() {
            return true;
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if self.producer_ep.is_established() {
            return true;
        }
        false
    }

    #[cfg(feature = "ucmm")]
    pub(crate) const fn child_connections(&self) -> devicenet_core::ChildConnections {
        // Only a dynamic parent can defer UCMM deletion (Vol. 3 fig. 3-5.3).
        if self.dynamic_parent && self.has_established_io() {
            devicenet_core::ChildConnections::Established
        } else {
            devicenet_core::ChildConnections::None
        }
    }

    const fn has_any_io_present(&self) -> bool {
        if self.instance2.endpoint.is_present() {
            return true;
        }
        #[cfg(feature = "bit-strobe")]
        if self.strobe.is_present() {
            return true;
        }
        #[cfg(feature = "multicast-poll")]
        if self.multicast.is_present() {
            return true;
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if self.producer_ep.is_present() {
            return true;
        }
        false
    }

    fn reap(&mut self) {
        if self.has_established_io() {
            return;
        }
        if self.explicit.state == ConnectionState::DeferredDelete {
            self.explicit = Endpoint::new(DEFAULT_EPR_MS, WatchdogTimeoutAction::AutoDelete);
        }
        if self.explicit.state != ConnectionState::Established
            && !(self.dynamic_parent && self.has_any_io_present())
        {
            self.reset();
        }
    }

    pub(crate) fn touch_explicit(&mut self, now: u64) {
        if self.explicit_available() {
            self.explicit.state = ConnectionState::Established;
            self.explicit.arm(now, WatchdogArm::Refresh);
        }
    }

    pub(crate) fn next_deadline(&self) -> Option<u64> {
        let mut min = self.explicit.next_deadline();
        let mut update = |d: Option<u64>| {
            if let Some(val) = d {
                min = Some(min.map_or(val, |m| m.min(val)));
            }
        };
        update(self.instance2.endpoint.connection.next_deadline());
        #[cfg(feature = "bit-strobe")]
        update(self.strobe.connection.next_deadline());
        #[cfg(feature = "multicast-poll")]
        update(self.multicast.connection.next_deadline());
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        {
            update(self.producer_ep.connection.next_deadline());
            update(self.producer.next_deadline());
        }
        min
    }

    pub(crate) fn on_time(&mut self, now: u64, dict: &mut impl ObjectDictionary) {
        if self.owner.is_none() {
            return;
        }
        self.instance2.expire(now, dict);
        if !self.instance2.endpoint.is_established() {
            self.clear_io_run(Kind::Poll);
        }
        #[cfg(feature = "bit-strobe")]
        {
            self.strobe
                .expire(now, connection::INSTANCE_BIT_STROBE, dict);
            if !self.strobe.is_established() {
                self.clear_io_run(Kind::BitStrobe);
            }
        }
        #[cfg(feature = "multicast-poll")]
        {
            self.multicast
                .expire(now, connection::INSTANCE_MULTICAST_POLL, dict);
            if !self.multicast.is_established() {
                self.multicast_io.reset();
                self.clear_io_run(Kind::MulticastPoll);
            }
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        {
            self.producer_ep
                .expire(now, connection::INSTANCE_COS_CYCLIC, dict);
            if !self.producer_ep.is_established() {
                self.producer.stop();
                if let Some(kind) = self.producer_kind {
                    self.clear_io_run(kind);
                }
            }
            if !self.producer_ep.is_present() && !self.has_event_companion() {
                self.producer_kind = None;
                self.producer_ack = AckSuppression::Acknowledged;
            }
        }
        if self
            .explicit
            .next_deadline()
            .is_some_and(|deadline| now >= deadline)
        {
            dict.connection_timed_out(connection::INSTANCE_EXPLICIT, self.explicit.action);
            if self.explicit.action == WatchdogTimeoutAction::DeferredDelete
                && self.has_established_io()
            {
                self.explicit.state = ConnectionState::DeferredDelete;
                self.explicit.deadline = None;
            } else {
                self.explicit = Endpoint::new(DEFAULT_EPR_MS, WatchdogTimeoutAction::AutoDelete);
            }
        }
        self.reap();
    }

    pub(crate) fn io_bindings(&self) -> Bindings {
        let mut bindings = Bindings::default();
        if self.instance2.endpoint.is_established()
            && let Some(map) = self.effective_mapping(connection::INSTANCE_POLL)
        {
            bindings.poll = Some(map.instances());
        }
        #[cfg(feature = "bit-strobe")]
        if self.strobe.is_established()
            && let Some(map) = self.strobe_config
        {
            bindings.bit_strobe = Some(map.instances());
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if self.producer_ep.is_established()
            && let Some(kind) = self.producer_kind
            && let Some(map) = self.effective_mapping(connection::INSTANCE_COS_CYCLIC)
        {
            let pair = Some(map.instances());
            if kind == Kind::ChangeOfState {
                bindings.cos = pair;
            } else {
                bindings.cyclic = pair;
            }
        }
        #[cfg(feature = "multicast-poll")]
        if self.multicast.is_established()
            && let Some(map) = self.multicast_config
        {
            bindings.multicast = Some(map.instances());
        }
        bindings
    }

    pub(crate) fn clear_io_run(&mut self, kind: Kind) {
        self.run_bits &= !kind.as_u8();
    }

    #[cfg(any(
        feature = "poll",
        feature = "multicast-poll",
        feature = "cos",
        feature = "cyclic"
    ))]
    pub(crate) fn record_io(&mut self, kind: Kind, state: IoRunState) {
        match state {
            IoRunState::Run => self.run_bits |= kind.as_u8(),
            IoRunState::Idle => self.run_bits &= !kind.as_u8(),
        }
    }

    pub(crate) const fn has_established_connection(&self) -> bool {
        matches!(self.explicit.state, ConnectionState::Established) || self.has_established_io()
    }

    pub(crate) const fn has_io_timed_out(&self) -> bool {
        self.instance2.endpoint.is_timed_out() || {
            #[cfg(feature = "bit-strobe")]
            let s = self.strobe.is_timed_out();
            #[cfg(not(feature = "bit-strobe"))]
            let s = false;
            #[cfg(feature = "multicast-poll")]
            let m = self.multicast.is_timed_out();
            #[cfg(not(feature = "multicast-poll"))]
            let m = false;
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            let p = self.producer_ep.is_timed_out();
            #[cfg(not(any(feature = "cos", feature = "cyclic")))]
            let p = false;
            s || m || p
        }
    }

    pub(crate) fn io_status(&self) -> (bool, IdentityExtStatus) {
        let owned = self.owner.is_some();
        if self.has_io_timed_out() {
            return (owned, IdentityExtStatus::IoFault);
        }
        let mut active = 0u8;
        for (kind, binding) in self.io_bindings().entries() {
            if binding.is_some() {
                active |= kind.as_u8();
            }
        }
        (
            owned,
            if active == 0 {
                IdentityExtStatus::NoIo
            } else if active & self.run_bits != 0 {
                IdentityExtStatus::IoRun
            } else {
                IdentityExtStatus::IoIdle
            },
        )
    }

    #[cfg(all(feature = "ucmm", feature = "multicast-poll"))]
    pub(crate) fn multicast_consumed_id(&self) -> Option<CanId> {
        self.multicast
            .is_present()
            .then_some(self.multicast.consumed_id)
            .flatten()
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    pub(crate) fn synchronize_io(
        &mut self,
        local: MacId,
        now: u64,
        dict: &mut impl ObjectDictionary,
    ) {
        let production = if self.producer_ep.is_established()
            && let Some(kind) = self.producer_kind
            && let Some(mapping) = self.effective_mapping(connection::INSTANCE_COS_CYCLIC)
        {
            Some(crate::cos_cyclic::Production {
                kind,
                mapping,
                epr: self.producer_ep.connection.rate,
                pit: self.producer_ep.pit,
                ack_suppressed: self.producer_ack.is_suppressed(),
            })
        } else {
            None
        };
        self.producer.update(production, local, now, dict);
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    pub(crate) const fn producer_frame(&self) -> Option<&CanFrame> {
        self.producer.pending_tx()
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    pub(crate) const fn producer_generation(&self) -> u32 {
        self.producer.generation()
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    pub(crate) fn producer_sent(&mut self, outcome: TxOutcome, now: u64) {
        let active = self
            .producer_ep
            .is_established()
            .then_some(self.producer_kind)
            .flatten();
        let run = self.producer.completion_run();
        self.producer.tx_result(outcome, now);
        if outcome == TxOutcome::Sent
            && let (Some(kind), Some(state)) = (active, run)
        {
            // Vol. 1 Tables 5A-2.6 and 5A-35.12: a completed production
            // contributes to Identity status, but only consumption delivers
            // a valid I/O data event to the application's Supervisor.
            self.record_io(kind, state);
        }
    }

    #[cfg(any(
        feature = "poll",
        feature = "multicast-poll",
        feature = "cos",
        feature = "cyclic"
    ))]
    pub(crate) fn next_io_continuation(
        &mut self,
        sent_id: CanId,
        local: MacId,
    ) -> Option<CanFrame> {
        #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
        if sent_id == can_id::Group1Message::Poll.can_id(local)
            && self.instance2.endpoint.is_established()
        {
            return self.instance2.io.next_response(sent_id);
        }
        #[cfg(feature = "multicast-poll")]
        if sent_id == can_id::Group1Message::MulticastPoll.can_id(local)
            && self.multicast.is_established()
        {
            return self.multicast_io.next_response(sent_id);
        }
        None
    }

    /// Consumes a COS/Cyclic ACK frame if it matches Group 2 Message 2 (`CosCyclicAck`) for `local`.
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    pub(crate) fn consume_ack(
        &mut self,
        local: MacId,
        frame: &CanFrame,
        now: u64,
        dict: &mut impl ObjectDictionary,
        #[cfg(feature = "diagnostics")] diag: &mut DeviceDiagnostics,
    ) -> bool {
        if self.owner.is_none() {
            return false;
        }
        match self.producer.consume_ack(local, frame, dict) {
            AckConsumeOutcome::Accepted => {
                if self.producer_ep.is_established() && !self.producer_ack.is_suppressed() {
                    self.producer_ep.connection.arm(now, WatchdogArm::Refresh);
                }
                true
            }
            AckConsumeOutcome::FragmentProgress => true,
            AckConsumeOutcome::Malformed => {
                #[cfg(feature = "diagnostics")]
                diag.inc_silent_drop_io_malformed();
                true
            }
            AckConsumeOutcome::FragmentError => {
                #[cfg(feature = "diagnostics")]
                {
                    diag.inc_io_frag_errors();
                    diag.inc_silent_drop_io_malformed();
                }
                true
            }
            AckConsumeOutcome::NotAddressed => false,
        }
    }

    /// Handles incoming Poll, Bit-Strobe, and Multicast Poll I/O frames.
    ///
    /// Returns `None` if the frame is not an active I/O command.
    pub(crate) fn receive_io(
        &mut self,
        local: MacId,
        frame: &CanFrame,
        now: u64,
        tx_state: TxAvailability,
        dict: &mut impl ObjectDictionary,
        #[cfg(feature = "diagnostics")] diag: &mut DeviceDiagnostics,
    ) -> Option<Result<Option<CanFrame>, ReceiveBusy>> {
        let owner = self.owner?;

        #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
        if let Some(result) = self.receive_poll_io(
            local,
            frame,
            now,
            tx_state,
            dict,
            #[cfg(feature = "diagnostics")]
            diag,
        ) {
            return Some(result);
        }

        #[cfg(feature = "bit-strobe")]
        if let Some(result) = self.receive_strobe_io(
            owner,
            local,
            frame,
            now,
            tx_state,
            dict,
            #[cfg(feature = "diagnostics")]
            diag,
        ) {
            return Some(result);
        }

        #[cfg(feature = "multicast-poll")]
        if let Some(result) = self.receive_multicast_io(
            local,
            frame,
            now,
            tx_state,
            dict,
            #[cfg(feature = "diagnostics")]
            diag,
        ) {
            return Some(result);
        }

        #[cfg(feature = "diagnostics")]
        let _ = diag;
        let _ = (owner, local, frame, now, tx_state, dict);
        None
    }

    #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
    fn receive_poll_io(
        &mut self,
        local: MacId,
        frame: &CanFrame,
        now: u64,
        tx_state: TxAvailability,
        dict: &mut impl ObjectDictionary,
        #[cfg(feature = "diagnostics")] diag: &mut DeviceDiagnostics,
    ) -> Option<Result<Option<CanFrame>, ReceiveBusy>> {
        if frame.id() != can_id::Group2Message::IoCommand.can_id(local)
            || !self.instance2.endpoint.is_established()
        {
            return None;
        }
        let mapping = self.effective_mapping(connection::INSTANCE_POLL)?;
        if tx_state == TxAvailability::Busy {
            return Some(Err(ReceiveBusy));
        }
        let result = self.instance2.io.receive(
            frame,
            mapping,
            dict,
            can_id::Group1Message::Poll.can_id(local),
            ServerClass::from_trigger(self.instance2.endpoint.trigger)?,
        );
        let (reply, event) = Self::finish_poll_rx(
            &mut self.instance2.endpoint,
            result,
            now,
            #[cfg(feature = "diagnostics")]
            diag,
        );
        if let Some(state) = event {
            self.record_io(Kind::Poll, state);
        }
        Some(Ok(reply))
    }

    #[cfg(feature = "bit-strobe")]
    #[cfg_attr(
        feature = "diagnostics",
        expect(
            clippy::too_many_arguments,
            reason = "internal helper threads owner/local MAC, CAN frame, clock, TX state, dictionary, and diagnostics"
        )
    )]
    fn receive_strobe_io(
        &mut self,
        owner: MacId,
        local: MacId,
        frame: &CanFrame,
        now: u64,
        tx_state: TxAvailability,
        dict: &mut impl ObjectDictionary,
        #[cfg(feature = "diagnostics")] diag: &mut DeviceDiagnostics,
    ) -> Option<Result<Option<CanFrame>, ReceiveBusy>> {
        if frame.id() != can_id::Group2Message::BitStrobeCommand.can_id(owner)
            || !self.strobe.is_established()
        {
            return None;
        }
        let mapping = self.strobe_config?;
        let payload = match frame.data() {
            [] => None,
            bytes => {
                let Ok(arr) = <[u8; can_id::MAX_DLC]>::try_from(bytes) else {
                    #[cfg(feature = "diagnostics")]
                    diag.inc_silent_drop_io_malformed();
                    return Some(Ok(None));
                };
                Some(arr)
            }
        };
        let class = ServerClass::from_trigger(self.strobe.trigger)?;
        if tx_state == TxAvailability::Busy {
            return Some(Err(ReceiveBusy));
        }
        self.strobe.connection.arm(now, WatchdogArm::Refresh);
        let (reply, accepted) = crate::predefined_commands::strobe_response(
            dict,
            mapping,
            local,
            payload.as_ref(),
            class,
        );
        match (payload.is_some(), accepted) {
            (true, true) => self.run_bits |= Kind::BitStrobe.as_u8(),
            (false, _) => self.clear_io_run(Kind::BitStrobe),
            (true, false) => {}
        }
        Some(Ok(reply))
    }

    #[cfg(feature = "multicast-poll")]
    fn receive_multicast_io(
        &mut self,
        local: MacId,
        frame: &CanFrame,
        now: u64,
        tx_state: TxAvailability,
        dict: &mut impl ObjectDictionary,
        #[cfg(feature = "diagnostics")] diag: &mut DeviceDiagnostics,
    ) -> Option<Result<Option<CanFrame>, ReceiveBusy>> {
        if !matches!(
            can_id::parse_group2(frame.id()),
            Some((_, can_id::Group2Message::MulticastPollCommand))
        ) || !self.multicast.is_established()
            || self.multicast.consumed_id != Some(frame.id())
        {
            return None;
        }
        let mapping = self.multicast_config?;
        if tx_state == TxAvailability::Busy {
            return Some(Err(ReceiveBusy));
        }
        let result = self.multicast_io.receive(
            frame,
            mapping,
            dict,
            can_id::Group1Message::MulticastPoll.can_id(local),
            ServerClass::from_trigger(self.multicast.trigger)?,
        );
        let (reply, event) = Self::finish_poll_rx(
            &mut self.multicast,
            result,
            now,
            #[cfg(feature = "diagnostics")]
            diag,
        );
        if let Some(state) = event {
            self.record_io(Kind::MulticastPoll, state);
        }
        Some(Ok(reply))
    }

    #[cfg(any(
        feature = "poll",
        feature = "multicast-poll",
        feature = "cos",
        feature = "cyclic"
    ))]
    fn finish_poll_rx(
        endpoint: &mut IoEndpoint,
        result: PollRxOutcome,
        now: u64,
        #[cfg(feature = "diagnostics")] diag: &mut DeviceDiagnostics,
    ) -> (Option<CanFrame>, Option<IoRunState>) {
        match result {
            PollRxOutcome::Consumed { response, event } => {
                // Vol. 1 table 3-4.23 notes 2/3: complete valid reception
                // drives the watchdog independently of application errors.
                endpoint.connection.arm(now, WatchdogArm::Refresh);
                return (response, event);
            }
            PollRxOutcome::FragmentProgress => {}
            PollRxOutcome::Malformed | PollRxOutcome::FragmentError => {
                #[cfg(feature = "diagnostics")]
                {
                    if matches!(result, PollRxOutcome::FragmentError) {
                        diag.inc_io_frag_errors();
                    }
                    diag.inc_silent_drop_io_malformed();
                }
            }
        }
        (None, None)
    }

    fn endpoint_ref(&self, instance: u16) -> Option<&IoEndpoint> {
        match instance {
            connection::INSTANCE_POLL => Some(&self.instance2.endpoint),
            #[cfg(feature = "bit-strobe")]
            connection::INSTANCE_BIT_STROBE => Some(&self.strobe),
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            connection::INSTANCE_COS_CYCLIC => Some(&self.producer_ep),
            #[cfg(feature = "multicast-poll")]
            connection::INSTANCE_MULTICAST_POLL => Some(&self.multicast),
            _ => None,
        }
    }

    fn endpoint_mut(&mut self, instance: u16) -> Option<&mut IoEndpoint> {
        match instance {
            connection::INSTANCE_POLL => Some(&mut self.instance2.endpoint),
            #[cfg(feature = "bit-strobe")]
            connection::INSTANCE_BIT_STROBE => Some(&mut self.strobe),
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            connection::INSTANCE_COS_CYCLIC => Some(&mut self.producer_ep),
            #[cfg(feature = "multicast-poll")]
            connection::INSTANCE_MULTICAST_POLL => Some(&mut self.multicast),
            _ => None,
        }
    }
}

// Vol. 1 §3-4.5.7: produced_connection_size is a maximum. The object
// validates any fixed assembly layout. A successful variable-length read
// supplies only its returned prefix, and failed reads signal no valid data.
#[cfg(any(
    feature = "poll",
    feature = "multicast-poll",
    feature = "bit-strobe",
    feature = "cos",
    feature = "cyclic"
))]
pub(crate) fn sample_input(
    application: &mut impl ObjectDictionary,
    mapping: IoMapping,
    image: &mut [u8],
) -> u8 {
    use devicenet_core::Request;
    use devicenet_core::protocol::{attr, class_id};

    let Some(produced) = mapping.produced else {
        return 0;
    };
    let Some(input) = image.get_mut(..usize::from(produced.size())) else {
        return 0;
    };
    let request = Request::get_attribute(
        class_id::ASSEMBLY,
        produced.instance(),
        attr::assembly::DATA,
    );
    match application.dispatch(request, input) {
        Ok(len) if len <= input.len() => u8::try_from(len).unwrap_or(0),
        _ => 0,
    }
}
