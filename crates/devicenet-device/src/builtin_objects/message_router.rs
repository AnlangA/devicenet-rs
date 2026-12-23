//! Message Router (0x02), CIP Vol. 1 Ed. 3.37 §5A-3.

use super::{Builtins, Context};
use crate::persistence::NonvolatileStore;
use devicenet_core::objects::write_value;
use devicenet_core::protocol::{attr, service};
use devicenet_core::{
    AttributeServer, CipError, ClassDescriptor, ClassServer, ClassSet, ExplicitError,
    ObjectDictionary, Request, classes,
};

pub(super) struct MessageRouter;

impl<D: ObjectDictionary, S: NonvolatileStore, const N: usize> ClassServer<Context<'_, D, S, N>>
    for MessageRouter
{
    const CLASS: ClassDescriptor = classes::MESSAGE_ROUTER;

    fn instance_service(
        ctx: &mut Context<'_, D, S, N>,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Self::check_instance(ctx, request.path.instance)?;
        // Table 5A-3.3 and Appendix A-4.10: the multiple-service packet is an
        // instance service. Embedded requests enter the same class set.
        #[cfg(feature = "multiple-service-packet")]
        if request.service == service::MULTIPLE_SERVICE_PACKET {
            if request.path.attribute.is_some() {
                return Err(CipError::PathSegmentError.into());
            }
            return ctx
                .core
                .multiple_service_packet(ctx.exp_cap, request, output, ctx.origin);
        }
        if request.service != service::GET_ATTRIBUTE_SINGLE {
            return Err(CipError::ServiceNotSupported.into());
        }
        Self::attribute_service(ctx, request, output)
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const N: usize> AttributeServer<Context<'_, D, S, N>>
    for MessageRouter
{
    fn supports_attribute(_: &Context<'_, D, S, N>, _: u16, attribute: u16) -> bool {
        matches!(
            attribute,
            attr::message_router::OBJECT_LIST | attr::message_router::NUMBER_AVAILABLE
        )
    }

    fn get_attribute(
        ctx: &mut Context<'_, D, S, N>,
        _: u16,
        attribute: u16,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        match attribute {
            attr::message_router::OBJECT_LIST => Ok(classes::write_object_list(output, |visit| {
                Builtins::visit(ctx, visit);
                // Only the owning server can advertise a built-in. A custom
                // dictionary must not revive a disabled ACK Handler.
                ctx.core.dictionary.for_each_class_id(&mut |id| {
                    if !Builtins::registered(ctx, id) {
                        visit(id);
                    }
                });
            })?),
            attr::message_router::NUMBER_AVAILABLE => {
                Ok(write_value(output, &ctx.core.capacity().to_le_bytes())?)
            }
            _ => Err(CipError::AttributeNotSupported.into()),
        }
    }
}
