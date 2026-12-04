#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Mass Flow Controller (Device Type `0x1A` / `26`) profile for DeviceNet, CIP Vol. 1 §6-29.
//!
//! Thin, zero-heap, `#![no_std]` wrapper over [`FlowControllerProfile`] configured with
//! `SENSORS = 1` (Flow sensor `0x31/1`), S-Device Supervisor (`0x30`), optional S-Analog
//! Actuator (`0x32`), S-Single-Stage Controller (`0x33`), and optional S-Gas Calibration
//! (`0x34`). Supports `INT` Assemblies `{2, 6, 7, 8}` and optional `REAL` Assemblies
//! `{14, 18, 19, 20}`, defaulting to Poll input Assembly `2` and output Assembly `7`
//! ([`DEFAULT_POLL`]).
//!
//! Enable the `host-codec` feature to re-export host-side Assembly encoders and decoders
//! from `cip-semiconductor-objects`.
//!
//! # Examples
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use devicenet_core::CipError;
//! use devicenet_mfc::{
//!     DeviceCapabilities, IntInputs, Mfc, OutputUpdate, PollConfig, SemiconductorDevice,
//! };
//!
//! struct App {
//!     setpoint: i16,
//! }
//!
//! impl SemiconductorDevice for App {
//!     fn capabilities(&self) -> DeviceCapabilities {
//!         DeviceCapabilities::mfc()
//!     }
//!     fn product_name(&self) -> &str {
//!         "Demo MFC"
//!     }
//!     fn int_inputs(&self) -> IntInputs {
//!         IntInputs {
//!             flow: self.setpoint,
//!             setpoint: self.setpoint,
//!             ..IntInputs::default()
//!         }
//!     }
//!     fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
//!         if let Some(sp) = update.setpoint {
//!             self.setpoint = sp;
//!         }
//!         Ok(())
//!     }
//! }
//!
//! let mfc = Mfc::new(App { setpoint: 500 });
//! let poll = mfc.poll_config(2, 7)?;
//! assert_eq!(
//!     poll,
//!     PollConfig {
//!         input_instance: 2,
//!         output_instance: 7,
//!         input_size: 3,
//!         output_size: 2,
//!     }
//! );
//! # Ok(())
//! # }
//! ```

use core::mem::MaybeUninit;

pub use cip_semiconductor_objects::protocol::{
    ActuatorAttr, ActuatorOverride, ActuatorSafeState, ActuatorStatusBit, CommonException0Bit,
    CommonException1Bit, ControllerAttr, ControllerControlMode, ControllerSafeState,
    ControllerStatusBit, EngineeringUnitGroup, ExceptionStatusBit, GasCalAttr, GasCalService,
    GasCalSubclass, SemiClassId, SensorAttr, SensorSafeState, SensorService, SensorStatusBit,
    SensorSubclass, SupervisorAttr, SupervisorDeviceStatus, SupervisorService,
};
use cip_semiconductor_objects::protocol::{MFC_SENSOR_INSTANCES, assembly};
pub use cip_semiconductor_objects::{
    ActuatorSnapshot, AssemblyBinding, AssemblyLayout, AssemblySpec, DataType, DeviceCapabilities,
    ExceptionDetail, FlowControllerProfile, FlowSnapshot, IntInputs, NumericState, OutputUpdate,
    ProcessSample, RealInputs, RealOutputUpdate, RealUpstream, SemiconductorDevice, ShortText,
    StandardBytes, StandardValue, SupervisorCommand, SupervisorEvent, SupervisorState,
    ValveOverride, VendorAssemblySpec, decode_f32, decode_i16, encode_f32,
};
#[cfg(feature = "host-codec")]
pub use cip_semiconductor_objects::{
    decode_int_input_assembly, decode_real_input_assembly, encode_int_output_assembly,
    encode_real_output_assembly,
};
pub use devicenet_core::ResetKind;
pub use devicenet_core::protocol::{
    AckHandlerAttr, AckHandlerService, AssemblyAttr, CipClassAttr, CipClassId, CipDataType,
    CipGeneralStatus, CipInstanceId, CipService, ConnectionAttr, ConnectionInstanceType,
    ConnectionState, ConnectionWatchdogAction, DeviceNetAdditionalStatus, DeviceNetAllocFlag,
    DeviceNetAttr, DeviceNetBoi, DeviceNetService, IdentityAttr, IdentityExtStatus,
    IdentityResetType, IdentityStatusBit, MessageRouterAttr, PredefinedConnectionInstance,
    UcmmService,
};
use devicenet_core::{
    CipError, ExplicitError, IoDirection, ObjectDictionary, ObjectPath, Request, RoutedDictionary,
};
pub use devicenet_device::{
    Device, DeviceConfig, NoStorage, NonvolatileStore, PollAssemblyMap, PollConfig,
    PredefinedConnection,
};

/// CIP Device Type for Mass Flow Controller (`0x1A`, Vol. 1 Ed. 3.37 §6-29).
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MfcDeviceType {
    /// Mass Flow Controller (`0x1A` = `26`).
    Mfc = 0x1A,
}

/// CIP Device Type for Mass Flow Controller (Vol. 1 Ed. 3.37 §6-29).
pub const DEVICE_TYPE: u16 = 0x1A;

/// Number of S-Analog Sensor (`0x31`) instances for MFC (`1`, Vol. 1 §6-29.1 Table 6-29.1).
pub const SENSOR_COUNT: u16 = 1;

/// S-Analog Sensor (`0x31`) instance IDs for MFC (Vol. 1 §6-29.1.2 Table 6-29.2).
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MfcSensorInstance {
    /// Primary mass flow sensor (Instance `1`).
    Flow = 1,
}

/// S-Analog Actuator (`0x32`) instance IDs for MFC (Vol. 1 §6-29.1 Table 6-29.1).
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MfcActuatorInstance {
    /// Control valve actuator (Instance `1`).
    Valve = 1,
}

/// S-Single-Stage Controller (`0x33`) instance IDs for MFC (Vol. 1 §6-29.1 Table 6-29.1).
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MfcControllerInstance {
    /// Mass flow closed-loop controller (Instance `1`).
    Flow = 1,
}

