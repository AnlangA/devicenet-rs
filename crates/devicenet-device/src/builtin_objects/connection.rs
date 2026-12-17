//! Connection (0x05), CIP Vol. 1 Ed. 3.37 §3-4 and Vol. 3 Ed. 1.16 §§3-2, 3-5.
//!
//! Predefined instances and the UCMM instance have separate transport state. Class
//! attributes and extension routing observe that live state, including sparse IDs.

use super::Context;
use crate::persistence::NonvolatileStore;
#[cfg(feature = "ucmm")]
use crate::transport::CoreTransport;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::{config::DeviceMode, device::DeviceCore};
#[cfg(feature = "ucmm")]
use devicenet_core::protocol::can_id;
use devicenet_core::protocol::connection;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::protocol::{attr, class_id, service};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::{AssemblyEndpoint, IoDirection, ObjectPath};
use devicenet_core::{
    CipError, ClassDescriptor, ClassServer, ExplicitError, InstanceStats, ObjectDictionary,
    Request, UCMM_INSTANCE, classes,
};

pub(super) struct Connection;

impl<D: ObjectDictionary, S: NonvolatileStore, const N: usize> ClassServer<Context<'_, D, S, N>>
    for Connection
{
    const CLASS: ClassDescriptor = classes::CONNECTION;

    fn instance_exists(ctx: &Context<'_, D, S, N>, instance: u16) -> bool {
        match instance {
            connection::INSTANCE_EXPLICIT..=connection::INSTANCE_MULTICAST_POLL => {
                ctx.core.predefined_instance_present(instance)
            }
            UCMM_INSTANCE => ctx.core.transport.dynamic_open(),
            _ => false,
        }
    }

    fn instance_stats(ctx: &Context<'_, D, S, N>) -> Result<InstanceStats, CipError> {
        let mut stats = InstanceStats::default();
        for instance in connection::INSTANCE_EXPLICIT..=UCMM_INSTANCE {
            if Self::instance_exists(ctx, instance) {
                stats.max = instance;
                stats.count += 1;
            }
        }
        Ok(stats)
    }

    fn instance_service(
        ctx: &mut Context<'_, D, S, N>,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        {
            let mut dispatch = |core: &mut DeviceCore<D, S, N>| {
                core.connection_instance(ctx.exp_cap, request, output)
            };
            if matches!(
                request.service,
                service::SET_ATTRIBUTE_SINGLE | service::DELETE
            ) {
                ctx.core.change_connections(dispatch)
            } else {
                dispatch(ctx.core)
            }
        }
        #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
        {
            let _ = (ctx.exp_cap, request, output);
            Err(CipError::ObjectDoesNotExist.into())
        }
    }
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
impl<D: ObjectDictionary, S, const IO_CAP: usize> DeviceCore<D, S, IO_CAP> {
    fn connection_instance(
        &mut self,
        exp_cap: u16,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        if (connection::INSTANCE_EXPLICIT..=connection::INSTANCE_MULTICAST_POLL)
            .contains(&request.path.instance)
            && self.mode() != DeviceMode::Local
        {
            return self.dispatch_predefined_connection(exp_cap, request, output);
        }
        #[cfg(feature = "ucmm")]
        if let CoreTransport::Ucmm(u) = &mut self.transport
            && request.path.instance == UCMM_INSTANCE
        {
            return Ok(u
                .ucmm
                .object(self.mac, exp_cap, request, output, self.now)?);
        }
        Err(CipError::ObjectDoesNotExist.into())
    }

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

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const fn parse_assembly_epath(data: &[u8]) -> Result<u16, CipError> {
    // Vol. 1 Ed. 3.37 §§3-4.5.14, 3-4.5.16. A Connection attribute carries a
    // packed path. Accept complete padded paths sent by older clients as well.
    let path = match ObjectPath::decode_packed_epath(data) {
        Ok(path) => path,
        Err(packed_error) => match ObjectPath::decode_padded_epath(data) {
            Ok(path) => path,
            Err(CipError::TooMuchData) => return Err(CipError::TooMuchData),
            Err(_) if matches!(packed_error, CipError::PathSegmentError) => {
                return Err(CipError::InvalidAttributeValue);
            }
            Err(_) => return Err(packed_error),
        },
    };
    if path.class != class_id::ASSEMBLY
        || path.instance == 0
        || !matches!(path.attribute, None | Some(attr::assembly::DATA))
    {
        return Err(CipError::InvalidAttributeValue);
    }
    Ok(path.instance)
}
