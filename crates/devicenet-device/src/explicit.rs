//! Explicit messaging port framing, UCMM management, zero-copy reply encoding, and allocation
//! routing (`DeviceNet` Vol. 3 Ed. 1.16 §§2-7, 2-9.3, 3-5, 3-14).

use crate::builtin_objects::{DispatchOrigin, is_allocation_service};
use crate::device::{Device, DeviceCore};
use crate::exp_cap_u16;
use crate::persistence::NonvolatileStore;
#[cfg(all(feature = "ucmm", feature = "multicast-poll"))]
use crate::predefined::PredefinedSet;
#[cfg(feature = "ucmm")]
use crate::transport::CoreTransport;
use crate::transport::ExplicitOrigin;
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
    pub(crate) const fn body_format(self) -> MessageBodyFormat {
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
    pub(crate) const fn origin(self) -> Option<ExplicitOrigin> {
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

    // Both short and reassembled messages use the port's response buffer.
    // The first byte is reserved for the service code on success.
    fn connected_reply<const EXP_CAP: usize>(
        &mut self,
        port: ExplicitPort,
        svc: u8,
        args: &[u8],
        output: &mut [u8],
    ) -> usize {
        let result = self.explicit_service(
            exp_cap_u16::<EXP_CAP>(),
            port,
            svc,
            args,
            output.get_mut(1..).unwrap_or(&mut []),
        );
        encode_explicit_reply(result, svc, output)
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
        if unconnected && !is_allocation_service(svc) {
            return Err(CipError::ResourceUnavailable
                .with_additional(alloc_status::G2O_UNSUPPORTED_SERVICE)); // Volume 3 Ed. 1.16 §3-14
        }
        let Some((class, instance, arguments)) = port.body_format().decode_path(body) else {
            return Err(CipError::NotEnoughData.into());
        };
        if unconnected && (class, instance) != (class_id::DEVICENET, 1) {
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
        self.dispatch_request(exp_cap, request, output, DispatchOrigin::Wire(port))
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
            if was_open && !self.core.transport.dynamic_open() {
                self.core.synchronize_io();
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
        let origin = port_kind.origin().ok_or(ReceiveBusy)?;
        let port = self.ports.port_mut(origin).ok_or(ReceiveBusy)?;
        let rx = port.engine.receive_fragment(bytes, route)?;
        #[cfg(feature = "diagnostics")]
        if matches!(
            rx,
            FragmentRx::OverflowNackQueued | FragmentRx::AckRejected(_) | FragmentRx::Ignored
        ) {
            self.core.diagnostics.inc_explicit_frag_errors();
        }
        if matches!(rx, FragmentRx::AckRejected(_)) {
            self.core.pending_reply_actions.clear_for(origin);
        }
        let activity = rx.refreshes_watchdog();
        if rx.completed().is_some() {
            port.pending_dispatch = Some((port_kind, route));
        }
        if !is_ack
            && port
                .engine
                .input_data()
                .first()
                .is_some_and(|s| s & service::REPLY_BIT != 0)
        {
            port.reset();
            #[cfg(feature = "diagnostics")]
            self.core.diagnostics.inc_silent_drop_invalid_service();
            return Ok(());
        }
        if activity {
            self.core.touch_explicit_port(port_kind);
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
        let origin = port_kind.origin().ok_or(ReceiveBusy)?;
        let port = self.ports.port_mut(origin).ok_or(ReceiveBusy)?;
        port.engine.accept_unfragmented()?;
        port.pending_dispatch = None;
        self.core.pending_reply_actions.clear_for(origin);
        self.core.touch_explicit_port(port_kind);
        let len = self.core.connected_reply::<EXP_CAP>(
            port_kind,
            svc,
            args,
            port.engine.response_buffer(),
        );
        port.engine.finish_response(len, route);
        self.reconcile_closed_ports();
        Ok(())
    }

    pub(crate) fn complete_explicit_port(&mut self, origin: ExplicitOrigin, outcome: TxOutcome) {
        let sent = outcome == TxOutcome::Sent;
        if sent
            && let Some(frame) = self
                .ports
                .port(origin)
                .and_then(|p| p.engine.pending().copied())
            && self.confirmed_reply_action(origin, &frame)
        {
            return;
        }
        if let Some(port) = self.ports.port_mut(origin) {
            port.engine.tx_result(outcome, self.core.now);
            // Vol. 3 Ed. 1.16 §2-9.3. The final fragment must be acknowledged
            // before delivering the complete service to the application.
            if sent && let Some((port_kind, route)) = port.pending_dispatch.take() {
                self.core.pending_reply_actions.clear_for(origin);
                let (input, output) = port.engine.buffers();
                let len = match input.split_first() {
                    Some((&svc, args)) if svc & service::REPLY_BIT == 0 => self
                        .core
                        .connected_reply::<EXP_CAP>(port_kind, svc, args, output),
                    None => write_error_reply(
                        output,
                        CipError::NotEnoughData.as_u8(),
                        additional_status::NONE,
                    ),
                    _ => return,
                };
                port.engine.finish_response(len, route);
            }
        }
        self.reconcile_closed_ports();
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