/// Standard MFC Assembly (`0x04`) instance IDs (CIP Vol. 1 Ed. 3.37 §6-29.4 Table 6-29.6/6-29.7).
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MfcAssembly {
    /// Input Assembly `1`: Flow (`INT`, 2 bytes).
    InputFlow = 1,
    /// Input Assembly `2` (default): Exception Status and Flow (`INT`, 3 bytes).
    InputStatusFlow = 2,
    /// Input Assembly `3`: Exception Status, Flow, and Valve (`INT`, 5 bytes).
    InputStatusFlowValve = 3,
    /// Input Assembly `4`: Exception Status, Flow, and Setpoint (`INT`, 5 bytes).
    InputStatusFlowSp = 4,
    /// Input Assembly `5`: Exception Status, Flow, Setpoint, and Valve (`INT`, 7 bytes).
    InputStatusFlowSpValve = 5,
    /// Input Assembly `6`: Exception Status, Flow, Setpoint, Valve, and Override (`INT`, 8 bytes).
    InputExtended = 6,
    /// Output Assembly `7` (default): Setpoint (`INT`, 2 bytes).
    OutputSetpoint = 7,
    /// Output Assembly `8`: Valve Override and Setpoint (`INT`, 3 bytes).
    OutputOverrideSetpoint = 8,
    /// Input Assembly `9`: Exception Status only (1 byte).
    InputStatus = 9,
    /// Input Assembly `10`: Exception Detail Alarm (8 bytes).
    InputExcAlarm = 10,
    /// Input Assembly `11`: Exception Detail Warning (8 bytes).
    InputExcWarning = 11,
    /// Input Assembly `12`: Exception Detail Alarm and Warning (15 bytes).
    InputExcAlarmWarning = 12,
    /// Input Assembly `13`: Floating-point Flow (`REAL`, 4 bytes).
    InputRealFlow = 13,
    /// Input Assembly `14`: Floating-point Exception Status and Flow (`REAL`, 5 bytes).
    InputRealStatusFlow = 14,
    /// Input Assembly `15`: Floating-point Exception Status, Flow, and Valve (`REAL`, 9 bytes).
    InputRealStatusFlowValve = 15,
    /// Input Assembly `16`: Floating-point Exception Status, Flow, and Setpoint (`REAL`, 9 bytes).
    InputRealStatusFlowSp = 16,
    /// Input Assembly `17`: Floating-point Exception Status, Flow, Setpoint, and Valve (`REAL`, 13 bytes).
    InputRealStatusFlowSpValve = 17,
    /// Input Assembly `18`: Floating-point Exception Status, Flow, Setpoint, Valve, and Override (`REAL`, 14 bytes).
    InputRealExtended = 18,
    /// Output Assembly `19`: Floating-point Setpoint (`REAL`, 4 bytes).
    OutputRealSetpoint = 19,
    /// Output Assembly `20`: Valve Override and floating-point Setpoint (`REAL`, 5 bytes).
    OutputRealOverrideSetpoint = 20,
}

impl MfcAssembly {
    /// Returns the fixed byte length of this MFC Assembly (CIP Vol. 1 Table 6-29.7).
    #[must_use]
    pub const fn byte_len(self) -> usize {
        match self {
            Self::InputFlow => assembly_size::SIZE_INPUT_1,
            Self::InputStatusFlow => assembly_size::SIZE_INPUT_2,
            Self::InputStatusFlowValve => assembly_size::SIZE_INPUT_3,
            Self::InputStatusFlowSp => assembly_size::SIZE_INPUT_4,
            Self::InputStatusFlowSpValve => assembly_size::SIZE_INPUT_5,
            Self::InputExtended => assembly_size::SIZE_INPUT_6,
            Self::OutputSetpoint => assembly_size::SIZE_OUTPUT_7,
            Self::OutputOverrideSetpoint => assembly_size::SIZE_OUTPUT_8,
            Self::InputStatus => assembly_size::SIZE_INPUT_9,
            Self::InputExcAlarm => assembly_size::SIZE_INPUT_10,
            Self::InputExcWarning => assembly_size::SIZE_INPUT_11,
            Self::InputExcAlarmWarning => assembly_size::SIZE_INPUT_12,
            Self::InputRealFlow => assembly_size::SIZE_INPUT_13,
            Self::InputRealStatusFlow => assembly_size::SIZE_INPUT_14,
            Self::InputRealStatusFlowValve => assembly_size::SIZE_INPUT_15,
            Self::InputRealStatusFlowSp => assembly_size::SIZE_INPUT_16,
            Self::InputRealStatusFlowSpValve => assembly_size::SIZE_INPUT_17,
            Self::InputRealExtended => assembly_size::SIZE_INPUT_18,
            Self::OutputRealSetpoint => assembly_size::SIZE_OUTPUT_19,
            Self::OutputRealOverrideSetpoint => assembly_size::SIZE_OUTPUT_20,
        }
    }

    /// Returns `true` if this assembly is a consuming output assembly.
    #[must_use]
    pub const fn is_output(self) -> bool {
        matches!(
            self,
            Self::OutputSetpoint
                | Self::OutputOverrideSetpoint
                | Self::OutputRealSetpoint
                | Self::OutputRealOverrideSetpoint
        )
    }

    /// Returns `true` if this assembly uses `REAL` (`0xCA`) process values.
    #[must_use]
    pub const fn is_real(self) -> bool {
        matches!(
            self,
            Self::InputRealFlow
                | Self::InputRealStatusFlow
                | Self::InputRealStatusFlowValve
                | Self::InputRealStatusFlowSp
                | Self::InputRealStatusFlowSpValve
                | Self::InputRealExtended
                | Self::OutputRealSetpoint
                | Self::OutputRealOverrideSetpoint
        )
    }
}

