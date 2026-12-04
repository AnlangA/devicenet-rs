#![no_std]
#![forbid(unsafe_code)]

//! CIP Semiconductor S-Series (`0x30`–`0x34`) objects and shared MFC/EMFC profile logic.
//!
//! Implements zero-heap, `#![no_std]` object routing, Assembly (`0x04`) codecs, `Data_Type`
//! persistence, and INT/REAL mutual exclusion per CIP Vol. 1 Ed. 3.37 §§5A-5, 5A-35..5A-39,
//! §6-29 (MFC `0x1A`), and §6-39 (EMFC `0x27`).

use core::fmt;

use devicenet_core::{CipError, ObjectPath, ResetKind};

pub mod numeric;
pub mod profile;
pub mod protocol;
pub mod standard;

use protocol::{EMFC_SENSOR_INSTANCES, assembly};
use standard::write_slice;

pub use numeric::{
    AssemblyBinding, DataType, NumericState, RealInputs, RealOutputUpdate, RealUpstream,
    assembly_binding, decode_f32, decode_i16, encode_f32,
};
#[cfg(feature = "host-codec")]
pub use numeric::{decode_real_input_assembly, encode_real_output_assembly};
pub use profile::{AssemblySpec, FlowControllerProfile, VendorAssemblySpec};
pub use standard::{
    ExceptionDetail, GasCalibrationSlot, ProfileKind, ShortText, StandardBytes, StandardValue,
    SupervisorCommand, SupervisorEvent, SupervisorState, encode_gas_calibration_list,
    gas_calibration_list_value, read_gas_slot_attribute, write_gas_slot_attribute,
};

/// Feature flags exposed by a `DeviceNet` Semiconductor MFC/EMFC device.
///
/// Reflects the optional and conditional object/assembly capabilities defined in
/// CIP Vol. 1 Ed. 3.37 §6-29 (MFC) and §6-39 (EMFC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeviceCapabilities(u8);

impl DeviceCapabilities {
    const ACTUATOR: u8 = 1 << 0;
    const REAL: u8 = 1 << 1;
    const GAS_CALIBRATION: u8 = 1 << 2;
    const EXTENDED_EXCEPTION: u8 = 1 << 3;

    /// Standard MFC (Device Type `0x1A`) baseline capabilities (no actuator, INT-only).
    #[must_use]
    pub const fn mfc() -> Self {
        Self(0)
    }

    /// Standard MFC (Device Type `0x1A`) capabilities with S-Analog Actuator (`0x32`).
    #[must_use]
    pub const fn mfc_with_actuator() -> Self {
        Self(Self::ACTUATOR)
    }

    /// Standard EMFC (Device Type `0x27`) baseline capabilities.
    #[must_use]
    pub const fn emfc() -> Self {
        Self(Self::ACTUATOR | Self::GAS_CALIBRATION | Self::EXTENDED_EXCEPTION)
    }

    /// Enables S-Analog Actuator (`0x32`) and actuator assemblies (`6`/`8` and `18`/`20`).
    #[must_use]
    pub const fn with_actuator(self) -> Self {
        Self(self.0 | Self::ACTUATOR)
    }

    /// Disables S-Analog Actuator (`0x32`) and actuator assemblies.
    #[must_use]
    pub const fn without_actuator(self) -> Self {
        Self(self.0 & !Self::ACTUATOR)
    }

    /// Enables `REAL` (`0xCA`) process representation and assemblies (`14`/`18`/`19`/`20`/`23`).
    #[must_use]
    pub const fn with_real(self) -> Self {
        Self(self.0 | Self::REAL)
    }

    /// Disables `REAL` (`0xCA`) process representation and assemblies.
    #[must_use]
    pub const fn without_real(self) -> Self {
        Self(self.0 & !Self::REAL)
    }

    /// Enables S-Gas Calibration (`0x34`) and Sensor attribute `35`.
    #[must_use]
    pub const fn with_gas_calibration(self) -> Self {
        Self(self.0 | Self::GAS_CALIBRATION)
    }

