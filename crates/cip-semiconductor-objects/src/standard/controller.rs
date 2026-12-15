//! S-Single-Stage Controller (`0x33`, CIP Vol. 1 Ed. 3.37 §5A-38) non-numeric explicit dispatch.

use devicenet_core::protocol::service;
use devicenet_core::{CipError, Request};

use crate::protocol::{ControllerControlMode, ControllerSafeState, attr};
use crate::{SemiconductorDevice, unsupported_instance};

use super::types::{ProfileKind, StandardValue};
use super::{
    decode_bool, decode_uint, decode_usint, ensure_empty, ensure_supervisor_idle,
    write_standard_or_ro,
};

pub(super) fn dispatch_controller<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    profile: ProfileKind,
) -> Result<usize, CipError> {
    if request.path.instance != 1 {
        return Err(unsupported_instance(request.path.instance));
    }
    match request.service {
        service::GET_ATTRIBUTE_SINGLE => {
            ensure_empty(request.data)?;
            let attr_id = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            if matches!(
                attr_id,
                attr::controller::CV_DATA_TYPE
                    | attr::controller::CONTROL_VARIABLE
                    | attr::SUBCLASS
            ) {
                return Err(CipError::AttributeNotSupported);
            }
            device.read_standard(request.path)?.encode(profile, output)
        }
        service::SET_ATTRIBUTE_SINGLE => {
            let attr_id = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr_id {
                attr::controller::CV_DATA_TYPE
                | attr::controller::CONTROL_VARIABLE
                | attr::SUBCLASS => Err(CipError::AttributeNotSupported),
                attr::controller::STATUS => Err(CipError::AttributeNotSettable),
                attr::controller::PROCESS_VARIABLE => {
                    if profile == ProfileKind::Emfc || device.read_standard(request.path).is_ok() {
                        Err(CipError::AttributeNotSettable)
                    } else {
                        Err(CipError::AttributeNotSupported)
                    }
                }
                attr::controller::DATA_UNITS => {
                    let units = decode_uint(request.data)?;
                    ensure_supervisor_idle(device)?;
                    write_standard_or_ro(device, request.path, StandardValue::Uint(units))
                }
                attr::controller::CONTROL_MODE => {
                    let _ = device.read_standard(request.path)?;
                    let mode = ControllerControlMode::try_from(decode_usint(request.data)?)?;
                    write_standard_or_ro(device, request.path, StandardValue::Usint(mode.as_u8()))
                }
                attr::controller::ALARM_ENABLE | attr::controller::WARNING_ENABLE => {
                    let _ = device.read_standard(request.path)?;
                    let val = decode_bool(request.data)?;
                    write_standard_or_ro(device, request.path, StandardValue::Bool(val))
                }
                attr::controller::SAFE_STATE => {
                    let _ = device.read_standard(request.path)?;
                    let state = ControllerSafeState::try_from(decode_usint(request.data)?)?;
                    write_standard_or_ro(device, request.path, StandardValue::Usint(state.as_u8()))
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    write_standard_or_ro(device, request.path, val)
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}
