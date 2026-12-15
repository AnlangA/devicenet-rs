//! Predefined Master/Slave Connection Set allocation, release, and instance deletion
//! (`DeviceNet` Vol. 3 Ed. 1.16 §3-5, Tables 3-8.8 and 3-8.9).

use super::PredefinedSet;
#[cfg(any(feature = "cos", feature = "cyclic"))]
use super::endpoint::AckSuppression;
#[cfg(any(
    feature = "bit-strobe",
    feature = "multicast-poll",
    feature = "cos",
    feature = "cyclic"
))]
use super::endpoint::IoEndpoint;
use super::endpoint::{DEFAULT_EPR_MS, Endpoint, Instance2Owner, WatchdogArm};
#[cfg(any(feature = "cos", feature = "cyclic"))]
use devicenet_core::PredefinedConnection as Kind;
use devicenet_core::protocol::{
    AllocationChoice, ConnectionState, WatchdogTimeoutAction, alloc_status, connection,
};
use devicenet_core::{CipError, ExplicitError, MacId};

#[cfg(any(feature = "cos", feature = "cyclic"))]
const TRIGGER_EVENT_COS_BIT: u8 = 0x10;
#[cfg(any(feature = "cos", feature = "cyclic"))]
const TRIGGER_CLASS_0: u8 = 0;
#[cfg(any(feature = "cos", feature = "cyclic"))]
const TRIGGER_CLASS_3: u8 = 3;
#[cfg(any(feature = "cos", feature = "cyclic"))]
const TRIGGER_EVENT_BASE_MASK: u8 = 0x80;

/// Whether a predefined allocation arrived via the Predefined/G2O port or a dynamic UCMM link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AllocationParent {
    Predefined,
    #[cfg(feature = "ucmm")]
    Dynamic,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CompanionPlan {
    NotNeeded,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    Required,
}

impl<const IO_CAP: usize> PredefinedSet<IO_CAP> {
    pub(crate) fn allocation_request(
        &mut self,
        data: &[u8],
        now: u64,
        parent: AllocationParent,
    ) -> Result<(), ExplicitError> {
        let [raw_choice, allocator] = *data else {
            return Err(length_status(data.len(), 2));
        };
        let allocator = MacId::new(allocator).ok_or(CipError::InvalidParameter)?;
        let (choice, companion) = self.validate_allocation(raw_choice, allocator, parent)?;
        self.commit_allocation(choice, allocator, now, parent, companion);
        Ok(())
    }

