//! Wire validation for S-series attributes implemented by application hooks.
//! The same shape rules apply to typed values and pre-encoded byte sequences.

use super::{
    GasFullScale, ProfileKind, StandardValue, decode_bool, decode_usint, write_standard_or_ro,
};
use crate::assembly::check_exact_len;
use crate::numeric::{DataType, NumericState, decode_f32};
use crate::protocol::class_id::{ACTUATOR, CONTROLLER, GAS_CALIBRATION, SENSOR, SUPERVISOR};
use crate::{DeviceCapabilities, SemiconductorDevice};
use devicenet_core::{CipError, ObjectPath};

// Tables 5A-36.2 and 5A-37.2. Offset-A defaults to INT and gains to REAL,
// independently of the current process representation.
fn selector<D: SemiconductorDevice + ?Sized>(
    device: &D,
    path: ObjectPath,
    attribute: u16,
    default: u8,
) -> Result<u8, CipError> {
    let selector = ObjectPath::attribute(path.class, path.instance, attribute);
    match device.read_standard(selector) {
        Ok(StandardValue::Usint(code)) => Ok(code),
        Ok(StandardValue::Bytes(raw)) => {
            decode_usint(raw.as_slice()).map_err(|_width| CipError::InvalidAttributeValue)
        }
        Ok(_) => Err(CipError::InvalidAttributeValue),
        Err(CipError::AttributeNotSupported) => Ok(default),
        Err(err) => Err(err),
    }
}

fn scalar(format: DataType, data: &[u8]) -> Result<(), CipError> {
    match format {
        DataType::Int => check_exact_len(data.len(), 2),
        DataType::Real => decode_f32(data).map(|_| ()),
    }
}

fn bounded(data: &[u8], max: u8) -> Result<(), CipError> {
    if decode_usint(data)? > max {
        return Err(CipError::InvalidAttributeValue);
    }
    Ok(())
}

fn short_string(data: &[u8], ascii: Option<usize>) -> Result<(), CipError> {
    let (&count, text) = data.split_first().ok_or(CipError::NotEnoughData)?;
    check_exact_len(text.len(), usize::from(count))?;
    if let Some(limit) = ascii
        && (text.iter().any(|byte| !byte.is_ascii()) || text.len() > limit)
    {
        return Err(CipError::InvalidAttributeValue);
    }
    Ok(())
}

// The attribute numbers below follow Tables 5A-35.2 through 5A-39.2,
// 5A-36.11 (flow diagnostics) and 5A-39.6 (standard T & P).
fn validate<D: SemiconductorDevice + ?Sized>(
    device: &D,
    numeric: &mut NumericState,
    caps: DeviceCapabilities,
    path: ObjectPath,
    data: &[u8],
) -> Result<(), CipError> {
    let attribute = path.attribute.ok_or(CipError::PathDestinationUnknown)?;
    match (path.class, attribute) {
        (_, 1) => check_exact_len(data.len(), 1),
        (SUPERVISOR, 15 | 16 | 22 | 24)
        | (SENSOR, 5 | 8 | 9 | 27..=29)
        | (ACTUATOR, 8 | 9)
        | (CONTROLLER, 11 | 12) => decode_bool(data).map(|_| ()),
        (SUPERVISOR, 17) => check_exact_len(data.len(), 6),
        (SUPERVISOR, 18) => bounded(data, 2),
        (SUPERVISOR, 19..=21 | 25)
        | (SENSOR, 20 | 24 | 31)
        | (CONTROLLER, 13 | 15)
        | (GAS_CALIBRATION, 8 | 9)
        | (_, 99) => check_exact_len(data.len(), 2),
        (SUPERVISOR, 23) | (CONTROLLER, 19) | (SENSOR, 96) => check_exact_len(data.len(), 4),
        (SENSOR, 95) => check_exact_len(data.len(), 8),
        (SENSOR, 25) | (CONTROLLER, 5) => bounded(data, 4),
        (ACTUATOR, 21) | (CONTROLLER, 17) => bounded(data, 3),
        (SENSOR, 36) => bounded(data, 1),
        (SENSOR, 37) => short_string(data, Some(20)),
        (SENSOR, 11 | 13) | (ACTUATOR, 12) => DataType::try_from(decode_usint(data)?).map(|_| ()),
        (SENSOR, 12) => scalar(
            DataType::try_from(selector(device, path, 11, DataType::Int.as_u8())?)?,
            data,
        ),
        (SENSOR, 14 | 15) | (ACTUATOR, 13 | 14) => {
            let id = if path.class == SENSOR { 13 } else { 12 };
            scalar(
                DataType::try_from(selector(device, path, id, DataType::Real.as_u8())?)?,
                data,
            )
        }
        (SENSOR, 34) => match selector(device, path, 36, 0)? {
            0 => scalar(
                numeric.current(device, caps, path.class, path.instance)?,
                data,
            ),
            1 => check_exact_len(data.len(), 2),
            _ => Err(CipError::InvalidAttributeValue),
        },
        (SENSOR, 10 | 16..=19 | 21..=23 | 26 | 32..=33)
        | (ACTUATOR, 10 | 11 | 15..=20 | 22)
        | (CONTROLLER, 14 | 16 | 18) => scalar(
            numeric.current(device, caps, path.class, path.instance)?,
            data,
        ),
        (SENSOR, 30) | (GAS_CALIBRATION, 7 | 10 | 95 | 96) => decode_f32(data).map(|_| ()),
        (GAS_CALIBRATION, 5) => short_string(data, None),
        (GAS_CALIBRATION, 6) => GasFullScale::decode(data).map(|_| ()),
        // Attribute lists, status bitmaps and vendor-defined payloads.
        _ => Ok(()),
    }
}

pub(super) fn read<D: SemiconductorDevice + ?Sized>(
    device: &D,
    numeric: &mut NumericState,
    caps: DeviceCapabilities,
    profile: ProfileKind,
    path: ObjectPath,
    output: &mut [u8],
) -> Result<usize, CipError> {
    let length = device.read_standard(path)?.encode(profile, output)?;
    let bytes = output
        .get_mut(..length)
        .ok_or(CipError::ReplyDataTooLarge)?;
    // Tables 5A-36.3, 5A-37.3, 5A-38.3. Reserved bits are never emitted.
    let mask = match (path.class, path.attribute) {
        (SENSOR | ACTUATOR, Some(7)) => Some(0x0f),
        (CONTROLLER, Some(10)) => Some(0x03),
        _ => None,
    };
    if let Some(mask) = mask {
        let [byte] = bytes else {
            return Err(CipError::InvalidAttributeValue);
        };
        *byte &= mask;
    } else {
        // Malformed backend data is not a payload-length error in the GET request.
        validate(device, numeric, caps, path, bytes).map_err(|error| match error {
            CipError::TooMuchData | CipError::NotEnoughData => CipError::InvalidAttributeValue,
            other => other,
        })?;
    }
    Ok(length)
}

pub(super) fn write<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    numeric: &mut NumericState,
    caps: DeviceCapabilities,
    path: ObjectPath,
    data: &[u8],
) -> Result<usize, CipError> {
    // Preserve the raw hook contract, but never hand a malformed SET to the product.
    let _ = device.read_standard(path)?;
    validate(device, numeric, caps, path, data)?;
    write_standard_or_ro(device, path, StandardValue::bytes(data)?)
}
