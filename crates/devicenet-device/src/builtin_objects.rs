//! Built-in CIP object implementations (`0x01` Identity, `0x02` Message Router,
//! `0x03` `DeviceNet`, `0x05` Connection, `0x2B` Ack Handler) and unified request routing.

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::config::DeviceMode;
use crate::device::DeviceCore;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::device::{ExplicitOrigin, PortReplyAction};
use crate::persistence::{BUS_OFF_INTERRUPT, DEVICENET_BAUD, DEVICENET_MAC, NonvolatileStore};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::predefined::PredefinedSet;
#[cfg(feature = "ucmm")]
use crate::transport::CoreTransport;
use devicenet_core::objects::{dispatch_class_object, read_only, write_value};
#[cfg(feature = "ucmm")]
use devicenet_core::protocol::can_id;
use devicenet_core::protocol::{
    IdentityExtStatus, IdentityStatus, attr, class_id, connection, service,
};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::{AssemblyEndpoint, IoDirection, ObjectPath};
use devicenet_core::{
    BaudRate, CipError, ExplicitError, MacId, NetworkState, ObjectDictionary, Request, ResetKind,
};

const DEVICENET_CLASS_REVISION: u16 = 2;
const MESSAGE_ROUTER_CLASS_REVISION: u16 = 1;
const CONNECTION_CLASS_REVISION: u16 = 1;
const MESSAGE_ROUTER_CLASS_LIST_CAP: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DispatchOrigin {
    Local,
    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    Wire(ExplicitOrigin),
}

enum DeviceNetAction {
    None,
    ChangeMac(MacId),
}

#[derive(Default)]
pub(crate) struct MspStage {
    pub(crate) mac: Option<(MacId, usize)>,
    pub(crate) baud: Option<(BaudRate, usize)>,
    pub(crate) boi: Option<(bool, usize)>,
    pub(crate) boi_accessed: bool,
    pub(crate) clear_bus_off_counter: bool,
    pub(crate) reset: Option<ResetKind>,
    pub(crate) sub_reply_offset: usize,
}

pub(crate) const fn merge_reset(slot: &mut Option<ResetKind>, kind: ResetKind) {
    *slot = Some(match (*slot, kind) {
        (Some(ResetKind::RestoreDefaults), _) | (_, ResetKind::RestoreDefaults) => {
            ResetKind::RestoreDefaults
        }
        _ => ResetKind::PowerCycle,
    });
}

impl<D: ObjectDictionary, S: NonvolatileStore, const IO_CAP: usize> DeviceCore<D, S, IO_CAP> {
    pub(crate) fn dispatch_request(
        &mut self,
        exp_cap: u16,
        request: Request<'_>,
        output: &mut [u8],
        origin: DispatchOrigin,
    ) -> Result<usize, ExplicitError> {
        self.dispatch_request_with_stage(exp_cap, request, output, origin, None)
    }

    pub(crate) fn dispatch_request_with_stage(
        &mut self,
        exp_cap: u16,
        request: Request<'_>,
        output: &mut [u8],
        origin: DispatchOrigin,
        stage: Option<&mut MspStage>,
    ) -> Result<usize, ExplicitError> {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if request.path.class == class_id::ASSEMBLY
            && request.service == service::SET_ATTRIBUTE_SINGLE
            && request.path.attribute == Some(attr::assembly::DATA)
            && self.io_bindings().has_active_output(request.path.instance)
        {
            return Err(CipError::ObjectStateConflict.into());
        }
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let track_io = !(cfg!(feature = "multiple-service-packet")
            && stage.is_none()
            && request.service == service::MULTIPLE_SERVICE_PACKET
            && request.path.class == class_id::MESSAGE_ROUTER
            && request.path.instance == 1);
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let before = track_io.then(|| self.io_bindings());
        #[cfg(feature = "ucmm")]
        let dynamic_was_open = track_io && self.ucmm_is_open();

        let length = self.dispatch_class(exp_cap, request, output, origin, stage)?;

        #[cfg(feature = "ucmm")]
        if track_io && let CoreTransport::Ucmm(u) = &mut self.transport {
            if dynamic_was_open && !u.ucmm.is_open() {
                u.predefined.dynamic_parent_closed();
            } else {
                u.ucmm
                    .reconcile_children(self.now, u.predefined.child_connections());
                if dynamic_was_open && !u.ucmm.is_open() {
                    u.predefined.dynamic_parent_closed();
                }
            }
        }
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if let Some(before) = before {
            self.bindings_changed(before);
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            if request.path.class == class_id::CONNECTION
                && matches!(
                    request.service,
                    service::SET_ATTRIBUTE_SINGLE | service::DELETE
                )
            {
                self.synchronize_io();
            }
        }
        if length > output.len() {
            return Err(CipError::ReplyDataTooLarge.into());
        }
        Ok(length)
    }

