//! S-Analog Sensor (`0x31`, CIP Vol. 1 Ed. 3.37 §5A-36) explicit dispatch and calibration.

use devicenet_core::objects::write_value;
use devicenet_core::protocol::service;
use devicenet_core::{CipError, ObjectPath, Request};

use crate::numeric::{DataType, decode_f32, decode_i16};
use crate::protocol::{SensorSafeState, SensorSubclass, attr, class_id, s_service};
use crate::{
    DeviceCapabilities, SemiconductorDevice, SensorCalibrationCommand, SensorCalibrationValue,
    unsupported_instance,
};

use super::types::{GasListLookup, ProfileKind, StandardValue, lookup_gas_calibration_sensor};
use super::{decode_bool, decode_uint, decode_usint, ensure_empty, write_standard_or_ro};

#[derive(Clone, Copy)]
enum SensorCalMismatchError {
    Conflict,
    InvalidValue,
}

impl SensorCalMismatchError {
    const fn into_cip(self) -> CipError {
        match self {
            Self::Conflict => CipError::ObjectStateConflict,
            Self::InvalidValue => CipError::InvalidAttributeValue,
        }
    }
}

fn validate_gas_cal_instance<D: SemiconductorDevice + ?Sized>(
    device: &D,
    sensor_inst: u16,
    cal_id: u16,
    mismatch: SensorCalMismatchError,
) -> Result<(), CipError> {
    if cal_id == 0 {
        return Ok(());
    }
    match device.read_standard(ObjectPath::attribute(
        class_id::GAS_CALIBRATION,
        cal_id,
        attr::gas_calibration::VALID_SENSOR_INSTANCE,
    )) {
        Ok(StandardValue::Uint(s)) => {
            if s == sensor_inst {
                Ok(())
            } else {
                Err(mismatch.into_cip())
            }
        }
        Ok(StandardValue::Usint(s)) => {
            if u16::from(s) == sensor_inst {
                Ok(())
            } else {
                Err(mismatch.into_cip())
            }
        }
        Ok(_) | Err(CipError::ObjectDoesNotExist) => Err(CipError::InvalidAttributeValue),
        Err(CipError::AttributeNotSupported) => {
            match lookup_gas_calibration_sensor(device, cal_id)? {
                GasListLookup::FoundSensor(s) if s == sensor_inst => Ok(()),
                GasListLookup::FoundSensor(_) => Err(mismatch.into_cip()),
                GasListLookup::NotFound => Err(CipError::InvalidAttributeValue),
                GasListLookup::NotProvided => {
                    if cal_id == 1 {
                        Ok(())
                    } else {
                        Err(CipError::InvalidAttributeValue)
                    }
                }
            }
        }
        Err(err) => Err(err),
    }
}

