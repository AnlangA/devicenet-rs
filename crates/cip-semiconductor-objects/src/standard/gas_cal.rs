//! S-Gas Calibration (`0x34`, CIP Vol. 1 Ed. 3.37 §5A-39) instance explicit dispatch.

use devicenet_core::objects::write_value;
use devicenet_core::protocol::service;
use devicenet_core::{CipError, ObjectPath, Request};

use crate::SemiconductorDevice;
use crate::assembly::check_exact_len;
use crate::numeric::decode_f32;
use crate::protocol::{attr, class_id};

use super::types::{
    GasFullScale, GasListLookup, ProfileKind, ShortText, StandardValue,
    lookup_gas_calibration_sensor,
};
use super::{ensure_empty, write_standard_or_ro};

/// Checks a nonzero S-Gas Calibration instance using the standard object's lookup rules.
///
/// An application-provided list is authoritative even when empty or sparse. Without a
/// list, instance 1 exists by default and other instances are probed via attribute 3.
///
/// # Errors
///
/// Returns [`CipError::ObjectDoesNotExist`] for a missing instance or propagates a
/// failure from the application's list or attribute reader.
pub fn ensure_gas_calibration_instance<D: SemiconductorDevice + ?Sized>(
    device: &D,
    instance: u16,
) -> Result<(), CipError> {
    if instance == 0 {
        return Err(CipError::ObjectDoesNotExist);
    }
    match lookup_gas_calibration_sensor(device, instance)? {
        GasListLookup::FoundSensor(_) => return Ok(()),
        GasListLookup::NotFound => return Err(CipError::ObjectDoesNotExist),
        GasListLookup::NotProvided => {}
    }
    if instance == 1 {
        return Ok(());
    }
    match device.read_standard(ObjectPath::attribute(
        class_id::GAS_CALIBRATION,
        instance,
        attr::gas_calibration::GAS_STD_NUMBER,
    )) {
        Ok(_) => Ok(()),
        Err(CipError::AttributeNotSupported | CipError::ObjectDoesNotExist) => {
            Err(CipError::ObjectDoesNotExist)
        }
        Err(err) => Err(err),
    }
}

fn decode_short_string(data: &[u8]) -> Result<ShortText, CipError> {
    let (&str_len, rest) = data.split_first().ok_or(CipError::NotEnoughData)?;
    let expected = usize::from(str_len);
    if expected > ShortText::MAX_LEN {
        return Err(CipError::InvalidAttributeValue);
    }
    check_exact_len(rest.len(), expected)?;
    let Ok(text) = core::str::from_utf8(rest) else {
        return Err(CipError::InvalidAttributeValue);
    };
    ShortText::try_new(text)
}

fn dispatch_gas_calibration_get<D: SemiconductorDevice + ?Sized>(
    device: &D,
    request: Request<'_>,
    output: &mut [u8],
    profile: ProfileKind,
) -> Result<usize, CipError> {
    ensure_empty(request.data)?;
    let attr_id = request
        .path
        .attribute
        .ok_or(CipError::PathDestinationUnknown)?;
    match attr_id {
        attr::gas_calibration::GAS_STD_NUMBER | attr::gas_calibration::VALID_SENSOR_INSTANCE => {
            match device.read_standard(request.path) {
                Ok(val) => val.encode(profile, output),
                Err(CipError::AttributeNotSupported) => write_value(output, &0u16.to_le_bytes()),
                Err(err) => Err(err),
            }
        }
        _ => device.read_standard(request.path)?.encode(profile, output),
    }
}

fn dispatch_gas_calibration_set<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
) -> Result<usize, CipError> {
    let attr_id = request
        .path
        .attribute
        .ok_or(CipError::PathDestinationUnknown)?;
    match attr_id {
        attr::gas_calibration::GAS_STD_NUMBER | attr::gas_calibration::VALID_SENSOR_INSTANCE => {
            Err(CipError::AttributeNotSettable)
        }
        attr::gas_calibration::SUBCLASS => {
            let _ = device.read_standard(request.path)?;
            Err(CipError::AttributeNotSettable)
        }
        attr::gas_calibration::CALIBRATION_DATE
        | attr::gas_calibration::CALIBRATION_GAS_NUMBER
        | attr::gas_calibration::GAS_CORRECTION_FACTOR
        | attr::gas_calibration::CALIBRATION_PRESSURE
        | attr::gas_calibration::CALIBRATION_TEMPERATURE => {
            if device.read_standard(request.path).is_ok() {
                Err(CipError::AttributeNotSettable)
            } else {
                Err(CipError::AttributeNotSupported)
            }
        }
        attr::gas_calibration::GAS_SYMBOL => {
            let text = decode_short_string(request.data)?;
            write_standard_or_ro(device, request.path, StandardValue::ShortString(text))
        }
        attr::gas_calibration::FULL_SCALE => {
            let fs = GasFullScale::decode(request.data)?;
            write_standard_or_ro(device, request.path, StandardValue::GasFullScale(fs))
        }
        attr::gas_calibration::ADDITIONAL_SCALER => {
            let scaler = decode_f32(request.data)?;
            write_standard_or_ro(device, request.path, StandardValue::Real(scaler))
        }
        _ => {
            let val = StandardValue::bytes(request.data)?;
            write_standard_or_ro(device, request.path, val)
        }
    }
}

pub(super) fn dispatch_gas_calibration<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    profile: ProfileKind,
) -> Result<usize, CipError> {
    ensure_gas_calibration_instance(device, request.path.instance)?;
    match request.service {
        service::GET_ATTRIBUTE_SINGLE => {
            dispatch_gas_calibration_get(device, request, output, profile)
        }
        service::SET_ATTRIBUTE_SINGLE => dispatch_gas_calibration_set(device, request),
        _ => Err(CipError::ServiceNotSupported),
    }
}
