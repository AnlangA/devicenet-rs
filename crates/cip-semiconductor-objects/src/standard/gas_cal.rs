//! S-Gas Calibration (`0x34`, CIP Vol. 1 Ed. 3.37 §5A-39) instance explicit dispatch.

use devicenet_core::objects::write_value;
use devicenet_core::protocol::{attr as core_attr, service};
use devicenet_core::{
    AttributeServer, CipError, ClassDescriptor, ClassServer, ExplicitError, InstanceStats,
    ObjectPath, Request,
};

use crate::assembly::check_exact_len;
use crate::numeric::decode_f32;
use crate::protocol::{attr, class_id, limits, s_service};
use crate::{DeviceCapabilities, SemiconductorDevice};

use super::types::{GasCalibrationEntry, GasFullScale, ShortText, StandardValue};
use super::{decode_uint, ensure_empty, write_standard_or_ro};

/// Checks a nonzero S-Gas Calibration instance using the standard object's lookup rules.
///
/// An application-provided list is authoritative even when empty or sparse. Without a
/// list, only instance 1 exists, as reported by [`SemiconductorDevice::visit_gas_calibrations`].
///
/// # Errors
///
/// Returns [`CipError::ObjectDoesNotExist`] for a missing instance or propagates a
/// failure while enumerating the application's slots.
pub fn ensure_gas_calibration_instance<D: SemiconductorDevice + ?Sized>(
    device: &D,
    instance: u16,
) -> Result<(), CipError> {
    lookup(device, instance).map(|_| ())
}

// Ok(None) identifies the one implicit slot for an application without a table.
// Returning the entry makes a GET and Sensor attr 35 use the exact same row as
// Get_All_Instances, with a single pass over the potentially changing backend.
fn lookup<D: SemiconductorDevice + ?Sized>(
    device: &D,
    instance: u16,
) -> Result<Option<GasCalibrationEntry>, CipError> {
    if instance == 0 {
        return Err(CipError::ObjectDoesNotExist);
    }
    let mut found = None;
    let provided = device.visit_gas_calibrations(&mut |entry| {
        if entry.instance == instance {
            found = Some(if found.is_none() {
                Ok(entry)
            } else {
                Err(CipError::InvalidAttributeValue)
            });
        }
    })?;
    if provided {
        found.ok_or(CipError::ObjectDoesNotExist)?.map(Some)
    } else if instance == 1 {
        Ok(None)
    } else {
        Err(CipError::ObjectDoesNotExist)
    }
}

pub(super) fn valid_sensor<D: SemiconductorDevice + ?Sized>(
    device: &D,
    instance: u16,
) -> Result<u16, CipError> {
    if let Some(entry) = lookup(device, instance)? {
        Ok(entry.valid_sensor_instance)
    } else {
        default_uint(device, attr::gas_calibration::VALID_SENSOR_INSTANCE)
    }
}

fn decode_short_string(data: &[u8]) -> Result<ShortText, CipError> {
    let (&str_len, rest) = data.split_first().ok_or(CipError::NotEnoughData)?;
    let expected = usize::from(str_len);
    if expected > ShortText::MAX_LEN {
        return Err(CipError::InvalidAttributeValue);
    }
    check_exact_len(rest.len(), expected)?;
    ShortText::from_latin1(rest)
}

// Attribute 3 and 4 are required UINTs and both default to zero (Table 5A-39.2).
fn default_uint<D: SemiconductorDevice + ?Sized>(
    device: &D,
    attribute: u16,
) -> Result<u16, CipError> {
    let path = ObjectPath::attribute(class_id::GAS_CALIBRATION, 1, attribute);
    match device.read_standard(path) {
        Ok(StandardValue::Uint(value)) => Ok(value),
        Ok(StandardValue::Usint(value)) => Ok(u16::from(value)),
        Ok(StandardValue::Bytes(raw)) => {
            decode_uint(raw.as_slice()).map_err(|_length| CipError::InvalidAttributeValue)
        }
        Ok(_) => Err(CipError::InvalidAttributeValue),
        Err(CipError::AttributeNotSupported) => Ok(0),
        Err(err) => Err(err),
    }
}

