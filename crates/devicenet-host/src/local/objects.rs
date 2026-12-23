//! CIP class servers for requests addressed to the scanner itself.
//!
//! This endpoint exposes its local UCMM connection. Connections initiated by
//! the scanner to other devices stay in the originator state machines.

use super::{LOCAL_EXPLICIT_CAP_U16, LocalObjects};
use devicenet_core::objects::write_value;
use devicenet_core::protocol::{
    IdentityStatus,
    attr::{devicenet, identity, message_router},
    service,
};
use devicenet_core::{
    AttributeServer, CipError, ClassDescriptor, ClassServer, ClassSet, ExplicitError,
    InstanceStats, ObjectDictionary, Request, ResetKind, UCMM_INSTANCE, class_set, classes,
};

type LocalClasses = class_set!(Identity, MessageRouter, DeviceNet, Connection);
const CLASS_CAPACITY: usize = <LocalClasses as ClassSet<LocalObjects>>::LEN;

impl ObjectDictionary for LocalObjects {
    fn product_name(&self) -> &str {
        self.name
            .get(..usize::from(self.name_len))
            .and_then(|bytes| core::str::from_utf8(bytes).ok())
            .unwrap_or("")
    }

    fn identity_status(&self) -> IdentityStatus {
        self.status
    }

    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        LocalClasses::visit(self, visit);
    }

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        LocalClasses::route(self, request, output).ok_or(CipError::PathDestinationUnknown)?
    }
}

struct Identity;

impl ClassServer<LocalObjects> for Identity {
    const CLASS: ClassDescriptor = classes::IDENTITY;

    fn class_service(
        ctx: &mut LocalObjects,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        // An unconfigured endpoint has no identity data to serve, including
        // class attributes. The class remains present in Object_list.
        ctx.identity.ok_or(CipError::ResourceUnavailable)?;
        Ok(devicenet_core::objects::dispatch_class_object(
            Self::CLASS.revision,
            1,
            1,
            request,
            output,
        )?)
    }

    fn instance_service(
        ctx: &mut LocalObjects,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let identity = ctx.identity.ok_or(CipError::ResourceUnavailable)?;
        // A network-only identity knows the vendor and serial number,
        // but cannot truthfully report the product fields (Vol. 1 §5A-2.3).
        if identity.product_code == 0
            && (request.service == service::GET_ATTRIBUTES_ALL
                || (request.service == service::GET_ATTRIBUTE_SINGLE
                    && matches!(
                        request.path.attribute,
                        Some(
                            identity::DEVICE_TYPE
                                | identity::PRODUCT_CODE
                                | identity::REVISION
                                | identity::PRODUCT_NAME
                        )
                    )))
        {
            return Err(CipError::ResourceUnavailable.into());
        }
        let (len, reset) = identity.dispatch_with_reset(
            request,
            output,
            ctx.identity_status(),
            ctx.product_name(),
        )?;
        // Vol. 1 Ed. 3.37 §5A-2.4.1. Only Power Cycle is implemented. The
        // transport performs it after the response has left the controller.
        match reset {
            Some(ResetKind::PowerCycle) => ctx.reset_after_reply = true,
            Some(_) => return Err(CipError::InvalidParameter.into()),
            None => {}
        }
        Ok(len)
    }
}

struct MessageRouter;

impl ClassServer<LocalObjects> for MessageRouter {
    const CLASS: ClassDescriptor = classes::MESSAGE_ROUTER;

    fn instance_service(
        ctx: &mut LocalObjects,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Self::check_instance(ctx, request.path.instance)?;
        if request.service != devicenet_core::protocol::service::GET_ATTRIBUTE_SINGLE {
            return Err(CipError::ServiceNotSupported.into());
        }
        Self::attribute_service(ctx, request, output)
    }
}

// Vol. 1 Ed. 3.37 Table 5A-3.2. This endpoint has one UCMM slot.
impl AttributeServer<LocalObjects> for MessageRouter {
    fn supports_attribute(_: &LocalObjects, _: u16, attribute: u16) -> bool {
        matches!(
            attribute,
            message_router::OBJECT_LIST..=message_router::ACTIVE_CONNECTIONS
        )
    }

