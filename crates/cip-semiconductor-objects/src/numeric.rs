use devicenet_core::protocol::service;
use devicenet_core::{CipError, Request, ResetKind};

use crate::protocol::{EMFC_SENSOR_INSTANCES, attr, class_id, limits, s_service, sensor_instance};
use crate::standard::{
    StandardValue, SupervisorState, attr_path, decode_usint, dispatch_sensor_calibration,
    dispatch_standard, ensure_actuator_writable, ensure_empty, ensure_output_writable, write_slice,
};
use crate::{
    AssemblyLayout, DeviceCapabilities, OutputUpdate, SemiconductorDevice, ValveOverride,
    resolve_input_layout, resolve_output_layout,
};

/// CIP numeric representation code for S-series `Data_Type` (Attribute `3`).
///
/// CIP Vol. 1 Ed. 3.37 Appendix C / §5A-36..§5A-38.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DataType {
    #[default]
    Int = 0xC3,
    Real = 0xCA,
}

impl DataType {
    /// Decodes a CIP `USINT` data type code (`0xC3` = `INT`, `0xCA` = `REAL`).
    pub const fn from_raw(value: u8) -> Result<Self, CipError> {
        match value {
            limits::DATA_TYPE_INT => Ok(Self::Int),
            limits::DATA_TYPE_REAL => Ok(Self::Real),
            _ => Err(CipError::InvalidAttributeValue),
        }
    }

    /// Returns the raw CIP data type code.
    #[must_use]
    pub const fn to_raw(self) -> u8 {
        self as u8
    }

    /// Returns the encoded byte width of one scalar process value (`2` or `4`).
    #[must_use]
    pub const fn byte_len(self) -> usize {
        match self {
            Self::Int => 2,
            Self::Real => 4,
        }
    }
}

/// Upstream pressure and temperature snapshot in `REAL` representation (EMFC Assembly 23).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RealUpstream {
    pub pressure: f32,
    pub temperature: f32,
}

/// Atomic `REAL` process snapshot returned by [`SemiconductorDevice::real_inputs`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RealInputs {
    pub status: u8,
    pub flow: f32,
    pub setpoint: f32,
    pub valve: f32,
    pub override_mode: ValveOverride,
    pub upstream: Option<RealUpstream>,
}

/// Partial update to `REAL` controller/actuator outputs.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RealOutputUpdate {
    pub setpoint: Option<f32>,
    pub override_mode: Option<ValveOverride>,
    pub valve: Option<f32>,
}

/// Codec helpers for CIP `INT` and `REAL` scalar fields.
pub struct RealField;

impl RealField {
    /// Decodes a finite IEEE-754 little-endian `f32` from `data`.
    pub fn decode_f32(data: &[u8]) -> Result<f32, CipError> {
        if data.len() < 4 {
            return Err(CipError::NotEnoughData);
        }
        if data.len() > 4 {
            return Err(CipError::TooMuchData);
        }
        let val = f32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        if !val.is_finite() {
            return Err(CipError::InvalidAttributeValue);
        }
        Ok(val)
    }

    /// Decodes a little-endian `i16` from `data`.
    pub fn decode_i16(data: &[u8]) -> Result<i16, CipError> {
        if data.len() < 2 {
            return Err(CipError::NotEnoughData);
        }
        if data.len() > 2 {
            return Err(CipError::TooMuchData);
        }
        Ok(i16::from_le_bytes([data[0], data[1]]))
    }

    /// Encodes a finite `f32` into `output`.
    pub fn encode_f32(value: f32, output: &mut [u8]) -> Result<usize, CipError> {
        write_slice(output, &value.to_le_bytes())
    }
}

/// Validated I/O assembly format and sizes for an active I/O connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssemblyBinding {
    pub format: DataType,
    pub input_len: usize,
    pub output_len: usize,
}

