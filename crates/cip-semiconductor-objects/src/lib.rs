#![no_std]
#![forbid(unsafe_code)]

use devicenet_core::{CipError, ObjectPath, ResetKind};

pub mod numeric;
pub mod profile;
pub mod protocol;
pub mod standard;

use protocol::{EMFC_SENSOR_INSTANCES, assembly};

pub use numeric::{
    AssemblyBinding, DataType, NumericState, RealField, RealInputs, RealOutputUpdate, RealUpstream,
    assembly_binding,
};
pub use profile::{AssemblySpec, FlowControllerProfile};
pub use standard::{
    ExceptionDetail, GasCalibrationSlot, ProfileKind, ShortText, StandardValue, SupervisorCommand,
    SupervisorEvent, SupervisorState, encode_gas_calibration_list, gas_calibration_list_value,
    read_gas_slot_attribute, write_gas_slot_attribute,
};

/// Feature flags exposed by a DeviceNet Semiconductor MFC/EMFC device.
///
/// Reflects the optional and conditional object/assembly capabilities defined in
/// CIP Vol. 1 Ed. 3.37 §6-29 (MFC) and §6-39 (EMFC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceCapabilities {
    /// Supports S-Analog Actuator (`0x32`) and actuator assemblies (`6`/`8` and `18`/`20`).
    pub actuator: bool,
    /// Supports `REAL` (`0xCA`) representation and REAL assemblies (`14`/`18`/`19`/`20`/`23`).
    pub real: bool,
    /// Supports S-Gas Calibration (`0x34`) and Sensor attribute `35`.
    pub gas_calibration: bool,
    /// Supports `Exception_Detail_Alarm` (`0x30/1/13`) and `Exception_Detail_Warning` (`0x30/1/14`).
    pub extended_exception: bool,
}

impl DeviceCapabilities {
    /// Standard MFC (Device Type `0x1A`) baseline capabilities.
    #[must_use]
    pub const fn mfc(actuator: bool) -> Self {
        Self {
            actuator,
            real: false,
            gas_calibration: false,
            extended_exception: false,
        }
    }

    /// Standard EMFC (Device Type `0x27`) baseline capabilities.
    #[must_use]
    pub const fn emfc() -> Self {
        Self {
            actuator: true,
            real: false,
            gas_calibration: true,
            extended_exception: true,
        }
    }

    /// Enables or disables `REAL` (`0xCA`) process representation and assemblies.
    #[must_use]
    pub const fn with_real(mut self, real: bool) -> Self {
        self.real = real;
        self
    }

    /// Enables or disables S-Gas Calibration (`0x34`) and Sensor attribute `35`.
    #[must_use]
    pub const fn with_gas_calibration(mut self, gas_calibration: bool) -> Self {
        self.gas_calibration = gas_calibration;
        self
    }

    /// Enables or disables extended exception detail attributes (`0x30/1/13..=14`).
    #[must_use]
    pub const fn with_extended_exception(mut self, extended_exception: bool) -> Self {
        self.extended_exception = extended_exception;
        self
    }
}

impl Default for DeviceCapabilities {
    fn default() -> Self {
        Self::mfc(false)
    }
}

/// Valve override mode for S-Analog Actuator (`0x32/1/5`) and Output Assemblies (`8`/`20`).
///
/// CIP Vol. 1 Ed. 3.37 §5A-37.3.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ValveOverride {
    #[default]
    Normal = 0,
    Closed = 1,
    Open = 2,
    Hold = 3,
    Safe = 4,
}

impl ValveOverride {
    /// Decodes a raw `USINT` valve override value.
    pub const fn from_raw(value: u8) -> Result<Self, CipError> {
        match value {
            0 => Ok(Self::Normal),
            1 => Ok(Self::Closed),
            2 => Ok(Self::Open),
            3 => Ok(Self::Hold),
            4 => Ok(Self::Safe),
            _ => Err(CipError::InvalidAttributeValue),
        }
    }
}

/// Upstream pressure and temperature snapshot in `INT` representation (EMFC Assembly 21).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IntUpstream {
    pub pressure: i16,
    pub temperature: i16,
}

/// Atomic baseline flow snapshot in `INT` representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FlowSnapshot {
    pub status: u8,
    pub flow: i16,
    pub setpoint: i16,
    pub valve: i16,
    pub override_mode: ValveOverride,
}

impl AsRef<FlowSnapshot> for FlowSnapshot {
    fn as_ref(&self) -> &FlowSnapshot {
        self
    }
}

