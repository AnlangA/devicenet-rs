//! S-Single-Stage Controller (`0x33`, CIP Vol. 1 Ed. 3.37 §5A-38) instance services.

use devicenet_core::objects::write_value;
use devicenet_core::{
    AttributeServer, CipError, ClassDescriptor, ClassServer, ExplicitError, ObjectPath, Request,
};

use crate::SemiconductorDevice;
use crate::numeric::{DataType, decode_f32, decode_i16, encode_f32};
use crate::protocol::{ControllerControlMode, ControllerSafeState, attr, class_id};
use crate::{DeviceCapabilities, IntOutputCommand, RealOutputCommand};

use super::types::StandardValue;
use super::{decode_bool, decode_usint, ensure_output_writable, write_standard_or_ro};

pub(crate) struct Controller;

impl Controller {
    pub(super) const DESCRIPTOR: ClassDescriptor =
        ClassDescriptor::new(class_id::CONTROLLER, attr::DEFAULT_CLASS_REVISION);
    pub(super) const fn supported(_: DeviceCapabilities) -> bool {
        true
    }
}

impl<C: super::Context> ClassServer<C> for Controller {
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

impl<C: super::Context> AttributeServer<C> for Controller {
    const MISSING_ATTRIBUTE: CipError = CipError::PathDestinationUnknown;

    fn supports_attribute(_: &C, _instance: u16, id: u16) -> bool {
        matches!(id, 1..=19 | 99) || devicenet_core::classes::is_vendor_attribute(id)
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
            attr::controller::DATA_UNITS => super::read_data_units(device, path, output),
            attr::controller::DATA_TYPE => {
                numeric.read_data_type(device, capabilities, path, output)
            }
            attr::controller::SETPOINT => {
                match numeric.current(device, capabilities, class_id::CONTROLLER, 1)? {
                    DataType::Int => {
                        write_value(output, &device.int_inputs()?.setpoint.to_le_bytes())
                    }
                    DataType::Real => encode_f32(device.real_inputs()?.setpoint, output),
                }
            }
            // Vol. 1 Ed. 3.37 Tables 6-29.13 and 6-39.14. Only EMFC exposes PV.
            attr::controller::PROCESS_VARIABLE if profile.supports_process_variable() => {
                let fmt = numeric.current(device, capabilities, class_id::CONTROLLER, 1)?;
                match fmt {
                    DataType::Int => write_value(output, &device.int_inputs()?.flow.to_le_bytes()),
                    DataType::Real => encode_f32(device.real_inputs()?.flow, output),
                }
            }
            attr::controller::STATUS => {
                match super::wire::read(device, numeric, capabilities, profile, path, output) {
                    Err(CipError::AttributeNotSupported) => write_value(output, &[0]),
                    other => other,
                }
            }
            attr::controller::PROCESS_VARIABLE
            | attr::controller::CV_DATA_TYPE
            | attr::controller::CONTROL_VARIABLE
            | attr::SUBCLASS => Err(CipError::AttributeNotSupported),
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
        let profile = ctx.profile();
        let (device, numeric) = ctx.split();
        match attr_id {
            attr::controller::DATA_TYPE => {
                numeric.write_data_type(device, capabilities, path, data)
            }
            attr::controller::SETPOINT => {
                match numeric.current(device, capabilities, class_id::CONTROLLER, 1)? {
                    DataType::Int => {
                        let setpoint = decode_i16(data)?;
                        ensure_output_writable(device, numeric.supervisor)?;
                        device.apply_int_outputs(IntOutputCommand::Setpoint(setpoint))?;
                    }
                    DataType::Real => {
                        let setpoint = decode_f32(data)?;
                        ensure_output_writable(device, numeric.supervisor)?;
                        device.apply_real_outputs(RealOutputCommand::Setpoint(setpoint))?;
                    }
                }
                Ok(0)
            }
            attr::controller::PROCESS_VARIABLE if profile.supports_process_variable() => {
                Err(CipError::AttributeNotSettable)
            }
            attr::controller::PROCESS_VARIABLE
            | attr::controller::CV_DATA_TYPE
            | attr::controller::CONTROL_VARIABLE
            | attr::SUBCLASS => Err(CipError::AttributeNotSupported),
            // Table 5A-38.2.
            1 | 2 => super::optional_read_only(device, path),
            attr::controller::STATUS => Err(CipError::AttributeNotSettable),
            attr::controller::DATA_UNITS => {
                super::write_data_units(device, numeric.supervisor, path, data)
            }
            attr::controller::CONTROL_MODE => {
                let _ = device.read_standard(path)?;
                let mode = ControllerControlMode::try_from(decode_usint(data)?)?;
                write_standard_or_ro(device, path, StandardValue::Usint(mode.as_u8()))
            }
            attr::controller::ALARM_ENABLE | attr::controller::WARNING_ENABLE => {
                let _ = device.read_standard(path)?;
                let val = decode_bool(data)?;
                write_standard_or_ro(device, path, StandardValue::Bool(val))
            }
            attr::controller::SAFE_STATE => {
                let _ = device.read_standard(path)?;
                let state = ControllerSafeState::try_from(decode_usint(data)?)?;
                write_standard_or_ro(device, path, StandardValue::Usint(state.as_u8()))
            }
            _ => super::wire::write(device, numeric, capabilities, path, data),
        }
        .map_err(Into::into)
    }
}
