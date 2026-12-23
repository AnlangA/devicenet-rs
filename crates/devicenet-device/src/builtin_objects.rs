//! Device CIP class registry. The per-request context borrows the device and, for
//! embedded requests, the outer Message Router transaction. No class owns a second
//! copy of the connection state, dictionaries or persistence backend.

mod ack_handler;
mod connection;
mod devicenet;
mod identity;
mod message_router;

use crate::device::DeviceCore;
use crate::persistence::NonvolatileStore;
#[cfg(feature = "ucmm")]
use crate::transport::CoreTransport;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::{device::PortReplyAction, explicit::ExplicitPort};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::protocol::{attr, class_id, service};
use devicenet_core::{
    CipError, ClassSet, ExplicitError, MacId, ObjectDictionary, Request, ResetKind,
};

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
pub(crate) use devicenet::is_allocation_service;

// Vol. 3 Ed. 1.16 Table 6-2.1 and §3-13. The same set drives both dispatch and
// Message Router Object_list. Assemblies and application objects come from D.
type Builtins = devicenet_core::class_set!(
    identity::Identity,
    message_router::MessageRouter,
    devicenet::DeviceNet,
    connection::Connection,
    ack_handler::AckHandler,
);

#[derive(Clone, Copy)]
pub(crate) enum DispatchOrigin {
    Local,
    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    Wire(ExplicitPort),
}

struct Context<'a, D, S, const IO_CAP: usize> {
    core: &'a mut DeviceCore<D, S, IO_CAP>,
    exp_cap: u16,
    origin: DispatchOrigin,
    stage: Option<&'a mut MspStage>,
}

// Only changes that must wait for transmission of the reply are deferred.
// Each embedded write gets its own result, including any persistence error.
#[derive(Default)]
pub(crate) struct MspStage {
    pub(crate) mac: Option<MacId>,
    pub(crate) reset: Option<ResetKind>,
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

        let mut ctx = Context {
            core: self,
            exp_cap,
            origin,
            stage,
        };
        // CIP Vol. 1 Ed. 3.37 §4-10.2.1. Only a declared vendor operation
        // on an existing instance may extend a built-in class.
        let length = Builtins::route_or_extend(&mut ctx, request, output, |ctx, path, service| {
            ctx.core.dictionary.claims_extension(path, service)
        })
        .unwrap_or_else(|| self.dictionary.dispatch(request, output))?;

        if length > output.len() {
            return Err(CipError::ReplyDataTooLarge.into());
        }
        Ok(length)
    }

    /// Connection writes, Allocate and Release can change both the UCMM parent
    /// and the set of active I/O images. Notify the application once per change.
    /// Resets and MAC changes already do this in `clear_core_connections`.
    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn change_connections(
        &mut self,
        change: impl FnOnce(&mut Self) -> Result<usize, ExplicitError>,
    ) -> Result<usize, ExplicitError> {
        let before = self.io_bindings();
        #[cfg(feature = "ucmm")]
        let dynamic_was_open = self.transport.dynamic_open();

        let length = change(self)?;

        #[cfg(feature = "ucmm")]
        if dynamic_was_open && let CoreTransport::Ucmm(u) = &mut self.transport {
            u.ucmm
                .reconcile_children(self.now, u.predefined.child_connections());
            if !u.ucmm.is_open() {
                u.predefined.dynamic_parent_closed();
            }
        }
        self.bindings_changed(before);
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        self.synchronize_io();
        Ok(length)
    }

    /// Apply local actions immediately. Wire actions follow the last reply fragment.
    pub(crate) fn apply_reply_actions(
        &mut self,
        origin: DispatchOrigin,
        reset: Option<ResetKind>,
        pending_mac: Option<MacId>,
    ) -> Result<(), CipError> {
        // Only an address change tears down the connection set (Vol. 3
        // §5-4.2.1). The store has already been synchronized by the setter.
        let pending_mac = pending_mac.filter(|&mac| mac != self.mac);
        match origin {
            #[cfg(any(feature = "group2-only", feature = "ucmm"))]
            DispatchOrigin::Wire(port) => {
                let origin = port.origin().ok_or(CipError::ServiceNotSupported)?;
                // An explicit port accepts only one request at a time. The
                // MSP stage has already combined all embedded actions.
                self.pending_reply_actions.slot_mut(origin).action = match reset {
                    Some(kind) => Some(PortReplyAction::Reset { kind, pending_mac }),
                    None => pending_mac.map(PortReplyAction::ChangeMac),
                };
            }
            DispatchOrigin::Local => {
                if let Some(kind) = reset {
                    self.reset_with_core_and_mac(kind, pending_mac)?;
                } else if let Some(new_mac) = pending_mac {
                    self.apply_mac_change_core(new_mac);
                }
            }
        }
        Ok(())
    }
}