fn dispatch_gas_calibration_list<D: SemiconductorDevice + ?Sized>(
    device: &D,
    sensors: u16,
    output: &mut [u8],
) -> Result<usize, CipError> {
    let (header, entries) = output
        .split_at_mut_checked(2)
        .ok_or(CipError::ReplyDataTooLarge)?;
    let mut count = 0u16;
    let mut max = 0u16;
    let mut error = None;
    let mut push = |entry: GasCalibrationEntry| {
        if error.is_some() {
            return;
        }
        if entry.valid_sensor_instance > sensors {
            error = Some(CipError::InvalidAttributeValue);
            return;
        }
        let Some(next) = count.checked_add(1) else {
            error = Some(CipError::ReplyDataTooLarge);
            return;
        };
        match entry.append(entries, count, &mut max) {
            Ok(()) => count = next,
            Err(err) => error = Some(err),
        }
    };
    if !device.visit_gas_calibrations(&mut push)? {
        // Table 5A-39.4 lists every available instance. A backend with no
        // enumerator exposes the same default instance 1 as class attributes 2/3.
        push(GasCalibrationEntry {
            instance: 1,
            gas_standard_number: default_uint(device, attr::gas_calibration::GAS_STD_NUMBER)?,
            valid_sensor_instance: default_uint(
                device,
                attr::gas_calibration::VALID_SENSOR_INSTANCE,
            )?,
        });
    }
    if let Some(error) = error {
        return Err(error);
    }
    header.copy_from_slice(&count.to_le_bytes());
    Ok(2 + usize::from(count) * limits::GAS_LIST_ENTRY_BYTES)
}

pub(crate) struct GasCalibration;

impl GasCalibration {
    pub(super) const DESCRIPTOR: ClassDescriptor =
        ClassDescriptor::new(class_id::GAS_CALIBRATION, attr::DEFAULT_CLASS_REVISION);
    pub(super) const fn supported(caps: DeviceCapabilities) -> bool {
        caps.supports_gas_calibration()
    }
}

impl<C: super::Context> ClassServer<C> for GasCalibration {
    const CLASS: ClassDescriptor = Self::DESCRIPTOR;

    fn enabled(ctx: &C) -> bool {
        Self::supported(ctx.capabilities())
    }

    fn check_instance(ctx: &C, instance: u16) -> Result<(), CipError> {
        ensure_gas_calibration_instance(ctx.device(), instance)
    }

    fn instance_exists(ctx: &C, instance: u16) -> bool {
        Self::check_instance(ctx, instance).is_ok()
    }

    fn instance_stats(ctx: &C) -> Result<InstanceStats, CipError> {
        const TRACKED_CAPACITY: usize = 64;
        let mut stats = InstanceStats::default();
        let mut seen = [0u16; TRACKED_CAPACITY];
        let mut tracked = 0usize;
        let mut error = None;
        let provided = ctx.device().visit_gas_calibrations(&mut |entry| {
            if error.is_some() {
                return;
            }
            let instance = entry.instance;
            if instance == 0
                || (instance <= stats.max
                    && (seen.iter().take(tracked).any(|&id| id == instance)
                        || tracked >= TRACKED_CAPACITY))
            {
                error = Some(CipError::InvalidAttributeValue);
                return;
            }
            if let Some(slot) = seen.get_mut(tracked) {
                *slot = instance;
                tracked += 1;
            }
            let Some(next) = stats.count.checked_add(1) else {
                error = Some(CipError::ResourceUnavailable);
                return;
            };
            stats.count = next;
            stats.max = stats.max.max(instance);
        })?;
        if let Some(err) = error {
            return Err(err);
        }
        Ok(if provided {
            stats
        } else {
            InstanceStats::contiguous(1)
        })
    }

    fn class_service(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        // Vol. 1 Ed. 3.37 Tables 5A-39.3 and 5A-39.4.
        match request.service {
            s_service::GAS_CAL_GET_ALL_INSTANCES => {
                if request.path.attribute.is_some() {
                    return Err(CipError::PathSegmentError.into());
                }
                ensure_empty(request.data)?;
                return Ok(dispatch_gas_calibration_list(
                    ctx.device(),
                    ctx.profile().sensors(),
                    output,
                )?);
            }
            service::SET_ATTRIBUTE_SINGLE => {
                let attr = request
                    .path
                    .attribute
                    .ok_or(CipError::PathDestinationUnknown)?;
                if matches!(
                    attr,
                    core_attr::CLASS_REVISION
                        | core_attr::CLASS_MAX_INSTANCE
                        | core_attr::CLASS_NUM_INSTANCES
                ) {
                    return Err(CipError::AttributeNotSettable.into());
                }
                if matches!(attr, 4..=7 | 99) || devicenet_core::classes::is_vendor_attribute(attr)
                {
                    return super::optional_read_only(ctx.device(), request.path)
                        .map_err(Into::into);
                }
                return Err(CipError::AttributeNotSupported.into());
            }
            _ => {}
        }
        super::read_class::<C, Self>(ctx, request, output)
    }