    /// Disables S-Gas Calibration (`0x34`) and Sensor attribute `35`.
    #[must_use]
    pub const fn without_gas_calibration(self) -> Self {
        Self(self.0 & !Self::GAS_CALIBRATION)
    }

    /// Enables `Exception_Detail_Alarm` (`0x30/1/13`) and `Exception_Detail_Warning` (`0x30/1/14`).
    #[must_use]
    pub const fn with_extended_exception(self) -> Self {
        Self(self.0 | Self::EXTENDED_EXCEPTION)
    }

    /// Disables extended exception detail attributes (`0x30/1/13..=14`).
    #[must_use]
    pub const fn without_extended_exception(self) -> Self {
        Self(self.0 & !Self::EXTENDED_EXCEPTION)
    }

    /// Returns `true` if S-Analog Actuator (`0x32`) and actuator assemblies are supported.
    #[must_use]
    pub const fn supports_actuator(self) -> bool {
        (self.0 & Self::ACTUATOR) != 0
    }

    /// Returns `true` if `REAL` (`0xCA`) representation and REAL assemblies are supported.
    #[must_use]
    pub const fn supports_real(self) -> bool {
        (self.0 & Self::REAL) != 0
    }

    /// Returns `true` if S-Gas Calibration (`0x34`) and Sensor attribute `35` are supported.
    #[must_use]
    pub const fn supports_gas_calibration(self) -> bool {
        (self.0 & Self::GAS_CALIBRATION) != 0
    }

    /// Returns `true` if extended exception detail attributes (`0x30/1/13..=14`) are supported.
    #[must_use]
    pub const fn supports_extended_exception(self) -> bool {
        (self.0 & Self::EXTENDED_EXCEPTION) != 0
    }
}

impl Default for DeviceCapabilities {
    fn default() -> Self {
        Self::mfc()
    }
}

/// Valve override mode for S-Analog Actuator (`0x32/1/5`) and Output Assemblies (`8`/`20`).
///
/// CIP Vol. 1 Ed. 3.37 §5A-37.3.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `value` is outside `0..=4`.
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

impl TryFrom<u8> for ValveOverride {
    type Error = CipError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_raw(value)
    }
}

impl From<ValveOverride> for u8 {
    fn from(mode: ValveOverride) -> Self {
        mode as Self
    }
}

impl fmt::Display for ValveOverride {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Normal => "normal",
            Self::Closed => "closed",
            Self::Open => "open",
            Self::Hold => "hold",
            Self::Safe => "safe",
        })
    }
}

/// Upstream pressure and temperature snapshot in `INT` representation (EMFC Assembly 21).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct IntUpstream {
    pub pressure: i16,
    pub temperature: i16,
}

/// Atomic baseline flow snapshot in `INT` representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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
    /// Returns optional upstream pressure and temperature telemetry.
    #[must_use]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct OutputUpdate {
    pub setpoint: Option<i16>,
    pub override_mode: Option<ValveOverride>,
    pub valve: Option<i16>,
}

/// Scalar calibration reference passed to [`SensorCalibrationCommand`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SensorCalibrationValue {
    Int(i16),
    Real(f32),
}

