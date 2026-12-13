//! Explicit messaging port framing, UCMM management, zero-copy reply encoding, and allocation
//! routing (`DeviceNet` Vol. 3 Ed. 1.16 §§2-7, 2-9.3, 3-5, 3-14).

use crate::builtin_objects::DispatchOrigin;
use crate::device::{Device, DeviceCore, ExplicitOrigin};
use crate::exp_cap_u16;
use crate::persistence::NonvolatileStore;
use crate::predefined::AllocationParent;
#[cfg(all(feature = "ucmm", feature = "multicast-poll"))]
use crate::predefined::PredefinedSet;
#[cfg(feature = "ucmm")]
use crate::transport::CoreTransport;
use crate::transport::ExplicitPortState;
use devicenet_core::FragmentRx;
use devicenet_core::protocol::{
    additional_status, alloc_status, can_id, class_id, fragment, service,
};
#[cfg(feature = "ucmm")]
use devicenet_core::protocol::{connection, ucmm_status};
use devicenet_core::{
    CanFrame, CanId, CipError, ExplicitError, ExplicitRoute, MacId, MessageBodyFormat,
    ObjectDictionary, ObjectPath, ReceiveBusy, Request, TxOutcome,
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum ExplicitPort {
    #[cfg(feature = "group2-only")]
    Unconnected,
    Predefined,
    #[cfg(feature = "ucmm")]
    Dynamic(MessageBodyFormat),
}

impl ExplicitPort {
    const fn body_format(self) -> MessageBodyFormat {
        match self {
            #[cfg(feature = "group2-only")]
            Self::Unconnected => MessageBodyFormat::EightEight,
            Self::Predefined => MessageBodyFormat::EightEight,
            #[cfg(feature = "ucmm")]
            Self::Dynamic(format) => format,
        }
    }

    const fn is_unconnected(self) -> bool {
        match self {
            #[cfg(feature = "group2-only")]
            Self::Unconnected => true,
            Self::Predefined => false,
            #[cfg(feature = "ucmm")]
            Self::Dynamic(_) => false,
        }
    }

    #[cfg_attr(
        not(feature = "group2-only"),
        expect(
            clippy::unnecessary_wraps,
            reason = "returns None for ExplicitPort::Unconnected when group2-only feature is enabled"
        )
    )]
    const fn origin(self) -> Option<ExplicitOrigin> {
        match self {
            #[cfg(feature = "group2-only")]
            Self::Unconnected => None,
            Self::Predefined => Some(ExplicitOrigin::Predefined),
            #[cfg(feature = "ucmm")]
            Self::Dynamic(_) => Some(ExplicitOrigin::Ucmm),
        }
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const IO_CAP: usize> DeviceCore<D, S, IO_CAP> {
    #[cfg(feature = "multiple-service-packet")]
    #[cfg_attr(
        not(feature = "ucmm"),
        expect(
            clippy::unused_self,
            reason = "reads self.transport when ucmm feature is enabled"
        )
    )]
    pub(crate) fn explicit_port_for_origin(&self, origin: ExplicitOrigin) -> ExplicitPort {
        match origin {
            ExplicitOrigin::Predefined => ExplicitPort::Predefined,
            #[cfg(feature = "ucmm")]
            ExplicitOrigin::Ucmm => {
                let format = if let CoreTransport::Ucmm(u) = &self.transport {
                    u.ucmm.body_format().unwrap_or_default()
                } else {
                    MessageBodyFormat::default()
                };
                ExplicitPort::Dynamic(format)
            }
        }
    }

    #[cfg(feature = "ucmm")]
    pub(crate) fn reconcile_ucmm_children(&mut self) {
        if let CoreTransport::Ucmm(u) = &mut self.transport {
            let was_open = u.ucmm.is_open();
            u.ucmm
                .reconcile_children(self.now, u.predefined.child_connections());
            if was_open && !u.ucmm.is_open() {
                u.predefined.dynamic_parent_closed();
            }
        }
    }

    fn touch_explicit_port(&mut self, port: ExplicitPort) {
        let now = self.now;
        match port {
            #[cfg(feature = "group2-only")]
            ExplicitPort::Unconnected => {}
            ExplicitPort::Predefined => {
                if let Some(predefined) = self.transport.predefined_mut() {
                    predefined.touch_explicit(now);
                }
            }
            #[cfg(feature = "ucmm")]
            ExplicitPort::Dynamic(_) => {
                if let CoreTransport::Ucmm(u) = &mut self.transport {
                    u.ucmm.touch(now);
                }
            }
        }
    }

    fn queue_unconnected_reply(
        &mut self,
        id: CanId,
        header: u8,
        svc: u8,
        mut bytes: [u8; can_id::MAX_DLC],
        result: Result<usize, ExplicitError>,
    ) {
        let [b0, b1, b2, b3, ..] = &mut bytes;
        *b0 = header;
        let len = match result {
            Ok(count) => {
                *b1 = svc | service::REPLY_BIT;
                2usize.saturating_add(count)
            }
            Err(err) => {
                let (general, additional) = err.codes();
                *b1 = service::ERROR_RESPONSE;
                *b2 = general;
                *b3 = additional;
                4
            }
        };
        self.reply = bytes
            .get(..len)
            .and_then(|slice| CanFrame::new(id, slice).ok());
    }

    fn explicit_service(
        &mut self,
        exp_cap: u16,
        port: ExplicitPort,
        svc: u8,
        body: &[u8],
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let unconnected = port.is_unconnected();
        if unconnected
            && !matches!(
                svc,
                service::ALLOCATE_MASTER_SLAVE | service::RELEASE_MASTER_SLAVE
            )
        {
            return Err(CipError::ResourceUnavailable
                .with_additional(alloc_status::G2O_UNSUPPORTED_SERVICE)); // Volume 3 Ed. 1.16 §3-14
        }
        let Some((class, instance, arguments)) = port.body_format().decode_path(body) else {
            return Err(CipError::NotEnoughData.into());
        };
        if (class, instance) == (class_id::DEVICENET, 1)
            && matches!(
                svc,
                service::ALLOCATE_MASTER_SLAVE | service::RELEASE_MASTER_SLAVE
            )
        {
            let before = self.io_bindings();
            let result = self.allocation_service(port, svc, arguments, output);
            self.bindings_changed(before);
            #[cfg(feature = "ucmm")]
            self.reconcile_ucmm_children();
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            self.synchronize_io();
            return result;
        }
        if unconnected {
            return Err(CipError::ResourceUnavailable
                .with_additional(alloc_status::G2O_UNSUPPORTED_SERVICE));
        }
        let (attribute, data) = match svc {
            service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE => {
                let (attribute, data) = arguments.split_first().ok_or(CipError::NotEnoughData)?;
                (Some(u16::from(*attribute)), data)
            }
            _ => (None, arguments),
        };
        let request = Request {
            service: svc,
            path: ObjectPath {
                class,
                instance,
                attribute,
            },
            data,
        };
        let origin = port
            .origin()
            .map_or(DispatchOrigin::Local, DispatchOrigin::Wire);
        self.dispatch_request(exp_cap, request, output, origin)
    }

    pub(crate) fn allocation_service(
        &mut self,
        port: ExplicitPort,
        svc: u8,
        body: &[u8],
        out: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let now = self.now;
        #[cfg(feature = "ucmm")]
        let parent = if matches!(port, ExplicitPort::Dynamic(_)) {
            AllocationParent::Dynamic
        } else {
            AllocationParent::Predefined
        };
        #[cfg(not(feature = "ucmm"))]
        let parent = AllocationParent::Predefined;

        let Some(predefined) = self.transport.predefined_mut() else {
            return Err(CipError::ServiceNotSupported.into());
        };
        if svc == service::ALLOCATE_MASTER_SLAVE {
            predefined.allocation_request(body, now, parent)?;
            let first = out.first_mut().ok_or(CipError::ReplyDataTooLarge)?;
            *first = port.body_format().as_u8(); // Vol. 3 §3-5.1.3: format of the requesting port.
            Ok(1)
        } else {
            predefined.release_request(body)?;
            Ok(0)
        }
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    Device<D, S, EXP_CAP, IO_CAP>
{
    #[cfg(feature = "group2-only")]
    pub(crate) fn receive_group2(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if frame.id() == can_id::Group2Message::ExplicitRequest.can_id(self.core.mac) {
            return self.receive_predefined_explicit(frame);
        }
        if frame.id() != can_id::Group2Message::UnconnectedRequest.can_id(self.core.mac) {
            return Ok(());
        }
        let &[header, svc, ref body @ ..] = frame.data() else {
            return Ok(());
        };
        if header & fragment::EXPLICIT_FRAG_BIT != 0 {
            #[cfg(feature = "diagnostics")]
            self.core.diagnostics.inc_explicit_frag_errors();
            return Ok(());
        }
        if svc & service::REPLY_BIT != 0 {
            #[cfg(feature = "diagnostics")]
            self.core.diagnostics.inc_silent_drop_invalid_service();
            return Ok(());
        }
        if self.pending_frame().is_some() {
            return Err(ReceiveBusy);
        }
        let mut bytes = [0u8; can_id::MAX_DLC];
        let result = self.core.explicit_service(
            exp_cap_u16::<EXP_CAP>(),
            ExplicitPort::Unconnected,
            svc,
            body,
            bytes.get_mut(2..).unwrap_or(&mut []),
        );
        self.core.queue_unconnected_reply(
            can_id::Group2Message::ExplicitResponse.can_id(self.core.mac),
            header,
            svc,
            bytes,
            result,
        );
        self.reconcile_closed_ports();
        Ok(())
    }

    pub(crate) fn receive_predefined_explicit(
        &mut self,
        frame: &CanFrame,
    ) -> Result<(), ReceiveBusy> {
        let Some(&header) = frame.data().first() else {
            return Ok(());
        };
        let Some(predefined) = self.core.transport.predefined() else {
            return Ok(());
        };
        if !predefined.explicit_available()
            || predefined.owner().map(MacId::get) != Some(header & can_id::MAC_MASK)
        {
            return Ok(());
        }
        let route = ExplicitRoute::new(
            can_id::Group2Message::ExplicitResponse.can_id(self.core.mac),
            header,
        );
        self.receive_connected_explicit(ExplicitPort::Predefined, frame, route)
    }

    #[cfg(feature = "ucmm")]
    pub(crate) fn receive_ucmm(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if frame.id() == can_id::Group2Message::ExplicitRequest.can_id(self.core.mac) {
            return self.receive_predefined_explicit(frame);
        }
        let &[header, svc, ref args @ ..] = frame.data() else {
            return Ok(());
        };
        if let Some(peer) = can_id::parse_ucmm_request(frame.id()) {
            return self.receive_ucmm_management(peer, header, svc, args);
        }

        let CoreTransport::Ucmm(u) = &self.core.transport else {
            return Ok(());
        };
        let Some(matched) = u.ucmm.connected_route(self.core.mac, frame, header) else {
            return Ok(());
        };
        self.receive_connected_explicit(ExplicitPort::Dynamic(matched.format), frame, matched.route)
    }

    #[cfg(feature = "ucmm")]
    fn receive_ucmm_management(
        &mut self,
        peer: MacId,
        header: u8,
        svc: u8,
        args: &[u8],
    ) -> Result<(), ReceiveBusy> {
        if header & can_id::MAC_MASK != self.core.mac.get() {
            return Ok(());
        }
        if header & fragment::EXPLICIT_FRAG_BIT != 0 {
            #[cfg(feature = "diagnostics")]
            self.core.diagnostics.inc_explicit_frag_errors();
            return Ok(());
        }
        if svc & service::REPLY_BIT != 0 {
            #[cfg(feature = "diagnostics")]
            self.core.diagnostics.inc_silent_drop_invalid_service();
            return Ok(());
        }
        if self.pending_frame().is_some() {
            return Err(ReceiveBusy);
        }
        let reply_header = (header & fragment::EXPLICIT_XID_BIT) | peer.get();
        let reply_id = can_id::ucmm_response_id(self.core.mac);

        if peer == self.core.mac {
            self.core.queue_unconnected_reply(
                reply_id,
                reply_header,
                svc,
                [0; can_id::MAX_DLC],
                Err(CipError::InvalidParameter.into()),
            );
            return Ok(());
        }

        if svc == service::UCMM_CLOSE
            && let [low, high] = *args
        {
            let instance = u16::from_le_bytes([low, high]);
            if (connection::INSTANCE_EXPLICIT..=connection::INSTANCE_MULTICAST_POLL)
                .contains(&instance)
            {
                let result = self.dispatch(
                    Request::service(service::DELETE, class_id::CONNECTION, instance, &[]),
                    &mut [],
                );
                self.core.queue_unconnected_reply(
                    reply_id,
                    reply_header,
                    svc,
                    [0; can_id::MAX_DLC],
                    result,
                );
                return Ok(());
            }
        }

        #[cfg(feature = "multicast-poll")]
        let multicast = self
            .core
            .transport
            .predefined()
            .and_then(PredefinedSet::multicast_consumed_id)
            == Some(can_id::Group2Message::MulticastPollCommand.can_id(self.core.mac));
        #[cfg(not(feature = "multicast-poll"))]
        let multicast = false;
        let mut bytes = [0u8; can_id::MAX_DLC];
        let result = if svc == service::UCMM_OPEN
            && let [_, group_byte] = *args
            && group_byte >> can_id::UCMM_GROUP_SHIFT == devicenet_core::ExplicitGroup::Two.as_u8()
            && multicast
        {
            Err(CipError::ResourceUnavailable.with_additional(ucmm_status::NO_MORE_IDENTIFIERS))
        } else {
            let before = self.core.io_bindings();
            let local_mac = self.core.mac;
            let CoreTransport::Ucmm(u) = &mut self.core.transport else {
                return Ok(());
            };
            let was_open = u.ucmm.is_open();
            let res = u.ucmm.management_for(
                local_mac,
                peer,
                svc,
                args,
                bytes.get_mut(2..).unwrap_or(&mut []),
                self.core.now,
            );
            if was_open && !u.ucmm.is_open() {
                u.predefined.dynamic_parent_closed();
            }
            self.core.bindings_changed(before);
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            if was_open && !self.core.ucmm_is_open() {
                self.synchronize_io();
            }
            self.reconcile_closed_ports();
            res
        };
        self.core
            .queue_unconnected_reply(reply_id, reply_header, svc, bytes, result);
        Ok(())
    }

    fn receive_connected_explicit(
        &mut self,
        port_kind: ExplicitPort,
        frame: &CanFrame,
        route: ExplicitRoute,
    ) -> Result<(), ReceiveBusy> {
        let bytes = frame.data();
        let Some((&first, after_header)) = bytes.split_first() else {
            return Ok(());
        };
        let Some((&second, args)) = after_header.split_first() else {
            return Ok(());
        };
        let fragmented = first & fragment::EXPLICIT_FRAG_BIT != 0;
        if (!fragmented && second & service::REPLY_BIT != 0)
            || (fragmented
                && second == 0
                && args.first().is_some_and(|s| s & service::REPLY_BIT != 0))
        {
            #[cfg(feature = "diagnostics")]
            self.core.diagnostics.inc_silent_drop_invalid_service();
            return Ok(());
        }

        if fragmented {
            self.receive_fragmented_explicit(port_kind, bytes, second, route)
        } else {
            self.receive_unfragmented_explicit(port_kind, second, args, route)
        }
    }

    fn receive_fragmented_explicit(
        &mut self,
        port_kind: ExplicitPort,
        bytes: &[u8],
        control: u8,
        route: ExplicitRoute,
    ) -> Result<(), ReceiveBusy> {
        let is_ack = control >> fragment::KIND_SHIFT == fragment::KIND_ACK;
        if !is_ack && self.pending_frame().is_some() {
            return Err(ReceiveBusy);
        }
        let (complete, activity, drop_gt_7f, ack_rejected, frag_error) = {
            let port = self.port_mut(port_kind).ok_or(ReceiveBusy)?;
            let rx = port.engine.receive_fragment(bytes, route)?;
            let complete = rx.completed().is_some();
            let refreshes = rx.refreshes_watchdog();
            let ack_rejected = matches!(rx, FragmentRx::AckRejected(_));
            #[cfg(feature = "diagnostics")]
            let frag_error = matches!(
                rx,
                FragmentRx::OverflowNackQueued | FragmentRx::AckRejected(_) | FragmentRx::Ignored
            );
            #[cfg(not(feature = "diagnostics"))]
            let frag_error = false;
            let drop_gt_7f = !is_ack
                && port
                    .engine
                    .input_data()
                    .first()
                    .is_some_and(|s| s & service::REPLY_BIT != 0);
            if drop_gt_7f {
                port.engine.reset();
                port.pending_dispatch = None;
            }
            (
                complete,
                !drop_gt_7f && refreshes,
                drop_gt_7f,
                ack_rejected,
                frag_error,
            )
        };
        #[cfg(feature = "diagnostics")]
        if frag_error {
            self.core.diagnostics.inc_explicit_frag_errors();
        }
        #[cfg(not(feature = "diagnostics"))]
        let _ = frag_error;
        if ack_rejected && let Some(origin) = port_kind.origin() {
            self.core.pending_reply_actions.clear_for(origin);
        }
        if drop_gt_7f {
            #[cfg(feature = "diagnostics")]
            self.core.diagnostics.inc_silent_drop_invalid_service();
            return Ok(());
        }
        if activity {
            self.core.touch_explicit_port(port_kind);
        }
        if complete && let Some(port) = self.port_mut(port_kind) {
            port.pending_dispatch = Some(route);
        }
        Ok(())
    }

    fn receive_unfragmented_explicit(
        &mut self,
        port_kind: ExplicitPort,
        svc: u8,
        args: &[u8],
        route: ExplicitRoute,
    ) -> Result<(), ReceiveBusy> {
        if self.pending_frame().is_some() {
            return Err(ReceiveBusy);
        }
        // Split borrows: `core` dispatches directly into `port.engine.response_buffer()`
        // with zero `EXP_CAP` stack allocation or copying.
        let (core, port) = self.split_port_mut(port_kind).ok_or(ReceiveBusy)?;
        port.engine.accept_unfragmented()?;
        port.pending_dispatch = None;
        if let Some(origin) = port_kind.origin() {
            core.pending_reply_actions.clear_for(origin);
        }
        core.touch_explicit_port(port_kind);
        let resp_buf = port.engine.response_buffer();
        let result = core.explicit_service(
            exp_cap_u16::<EXP_CAP>(),
            port_kind,
            svc,
            args,
            resp_buf.get_mut(1..).unwrap_or(&mut []),
        );
        let len = encode_explicit_reply(result, svc, resp_buf);
        port.engine.finish_response(len, route);
        self.reconcile_closed_ports();
        Ok(())
    }

    fn port_mut(&mut self, port: ExplicitPort) -> Option<&mut ExplicitPortState<EXP_CAP>> {
        match port {
            #[cfg(feature = "group2-only")]
            ExplicitPort::Unconnected => None,
            ExplicitPort::Predefined => self.ports.predefined_mut(),
            #[cfg(feature = "ucmm")]
            ExplicitPort::Dynamic(_) => self.ports.ucmm_mut(),
        }
    }

    fn split_port_mut(
        &mut self,
        port: ExplicitPort,
    ) -> Option<(
        &mut DeviceCore<D, S, IO_CAP>,
        &mut ExplicitPortState<EXP_CAP>,
    )> {
        let port_state = match port {
            #[cfg(feature = "group2-only")]
            ExplicitPort::Unconnected => None,
            ExplicitPort::Predefined => self.ports.predefined_mut(),
            #[cfg(feature = "ucmm")]
            ExplicitPort::Dynamic(_) => self.ports.ucmm_mut(),
        }?;
        Some((&mut self.core, port_state))
    }

    pub(crate) fn complete_explicit_port(&mut self, port_kind: ExplicitPort, outcome: TxOutcome) {
        let sent = outcome == TxOutcome::Sent;
        if sent
            && let Some(origin) = port_kind.origin()
            && let Some(frame) = self
                .port_mut(port_kind)
                .and_then(|p| p.engine.pending().copied())
            && self.confirmed_reply_action(origin, &frame)
        {
            return;
        }
        let now = self.core.now;
        let pending_dispatch = if let Some(port) = self.port_mut(port_kind) {
            port.engine.tx_result(outcome, now);
            if sent {
                port.pending_dispatch.take()
            } else {
                None
            }
        } else {
            None
        };

        if let Some(route) = pending_dispatch {
            self.dispatch_reassembled_request(port_kind, route);
        }
        self.reconcile_closed_ports();
    }

    fn dispatch_reassembled_request(&mut self, port_kind: ExplicitPort, route: ExplicitRoute) {
        // Split borrows: read directly from `port.engine.input` and write directly into
        // `port.engine.output` with zero `EXP_CAP` stack arrays.
        let Some((core, port)) = self.split_port_mut(port_kind) else {
            return;
        };
        let (input, resp_buf) = port.engine.buffers();
        if let Some(origin) = port_kind.origin() {
            core.pending_reply_actions.clear_for(origin);
        }
        let len = match input.split_first() {
            Some((&svc, args)) if svc & service::REPLY_BIT == 0 => {
                let res = core.explicit_service(
                    exp_cap_u16::<EXP_CAP>(),
                    port_kind,
                    svc,
                    args,
                    resp_buf.get_mut(1..).unwrap_or(&mut []),
                );
                encode_explicit_reply(res, svc, resp_buf)
            }
            None => write_error_reply(
                resp_buf,
                CipError::NotEnoughData.as_u8(),
                additional_status::NONE,
            ),
            _ => return,
        };
        port.engine.finish_response(len, route);
    }
}

fn encode_explicit_reply(result: Result<usize, ExplicitError>, svc: u8, reply: &mut [u8]) -> usize {
    match result {
        Ok(n) => {
            if n < reply.len()
                && let Some(first) = reply.first_mut()
            {
                *first = svc | service::REPLY_BIT;
                return n + 1;
            }
            // Emit ReplyDataTooLarge instead of silently dropping the response.
            write_error_reply(
                reply,
                CipError::ReplyDataTooLarge.as_u8(),
                additional_status::NONE,
            )
        }
        Err(err) => {
            let (general, additional) = err.codes();
            write_error_reply(reply, general, additional)
        }
    }
}

fn write_error_reply(reply: &mut [u8], general: u8, additional: u8) -> usize {
    if let Some(slot) = reply.get_mut(..3) {
        slot.copy_from_slice(&[service::ERROR_RESPONSE, general, additional]);
        3
    } else {
        0
    }
}