/// Actuator-only snapshot helper in `INT` representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ActuatorSnapshot {
    pub valve: i16,
    pub override_mode: ValveOverride,
}

impl From<FlowSnapshot> for ActuatorSnapshot {
    fn from(snapshot: FlowSnapshot) -> Self {
        Self {
            valve: snapshot.valve,
            override_mode: snapshot.override_mode,
        }
    }
}

/// Atomic EMFC snapshot in `INT` representation including upstream pressure and temperature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EmfcSnapshot {
    pub base: FlowSnapshot,
    pub pressure: i16,
    pub temperature: i16,
}

impl AsRef<FlowSnapshot> for EmfcSnapshot {
    fn as_ref(&self) -> &FlowSnapshot {
        &self.base
    }
}

/// Common view over `INT` flow snapshots (with optional upstream telemetry).
pub trait ProcessSample: AsRef<FlowSnapshot> {
    fn upstream(&self) -> Option<IntUpstream> {
        None
    }
}

impl ProcessSample for FlowSnapshot {}

impl ProcessSample for EmfcSnapshot {
    fn upstream(&self) -> Option<IntUpstream> {
        Some(IntUpstream {
            pressure: self.pressure,
            temperature: self.temperature,
        })
    }
}

/// Wrapper pairing a `ProcessSample` with explicit actuator state when needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProcessInputs<S> {
    pub sample: S,
}

impl<S: ProcessSample> From<S> for IntInputs {
    fn from(sample: S) -> Self {
        let base = *sample.as_ref();
        Self {
            status: base.status,
            flow: base.flow,
            setpoint: base.setpoint,
            valve: base.valve,
            override_mode: base.override_mode,
            upstream: sample.upstream(),
        }
    }
}

/// Complete `INT` process snapshot returned by [`SemiconductorDevice::int_inputs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IntInputs {
    pub status: u8,
    pub flow: i16,
    pub setpoint: i16,
    pub valve: i16,
    pub override_mode: ValveOverride,
    pub upstream: Option<IntUpstream>,
}

impl IntInputs {
    /// Extracts the baseline [`FlowSnapshot`].
    #[must_use]
    pub const fn flow_snapshot(&self) -> FlowSnapshot {
        FlowSnapshot {
            status: self.status,
            flow: self.flow,
            setpoint: self.setpoint,
            valve: self.valve,
            override_mode: self.override_mode,
        }
    }
}

/// Partial update to `INT` controller/actuator outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OutputUpdate {
    pub setpoint: Option<i16>,
    pub override_mode: Option<ValveOverride>,
    pub valve: Option<i16>,
}

/// Scalar calibration reference passed to [`SensorCalibrationCommand`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SensorCalibrationValue {
    Int(i16),
    Real(f32),
}

/// Explicit calibration service targeting S-Analog Sensor (`0x31`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SensorCalibrationCommand {
    /// `Zero_Adjust` (`0x4B`): optional target matching the sensor's `Data_Type`.
    ZeroAdjust {
        instance: u16,
        target: Option<SensorCalibrationValue>,
    },
    /// `Gain_Adjust` (`0x4C`): required target matching the sensor's `Data_Type`.
    GainAdjust {
        instance: u16,
        target: SensorCalibrationValue,
    },
}

/// Profile-facing device abstraction implemented by MFC and EMFC products.
///
/// Profile routing, Assembly (`0x04`) packing/unpacking, `Data_Type` caching/persistence,
/// Class `0` attributes, and INT/REAL mutual exclusion are implemented once in
/// [`FlowControllerProfile`].
pub trait SemiconductorDevice {
    /// Static capability flags for this device instance.
    fn capabilities(&self) -> DeviceCapabilities;

    /// Device product name reported via CIP Identity (`0x01/1/7`).
    fn product_name(&self) -> &str {
        "DeviceNet Flow Controller"
    }

    /// Reads an atomic `INT` process snapshot.
    fn int_inputs(&self) -> IntInputs;

    /// Applies an `INT` setpoint, override mode, and/or valve command.
    fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError>;