    fn instance_service(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        // A well-formed GET resolves its instance inside get_attribute so that
        // the required UINTs can be read directly from the same gas table row.
        // Other requests still check the instance before payload/service errors.
        if request.service != service::GET_ATTRIBUTE_SINGLE
            || !request.data.is_empty()
            || !matches!(
                request.path.attribute,
                Some(attr) if Self::supports_attribute(ctx, request.path.instance, attr)
            )
        {
            Self::check_instance(ctx, request.path.instance)?;
        }
        Self::attribute_service(ctx, request, output)
    }
}

impl<C: super::Context> AttributeServer<C> for GasCalibration {
    const MISSING_ATTRIBUTE: CipError = CipError::PathDestinationUnknown;

    fn supports_attribute(_: &C, _instance: u16, id: u16) -> bool {
        matches!(id, 1..=10 | 95 | 96 | 99) || devicenet_core::classes::is_vendor_attribute(id)
    }

    fn get_attribute(
        ctx: &mut C,
        instance: u16,
        attr_id: u16,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let profile = ctx.profile();
        let capabilities = ctx.capabilities();
        let (device, numeric) = ctx.split();
        let slot = lookup(device, instance)?;
        let value = match attr_id {
            attr::gas_calibration::GAS_STD_NUMBER => slot.map(|entry| entry.gas_standard_number),
            attr::gas_calibration::VALID_SENSOR_INSTANCE => {
                slot.map(|entry| entry.valid_sensor_instance)
            }
            _ => {
                let path = ObjectPath::attribute(Self::DESCRIPTOR.id, instance, attr_id);
                return super::wire::read(device, numeric, capabilities, profile, path, output)
                    .map_err(Into::into);
            }
        };
        let uint = value.map_or_else(|| default_uint(device, attr_id), Ok)?;
        if attr_id == attr::gas_calibration::VALID_SENSOR_INSTANCE && uint > profile.sensors() {
            return Err(CipError::InvalidAttributeValue.into());
        }
        Ok(write_value(output, &uint.to_le_bytes())?)
    }

    fn set_attribute(
        ctx: &mut C,
        instance: u16,
        attr_id: u16,
        data: &[u8],
        _output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let path = ObjectPath::attribute(Self::DESCRIPTOR.id, instance, attr_id);
        let (device, _) = ctx.split();
        match attr_id {
            attr::gas_calibration::GAS_STD_NUMBER
            | attr::gas_calibration::VALID_SENSOR_INSTANCE => Err(CipError::AttributeNotSettable),
            // Tables 5A-39.2 and 5A-39.6.
            1
            | 2
            | attr::gas_calibration::SUBCLASS
            | attr::gas_calibration::CALIBRATION_DATE
            | attr::gas_calibration::CALIBRATION_GAS_NUMBER
            | attr::gas_calibration::GAS_CORRECTION_FACTOR
            | attr::gas_calibration::CALIBRATION_PRESSURE
            | attr::gas_calibration::CALIBRATION_TEMPERATURE => {
                super::optional_read_only(device, path)
            }
            attr::gas_calibration::GAS_SYMBOL => {
                let text = decode_short_string(data)?;
                write_standard_or_ro(device, path, StandardValue::ShortString(text))
            }
            attr::gas_calibration::FULL_SCALE => {
                let fs = GasFullScale::decode(data)?;
                write_standard_or_ro(device, path, StandardValue::GasFullScale(fs))
            }
            attr::gas_calibration::ADDITIONAL_SCALER => {
                let scaler = decode_f32(data)?;
                write_standard_or_ro(device, path, StandardValue::Real(scaler))
            }
            _ => {
                let val = StandardValue::bytes(data)?;
                write_standard_or_ro(device, path, val)
            }
        }
        .map_err(Into::into)
    }
}
