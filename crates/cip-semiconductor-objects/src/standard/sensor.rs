//! S-Analog Sensor (`0x31`, CIP Vol. 1 Ed. 3.37 §5A-36) explicit dispatch and calibration.

use devicenet_core::objects::write_value;
use devicenet_core::{
    AttributeServer, CipError, ClassDescriptor, ClassServer, ExplicitError, InstanceStats,
    ObjectPath, Request,
};

use crate::numeric::{DataType, decode_f32, decode_i16, encode_f32};
use crate::protocol::{
    SensorSafeState, SensorSubclass, attr, class_id, s_service, sensor_instance,
};
use crate::{
    DeviceCapabilities, ProcessInputs, SemiconductorDevice, SensorCalibrationCommand,
    SensorCalibrationValue,
};

use super::types::StandardValue;
use super::{decode_bool, decode_uint, decode_usint, write_standard_or_ro};

fn validate_gas_cal_instance<D: SemiconductorDevice + ?Sized>(
    device: &D,
    sensor_inst: u16,
    cal_id: u16,
) -> Result<(), CipError> {
    if cal_id == 0 {
        return Ok(());
    }
    // Vol. 1 §5A-36.3.11 and §5A-39.3.2. Sensor ID zero denotes no valid sensor.
    match super::gas_cal::valid_sensor(device, cal_id) {
        Ok(id) if id == sensor_inst => Ok(()),
        Ok(_) | Err(CipError::ObjectDoesNotExist) => Err(CipError::InvalidAttributeValue),
        Err(err) => Err(err),
    }
}

// Vol. 1 Ed. 3.37 Tables 5A-36.8 and 5A-36.9. Only Zero_Adjust allows an
// omitted target. Both services use the same active format as the Value attribute.
fn calibration_target(fmt: DataType, data: &[u8]) -> Result<SensorCalibrationValue, CipError> {
    match fmt {
        DataType::Int => decode_i16(data).map(SensorCalibrationValue::Int),
        DataType::Real => decode_f32(data).map(SensorCalibrationValue::Real),
    }
}

fn sensor_value<T: Copy>(inputs: &ProcessInputs<T>, instance: u16) -> Result<T, CipError> {
    match instance {
        sensor_instance::MASSFLOW => Ok(inputs.flow),
        sensor_instance::PRESSURE => Ok(inputs.upstream_sample()?.pressure),
        sensor_instance::TEMPERATURE => Ok(inputs.upstream_sample()?.temperature),
        _ => Err(CipError::ObjectDoesNotExist),
    }
}

pub(crate) struct Sensor;

impl Sensor {
    pub(super) const DESCRIPTOR: ClassDescriptor =
        ClassDescriptor::new(class_id::SENSOR, attr::DEFAULT_CLASS_REVISION);
    pub(super) const fn supported(_: DeviceCapabilities) -> bool {
        true
    }
}

impl<C: super::Context> ClassServer<C> for Sensor {
    const CLASS: ClassDescriptor = Self::DESCRIPTOR;

    fn enabled(ctx: &C) -> bool {
        Self::supported(ctx.capabilities())
    }

    fn instance_exists(ctx: &C, instance: u16) -> bool {
        (1..=ctx.profile().sensors()).contains(&instance)
    }

    fn instance_stats(ctx: &C) -> Result<InstanceStats, CipError> {
        let sensors = ctx.profile().sensors();
        Ok(InstanceStats::contiguous(sensors))
    }

    fn class_service(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        super::read_class::<C, Self>(ctx, request, output)
    }

    #[cfg_attr(target_arch = "arm", inline(never))]
    fn instance_service(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let instance = request.path.instance;
        Self::check_instance(ctx, instance)?;
        if !matches!(
            request.service,
            s_service::SENSOR_ZERO_ADJUST | s_service::SENSOR_GAIN_ADJUST
        ) {
            return Self::attribute_service(ctx, request, output);
        }
        if request.path.attribute.is_some() {
            return Err(CipError::PathSegmentError.into());
        }
        let caps = ctx.capabilities();
        let (device, numeric) = ctx.split();
        let fmt = numeric.current(device, caps, class_id::SENSOR, instance)?;
        let command = if request.service == s_service::SENSOR_ZERO_ADJUST {
            let target = if request.data.is_empty() {
                None
            } else {
                Some(calibration_target(fmt, request.data)?)
            };
            SensorCalibrationCommand::ZeroAdjust { instance, target }
        } else {
            SensorCalibrationCommand::GainAdjust {
                instance,
                target: calibration_target(fmt, request.data)?,
            }
        };
        device.calibrate_sensor(command)?;
        Ok(0)
    }
}