    fn validate_allocation(
        &self,
        raw_choice: u8,
        allocator: MacId,
        parent: AllocationParent,
    ) -> Result<(AllocationChoice, CompanionPlan), ExplicitError> {
        if self.owner.is_some_and(|owner| owner != allocator) {
            return Err(CipError::ObjectStateConflict
                .with_additional(alloc_status::ALLOCATED_TO_ANOTHER_MASTER));
        }
        let choice = check_choice(raw_choice, self.supported_choices())?;
        if choice.contains(AllocationChoice::ACK_SUPPRESS)
            && !choice.intersects(AllocationChoice::EVENT_MASK)
        {
            return Err(
                CipError::InvalidAttributeValue.with_additional(alloc_status::INVALID_CHOICE)
            );
        }

        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let present_event = self.present().intersection(AllocationChoice::EVENT_MASK);
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let present_event = AllocationChoice::EMPTY;
        if choice
            .union(present_event)
            .contains(AllocationChoice::EVENT_MASK)
        {
            return Err(
                CipError::InvalidAttributeValue.with_additional(alloc_status::INVALID_CHOICE)
            );
        }

        // Symmetric Poll vs COS/Cyclic Instance 2 conflict rules:
        // - If Poll (0x02) is requested and Instance 2 is occupied by COS/Cyclic companion -> (0x02, 4).
        // - If COS/Cyclic is requested without Poll and needs companion Instance 2 while Instance 2 is occupied -> (0x02, 4).
        // - Input-only COS/Cyclic without ACK consumer is compatible with Poll in both orders.
        if choice.contains(AllocationChoice::POLL)
            && self.instance2.endpoint.is_present()
            && self.instance2.owner != Some(Instance2Owner::Poll)
        {
            return Err(
                CipError::ResourceUnavailable.with_additional(alloc_status::INSTANCE_CONFLICT)
            );
        }

        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let companion = self.check_event_companion(choice)?;
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let companion = CompanionPlan::NotNeeded;

        let overlap = choice
            .intersection(self.allocation())
            .difference(AllocationChoice::ACK_SUPPRESS);
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let companion_allocated = choice.intersects(AllocationChoice::EVENT_MASK)
            && self.has_event_companion()
            && self.instance2.endpoint.is_allocated();
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let companion_allocated = false;
        if !overlap.is_empty()
            || companion_allocated
            || (choice.contains(AllocationChoice::EXPLICIT) && self.explicit_available())
        {
            return Err(
                CipError::AlreadyInRequestedMode.with_additional(alloc_status::ALREADY_ALLOCATED)
            );
        }
        let has_dynamic_parent = self.dynamic_parent || {
            #[cfg(feature = "ucmm")]
            {
                parent == AllocationParent::Dynamic
            }
            #[cfg(not(feature = "ucmm"))]
            {
                let _ = parent;
                false
            }
        };
        if !choice.contains(AllocationChoice::EXPLICIT)
            && !self.explicit_available()
            && !has_dynamic_parent
        {
            return Err(
                CipError::InvalidAttributeValue.with_additional(alloc_status::INVALID_CHOICE)
            );
        }
        Ok((choice, companion))
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    fn check_event_companion(
        &self,
        choice: AllocationChoice,
    ) -> Result<CompanionPlan, ExplicitError> {
        if choice.intersects(AllocationChoice::EVENT_MASK)
            && !choice.contains(AllocationChoice::POLL)
        {
            let kind = if choice.contains(AllocationChoice::COS) {
                Kind::ChangeOfState
            } else {
                Kind::Cyclic
            };
            let ack = if choice.contains(AllocationChoice::ACK_SUPPRESS) {
                AckSuppression::Suppressed
            } else {
                AckSuppression::Acknowledged
            };
            if self.event_needs_companion(kind, ack) {
                let same_event_companion = self.producer_kind == Some(kind)
                    && matches!(
                        self.instance2.owner,
                        Some(Instance2Owner::EventCompanion { .. })
                    );
                if self.instance2.endpoint.is_present() {
                    if same_event_companion && self.instance2.endpoint.is_timed_out() {
                        return Ok(CompanionPlan::Required);
                    }
                    if same_event_companion {
                        return Err(CipError::AlreadyInRequestedMode
                            .with_additional(alloc_status::ALREADY_ALLOCATED));
                    }
                    return Err(CipError::ResourceUnavailable
                        .with_additional(alloc_status::INSTANCE_CONFLICT));
                }
                return Ok(CompanionPlan::Required);
            }
        }
        Ok(CompanionPlan::NotNeeded)
    }

    fn commit_allocation(
        &mut self,
        choice: AllocationChoice,
        allocator: MacId,
        now: u64,
        parent: AllocationParent,
        companion: CompanionPlan,
    ) {
        self.owner = Some(allocator);
        if choice.contains(AllocationChoice::EXPLICIT) {
            self.explicit = Endpoint::new(DEFAULT_EPR_MS, WatchdogTimeoutAction::AutoDelete);
            self.explicit.state = ConnectionState::Established;
            self.explicit.arm(now, WatchdogArm::Initial);
            self.dynamic_parent = false;
        } else if !self.explicit_available() {
            #[cfg(feature = "ucmm")]
            if parent == AllocationParent::Dynamic {
                self.dynamic_parent = true;
            }
            #[cfg(not(feature = "ucmm"))]
            let _ = parent;
        }

        if choice.contains(AllocationChoice::POLL) {
            self.instance2
                .allocate(Instance2Owner::Poll, connection::TRANSPORT_EXPLICIT_SERVER);
        }

        #[cfg(feature = "bit-strobe")]
        if choice.contains(AllocationChoice::BIT_STROBE) {
            self.strobe.allocate(connection::TRANSPORT_EXPLICIT_SERVER);
        }

        #[cfg(feature = "multicast-poll")]
        if choice.contains(AllocationChoice::MULTICAST_POLL) {
            self.multicast
                .allocate(connection::TRANSPORT_EXPLICIT_SERVER);
            self.multicast_io.reset();
        }

        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if choice.intersects(AllocationChoice::EVENT_MASK) {
            let cos = choice.contains(AllocationChoice::COS);
            let ack = if choice.contains(AllocationChoice::ACK_SUPPRESS) {
                AckSuppression::Suppressed
            } else {
                AckSuppression::Acknowledged
            };
            self.producer_kind = Some(if cos {
                Kind::ChangeOfState
            } else {
                Kind::Cyclic
            });
            self.producer_ack = ack;
            let class = match ack {
                AckSuppression::Suppressed => TRIGGER_CLASS_0,
                AckSuppression::Acknowledged => TRIGGER_CLASS_3,
            };
            self.producer_ep.allocate(if cos {
                TRIGGER_EVENT_COS_BIT | class
            } else {
                class
            });
            if !choice.contains(AllocationChoice::POLL) {
                if companion == CompanionPlan::Required {
                    self.instance2.allocate(
                        Instance2Owner::EventCompanion { ack },
                        TRIGGER_EVENT_BASE_MASK | class,
                    );
                } else if matches!(
                    self.instance2.owner,
                    Some(Instance2Owner::EventCompanion { .. })
                ) && self.instance2.endpoint.is_timed_out()
                {
                    self.instance2.reset();
                }
            }
        }
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let _ = companion;
    }

    pub(crate) fn release_request(&mut self, data: &[u8]) -> Result<(), ExplicitError> {
        let [raw_choice] = *data else {
            return Err(length_status(data.len(), 1));
        };
        let choice = check_choice(
            raw_choice,
            self.supported_choices()
                .difference(AllocationChoice::ACK_SUPPRESS),
        )?;
        if !choice.difference(self.present()).is_empty() {
            return Err(
                CipError::AlreadyInRequestedMode.with_additional(alloc_status::NOT_ALLOCATED)
            );
        }
        if choice.contains(AllocationChoice::EXPLICIT) {
            self.explicit = Endpoint::new(DEFAULT_EPR_MS, WatchdogTimeoutAction::AutoDelete);
        }
        if choice.contains(AllocationChoice::POLL)
            && self.instance2.owner == Some(Instance2Owner::Poll)
        {
            self.instance2.reset();
        }
        #[cfg(feature = "bit-strobe")]
        if choice.contains(AllocationChoice::BIT_STROBE) {
            self.strobe = IoEndpoint::new();
        }
        #[cfg(feature = "multicast-poll")]
        if choice.contains(AllocationChoice::MULTICAST_POLL) {
            self.multicast = IoEndpoint::new();
            self.multicast_io.reset();
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if self
            .producer_kind
            .is_some_and(|kind| choice.contains(kind.allocation_choice()))
        {
            self.producer_ep = IoEndpoint::new();
            self.producer.reset();
            self.producer_kind = None;
            self.producer_ack = AckSuppression::Acknowledged;
            if matches!(
                self.instance2.owner,
                Some(Instance2Owner::EventCompanion { .. })
            ) {
                self.instance2.reset();
            }
        }
        self.reap();
        Ok(())
    }

    /// Delete one Connection Object instance (`DeviceNet` Vol. 3 Ed. 1.16, Tables 3-8.8/3-8.9).
    pub(crate) fn delete_instance(&mut self, instance: u16) -> Result<(), CipError> {
        if !self.instance_present(instance) {
            return Err(CipError::ObjectDoesNotExist);
        }
        match instance {
            connection::INSTANCE_EXPLICIT => {
                self.explicit = Endpoint::new(DEFAULT_EPR_MS, WatchdogTimeoutAction::AutoDelete);
            }
            connection::INSTANCE_POLL => {
                self.instance2.reset();
                #[cfg(any(feature = "cos", feature = "cyclic"))]
                if !self.producer_ep.is_present() {
                    self.producer_kind = None;
                    self.producer_ack = AckSuppression::Acknowledged;
                }
            }
            #[cfg(feature = "bit-strobe")]
            connection::INSTANCE_BIT_STROBE => self.strobe = IoEndpoint::new(),
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            connection::INSTANCE_COS_CYCLIC => {
                self.producer_ep = IoEndpoint::new();
                self.producer.reset();
                if !self.has_event_companion() {
                    self.producer_kind = None;
                    self.producer_ack = AckSuppression::Acknowledged;
                }
            }
            #[cfg(feature = "multicast-poll")]
            connection::INSTANCE_MULTICAST_POLL => {
                self.multicast = IoEndpoint::new();
                self.multicast_io.reset();
            }
            _ => return Err(CipError::ObjectDoesNotExist),
        }
        self.reap();
        Ok(())
    }
}

fn check_choice(
    raw_choice: u8,
    supported: AllocationChoice,
) -> Result<AllocationChoice, ExplicitError> {
    if raw_choice == 0 {
        return Err(CipError::InvalidAttributeValue.with_additional(alloc_status::INVALID_CHOICE));
    }
    let Some(choice) = AllocationChoice::from_bits(raw_choice) else {
        return Err(CipError::ResourceUnavailable.with_additional(alloc_status::UNSUPPORTED_CHOICE));
    };
    if !choice.difference(supported).is_empty() {
        return Err(CipError::ResourceUnavailable.with_additional(alloc_status::UNSUPPORTED_CHOICE));
    }
    Ok(choice)
}

fn length_status(actual: usize, expected: usize) -> ExplicitError {
    if actual < expected {
        CipError::NotEnoughData.into()
    } else {
        CipError::TooMuchData.into()
    }
}