/// Validates and binds an `(input, output)` assembly pair under `capabilities` and `sensors`.
///
/// Rejects mixing an `INT` assembly with a `REAL` assembly in the same connection.
pub const fn assembly_binding(
    input: Option<u16>,
    output: Option<u16>,
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> Result<AssemblyBinding, CipError> {
    let in_layout = match input {
        Some(id) => match resolve_input_layout(id, capabilities, sensors) {
            Some(layout) => Some(layout),
            None => return Err(CipError::InvalidAttributeValue),
        },
        None => None,
    };
    let out_layout = match output {
        Some(id) => match resolve_output_layout(id, capabilities) {
            Some(layout) => Some(layout),
            None => return Err(CipError::InvalidAttributeValue),
        },
        None => None,
    };

    let format = match (in_layout, out_layout) {
        (Some(i), Some(o)) => {
            if i.is_real() != o.is_real() {
                return Err(CipError::InvalidAttributeValue);
            }
            if i.is_real() {
                DataType::Real
            } else {
                DataType::Int
            }
        }
        (Some(i), None) => {
            if i.is_real() {
                DataType::Real
            } else {
                DataType::Int
            }
        }
        (None, Some(o)) => {
            if o.is_real() {
                DataType::Real
            } else {
                DataType::Int
            }
        }
        (None, None) => DataType::Int,
    };

    let input_len = match in_layout {
        Some(i) => i.byte_len(),
        None => 0,
    };
    let output_len = match out_layout {
        Some(o) => o.byte_len(),
        None => 0,
    };

    Ok(AssemblyBinding {
        format,
        input_len,
        output_len,
    })
}

/// Encodes a `REAL` input assembly (`14`, `18`, or `23`).
pub fn encode_real_input_assembly(
    layout: AssemblyLayout,
    inputs: &RealInputs,
    output: &mut [u8],
) -> Result<usize, CipError> {
    let needed = layout.byte_len();
    if output.len() < needed {
        return Err(CipError::ReplyDataTooLarge);
    }
    match layout {
        AssemblyLayout::Input14 => {
            output[0] = inputs.status;
            output[1..5].copy_from_slice(&inputs.flow.to_le_bytes());
            Ok(5)
        }
        AssemblyLayout::Input18 => {
            output[0] = inputs.status;
            output[1..5].copy_from_slice(&inputs.flow.to_le_bytes());
            output[5..9].copy_from_slice(&inputs.setpoint.to_le_bytes());
            output[9..13].copy_from_slice(&inputs.valve.to_le_bytes());
            output[13] = inputs.override_mode as u8;
            Ok(14)
        }
        AssemblyLayout::Input23 => {
            let upstream = inputs.upstream.unwrap_or_default();
            output[0] = inputs.status;
            output[1..5].copy_from_slice(&inputs.flow.to_le_bytes());
            output[5..9].copy_from_slice(&upstream.pressure.to_le_bytes());
            output[9..13].copy_from_slice(&upstream.temperature.to_le_bytes());
            Ok(13)
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Decodes a `REAL` output assembly (`19` or `20`).
pub fn decode_real_output_assembly(
    layout: AssemblyLayout,
    data: &[u8],
) -> Result<RealOutputUpdate, CipError> {
    let expected = layout.byte_len();
    if data.len() < expected {
        return Err(CipError::NotEnoughData);
    }
    if data.len() > expected {
        return Err(CipError::TooMuchData);
    }
    match layout {
        AssemblyLayout::Output19 => {
            let setpoint = RealField::decode_f32(&data[0..4])?;
            Ok(RealOutputUpdate {
                setpoint: Some(setpoint),
                override_mode: None,
                valve: None,
            })
        }
        AssemblyLayout::Output20 => {
            let override_mode = ValveOverride::from_raw(data[0])?;
            let setpoint = RealField::decode_f32(&data[1..5])?;
            Ok(RealOutputUpdate {
                setpoint: Some(setpoint),
                override_mode: Some(override_mode),
                valve: None,
            })
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Owns per-instance `Data_Type` (`0x31..=0x33` Attr `3`) state, optional NV synchronization,
/// and active I/O format mutual exclusion across INT and REAL representations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NumericState {
    /// Cached per-instance `DataType`:
    /// `[0]=(0x31,1), [1]=(0x31,2), [2]=(0x31,3), [3]=(0x32,1), [4]=(0x33,1)`.
    formats: [Option<DataType>; 5],
    active_io_format: Option<DataType>,
    established: u8,
}

impl NumericState {
    const ALL_SLOTS: [(u16, u16); 5] = [
        (class_id::SENSOR, sensor_instance::MASSFLOW),
        (class_id::SENSOR, sensor_instance::PRESSURE),
        (class_id::SENSOR, sensor_instance::TEMPERATURE),
        (class_id::ACTUATOR, 1),
        (class_id::CONTROLLER, 1),
    ];

    /// Creates a fresh `NumericState` with no active I/O connection and unprobed cache slots.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            formats: [None; 5],
            active_io_format: None,
            established: 0,
        }
    }

    /// Returns `true` while at least one I/O connection is active.
    #[must_use]
    pub const fn has_io(&self) -> bool {
        self.established > 0
    }

    /// Returns the representation (`INT` vs `REAL`) currently locked by active I/O connections.
    #[must_use]
    pub const fn active_io_format(&self) -> Option<DataType> {
        self.active_io_format
    }

    /// Returns the cached or optional-NV `DataType` for `(class, instance)`.
    ///
    /// Defaults to [`DataType::Int`] (`0xC3`) if `!device.capabilities().real` or if the
    /// device returns `AttributeNotSupported` / `ResourceUnavailable` for `Attr 3`.
    pub fn current<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        class: u16,
        instance: u16,
    ) -> Result<DataType, CipError> {
        let Some(idx) = Self::slot_index(class, instance) else {
            return Err(CipError::ObjectDoesNotExist);
        };
        if !device.capabilities().real {
            self.formats[idx] = Some(DataType::Int);
            return Ok(DataType::Int);
        }
        if let Some(fmt) = self.formats[idx] {
            return Ok(fmt);
        }
        match device.read_standard(attr_path(class, instance, attr::sensor::DATA_TYPE)) {
            Ok(StandardValue::Usint(raw)) => {
                let fmt = DataType::from_raw(raw)?;
                self.formats[idx] = Some(fmt);
                Ok(fmt)
            }
            Ok(_) => Err(CipError::InvalidAttributeValue),
            Err(CipError::AttributeNotSupported | CipError::ResourceUnavailable) => {
                self.formats[idx] = Some(DataType::Int);
                Ok(DataType::Int)
            }
            Err(err) => Err(err),
        }
    }

    /// Sets `Data_Type` (`Attr 3`) on `(class, instance)` when no I/O is active and
    /// Supervisor state is `Idle` (or Supervisor state is not tracked).
    pub fn set_data_type<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        class: u16,
        instance: u16,
        raw: u8,
    ) -> Result<(), CipError> {
        let Some(idx) = Self::slot_index(class, instance) else {
            return Err(CipError::ObjectDoesNotExist);
        };
        let fmt = DataType::from_raw(raw)?;
        if fmt == DataType::Real && !device.capabilities().real {
            return Err(CipError::InvalidAttributeValue);
        }
        if self.has_io() {
            return Err(CipError::ObjectStateConflict);
        }
        match device.supervisor_state() {
            Ok(SupervisorState::Idle) | Err(CipError::ResourceUnavailable) => {}
            Ok(_) => return Err(CipError::ObjectStateConflict),
            Err(err) => return Err(err),
        }
        match device.write_standard(
            attr_path(class, instance, attr::sensor::DATA_TYPE),
            StandardValue::Usint(fmt.to_raw()),
        ) {
            Ok(()) | Err(CipError::AttributeNotSupported | CipError::ResourceUnavailable) => {
                self.formats[idx] = Some(fmt);
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    /// Computes the device-wide coherent numeric representation (`INT` vs `REAL`).
    ///
    /// - Returns `DataType::Int` if `!device.capabilities().real`.
    /// - Returns the active I/O format if an I/O connection is open.
    /// - Otherwise checks coherence across all active S-series instances (`0x31..=0x33`),
    ///   returning `Real` if all active instances are `Real`, `Int` if all are `Int`, or
    ///   falling back to `active_io_format.unwrap_or(DataType::Int)` if mixed.
    pub fn active_representation<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        sensors: u16,
    ) -> Result<DataType, CipError> {
        let caps = device.capabilities();
        if !caps.real {
            return Ok(DataType::Int);
        }
        if self.has_io()
            && let Some(fmt) = self.active_io_format
        {
            return Ok(fmt);
        }
        let mut saw_int = false;
        let mut saw_real = false;
        for (class, instance) in Self::ALL_SLOTS {
            if !Self::slot_active(class, instance, caps, sensors) {
                continue;
            }
            match self.current(device, class, instance)? {
                DataType::Int => saw_int = true,
                DataType::Real => saw_real = true,
            }
        }
        match (saw_int, saw_real) {
            (false, true) => Ok(DataType::Real),
            (true, false) | (false, false) => Ok(DataType::Int),
            (true, true) => Ok(self.active_io_format.unwrap_or(DataType::Int)),
        }
    }

    /// Validates whether opening an I/O connection with `binding` conflicts with existing I/O.
    pub fn validate_io_open(&self, binding: AssemblyBinding) -> Result<(), CipError> {
        if self.has_io()
            && let Some(active) = self.active_io_format
            && active != binding.format
        {
            return Err(CipError::ObjectStateConflict);
        }
        Ok(())
    }

    /// Records an I/O connection opening, enforcing INT/REAL mutual exclusion and
    /// synchronizing all per-instance `Data_Type` slots to the active connection format.
    pub fn on_io_open(&mut self, binding: AssemblyBinding) -> Result<(), CipError> {
        self.validate_io_open(binding)?;
        self.active_io_format = Some(binding.format);
        self.formats = [Some(binding.format); 5];
        self.established = self.established.saturating_add(1);
        Ok(())
    }

    /// Synchronizes optional NV `Data_Type` storage (`0x31..=0x33` Attr `3`) to `format`,
    /// ignoring `AttributeNotSupported` and `ResourceUnavailable` for RAM-only devices.
    pub fn sync_nv<D: SemiconductorDevice + ?Sized>(
        &self,
        device: &mut D,
        format: DataType,
        sensors: u16,
    ) {
        let caps = device.capabilities();
        for (class, instance) in Self::ALL_SLOTS {
            if !Self::slot_active(class, instance, caps, sensors) {
                continue;
            }
            let _ = device.write_standard(
                attr_path(class, instance, attr::sensor::DATA_TYPE),
                StandardValue::Usint(format.to_raw()),
            );
        }
    }

    /// Records an I/O connection closing; clears the active I/O format lock when the last
    /// closes while retaining the synchronized per-instance `Data_Type` representation.
    pub fn on_io_close(&mut self) {
        self.established = self.established.saturating_sub(1);
        if self.established == 0 {
            self.active_io_format = None;
        }
    }

    /// Handles Identity Reset (`Type 0` PowerCycle vs `Type 1` RestoreDefaults).
    ///
    /// - `PowerCycle`: clears active I/O state, calls `device.reset_application(PowerCycle)`,
    ///   and reloads optional NV `DataType` if present (retaining current/NV value or `Int`).
    /// - `RestoreDefaults`: clears active I/O state, resets all cached formats to
    ///   `DataType::Int`, calls `device.reset_application(RestoreDefaults)`, and persists `0xC3`
    ///   to each active instance if NV-backed (ignoring `AttributeNotSupported`/`ResourceUnavailable`).
    pub fn reset<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        kind: ResetKind,
        sensors: u16,
    ) {
        self.established = 0;
        self.active_io_format = None;
        let caps = device.capabilities();

        match kind {
            ResetKind::PowerCycle => {
                device.reset_application(ResetKind::PowerCycle);
                for (idx, (class, instance)) in Self::ALL_SLOTS.iter().copied().enumerate() {
                    if !Self::slot_active(class, instance, caps, sensors) {
                        continue;
                    }
                    if !caps.real {
                        self.formats[idx] = Some(DataType::Int);
                        continue;
                    }
                    match device.read_standard(attr_path(class, instance, attr::sensor::DATA_TYPE))
                    {
                        Ok(StandardValue::Usint(raw)) => {
                            if let Ok(fmt) = DataType::from_raw(raw) {
                                self.formats[idx] = Some(fmt);
                            } else if self.formats[idx].is_none() {
                                self.formats[idx] = Some(DataType::Int);
                            }
                        }
                        Ok(_)
                        | Err(CipError::AttributeNotSupported | CipError::ResourceUnavailable)
                        | Err(_) => {
                            if self.formats[idx].is_none() {
                                self.formats[idx] = Some(DataType::Int);
                            }
                        }
                    }
                }
            }
            ResetKind::RestoreDefaults => {
                self.formats = [Some(DataType::Int); 5];
                device.reset_application(ResetKind::RestoreDefaults);
                for (class, instance) in Self::ALL_SLOTS {
                    if !Self::slot_active(class, instance, caps, sensors) {
                        continue;
                    }
                    let _ = device.write_standard(
                        attr_path(class, instance, attr::sensor::DATA_TYPE),
                        StandardValue::Usint(DataType::Int.to_raw()),
                    );
                }
            }
        }
    }

    /// Dispatches S-series (`0x30..=0x34`) explicit requests, handling numeric attributes
    /// (`Data_Type`, `Value`, `Setpoint`, `Override`, and coherent `Exception_Status` `0x30/1/12`)
    /// before delegating non-numeric attributes and Class `0` / services to [`dispatch_standard`].
    pub fn dispatch_s_series<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        request: Request<'_>,
        output: &mut [u8],
        sensors: u16,
    ) -> Result<usize, CipError> {
        let caps = device.capabilities();
        let path = request.path;

        if path.class == class_id::SENSOR
            && path.instance >= 1
            && path.instance <= sensors
            && matches!(
                request.service,
                s_service::SENSOR_ZERO_ADJUST | s_service::SENSOR_GAIN_ADJUST
            )
        {
            let fmt = self.current(device, class_id::SENSOR, path.instance)?;
            return dispatch_sensor_calibration(device, request, fmt);
        }

        if path.instance != 0
            && matches!(
                request.service,
                service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE
            )
            && let Some(attr) = path.attribute
        {
            match (path.class, path.instance, attr) {
                (class_id::SUPERVISOR, 1, attr::supervisor::EXCEPTION_STATUS) => {
                    return match request.service {
                        service::GET_ATTRIBUTE_SINGLE => {
                            ensure_empty(request.data)?;
                            let status = match self.active_representation(device, sensors)? {
                                DataType::Int => device.int_inputs().status,
                                DataType::Real => device.real_inputs()?.status,
                            };
                            write_slice(output, &[status])
                        }
                        service::SET_ATTRIBUTE_SINGLE => Err(CipError::AttributeNotSettable),
                        _ => unreachable!(),
                    };
                }
                (class_id::SENSOR, inst, attr::sensor::DATA_TYPE) if inst <= sensors => {
                    return self.handle_data_type(device, request, output, class_id::SENSOR, inst);
                }
                (class_id::SENSOR, inst, attr::sensor::VALUE) if inst <= sensors => {
                    return match request.service {
                        service::GET_ATTRIBUTE_SINGLE => {
                            ensure_empty(request.data)?;
                            self.read_sensor_value(device, inst, output)
                        }
                        service::SET_ATTRIBUTE_SINGLE => Err(CipError::AttributeNotSettable),
                        _ => unreachable!(),
                    };
                }
                (class_id::ACTUATOR, 1, attr::actuator::DATA_TYPE) if caps.actuator => {
                    return self.handle_data_type(device, request, output, class_id::ACTUATOR, 1);
                }
                (class_id::ACTUATOR, 1, attr::actuator::OVERRIDE) if caps.actuator => {
                    return self.handle_actuator_override(device, request, output);
                }
                (class_id::ACTUATOR, 1, attr::actuator::VALUE) if caps.actuator => {
                    return self.handle_actuator_value(device, request, output);
                }
                (class_id::CONTROLLER, 1, attr::controller::DATA_TYPE) => {
                    return self.handle_data_type(device, request, output, class_id::CONTROLLER, 1);
                }
                (class_id::CONTROLLER, 1, attr::controller::SETPOINT) => {
                    return self.handle_controller_setpoint(device, request, output);
                }
                (class_id::CONTROLLER, 1, attr::controller::PROCESS_VARIABLE)
                    if sensors >= EMFC_SENSOR_INSTANCES =>
                {
                    return match request.service {
                        service::GET_ATTRIBUTE_SINGLE => {
                            ensure_empty(request.data)?;
                            self.read_controller_process_variable(device, output)
                        }
                        service::SET_ATTRIBUTE_SINGLE => Err(CipError::AttributeNotSettable),
                        _ => unreachable!(),
                    };
                }
                _ => {}
            }
        }

        dispatch_standard(device, request, output, sensors)
    }

    fn handle_data_type<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        request: Request<'_>,
        output: &mut [u8],
        class: u16,
        instance: u16,
    ) -> Result<usize, CipError> {
        match request.service {
            service::GET_ATTRIBUTE_SINGLE => {
                ensure_empty(request.data)?;
                let fmt = self.current(device, class, instance)?;
                write_slice(output, &[fmt.to_raw()])
            }
            service::SET_ATTRIBUTE_SINGLE => {
                let raw = decode_usint(request.data)?;
                self.set_data_type(device, class, instance, raw)?;
                Ok(0)
            }
            _ => Err(CipError::ServiceNotSupported),
        }
    }

    fn read_controller_process_variable<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let fmt = self.current(device, class_id::CONTROLLER, 1)?;
        match fmt {
            DataType::Int => write_slice(output, &device.int_inputs().flow.to_le_bytes()),
            DataType::Real => RealField::encode_f32(device.real_inputs()?.flow, output),
        }
    }

    fn read_sensor_value<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        instance: u16,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let fmt = self.current(device, class_id::SENSOR, instance)?;
        match fmt {
            DataType::Int => {
                let inputs = device.int_inputs();
                let value = match instance {
                    sensor_instance::MASSFLOW => inputs.flow,
                    sensor_instance::PRESSURE => match inputs.upstream {
                        Some(u) => u.pressure,
                        None => match device.read_standard(attr_path(
                            class_id::SENSOR,
                            sensor_instance::PRESSURE,
                            attr::sensor::VALUE,
                        )) {
                            Ok(StandardValue::Int(v)) => v,
                            Ok(_) => return Err(CipError::InvalidAttributeValue),
                            Err(CipError::AttributeNotSupported) => 0,
                            Err(err) => return Err(err),
                        },
                    },
                    sensor_instance::TEMPERATURE => match inputs.upstream {
                        Some(u) => u.temperature,
                        None => match device.read_standard(attr_path(
                            class_id::SENSOR,
                            sensor_instance::TEMPERATURE,
                            attr::sensor::VALUE,
                        )) {
                            Ok(StandardValue::Int(v)) => v,
                            Ok(_) => return Err(CipError::InvalidAttributeValue),
                            Err(CipError::AttributeNotSupported) => 0,
                            Err(err) => return Err(err),
                        },
                    },
                    _ => return Err(CipError::ObjectDoesNotExist),
                };
                write_slice(output, &value.to_le_bytes())
            }
            DataType::Real => {
                let inputs = device.real_inputs()?;
                let value = match instance {
                    sensor_instance::MASSFLOW => inputs.flow,
                    sensor_instance::PRESSURE => match inputs.upstream {
                        Some(u) => u.pressure,
                        None => match device.read_standard(attr_path(
                            class_id::SENSOR,
                            sensor_instance::PRESSURE,
                            attr::sensor::VALUE,
                        )) {
                            Ok(StandardValue::Real(v)) => v,
                            Ok(_) => return Err(CipError::InvalidAttributeValue),
                            Err(CipError::AttributeNotSupported) => 0.0,
                            Err(err) => return Err(err),
                        },
                    },
                    sensor_instance::TEMPERATURE => match inputs.upstream {
                        Some(u) => u.temperature,
                        None => match device.read_standard(attr_path(
                            class_id::SENSOR,
                            sensor_instance::TEMPERATURE,
                            attr::sensor::VALUE,
                        )) {
                            Ok(StandardValue::Real(v)) => v,
                            Ok(_) => return Err(CipError::InvalidAttributeValue),
                            Err(CipError::AttributeNotSupported) => 0.0,
                            Err(err) => return Err(err),
                        },
                    },
                    _ => return Err(CipError::ObjectDoesNotExist),
                };
                RealField::encode_f32(value, output)
            }
        }
    }

    fn handle_actuator_override<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let fmt = self.current(device, class_id::ACTUATOR, 1)?;
        match request.service {
            service::GET_ATTRIBUTE_SINGLE => {
                ensure_empty(request.data)?;
                let mode = match fmt {
                    DataType::Int => device.int_inputs().override_mode,
                    DataType::Real => device.real_inputs()?.override_mode,
                };
                write_slice(output, &[mode as u8])
            }
            service::SET_ATTRIBUTE_SINGLE => {
                let raw = decode_usint(request.data)?;
                let mode = ValveOverride::from_raw(raw)?;
                ensure_actuator_writable(device)?;
                match fmt {
                    DataType::Int => device.apply_int_outputs(OutputUpdate {
                        setpoint: None,
                        override_mode: Some(mode),
                        valve: None,
                    })?,
                    DataType::Real => device.apply_real_outputs(RealOutputUpdate {
                        setpoint: None,
                        override_mode: Some(mode),
                        valve: None,
                    })?,
                }
                Ok(0)
            }
            _ => Err(CipError::ServiceNotSupported),
        }
    }

    fn handle_actuator_value<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let fmt = self.current(device, class_id::ACTUATOR, 1)?;
        match request.service {
            service::GET_ATTRIBUTE_SINGLE => {
                ensure_empty(request.data)?;
                match fmt {
                    DataType::Int => {
                        let v = device.int_inputs().valve;
                        write_slice(output, &v.to_le_bytes())
                    }
                    DataType::Real => {
                        let v = device.real_inputs()?.valve;
                        RealField::encode_f32(v, output)
                    }
                }
            }
            service::SET_ATTRIBUTE_SINGLE => match fmt {
                DataType::Int => {
                    let v = RealField::decode_i16(request.data)?;
                    ensure_actuator_writable(device)?;
                    device.apply_int_outputs(OutputUpdate {
                        setpoint: None,
                        override_mode: None,
                        valve: Some(v),
                    })?;
                    Ok(0)
                }
                DataType::Real => {
                    let v = RealField::decode_f32(request.data)?;
                    ensure_actuator_writable(device)?;
                    device.apply_real_outputs(RealOutputUpdate {
                        setpoint: None,
                        override_mode: None,
                        valve: Some(v),
                    })?;
                    Ok(0)
                }
            },
            _ => Err(CipError::ServiceNotSupported),
        }
    }

    fn handle_controller_setpoint<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let fmt = self.current(device, class_id::CONTROLLER, 1)?;
        match request.service {
            service::GET_ATTRIBUTE_SINGLE => {
                ensure_empty(request.data)?;
                match fmt {
                    DataType::Int => {
                        let sp = device.int_inputs().setpoint;
                        write_slice(output, &sp.to_le_bytes())
                    }
                    DataType::Real => {
                        let sp = device.real_inputs()?.setpoint;
                        RealField::encode_f32(sp, output)
                    }
                }
            }
            service::SET_ATTRIBUTE_SINGLE => match fmt {
                DataType::Int => {
                    let sp = RealField::decode_i16(request.data)?;
                    ensure_output_writable(device)?;
                    device.apply_int_outputs(OutputUpdate {
                        setpoint: Some(sp),
                        override_mode: None,
                        valve: None,
                    })?;
                    Ok(0)
                }
                DataType::Real => {
                    let sp = RealField::decode_f32(request.data)?;
                    ensure_output_writable(device)?;
                    device.apply_real_outputs(RealOutputUpdate {
                        setpoint: Some(sp),
                        override_mode: None,
                        valve: None,
                    })?;
                    Ok(0)
                }
            },
            _ => Err(CipError::ServiceNotSupported),
        }
    }

    const fn slot_index(class: u16, instance: u16) -> Option<usize> {
        match (class, instance) {
            (class_id::SENSOR, sensor_instance::MASSFLOW) => Some(0),
            (class_id::SENSOR, sensor_instance::PRESSURE) => Some(1),
            (class_id::SENSOR, sensor_instance::TEMPERATURE) => Some(2),
            (class_id::ACTUATOR, 1) => Some(3),
            (class_id::CONTROLLER, 1) => Some(4),
            _ => None,
        }
    }

    const fn slot_active(
        class: u16,
        instance: u16,
        caps: DeviceCapabilities,
        sensors: u16,
    ) -> bool {
        match (class, instance) {
            (class_id::SENSOR, inst) => inst >= 1 && inst <= sensors,
            (class_id::ACTUATOR, 1) => caps.actuator,
            (class_id::CONTROLLER, 1) => true,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IntInputs, SensorCalibrationCommand, SensorCalibrationValue};
    use devicenet_core::ObjectPath;

    struct MockDevice {
        caps: DeviceCapabilities,
        int_status: u8,
        real_status: u8,
        supervisor: SupervisorState,
        nv_supported: bool,
        nv_formats: [u8; 5],
        fail_nv_write: bool,
        last_calibration: Option<SensorCalibrationCommand>,
    }

    impl MockDevice {
        fn new(nv_supported: bool) -> Self {
            Self {
                caps: DeviceCapabilities::emfc().with_real(true),
                int_status: 0x11,
                real_status: 0x22,
                supervisor: SupervisorState::Idle,
                nv_supported,
                nv_formats: [DataType::Int.to_raw(); 5],
                fail_nv_write: false,
                last_calibration: None,
            }
        }

        fn nv_slot(class: u16, inst: u16) -> Option<usize> {
            NumericState::slot_index(class, inst)
        }
    }

    impl SemiconductorDevice for MockDevice {
        fn capabilities(&self) -> DeviceCapabilities {
            self.caps
        }

        fn int_inputs(&self) -> IntInputs {
            IntInputs {
                status: self.int_status,
                flow: 1234,
                setpoint: 567,
                valve: 890,
                override_mode: ValveOverride::Normal,
                upstream: Some(crate::IntUpstream {
                    pressure: 200,
                    temperature: 300,
                }),
            }
        }

        fn apply_int_outputs(&mut self, _update: OutputUpdate) -> Result<(), CipError> {
            Ok(())
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            Ok(RealInputs {
                status: self.real_status,
                flow: 12.5,
                setpoint: 5.5,
                valve: 42.0,
                override_mode: ValveOverride::Normal,
                upstream: Some(RealUpstream {
                    pressure: 101.3,
                    temperature: 25.0,
                }),
            })
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            Ok(self.supervisor)
        }

        fn calibrate_sensor(&mut self, command: SensorCalibrationCommand) -> Result<(), CipError> {
            self.last_calibration = Some(command);
            Ok(())
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            if path.attribute == Some(3) {
                if !self.nv_supported {
                    return Err(CipError::AttributeNotSupported);
                }
                if let Some(idx) = Self::nv_slot(path.class, path.instance) {
                    return Ok(StandardValue::Usint(self.nv_formats[idx]));
                }
            }
            Err(CipError::AttributeNotSupported)
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            if path.attribute == Some(3) {
                if !self.nv_supported {
                    return Err(CipError::ResourceUnavailable);
                }
                if self.fail_nv_write {
                    return Err(CipError::StoreOperationFailure);
                }
                if let (Some(idx), StandardValue::Usint(v)) =
                    (Self::nv_slot(path.class, path.instance), value)
                {
                    self.nv_formats[idx] = v;
                    return Ok(());
                }
            }
            Err(CipError::AttributeNotSupported)
        }
    }

    #[test]
    fn numeric_state_ram_fallback_and_power_cycle_vs_restore_defaults() {
        let mut dev = MockDevice::new(false);
        let mut num = NumericState::new();

        // Defaults to INT when read_standard returns AttributeNotSupported
        assert_eq!(num.current(&dev, 0x31, 1).unwrap(), DataType::Int);
        assert_eq!(num.current(&dev, 0x33, 1).unwrap(), DataType::Int);

        // Set 0x31/1 to REAL even though write_standard returns ResourceUnavailable
        num.set_data_type(&mut dev, 0x31, 1, DataType::Real.to_raw())
            .unwrap();
        assert_eq!(num.current(&dev, 0x31, 1).unwrap(), DataType::Real);

        // PowerCycle (Type 0) retains RAM DataType when NV is absent
        num.reset(&mut dev, ResetKind::PowerCycle, 3);
        assert_eq!(num.current(&dev, 0x31, 1).unwrap(), DataType::Real);

        // RestoreDefaults (Type 1) resets all cached DataTypes to INT (0xC3)
        num.reset(&mut dev, ResetKind::RestoreDefaults, 3);
        assert_eq!(num.current(&dev, 0x31, 1).unwrap(), DataType::Int);
    }

    #[test]
    fn numeric_state_nv_persistence_and_store_error_propagation() {
        let mut dev = MockDevice::new(true);
        dev.nv_formats[0] = DataType::Real.to_raw();
        let mut num = NumericState::new();

        // Loads NV DataType on probe
        assert_eq!(num.current(&dev, 0x31, 1).unwrap(), DataType::Real);

        // Genuine storage failure propagates without corrupting cache
        dev.fail_nv_write = true;
        assert_eq!(
            num.set_data_type(&mut dev, 0x31, 1, DataType::Int.to_raw())
                .unwrap_err(),
            CipError::StoreOperationFailure
        );
        assert_eq!(num.current(&dev, 0x31, 1).unwrap(), DataType::Real);

        // RestoreDefaults writes 0xC3 back into NV storage
        dev.fail_nv_write = false;
        num.reset(&mut dev, ResetKind::RestoreDefaults, 3);
        assert_eq!(dev.nv_formats[0], DataType::Int.to_raw());
        assert_eq!(num.current(&dev, 0x31, 1).unwrap(), DataType::Int);
    }

    #[test]
    fn exception_status_follows_coherent_active_representation() {
        let mut dev = MockDevice::new(false);
        let mut num = NumericState::new();
        let mut out = [0u8; 8];

        // Mixed formats: only (0x31, 1) set to REAL while others remain INT -> falls back to INT
        num.set_data_type(&mut dev, 0x31, 1, DataType::Real.to_raw())
            .unwrap();
        assert_eq!(num.active_representation(&dev, 3).unwrap(), DataType::Int);
        let len = num
            .dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x30, 1, 12),
                    data: &[],
                },
                &mut out,
                3,
            )
            .unwrap();
        assert_eq!(len, 1);
        assert_eq!(out[0], dev.int_status);

        // All active instances set to REAL -> Exception_Status reads real_inputs().status
        for (class, inst) in [(0x31, 2), (0x31, 3), (0x32, 1), (0x33, 1)] {
            num.set_data_type(&mut dev, class, inst, DataType::Real.to_raw())
                .unwrap();
        }
        assert_eq!(num.active_representation(&dev, 3).unwrap(), DataType::Real);
        let len = num
            .dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x30, 1, 12),
                    data: &[],
                },
                &mut out,
                3,
            )
            .unwrap();
        assert_eq!(len, 1);
        assert_eq!(out[0], dev.real_status);

        // Active INT I/O connection overrides representation even if instances were REAL
        let binding = assembly_binding(Some(2), Some(7), dev.caps, 3).unwrap();
        num.on_io_open(binding).unwrap();
        assert_eq!(num.active_representation(&dev, 3).unwrap(), DataType::Int);
        let len = num
            .dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x30, 1, 12),
                    data: &[],
                },
                &mut out,
                3,
            )
            .unwrap();
        assert_eq!(out[0], dev.int_status);
        assert_eq!(len, 1);
    }

    #[test]
    fn io_open_synchronizes_and_retains_device_wide_data_type() {
        let mut dev = MockDevice::new(false);
        let mut num = NumericState::new();
        let mut out = [0u8; 8];

        // Initially INT
        assert_eq!(num.current(&dev, 0x31, 1).unwrap(), DataType::Int);
        assert_eq!(num.active_representation(&dev, 3).unwrap(), DataType::Int);

        // Open REAL Poll (18, 20): updates all Data_Type slots, Value (attr 6), and Exception_Status
        let real_binding = assembly_binding(Some(18), Some(20), dev.caps, 3).unwrap();
        num.on_io_open(real_binding).unwrap();
        num.sync_nv(&mut dev, real_binding.format, 3);

        for (class, inst) in [(0x31, 1), (0x31, 2), (0x31, 3), (0x32, 1), (0x33, 1)] {
            assert_eq!(num.current(&dev, class, inst).unwrap(), DataType::Real);
            let len = num
                .dispatch_s_series(
                    &mut dev,
                    Request {
                        service: 0x0E,
                        path: attr_path(class, inst, 3),
                        data: &[],
                    },
                    &mut out,
                    3,
                )
                .unwrap();
            assert_eq!(&out[..len], &[DataType::Real.to_raw()]);
        }
        assert_eq!(num.active_representation(&dev, 3).unwrap(), DataType::Real);
        let val_len = num
            .dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x31, 1, 6),
                    data: &[],
                },
                &mut out,
                3,
            )
            .unwrap();
        assert_eq!(val_len, 4);
        assert_eq!(f32::from_le_bytes(out[..4].try_into().unwrap()), 12.5);

        // Release REAL Poll (18, 20): REAL representation stays retained across Data_Type, Value, and Exception_Status
        num.on_io_close();
        assert!(!num.has_io());
        assert_eq!(num.current(&dev, 0x31, 1).unwrap(), DataType::Real);
        assert_eq!(num.active_representation(&dev, 3).unwrap(), DataType::Real);
        let val_len = num
            .dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x31, 1, 6),
                    data: &[],
                },
                &mut out,
                3,
            )
            .unwrap();
        assert_eq!(val_len, 4);
        let status_len = num
            .dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x30, 1, 12),
                    data: &[],
                },
                &mut out,
                3,
            )
            .unwrap();
        assert_eq!(&out[..status_len], &[dev.real_status]);

        // Open INT Poll (2, 7): switches device-wide representation back to INT
        let int_binding = assembly_binding(Some(2), Some(7), dev.caps, 3).unwrap();
        num.on_io_open(int_binding).unwrap();
        assert_eq!(num.current(&dev, 0x31, 1).unwrap(), DataType::Int);
        assert_eq!(num.current(&dev, 0x32, 1).unwrap(), DataType::Int);
        assert_eq!(num.current(&dev, 0x33, 1).unwrap(), DataType::Int);
        assert_eq!(num.active_representation(&dev, 3).unwrap(), DataType::Int);
        let val_len = num
            .dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x31, 1, 6),
                    data: &[],
                },
                &mut out,
                3,
            )
            .unwrap();
        assert_eq!(val_len, 2);
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 1234);
    }

    #[test]
    fn sensor_zero_gain_adjust_and_controller_pv_respect_data_type_and_profile() {
        let mut dev = MockDevice::new(false);
        let mut num = NumericState::new();
        let mut out = [0u8; 8];

        // EMFC (sensors=3): 0x33/1/7 Process_Variable returns INT flow, SET -> 0x0E; MFC (sensors=1) -> 0x14.
        let pv_len = num
            .dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x33, 1, 7),
                    data: &[],
                },
                &mut out,
                3,
            )
            .unwrap();
        assert_eq!(pv_len, 2);
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 1234);
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x33, 1, 7),
                    data: &[0, 0],
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSettable)
        );
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x33, 1, 7),
                    data: &[],
                },
                &mut out,
                1,
            ),
            Err(CipError::AttributeNotSupported)
        );

        // Sensor Zero_Adjust (0x4B) & Gain_Adjust (0x4C) in INT mode
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x4B,
                    path: ObjectPath {
                        class: 0x31,
                        instance: 1,
                        attribute: None,
                    },
                    data: &[],
                },
                &mut out,
                3,
            ),
            Ok(0)
        );
        assert_eq!(
            dev.last_calibration,
            Some(SensorCalibrationCommand::ZeroAdjust {
                instance: 1,
                target: None,
            })
        );
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x4B,
                    path: ObjectPath {
                        class: 0x31,
                        instance: 1,
                        attribute: None,
                    },
                    data: &[0; 5],
                },
                &mut out,
                3,
            ),
            Err(CipError::TooMuchData)
        );
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x4C,
                    path: ObjectPath {
                        class: 0x31,
                        instance: 1,
                        attribute: None,
                    },
                    data: &[],
                },
                &mut out,
                3,
            ),
            Err(CipError::NotEnoughData)
        );
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x4C,
                    path: ObjectPath {
                        class: 0x31,
                        instance: 1,
                        attribute: None,
                    },
                    data: &1000i16.to_le_bytes(),
                },
                &mut out,
                3,
            ),
            Ok(0)
        );
        assert_eq!(
            dev.last_calibration,
            Some(SensorCalibrationCommand::GainAdjust {
                instance: 1,
                target: SensorCalibrationValue::Int(1000),
            })
        );

        // Switch 0x31/1 and 0x33/1 to REAL -> PV returns REAL flow, 0x4B/0x4C require 4B finite REAL.
        num.set_data_type(&mut dev, 0x31, 1, DataType::Real.to_raw())
            .unwrap();
        num.set_data_type(&mut dev, 0x33, 1, DataType::Real.to_raw())
            .unwrap();
        let pv_len = num
            .dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x33, 1, 7),
                    data: &[],
                },
                &mut out,
                3,
            )
            .unwrap();
        assert_eq!(pv_len, 4);
        assert_eq!(f32::from_le_bytes(out[..4].try_into().unwrap()), 12.5);
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x4C,
                    path: ObjectPath {
                        class: 0x31,
                        instance: 1,
                        attribute: None,
                    },
                    data: &[0, 0],
                },
                &mut out,
                3,
            ),
            Err(CipError::NotEnoughData)
        );
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x4C,
                    path: ObjectPath {
                        class: 0x31,
                        instance: 1,
                        attribute: None,
                    },
                    data: &f32::NAN.to_le_bytes(),
                },
                &mut out,
                3,
            ),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x4C,
                    path: ObjectPath {
                        class: 0x31,
                        instance: 1,
                        attribute: None,
                    },
                    data: &100.0f32.to_le_bytes(),
                },
                &mut out,
                3,
            ),
            Ok(0)
        );
        assert_eq!(
            dev.last_calibration,
            Some(SensorCalibrationCommand::GainAdjust {
                instance: 1,
                target: SensorCalibrationValue::Real(100.0),
            })
        );
    }

    #[test]
    fn actuator_override_and_value_return_object_state_conflict_outside_idle_executing() {
        let mut dev = MockDevice::new(false);
        let mut num = NumericState::new();
        let mut out = [0u8; 8];

        for state in [
            SupervisorState::Abort,
            SupervisorState::SelfTesting,
            SupervisorState::SelfTestException,
            SupervisorState::CriticalFault,
        ] {
            dev.supervisor = state;
            // 0x32/1/5 (Override) and 0x32/1/6 (Value) return 0x0C ObjectStateConflict (CIP PCTS §4.35).
            assert_eq!(
                num.dispatch_s_series(
                    &mut dev,
                    Request {
                        service: 0x10,
                        path: attr_path(0x32, 1, 5),
                        data: &[ValveOverride::Closed as u8],
                    },
                    &mut out,
                    3,
                ),
                Err(CipError::ObjectStateConflict),
                "0x32/1/5 in {state:?} must return 0x0C"
            );
            assert_eq!(
                num.dispatch_s_series(
                    &mut dev,
                    Request {
                        service: 0x10,
                        path: attr_path(0x32, 1, 6),
                        data: &100i16.to_le_bytes(),
                    },
                    &mut out,
                    3,
                ),
                Err(CipError::ObjectStateConflict),
                "0x32/1/6 INT in {state:?} must return 0x0C"
            );
        }

        // REAL mode 0x32/1/6 in Abort also returns 0x0C.
        dev.supervisor = SupervisorState::Idle;
        num.set_data_type(&mut dev, 0x32, 1, DataType::Real.to_raw())
            .unwrap();
        dev.supervisor = SupervisorState::Abort;
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x32, 1, 6),
                    data: &1.5f32.to_le_bytes(),
                },
                &mut out,
                3,
            ),
            Err(CipError::ObjectStateConflict)
        );
        // 0x33/1/6 Setpoint continues to return 0x10 DeviceStateConflict.
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x33, 1, 6),
                    data: &100i16.to_le_bytes(),
                },
                &mut out,
                3,
            ),
            Err(CipError::DeviceStateConflict)
        );
    }
}