/// Explicit calibration service targeting S-Analog Sensor (`0x31`).
#[non_exhaustive]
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
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the application rejects the output update.
    fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError>;

    /// Reads an atomic `REAL` process snapshot when `capabilities().real` is true.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::AttributeNotSupported`] by default or any application read error.
    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        Err(CipError::AttributeNotSupported)
    }

    /// Applies a `REAL` setpoint, override mode, and/or valve command.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::AttributeNotSupported`] by default or any application write error.
    fn apply_real_outputs(&mut self, _update: RealOutputUpdate) -> Result<(), CipError> {
        Err(CipError::AttributeNotSupported)
    }

    /// Reads an optional or device-specific standard S-series attribute (`0x30..=0x34`).
    ///
    /// Returning `Err(CipError::AttributeNotSupported)` or
    /// `Err(CipError::ResourceUnavailable)` for `Data_Type` (`attr == 3` on `0x31..=0x33`)
    /// lets [`NumericState`] fall back cleanly to RAM-owned defaults (`DataType::Int`).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::AttributeNotSupported`] when the attribute is not implemented,
    /// or another [`CipError`] describing why the attribute could not be read.
    fn read_standard(&self, _path: ObjectPath) -> Result<StandardValue, CipError> {
        Err(CipError::AttributeNotSupported)
    }

    /// Writes an optional or device-specific standard S-series attribute (`0x30..=0x34`).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::AttributeNotSupported`] when the attribute is not implemented,
    /// or another [`CipError`] describing why the write was rejected.
    fn write_standard(&mut self, _path: ObjectPath, _value: StandardValue) -> Result<(), CipError> {
        Err(CipError::AttributeNotSupported)
    }

    /// Current S-Device Supervisor (`0x30`) state, if tracked by the application.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ResourceUnavailable`] when the device does not track supervisor state.
    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        Err(CipError::ResourceUnavailable)
    }

    /// Notifies the application of an I/O connection lifecycle event.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the application cannot process the lifecycle notification.
    fn supervisor_event(&mut self, _event: SupervisorEvent) -> Result<(), CipError> {
        Ok(())
    }

    /// Executes an S-Device Supervisor (`0x30`) explicit service command.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ServiceNotSupported`] by default or a state/device error if rejected.
    fn supervisor_command(&mut self, _command: SupervisorCommand) -> Result<(), CipError> {
        Err(CipError::ServiceNotSupported)
    }

    /// Executes an S-Analog Sensor (`0x31`) `Zero_Adjust` (`0x4B`) or `Gain_Adjust` (`0x4C`) service.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the sensor rejects the calibration command.
    fn calibrate_sensor(&mut self, _command: SensorCalibrationCommand) -> Result<(), CipError> {
        Ok(())
    }

    /// Resets application state in response to Identity Reset (`Type 0` or `Type 1`).
    fn reset_application(&mut self, _kind: ResetKind) {}

    /// Declares optional vendor-specific Assembly (`0x04`, instances `100..=199`) descriptors.
    fn vendor_assemblies(&self) -> &[VendorAssemblySpec] {
        &[]
    }

    /// Reads the raw wire image of a vendor-specific Assembly (`0x04`, `100..=199`).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ObjectDoesNotExist`] by default or an application read error.
    fn read_vendor_assembly(&self, _instance: u16, _output: &mut [u8]) -> Result<usize, CipError> {
        Err(CipError::ObjectDoesNotExist)
    }

    /// Writes the raw wire image of a vendor-specific Output Assembly (`0x04`, `100..=199`).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ObjectDoesNotExist`] by default or an application write error.
    fn write_vendor_assembly(&mut self, _instance: u16, _data: &[u8]) -> Result<(), CipError> {
        Err(CipError::ObjectDoesNotExist)
    }
}

