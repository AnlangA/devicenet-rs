//! Unified predefined Master/Slave connection set (`DeviceNet` Vol. 3 Ed. 1.16 §§3-5, 3-8..=3-13).

use crate::objects::{GET, SET, write_value as emit};
use crate::{PollConfig, PredefinedConnection as Kind};
use core::num::NonZeroU64;
use devicenet_core::protocol::{
    additional_status, attr, can_id, class_id, connection, epath, identity_status,
};
use devicenet_core::{
    CanFrame, CipError, IoDirection, MacId, ObjectDictionary, Request, TxOutcome,
    encode_padded_epath,
};

const EXPLICIT: u8 = Kind::Explicit as u8;
const POLL: u8 = Kind::Poll as u8;
#[cfg(feature = "bit-strobe")]
const BIT_STROBE: u8 = Kind::BitStrobe as u8;
#[cfg(feature = "multicast-poll")]
const MULTICAST_POLL: u8 = Kind::MulticastPoll as u8;
const CHANGE: u8 = Kind::ChangeOfState as u8;
const CYCLIC: u8 = Kind::Cyclic as u8;
const EVENT: u8 = CHANGE | CYCLIC;
const SUPPRESS_ACK: u8 = connection::ALLOC_SUPPRESS_ACK;
const BASIC_CHOICES_MASK: u8 = connection::ALLOC_BASIC_MASK;
#[cfg(any(feature = "cos", feature = "cyclic"))]
const TRIGGER_EVENT_COS_BIT: u8 = 0x10;
#[cfg(any(feature = "cos", feature = "cyclic"))]
const TRIGGER_CLASS_0: u8 = 0;
#[cfg(any(feature = "cos", feature = "cyclic"))]
const TRIGGER_CLASS_3: u8 = 3;
#[cfg(any(feature = "cos", feature = "cyclic"))]
const TRIGGER_EVENT_BASE_MASK: u8 = 0x80;
#[cfg(feature = "multicast-poll")]
const MULTICAST_ID_MASK: u16 = 0x01F8;
#[cfg(feature = "multicast-poll")]
const MULTICAST_ID_MATCH_MASK: u16 = 0x607;
#[cfg(feature = "multicast-poll")]
const MULTICAST_GROUP2_MSG1_BASE: u16 = can_id::GROUP2_BASE | can_id::GROUP2_MSG_MULTICAST_CMD;
const _: () = {
    assert!(can_id::MAX_DLC == 8, "DeviceNet CAN MAX_DLC must be 8");
    assert!(
        class_id::ACK_HANDLER <= u8::MAX as u16,
        "Ack Handler class ID must fit in 8-bit logical segment"
    );
};
const MAX_BIT_STROBE_INPUT_BYTES: u8 = 8;

const DEFAULT_EPR_MS: u16 = connection::DEFAULT_EPR_MS;
const PRE_CONSUMPTION_MS: u64 = connection::PRE_CONSUMPTION_MS;
const WATCHDOG_MULTIPLIER: u64 = connection::WATCHDOG_MULTIPLIER;
const ACK_HANDLER_PATH: [u8; 4] = [
    epath::LOGICAL_CLASS_8,
    class_id::ACK_HANDLER.to_le_bytes()[0],
    epath::LOGICAL_INSTANCE_8,
    1,
];
const INSTANCE_POLL: u16 = connection::INSTANCE_POLL;
const ATTR_EXPECTED_PACKET_RATE: u16 = attr::connection::EXPECTED_PACKET_RATE;
const ATTR_WATCHDOG_TIMEOUT_ACTION: u16 = attr::connection::WATCHDOG_TIMEOUT_ACTION;
const ATTR_PRODUCTION_INHIBIT_TIME: u16 = attr::connection::PRODUCED_INHIBIT_TIME;
const WTA_MAX_ACTION: u8 = connection::WTA_MAX_IO_ACTION;
const OBJ_ERR_NONE: u8 = additional_status::NONE;
#[cfg(feature = "multicast-poll")]
const OBJ_ERR_MULTICAST_NO_CID: u8 = additional_status::MULTICAST_NO_CID;
const OBJ_ERR_PIT_EXCEEDS_EPR: u8 = additional_status::PIT_EXCEEDS_EPR;

#[derive(Clone, Copy)]
enum AttrService {
    Get,
    Set,
}

