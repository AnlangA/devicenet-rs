//! `DeviceNet` (0x03), Vol. 3 Ed. 1.16 §5-4.
//!
//! This class owns both the attachment attributes and the predefined connection
//! set services (§§3-5, 5-4.4). Explicit and embedded requests carry the same
//! originating port so the response reports its negotiated body format.

use super::{Context, DispatchOrigin};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::device::DeviceCore;
use crate::persistence::{BUS_OFF_INTERRUPT, DEVICENET_BAUD, DEVICENET_MAC, NonvolatileStore};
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

        // Storage may no longer be rebound after BOI access, including failed
        // reads and writes. An MSP commits this observation with its response.
        if request.path == BUS_OFF_INTERRUPT
            && matches!(
                request.service,
                service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE
            )
        {
            if let Some(stage) = ctx.stage.as_deref_mut() {
                stage.boi_accessed = true;
            } else {
                ctx.core.boi_accessed = true;
            }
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
        let stage = ctx.stage.as_deref();
        let byte = match attribute {
            // MAC changes take effect only after the response. Do not expose
            // the future address to a later sub-request in the same MSP.
            attr::MAC_ID => core.mac.get(),
            attr::BAUD_RATE => stage
                .and_then(|s| s.baud)
                .map_or(core.configured_baud_rate, |(rate, _)| rate)
                .as_u8(),
            attr::BOI => u8::from(
                stage
                    .and_then(|s| s.boi)
                    .map_or(core.restart_on_bus_off, |(bit, _)| bit),
            ),
            attr::BUS_OFF_COUNTER if stage.is_some_and(|s| s.clear_bus_off_counter) => 0,
            attr::BUS_OFF_COUNTER => core.bus_off_counter,
            attr::ALLOCATION_INFO => {
                return Ok(write_value(output, &core.allocation_information())?);
            }
            attr::MAC_SWITCH_CHANGED => u8::from(core.switches.mac.changed),
            attr::BAUD_SWITCH_CHANGED => u8::from(core.switches.baud.changed),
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
        let stage = ctx.stage.as_deref_mut();
        match attribute {
            attr::MAC_ID => {
                if !core.switches.mac.mode.is_software() {
                    return Err(CipError::AttributeNotSettable.into());
                }
                let mac = MacId::new(decode_usint(data)?).ok_or(CipError::InvalidAttributeValue)?;
                if let Some(stage) = stage {
                    if stage.reset.is_none() {
                        stage.mac = Some((mac, stage.sub_reply_offset));
                    }
                } else {
                    if let Some(store) = &mut core.store {
                        store.save(DEVICENET_MAC, data)?;
                    }
                    core.apply_reply_actions(ctx.origin, None, Some(mac))?;
                }
            }
            attr::BAUD_RATE => {
                if !core.switches.baud.mode.is_software() {
                    return Err(CipError::AttributeNotSettable.into());
                }
                let baud = BaudRate::from_u8(decode_usint(data)?)
                    .ok_or(CipError::InvalidAttributeValue)?;
                if let Some(stage) = stage {
                    stage.baud = Some((baud, stage.sub_reply_offset));
                } else {
                    if let Some(store) = &mut core.store {
                        store.save(DEVICENET_BAUD, data)?;
                    }
                    core.configured_baud_rate = baud;
                }
            }
            attr::BOI => {
                let enabled = match decode_usint(data)? {
                    0 => false,
                    1 => true,
                    _ => return Err(CipError::InvalidAttributeValue.into()),
                };
                let store = core.store.as_mut().ok_or(CipError::AttributeNotSettable)?;
                if let Some(stage) = stage {
                    stage.boi = Some((enabled, stage.sub_reply_offset));
                } else {
                    store.save(BUS_OFF_INTERRUPT, data)?;
                    core.restart_on_bus_off = enabled;
                }
            }
            attr::BUS_OFF_COUNTER => {
                decode_usint(data)?;
                if let Some(stage) = stage {
                    stage.clear_bus_off_counter = true;
                } else {
                    core.bus_off_counter = 0;
                }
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