/// Standard MFC Assembly (`0x04`) fixed byte sizes (CIP Vol. 1 Ed. 3.37 §6-29.4 Table 6-29.7).
pub mod assembly_size {
    /// Byte length of [`MfcAssembly::InputFlow`](super::MfcAssembly::InputFlow) (`2`).
    pub const SIZE_INPUT_1: usize = 2;
    /// Byte length of [`MfcAssembly::InputStatusFlow`](super::MfcAssembly::InputStatusFlow) (`3`).
    pub const SIZE_INPUT_2: usize = 3;
    /// Byte length of [`MfcAssembly::InputStatusFlowValve`](super::MfcAssembly::InputStatusFlowValve) (`5`).
    pub const SIZE_INPUT_3: usize = 5;
    /// Byte length of [`MfcAssembly::InputStatusFlowSp`](super::MfcAssembly::InputStatusFlowSp) (`5`).
    pub const SIZE_INPUT_4: usize = 5;
    /// Byte length of [`MfcAssembly::InputStatusFlowSpValve`](super::MfcAssembly::InputStatusFlowSpValve) (`7`).
    pub const SIZE_INPUT_5: usize = 7;
    /// Byte length of [`MfcAssembly::InputExtended`](super::MfcAssembly::InputExtended) (`8`).
    pub const SIZE_INPUT_6: usize = 8;
    /// Byte length of [`MfcAssembly::OutputSetpoint`](super::MfcAssembly::OutputSetpoint) (`2`).
    pub const SIZE_OUTPUT_7: usize = 2;
    /// Byte length of [`MfcAssembly::OutputOverrideSetpoint`](super::MfcAssembly::OutputOverrideSetpoint) (`3`).
    pub const SIZE_OUTPUT_8: usize = 3;
    /// Byte length of [`MfcAssembly::InputStatus`](super::MfcAssembly::InputStatus) (`1`).
    pub const SIZE_INPUT_9: usize = 1;
    /// Byte length of [`MfcAssembly::InputExcAlarm`](super::MfcAssembly::InputExcAlarm) (`8`).
    pub const SIZE_INPUT_10: usize = 8;
    /// Byte length of [`MfcAssembly::InputExcWarning`](super::MfcAssembly::InputExcWarning) (`8`).
    pub const SIZE_INPUT_11: usize = 8;
    /// Byte length of [`MfcAssembly::InputExcAlarmWarning`](super::MfcAssembly::InputExcAlarmWarning) (`15`).
    pub const SIZE_INPUT_12: usize = 15;
    /// Byte length of [`MfcAssembly::InputRealFlow`](super::MfcAssembly::InputRealFlow) (`4`).
    pub const SIZE_INPUT_13: usize = 4;
    /// Byte length of [`MfcAssembly::InputRealStatusFlow`](super::MfcAssembly::InputRealStatusFlow) (`5`).
    pub const SIZE_INPUT_14: usize = 5;
    /// Byte length of [`MfcAssembly::InputRealStatusFlowValve`](super::MfcAssembly::InputRealStatusFlowValve) (`9`).
    pub const SIZE_INPUT_15: usize = 9;
    /// Byte length of [`MfcAssembly::InputRealStatusFlowSp`](super::MfcAssembly::InputRealStatusFlowSp) (`9`).
    pub const SIZE_INPUT_16: usize = 9;
    /// Byte length of [`MfcAssembly::InputRealStatusFlowSpValve`](super::MfcAssembly::InputRealStatusFlowSpValve) (`13`).
    pub const SIZE_INPUT_17: usize = 13;
    /// Byte length of [`MfcAssembly::InputRealExtended`](super::MfcAssembly::InputRealExtended) (`14`).
    pub const SIZE_INPUT_18: usize = 14;
    /// Byte length of [`MfcAssembly::OutputRealSetpoint`](super::MfcAssembly::OutputRealSetpoint) (`4`).
    pub const SIZE_OUTPUT_19: usize = 4;
    /// Byte length of [`MfcAssembly::OutputRealOverrideSetpoint`](super::MfcAssembly::OutputRealOverrideSetpoint) (`5`).
    pub const SIZE_OUTPUT_20: usize = 5;
}

const _: () = {
    assert!(assembly_size::SIZE_INPUT_1 == assembly::SIZE_INPUT_1);
    assert!(assembly_size::SIZE_INPUT_2 == assembly::SIZE_INPUT_2);
    assert!(assembly_size::SIZE_INPUT_3 == assembly::SIZE_INPUT_3);
    assert!(assembly_size::SIZE_INPUT_4 == assembly::SIZE_INPUT_4);
    assert!(assembly_size::SIZE_INPUT_5 == assembly::SIZE_INPUT_5);
    assert!(assembly_size::SIZE_INPUT_6 == assembly::SIZE_INPUT_6);
    assert!(assembly_size::SIZE_OUTPUT_7 == assembly::SIZE_OUTPUT_7);
    assert!(assembly_size::SIZE_OUTPUT_8 == assembly::SIZE_OUTPUT_8);
    assert!(assembly_size::SIZE_INPUT_9 == assembly::SIZE_INPUT_9);
    assert!(assembly_size::SIZE_INPUT_10 == assembly::SIZE_INPUT_10);
    assert!(assembly_size::SIZE_INPUT_11 == assembly::SIZE_INPUT_11);
    assert!(assembly_size::SIZE_INPUT_12 == assembly::SIZE_INPUT_12);
    assert!(assembly_size::SIZE_INPUT_13 == assembly::SIZE_INPUT_13);
    assert!(assembly_size::SIZE_INPUT_14 == assembly::SIZE_INPUT_14);
    assert!(assembly_size::SIZE_INPUT_15 == assembly::SIZE_INPUT_15);
    assert!(assembly_size::SIZE_INPUT_16 == assembly::SIZE_INPUT_16);
    assert!(assembly_size::SIZE_INPUT_17 == assembly::SIZE_INPUT_17);
    assert!(assembly_size::SIZE_INPUT_18 == assembly::SIZE_INPUT_18);
    assert!(assembly_size::SIZE_OUTPUT_19 == assembly::SIZE_OUTPUT_19);
    assert!(assembly_size::SIZE_OUTPUT_20 == assembly::SIZE_OUTPUT_20);
};

/// MFC Device Exception Detail byte bitmasks (CIP Vol. 1 §6-29.7.1.2 Table 6-29.10).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MfcDeviceExceptionBit {
    /// Bit 0 (`0x01`): S-Analog Sensor reading not valid (Warning Detail only; always `0` in Alarm).
    ReadingValid = 0x01,
    /// Bit 1 (`0x02`): S-Analog Sensor flow below low threshold.
    FlowLow = 0x02,
    /// Bit 2 (`0x04`): S-Analog Sensor flow above high threshold.
    FlowHigh = 0x04,
    /// Bit 3 (`0x08`): S-Single-Stage Controller flow control error band exceeded.
    FlowControl = 0x08,
    /// Bit 4 (`0x10`): S-Analog Actuator valve position below low threshold.
    ValveLow = 0x10,
    /// Bit 5 (`0x20`): S-Analog Actuator valve position above high threshold.
    ValveHigh = 0x20,
}

/// Default Poll mapping, CIP Volume 1 Ed. 3.37, Tables 6-29.6/7.
///
/// cbindgen:ignore
pub const DEFAULT_POLL: PollConfig = PollConfig {
    input_instance: assembly::INPUT_2,
    output_instance: assembly::OUTPUT_7,
    input_size: assembly::SIZE_INPUT_2_U8,
    output_size: assembly::SIZE_OUTPUT_7_U8,
};

/// Mass Flow Controller (`DEVICE_TYPE = 0x1A`) object dictionary wrapper over
/// [`FlowControllerProfile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mfc<A> {
    profile: FlowControllerProfile<A, MFC_SENSOR_INSTANCES>,
}

/// [`Device`] specialized for an [`Mfc`] profile application.
pub type MfcDevice<A, S = NoStorage, const EXP_CAP: usize = 64, const IO_CAP: usize = 255> =
    Device<Mfc<A>, S, EXP_CAP, IO_CAP>;