impl<C: super::Context> AttributeServer<C> for Sensor {
    const MISSING_ATTRIBUTE: CipError = CipError::PathDestinationUnknown;

    fn supports_attribute(_: &C, instance: u16, id: u16) -> bool {
        matches!(id, 1..=37 | 99)
            || (instance == sensor_instance::MASSFLOW && matches!(id, 95 | 96))
            || devicenet_core::classes::is_vendor_attribute(id)
    }

    fn get_attribute(
        ctx: &mut C,
        instance: u16,
        attr_id: u16,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let path = ObjectPath::attribute(Self::DESCRIPTOR.id, instance, attr_id);
        let capabilities = ctx.capabilities();
        let profile = ctx.profile();
        let (device, numeric) = ctx.split();
        match attr_id {
            attr::sensor::DATA_UNITS => super::read_data_units(device, path, output),
            attr::sensor::DATA_TYPE => numeric.read_data_type(device, capabilities, path, output),
            attr::sensor::VALUE => {
                match numeric.current(device, capabilities, class_id::SENSOR, instance)? {
                    DataType::Int => write_value(
                        output,
                        &sensor_value(&device.int_inputs()?, instance)?.to_le_bytes(),
                    ),
                    DataType::Real => {
                        encode_f32(sensor_value(&device.real_inputs()?, instance)?, output)
                    }
                }
            }
            attr::sensor::ACTIVE_GAS_CAL_INSTANCE => {
                if !capabilities.supports_gas_calibration() {
                    return Err(CipError::AttributeNotSupported.into());
                }
                let id = match device.read_standard(path) {
                    Ok(StandardValue::Uint(id)) => id,
                    Ok(StandardValue::Usint(id)) => u16::from(id),
                    Ok(_) => return Err(CipError::InvalidAttributeValue.into()),
                    Err(CipError::AttributeNotSupported) => 0,
                    Err(err) => return Err(err.into()),
                };
                validate_gas_cal_instance(device, instance, id)?;
                write_value(output, &id.to_le_bytes())
            }
            // Tables 6-29.2 and 6-39.2 fix Flow Diagnostics on instance 1.
            attr::sensor::SUBCLASS if instance == sensor_instance::MASSFLOW => write_value(
                output,
                &SensorSubclass::FlowDiagnostics.as_u16().to_le_bytes(),
            ),
            attr::sensor::SUBCLASS => Err(CipError::AttributeNotSupported),
            _ => super::wire::read(device, numeric, capabilities, profile, path, output),
        }
        .map_err(Into::into)
    }

    fn set_attribute(
        ctx: &mut C,
        instance: u16,
        attr_id: u16,
        data: &[u8],
        _output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let path = ObjectPath::attribute(Self::DESCRIPTOR.id, instance, attr_id);
        let capabilities = ctx.capabilities();
        let (device, numeric) = ctx.split();
        match attr_id {
            attr::sensor::DATA_TYPE => numeric.write_data_type(device, capabilities, path, data),
            attr::sensor::ACTIVE_GAS_CAL_INSTANCE => {
                if !capabilities.supports_gas_calibration() {
                    return Err(CipError::AttributeNotSupported.into());
                }
                let id = decode_uint(data)?;
                validate_gas_cal_instance(device, instance, id)?;
                device.write_standard(path, StandardValue::Uint(id))?;
                Ok(0)
            }
            attr::sensor::SUBCLASS => {
                if instance == 1 {
                    Err(CipError::AttributeNotSettable)
                } else {
                    Err(CipError::AttributeNotSupported)
                }
            }
            attr::sensor::DATA_UNITS => {
                super::write_data_units(device, numeric.supervisor, path, data)
            }
            attr::sensor::ALARM_ENABLE | attr::sensor::WARNING_ENABLE => {
                let _ = device.read_standard(path)?;
                let val = decode_bool(data)?;
                write_standard_or_ro(device, path, StandardValue::Bool(val))
            }
            attr::sensor::SAFE_STATE => {
                let _ = device.read_standard(path)?;
                let state = SensorSafeState::try_from(decode_usint(data)?)?;
                write_standard_or_ro(device, path, StandardValue::Usint(state.as_u8()))
            }
            // Table 5A-36.2. Protect required Get and optional Get attributes.
            attr::sensor::READING_VALID | attr::sensor::VALUE | attr::sensor::STATUS => {
                Err(CipError::AttributeNotSettable)
            }
            1 | 2 | 10 | 11 | 13 | 15 | 28 | 30 | 32 | 33 => {
                super::optional_read_only(device, path)
            }
            _ => super::wire::write(device, numeric, capabilities, path, data),
        }
        .map_err(Into::into)
    }
}