impl AttrService {
    fn from_code(service: u8) -> Result<Self, CipError> {
        match service {
            GET => Ok(Self::Get),
            SET => Ok(Self::Set),
            _ => Err(CipError::ServiceNotSupported),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum State {
    Absent = connection::State::Absent as u8,
    Configuring = connection::State::Configuring as u8,
    Established = connection::State::Established as u8,
    TimedOut = connection::State::TimedOut as u8,
    Deferred = connection::State::Deferred as u8,
}

#[derive(Clone, Copy)]
struct Endpoint {
    state: State,
    rate: u16,
    action: u8,
    deadline: Option<NonZeroU64>,
}

impl Endpoint {
    const fn new(rate: u16, action: u8) -> Self {
        Self {
            state: State::Absent,
            rate,
            action,
            deadline: None,
        }
    }

    fn arm(&mut self, now: u64, first: bool) {
        self.deadline = if self.state == State::Established && self.rate != 0 {
            let interval = u64::from(self.rate) * WATCHDOG_MULTIPLIER;
            NonZeroU64::new(now.saturating_add(if first {
                interval.max(PRE_CONSUMPTION_MS)
            } else {
                interval
            }))
        } else {
            None
        };
    }

    fn next_deadline(&self) -> Option<u64> {
        self.deadline.map(NonZeroU64::get)
    }

    fn expire_io(&mut self, now: u64) {
        if self.next_deadline().is_none_or(|deadline| now < deadline) {
            return;
        }
        match self.action {
            connection::WTA_AUTO_DELETE => *self = Self::new(0, 0),
            connection::WTA_AUTO_RESET => self.arm(now, false),
            _ => {
                self.state = State::TimedOut;
                self.deadline = None;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct IoEndpoint {
    connection: Endpoint,
    trigger: u8,
    pit: u16,
    consumed_id: u16,
}

impl IoEndpoint {
    const fn new() -> Self {
        Self {
            connection: Endpoint::new(0, 0),
            trigger: 0,
            pit: 0,
            consumed_id: can_id::UNASSIGNED,
        }
    }

    fn allocate(&mut self, trigger: u8) {
        *self = Self::new();
        self.trigger = trigger;
        self.connection.state = State::Configuring;
    }

    fn is_present(&self) -> bool {
        self.connection.state != State::Absent
    }

    fn is_allocated(&self) -> bool {
        matches!(
            self.connection.state,
            State::Configuring | State::Established
        )
    }

    fn is_established(&self) -> bool {
        self.connection.state == State::Established
    }

    fn is_timed_out(&self) -> bool {
        self.connection.state == State::TimedOut
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Instance2Owner {
    Poll,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    EventCompanion {
        ack_suppressed: bool,
    },
}

/// Single source of truth for Connection Instance 2 (Poll or COS/Cyclic companion consumer).
struct IoSlot<const IO_CAP: usize> {
    endpoint: IoEndpoint,
    owner: Option<Instance2Owner>,
    #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
    io: crate::poll::PollIo<IO_CAP>,
}

impl<const IO_CAP: usize> IoSlot<IO_CAP> {
    const fn new() -> Self {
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

    fn reset(&mut self) {
        self.endpoint = IoEndpoint::new();
        self.owner = None;
        #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
        self.io.reset();
    }

    fn allocate(&mut self, owner: Instance2Owner, trigger: u8) {
        self.endpoint.allocate(trigger);
        self.owner = Some(owner);
        #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
        self.io.reset();
    }

    fn expire(&mut self, now: u64) {
        self.endpoint.connection.expire_io(now);
        if !self.endpoint.is_present() {
            self.owner = None;
        }
        #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
        if !self.endpoint.is_established() {
            self.io.reset();
        }
    }
}

pub(crate) type AssemblyPair = (Option<u16>, Option<u16>);

#[derive(Clone, Copy, Default)]
pub(crate) struct Bindings {
    pub(crate) poll: Option<AssemblyPair>,
    pub(crate) bit_strobe: Option<AssemblyPair>,
    pub(crate) cos: Option<AssemblyPair>,
    pub(crate) cyclic: Option<AssemblyPair>,
    pub(crate) multicast: Option<AssemblyPair>,
}

impl Bindings {
    pub(crate) const fn entries(self) -> [(Kind, Option<AssemblyPair>); 5] {
        [
            (Kind::Poll, self.poll),
            (Kind::BitStrobe, self.bit_strobe),
            (Kind::ChangeOfState, self.cos),
            (Kind::Cyclic, self.cyclic),
            (Kind::MulticastPoll, self.multicast),
        ]
    }
}

pub(crate) fn assembly_pair(map: PollConfig) -> AssemblyPair {
    (
        (map.input_size > 0).then_some(map.input_instance),
        (map.output_size > 0).then_some(map.output_instance),
    )
}

pub(crate) struct PredefinedSet<const IO_CAP: usize> {
    owner: Option<MacId>,
    dynamic_parent: bool,
    explicit: Endpoint,
    #[cfg(feature = "poll")]
    poll_config: Option<PollConfig>,
    instance2: IoSlot<IO_CAP>,
    #[cfg(feature = "bit-strobe")]
    strobe_config: Option<PollConfig>,
    #[cfg(feature = "bit-strobe")]
    strobe: IoEndpoint,
    #[cfg(feature = "multicast-poll")]
    multicast_config: Option<PollConfig>,
    #[cfg(feature = "multicast-poll")]
    multicast: IoEndpoint,
    #[cfg(feature = "multicast-poll")]
    multicast_io: crate::poll::PollIo<IO_CAP>,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    cos_config: Option<PollConfig>,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    cyclic_config: Option<PollConfig>,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    ack_config: Option<PollConfig>,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    producer_kind: Option<Kind>,
    #[cfg(any(feature = "cos", feature = "cyclic"))]
    producer_ack_suppressed: bool,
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
            explicit: Endpoint::new(DEFAULT_EPR_MS, connection::WTA_AUTO_DELETE),
            #[cfg(feature = "poll")]
            poll_config: None,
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
            producer_ack_suppressed: false,
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            producer_ep: IoEndpoint::new(),
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            producer: crate::cos_cyclic::CosCyclic::new(),
            run_bits: 0,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.owner = None;
        self.dynamic_parent = false;
        self.explicit = Endpoint::new(DEFAULT_EPR_MS, connection::WTA_AUTO_DELETE);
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
            self.producer_ack_suppressed = false;
            self.producer_ep = IoEndpoint::new();
            self.producer.reset();
        }
        self.run_bits = 0;
    }

    pub(crate) fn owner(&self) -> Option<MacId> {
        self.owner
    }

    #[cfg(feature = "ucmm")]
    pub(crate) fn dynamic_parent_closed(&mut self) {
        self.dynamic_parent = false;
        self.reap();
    }

    pub(crate) fn explicit_available(&self) -> bool {
        self.explicit.state != State::Absent
    }

    pub(crate) fn instance_present(&self, instance: u16) -> bool {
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

    pub(crate) fn instance_stats(&self) -> (u16, u16) {
        let mut max_id = 0u16;
        let mut count = 0u16;
        for id in connection::INSTANCE_EXPLICIT..=connection::INSTANCE_MULTICAST_POLL {
            if self.instance_present(id) {
                max_id = id;
                count += 1;
            }
        }
        (max_id, count)
    }

    pub(crate) fn allocation(&self) -> u8 {
        let mut bits = 0u8;
        if self.explicit.state == State::Established {
            bits |= EXPLICIT;
        }
        if self.instance2.owner == Some(Instance2Owner::Poll)
            && self.instance2.endpoint.is_allocated()
        {
            bits |= POLL;
        }
        #[cfg(feature = "bit-strobe")]
        if self.strobe.is_allocated() {
            bits |= BIT_STROBE;
        }
        #[cfg(feature = "multicast-poll")]
        if self.multicast.is_allocated() {
            bits |= MULTICAST_POLL;
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if let Some(kind) = self.producer_kind
            && self.producer_ep.is_allocated()
        {
            bits |= kind as u8;
            if self.producer_ack_suppressed {
                bits |= SUPPRESS_ACK;
            }
        }
        bits
    }

    fn present(&self) -> u8 {
        let mut bits = 0u8;
        if self.explicit_available() {
            bits |= EXPLICIT;
        }
        if self.instance2.owner == Some(Instance2Owner::Poll)
            && self.instance2.endpoint.is_present()
        {
            bits |= POLL;
        }
        #[cfg(feature = "bit-strobe")]
        if self.strobe.is_present() {
            bits |= BIT_STROBE;
        }
        #[cfg(feature = "multicast-poll")]
        if self.multicast.is_present() {
            bits |= MULTICAST_POLL;
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if let Some(kind) = self.producer_kind
            && (self.producer_ep.is_present() || self.has_event_companion())
        {
            bits |= kind as u8;
        }
        bits
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    fn has_event_companion(&self) -> bool {
        matches!(
            self.instance2.owner,
            Some(Instance2Owner::EventCompanion { .. })
        ) && self.instance2.endpoint.is_present()
    }

    pub(crate) fn supported_choices(&self) -> u8 {
        let mut bits = EXPLICIT;
        #[cfg(feature = "poll")]
        if self.poll_config.is_some() {
            bits |= POLL;
        }
        #[cfg(feature = "bit-strobe")]
        if self.strobe_config.is_some() {
            bits |= BIT_STROBE;
        }
        #[cfg(feature = "multicast-poll")]
        if self.multicast_config.is_some() {
            bits |= MULTICAST_POLL;
        }
        #[cfg(feature = "cos")]
        if self.cos_config.is_some() {
            bits |= CHANGE;
        }
        #[cfg(feature = "cyclic")]
        if self.cyclic_config.is_some() {
            bits |= CYCLIC;
        }
        if bits & EVENT != 0 {
            bits |= SUPPRESS_ACK;
        }
        bits
    }

    pub(crate) fn capacity_slots(&self) -> u16 {
        let choices = self.supported_choices();
        let slots = (choices & BASIC_CHOICES_MASK).count_ones() + u32::from(choices & EVENT != 0);
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let slots = slots
            + u32::from(
                choices & POLL == 0
                    && choices & EVENT != 0
                    && (self.ack_config.is_some_and(|ack| ack.input_size != 0)
                        || [self.cos_config, self.cyclic_config]
                            .into_iter()
                            .flatten()
                            .any(|map| map.output_size != 0)),
            );
        u16::try_from(slots).unwrap_or(u16::MAX)
    }

    pub(crate) fn allocation_information(&self) -> [u8; 2] {
        [
            self.allocation(),
            self.owner.map_or(additional_status::NONE, MacId::get),
        ]
    }

    pub(crate) fn configure(&mut self, kind: Kind, mapping: PollConfig) -> Result<(), CipError> {
        if self.owner.is_some() {
            return Err(CipError::ObjectStateConflict);
        }
        if usize::from(mapping.input_size) > IO_CAP
            || usize::from(mapping.output_size) > IO_CAP
            || mapping.input_size != 0 && mapping.input_instance == 0
            || mapping.output_size != 0 && mapping.output_instance == 0
            || kind == Kind::BitStrobe
                && (mapping.input_size > MAX_BIT_STROBE_INPUT_BYTES || mapping.output_size > 1)
        {
            return Err(CipError::InvalidParameter);
        }
        match kind {
            #[cfg(feature = "poll")]
            Kind::Poll => {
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
    pub(crate) fn configure_ack(&mut self, mut mapping: PollConfig) -> Result<(), CipError> {
        if self.owner.is_some() {
            return Err(CipError::ObjectStateConflict);
        }
        if usize::from(mapping.input_size) > IO_CAP
            || usize::from(mapping.output_size) > IO_CAP
            || mapping.input_size != 0 && mapping.input_instance == 0
            || mapping.output_size != 0 && mapping.output_instance == 0
        {
            return Err(CipError::InvalidParameter);
        }
        if mapping.input_size == 0 {
            mapping.input_instance = 0;
        }
        if mapping.output_size == 0 {
            mapping.output_instance = 0;
        }
        self.ack_config = (mapping.input_size != 0 || mapping.output_size != 0).then_some(mapping);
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
    pub(crate) fn ack_object_dispatch(
        &mut self,
        req: Request<'_>,
        out: &mut [u8],
    ) -> Result<usize, CipError> {
        self.producer.ack_object(req, out)
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    fn event_config(&self, kind: Kind) -> Option<PollConfig> {
        match kind {
            #[cfg(feature = "cos")]
            Kind::ChangeOfState => self.cos_config,
            #[cfg(feature = "cyclic")]
            Kind::Cyclic => self.cyclic_config,
            _ => None,
        }
    }

    #[cfg(any(feature = "cos", feature = "cyclic"))]
    fn event_needs_companion(&self, kind: Kind, ack_suppressed: bool) -> bool {
        self.event_config(kind)
            .is_some_and(|cfg| cfg.output_size > 0)
            || (!ack_suppressed && self.ack_config.is_some_and(|ack| ack.input_size > 0))
    }

    fn effective_mapping(&self, instance: u16) -> Option<PollConfig> {
        match instance {
            connection::INSTANCE_POLL => match self.instance2.owner? {
                #[cfg(feature = "poll")]
                Instance2Owner::Poll => self.poll_config,
                #[cfg(not(feature = "poll"))]
                Instance2Owner::Poll => None,
                #[cfg(any(feature = "cos", feature = "cyclic"))]
                Instance2Owner::EventCompanion { ack_suppressed } => {
                    let mut map = self.event_config(self.producer_kind?)?;
                    let ack = if ack_suppressed {
                        None
                    } else {
                        self.ack_config
                    };
                    map.input_instance = ack.map_or(0, |a| a.input_instance);
                    map.input_size = ack.map_or(0, |a| a.input_size);
                    Some(map)
                }
            },
            #[cfg(feature = "bit-strobe")]
            connection::INSTANCE_BIT_STROBE => self.strobe_config,
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            connection::INSTANCE_COS_CYCLIC => {
                let mut map = self.event_config(self.producer_kind?)?;
                let ack = if self.producer_ack_suppressed {
                    None
                } else {
                    self.ack_config
                };
                map.output_instance = ack.map_or(0, |a| a.output_instance);
                map.output_size = ack.map_or(0, |a| a.output_size);
                Some(map)
            }
            #[cfg(feature = "multicast-poll")]
            connection::INSTANCE_MULTICAST_POLL => self.multicast_config,
            _ => None,
        }
    }

    pub(crate) fn mapping_for_instance(&self, instance: u16) -> Option<PollConfig> {
        if !self.instance_present(instance) {
            return None;
        }
        self.effective_mapping(instance)
    }

    pub(crate) fn is_poll_owner(&self) -> bool {
        self.instance2.owner == Some(Instance2Owner::Poll)
    }

    pub(crate) fn poll_is_configuring(&self) -> bool {
        self.instance_present(INSTANCE_POLL)
            && self.is_poll_owner()
            && self.instance2.endpoint.connection.state == State::Configuring
    }

    pub(crate) fn update_poll_endpoint(
        &mut self,
        direction: IoDirection,
        instance: u16,
        size: u8,
    ) -> Result<(), CipError> {
        if !self.instance_present(INSTANCE_POLL) {
            return Err(CipError::ObjectDoesNotExist);
        }
        if !self.is_poll_owner() {
            return Err(CipError::AttributeNotSettable);
        }
        if self.instance2.endpoint.connection.state != State::Configuring {
            return Err(CipError::ObjectStateConflict);
        }
        if usize::from(size) > IO_CAP || (size != 0 && instance == 0) {
            return Err(CipError::InvalidAttributeValue);
        }
        #[cfg(feature = "poll")]
        {
            let Some(cfg) = self.poll_config.as_mut() else {
                return Err(CipError::ObjectDoesNotExist);
            };
            match direction {
                IoDirection::Produced => {
                    cfg.input_instance = instance;
                    cfg.input_size = size;
                }
                IoDirection::Consumed => {
                    cfg.output_instance = instance;
                    cfg.output_size = size;
                }
            }
            Ok(())
        }
        #[cfg(not(feature = "poll"))]
        {
            let _ = direction;
            Err(CipError::ObjectDoesNotExist)
        }
    }

    pub(crate) fn allocation_request(
        &mut self,
        data: &[u8],
        now: u64,
        dynamic_parent: bool,
    ) -> Result<(), (u8, u8)> {
        let [choice, allocator] = *data else {
            return Err(length_status(data.len(), 2));
        };
        let allocator = MacId::new(allocator)
            .ok_or((CipError::InvalidParameter.code(), additional_status::NONE))?;
        let companion = self.validate_allocation(choice, allocator, dynamic_parent)?;
        self.commit_allocation(choice, allocator, now, dynamic_parent, companion);
        Ok(())
    }

    fn validate_allocation(
        &self,
        choice: u8,
        allocator: MacId,
        dynamic_parent: bool,
    ) -> Result<bool, (u8, u8)> {
        if self.owner.is_some_and(|owner| owner != allocator) {
            return Err((
                CipError::ObjectStateConflict.code(),
                additional_status::INVALID_ALLOCATION_CHOICE,
            ));
        }
        if choice & SUPPRESS_ACK != 0 && choice & EVENT == 0 {
            return Err((
                CipError::InvalidAttributeValue.code(),
                additional_status::INVALID_PORT,
            ));
        }
        check_choice(choice, self.supported_choices())?;

        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let present_event = self.present() & EVENT;
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let present_event = 0u8;
        if (choice | present_event) & EVENT == EVENT {
            return Err((
                CipError::InvalidAttributeValue.code(),
                additional_status::INVALID_PORT,
            ));
        }

        // Symmetric Poll vs COS/Cyclic Instance 2 conflict rules:
        // - If Poll (0x02) is requested and Instance 2 is occupied by COS/Cyclic companion -> (0x02, 4).
        // - If COS/Cyclic is requested without Poll and needs companion Instance 2 while Instance 2 is occupied -> (0x02, 4).
        // - Input-only COS/Cyclic without ACK consumer (companion == false) is compatible with Poll in both orders.
        if choice & POLL != 0
            && self.instance2.endpoint.is_present()
            && self.instance2.owner != Some(Instance2Owner::Poll)
        {
            return Err((
                CipError::ResourceUnavailable.code(),
                additional_status::COOLDOWN,
            ));
        }

        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let companion = if choice & EVENT != 0 && choice & POLL == 0 {
            let kind = if choice & CHANGE != 0 {
                Kind::ChangeOfState
            } else {
                Kind::Cyclic
            };
            let need = self.event_needs_companion(kind, choice & SUPPRESS_ACK != 0);
            if need && self.instance2.endpoint.is_present() {
                return Err((
                    CipError::ResourceUnavailable.code(),
                    additional_status::COOLDOWN,
                ));
            }
            need
        } else {
            false
        };
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let companion = false;

        if choice & self.allocation() & !SUPPRESS_ACK != 0
            || (choice & EXPLICIT != 0 && self.explicit_available())
        {
            return Err((
                CipError::AlreadyInRequestedMode.code(),
                additional_status::INVALID_RELEASE_CHOICE,
            ));
        }
        if choice & EXPLICIT == 0
            && !self.explicit_available()
            && !dynamic_parent
            && !self.dynamic_parent
        {
            return Err((
                CipError::InvalidAttributeValue.code(),
                additional_status::INVALID_PORT,
            ));
        }
        Ok(companion)
    }

    fn commit_allocation(
        &mut self,
        choice: u8,
        allocator: MacId,
        now: u64,
        dynamic_parent: bool,
        companion: bool,
    ) {
        self.owner = Some(allocator);
        if choice & EXPLICIT != 0 {
            self.explicit = Endpoint::new(DEFAULT_EPR_MS, connection::WTA_AUTO_DELETE);
            self.explicit.state = State::Established;
            self.explicit.arm(now, true);
            self.dynamic_parent = false;
        } else if !self.explicit_available() && dynamic_parent {
            self.dynamic_parent = true;
        }

        if choice & POLL != 0 {
            self.instance2
                .allocate(Instance2Owner::Poll, connection::TRANSPORT_EXPLICIT_SERVER);
        }

        #[cfg(feature = "bit-strobe")]
        if choice & BIT_STROBE != 0 {
            self.strobe.allocate(connection::TRANSPORT_EXPLICIT_SERVER);
        }

        #[cfg(feature = "multicast-poll")]
        if choice & MULTICAST_POLL != 0 {
            self.multicast
                .allocate(connection::TRANSPORT_EXPLICIT_SERVER);
            self.multicast_io.reset();
        }

        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if choice & EVENT != 0 {
            let cos = choice & CHANGE != 0;
            let ack_suppressed = choice & SUPPRESS_ACK != 0;
            self.producer_kind = Some(if cos {
                Kind::ChangeOfState
            } else {
                Kind::Cyclic
            });
            self.producer_ack_suppressed = ack_suppressed;
            let class = if ack_suppressed {
                TRIGGER_CLASS_0
            } else {
                TRIGGER_CLASS_3
            };
            self.producer_ep.allocate(if cos {
                TRIGGER_EVENT_COS_BIT | class
            } else {
                class
            });
            if choice & POLL == 0 && companion {
                self.instance2.allocate(
                    Instance2Owner::EventCompanion { ack_suppressed },
                    TRIGGER_EVENT_BASE_MASK | class,
                );
            }
        }
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let _ = companion;
    }

    pub(crate) fn release_request(&mut self, data: &[u8]) -> Result<(), (u8, u8)> {
        let [choice] = *data else {
            return Err(length_status(data.len(), 1));
        };
        check_choice(choice, self.supported_choices() & !SUPPRESS_ACK)?;
        if choice & !self.present() != 0 {
            return Err((
                CipError::AlreadyInRequestedMode.code(),
                additional_status::INVALID_RELEASE_CHOICE,
            ));
        }
        if choice & EXPLICIT != 0 {
            self.explicit = Endpoint::new(DEFAULT_EPR_MS, connection::WTA_AUTO_DELETE);
        }
        if choice & POLL != 0 && self.instance2.owner == Some(Instance2Owner::Poll) {
            self.instance2.reset();
        }
        #[cfg(feature = "bit-strobe")]
        if choice & BIT_STROBE != 0 {
            self.strobe = IoEndpoint::new();
        }
        #[cfg(feature = "multicast-poll")]
        if choice & MULTICAST_POLL != 0 {
            self.multicast = IoEndpoint::new();
            self.multicast_io.reset();
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if self
            .producer_kind
            .is_some_and(|kind| choice & kind as u8 != 0)
        {
            self.producer_ep = IoEndpoint::new();
            self.producer.reset();
            self.producer_kind = None;
            self.producer_ack_suppressed = false;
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

    /// Delete one Connection Object instance (Vol. 3 Ed. 1.16, tables 3-8.8/3-8.9).
    pub(crate) fn delete_instance(&mut self, instance: u16) -> Result<(), CipError> {
        if !self.instance_present(instance) {
            return Err(CipError::ObjectDoesNotExist);
        }
        match instance {
            connection::INSTANCE_EXPLICIT => {
                self.explicit = Endpoint::new(DEFAULT_EPR_MS, connection::WTA_AUTO_DELETE);
            }
            connection::INSTANCE_POLL => {
                self.instance2.reset();
                #[cfg(any(feature = "cos", feature = "cyclic"))]
                if !self.producer_ep.is_present() {
                    self.producer_kind = None;
                    self.producer_ack_suppressed = false;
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
                    self.producer_ack_suppressed = false;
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

    fn has_established_io(&self) -> bool {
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

    fn has_any_io_present(&self) -> bool {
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
        let any_io = self.has_any_io_present();
        if !self.has_established_io()
            && self.explicit.state != State::Established
            && !(self.dynamic_parent && any_io)
        {
            self.reset();
        }
    }

    pub(crate) fn touch_explicit(&mut self, now: u64) {
        if self.explicit_available() {
            self.explicit.state = State::Established;
            self.explicit.arm(now, false);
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

    pub(crate) fn on_time(&mut self, now: u64) {
        if self.owner.is_none() {
            return;
        }
        self.instance2.expire(now);
        #[cfg(feature = "bit-strobe")]
        self.strobe.connection.expire_io(now);
        #[cfg(feature = "multicast-poll")]
        {
            self.multicast.connection.expire_io(now);
            if !self.multicast.is_established() {
                self.multicast_io.reset();
            }
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        {
            self.producer_ep.connection.expire_io(now);
            if !self.producer_ep.is_present() && !self.has_event_companion() {
                self.producer_kind = None;
                self.producer_ack_suppressed = false;
            }
        }
        if self
            .explicit
            .next_deadline()
            .is_some_and(|deadline| now >= deadline)
        {
            if self.explicit.action == connection::WTA_DEFERRED_DELETE && self.has_established_io()
            {
                self.explicit.state = State::Deferred;
                self.explicit.deadline = None;
            } else {
                self.explicit = Endpoint::new(DEFAULT_EPR_MS, connection::WTA_AUTO_DELETE);
            }
        }
        self.reap();
    }

    pub(crate) fn io_bindings(&self) -> Bindings {
        let mut bindings = Bindings::default();
        if self.instance2.endpoint.is_established()
            && let Some(map) = self.effective_mapping(connection::INSTANCE_POLL)
        {
            bindings.poll = Some(assembly_pair(map));
        }
        #[cfg(feature = "bit-strobe")]
        if self.strobe.is_established()
            && let Some(map) = self.strobe_config
        {
            bindings.bit_strobe = Some(assembly_pair(map));
        }
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if self.producer_ep.is_established()
            && let Some(kind) = self.producer_kind
            && let Some(map) = self.effective_mapping(connection::INSTANCE_COS_CYCLIC)
        {
            let pair = Some(assembly_pair(map));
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
            bindings.multicast = Some(assembly_pair(map));
        }
        bindings
    }

    pub(crate) fn record_io(&mut self, kind: Kind, run: bool) {
        if run {
            self.run_bits |= kind as u8;
        } else {
            self.run_bits &= !(kind as u8);
        }
    }

    pub(crate) fn has_established_connection(&self) -> bool {
        self.explicit.state == State::Established || self.has_established_io()
    }

    pub(crate) fn has_io_timed_out(&self) -> bool {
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

    pub(crate) fn io_status(&self) -> (bool, u16) {
        let owned = self.owner.is_some();
        if self.has_io_timed_out() {
            return (owned, identity_status::EXT_IO_FAULT);
        }
        let mut active = 0u8;
        for (kind, binding) in self.io_bindings().entries() {
            if binding.is_some() {
                active |= kind as u8;
            }
        }
        (
            owned,
            if active == 0 {
                identity_status::EXT_NO_IO
            } else if active & self.run_bits != 0 {
                identity_status::EXT_IO_RUN
            } else {
                identity_status::EXT_IO_IDLE
            },
        )
    }

    #[cfg(feature = "ucmm")]
    pub(crate) fn multicast_consumed_id(&self) -> Option<u16> {
        #[cfg(feature = "multicast-poll")]
        {
            (self.multicast.is_present() && self.multicast.consumed_id != can_id::UNASSIGNED)
                .then_some(self.multicast.consumed_id)
        }
        #[cfg(not(feature = "multicast-poll"))]
        {
            None
        }
    }

    pub(crate) fn synchronize_io(
        &mut self,
        local: MacId,
        now: u64,
        dict: &mut impl ObjectDictionary,
    ) {
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        {
            let production = if self.producer_ep.is_established()
                && let Some(kind) = self.producer_kind
                && let Some(mapping) = self.effective_mapping(connection::INSTANCE_COS_CYCLIC)
            {
                Some(crate::cos_cyclic::Production {
                    kind,
                    mapping,
                    epr: self.producer_ep.connection.rate,
                    pit: self.producer_ep.pit,
                    ack_suppressed: self.producer_ack_suppressed,
                })
            } else {
                None
            };
            self.producer.update(production, local, now, dict);
        }
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let _ = (local, now, dict);
    }

    pub(crate) fn producer_frame(&self) -> Option<&CanFrame> {
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        {
            self.producer.pending_tx()
        }
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        {
            None
        }
    }

    pub(crate) fn producer_generation(&self) -> u32 {
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        {
            self.producer.generation()
        }
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        {
            0
        }
    }

    pub(crate) fn producer_sent(
        &mut self,
        outcome: TxOutcome,
        now: u64,
        dict: &mut impl ObjectDictionary,
    ) {
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        {
            let active = self
                .producer_ep
                .is_established()
                .then_some(self.producer_kind)
                .flatten();
            let run = self.producer.completion_run();
            self.producer.tx_result(outcome, now);
            if outcome == TxOutcome::Sent
                && let (Some(kind), Some(run)) = (active, run)
            {
                self.record_io(kind, run);
                if run {
                    dict.io_data_received();
                }
            }
        }
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let _ = (outcome, now, dict);
    }

    pub(crate) fn next_io_continuation(&mut self, sent_id: u16, local: MacId) -> Option<CanFrame> {
        #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
        if sent_id == (can_id::GROUP1_POLL_BASE | u16::from(local.get()))
            && self.instance2.endpoint.is_established()
        {
            return self.instance2.io.next_response(sent_id);
        }
        #[cfg(feature = "multicast-poll")]
        if sent_id == (can_id::GROUP1_MULTICAST_BASE | u16::from(local.get()))
            && self.multicast.is_established()
        {
            return self.multicast_io.next_response(sent_id);
        }
        let _ = (sent_id, local);
        None
    }

    /// Consumes a COS/Cyclic ACK frame if it matches `0x402 | (mac << 3)`.
    pub(crate) fn consume_ack(
        &mut self,
        local: MacId,
        frame: &CanFrame,
        now: u64,
        dict: &mut impl ObjectDictionary,
    ) -> bool {
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        if self.owner.is_some() && self.producer.consume_ack(local, frame, dict) {
            if self.producer_ep.is_established() && !self.producer_ack_suppressed {
                self.producer_ep.connection.arm(now, false);
            }
            return true;
        }
        let _ = (local, frame, now, dict);
        false
    }

    /// Handles incoming Poll (`0x405`), Bit-Strobe (`0x400 | (owner << 3)`), and
    /// Multicast Poll (`consumed_id`) I/O frames.
    /// Returns `None` if the frame is not an active I/O command.
    pub(crate) fn receive_io(
        &mut self,
        local: MacId,
        frame: &CanFrame,
        now: u64,
        busy: bool,
        dict: &mut impl ObjectDictionary,
    ) -> Option<Result<Option<CanFrame>, devicenet_core::ReceiveBusy>> {
        let owner = self.owner?;

        #[cfg(any(feature = "poll", feature = "cos", feature = "cyclic"))]
        if frame.id()
            == (can_id::GROUP2_POLL_CMD_BASE | (u16::from(local.get()) << can_id::MAC_SHIFT))
            && self.instance2.endpoint.is_established()
            && let Some(mapping) = self.effective_mapping(connection::INSTANCE_POLL)
        {
            if busy {
                return Some(Err(devicenet_core::ReceiveBusy));
            }
            let reply = self.instance2.io.receive(
                frame,
                mapping,
                dict,
                can_id::GROUP1_POLL_BASE | u16::from(local.get()),
            );
            let event = self.instance2.io.event();
            if reply.is_some() {
                self.instance2.endpoint.connection.arm(now, false);
            }
            if let Some(run) = event {
                self.record_io(Kind::Poll, run);
            }
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            let suppressed = matches!(
                self.instance2.owner,
                Some(Instance2Owner::EventCompanion {
                    ack_suppressed: true
                })
            );
            #[cfg(not(any(feature = "cos", feature = "cyclic")))]
            let suppressed = false;
            return Some(Ok(if suppressed { None } else { reply }));
        }

        #[cfg(feature = "bit-strobe")]
        if frame.id() == (can_id::GROUP2_BASE | (u16::from(owner.get()) << can_id::MAC_SHIFT))
            && self.strobe.is_established()
            && let Some(config) = self.strobe_config
        {
            let payload = match frame.data() {
                [] => None,
                bytes => match <[u8; can_id::MAX_DLC]>::try_from(bytes) {
                    Ok(arr) => Some(arr),
                    Err(_) => return Some(Ok(None)),
                },
            };
            if busy {
                return Some(Err(devicenet_core::ReceiveBusy));
            }
            self.strobe.connection.arm(now, false);
            let reply =
                crate::predefined_commands::strobe_response(dict, config, local, payload.as_ref());
            self.record_io(Kind::BitStrobe, payload.is_some());
            return Some(Ok(reply));
        }

        #[cfg(feature = "multicast-poll")]
        if frame.id() & MULTICAST_ID_MATCH_MASK == MULTICAST_GROUP2_MSG1_BASE
            && self.multicast.is_established()
            && frame.id() == self.multicast.consumed_id
            && let Some(config) = self.multicast_config
        {
            if busy {
                return Some(Err(devicenet_core::ReceiveBusy));
            }
            let reply = self.multicast_io.receive(
                frame,
                config,
                dict,
                can_id::GROUP1_MULTICAST_BASE | u16::from(local.get()),
            );
            let event = self.multicast_io.event();
            if reply.is_some() {
                self.multicast.connection.arm(now, false);
            }
            if let Some(run) = event {
                self.record_io(Kind::MulticastPoll, run);
            }
            return Some(Ok(reply));
        }

        let _ = (owner, local, frame, now, busy, dict);
        None
    }

    pub(crate) fn object_error(&self, req: Request<'_>) -> u8 {
        if req.path.class != class_id::CONNECTION
            || req.service != SET
            || req.path.attribute != Some(ATTR_EXPECTED_PACKET_RATE)
        {
            return OBJ_ERR_NONE;
        }
        let [lo, hi] = *req.data else {
            return OBJ_ERR_NONE;
        };
        let rate = u16::from_le_bytes([lo, hi]);
        #[cfg(feature = "multicast-poll")]
        if req.path.instance == connection::INSTANCE_MULTICAST_POLL
            && self.multicast.is_present()
            && self.multicast.consumed_id == can_id::UNASSIGNED
        {
            return OBJ_ERR_MULTICAST_NO_CID;
        }
        if let Some(ep) = self.endpoint_ref(req.path.instance)
            && ep.is_present()
            && rate != 0
            && rate < ep.pit
        {
            return OBJ_ERR_PIT_EXCEEDS_EPR;
        }
        OBJ_ERR_NONE
    }

    pub(crate) fn dispatch(
        &mut self,
        mac: MacId,
        exp_cap: u16,
        req: Request<'_>,
        out: &mut [u8],
        now: u64,
    ) -> Result<usize, CipError> {
        if req.path.instance == connection::INSTANCE_EXPLICIT {
            return self.dispatch_explicit_instance(mac, exp_cap, req, out, now);
        }
        if !self.instance_present(req.path.instance) {
            return Err(CipError::ObjectDoesNotExist);
        }
        let mapping = self
            .effective_mapping(req.path.instance)
            .ok_or(CipError::ObjectDoesNotExist)?;
        let op = AttrService::from_code(req.service)?;
        let attr = req.path.attribute.ok_or(CipError::NotEnoughData)?;
        match op {
            AttrService::Get => {
                if !req.data.is_empty() {
                    return Err(CipError::TooMuchData);
                }
                self.get_io_attr(req.path.instance, mapping, mac, attr, out)
            }
            AttrService::Set => {
                if self.object_error(req) != OBJ_ERR_NONE {
                    return Err(CipError::InvalidAttributeValue);
                }
                self.set_io_attr(req.path.instance, mapping, attr, req.data, out, now)
            }
        }
    }

    fn dispatch_explicit_instance(
        &mut self,
        mac: MacId,
        exp_cap: u16,
        req: Request<'_>,
        out: &mut [u8],
        now: u64,
    ) -> Result<usize, CipError> {
        if !self.explicit_available() {
            return Err(CipError::ObjectDoesNotExist);
        }
        let op = AttrService::from_code(req.service)?;
        let attr = req.path.attribute.ok_or(CipError::NotEnoughData)?;
        match op {
            AttrService::Get => {
                if !req.data.is_empty() {
                    return Err(CipError::TooMuchData);
                }
                let explicit_port =
                    can_id::GROUP2_BASE | (u16::from(mac.get()) << can_id::MAC_SHIFT);
                match attr {
                    attr::connection::STATE => emit(out, &[self.explicit.state as u8]),
                    attr::connection::INSTANCE_TYPE => emit(out, &[connection::TYPE_EXPLICIT]),
                    attr::connection::TRANSPORT_CLASS_TRIGGER => {
                        emit(out, &[connection::TRANSPORT_EXPLICIT_SERVER])
                    }
                    attr::connection::PRODUCED_CONN_ID => emit(
                        out,
                        &(explicit_port | can_id::GROUP2_MSG_EXPLICIT_RSP).to_le_bytes(),
                    ),
                    attr::connection::CONSUMED_CONN_ID => emit(
                        out,
                        &(explicit_port | can_id::GROUP2_MSG_EXPLICIT_REQ).to_le_bytes(),
                    ),
                    attr::connection::INITIAL_COMM_CHAR => {
                        emit(out, &[connection::INIT_COMM_GROUP2])
                    }
                    attr::connection::PRODUCED_CONN_SIZE | attr::connection::CONSUMED_CONN_SIZE => {
                        emit(out, &exp_cap.to_le_bytes())
                    }
                    attr::connection::EXPECTED_PACKET_RATE => {
                        emit(out, &self.explicit.rate.to_le_bytes())
                    }
                    attr::connection::WATCHDOG_TIMEOUT_ACTION => emit(out, &[self.explicit.action]),
                    attr::connection::PRODUCED_CONN_PATH_LEN
                    | attr::connection::CONSUMED_CONN_PATH_LEN
                    | attr::connection::PRODUCED_INHIBIT_TIME => emit(out, &0u16.to_le_bytes()),
                    attr::connection::PRODUCED_CONN_PATH | attr::connection::CONSUMED_CONN_PATH => {
                        Ok(0)
                    }
                    _ => Err(CipError::AttributeNotSupported),
                }
            }
            AttrService::Set => match attr {
                ATTR_EXPECTED_PACKET_RATE => {
                    let [lo, hi] = *req.data else {
                        return Err(length_error(req.data.len(), 2));
                    };
                    let n = emit(out, req.data)?;
                    self.explicit.rate = u16::from_le_bytes([lo, hi]);
                    self.touch_explicit(now);
                    Ok(n)
                }
                ATTR_WATCHDOG_TIMEOUT_ACTION => {
                    let [action] = *req.data else {
                        return Err(length_error(req.data.len(), 1));
                    };
                    if !matches!(
                        action,
                        connection::WTA_AUTO_DELETE | connection::WTA_DEFERRED_DELETE
                    ) {
                        return Err(CipError::InvalidAttributeValue);
                    }
                    self.explicit.action = action;
                    Ok(0)
                }
                attr::connection::STATE..=attr::connection::CONSUMED_CONN_SIZE
                | attr::connection::PRODUCED_CONN_PATH_LEN
                    ..=attr::connection::PRODUCED_INHIBIT_TIME => {
                    Err(CipError::AttributeNotSettable)
                }
                _ => Err(CipError::AttributeNotSupported),
            },
        }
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

    fn get_io_attr(
        &self,
        instance: u16,
        mapping: PollConfig,
        mac: MacId,
        attr: u16,
        out: &mut [u8],
    ) -> Result<usize, CipError> {
        let endpoint = self
            .endpoint_ref(instance)
            .ok_or(CipError::ObjectDoesNotExist)?;
        let local = u16::from(mac.get());
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let inst2_suppressed = matches!(
            self.instance2.owner,
            Some(Instance2Owner::EventCompanion {
                ack_suppressed: true
            })
        );
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let inst2_suppressed = false;
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let inst4_suppressed = self.producer_ack_suppressed;
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let inst4_suppressed = false;

        match attr {
            attr::connection::STATE => emit(out, &[endpoint.connection.state as u8]),
            attr::connection::INSTANCE_TYPE => emit(out, &[connection::TYPE_IO]),
            attr::connection::TRANSPORT_CLASS_TRIGGER => emit(out, &[endpoint.trigger]),
            attr::connection::PRODUCED_CONN_ID => {
                let id = match instance {
                    connection::INSTANCE_POLL if inst2_suppressed => can_id::UNASSIGNED,
                    connection::INSTANCE_POLL => can_id::GROUP1_POLL_BASE | local,
                    connection::INSTANCE_BIT_STROBE => can_id::GROUP1_BIT_STROBE_BASE | local,
                    connection::INSTANCE_COS_CYCLIC => can_id::GROUP1_COS_CYCLIC_BASE | local,
                    _ => can_id::GROUP1_MULTICAST_BASE | local,
                };
                emit(out, &id.to_le_bytes())
            }
            attr::connection::CONSUMED_CONN_ID => {
                let id = match instance {
                    connection::INSTANCE_POLL => {
                        can_id::GROUP2_POLL_CMD_BASE | (local << can_id::MAC_SHIFT)
                    }
                    connection::INSTANCE_BIT_STROBE => {
                        can_id::GROUP2_BASE
                            | (u16::from(self.owner.ok_or(CipError::ObjectStateConflict)?.get())
                                << can_id::MAC_SHIFT)
                    }
                    connection::INSTANCE_COS_CYCLIC if inst4_suppressed => can_id::UNASSIGNED,
                    connection::INSTANCE_COS_CYCLIC => {
                        can_id::GROUP2_COS_ACK_BASE | (local << can_id::MAC_SHIFT)
                    }
                    _ => endpoint.consumed_id,
                };
                emit(out, &id.to_le_bytes())
            }
            attr::connection::INITIAL_COMM_CHAR => emit(
                out,
                &[match instance {
                    connection::INSTANCE_POLL if inst2_suppressed => connection::INIT_COMM_EVENT,
                    connection::INSTANCE_BIT_STROBE => connection::INIT_COMM_BIT_STROBE,
                    connection::INSTANCE_COS_CYCLIC if inst4_suppressed => {
                        connection::INIT_COMM_POLL
                    }
                    _ => connection::INIT_COMM_PREDEF_IO,
                }],
            ),
            attr::connection::PRODUCED_CONN_SIZE => {
                emit(out, &u16::from(mapping.input_size).to_le_bytes())
            }
            attr::connection::CONSUMED_CONN_SIZE => {
                let size = if instance == connection::INSTANCE_BIT_STROBE {
                    MAX_BIT_STROBE_INPUT_BYTES
                } else {
                    mapping.output_size
                };
                emit(out, &u16::from(size).to_le_bytes())
            }
            ATTR_EXPECTED_PACKET_RATE => emit(out, &endpoint.connection.rate.to_le_bytes()),
            ATTR_WATCHDOG_TIMEOUT_ACTION => emit(out, &[endpoint.connection.action]),
            attr::connection::PRODUCED_CONN_PATH_LEN..=attr::connection::CONSUMED_CONN_PATH => {
                Self::get_io_path_attr(instance, mapping, attr, inst4_suppressed, out)
            }
            ATTR_PRODUCTION_INHIBIT_TIME => emit(out, &endpoint.pit.to_le_bytes()),
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    fn get_io_path_attr(
        instance: u16,
        mapping: PollConfig,
        attr: u16,
        inst4_suppressed: bool,
        out: &mut [u8],
    ) -> Result<usize, CipError> {
        let mut buf = [0u8; can_id::MAX_DLC];
        let producing = attr <= attr::connection::PRODUCED_CONN_PATH;
        let target_inst = if producing {
            mapping.input_instance
        } else {
            mapping.output_instance
        };
        let path: &[u8] = if !producing && instance == connection::INSTANCE_COS_CYCLIC {
            if inst4_suppressed {
                &[]
            } else {
                &ACK_HANDLER_PATH
            }
        } else if target_inst == 0 {
            &[]
        } else {
            let len = encode_padded_epath(
                class_id::ASSEMBLY,
                target_inst,
                Some(attr::assembly::DATA),
                &mut buf,
            )?;
            buf.get(..len).ok_or(CipError::ReplyDataTooLarge)?
        };
        if attr & 1 == 0 {
            emit(out, path)
        } else {
            let len = u16::try_from(path.len()).map_err(|_| CipError::ReplyDataTooLarge)?;
            emit(out, &len.to_le_bytes())
        }
    }

    fn set_io_attr(
        &mut self,
        instance: u16,
        _mapping: PollConfig,
        attr: u16,
        data: &[u8],
        out: &mut [u8],
        now: u64,
    ) -> Result<usize, CipError> {
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let inst4_suppressed =
            instance == connection::INSTANCE_COS_CYCLIC && self.producer_ack_suppressed;
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let inst4_suppressed = false;

        let endpoint = self
            .endpoint_mut(instance)
            .ok_or(CipError::ObjectDoesNotExist)?;
        match attr {
            #[cfg(feature = "multicast-poll")]
            attr::connection::CONSUMED_CONN_ID
                if instance == connection::INSTANCE_MULTICAST_POLL =>
            {
                let id = read_u16(data)?;
                if id & !MULTICAST_ID_MASK != MULTICAST_GROUP2_MSG1_BASE {
                    return Err(CipError::InvalidAttributeValue);
                }
                endpoint.consumed_id = id;
                self.multicast_io.reset();
                Ok(0)
            }
            ATTR_EXPECTED_PACKET_RATE => {
                let rate = read_u16(data)?;
                let n = emit(out, data)?;
                let first = endpoint.connection.state == State::Configuring;
                endpoint.connection.rate = rate;
                if first {
                    endpoint.connection.state = State::Established;
                }
                if !inst4_suppressed {
                    endpoint.connection.arm(now, first);
                }
                Ok(n)
            }
            ATTR_WATCHDOG_TIMEOUT_ACTION => {
                let [action] = *data else {
                    return Err(length_error(data.len(), 1));
                };
                if action > WTA_MAX_ACTION {
                    return Err(CipError::InvalidAttributeValue);
                }
                endpoint.connection.action = action;
                Ok(0)
            }
            ATTR_PRODUCTION_INHIBIT_TIME => {
                let pit = read_u16(data)?;
                if endpoint.connection.rate != 0 && pit > endpoint.connection.rate {
                    return Err(CipError::InvalidAttributeValue);
                }
                let n = emit(out, data)?;
                endpoint.pit = pit;
                Ok(n)
            }
            attr::connection::STATE..=ATTR_EXPECTED_PACKET_RATE
            | ATTR_WATCHDOG_TIMEOUT_ACTION..=ATTR_PRODUCTION_INHIBIT_TIME => {
                Err(CipError::AttributeNotSettable)
            }
            _ => Err(CipError::AttributeNotSupported),
        }
    }
}

fn check_choice(choice: u8, supported: u8) -> Result<(), (u8, u8)> {
    if choice == 0 {
        Err((
            CipError::InvalidAttributeValue.code(),
            additional_status::INVALID_PORT,
        ))
    } else if choice & !supported != 0 {
        Err((
            CipError::ResourceUnavailable.code(),
            additional_status::ALREADY_ALLOCATED,
        ))
    } else {
        Ok(())
    }
}

fn read_u16(data: &[u8]) -> Result<u16, CipError> {
    let bytes = data.try_into().map_err(|_| length_error(data.len(), 2))?;
    Ok(u16::from_le_bytes(bytes))
}

fn length_status(actual: usize, expected: usize) -> (u8, u8) {
    if actual < expected {
        (CipError::NotEnoughData.code(), additional_status::NONE)
    } else {
        (CipError::TooMuchData.code(), additional_status::NONE)
    }
}

fn length_error(actual: usize, expected: usize) -> CipError {
    if actual < expected {
        CipError::NotEnoughData
    } else {
        CipError::TooMuchData
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devicenet_core::ObjectPath;

    #[cfg(feature = "poll")]
    const OWNER: u8 = 1;
    const LOCAL: u8 = 2;
    const EXP_CAP: u16 = 64;
    #[cfg(feature = "poll")]
    const MAP: PollConfig = PollConfig {
        input_instance: 2,
        output_instance: 7,
        input_size: 3,
        output_size: 1,
    };

    #[cfg(feature = "poll")]
    struct Fixture {
        set: PredefinedSet<16>,
    }

    #[cfg(feature = "poll")]
    impl Fixture {
        fn new() -> Self {
            let mut set = PredefinedSet::new();
            set.configure(Kind::Poll, MAP).unwrap();
            #[cfg(feature = "bit-strobe")]
            set.configure(Kind::BitStrobe, MAP).unwrap();
            #[cfg(feature = "multicast-poll")]
            set.configure(Kind::MulticastPoll, MAP).unwrap();
            #[cfg(feature = "cos")]
            set.configure(Kind::ChangeOfState, MAP).unwrap();
            #[cfg(feature = "cyclic")]
            set.configure(Kind::Cyclic, MAP).unwrap();
            Self { set }
        }

        fn allocate(&mut self, choice: u8, now: u64) -> Result<(), (u8, u8)> {
            self.set.allocation_request(&[choice, OWNER], now, false)
        }

        fn release(&mut self, choice: u8) -> Result<(), (u8, u8)> {
            self.set.release_request(&[choice])
        }

        fn access(
            &mut self,
            service: u8,
            instance: u16,
            attribute: u16,
            value: &[u8],
            out: &mut [u8],
            now: u64,
        ) -> Result<usize, CipError> {
            let req = Request {
                service,
                path: ObjectPath {
                    class: 5,
                    instance,
                    attribute: Some(attribute),
                },
                data: value,
            };
            self.set
                .dispatch(MacId::new(LOCAL).unwrap(), EXP_CAP, req, out, now)
        }

        fn read(&mut self, instance: u16, attribute: u16, expected: &[u8]) {
            let mut reply = [0; 16];
            let len = self
                .access(GET, instance, attribute, &[], &mut reply, 0)
                .unwrap();
            assert_eq!(
                &reply[..len],
                expected,
                "instance {instance}, attribute {attribute}"
            );
        }

        fn set_epr(&mut self, instance: u16, rate: u16, now: u64) {
            let value = rate.to_le_bytes();
            let mut reply = [0; 2];
            assert_eq!(
                self.access(SET, instance, 9, &value, &mut reply, now),
                Ok(2)
            );
            assert_eq!(reply, value);
        }
    }

    // DeviceNet Vol. 3 Ed. 1.16 §§3-5.2, 3-5.4.
    #[test]
    fn allocation_and_release_are_atomic() {
        let mut set = PredefinedSet::<16>::new();
        assert_eq!(set.allocation_request(&[3, 4], 0, false), Err((0x02, 2)));
        assert_eq!(set.allocation_request(&[0, 4], 0, false), Err((0x09, 2)));
        assert_eq!(
            set.allocation_request(&[1, 64], 0, false),
            Err((0x20, 0xff))
        );
        assert_eq!(set.owner(), None);
        set.allocation_request(&[1, 4], 18, false).unwrap();
        assert_eq!(set.allocation_request(&[1, 5], 19, false), Err((0x0c, 1)));
        assert_eq!(set.allocation_request(&[1, 4], 20, false), Err((0x0b, 2)));
        assert_eq!(set.release_request(&[3]), Err((0x02, 2)));
        assert_eq!(set.next_deadline(), Some(10_018));
        assert_eq!(set.owner(), MacId::new(4));
        set.release_request(&[1]).unwrap();
        assert_eq!(set.release_request(&[1]), Err((0x0b, 2)));
        assert_eq!(set.next_deadline(), None);
    }

    // CIP Vol. 1 Ed. 3.37 §§3-4.5.9, 3-4.6.2; DeviceNet Vol. 3 Ed. 1.16 table 3-8.7.
    #[test]
    fn zero_epr_disables_watchdog_and_new_allocation_restores_defaults() {
        let mut set = PredefinedSet::<16>::new();
        let mac = MacId::new(LOCAL).unwrap();
        let path = ObjectPath {
            class: 5,
            instance: 1,
            attribute: Some(9),
        };
        let mut reply = [0; 2];
        set.allocation_request(&[1, 1], 10, false).unwrap();
        set.touch_explicit(200);
        assert_eq!(set.next_deadline(), Some(10_200));
        for (rate, deadline) in [(0u16, None), (50, Some(700))] {
            let value = rate.to_le_bytes();
            let write = Request {
                service: SET,
                path,
                data: &value,
            };
            assert_eq!(
                set.dispatch(mac, EXP_CAP, write, &mut reply, 500).unwrap(),
                2
            );
            assert_eq!(reply, value);
            assert_eq!(set.next_deadline(), deadline);
        }
        set.on_time(699);
        assert_eq!(set.allocation(), 1);
        set.on_time(700);
        assert_eq!(set.allocation(), 0);
        set.allocation_request(&[1, 9], 701, false).unwrap();
        assert_eq!(set.next_deadline(), Some(10_701));
        let read = Request {
            service: GET,
            path,
            data: &[],
        };
        assert_eq!(
            set.dispatch(mac, EXP_CAP, read, &mut reply, 701).unwrap(),
            2
        );
        assert_eq!(u16::from_le_bytes(reply), DEFAULT_EPR_MS);
    }

    // CIP Vol. 1 Ed. 3.37 §§3-4.5.9, 3-4.5.12; Vol. 3 Ed. 1.16 table 3-8.7.
    #[test]
    fn rejected_writes_preserve_the_established_connection() {
        let mac = MacId::new(LOCAL).unwrap();
        let mut set = PredefinedSet::<16>::new();
        set.allocation_request(&[1, 7], 100, false).unwrap();
        let mut write = Request {
            service: SET,
            path: ObjectPath {
                class: 5,
                instance: 1,
                attribute: Some(9),
            },
            data: &[0, 0],
        };
        assert_eq!(
            set.dispatch(mac, EXP_CAP, write, &mut [], 400),
            Err(CipError::ReplyDataTooLarge)
        );
        assert_eq!(set.next_deadline(), Some(10_100));
        write.data = &[3];
        assert_eq!(
            set.dispatch(mac, EXP_CAP, write, &mut [], 400),
            Err(CipError::NotEnoughData)
        );
        write.path.attribute = Some(12);
        assert_eq!(set.dispatch(mac, EXP_CAP, write, &mut [], 400), Ok(0));
        write.data = &[2];
        assert_eq!(
            set.dispatch(mac, EXP_CAP, write, &mut [], 400),
            Err(CipError::InvalidAttributeValue)
        );
        let mut value = [0];
        let read = Request {
            service: GET,
            path: write.path,
            data: &[],
        };
        assert_eq!(set.dispatch(mac, EXP_CAP, read, &mut value, 400), Ok(1));
        assert_eq!(value, [3]);
        set.on_time(10_100);
        assert_eq!(
            set.dispatch(mac, EXP_CAP, read, &mut value, 10_100),
            Err(CipError::ObjectDoesNotExist)
        );
    }

    #[cfg(feature = "poll")]
    #[test]
    fn poll_allocation_establishment_timeout_and_reallocation() {
        let mut f = Fixture::new();
        assert_eq!(f.allocate(2, 0), Err((0x09, 2)));
        f.allocate(3, 100).unwrap();
        assert_eq!(f.set.allocation(), 3);
        assert!(!f.set.instance2.endpoint.is_established());
        f.set_epr(2, 100, 200);
        assert!(f.set.instance2.endpoint.is_established());
        assert_eq!(f.set.next_deadline(), Some(10_100));
        f.set.instance2.endpoint.connection.arm(220, false);
        f.set.on_time(619);
        assert!(f.set.instance2.endpoint.is_established());
        f.set.on_time(620);
        assert!(!f.set.instance2.endpoint.is_established());
        assert_eq!(f.set.allocation(), EXPLICIT);
        assert_eq!(
            f.set.allocation_request(&[2, 2], 621, false),
            Err((0x0c, 1))
        );
        f.allocate(2, 622).unwrap();
        f.set_epr(2, 0, 625);
        f.release(1).unwrap();
        assert!(!f.set.explicit_available());
        assert!(f.set.instance2.endpoint.is_established());
        assert_eq!(f.set.next_deadline(), None);
        assert_eq!(f.set.owner(), MacId::new(OWNER));
        f.release(2).unwrap();
        assert_eq!(f.set.owner(), None);
        f.allocate(3, 702).unwrap();
        f.read(2, 16, &[0x20, 4, 0x24, 7, 0x30, 3]);
    }

    #[cfg(feature = "poll")]
    #[test]
    fn deferred_explicit_reopens_on_activity_and_expires_with_last_child() {
        let mut f = Fixture::new();
        f.allocate(3, 0).unwrap();
        f.set_epr(2, 0, 10);
        f.access(SET, 1, 12, &[3], &mut [], 10).unwrap();
        f.set.on_time(10_000);
        assert_eq!(f.set.allocation(), POLL);
        assert!(f.set.explicit_available());
        f.set.touch_explicit(10_001);
        assert_eq!(f.set.allocation(), EXPLICIT | POLL);
        f.set.on_time(20_001);
        f.release(POLL).unwrap();
        assert!(!f.set.explicit_available());
    }

    #[cfg(all(
        feature = "poll",
        feature = "bit-strobe",
        feature = "multicast-poll",
        feature = "cos",
        feature = "cyclic"
    ))]
    mod full_predefined_tests {
        use super::*;

        #[test]
        fn deleting_one_cos_instance_leaves_its_established_peer_owned_and_usable() {
            for (deleted, remaining) in [(2, 4), (4, 2)] {
                let mut f = Fixture::new();
                f.allocate(0x11, 0).unwrap();
                f.set_epr(2, 0, 1);
                f.set_epr(4, 0, 1);
                f.set.delete_instance(1).unwrap();
                assert_eq!(f.set.owner(), MacId::new(OWNER));
                f.set.delete_instance(deleted).unwrap();
                assert!(f.set.mapping_for_instance(deleted).is_none());
                assert!(f.set.mapping_for_instance(remaining).is_some());
                assert_eq!(
                    f.set.delete_instance(deleted),
                    Err(CipError::ObjectDoesNotExist)
                );
                assert_eq!(f.set.owner(), MacId::new(OWNER));
                f.set.delete_instance(remaining).unwrap();
                assert_eq!(f.set.owner(), None);
                assert_eq!(f.set.allocation(), 0);
            }
        }

        #[test]
        fn deleting_individual_poll_strobe_and_multicast_instances_preserves_the_others() {
            let mut f = Fixture::new();
            f.allocate(0x0f, 0).unwrap();
            for (instance, mask) in [(5, 7), (2, 5), (3, 1), (1, 0)] {
                f.set.delete_instance(instance).unwrap();
                assert_eq!(f.set.allocation(), mask);
                assert_eq!(
                    f.set.delete_instance(instance),
                    Err(CipError::ObjectDoesNotExist)
                );
            }
            assert_eq!(
                f.set.delete_instance(u16::MAX),
                Err(CipError::ObjectDoesNotExist)
            );
        }

        #[cfg(feature = "ucmm")]
        #[test]
        fn deleting_the_final_dynamic_parents_child_releases_predefined_ownership() {
            let mut f = Fixture::new();
            f.set.allocation_request(&[0x0c, OWNER], 0, true).unwrap();
            f.set.delete_instance(3).unwrap();
            assert_eq!(f.set.owner(), MacId::new(OWNER));
            assert_eq!(f.set.allocation(), 8);
            f.set.delete_instance(5).unwrap();
            assert_eq!(f.set.owner(), None);
            assert_eq!(f.set.allocation(), 0);
        }

        #[test]
        fn mixed_allocations_preserve_owner_and_validate_all_choices_before_committing() {
            let mut f = Fixture::new();
            assert_eq!(f.allocate(0x0c, 0), Err((0x09, 2)));
            assert_eq!(f.allocate(0x31, 0), Err((0x09, 2)));
            assert_eq!(f.allocate(0x41, 0), Err((0x09, 2)));
            assert_eq!(f.set.owner(), None);
            f.allocate(0x0d, 0).unwrap();
            assert_eq!(f.set.allocation(), 0x0d);
            assert_eq!(
                f.set.allocation_request(&[0x10, 3], 0, false),
                Err((0x0c, 1))
            );
            assert_eq!(f.allocate(0x0a, 0), Err((0x0b, 2)));
            assert_eq!(f.release(0x0a), Err((0x0b, 2)));
            assert_eq!(f.set.allocation(), 0x0d);
            f.release(0x0c).unwrap();
            assert_eq!(f.set.allocation(), 1);
            f.release(1).unwrap();
            assert_eq!(f.set.owner(), None);
        }

        #[test]
        fn configured_ack_images_use_separate_directions_and_survive_release() {
            let mut f = Fixture::new();
            let ack = PollConfig {
                input_instance: 0x0109,
                input_size: 9,
                output_instance: 18,
                output_size: 13,
            };
            f.set.configure_ack(ack).unwrap();
            f.allocate(0x11, 0).unwrap();
            assert_eq!(f.set.configure_ack(ack), Err(CipError::ObjectStateConflict));
            f.read(2, 7, &[9, 0]);
            f.read(2, 8, &[MAP.output_size, 0]);
            f.read(2, 13, &[8, 0]);
            f.read(2, 14, &[0x20, 4, 0x25, 0, 9, 1, 0x30, 3]);
            f.read(4, 7, &[MAP.input_size, 0]);
            f.read(4, 8, &[13, 0]);
            f.read(4, 15, &[4, 0]);
            f.read(4, 16, &[0x20, 0x2b, 0x24, 1]);
            f.set_epr(2, 0, 1);
            f.set_epr(4, 0, 1);
            let bindings = f.set.io_bindings();
            assert_eq!(
                bindings.poll,
                Some((Some(ack.input_instance), Some(MAP.output_instance)))
            );
            assert_eq!(
                bindings.cos,
                Some((Some(MAP.input_instance), Some(ack.output_instance)))
            );
            f.release(0x11).unwrap();
            assert_eq!(f.set.ack_config, Some(ack));
            f.allocate(0x61, 3).unwrap();
            f.read(2, 7, &[0, 0]);
            f.read(2, 13, &[0, 0]);
            f.read(2, 14, &[]);
            f.read(4, 8, &[0, 0]);
            f.read(4, 5, &[0xff, 0xff]);
            f.read(4, 15, &[0, 0]);
            f.read(4, 16, &[]);
            assert_eq!(f.set.mapping_for_instance(4).unwrap().output_instance, 0);
            f.release(0x21).unwrap();
            f.allocate(0x13, 4).unwrap();
            f.read(2, 7, &[MAP.input_size, 0]);
            f.read(4, 8, &[ack.output_size, 0]);
        }

        #[test]
        fn symmetric_poll_and_event_allocation_conflict_and_compatibility() {
            // 1. COS/Cyclic with companion == true conflicts with Poll in BOTH orders with (0x02, 4).
            for (event, suppress) in [
                (Kind::ChangeOfState, 0),
                (Kind::ChangeOfState, SUPPRESS_ACK),
                (Kind::Cyclic, 0),
                (Kind::Cyclic, SUPPRESS_ACK),
            ] {
                let mut f = Fixture::new();
                let bit = event as u8;

                // Order A: Event (with output_size > 0 -> companion == true) first, then Poll.
                f.allocate(EXPLICIT | bit | suppress, 0).unwrap();
                f.read(2, 7, &[0, 0]);
                f.read(4, 7, &[MAP.input_size, 0]);
                assert_eq!(f.allocate(POLL, 0), Err((0x02, 4)));
                f.release(bit).unwrap();

                // Order B: Poll first, then Event (with output_size > 0 -> companion == true).
                f.allocate(POLL, 0).unwrap();
                assert_eq!(f.allocate(bit | suppress, 0), Err((0x02, 4)));
                f.release(POLL).unwrap();

                // Simultaneous Poll | Event in same request succeeds!
                f.allocate(POLL | bit | suppress, 0).unwrap();
                f.read(2, 7, &[MAP.input_size, 0]);
                f.release(EXPLICIT | POLL | bit).unwrap();
                assert_eq!(f.set.owner(), None);
            }

            // 2. COS/Cyclic with companion == false (input-only / no ACK consumer) is
            //    compatible with Poll in BOTH orders!
            let input_only = PollConfig {
                input_instance: 2,
                output_instance: 0,
                input_size: 3,
                output_size: 0,
            };
            for (event, suppress) in [
                (Kind::ChangeOfState, 0),
                (Kind::ChangeOfState, SUPPRESS_ACK),
                (Kind::Cyclic, 0),
                (Kind::Cyclic, SUPPRESS_ACK),
            ] {
                let mut set = PredefinedSet::<16>::new();
                set.configure(Kind::Poll, MAP).unwrap();
                set.configure(event, input_only).unwrap();
                let bit = event as u8;

                // Order A: input-only Event first, then Poll.
                set.allocation_request(&[EXPLICIT | bit | suppress, OWNER], 0, false)
                    .unwrap();
                assert!(!set.instance_present(2));
                assert!(set.instance_present(4));
                set.allocation_request(&[POLL, OWNER], 0, false).unwrap();
                assert!(set.instance_present(2));
                assert_eq!(set.allocation(), EXPLICIT | POLL | bit | suppress);
                set.release_request(&[EXPLICIT | POLL | bit]).unwrap();
                assert_eq!(set.owner(), None);

                // Order B: Poll first, then input-only Event.
                set.allocation_request(&[EXPLICIT | POLL, OWNER], 0, false)
                    .unwrap();
                set.allocation_request(&[bit | suppress, OWNER], 0, false)
                    .unwrap();
                assert_eq!(set.allocation(), EXPLICIT | POLL | bit | suppress);
                set.release_request(&[bit]).unwrap();
                assert_eq!(set.allocation(), EXPLICIT | POLL);
                set.release_request(&[EXPLICIT | POLL]).unwrap();
                assert_eq!(set.owner(), None);
            }
        }

        #[test]
        fn invalid_ack_image_preserves_previous_configuration_and_empty_ack_is_the_default() {
            let mut f = Fixture::new();
            assert_eq!(f.set.ack_config, None);
            f.set.configure_ack(MAP).unwrap();
            for bad in [
                PollConfig {
                    input_size: u8::MAX,
                    ..MAP
                },
                PollConfig {
                    output_instance: 0,
                    ..MAP
                },
            ] {
                assert_eq!(f.set.configure_ack(bad), Err(CipError::InvalidParameter));
                assert_eq!(f.set.ack_config, Some(MAP));
            }
            f.set
                .configure_ack(PollConfig {
                    input_size: 0,
                    output_size: 0,
                    ..MAP
                })
                .unwrap();
            assert_eq!(f.set.ack_config, None);
            f.allocate(0x11, 0).unwrap();
            f.read(2, 7, &[0, 0]);
            f.read(4, 8, &[0, 0]);
            f.read(4, 16, &[0x20, 0x2b, 0x24, 1]);
        }

        #[test]
        fn multicast_requires_a_group_two_message_one_identifier_before_establishment() {
            let mut f = Fixture::new();
            f.allocate(0x0d, 0).unwrap();
            f.read(3, 4, &(0x380u16 | u16::from(LOCAL)).to_le_bytes());
            f.read(3, 5, &(0x400u16 | u16::from(OWNER) << 3).to_le_bytes());
            f.read(3, 6, &[2]);
            f.read(3, 7, &[MAP.input_size, 0]);
            f.read(3, 8, &[8, 0]);
            f.read(5, 1, &[1]);
            f.read(5, 4, &(0x300u16 | u16::from(LOCAL)).to_le_bytes());
            f.read(5, 5, &[0xff, 0xff]);
            assert_eq!(
                f.access(SET, 5, 9, &[50, 0], &mut [0; 2], 1),
                Err(CipError::InvalidAttributeValue)
            );
            let apply = Request {
                service: SET,
                path: ObjectPath {
                    class: 5,
                    instance: 5,
                    attribute: Some(9),
                },
                data: &[50, 0],
            };
            assert_eq!(f.set.object_error(apply), 5);
            f.read(5, 9, &[0, 0]);
            assert_eq!(
                f.access(SET, 5, 5, &[0x0a, 4], &mut [], 1),
                Err(CipError::InvalidAttributeValue)
            );
            assert_eq!(f.access(SET, 5, 5, &[0x19, 4], &mut [], 1), Ok(0));
            f.set_epr(5, 50, 2);
            f.read(5, 1, &[3]);
            assert!(f.set.multicast.is_established());
            assert_eq!(f.access(SET, 5, 5, &[0x21, 4], &mut [], 3), Ok(0));
            f.read(5, 5, &[0x21, 4]);
        }

        #[test]
        fn suppressed_producer_keeps_its_established_state_without_consumer_acknowledgments() {
            let mut f = Fixture::new();
            f.allocate(0x61, 0).unwrap();
            f.set_epr(4, 100, 0);
            f.set.on_time(15_000);
            f.read(4, 1, &[3]);
            assert!(f.set.producer_ep.is_established());
        }

        #[test]
        #[cfg(feature = "ucmm")]
        fn dynamic_parent_releases_only_children_that_have_not_established() {
            let mut f = Fixture::new();
            f.set.allocation_request(&[4, OWNER], 10, true).unwrap();
            assert_eq!(f.set.allocation(), 4);
            assert_eq!(f.set.owner(), MacId::new(OWNER));
            f.set.dynamic_parent_closed();
            assert_eq!(f.set.allocation(), 0);
            assert_eq!(f.set.owner(), None);

            f.set.allocation_request(&[4, OWNER], 20, true).unwrap();
            f.set_epr(3, 100, 20);
            f.set.dynamic_parent_closed();
            assert_eq!(f.set.allocation(), 4);
            assert!(f.set.strobe.is_established());
            f.set.on_time(10_020);
            assert_eq!(f.set.allocation(), 0);
            assert_eq!(f.set.owner(), None);
        }

        #[test]
        fn deferred_explicit_is_deleted_when_the_last_extended_child_times_out() {
            let mut f = Fixture::new();
            f.allocate(5, 0).unwrap();
            f.access(SET, 1, 12, &[3], &mut [], 0).unwrap();
            f.set_epr(3, 3000, 0);
            f.set.on_time(10_000);
            assert!(f.set.explicit_available());
            assert_eq!(f.set.allocation(), 4);
            f.set.on_time(12_000);
            assert!(!f.set.explicit_available());
            assert_eq!(f.set.owner(), None);
        }

        #[test]
        fn timed_out_child_can_be_reallocated_and_returns_to_its_default_attributes() {
            let mut f = Fixture::new();
            f.allocate(5, 0).unwrap();
            f.access(SET, 1, 9, &[0, 0], &mut [0; 2], 0).unwrap();
            f.set_epr(3, 500, 0);
            f.set.on_time(10_000);
            f.read(3, 1, &[4]);
            assert_eq!(f.set.allocation(), 1);
            assert_eq!(f.set.owner(), MacId::new(OWNER));
            f.allocate(4, 10_001).unwrap();
            f.read(3, 1, &[1]);
            f.read(3, 9, &[0, 0]);
            assert_eq!(f.set.allocation(), 5);
            assert_eq!(f.allocate(4, 10_002), Err((0x0b, 2)));
        }

        #[test]
        fn invalid_epr_rolls_back_and_companion_survives_producer_auto_delete() {
            let mut f = Fixture::new();
            f.allocate(0x11, 0).unwrap();
            f.access(SET, 4, 17, &[20, 0], &mut [0; 2], 0).unwrap();
            let invalid = Request {
                service: SET,
                path: ObjectPath {
                    class: 5,
                    instance: 4,
                    attribute: Some(9),
                },
                data: &[10, 0],
            };
            assert_eq!(f.set.object_error(invalid), 17);
            assert_eq!(
                f.access(SET, 4, 9, &[10, 0], &mut [0; 2], 0),
                Err(CipError::InvalidAttributeValue)
            );
            assert!(!f.set.producer_ep.is_established());
            f.access(SET, 4, 12, &[1], &mut [], 0).unwrap();
            f.set_epr(4, 100, 0);
            // CIP Vol. 1 §3-4 / CIP PCTS §4.4 (2.16, 2.20): WTA (0..=2) remains settable in Established.
            assert_eq!(f.access(SET, 4, 12, &[0], &mut [], 0), Ok(0));
            assert_eq!(
                f.access(SET, 4, 12, &[0xff], &mut [], 0),
                Err(CipError::InvalidAttributeValue)
            );
            assert_eq!(f.access(SET, 4, 12, &[1], &mut [], 0), Ok(0));
            f.set_epr(2, 0, 0);
            f.set.on_time(10_000);
            assert_eq!(f.set.owner(), MacId::new(OWNER));
            assert!(!f.set.producer_ep.is_established());
            assert!(f.set.instance2.endpoint.is_established());
            assert!(f.set.mapping_for_instance(2).is_some());
            assert!(f.set.mapping_for_instance(4).is_none());
            assert_eq!(f.set.present(), Kind::ChangeOfState as u8);
            assert_eq!(f.set.allocation(), 0);
            f.release(Kind::ChangeOfState as u8).unwrap();
            assert_eq!(f.set.present(), 0);
            assert!(f.set.mapping_for_instance(2).is_none());
            assert_eq!(f.set.owner(), None);
        }

        #[test]
        fn wta_configuring_guard_pit_le_epr_and_service_first_on_missing_attr() {
            let mut f = Fixture::new();
            f.allocate(0x11, 0).unwrap();
            let mac = MacId::new(LOCAL).unwrap();

            // Reset(0x05) and Apply(0x0D) without attribute must return ServiceNotSupported (0x08).
            for inst in [1u16, 2, 4] {
                for svc in [0x05u8, 0x0d] {
                    let req = Request {
                        service: svc,
                        path: ObjectPath {
                            class: 5,
                            instance: inst,
                            attribute: None,
                        },
                        data: &[],
                    };
                    assert_eq!(
                        f.set.dispatch(mac, 64, req, &mut [], 0),
                        Err(CipError::ServiceNotSupported)
                    );
                }
            }

            // Configuring state with EPR=0 allows setting PIT, then rejects EPR < PIT.
            assert_eq!(
                f.access(SET, 4, 17, &3000u16.to_le_bytes(), &mut [0; 2], 0),
                Ok(2)
            );
            assert_eq!(
                f.access(SET, 4, 9, &100u16.to_le_bytes(), &mut [0; 2], 0),
                Err(CipError::InvalidAttributeValue)
            );
            assert_eq!(
                f.access(SET, 4, 17, &50u16.to_le_bytes(), &mut [0; 2], 0),
                Ok(2)
            );

            // WTA (Attr 12) accepts 0..=2 in Configuring, Established, and TimedOut (CIP PCTS §4.4 2.6/2.16/2.22).
            assert_eq!(f.access(SET, 2, 12, &[1], &mut [], 0), Ok(0));
            f.set_epr(2, 100, 0);
            assert_eq!(f.access(SET, 2, 12, &[0], &mut [], 0), Ok(0));
            assert_eq!(
                f.access(SET, 2, 12, &[3], &mut [], 0),
                Err(CipError::InvalidAttributeValue)
            );
            // TimedOut (action=0) on Instance 4 allows WTA and still enforces PIT <= EPR.
            f.set_epr(1, 0, 0);
            f.access(SET, 4, 12, &[0], &mut [], 0).unwrap();
            f.set_epr(4, 100, 0);
            assert_eq!(
                f.access(SET, 4, 17, &101u16.to_le_bytes(), &mut [0; 2], 0),
                Err(CipError::InvalidAttributeValue)
            );
            f.set.on_time(10_000);
            assert!(f.set.producer_ep.is_timed_out());
            assert_eq!(f.access(SET, 4, 12, &[1], &mut [], 0), Ok(0));
            assert_eq!(
                f.access(SET, 4, 12, &[0xff], &mut [], 0),
                Err(CipError::InvalidAttributeValue)
            );
            assert_eq!(
                f.access(SET, 4, 17, &101u16.to_le_bytes(), &mut [0; 2], 0),
                Err(CipError::InvalidAttributeValue)
            );
        }
    }
}
