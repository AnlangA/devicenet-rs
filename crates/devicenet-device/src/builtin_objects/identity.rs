//! Identity (0x01), CIP Vol. 1 Ed. 3.37 §5A-2 and Vol. 3 Ed. 1.16 §5-3.

use super::{Context, merge_reset};
use crate::device::DeviceCore;
use crate::persistence::NonvolatileStore;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::predefined::PredefinedSet;
use devicenet_core::protocol::{IdentityExtStatus, IdentityStatus};
use devicenet_core::{
    ClassDescriptor, ClassServer, ExplicitError, NetworkState, ObjectDictionary, Request, classes,
};

pub(super) struct Identity;

impl<D: ObjectDictionary, S: NonvolatileStore, const N: usize> ClassServer<Context<'_, D, S, N>>
    for Identity
{
    const CLASS: ClassDescriptor = classes::IDENTITY;

    fn instance_service(
        ctx: &mut Context<'_, D, S, N>,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Self::check_instance(ctx, request.path.instance)?;
        let core = &mut *ctx.core;
        let (len, reset) = core.identity.dispatch_with_reset(
            request,
            output,
            core.identity_status_word(),
            core.dictionary.product_name(),
        )?;
        // §5A-2.4.1: transmit the Reset response before resetting the target.
        if let Some(kind) = reset {
            if let Some(stage) = ctx.stage.as_deref_mut() {
                merge_reset(&mut stage.reset, kind);
            } else {
                core.apply_reply_actions(ctx.origin, Some(kind), None)?;
            }
        }
        Ok(len)
    }
}

impl<D: ObjectDictionary, S, const N: usize> DeviceCore<D, S, N> {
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
}
