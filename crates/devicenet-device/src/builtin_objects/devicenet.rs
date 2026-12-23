//! `DeviceNet` (0x03), Vol. 3 Ed. 1.16 §5-4.
//!
//! This class owns both the attachment attributes and the predefined connection
//! set services (§§3-5, 5-4.4). Explicit and embedded requests carry the same
//! originating port so the response reports its negotiated body format.

use super::{Context, DispatchOrigin};
use crate::config::{DeviceMode, SwitchConfig};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::device::DeviceCore;
use crate::persistence::{
    BUS_OFF_INTERRUPT, DEVICENET_BAUD, DEVICENET_MAC, NonvolatileStore, sync_nv_byte_if_changed,
};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::{explicit::ExplicitPort, predefined::AllocationParent};
use devicenet_core::objects::write_value;
use devicenet_core::protocol::{attr::devicenet as attr, service};
use devicenet_core::{
    AttributeServer, BaudRate, CipError, ClassDescriptor, ClassServer, ExplicitError, MacId,
    ObjectDictionary, Request, classes,
};

pub(super) struct DeviceNet;

pub(crate) const fn is_allocation_service(svc: u8) -> bool {
    matches!(
        svc,
        service::ALLOCATE_MASTER_SLAVE | service::RELEASE_MASTER_SLAVE
    )
}