    fn get_attribute(
        ctx: &mut LocalObjects,
        _: u16,
        attribute: u16,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let value = match attribute {
            message_router::OBJECT_LIST => {
                return Ok(classes::write_object_list_bounded::<CLASS_CAPACITY>(
                    output,
                    |visit| {
                        ctx.for_each_class_id(visit);
                    },
                )?);
            }
            message_router::NUMBER_AVAILABLE => 1,
            message_router::NUMBER_ACTIVE => ctx.connection.instance_stats().count,
            message_router::ACTIVE_CONNECTIONS if ctx.connection.is_open() => UCMM_INSTANCE,
            message_router::ACTIVE_CONNECTIONS => return Ok(0),
            _ => return Err(CipError::AttributeNotSupported.into()),
        };
        Ok(write_value(output, &value.to_le_bytes())?)
    }
}

struct DeviceNet;

impl ClassServer<LocalObjects> for DeviceNet {
    const CLASS: ClassDescriptor = classes::DEVICENET;

    fn instance_service(
        ctx: &mut LocalObjects,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Self::check_instance(ctx, request.path.instance)?;
        Self::attribute_service(ctx, request, output)
    }
}

// Vol. 3 Ed. 1.16 §§5-4.2..5-4.3. The scanner owns the local MAC and
// baud rate. It is never a target of predefined allocation.
impl AttributeServer<LocalObjects> for DeviceNet {
    fn supports_attribute(_: &LocalObjects, _: u16, attribute: u16) -> bool {
        matches!(attribute, devicenet::MAC_ID..=devicenet::ALLOCATION_INFO)
    }

    fn get_attribute(
        ctx: &mut LocalObjects,
        _: u16,
        attribute: u16,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let value = match attribute {
            devicenet::MAC_ID => ctx.mac.get(),
            devicenet::BAUD_RATE => ctx.baud_rate.as_u8(),
            devicenet::BOI => u8::from(ctx.boi),
            devicenet::BUS_OFF_COUNTER => ctx.bus_off_counter,
            devicenet::ALLOCATION_INFO => return Ok(write_value(output, &[0, 0xff])?),
            _ => return Err(CipError::AttributeNotSupported.into()),
        };
        Ok(write_value(output, &[value])?)
    }

    fn set_attribute(
        ctx: &mut LocalObjects,
        _: u16,
        attribute: u16,
        data: &[u8],
        _: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        match (attribute, data) {
            (devicenet::BOI, [value @ 0..=1]) => ctx.boi = *value == 1,
            (devicenet::BOI, [_]) => return Err(CipError::InvalidAttributeValue.into()),
            (devicenet::BUS_OFF_COUNTER, [_]) => ctx.bus_off_counter = 0,
            (devicenet::BOI | devicenet::BUS_OFF_COUNTER, []) => {
                return Err(CipError::NotEnoughData.into());
            }
            (devicenet::BOI | devicenet::BUS_OFF_COUNTER, _) => {
                return Err(CipError::TooMuchData.into());
            }
            _ => return Err(CipError::AttributeNotSettable.into()),
        }
        Ok(0)
    }
}

struct Connection;

impl ClassServer<LocalObjects> for Connection {
    const CLASS: ClassDescriptor = classes::CONNECTION;

    fn instance_exists(ctx: &LocalObjects, instance: u16) -> bool {
        instance == UCMM_INSTANCE && ctx.connection.is_open()
    }

    fn instance_stats(ctx: &LocalObjects) -> Result<InstanceStats, CipError> {
        Ok(ctx.connection.instance_stats())
    }

    fn instance_service(
        ctx: &mut LocalObjects,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        // Vol. 1 Ed. 3.37 §§3-4.5, 3-4.7. The live UCMM endpoint owns the
        // connection state, including Delete and changes to the watchdog.
        Ok(ctx
            .connection
            .object(ctx.mac, LOCAL_EXPLICIT_CAP_U16, request, output, ctx.now)?)
    }
}