pub(crate) fn dispatch_sensor_calibration<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    fmt: DataType,
) -> Result<usize, CipError> {
    let instance = request.path.instance;
    match request.service {
        s_service::SENSOR_ZERO_ADJUST => {
            let target = if request.data.is_empty() {
                None
            } else {
                Some(match fmt {
                    DataType::Int => SensorCalibrationValue::Int(decode_i16(request.data)?),
                    DataType::Real => SensorCalibrationValue::Real(decode_f32(request.data)?),
                })
            };
            device.calibrate_sensor(SensorCalibrationCommand::ZeroAdjust { instance, target })?;
            Ok(0)
        }
        s_service::SENSOR_GAIN_ADJUST => {
            let target = match fmt {
                DataType::Int => SensorCalibrationValue::Int(decode_i16(request.data)?),
                DataType::Real => SensorCalibrationValue::Real(decode_f32(request.data)?),
            };
            device.calibrate_sensor(SensorCalibrationCommand::GainAdjust { instance, target })?;
            Ok(0)
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn dispatch_sensor_get<D: SemiconductorDevice + ?Sized>(
    device: &D,
    request: Request<'_>,
    output: &mut [u8],
    capabilities: DeviceCapabilities,
    profile: ProfileKind,
) -> Result<usize, CipError> {
    ensure_empty(request.data)?;
    let attr_id = request
        .path
        .attribute
        .ok_or(CipError::PathDestinationUnknown)?;
    match attr_id {
        attr::sensor::ACTIVE_GAS_CAL_INSTANCE => {
            if !capabilities.supports_gas_calibration() {
                return Err(CipError::AttributeNotSupported);
            }
            let id = match device.read_standard(request.path) {
                Ok(StandardValue::Uint(id)) => id,
                Ok(StandardValue::Usint(id)) => u16::from(id),
                Ok(_) => return Err(CipError::InvalidAttributeValue),
                Err(CipError::AttributeNotSupported) => 0,
                Err(err) => return Err(err),
            };
            validate_gas_cal_instance(
                device,
                request.path.instance,
                id,
                SensorCalMismatchError::InvalidValue,
            )?;
            write_value(output, &id.to_le_bytes())
        }
        attr::sensor::SUBCLASS => {
            if request.path.instance == 1 {
                match device.read_standard(request.path) {
                    Ok(val) => val.encode(profile, output),
                    Err(CipError::AttributeNotSupported) => write_value(
                        output,
                        &SensorSubclass::FlowDiagnostics.as_u16().to_le_bytes(),
                    ),
                    Err(err) => Err(err),
                }
            } else {
                Err(CipError::AttributeNotSupported)
            }
        }
        _ => device.read_standard(request.path)?.encode(profile, output),
    }
}

fn dispatch_sensor_set<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    capabilities: DeviceCapabilities,
) -> Result<usize, CipError> {
    let attr_id = request
        .path
        .attribute
        .ok_or(CipError::PathDestinationUnknown)?;
    match attr_id {
        attr::sensor::ACTIVE_GAS_CAL_INSTANCE => {
            if !capabilities.supports_gas_calibration() {
                return Err(CipError::AttributeNotSupported);
            }
            let id = decode_uint(request.data)?;
            validate_gas_cal_instance(
                device,
                request.path.instance,
                id,
                SensorCalMismatchError::Conflict,
            )?;
            device.write_standard(request.path, StandardValue::Uint(id))?;
            Ok(0)
        }
        attr::sensor::SUBCLASS => {
            if request.path.instance == 1 {
                Err(CipError::AttributeNotSettable)
            } else {
                Err(CipError::AttributeNotSupported)
            }
        }
        attr::sensor::DATA_UNITS => {
            let units = decode_uint(request.data)?;
            write_standard_or_ro(device, request.path, StandardValue::Uint(units))
        }
        attr::sensor::ALARM_ENABLE | attr::sensor::WARNING_ENABLE => {
            let _ = device.read_standard(request.path)?;
            let val = decode_bool(request.data)?;
            write_standard_or_ro(device, request.path, StandardValue::Bool(val))
        }
        attr::sensor::SAFE_STATE => {
            let _ = device.read_standard(request.path)?;
            let state = SensorSafeState::try_from(decode_usint(request.data)?)?;
            write_standard_or_ro(device, request.path, StandardValue::Usint(state.as_u8()))
        }
        attr::sensor::STATUS => Err(CipError::AttributeNotSettable),
        attr::sensor::READING_VALID => {
            if device.read_standard(request.path).is_ok() {
                Err(CipError::AttributeNotSettable)
            } else {
                Err(CipError::AttributeNotSupported)
            }
        }
        _ => {
            let val = StandardValue::bytes(request.data)?;
            write_standard_or_ro(device, request.path, val)
        }
    }
}

pub(super) fn dispatch_sensor<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    capabilities: DeviceCapabilities,
    profile: ProfileKind,
) -> Result<usize, CipError> {
    if request.path.instance > profile.sensors() {
        return Err(unsupported_instance(request.path.instance));
    }

    if matches!(
        request.service,
        s_service::SENSOR_ZERO_ADJUST | s_service::SENSOR_GAIN_ADJUST
    ) {
        let fmt = if capabilities.supports_real()
            && let Ok(StandardValue::Usint(raw)) = device.read_standard(ObjectPath::attribute(
                class_id::SENSOR,
                request.path.instance,
                attr::sensor::DATA_TYPE,
            )) {
            DataType::try_from(raw)?
        } else {
            DataType::Int
        };
        return dispatch_sensor_calibration(device, request, fmt);
    }

    match request.service {
        service::GET_ATTRIBUTE_SINGLE => {
            dispatch_sensor_get(device, request, output, capabilities, profile)
        }
        service::SET_ATTRIBUTE_SINGLE => dispatch_sensor_set(device, request, capabilities),
        _ => Err(CipError::ServiceNotSupported),
    }
}
