//! S-Analog Actuator (`0x32`, CIP Vol. 1 Ed. 3.37 §5A-37) instance services.

use devicenet_core::objects::write_value;
use devicenet_core::{
    AttributeServer, CipError, ClassDescriptor, ClassServer, ExplicitError, ObjectPath, Request,
};

use crate::SemiconductorDevice;
use crate::numeric::{DataType, decode_f32, decode_i16, encode_f32};
use crate::protocol::{ActuatorSafeState, attr, class_id};
use crate::{DeviceCapabilities, IntOutputCommand, RealOutputCommand, ValveOverride};

use super::types::StandardValue;
use super::{decode_bool, decode_usint, ensure_actuator_writable, write_standard_or_ro};

pub(crate) struct Actuator;

impl Actuator {
    pub(super) const DESCRIPTOR: ClassDescriptor =
        ClassDescriptor::new(class_id::ACTUATOR, attr::DEFAULT_CLASS_REVISION);
    pub(super) const fn supported(caps: DeviceCapabilities) -> bool {
        caps.supports_actuator()
    }
}

impl<C: super::Context> ClassServer<C> for Actuator {
    const CLASS: ClassDescriptor = Self::DESCRIPTOR;

    fn enabled(ctx: &C) -> bool {
        Self::supported(ctx.capabilities())
    }

    fn class_service(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        super::read_class::<C, Self>(ctx, request, output)
    }

    fn instance_service(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Self::check_instance(ctx, request.path.instance)?;
        Self::attribute_service(ctx, request, output)
    }
}

impl<C: super::Context> AttributeServer<C> for Actuator {
    const MISSING_ATTRIBUTE: CipError = CipError::PathDestinationUnknown;

    fn supports_attribute(_: &C, _instance: u16, id: u16) -> bool {
        matches!(id, 1..=22 | 99) || devicenet_core::classes::is_vendor_attribute(id)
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
            attr::actuator::DATA_UNITS => super::read_data_units(device, path, output),
            attr::actuator::DATA_TYPE => numeric.read_data_type(device, capabilities, path, output),
            attr::actuator::OVERRIDE => {
                let mode = match numeric.current(device, capabilities, class_id::ACTUATOR, 1)? {
                    DataType::Int => device.int_inputs()?.override_mode,
                    DataType::Real => device.real_inputs()?.override_mode,
                };
                write_value(output, &[mode.as_u8()])
            }
            attr::actuator::VALUE => {
                match numeric.current(device, capabilities, class_id::ACTUATOR, 1)? {
                    DataType::Int => write_value(output, &device.int_inputs()?.valve.to_le_bytes()),
                    DataType::Real => encode_f32(device.real_inputs()?.valve, output),
                }
            }
            attr::actuator::STATUS => {
                match super::wire::read(device, numeric, capabilities, profile, path, output) {
                    Err(CipError::AttributeNotSupported) => write_value(output, &[0]),
                    other => other,
                }
            }
            attr::SUBCLASS => Err(CipError::AttributeNotSupported),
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
            attr::actuator::DATA_TYPE => numeric.write_data_type(device, capabilities, path, data),
            attr::actuator::OVERRIDE => {
                let mode = ValveOverride::try_from(decode_usint(data)?)?;
                ensure_actuator_writable(device, numeric.supervisor)?;
                match numeric.current(device, capabilities, class_id::ACTUATOR, 1)? {
                    DataType::Int => {
                        device.apply_int_outputs(IntOutputCommand::Override(mode))?;
                    }
                    DataType::Real => {
                        device.apply_real_outputs(RealOutputCommand::Override(mode))?;
                    }
                }
                Ok(0)
            }
            attr::actuator::VALUE => {
                match numeric.current(device, capabilities, class_id::ACTUATOR, 1)? {
                    DataType::Int => {
                        let valve = decode_i16(data)?;
                        ensure_actuator_writable(device, numeric.supervisor)?;
                        device.apply_int_outputs(IntOutputCommand::Valve(valve))?;
                    }
                    DataType::Real => {
                        let valve = decode_f32(data)?;
                        ensure_actuator_writable(device, numeric.supervisor)?;
                        device.apply_real_outputs(RealOutputCommand::Valve(valve))?;
                    }
                }
                Ok(0)
            }
            // Table 5A-37.2. Attribute list, gain data type and unity gain are Get.
            1 | 2 | 12 | 14 => super::optional_read_only(device, path),
            attr::actuator::STATUS => Err(CipError::AttributeNotSettable),
            attr::SUBCLASS => Err(CipError::AttributeNotSupported),
            attr::actuator::DATA_UNITS => {
                super::write_data_units(device, numeric.supervisor, path, data)
            }
            attr::actuator::ALARM_ENABLE | attr::actuator::WARNING_ENABLE => {
                let _ = device.read_standard(path)?;
                let val = decode_bool(data)?;
                write_standard_or_ro(device, path, StandardValue::Bool(val))
            }
            attr::actuator::SAFE_STATE => {
                let _ = device.read_standard(path)?;
                let state = ActuatorSafeState::try_from(decode_usint(data)?)?;
                write_standard_or_ro(device, path, StandardValue::Usint(state.as_u8()))
            }
            _ => super::wire::write(device, numeric, capabilities, path, data),
        }
        .map_err(Into::into)
    }
}