impl<D: ObjectDictionary, S: NonvolatileStore, const N: usize> ClassServer<Context<'_, D, S, N>>
    for DeviceNet
{
    const CLASS: ClassDescriptor = classes::DEVICENET;

    fn instance_service(
        ctx: &mut Context<'_, D, S, N>,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Self::check_instance(ctx, request.path.instance)?;
        if is_allocation_service(request.service) {
            if request.path.attribute.is_some() {
                return Err(CipError::PathSegmentError.into());
            }
            return match ctx.origin {
                DispatchOrigin::Local => Err(CipError::ServiceNotSupported.into()),
                #[cfg(any(feature = "group2-only", feature = "ucmm"))]
                DispatchOrigin::Wire(port) => ctx
                    .core
                    .change_connections(|core| core.allocation_service(port, request, output)),
            };
        }

        // A BOI access, including a failed one, prevents rebinding storage.
        if request.path == BUS_OFF_INTERRUPT
            && matches!(
                request.service,
                service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE
            )
        {
            ctx.core.boi_accessed = true;
        }
        Self::attribute_service(ctx, request, output)
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const N: usize> AttributeServer<Context<'_, D, S, N>>
    for DeviceNet
{
    fn supports_attribute(_: &Context<'_, D, S, N>, _: u16, attribute: u16) -> bool {
        matches!(attribute, attr::MAC_ID..=attr::BAUD_SWITCH_VALUE)
    }

    fn get_attribute(
        ctx: &mut Context<'_, D, S, N>,
        _: u16,
        attribute: u16,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let core = &*ctx.core;
        let byte = match attribute {
            // MAC changes take effect only after the response. Do not expose
            // the future address to a later sub-request in the same MSP.
            attr::MAC_ID => core.mac.get(),
            attr::BAUD_RATE => core.configured_baud_rate.as_u8(),
            attr::BOI => u8::from(core.restart_on_bus_off),
            attr::BUS_OFF_COUNTER => core.bus_off_counter,
            attr::ALLOCATION_INFO => {
                return Ok(write_value(output, &core.allocation_information())?);
            }
            attr::MAC_SWITCH_CHANGED => u8::from(core.switches.mac.changed),
            attr::BAUD_SWITCH_CHANGED => u8::from(core.switches.baud.changed),
            attr::MAC_SWITCH_VALUE
                if core.switches.mac.live_value > SwitchConfig::MAX_MAC_READING =>
            {
                return Err(CipError::ObjectStateConflict.into());
            }
            attr::BAUD_SWITCH_VALUE
                if core.switches.baud.live_value > SwitchConfig::MAX_BAUD_READING =>
            {
                return Err(CipError::ObjectStateConflict.into());
            }
            attr::MAC_SWITCH_VALUE => core.switches.mac.live_value,
            attr::BAUD_SWITCH_VALUE => core.switches.baud.live_value,
            _ => return Err(CipError::AttributeNotSupported.into()),
        };
        Ok(write_value(output, &[byte])?)
    }

    fn set_attribute(
        ctx: &mut Context<'_, D, S, N>,
        _: u16,
        attribute: u16,
        data: &[u8],
        _output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let core = &mut *ctx.core;
        match attribute {
            attr::MAC_ID => {
                if !core.switches.mac.mode.is_software() {
                    return Err(CipError::AttributeNotSettable.into());
                }
                let mac = MacId::new(decode_usint(data)?).ok_or(CipError::InvalidAttributeValue)?;
                if let Some(store) = &mut core.store {
                    sync_nv_byte_if_changed(store, DEVICENET_MAC, mac.get())?;
                } else if core.mode() != DeviceMode::Local {
                    // Vol. 3 §5-4.2.1 requires software addressing to survive power loss.
                    return Err(CipError::AttributeNotSettable.into());
                }
                if let Some(stage) = ctx.stage.as_deref_mut() {
                    stage.mac = Some(mac);
                } else {
                    core.apply_reply_actions(ctx.origin, None, Some(mac))?;
                }
            }
            attr::BAUD_RATE => {
                if !core.switches.baud.mode.is_software() {
                    return Err(CipError::AttributeNotSettable.into());
                }
                let baud = BaudRate::from_u8(decode_usint(data)?)
                    .ok_or(CipError::InvalidAttributeValue)?;
                if let Some(store) = &mut core.store {
                    sync_nv_byte_if_changed(store, DEVICENET_BAUD, baud.as_u8())?;
                } else if core.mode() != DeviceMode::Local {
                    return Err(CipError::AttributeNotSettable.into());
                }
                core.configured_baud_rate = baud;
            }
            attr::BOI => {
                let enabled = match decode_usint(data)? {
                    0 => false,
                    1 => true,
                    _ => return Err(CipError::InvalidAttributeValue.into()),
                };
                let store = core.store.as_mut().ok_or(CipError::AttributeNotSettable)?;
                sync_nv_byte_if_changed(store, BUS_OFF_INTERRUPT, u8::from(enabled))?;
                core.restart_on_bus_off = enabled;
            }
            attr::BUS_OFF_COUNTER => {
                decode_usint(data)?;
                core.bus_off_counter = 0;
            }
            _ => return Err(CipError::AttributeNotSettable.into()),
        }
        Ok(0)
    }
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
impl<D, S, const N: usize> DeviceCore<D, S, N> {
    fn allocation_service(
        &mut self,
        port: ExplicitPort,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let predefined = self
            .transport
            .predefined_mut()
            .ok_or(CipError::ServiceNotSupported)?;
        if request.service == service::RELEASE_MASTER_SLAVE {
            predefined.release_request(request.data)?;
            return Ok(0);
        }
        // Do not give a new controller the response port until the previous
        // controller's self-releasing MSP has finished (or timed out).
        #[cfg(feature = "multiple-service-packet")]
        if matches!(request.data, [choice, _] if choice & devicenet_core::protocol::connection::ALLOC_EXPLICIT != 0)
            && (self
                .pending_reply_actions
                .get(crate::transport::ExplicitOrigin::Predefined)
                .closing
                .is_some()
                || (port == ExplicitPort::Predefined && !predefined.explicit_available()))
        {
            return Err(CipError::ResourceUnavailable
                .with_additional(devicenet_core::protocol::alloc_status::INSTANCE_CONFLICT));
        }
        // §3-5.1.3. Validate space before committing an allocation, including in an MSP.
        let first = output.first_mut().ok_or(CipError::ReplyDataTooLarge)?;
        let parent = match port {
            #[cfg(feature = "ucmm")]
            ExplicitPort::Dynamic(_) => AllocationParent::Dynamic,
            #[cfg(feature = "group2-only")]
            ExplicitPort::Unconnected => AllocationParent::Predefined,
            ExplicitPort::Predefined => AllocationParent::Predefined,
        };
        predefined.allocation_request(request.data, self.now, parent)?;
        *first = port.body_format().as_u8();
        Ok(1)
    }
}

const fn decode_usint(data: &[u8]) -> Result<u8, CipError> {
    match data {
        [] => Err(CipError::NotEnoughData),
        [value] => Ok(*value),
        _ => Err(CipError::TooMuchData),
    }
}