    /// Reads an atomic `REAL` process snapshot when `capabilities().real` is true.
    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        Err(CipError::AttributeNotSupported)
    }

    /// Applies a `REAL` setpoint, override mode, and/or valve command.
    fn apply_real_outputs(&mut self, _update: RealOutputUpdate) -> Result<(), CipError> {
        Err(CipError::AttributeNotSupported)
    }

    /// Reads an optional or device-specific standard S-series attribute (`0x30..=0x34`).
    ///
    /// Returning `Err(CipError::AttributeNotSupported)` or
    /// `Err(CipError::ResourceUnavailable)` for `Data_Type` (`attr == 3` on `0x31..=0x33`)
    /// lets [`NumericState`] fall back cleanly to RAM-owned defaults (`DataType::Int`).
    fn read_standard(&self, _path: ObjectPath) -> Result<StandardValue, CipError> {
        Err(CipError::AttributeNotSupported)
    }

    /// Writes an optional or device-specific standard S-series attribute (`0x30..=0x34`).
    fn write_standard(&mut self, _path: ObjectPath, _value: StandardValue) -> Result<(), CipError> {
        Err(CipError::AttributeNotSupported)
    }

    /// Current S-Device Supervisor (`0x30`) state, if tracked by the application.
    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        Err(CipError::ResourceUnavailable)
    }

    /// Notifies the application of an I/O connection lifecycle event.
    fn supervisor_event(&mut self, _event: SupervisorEvent) -> Result<(), CipError> {
        Ok(())
    }

    /// Executes an S-Device Supervisor (`0x30`) explicit service command.
    fn supervisor_command(&mut self, _command: SupervisorCommand) -> Result<(), CipError> {
        Err(CipError::ServiceNotSupported)
    }

    /// Executes an S-Analog Sensor (`0x31`) `Zero_Adjust` (`0x4B`) or `Gain_Adjust` (`0x4C`) service.
    fn calibrate_sensor(&mut self, _command: SensorCalibrationCommand) -> Result<(), CipError> {
        Ok(())
    }

    /// Resets application state in response to Identity Reset (`Type 0` or `Type 1`).
    fn reset_application(&mut self, _kind: ResetKind) {}
}

/// Supported Assembly (`0x04`) layout descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssemblyLayout {
    Input2,
    Input6,
    Input14,
    Input18,
    Input21,
    Input23,
    Output7,
    Output8,
    Output19,
    Output20,
}

impl AssemblyLayout {
    /// Returns the CIP Assembly instance number.
    #[must_use]
    pub const fn instance(self) -> u16 {
        match self {
            Self::Input2 => assembly::INPUT_2,
            Self::Input6 => assembly::INPUT_6,
            Self::Input14 => assembly::INPUT_14,
            Self::Input18 => assembly::INPUT_18,
            Self::Input21 => assembly::INPUT_21,
            Self::Input23 => assembly::INPUT_23,
            Self::Output7 => assembly::OUTPUT_7,
            Self::Output8 => assembly::OUTPUT_8,
            Self::Output19 => assembly::OUTPUT_19,
            Self::Output20 => assembly::OUTPUT_20,
        }
    }

    /// Returns the fixed byte size reported by Assembly Attribute `4` (`Size`).
    #[must_use]
    pub const fn byte_len(self) -> usize {
        match self {
            Self::Output7 => assembly::SIZE_OUTPUT_7,
            Self::Input2 => assembly::SIZE_INPUT_2,
            Self::Output8 => assembly::SIZE_OUTPUT_8,
            Self::Output19 => assembly::SIZE_OUTPUT_19,
            Self::Input14 => assembly::SIZE_INPUT_14,
            Self::Output20 => assembly::SIZE_OUTPUT_20,
            Self::Input21 => assembly::SIZE_INPUT_21,
            Self::Input6 => assembly::SIZE_INPUT_6,
            Self::Input23 => assembly::SIZE_INPUT_23,
            Self::Input18 => assembly::SIZE_INPUT_18,
        }
    }

    /// Returns `true` if this assembly carries `REAL` (`0xCA`) process values.
    #[must_use]
    pub const fn is_real(self) -> bool {
        matches!(
            self,
            Self::Input14 | Self::Input18 | Self::Input23 | Self::Output19 | Self::Output20
        )
    }

    /// Returns `true` if this assembly is a consuming (output) assembly.
    #[must_use]
    pub const fn is_output(self) -> bool {
        matches!(
            self,
            Self::Output7 | Self::Output8 | Self::Output19 | Self::Output20
        )
    }
}