impl<A: SemiconductorDevice> Mfc<A> {
    /// Wraps a [`SemiconductorDevice`] implementation as an MFC (`SENSORS = 1`) profile.
    #[must_use]
    pub const fn new(app: A) -> Self {
        Self {
            profile: FlowControllerProfile::new(app),
        }
    }

    /// Initializes an [`Mfc`] directly inside caller-owned [`MaybeUninit`] storage.
    pub fn init_in_place(slot: &mut MaybeUninit<Self>, app: A) -> &mut Self {
        slot.write(Self::new(app))
    }

    /// Wraps an already-constructed single-sensor [`FlowControllerProfile`].
    #[must_use]
    pub const fn from_profile(profile: FlowControllerProfile<A, 1>) -> Self {
        Self { profile }
    }

    /// Borrows the underlying application device.
    #[must_use]
    pub const fn app(&self) -> &A {
        self.profile.device()
    }

    /// Mutably borrows the underlying application device.
    #[must_use]
    pub fn app_mut(&mut self) -> &mut A {
        self.profile.device_mut()
    }

    /// Unwraps the underlying application device.
    #[must_use]
    pub fn into_app(self) -> A {
        self.profile.into_device()
    }

    /// Borrows the underlying [`FlowControllerProfile`].
    #[must_use]
    pub const fn profile(&self) -> &FlowControllerProfile<A, 1> {
        &self.profile
    }

    /// Mutably borrows the underlying [`FlowControllerProfile`].
    #[must_use]
    pub fn profile_mut(&mut self) -> &mut FlowControllerProfile<A, 1> {
        &mut self.profile
    }

    /// Returns the static capabilities declared by the application device.
    #[must_use]
    pub fn capabilities(&self) -> DeviceCapabilities {
        self.profile.capabilities()
    }

    /// Computes the device-wide coherent numeric representation (`INT` vs `REAL`).
    ///
    /// # Errors
    ///
    /// Propagates any error encountered while probing per-instance `Data_Type` slots.
    pub fn active_representation(&mut self) -> Result<DataType, CipError> {
        self.profile.active_representation()
    }

    /// Resolves and validates a Poll `(input, output)` assembly pair supported by this application.
    ///
    /// [`Device::select_poll`] uses this layout before allocating the connection.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidAttributeValue`] if either assembly is unsupported or
    ///   the pair mixes `INT` and `REAL`.
    /// - Returns [`CipError::InvalidParameter`] if either byte length exceeds `u8::MAX`.
    pub fn poll_config(&self, input: u16, output: u16) -> Result<PollConfig, CipError> {
        let (input_size, output_size) = self.profile.poll_sizes_u8(input, output)?;
        Ok(PollConfig {
            input_instance: input,
            output_instance: output,
            input_size,
            output_size,
        })
    }