    fn dispatch_class(
        &mut self,
        exp_cap: u16,
        request: Request<'_>,
        output: &mut [u8],
        origin: DispatchOrigin,
        stage: Option<&mut MspStage>,
    ) -> Result<usize, ExplicitError> {
        match request.path.class {
            class_id::IDENTITY..=class_id::DEVICENET | class_id::CONNECTION
                if self.application_extends(request) =>
            {
                self.dictionary.dispatch(request, output)
            }
            #[cfg(all(
                any(feature = "cos", feature = "cyclic"),
                any(feature = "group2-only", feature = "ucmm")
            ))]
            class_id::ACK_HANDLER
                if self.has_ack_handler() && self.application_extends(request) =>
            {
                self.dictionary.dispatch(request, output)
            }
            class_id::IDENTITY => self.dispatch_identity(request, output, origin, stage),
            class_id::MESSAGE_ROUTER => self.router_object(exp_cap, request, output, origin),
            class_id::DEVICENET => self.dispatch_devicenet(request, output, origin, stage),
            class_id::CONNECTION => self.connection_object(exp_cap, request, output),
            #[cfg(all(
                any(feature = "cos", feature = "cyclic"),
                any(feature = "group2-only", feature = "ucmm")
            ))]
            class_id::ACK_HANDLER if self.has_ack_handler() => Ok(self
                .transport
                .predefined_mut()
                .ok_or(CipError::ObjectDoesNotExist)?
                .ack_object_dispatch(request, output)?),
            _ => self.dictionary.dispatch(request, output),
        }
    }

    fn dispatch_identity(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
        origin: DispatchOrigin,
        stage: Option<&mut MspStage>,
    ) -> Result<usize, ExplicitError> {
        let status = self.identity_status_word();
        let (len, reset_kind) = self.identity.dispatch_with_reset(
            request,
            output,
            status,
            self.dictionary.product_name(),
        )?;
        if let Some(kind) = reset_kind {
            if let Some(stage) = stage {
                merge_reset(&mut stage.reset, kind);
            } else {
                match origin {
                    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
                    DispatchOrigin::Wire(port_origin) => {
                        self.pending_reply_actions.merge_from(
                            port_origin,
                            PortReplyAction {
                                reset: Some(kind),
                                pending_mac: None,
                            },
                        );
                    }
                    DispatchOrigin::Local => self.reset_with_core(kind)?,
                }
            }
            return Ok(0);
        }
        Ok(len)
    }

    fn dispatch_devicenet(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
        origin: DispatchOrigin,
        mut stage: Option<&mut MspStage>,
    ) -> Result<usize, ExplicitError> {
        let (len, action) = self.device_object(request, output, stage.as_deref_mut())?;
        if let DeviceNetAction::ChangeMac(new_mac) = action {
            if let Some(stage) = stage {
                if stage.reset.is_none() {
                    stage.mac = Some((new_mac, stage.sub_reply_offset));
                }
            } else {
                match origin {
                    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
                    DispatchOrigin::Wire(port_origin) => {
                        self.pending_reply_actions.merge_from(
                            port_origin,
                            PortReplyAction {
                                reset: None,
                                pending_mac: Some(new_mac),
                            },
                        );
                    }
                    DispatchOrigin::Local => self.apply_mac_change_core(new_mac),
                }
            }
        }
        Ok(len)
    }

    const fn builtin_instance_exists(&self, class: u16, instance: u16) -> bool {
        if instance == 0 {
            return true;
        }
        match class {
            class_id::IDENTITY
            | class_id::MESSAGE_ROUTER
            | class_id::DEVICENET
            | class_id::ACK_HANDLER => instance == 1,
            class_id::CONNECTION => match instance {
                connection::INSTANCE_EXPLICIT..=connection::INSTANCE_MULTICAST_POLL => {
                    self.predefined_instance_present(instance)
                }
                devicenet_core::UCMM_INSTANCE => self.transport.dynamic_open(),
                _ => false,
            },
            _ => false,
        }
    }

    fn application_extends(&self, request: Request<'_>) -> bool {
        let path = request.path;
        if !self.builtin_instance_exists(path.class, path.instance) {
            return false;
        }
        let access = matches!(
            request.service,
            service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE
        );
        let connection_attribute = access
            && matches!(
                path.attribute,
                None | Some(
                    attr::connection::STATE..=attr::connection::EXPECTED_PACKET_RATE
                        | attr::connection::WATCHDOG_TIMEOUT_ACTION
                            ..=attr::connection::PRODUCED_INHIBIT_TIME
                )
            );
        let standard = match (path.class, path.instance) {
            (
                class_id::CONNECTION,
                connection::INSTANCE_EXPLICIT..=connection::INSTANCE_MULTICAST_POLL
                | devicenet_core::UCMM_INSTANCE,
            ) => request.service == service::DELETE || connection_attribute,
            (class_id::IDENTITY, 1)
                if matches!(
                    request.service,
                    service::GET_ATTRIBUTES_ALL | service::RESET
                ) =>
            {
                true
            }
            (class_id::MESSAGE_ROUTER, 1)
                if request.service == service::MULTIPLE_SERVICE_PACKET =>
            {
                true
            }
            (class_id::DEVICENET, 1)
                if matches!(
                    request.service,
                    service::ALLOCATE_MASTER_SLAVE | service::RELEASE_MASTER_SLAVE
                ) =>
            {
                true
            }
            _ if !access => false,
            (
                class_id::IDENTITY
                | class_id::MESSAGE_ROUTER
                | class_id::DEVICENET
                | class_id::CONNECTION
                | class_id::ACK_HANDLER,
                0,
            ) => {
                matches!(
                    path.attribute,
                    Some(attr::CLASS_REVISION..=attr::CLASS_NUM_INSTANCES)
                )
            }
            (class_id::IDENTITY, 1) => matches!(
                path.attribute,
                Some(attr::identity::VENDOR_ID..=attr::identity::PRODUCT_NAME)
            ),
            (class_id::MESSAGE_ROUTER, 1) => matches!(
                path.attribute,
                Some(attr::message_router::OBJECT_LIST | attr::message_router::NUMBER_AVAILABLE)
            ),
            (class_id::DEVICENET, 1) => matches!(
                path.attribute,
                Some(attr::devicenet::MAC_ID..=attr::devicenet::BAUD_SWITCH_VALUE)
            ),
            (class_id::ACK_HANDLER, 1) => matches!(
                path.attribute,
                Some(
                    attr::ack_handler::ACK_TIMER
                        | attr::ack_handler::RETRY_LIMIT
                        | attr::ack_handler::COS_PRODUCING_CONN_INST
                        | attr::ack_handler::DATA_WITH_ACK_PATH_LIST_SIZE
                        | attr::ack_handler::DATA_WITH_ACK_PATH_LIST
                )
            ),
            _ => false,
        };
        !standard && self.dictionary.claims_extension(path, request.service)
    }

    pub(crate) fn identity_status_word(&self) -> IdentityStatus {
        let switch_mismatch = self.switches.mac.mismatch || self.switches.baud.mismatch;
        let mut status = self
            .dictionary
            .identity_status()
            .intersection(IdentityStatus::APPLICATION_MASK);
        if switch_mismatch {
            // Vol. 3 Ed. 1.16 §5-4.2.1/.2, Vol. 1 Ed. 3.37 §5A-2.3.1.5: live switch mismatch is Minor Recoverable Fault (Bit 8).
            status |= IdentityStatus::MINOR_RECOVERABLE_FAULT;
        }
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let (owned, io_extended) = self
            .transport
            .predefined()
            .map_or((false, IdentityExtStatus::NoIo), PredefinedSet::io_status);
        #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
        let (owned, io_extended) = (false, IdentityExtStatus::NoIo);

        if owned {
            status |= IdentityStatus::OWNED;
        }
        let major_fault = status.intersects(
            IdentityStatus::MAJOR_RECOVERABLE_FAULT | IdentityStatus::MAJOR_UNRECOVERABLE_FAULT,
        );
        let extended = if major_fault || self.state() == NetworkState::CommunicationFault {
            IdentityExtStatus::MajorFault
        } else if self.state() == NetworkState::Online {
            io_extended
        } else {
            IdentityExtStatus::SelfTesting
        };
        if self.state() == NetworkState::CommunicationFault {
            status |= IdentityStatus::MAJOR_RECOVERABLE_FAULT;
        }
        status.with_extended(extended)
    }

    fn router_object(
        &mut self,
        exp_cap: u16,
        request: Request<'_>,
        output: &mut [u8],
        origin: DispatchOrigin,
    ) -> Result<usize, ExplicitError> {
        if request.path.instance > 1 {
            return Err(CipError::ObjectDoesNotExist.into());
        }
        if request.path.instance == 0 {
            return Ok(dispatch_class_object(
                MESSAGE_ROUTER_CLASS_REVISION,
                1,
                1,
                request,
                output,
            )?);
        }
        // CIP Vol. 1 Ed. 3.37 §5A-3 Table 5A-3.3, Appendix A-4.10:
        // Message Router Instance 1 supports Get_Attribute_Single (0x0E) and, when enabled,
        // Multiple_Service_Packet (0x0A).
        #[cfg(feature = "multiple-service-packet")]
        if request.service == service::MULTIPLE_SERVICE_PACKET {
            return self.multiple_service_packet(exp_cap, request, output, origin);
        }
        #[cfg(not(feature = "multiple-service-packet"))]
        let _ = (exp_cap, origin);
        if request.service != service::GET_ATTRIBUTE_SINGLE {
            return Err(CipError::ServiceNotSupported.into());
        }
        match request.path.attribute {
            Some(attr::message_router::OBJECT_LIST) => {
                read_only(request)?;
                Ok(self.write_object_list(output)?)
            }
            Some(attr::message_router::NUMBER_AVAILABLE) => {
                read_only(request)?;
                Ok(write_value(output, &self.capacity().to_le_bytes())?)
            }
            _ => Err(CipError::AttributeNotSupported.into()),
        }
    }

    fn write_object_list(&self, output: &mut [u8]) -> Result<usize, CipError> {
        let mut classes = [0u16; MESSAGE_ROUTER_CLASS_LIST_CAP];
        let mut unique = 0usize;
        let mut overflow = false;
        let mut push_unique = |cls: u16| {
            if classes.get(..unique).is_some_and(|s| s.contains(&cls)) {
                return;
            }
            if let Some(slot) = classes.get_mut(unique) {
                *slot = cls;
                unique += 1;
            } else {
                overflow = true;
            }
        };
        for cls in [
            class_id::IDENTITY,
            class_id::MESSAGE_ROUTER,
            class_id::DEVICENET,
            class_id::CONNECTION,
        ] {
            push_unique(cls);
        }
        if self.has_ack_handler() {
            push_unique(class_id::ACK_HANDLER);
        }
        self.dictionary.for_each_class_id(&mut push_unique);
        if overflow {
            return Err(CipError::ReplyDataTooLarge);
        }

        let active = classes
            .get_mut(..unique)
            .ok_or(CipError::ReplyDataTooLarge)?;
        insertion_sort_u16(active);

        let total_bytes = 2 + unique * 2;
        let dest = output
            .get_mut(..total_bytes)
            .ok_or(CipError::ReplyDataTooLarge)?;
        let (count_slot, body) = dest
            .split_at_mut_checked(2)
            .ok_or(CipError::ReplyDataTooLarge)?;
        let Ok(unique_u16) = u16::try_from(unique) else {
            return Err(CipError::ReplyDataTooLarge);
        };
        count_slot.copy_from_slice(&unique_u16.to_le_bytes());
        let mut out_iter = body.as_chunks_mut::<2>().0.iter_mut();
        for &cls in active.iter() {
            if let Some(chunk) = out_iter.next() {
                *chunk = cls.to_le_bytes();
            }
        }
        Ok(total_bytes)
    }

    fn device_object(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
        stage: Option<&mut MspStage>,
    ) -> Result<(usize, DeviceNetAction), CipError> {
        if request.path.instance > 1 {
            return Err(CipError::ObjectDoesNotExist);
        }
        if request.path.instance == 0 {
            return Ok((
                dispatch_class_object(DEVICENET_CLASS_REVISION, 1, 1, request, output)?,
                DeviceNetAction::None,
            ));
        }
        if !matches!(
            request.service,
            service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE
        ) {
            return Err(CipError::ServiceNotSupported);
        }
        if request.path == BUS_OFF_INTERRUPT {
            return self.device_object_boi(request, output, stage);
        }
        match request.path.attribute {
            Some(attr::devicenet::MAC_ID) => {
                self.device_object_mac(request, output, stage.as_deref())
            }
            Some(attr::devicenet::BAUD_RATE) => self.device_object_baud(request, output, stage),
            Some(attr::devicenet::BUS_OFF_COUNTER) => {
                if request.service == service::SET_ATTRIBUTE_SINGLE {
                    let _ = decode_usint(request.data)?;
                    if let Some(s) = stage {
                        s.clear_bus_off_counter = true;
                    } else {
                        self.bus_off_counter = 0;
                    }
                    return Ok((0, DeviceNetAction::None));
                }
                read_only(request)?;
                let count = if stage.is_some_and(|s| s.clear_bus_off_counter) {
                    0
                } else {
                    self.bus_off_counter
                };
                Ok((write_value(output, &[count])?, DeviceNetAction::None))
            }
            Some(attr::devicenet::ALLOCATION_INFO) => {
                read_only(request)?;
                Ok((
                    write_value(output, &self.allocation_information())?,
                    DeviceNetAction::None,
                ))
            }
            Some(attr::devicenet::MAC_SWITCH_CHANGED) => {
                read_only(request)?;
                Ok((
                    write_value(output, &[u8::from(self.switches.mac.changed)])?,
                    DeviceNetAction::None,
                ))
            }
            Some(attr::devicenet::BAUD_SWITCH_CHANGED) => {
                read_only(request)?;
                Ok((
                    write_value(output, &[u8::from(self.switches.baud.changed)])?,
                    DeviceNetAction::None,
                ))
            }
            Some(attr::devicenet::MAC_SWITCH_VALUE) => {
                read_only(request)?;
                Ok((
                    write_value(output, &[self.switches.mac.live_value])?,
                    DeviceNetAction::None,
                ))
            }
            Some(attr::devicenet::BAUD_SWITCH_VALUE) => {
                read_only(request)?;
                Ok((
                    write_value(output, &[self.switches.baud.live_value])?,
                    DeviceNetAction::None,
                ))
            }
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    fn device_object_boi(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
        mut stage: Option<&mut MspStage>,
    ) -> Result<(usize, DeviceNetAction), CipError> {
        if let Some(s) = stage.as_deref_mut() {
            s.boi_accessed = true;
        } else {
            self.boi_accessed = true;
        }
        if request.service == service::SET_ATTRIBUTE_SINGLE {
            let value = match request.data {
                [] => return Err(CipError::NotEnoughData),
                [value @ 0..=1] => *value,
                [_] => return Err(CipError::InvalidAttributeValue),
                _ => return Err(CipError::TooMuchData),
            };
            if self.store.is_none() {
                return Err(CipError::AttributeNotSettable);
            }
            if let Some(s) = stage {
                s.boi = Some((value == 1, s.sub_reply_offset));
            } else if let Some(store) = &mut self.store {
                store.save(BUS_OFF_INTERRUPT, &[value])?;
                self.restart_on_bus_off = value == 1;
            }
            return Ok((0, DeviceNetAction::None));
        }
        read_only(request)?;
        let boi = stage
            .and_then(|s| s.boi.map(|(b, _)| b))
            .unwrap_or(self.restart_on_bus_off);
        Ok((
            write_value(output, &[u8::from(boi)])?,
            DeviceNetAction::None,
        ))
    }

    fn device_object_mac(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
        stage: Option<&MspStage>,
    ) -> Result<(usize, DeviceNetAction), CipError> {
        if request.service == service::SET_ATTRIBUTE_SINGLE {
            if !self.switches.mac.mode.is_software() {
                return Err(CipError::AttributeNotSettable);
            }
            let raw = decode_usint(request.data)?;
            let new_mac = MacId::new(raw).ok_or(CipError::InvalidAttributeValue)?;
            if stage.is_none()
                && let Some(store) = &mut self.store
            {
                store.save(DEVICENET_MAC, &[new_mac.get()])?;
            }
            return Ok((0, DeviceNetAction::ChangeMac(new_mac)));
        }
        read_only(request)?;
        Ok((
            write_value(output, &[self.mac.get()])?,
            DeviceNetAction::None,
        ))
    }

    fn device_object_baud(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
        stage: Option<&mut MspStage>,
    ) -> Result<(usize, DeviceNetAction), CipError> {
        if request.service == service::SET_ATTRIBUTE_SINGLE {
            if !self.switches.baud.mode.is_software() {
                return Err(CipError::AttributeNotSettable);
            }
            let raw = decode_usint(request.data)?;
            let new_baud = BaudRate::from_u8(raw).ok_or(CipError::InvalidAttributeValue)?;
            if let Some(s) = stage {
                s.baud = Some((new_baud, s.sub_reply_offset));
            } else {
                if let Some(store) = &mut self.store {
                    store.save(DEVICENET_BAUD, &[new_baud.as_u8()])?;
                }
                self.configured_baud_rate = new_baud;
            }
            return Ok((0, DeviceNetAction::None));
        }
        read_only(request)?;
        let baud = stage
            .and_then(|s| s.baud.map(|(b, _)| b))
            .unwrap_or(self.configured_baud_rate);
        Ok((write_value(output, &[baud.as_u8()])?, DeviceNetAction::None))
    }

    fn connection_object(
        &mut self,
        exp_cap: u16,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        if request.path.instance == 0 {
            return Ok(dispatch_class_object(
                CONNECTION_CLASS_REVISION,
                self.connection_max_instance(),
                self.connection_instance_count(),
                request,
                output,
            )?);
        }

        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if (connection::INSTANCE_EXPLICIT..=connection::INSTANCE_MULTICAST_POLL)
            .contains(&request.path.instance)
            && self.mode() != DeviceMode::Local
        {
            return self.dispatch_predefined_connection(exp_cap, request, output);
        }

        #[cfg(feature = "ucmm")]
        if let CoreTransport::Ucmm(u) = &mut self.transport
            && request.path.instance == devicenet_core::UCMM_INSTANCE
        {
            return Ok(u
                .ucmm
                .object(self.mac, exp_cap, request, output, self.now)?);
        }

        #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
        let _ = exp_cap;
        Err(CipError::ObjectDoesNotExist.into())
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn dispatch_predefined_connection(
        &mut self,
        exp_cap: u16,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        if request.service == service::DELETE {
            if !request.data.is_empty() {
                return Err(CipError::TooMuchData.into());
            }
            self.transport
                .predefined_mut()
                .ok_or(CipError::ObjectDoesNotExist)?
                .delete_instance(request.path.instance)?;
            return Ok(0);
        }
        #[cfg(feature = "ucmm")]
        if request.path.instance == connection::INSTANCE_MULTICAST_POLL
            && self.predefined_instance_present(connection::INSTANCE_MULTICAST_POLL)
            && request.path.attribute == Some(attr::connection::CONSUMED_CONN_ID)
            && request.service == service::SET_ATTRIBUTE_SINGLE
            && request.data
                == can_id::Group2Message::MulticastPollCommand
                    .can_id(self.mac)
                    .raw()
                    .to_le_bytes()
            && matches!(&self.transport, CoreTransport::Ucmm(u) if u.ucmm.dynamic_group2_in_use())
        {
            return Err(CipError::ResourceUnavailable.into());
        }
        if request.path.instance == connection::INSTANCE_POLL
            && request.service == service::SET_ATTRIBUTE_SINGLE
            && matches!(
                request.path.attribute,
                Some(attr::connection::PRODUCED_CONN_PATH | attr::connection::CONSUMED_CONN_PATH)
            )
            && self.dictionary.supports_io_path_config()
        {
            return Ok(self.set_poll_connection_path(request)?);
        }
        let now = self.now;
        let mac = self.mac;
        let dict = &mut self.dictionary;
        self.transport
            .predefined_mut()
            .ok_or(CipError::ObjectDoesNotExist)?
            .dispatch(mac, exp_cap, request, output, now, dict)
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn set_poll_connection_path(&mut self, request: Request<'_>) -> Result<usize, CipError> {
        let predefined = self
            .transport
            .predefined()
            .ok_or(CipError::ObjectDoesNotExist)?;
        if !predefined.instance_present(connection::INSTANCE_POLL) {
            return Err(CipError::ObjectDoesNotExist);
        }
        if !predefined.is_poll_owner() {
            return Err(CipError::AttributeNotSettable);
        }
        if !predefined.poll_is_configuring() {
            return Err(CipError::ObjectStateConflict);
        }
        let instance = parse_assembly_epath(request.data)?;
        let direction = if request.path.attribute == Some(attr::connection::PRODUCED_CONN_PATH) {
            IoDirection::Produced
        } else {
            IoDirection::Consumed
        };
        let size = self
            .dictionary
            .resolve_io_assembly_size(instance, direction)?;
        if size > IO_CAP {
            return Err(CipError::InvalidAttributeValue);
        }
        let Ok(size_u16) = u16::try_from(size) else {
            return Err(CipError::InvalidAttributeValue);
        };
        let endpoint = AssemblyEndpoint::new(instance, size_u16);
        self.transport
            .predefined_mut()
            .ok_or(CipError::ObjectDoesNotExist)?
            .update_poll_endpoint(direction, endpoint)?;
        Ok(0)
    }
}

const fn decode_usint(data: &[u8]) -> Result<u8, CipError> {
    match data {
        [] => Err(CipError::NotEnoughData),
        [value] => Ok(*value),
        _ => Err(CipError::TooMuchData),
    }
}

/// Tiny in-place insertion sort avoiding `core::slice::sort` (~3.1 KiB on Cortex-M4F).
fn insertion_sort_u16(slice: &mut [u16]) {
    for i in 1..slice.len() {
        let Some(&key) = slice.get(i) else {
            break;
        };
        let mut j = i;
        while let Some(prev_idx) = j.checked_sub(1) {
            let Some(&prev) = slice.get(prev_idx) else {
                break;
            };
            if prev <= key {
                break;
            }
            if let Some(dst) = slice.get_mut(j) {
                *dst = prev;
            }
            j = prev_idx;
        }
        if let Some(dst) = slice.get_mut(j) {
            *dst = key;
        }
    }
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const fn parse_assembly_epath(data: &[u8]) -> Result<u16, CipError> {
    let path = match ObjectPath::decode_padded_epath(data) {
        Ok(path) => path,
        Err(CipError::PathSegmentError) => return Err(CipError::InvalidAttributeValue),
        Err(err) => return Err(err),
    };
    if path.class != class_id::ASSEMBLY
        || path.instance == 0
        || !matches!(path.attribute, None | Some(attr::assembly::DATA))
    {
        return Err(CipError::InvalidAttributeValue);
    }
    Ok(path.instance)
}
