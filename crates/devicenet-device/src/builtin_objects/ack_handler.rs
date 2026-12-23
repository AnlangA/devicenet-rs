//! Acknowledge Handler (0x2B), CIP Vol. 1 Ed. 3.37 §5A-31 and Vol. 3 Ed. 1.16 §3-13.

use super::Context;
#[cfg(all(
    any(feature = "group2-only", feature = "ucmm"),
    any(feature = "cos", feature = "cyclic")
))]
use devicenet_core::{AttributeServer, protocol::attr};

use devicenet_core::{CipError, ClassDescriptor, ClassServer, ExplicitError, Request, classes};

pub(super) struct AckHandler;

impl<D, S, const N: usize> ClassServer<Context<'_, D, S, N>> for AckHandler {
    const CLASS: ClassDescriptor = classes::ACK_HANDLER;

    fn enabled(ctx: &Context<'_, D, S, N>) -> bool {
        ctx.core.mode().has_ack_handler()
    }

    fn instance_service(
        ctx: &mut Context<'_, D, S, N>,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Self::check_instance(ctx, request.path.instance)?;
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        {
            Self::attribute_service(ctx, request, output)
        }
        #[cfg(not(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        )))]
        {
            let _ = (request, output);
            Err(CipError::ObjectDoesNotExist.into())
        }
    }
}

#[cfg(all(
    any(feature = "group2-only", feature = "ucmm"),
    any(feature = "cos", feature = "cyclic")
))]
impl<D, S, const N: usize> AttributeServer<Context<'_, D, S, N>> for AckHandler {
    const MISSING_ATTRIBUTE: CipError = CipError::NotEnoughData;

    fn supports_attribute(_: &Context<'_, D, S, N>, _: u16, attribute: u16) -> bool {
        matches!(
            attribute,
            attr::ack_handler::ACK_TIMER
                | attr::ack_handler::RETRY_LIMIT
                | attr::ack_handler::COS_PRODUCING_CONN_INST
                | attr::ack_handler::DATA_WITH_ACK_PATH_LIST_SIZE
                | attr::ack_handler::DATA_WITH_ACK_PATH_LIST
        )
    }

    fn get_attribute(
        ctx: &mut Context<'_, D, S, N>,
        _: u16,
        attribute: u16,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let set = ctx
            .core
            .transport
            .predefined_mut()
            .ok_or(CipError::ObjectDoesNotExist)?;
        Ok(set.ack_handler().get_ack_attr(attribute, output)?)
    }

    fn set_attribute(
        ctx: &mut Context<'_, D, S, N>,
        _: u16,
        attribute: u16,
        data: &[u8],
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let set = ctx
            .core
            .transport
            .predefined_mut()
            .ok_or(CipError::ObjectDoesNotExist)?;
        Ok(set.ack_handler().set_ack_attr(attribute, data, output)?)
    }
}