    /// Resolves and validates a predefined `(input, output)` assembly pair (`0` omits a direction).
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidAttributeValue`] if either non-zero assembly is unsupported
    ///   or the pair mixes `INT` and `REAL`.
    /// - Returns [`CipError::InvalidParameter`] if the sizes violate `kind` constraints (e.g.
    ///   Bit-Strobe > 8 input / > 1 output bytes, or non-zero assemblies on Explicit).
    pub fn predefined_config(
        &self,
        kind: PredefinedConnection,
        input: u16,
        output: u16,
    ) -> Result<PollConfig, CipError> {
        let (input_size, output_size) = match kind {
            PredefinedConnection::BitStrobe => self.profile.bit_strobe_sizes_u8(input, output)?,
            PredefinedConnection::Explicit => {
                let sizes = self.profile.predefined_sizes_u8(input, output)?;
                if input != 0 || output != 0 {
                    return Err(CipError::InvalidParameter);
                }
                sizes
            }
            _ => self.profile.predefined_sizes_u8(input, output)?,
        };
        Ok(PollConfig {
            input_instance: input,
            output_instance: output,
            input_size,
            output_size,
        })
    }
}

/// Constructs an [`MfcDevice`] hosting an [`Mfc`] object dictionary.
#[must_use]
pub fn new_device<
    A: SemiconductorDevice,
    S: NonvolatileStore,
    const EXP_CAP: usize,
    const IO_CAP: usize,
>(
    config: DeviceConfig,
    app: A,
) -> MfcDevice<A, S, EXP_CAP, IO_CAP> {
    Device::new(config, Mfc::new(app))
}

/// Initializes an [`MfcDevice`] directly in caller-owned [`MaybeUninit`] storage.
pub fn init_device_in_place<
    A: SemiconductorDevice,
    S: NonvolatileStore,
    const EXP_CAP: usize,
    const IO_CAP: usize,
>(
    slot: &mut MaybeUninit<MfcDevice<A, S, EXP_CAP, IO_CAP>>,
    config: DeviceConfig,
    app: A,
) -> &mut MfcDevice<A, S, EXP_CAP, IO_CAP> {
    Device::init_in_place(slot, config, Mfc::new(app))
}

impl<A: SemiconductorDevice> PollAssemblyMap for Mfc<A> {
    fn poll_config(&self, input: u16, output: u16) -> Result<PollConfig, CipError> {
        Mfc::poll_config(self, input, output)
    }

    fn predefined_config(
        &self,
        kind: PredefinedConnection,
        input: u16,
        output: u16,
    ) -> Result<PollConfig, CipError> {
        Mfc::predefined_config(self, kind, input, output)
    }
}

impl<A: SemiconductorDevice> ObjectDictionary for Mfc<A> {
    fn supports_io_path_config(&self) -> bool {
        self.profile.supports_io_path_config()
    }

    fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        self.profile.resolve_io_assembly_size(instance, direction)
    }

    fn validate_io_assemblies(
        &self,
        input: Option<u16>,
        output: Option<u16>,
    ) -> Result<(), CipError> {
        self.profile.validate_io_assemblies(input, output)
    }

    fn io_data_received(&mut self) {
        self.profile.io_data_received();
    }

    fn io_connection_opened(&mut self, input: Option<u16>, output: Option<u16>) {
        self.profile.io_connection_opened(input, output);
    }

    fn io_connection_closed(&mut self, input: Option<u16>, output: Option<u16>) {
        self.profile.io_connection_closed(input, output);
    }

    fn product_name(&self) -> &str {
        self.profile.product_name()
    }

    fn identity_status(&self) -> u16 {
        self.profile.identity_status()
    }

    fn reset_application(&mut self, kind: ResetKind) {
        self.profile.reset_application(kind);
    }

    fn class_ids(&self, out: &mut [u16]) -> usize {
        self.profile.class_ids(out)
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        self.profile.claims_extension(path, service)
    }

    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
        self.profile.dispatch(request, output)
    }

    fn dispatch_explicit(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.profile.dispatch_explicit(request, output)
    }
}

impl<A: SemiconductorDevice> RoutedDictionary for Mfc<A> {
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        self.profile.declares(path, service)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devicenet_core::{ExtendedDictionary, Identity, MacId};

    const GET: u8 = 0x0e;
    const SET: u8 = 0x10;

    fn req(
        service: u8,
        class: u16,
        instance: u16,
        attribute: Option<u16>,
        data: &[u8],
    ) -> Request<'_> {
        Request {
            service,
            path: ObjectPath {
                class,
                instance,
                attribute,
            },
            data,
        }
    }

    fn attr_req(
        service: u8,
        class: u16,
        instance: u16,
        attribute: u16,
        data: &[u8],
    ) -> Request<'_> {
        req(service, class, instance, Some(attribute), data)
    }

    #[derive(Clone)]
    struct TestMfcApp {
        caps: DeviceCapabilities,
        state: SupervisorState,
        int_status: u8,
        int_flow: i16,
        int_setpoint: i16,
        int_valve: i16,
        override_mode: ValveOverride,
        real_status: u8,
        real_flow: f32,
        real_setpoint: f32,
        real_valve: f32,
        nv_types: [DataType; 3], // 0x31/1, 0x32/1, 0x33/1
        nv_units: u16,
        resets: [Option<ResetKind>; 4],
        reset_count: usize,
        events: [Option<SupervisorEvent>; 8],
        event_count: usize,
    }

    impl TestMfcApp {
        fn new(caps: DeviceCapabilities) -> Self {
            Self {
                caps,
                state: SupervisorState::Idle,
                int_status: 0x03,
                int_flow: -300,
                int_setpoint: 0x1234,
                int_valve: 450,
                override_mode: ValveOverride::Normal,
                real_status: 0x05,
                real_flow: 12.5,
                real_setpoint: 25.25,
                real_valve: 60.0,
                nv_types: [DataType::Int; 3],
                nv_units: 0x1001,
                resets: [None; 4],
                reset_count: 0,
                events: [None; 8],
                event_count: 0,
            }
        }
    }

    impl SemiconductorDevice for TestMfcApp {
        fn capabilities(&self) -> DeviceCapabilities {
            self.caps
        }

        fn product_name(&self) -> &str {
            "Mass Flow Controller"
        }

        fn int_inputs(&self) -> IntInputs {
            IntInputs {
                status: self.int_status,
                flow: self.int_flow,
                setpoint: self.int_setpoint,
                valve: self.int_valve,
                override_mode: self.override_mode,
                upstream: None,
            }
        }

        fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
            if let Some(sp) = update.setpoint {
                self.int_setpoint = sp;
            }
            if let Some(mode) = update.override_mode {
                self.override_mode = mode;
            }
            if let Some(v) = update.valve {
                self.int_valve = v;
            }
            Ok(())
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            if !self.caps.supports_real() {
                return Err(CipError::AttributeNotSupported);
            }
            Ok(RealInputs {
                status: self.real_status,
                flow: self.real_flow,
                setpoint: self.real_setpoint,
                valve: self.real_valve,
                override_mode: self.override_mode,
                upstream: None,
            })
        }

        fn apply_real_outputs(&mut self, update: RealOutputUpdate) -> Result<(), CipError> {
            if !self.caps.supports_real() {
                return Err(CipError::AttributeNotSupported);
            }
            if let Some(sp) = update.setpoint {
                self.real_setpoint = sp;
            }
            if let Some(mode) = update.override_mode {
                self.override_mode = mode;
            }
            if let Some(v) = update.valve {
                self.real_valve = v;
            }
            Ok(())
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            match (path.class, path.instance, path.attribute) {
                (0x31, 1, Some(3)) => Ok(StandardValue::Usint(self.nv_types[0].to_raw())),
                (0x32, 1, Some(3)) if self.caps.supports_actuator() => {
                    Ok(StandardValue::Usint(self.nv_types[1].to_raw()))
                }
                (0x33, 1, Some(3)) => Ok(StandardValue::Usint(self.nv_types[2].to_raw())),
                (0x31, 1, Some(4)) => Ok(StandardValue::Uint(self.nv_units)),
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            match (path.class, path.instance, path.attribute, value) {
                (0x31, 1, Some(3), StandardValue::Usint(raw)) => {
                    self.nv_types[0] = DataType::from_raw(raw)?;
                    Ok(())
                }
                (0x32, 1, Some(3), StandardValue::Usint(raw)) if self.caps.supports_actuator() => {
                    self.nv_types[1] = DataType::from_raw(raw)?;
                    Ok(())
                }
                (0x33, 1, Some(3), StandardValue::Usint(raw)) => {
                    self.nv_types[2] = DataType::from_raw(raw)?;
                    Ok(())
                }
                (0x31, 1, Some(4), StandardValue::Uint(units)) => {
                    self.nv_units = units;
                    Ok(())
                }
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            Ok(self.state)
        }

        fn supervisor_event(&mut self, event: SupervisorEvent) -> Result<(), CipError> {
            if self.event_count < self.events.len() {
                self.events[self.event_count] = Some(event);
                self.event_count += 1;
            }
            Ok(())
        }

        fn reset_application(&mut self, kind: ResetKind) {
            if self.reset_count < self.resets.len() {
                self.resets[self.reset_count] = Some(kind);
                self.reset_count += 1;
            }
            self.int_setpoint = 0;
            self.real_setpoint = 0.0;
            self.override_mode = ValveOverride::Normal;
            if kind == ResetKind::RestoreDefaults {
                self.nv_types = [DataType::Int; 3];
                self.nv_units = 0x1001;
            }
        }
    }

    #[derive(Default)]
    struct MemStore {
        boi: Option<u8>,
        clears: usize,
    }

    impl NonvolatileStore for MemStore {
        fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
            if key.class == 0x03 && key.attribute == Some(3) {
                if let Some(v) = self.boi {
                    out[0] = v;
                    return Ok(Some(1));
                }
                return Ok(None);
            }
            Ok(None)
        }

        fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
            if key.class == 0x03 && key.attribute == Some(3) {
                self.boi = Some(data[0]);
            }
            Ok(())
        }

        fn clear_all(&mut self) -> Result<(), CipError> {
            self.boi = None;
            self.clears += 1;
            Ok(())
        }
    }

    #[test]
    fn mfc_assemblies_2_6_7_8_14_18_19_20_and_capability_gating() {
        assert_eq!(DEVICE_TYPE, 0x1a);
        assert_eq!(
            DEFAULT_POLL,
            PollConfig {
                input_instance: 2,
                output_instance: 7,
                input_size: 3,
                output_size: 2,
            }
        );

        let full_caps = DeviceCapabilities::mfc_with_actuator().with_real();
        let mut mfc = Mfc::new(TestMfcApp::new(full_caps));

        // All 4 paired Poll configurations + reversed/mixed/EMFC rejections.
        for (input, output, in_len, out_len) in
            [(2, 7, 3, 2), (6, 8, 8, 3), (14, 19, 5, 4), (18, 20, 14, 5)]
        {
            let cfg = mfc.poll_config(input, output).unwrap();
            assert_eq!(
                cfg,
                PollConfig {
                    input_instance: input,
                    output_instance: output,
                    input_size: in_len,
                    output_size: out_len,
                }
            );
            assert_eq!(
                mfc.poll_config(output, input),
                Err(CipError::InvalidAttributeValue)
            );
        }
        assert_eq!(mfc.poll_config(2, 19), Err(CipError::InvalidAttributeValue));
        assert_eq!(mfc.poll_config(14, 7), Err(CipError::InvalidAttributeValue));
        assert_eq!(mfc.poll_config(21, 7), Err(CipError::InvalidAttributeValue));
        assert_eq!(
            mfc.poll_config(23, 19),
            Err(CipError::InvalidAttributeValue)
        );

        // Predefined configs allow omitted direction (`0`) and validate BitStrobe <= 8B.
        assert_eq!(
            mfc.predefined_config(PredefinedConnection::ChangeOfState, 2, 0),
            Ok(PollConfig {
                input_instance: 2,
                output_instance: 0,
                input_size: 3,
                output_size: 0,
            })
        );
        assert_eq!(
            mfc.predefined_config(PredefinedConnection::BitStrobe, 6, 0),
            Ok(PollConfig {
                input_instance: 6,
                output_instance: 0,
                input_size: 8,
                output_size: 0,
            })
        );
        assert_eq!(
            mfc.predefined_config(PredefinedConnection::BitStrobe, 18, 0),
            Err(CipError::InvalidParameter)
        );
        assert_eq!(
            mfc.predefined_config(PredefinedConnection::Cyclic, 7, 2),
            Err(CipError::InvalidAttributeValue)
        );

        let mut out = [0u8; 16];

        // Assembly 2 (INT Status + Flow, 3B)
        assert_eq!(mfc.dispatch(attr_req(GET, 4, 2, 3, &[]), &mut out), Ok(3));
        assert_eq!(&out[..3], &[0x03, 0xd4, 0xfe]);

        // Assembly 6 (INT Status + Flow + Setpoint + Valve + Override, 8B)
        assert_eq!(mfc.dispatch(attr_req(GET, 4, 6, 3, &[]), &mut out), Ok(8));
        assert_eq!(&out[..8], &[0x03, 0xd4, 0xfe, 0x34, 0x12, 0xc2, 0x01, 0]);

        // Assembly 7 (INT Setpoint output, 2B)
        assert_eq!(
            mfc.dispatch(attr_req(SET, 4, 7, 3, &(-500i16).to_le_bytes()), &mut out),
            Ok(0)
        );
        assert_eq!(mfc.dispatch(attr_req(GET, 4, 7, 3, &[]), &mut out), Ok(2));
        assert_eq!(&out[..2], &(-500i16).to_le_bytes());

        // Assembly 8 (INT Override + Setpoint output, 3B)
        assert_eq!(
            mfc.dispatch(
                attr_req(SET, 4, 8, 3, &[ValveOverride::Open as u8, 0x10, 0x01]),
                &mut out
            ),
            Ok(0)
        );
        assert_eq!(mfc.dispatch(attr_req(GET, 4, 8, 3, &[]), &mut out), Ok(3));
        assert_eq!(&out[..3], &[ValveOverride::Open as u8, 0x10, 0x01]);

        // Assembly 14 (REAL Status + Flow, 5B)
        assert_eq!(mfc.dispatch(attr_req(GET, 4, 14, 3, &[]), &mut out), Ok(5));
        assert_eq!(out[0], 0x05);
        assert_eq!(&out[1..5], &12.5f32.to_le_bytes());

        // Assembly 19 (REAL Setpoint output, 4B)
        assert_eq!(
            mfc.dispatch(attr_req(SET, 4, 19, 3, &42.5f32.to_le_bytes()), &mut out),
            Ok(0)
        );
        assert_eq!(mfc.dispatch(attr_req(GET, 4, 19, 3, &[]), &mut out), Ok(4));
        assert_eq!(&out[..4], &42.5f32.to_le_bytes());

        // Assembly 20 (REAL Override + Setpoint output, 5B)
        let mut a20 = [0u8; 5];
        a20[0] = ValveOverride::Hold as u8;
        a20[1..5].copy_from_slice(&77.25f32.to_le_bytes());
        assert_eq!(mfc.dispatch(attr_req(SET, 4, 20, 3, &a20), &mut out), Ok(0));
        assert_eq!(mfc.dispatch(attr_req(GET, 4, 20, 3, &[]), &mut out), Ok(5));
        assert_eq!(&out[..5], &a20);

        // Assembly 18 (REAL Status + Flow + Setpoint + Valve + Override, 14B)
        assert_eq!(mfc.dispatch(attr_req(GET, 4, 18, 3, &[]), &mut out), Ok(14));
        assert_eq!(out[0], 0x05);
        assert_eq!(&out[1..5], &12.5f32.to_le_bytes());
        assert_eq!(&out[5..9], &77.25f32.to_le_bytes());
        assert_eq!(&out[9..13], &60.0f32.to_le_bytes());
        assert_eq!(out[13], ValveOverride::Hold as u8);

        // EMFC assemblies 21 and 23 do not exist on MFC.
        for emfc_inst in [21, 23] {
            assert_eq!(
                mfc.dispatch(attr_req(GET, 4, emfc_inst, 3, &[]), &mut out),
                Err(CipError::ObjectDoesNotExist)
            );
        }

        // Minimal MFC without actuator or REAL hides {6, 8, 14, 18, 19, 20}.
        let mut minimal = Mfc::new(TestMfcApp::new(DeviceCapabilities::mfc()));
        for hidden in [6, 8, 14, 18, 19, 20] {
            assert_eq!(
                minimal.dispatch(attr_req(GET, 4, hidden, 3, &[]), &mut out),
                Err(CipError::ObjectDoesNotExist)
            );
        }
        assert_eq!(
            minimal.poll_config(6, 8),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            minimal.poll_config(14, 19),
            Err(CipError::InvalidAttributeValue)
        );
    }

    #[test]
    fn assembly_class0_and_attribute4_size_match_capabilities() {
        let mut out = [0u8; 8];

        // 1) Basic MFC {2, 7} -> max=7, count=2
        let mut basic = Mfc::new(TestMfcApp::new(DeviceCapabilities::mfc()));
        assert_eq!(basic.dispatch(attr_req(GET, 4, 0, 1, &[]), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 2);
        assert_eq!(basic.dispatch(attr_req(GET, 4, 0, 2, &[]), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 7);
        assert_eq!(basic.dispatch(attr_req(GET, 4, 0, 3, &[]), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 2);
        assert_eq!(
            basic.dispatch(attr_req(SET, 4, 0, 2, &[8, 0]), &mut out),
            Err(CipError::ServiceNotSupported)
        );

        // 2) Actuator INT MFC {2, 6, 7, 8} -> max=8, count=4
        let mut act = Mfc::new(TestMfcApp::new(DeviceCapabilities::mfc_with_actuator()));
        assert_eq!(act.dispatch(attr_req(GET, 4, 0, 2, &[]), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 8);
        assert_eq!(act.dispatch(attr_req(GET, 4, 0, 3, &[]), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 4);

        // 3) Actuator + REAL MFC {2, 6, 7, 8, 14, 18, 19, 20} -> max=20, count=8
        let mut full = Mfc::new(TestMfcApp::new(
            DeviceCapabilities::mfc_with_actuator().with_real(),
        ));
        assert_eq!(full.dispatch(attr_req(GET, 4, 0, 2, &[]), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 20);
        assert_eq!(full.dispatch(attr_req(GET, 4, 0, 3, &[]), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 8);

        for (inst, expected_size, is_output) in [
            (2u16, 3u16, false),
            (6, 8, false),
            (7, 2, true),
            (8, 3, true),
            (14, 5, false),
            (18, 14, false),
            (19, 4, true),
            (20, 5, true),
        ] {
            assert_eq!(
                full.dispatch(attr_req(GET, 4, inst, 4, &[]), &mut out),
                Ok(2)
            );
            assert_eq!(u16::from_le_bytes([out[0], out[1]]), expected_size);
            let expected_err = if is_output {
                CipError::AttributeNotSettable
            } else {
                CipError::ServiceNotSupported
            };
            assert_eq!(
                full.dispatch(attr_req(SET, 4, inst, 4, &[0, 0]), &mut out),
                Err(expected_err)
            );
        }
    }

    #[test]
    fn datatype_and_int_real_mutual_exclusion() {
        let mut mfc = Mfc::new(TestMfcApp::new(
            DeviceCapabilities::mfc_with_actuator().with_real(),
        ));
        let mut out = [0u8; 8];

        // Default representation is INT (0xC3).
        assert_eq!(mfc.active_representation(), Ok(DataType::Int));
        assert_eq!(
            mfc.dispatch(attr_req(GET, 0x31, 1, 3, &[]), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], DataType::Int.to_raw());

        // Set all Data_Type instances to REAL (0xCA) when idle and no I/O is open.
        for class in [0x31, 0x32, 0x33] {
            assert_eq!(
                mfc.dispatch(
                    attr_req(SET, class, 1, 3, &[DataType::Real.to_raw()]),
                    &mut out
                ),
                Ok(0)
            );
        }
        assert_eq!(mfc.active_representation(), Ok(DataType::Real));
        assert_eq!(
            mfc.dispatch(attr_req(GET, 0x30, 1, 12, &[]), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], 0x05);

        // Open INT I/O connection (2, 7) -> active_io_format becomes INT.
        mfc.validate_io_assemblies(Some(2), Some(7)).unwrap();
        mfc.io_connection_opened(Some(2), Some(7));
        assert_eq!(mfc.active_representation(), Ok(DataType::Int));
        assert_eq!(
            mfc.dispatch(attr_req(GET, 0x30, 1, 12, &[]), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], 0x03);

        // Same-format INT (6, 8) allowed; conflicting REAL (14, 19) rejected.
        mfc.validate_io_assemblies(Some(6), Some(8)).unwrap();
        mfc.io_connection_opened(Some(6), Some(8));
        assert_eq!(
            mfc.validate_io_assemblies(Some(14), Some(19)),
            Err(CipError::ObjectStateConflict)
        );

        // Explicit Data_Type change & REAL output write blocked while INT I/O active.
        assert_eq!(
            mfc.dispatch(
                attr_req(SET, 0x31, 1, 3, &[DataType::Real.to_raw()]),
                &mut out
            ),
            Err(CipError::ObjectStateConflict)
        );
        assert_eq!(
            mfc.dispatch(attr_req(SET, 4, 19, 3, &1.0f32.to_le_bytes()), &mut out),
            Err(CipError::ObjectStateConflict)
        );

        // Closing one connection retains lock; closing the last releases lock.
        mfc.io_connection_closed(Some(2), Some(7));
        assert_eq!(
            mfc.validate_io_assemblies(Some(14), Some(19)),
            Err(CipError::ObjectStateConflict)
        );
        mfc.io_connection_closed(Some(6), Some(8));

        // Now REAL I/O (14, 19) opens and blocks INT (2, 7) + INT output write (7).
        mfc.validate_io_assemblies(Some(14), Some(19)).unwrap();
        mfc.io_connection_opened(Some(14), Some(19));
        assert_eq!(mfc.active_representation(), Ok(DataType::Real));
        assert_eq!(
            mfc.validate_io_assemblies(Some(2), Some(7)),
            Err(CipError::ObjectStateConflict)
        );
        assert_eq!(
            mfc.dispatch(attr_req(SET, 4, 7, 3, &10i16.to_le_bytes()), &mut out),
            Err(CipError::ObjectStateConflict)
        );
    }

    #[test]
    fn reset_kind_type0_vs_type1_and_mfc_device_integration() {
        let cfg = DeviceConfig::group2_only(
            MacId::new(4).unwrap(),
            Identity {
                vendor_id: 0x1234,
                device_type: DEVICE_TYPE,
                product_code: 0x0001,
                major_revision: 1,
                minor_revision: 2,
                serial_number: 0xdead_beef,
            },
        );

        let mut slot: MaybeUninit<MfcDevice<TestMfcApp, MemStore>> = MaybeUninit::uninit();
        let dev = init_device_in_place(
            &mut slot,
            cfg,
            TestMfcApp::new(DeviceCapabilities::mfc_with_actuator().with_real()),
        );
        let store = MemStore {
            boi: Some(1),
            ..MemStore::default()
        };
        dev.bind_storage(store).unwrap();
        dev.select_poll(DEFAULT_POLL.input_instance, DEFAULT_POLL.output_instance)
            .unwrap();

        let mut out = [0u8; 32];
        // Message Router Object_list includes 0x01, 0x02, 0x03, 0x04, 0x05, (0x2B if cos/cyclic), 0x30..0x33 (no 0x34).
        let list_len = dev.dispatch(attr_req(GET, 2, 1, 1, &[]), &mut out).unwrap();
        let count = u16::from_le_bytes([out[0], out[1]]) as usize;
        assert_eq!(list_len, 2 + count * 2);
        let mut classes = [0u16; 16];
        for i in 0..count {
            classes[i] = u16::from_le_bytes([out[2 + i * 2], out[3 + i * 2]]);
        }
        let has_ack = dev
            .dispatch(attr_req(GET, 0x2b, 0, 1, &[]), &mut out)
            .is_ok();
        let expected_classes: &[u16] = if has_ack {
            &[0x01, 0x02, 0x03, 0x04, 0x05, 0x2b, 0x30, 0x31, 0x32, 0x33]
        } else {
            &[0x01, 0x02, 0x03, 0x04, 0x05, 0x30, 0x31, 0x32, 0x33]
        };
        assert_eq!(&classes[..count], expected_classes);

        // Configure non-default NV parameters: Data_Type = REAL (0xCA) and Sensor Units = 0x2002.
        for class in [0x31, 0x32, 0x33] {
            assert_eq!(
                dev.dispatch(
                    attr_req(SET, class, 1, 3, &[DataType::Real.to_raw()]),
                    &mut out
                ),
                Ok(0)
            );
        }
        assert_eq!(
            dev.dispatch(
                attr_req(SET, 0x31, 1, 4, &0x2002u16.to_le_bytes()),
                &mut out
            ),
            Ok(0)
        );
        assert_eq!(
            dev.dispatch(attr_req(SET, 4, 19, 3, &33.5f32.to_le_bytes()), &mut out),
            Ok(0)
        );

        // Invalid Identity Reset type (2) rejected with InvalidParameter.
        assert_eq!(
            dev.dispatch(req(0x05, 1, 1, None, &[2]), &mut out),
            Err(CipError::InvalidParameter)
        );

        // Type 0 (PowerCycle): retains NV DataType (0xCA), NV Units (0x2002), and BOI (1).
        assert_eq!(dev.dispatch(req(0x05, 1, 1, None, &[0]), &mut out), Ok(0));
        assert_eq!(
            dev.dictionary().app().resets[0],
            Some(ResetKind::PowerCycle)
        );
        assert_eq!(
            dev.dictionary().app().real_setpoint.to_bits(),
            0.0f32.to_bits()
        );
        assert_eq!(
            dev.dispatch(attr_req(GET, 0x31, 1, 3, &[]), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], DataType::Real.to_raw());
        assert_eq!(
            dev.dispatch(attr_req(GET, 0x31, 1, 4, &[]), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 0x2002);
        assert_eq!(dev.dispatch(attr_req(GET, 3, 1, 3, &[]), &mut out), Ok(1));
        assert_eq!(out[0], 1);

        // Type 1 (RestoreDefaults): clears NV store, resets BOI=0, DataType=INT (0xC3), Units=0x1001.
        assert_eq!(dev.dispatch(req(0x05, 1, 1, None, &[1]), &mut out), Ok(0));
        assert_eq!(
            dev.dictionary().app().resets[1],
            Some(ResetKind::RestoreDefaults)
        );
        for class in [0x31, 0x32, 0x33] {
            assert_eq!(
                dev.dispatch(attr_req(GET, class, 1, 3, &[]), &mut out),
                Ok(1)
            );
            assert_eq!(out[0], DataType::Int.to_raw());
        }
        assert_eq!(
            dev.dispatch(attr_req(GET, 0x31, 1, 4, &[]), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 0x1001);
        assert_eq!(dev.dispatch(attr_req(GET, 3, 1, 3, &[]), &mut out), Ok(1));
        assert_eq!(out[0], 0);
    }

    struct VendorClass;
    impl RoutedDictionary for VendorClass {
        fn declares(&self, path: ObjectPath, _service: u8) -> bool {
            path.class == 0x70
        }
    }
    impl ObjectDictionary for VendorClass {
        fn class_ids(&self, out: &mut [u16]) -> usize {
            if let Some(slot) = out.first_mut() {
                *slot = 0x70;
                1
            } else {
                0
            }
        }
        fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
            if request.path.class == 0x70 && request.service == GET {
                output[0] = 0xab;
                Ok(1)
            } else {
                Err(CipError::PathDestinationUnknown)
            }
        }
    }

    #[test]
    fn extended_dictionary_retains_mfc_poll_map_and_class_ids() {
        let ext = ExtendedDictionary::new(
            Mfc::new(TestMfcApp::new(DeviceCapabilities::mfc())),
            VendorClass,
        );
        assert_eq!(ext.poll_config(2, 7), Ok(DEFAULT_POLL));
        let mut ids = [0u16; 8];
        let count = ext.class_ids(&mut ids);
        assert_eq!(&ids[..count], &[0x04, 0x30, 0x31, 0x33, 0x70]);
    }

    #[test]
    fn standard_mfc_enums_match_vol1_section_6_29() {
        assert_eq!(MfcDeviceType::Mfc as u16, DEVICE_TYPE);
        assert_eq!(SENSOR_COUNT, MFC_SENSOR_INSTANCES);
        assert_eq!(MfcSensorInstance::Flow as u16, 1);
        assert_eq!(MfcActuatorInstance::Valve as u16, 1);
        assert_eq!(MfcControllerInstance::Flow as u16, 1);
        assert_eq!(MfcAssembly::InputStatusFlow.byte_len(), 3);
        assert_eq!(MfcAssembly::InputExtended.byte_len(), 8);
        assert_eq!(MfcAssembly::OutputSetpoint.byte_len(), 2);
        assert_eq!(MfcAssembly::OutputOverrideSetpoint.byte_len(), 3);
        assert_eq!(MfcAssembly::InputRealStatusFlow.byte_len(), 5);
        assert_eq!(MfcAssembly::InputRealExtended.byte_len(), 14);
        assert_eq!(MfcAssembly::OutputRealSetpoint.byte_len(), 4);
        assert_eq!(MfcAssembly::OutputRealOverrideSetpoint.byte_len(), 5);
        assert!(MfcAssembly::InputRealStatusFlow.is_real());
        assert!(!MfcAssembly::InputStatusFlow.is_real());
        assert!(MfcAssembly::OutputSetpoint.is_output());
        assert!(!MfcAssembly::InputStatusFlow.is_output());
    }
}