/// Returns `(consumed_output_bytes, produced_input_bytes)` for a Poll I/O pair.
pub const fn poll_sizes(
    input: Option<u16>,
    output: Option<u16>,
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> Result<(usize, usize), CipError> {
    let input_len = match input {
        Some(id) => match resolve_input_layout(id, capabilities, sensors) {
            Some(layout) => layout.byte_len(),
            None => return Err(CipError::InvalidAttributeValue),
        },
        None => 0,
    };
    let output_len = match output {
        Some(id) => match resolve_output_layout(id, capabilities) {
            Some(layout) => layout.byte_len(),
            None => return Err(CipError::InvalidAttributeValue),
        },
        None => 0,
    };
    Ok((output_len, input_len))
}

/// Resolves an input (producing) Assembly instance ID under `capabilities` and `sensors`.
#[must_use]
pub const fn resolve_input_layout(
    instance: u16,
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> Option<AssemblyLayout> {
    match instance {
        assembly::INPUT_2 => Some(AssemblyLayout::Input2),
        assembly::INPUT_6 if capabilities.actuator => Some(AssemblyLayout::Input6),
        assembly::INPUT_14 if capabilities.real => Some(AssemblyLayout::Input14),
        assembly::INPUT_18 if capabilities.real && capabilities.actuator => {
            Some(AssemblyLayout::Input18)
        }
        assembly::INPUT_21 if sensors >= EMFC_SENSOR_INSTANCES => Some(AssemblyLayout::Input21),
        assembly::INPUT_23 if sensors >= EMFC_SENSOR_INSTANCES && capabilities.real => {
            Some(AssemblyLayout::Input23)
        }
        _ => None,
    }
}

/// Resolves an output (consuming) Assembly instance ID under `capabilities`.
#[must_use]
pub const fn resolve_output_layout(
    instance: u16,
    capabilities: DeviceCapabilities,
) -> Option<AssemblyLayout> {
    match instance {
        assembly::OUTPUT_7 => Some(AssemblyLayout::Output7),
        assembly::OUTPUT_8 if capabilities.actuator => Some(AssemblyLayout::Output8),
        assembly::OUTPUT_19 if capabilities.real => Some(AssemblyLayout::Output19),
        assembly::OUTPUT_20 if capabilities.real && capabilities.actuator => {
            Some(AssemblyLayout::Output20)
        }
        _ => None,
    }
}

/// Encodes an `INT` input assembly (`2`, `6`, or `21`).
pub fn encode_int_input_assembly(
    layout: AssemblyLayout,
    inputs: &IntInputs,
    output: &mut [u8],
) -> Result<usize, CipError> {
    let needed = layout.byte_len();
    if output.len() < needed {
        return Err(CipError::ReplyDataTooLarge);
    }
    match layout {
        AssemblyLayout::Input2 => {
            output[0] = inputs.status;
            output[1..3].copy_from_slice(&inputs.flow.to_le_bytes());
            Ok(3)
        }
        AssemblyLayout::Input6 => {
            output[0] = inputs.status;
            output[1..3].copy_from_slice(&inputs.flow.to_le_bytes());
            output[3..5].copy_from_slice(&inputs.setpoint.to_le_bytes());
            output[5..7].copy_from_slice(&inputs.valve.to_le_bytes());
            output[7] = inputs.override_mode as u8;
            Ok(8)
        }
        AssemblyLayout::Input21 => {
            let upstream = inputs.upstream.unwrap_or_default();
            output[0] = inputs.status;
            output[1..3].copy_from_slice(&inputs.flow.to_le_bytes());
            output[3..5].copy_from_slice(&upstream.pressure.to_le_bytes());
            output[5..7].copy_from_slice(&upstream.temperature.to_le_bytes());
            Ok(7)
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Decodes an `INT` output assembly (`7` or `8`).
pub fn decode_int_output_assembly(
    layout: AssemblyLayout,
    data: &[u8],
) -> Result<OutputUpdate, CipError> {
    let expected = layout.byte_len();
    if data.len() < expected {
        return Err(CipError::NotEnoughData);
    }
    if data.len() > expected {
        return Err(CipError::TooMuchData);
    }
    match layout {
        AssemblyLayout::Output7 => Ok(OutputUpdate {
            setpoint: Some(i16::from_le_bytes([data[0], data[1]])),
            override_mode: None,
            valve: None,
        }),
        AssemblyLayout::Output8 => Ok(OutputUpdate {
            override_mode: Some(ValveOverride::from_raw(data[0])?),
            setpoint: Some(i16::from_le_bytes([data[1], data[2]])),
            valve: None,
        }),
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Maps `Instance` errors: returns `ObjectDoesNotExist` for unknown non-zero instances.
#[must_use]
pub const fn unsupported_instance(instance: u16) -> CipError {
    if instance == 0 {
        CipError::AttributeNotSupported
    } else {
        CipError::ObjectDoesNotExist
    }
}