/// Supported Assembly (`0x04`) layout descriptor.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
        self.byte_len_u16() as usize
    }

    /// Returns the fixed byte size as a CIP `UINT` (`u16`) without narrowing casts.
    #[must_use]
    pub const fn byte_len_u16(self) -> u16 {
        match self {
            Self::Output7 => 2,
            Self::Input2 | Self::Output8 => 3,
            Self::Output19 => 4,
            Self::Input14 | Self::Output20 => 5,
            Self::Input21 => 7,
            Self::Input6 => 8,
            Self::Input23 => 13,
            Self::Input18 => 14,
        }
    }

    /// Returns the numeric representation ([`DataType::Int`] or [`DataType::Real`]) of this layout.
    #[must_use]
    pub const fn data_type(self) -> DataType {
        if self.is_real() {
            DataType::Real
        } else {
            DataType::Int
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
///
/// Rejects unknown or unsupported assemblies and mixed `INT`/`REAL` pairs per
/// CIP Vol. 1 Ed. 3.37 §6-29 and §6-39.
///
/// # Errors
///
/// Returns [`CipError::InvalidAttributeValue`] if either assembly ID is unsupported under
/// `capabilities`/`sensors` or if an `INT` assembly is paired with a `REAL` assembly.
pub const fn poll_sizes(
    input: Option<u16>,
    output: Option<u16>,
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> Result<(usize, usize), CipError> {
    match assembly_binding(input, output, capabilities, sensors) {
        Ok(binding) => Ok((binding.output_len, binding.input_len)),
        Err(err) => Err(err),
    }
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
        assembly::INPUT_6 if capabilities.supports_actuator() => Some(AssemblyLayout::Input6),
        assembly::INPUT_14 if capabilities.supports_real() => Some(AssemblyLayout::Input14),
        assembly::INPUT_18 if capabilities.supports_real() && capabilities.supports_actuator() => {
            Some(AssemblyLayout::Input18)
        }
        assembly::INPUT_21 if sensors >= EMFC_SENSOR_INSTANCES => Some(AssemblyLayout::Input21),
        assembly::INPUT_23 if sensors >= EMFC_SENSOR_INSTANCES && capabilities.supports_real() => {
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
        assembly::OUTPUT_8 if capabilities.supports_actuator() => Some(AssemblyLayout::Output8),
        assembly::OUTPUT_19 if capabilities.supports_real() => Some(AssemblyLayout::Output19),
        assembly::OUTPUT_20 if capabilities.supports_real() && capabilities.supports_actuator() => {
            Some(AssemblyLayout::Output20)
        }
        _ => None,
    }
}

/// Encodes an `INT` input assembly (`2`, `6`, or `21`).
///
/// # Errors
///
/// - Returns [`CipError::ReplyDataTooLarge`] if `output` is shorter than `layout.byte_len()`.
/// - Returns [`CipError::AttributeNotSupported`] if `layout` is not an `INT` input layout.
pub fn encode_int_input_assembly(
    layout: AssemblyLayout,
    inputs: &IntInputs,
    output: &mut [u8],
) -> Result<usize, CipError> {
    match layout {
        AssemblyLayout::Input2 => {
            let [f0, f1] = inputs.flow.to_le_bytes();
            write_slice(output, &[inputs.status, f0, f1])
        }
        AssemblyLayout::Input6 => {
            let [f0, f1] = inputs.flow.to_le_bytes();
            let [s0, s1] = inputs.setpoint.to_le_bytes();
            let [v0, v1] = inputs.valve.to_le_bytes();
            write_slice(
                output,
                &[
                    inputs.status,
                    f0,
                    f1,
                    s0,
                    s1,
                    v0,
                    v1,
                    u8::from(inputs.override_mode),
                ],
            )
        }
        AssemblyLayout::Input21 => {
            let upstream = inputs.upstream.unwrap_or_default();
            let [f0, f1] = inputs.flow.to_le_bytes();
            let [p0, p1] = upstream.pressure.to_le_bytes();
            let [t0, t1] = upstream.temperature.to_le_bytes();
            write_slice(output, &[inputs.status, f0, f1, p0, p1, t0, t1])
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Decodes an `INT` output assembly (`7` or `8`).
///
/// # Errors
///
/// - Returns [`CipError::NotEnoughData`] or [`CipError::TooMuchData`] if `data.len()` does not
///   match `layout.byte_len()`.
/// - Returns [`CipError::InvalidAttributeValue`] if Assembly `8` carries an invalid override code.
/// - Returns [`CipError::AttributeNotSupported`] if `layout` is not an `INT` output layout.
pub fn decode_int_output_assembly(
    layout: AssemblyLayout,
    data: &[u8],
) -> Result<OutputUpdate, CipError> {
    check_exact_len(data.len(), layout.byte_len())?;
    match layout {
        AssemblyLayout::Output7 => {
            let bytes = <[u8; 2]>::try_from(data).map_err(|_| CipError::NotEnoughData)?;
            Ok(OutputUpdate {
                setpoint: Some(i16::from_le_bytes(bytes)),
                override_mode: None,
                valve: None,
            })
        }
        AssemblyLayout::Output8 => {
            let [mode_raw, sp0, sp1] =
                <[u8; 3]>::try_from(data).map_err(|_| CipError::NotEnoughData)?;
            Ok(OutputUpdate {
                override_mode: Some(ValveOverride::from_raw(mode_raw)?),
                setpoint: Some(i16::from_le_bytes([sp0, sp1])),
                valve: None,
            })
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

pub(crate) const fn check_exact_len(data_len: usize, expected: usize) -> Result<(), CipError> {
    if data_len < expected {
        return Err(CipError::NotEnoughData);
    }
    if data_len > expected {
        return Err(CipError::TooMuchData);
    }
    Ok(())
}

/// Decodes an `INT` input assembly (`2`, `6`, or `21`) produced by a device.
///
/// # Errors
///
/// - Returns [`CipError::NotEnoughData`] if `data` is shorter than `layout.byte_len()`.
/// - Returns [`CipError::TooMuchData`] if `data` is longer than `layout.byte_len()`.
/// - Returns [`CipError::InvalidAttributeValue`] if `Input6` carries an invalid [`ValveOverride`] byte.
/// - Returns [`CipError::AttributeNotSupported`] if `layout` is not an `INT` input layout.
#[cfg(feature = "host-codec")]
pub fn decode_int_input_assembly(
    layout: AssemblyLayout,
    data: &[u8],
) -> Result<IntInputs, CipError> {
    check_exact_len(data.len(), layout.byte_len())?;
    match layout {
        AssemblyLayout::Input2 => Ok(IntInputs {
            status: data[0],
            flow: i16::from_le_bytes([data[1], data[2]]),
            ..IntInputs::default()
        }),
        AssemblyLayout::Input6 => Ok(IntInputs {
            status: data[0],
            flow: i16::from_le_bytes([data[1], data[2]]),
            setpoint: i16::from_le_bytes([data[3], data[4]]),
            valve: i16::from_le_bytes([data[5], data[6]]),
            override_mode: ValveOverride::from_raw(data[7])?,
            upstream: None,
        }),
        AssemblyLayout::Input21 => Ok(IntInputs {
            status: data[0],
            flow: i16::from_le_bytes([data[1], data[2]]),
            upstream: Some(IntUpstream {
                pressure: i16::from_le_bytes([data[3], data[4]]),
                temperature: i16::from_le_bytes([data[5], data[6]]),
            }),
            ..IntInputs::default()
        }),
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Encodes an `INT` output assembly (`7` or `8`) sent by a host/scanner.
///
/// # Errors
///
/// - Returns [`CipError::ReplyDataTooLarge`] if `output` is shorter than `layout.byte_len()`.
/// - Returns [`CipError::AttributeNotSupported`] if `layout` is not an `INT` output layout.
#[cfg(feature = "host-codec")]
pub fn encode_int_output_assembly(
    layout: AssemblyLayout,
    update: &OutputUpdate,
    output: &mut [u8],
) -> Result<usize, CipError> {
    let setpoint = update.setpoint.unwrap_or(0);
    match layout {
        AssemblyLayout::Output7 => write_slice(output, &setpoint.to_le_bytes()),
        AssemblyLayout::Output8 => {
            let ovr = u8::from(update.override_mode.unwrap_or_default());
            let [s0, s1] = setpoint.to_le_bytes();
            write_slice(output, &[ovr, s0, s1])
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_sizes_rejects_mixed_int_and_real_assemblies() {
        let caps = DeviceCapabilities::emfc().with_real();
        assert_eq!(poll_sizes(Some(2), Some(7), caps, 3), Ok((2, 3)));
        assert_eq!(poll_sizes(Some(14), Some(19), caps, 3), Ok((4, 5)));
        assert_eq!(
            poll_sizes(Some(2), Some(19), caps, 3),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            poll_sizes(Some(14), Some(7), caps, 3),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            poll_sizes(Some(23), Some(8), caps, 3),
            Err(CipError::InvalidAttributeValue)
        );
    }

    #[test]
    fn valve_override_conversions_round_trip() {
        for (raw, mode) in [
            (0u8, ValveOverride::Normal),
            (1, ValveOverride::Closed),
            (2, ValveOverride::Open),
            (3, ValveOverride::Hold),
            (4, ValveOverride::Safe),
        ] {
            assert_eq!(ValveOverride::try_from(raw), Ok(mode));
            assert_eq!(u8::from(mode), raw);
        }
        assert_eq!(
            ValveOverride::try_from(5),
            Err(CipError::InvalidAttributeValue)
        );
    }

    #[cfg(feature = "host-codec")]
    #[test]
    fn int_host_codecs_round_trip_and_validate() {
        let mut buf = [0u8; 16];
        let in2 = IntInputs {
            status: 0x05,
            flow: -1234,
            ..IntInputs::default()
        };
        let n2 = encode_int_input_assembly(AssemblyLayout::Input2, &in2, &mut buf).unwrap();
        assert_eq!(n2, 3);
        assert_eq!(
            decode_int_input_assembly(AssemblyLayout::Input2, &buf[..n2]),
            Ok(in2)
        );

        let in6 = IntInputs {
            status: 0x81,
            flow: 1000,
            setpoint: 1200,
            valve: 550,
            override_mode: ValveOverride::Hold,
            upstream: None,
        };
        let n6 = encode_int_input_assembly(AssemblyLayout::Input6, &in6, &mut buf).unwrap();
        assert_eq!(n6, 8);
        assert_eq!(
            decode_int_input_assembly(AssemblyLayout::Input6, &buf[..n6]),
            Ok(in6)
        );

        let in21 = IntInputs {
            status: 0x02,
            flow: 345,
            upstream: Some(IntUpstream {
                pressure: 760,
                temperature: 250,
            }),
            ..IntInputs::default()
        };
        let n21 = encode_int_input_assembly(AssemblyLayout::Input21, &in21, &mut buf).unwrap();
        assert_eq!(n21, 7);
        assert_eq!(
            decode_int_input_assembly(AssemblyLayout::Input21, &buf[..n21]),
            Ok(in21)
        );

        let out7 = OutputUpdate {
            setpoint: Some(-42),
            override_mode: None,
            valve: None,
        };
        let o7 = encode_int_output_assembly(AssemblyLayout::Output7, &out7, &mut buf).unwrap();
        assert_eq!(o7, 2);
        assert_eq!(
            decode_int_output_assembly(AssemblyLayout::Output7, &buf[..o7]),
            Ok(out7)
        );

        let out8 = OutputUpdate {
            setpoint: Some(3210),
            override_mode: Some(ValveOverride::Open),
            valve: None,
        };
        let o8 = encode_int_output_assembly(AssemblyLayout::Output8, &out8, &mut buf).unwrap();
        assert_eq!(o8, 3);
        assert_eq!(
            decode_int_output_assembly(AssemblyLayout::Output8, &buf[..o8]),
            Ok(out8)
        );

        assert_eq!(
            decode_int_input_assembly(AssemblyLayout::Input2, &[0x01, 0x02]),
            Err(CipError::NotEnoughData)
        );
        assert_eq!(
            decode_int_input_assembly(AssemblyLayout::Input2, &[0x01, 0x02, 0x03, 0x04]),
            Err(CipError::TooMuchData)
        );
        assert_eq!(
            decode_int_input_assembly(AssemblyLayout::Output7, &[0x00, 0x01]),
            Err(CipError::AttributeNotSupported)
        );
        assert_eq!(
            encode_int_output_assembly(AssemblyLayout::Input2, &out7, &mut buf),
            Err(CipError::AttributeNotSupported)
        );
    }
}
