#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Enhanced Mass Flow Controller (Device Type `0x27` / `39`) profile for DeviceNet, CIP Vol. 1 §6-39.
//!
//! Thin, zero-heap, `#![no_std]` wrapper over [`FlowControllerProfile`] configured with
//! `SENSORS = 3` (`0x31/1` flow, `0x31/2` upstream pressure, `0x31/3` upstream temperature),
//! S-Device Supervisor (`0x30`), S-Analog Actuator (`0x32`), S-Single-Stage Controller
//! (`0x33`), and S-Gas Calibration (`0x34`). Supports `INT` Assemblies `{2, 6, 7, 8, 21}` and
//! optional `REAL` Assemblies `{14, 18, 19, 20, 23}`, defaulting to Poll input Assembly `2`
//! and output Assembly `7` ([`DEFAULT_POLL`]).
//!
//! Enable the `host-codec` feature to re-export host-side Assembly encoders and decoders
//! from `cip-semiconductor-objects`.
//!
//! # Examples
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use devicenet_emfc::{
//!     CipError, DeviceCapabilities, Emfc, IntInputs, IntUpstream, OutputUpdate, PollConfig,
//!     SemiconductorDevice,
//! };
//!
//! struct App {
//!     setpoint: i16,
//! }
//!
//! impl SemiconductorDevice for App {
//!     fn capabilities(&self) -> DeviceCapabilities {
//!         DeviceCapabilities::emfc()
//!     }
//!     fn product_name(&self) -> &str {
//!         "Demo EMFC"
//!     }
//!     fn int_inputs(&self) -> IntInputs {
//!         IntInputs {
//!             flow: self.setpoint,
//!             setpoint: self.setpoint,
//!             upstream: Some(IntUpstream {
//!                 pressure: 1000,
//!                 temperature: 250,
//!             }),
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
//! let emfc = Emfc::new(App { setpoint: 500 });
//! let poll = emfc.poll_config(21, 7)?;
//! assert_eq!(
//!     poll,
//!     PollConfig {
//!         input_instance: 21,
//!         output_instance: 7,
//!         input_size: 7,
//!         output_size: 2,
//!     }
//! );
//! # Ok(())
//! # }
//! ```

use core::mem::MaybeUninit;

use cip_semiconductor_objects::protocol::assembly;
pub use cip_semiconductor_objects::protocol::{
    ActuatorAttr, ActuatorOverride, ActuatorSafeState, ActuatorStatusBit, CommonException0Bit,
    CommonException1Bit, ControllerAttr, ControllerControlMode, ControllerSafeState,
    ControllerStatusBit, EngineeringUnitGroup, ExceptionStatusBit, GasCalAttr, GasCalService,
    GasCalSubclass, SemiClassId, SensorAttr, SensorSafeState, SensorService, SensorStatusBit,
    SensorSubclass, SupervisorAttr, SupervisorDeviceStatus, SupervisorService,
};
pub use cip_semiconductor_objects::{
    ActuatorSnapshot, AssemblyBinding, AssemblyLayout, AssemblySpec, DataType, DeviceCapabilities,
    EmfcSnapshot, ExceptionDetail, FlowControllerProfile, FlowSnapshot, GasCalibrationSlot,
    IntInputs, IntUpstream, OutputUpdate, ProcessSample, RealInputs, RealOutputUpdate,
    RealUpstream, SemiconductorDevice, SensorCalibrationCommand, SensorCalibrationValue, ShortText,
    StandardBytes, StandardValue, SupervisorCommand, SupervisorEvent, SupervisorState,
    ValveOverride, VendorAssemblySpec, decode_f32, decode_i16, encode_f32,
    encode_gas_calibration_list, gas_calibration_list_value, read_gas_slot_attribute,
    write_gas_slot_attribute,
};
#[cfg(feature = "host-codec")]
pub use cip_semiconductor_objects::{
    decode_int_input_assembly, decode_real_input_assembly, encode_int_output_assembly,
    encode_real_output_assembly,
};
pub use devicenet_core::protocol::{
    AckHandlerAttr, AckHandlerService, AssemblyAttr, CipClassAttr, CipClassId, CipDataType,
    CipGeneralStatus, CipInstanceId, CipService, ConnectionAttr, ConnectionInstanceType,
    ConnectionState, ConnectionWatchdogAction, DeviceNetAdditionalStatus, DeviceNetAllocFlag,
    DeviceNetAttr, DeviceNetBoi, DeviceNetService, IdentityAttr, IdentityExtStatus,
    IdentityResetType, IdentityStatusBit, MessageRouterAttr, PredefinedConnectionInstance,
    UcmmService,
};
pub use devicenet_core::{CipError, MacId, ResetKind};
pub use devicenet_device::{
    BaudRate, Device, DeviceConfig, DeviceMode, Identity, NetworkState, NoStorage,
    NonvolatileStore, PollAssemblyMap, PollConfig, PredefinedCapability, PredefinedConnection,
    ReceiveBusy,
};

use devicenet_core::{
    ExplicitError, IoDirection, ObjectDictionary, ObjectPath, Request, RoutedDictionary,
};

/// CIP Device Type for Enhanced Mass Flow Controller (`0x27`, Vol. 1 Ed. 3.37 §6-39).
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmfcDeviceType {
    /// Enhanced Mass Flow Controller (`0x27` = `39`).
    Emfc = 0x27,
}

/// CIP Device Type for Enhanced Mass Flow Controller (`0x27` = `39`, CIP Vol. 1 Ed. 3.37 §6-39).
pub const DEVICE_TYPE: u16 = 0x27;

/// Number of S-Analog Sensor (`0x31`) instances required for EMFC (`3`, CIP Vol. 1 §6-39.4).
pub const SENSOR_INSTANCES: u16 = 3;

/// S-Analog Sensor (`0x31`) instance IDs for EMFC (CIP Vol. 1 §6-39.2 Table 6-39.1).
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmfcSensorInstance {
    /// Primary mass flow sensor (Instance `1`).
    Flow = 1,
    /// Upstream gas pressure sensor (Instance `2`).
    Pressure = 2,
    /// Upstream gas temperature sensor (Instance `3`).
    Temperature = 3,
}

/// S-Analog Actuator (`0x32`) instance IDs for EMFC (CIP Vol. 1 §6-39.2 Table 6-39.1).
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmfcActuatorInstance {
    /// Control valve actuator (Instance `1`).
    Valve = 1,
}

/// S-Single-Stage Controller (`0x33`) instance IDs for EMFC (CIP Vol. 1 §6-39.2 Table 6-39.1).
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmfcControllerInstance {
    /// Mass flow closed-loop controller (Instance `1`).
    Flow = 1,
}

/// Standard EMFC Assembly (`0x04`) instance IDs (CIP Vol. 1 Ed. 3.37 §6-39.7 Table 6-39.6/6-39.7).
///
/// Note: Assembly `14` (`0x0E`) is `FP - Status and Flow` (`5B` REAL) and Assembly `21` (`0x15`)
/// is `Status, Flow, Pressure and Temperature` (`7B` INT).
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmfcAssembly {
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
    /// Input Assembly `21`: Exception Status, Flow, Pressure, and Temperature (`INT`, 7 bytes).
    InputFlowPressureTemp = 21,
    /// Input Assembly `22`: Exception Status, Flow, Valve, Pressure, and Temperature (`INT`, 9 bytes).
    InputFlowValvePressureTemp = 22,
    /// Input Assembly `23`: Floating-point Exception Status, Flow, Pressure, and Temperature (`REAL`, 13 bytes).
    InputRealFlowPressureTemp = 23,
    /// Input Assembly `24`: Floating-point Exception Status, Flow, Valve, Pressure, and Temperature (`REAL`, 17 bytes).
    InputRealFlowValvePressureTemp = 24,
    /// Input Assembly `25`: Exception Detail Alarm and Warning (17 bytes).
    InputExcAlarmWarning = 25,
}

impl EmfcAssembly {
    /// Returns the fixed byte length of this EMFC Assembly (CIP Vol. 1 Table 6-39.7).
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
            Self::InputRealFlow => assembly_size::SIZE_INPUT_13,
            Self::InputRealStatusFlow => assembly_size::SIZE_INPUT_14,
            Self::InputRealStatusFlowValve => assembly_size::SIZE_INPUT_15,
            Self::InputRealStatusFlowSp => assembly_size::SIZE_INPUT_16,
            Self::InputRealStatusFlowSpValve => assembly_size::SIZE_INPUT_17,
            Self::InputRealExtended => assembly_size::SIZE_INPUT_18,
            Self::OutputRealSetpoint => assembly_size::SIZE_OUTPUT_19,
            Self::OutputRealOverrideSetpoint => assembly_size::SIZE_OUTPUT_20,
            Self::InputFlowPressureTemp => assembly_size::SIZE_INPUT_21,
            Self::InputFlowValvePressureTemp => assembly_size::SIZE_INPUT_22,
            Self::InputRealFlowPressureTemp => assembly_size::SIZE_INPUT_23,
            Self::InputRealFlowValvePressureTemp => assembly_size::SIZE_INPUT_24,
            Self::InputExcAlarmWarning => assembly_size::SIZE_INPUT_25,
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
                | Self::InputRealFlowPressureTemp
                | Self::InputRealFlowValvePressureTemp
        )
    }
}

/// Standard EMFC Assembly (`0x04`) fixed byte sizes (CIP Vol. 1 Ed. 3.37 §6-39.8 Table 6-39.7).
pub mod assembly_size {
    /// Byte length of [`EmfcAssembly::InputFlow`](super::EmfcAssembly::InputFlow) (`2`).
    pub const SIZE_INPUT_1: usize = 2;
    /// Byte length of [`EmfcAssembly::InputStatusFlow`](super::EmfcAssembly::InputStatusFlow) (`3`).
    pub const SIZE_INPUT_2: usize = 3;
    /// Byte length of [`EmfcAssembly::InputStatusFlowValve`](super::EmfcAssembly::InputStatusFlowValve) (`5`).
    pub const SIZE_INPUT_3: usize = 5;
    /// Byte length of [`EmfcAssembly::InputStatusFlowSp`](super::EmfcAssembly::InputStatusFlowSp) (`5`).
    pub const SIZE_INPUT_4: usize = 5;
    /// Byte length of [`EmfcAssembly::InputStatusFlowSpValve`](super::EmfcAssembly::InputStatusFlowSpValve) (`7`).
    pub const SIZE_INPUT_5: usize = 7;
    /// Byte length of [`EmfcAssembly::InputExtended`](super::EmfcAssembly::InputExtended) (`8`).
    pub const SIZE_INPUT_6: usize = 8;
    /// Byte length of [`EmfcAssembly::OutputSetpoint`](super::EmfcAssembly::OutputSetpoint) (`2`).
    pub const SIZE_OUTPUT_7: usize = 2;
    /// Byte length of [`EmfcAssembly::OutputOverrideSetpoint`](super::EmfcAssembly::OutputOverrideSetpoint) (`3`).
    pub const SIZE_OUTPUT_8: usize = 3;
    /// Byte length of [`EmfcAssembly::InputStatus`](super::EmfcAssembly::InputStatus) (`1`).
    pub const SIZE_INPUT_9: usize = 1;
    /// Byte length of [`EmfcAssembly::InputRealFlow`](super::EmfcAssembly::InputRealFlow) (`4`).
    pub const SIZE_INPUT_13: usize = 4;
    /// Byte length of [`EmfcAssembly::InputRealStatusFlow`](super::EmfcAssembly::InputRealStatusFlow) (`5`).
    pub const SIZE_INPUT_14: usize = 5;
    /// Byte length of [`EmfcAssembly::InputRealStatusFlowValve`](super::EmfcAssembly::InputRealStatusFlowValve) (`9`).
    pub const SIZE_INPUT_15: usize = 9;
    /// Byte length of [`EmfcAssembly::InputRealStatusFlowSp`](super::EmfcAssembly::InputRealStatusFlowSp) (`9`).
    pub const SIZE_INPUT_16: usize = 9;
    /// Byte length of [`EmfcAssembly::InputRealStatusFlowSpValve`](super::EmfcAssembly::InputRealStatusFlowSpValve) (`13`).
    pub const SIZE_INPUT_17: usize = 13;
    /// Byte length of [`EmfcAssembly::InputRealExtended`](super::EmfcAssembly::InputRealExtended) (`14`).
    pub const SIZE_INPUT_18: usize = 14;
    /// Byte length of [`EmfcAssembly::OutputRealSetpoint`](super::EmfcAssembly::OutputRealSetpoint) (`4`).
    pub const SIZE_OUTPUT_19: usize = 4;
    /// Byte length of [`EmfcAssembly::OutputRealOverrideSetpoint`](super::EmfcAssembly::OutputRealOverrideSetpoint) (`5`).
    pub const SIZE_OUTPUT_20: usize = 5;
    /// Byte length of [`EmfcAssembly::InputFlowPressureTemp`](super::EmfcAssembly::InputFlowPressureTemp) (`7`).
    pub const SIZE_INPUT_21: usize = 7;
    /// Byte length of [`EmfcAssembly::InputFlowValvePressureTemp`](super::EmfcAssembly::InputFlowValvePressureTemp) (`9`).
    pub const SIZE_INPUT_22: usize = 9;
    /// Byte length of [`EmfcAssembly::InputRealFlowPressureTemp`](super::EmfcAssembly::InputRealFlowPressureTemp) (`13`).
    pub const SIZE_INPUT_23: usize = 13;
    /// Byte length of [`EmfcAssembly::InputRealFlowValvePressureTemp`](super::EmfcAssembly::InputRealFlowValvePressureTemp) (`17`).
    pub const SIZE_INPUT_24: usize = 17;
    /// Byte length of [`EmfcAssembly::InputExcAlarmWarning`](super::EmfcAssembly::InputExcAlarmWarning) (`17`).
    pub const SIZE_INPUT_25: usize = 17;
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
    assert!(assembly_size::SIZE_INPUT_13 == assembly::SIZE_INPUT_13);
    assert!(assembly_size::SIZE_INPUT_14 == assembly::SIZE_INPUT_14);
    assert!(assembly_size::SIZE_INPUT_15 == assembly::SIZE_INPUT_15);
    assert!(assembly_size::SIZE_INPUT_16 == assembly::SIZE_INPUT_16);
    assert!(assembly_size::SIZE_INPUT_17 == assembly::SIZE_INPUT_17);
    assert!(assembly_size::SIZE_INPUT_18 == assembly::SIZE_INPUT_18);
    assert!(assembly_size::SIZE_OUTPUT_19 == assembly::SIZE_OUTPUT_19);
    assert!(assembly_size::SIZE_OUTPUT_20 == assembly::SIZE_OUTPUT_20);
    assert!(assembly_size::SIZE_INPUT_21 == assembly::SIZE_INPUT_21);
    assert!(assembly_size::SIZE_INPUT_22 == assembly::SIZE_INPUT_22);
    assert!(assembly_size::SIZE_INPUT_23 == assembly::SIZE_INPUT_23);
    assert!(assembly_size::SIZE_INPUT_24 == assembly::SIZE_INPUT_24);
    assert!(assembly_size::SIZE_INPUT_25 == assembly::SIZE_INPUT_25);
};

/// EMFC Device Exception Detail Byte 0 bitmasks (CIP Vol. 1 §6-39.9.1 Table 6-39.10).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmfcDeviceException0Bit {
    /// Bit 0 (`0x01`): Flow sensor (`0x31/1`) reading not valid (Warning Detail only; always `0` in Alarm).
    FlowNotReadingValid = 0x01,
    /// Bit 1 (`0x02`): Flow sensor (`0x31/1`) reading below low threshold.
    FlowLow = 0x02,
    /// Bit 2 (`0x04`): Flow sensor (`0x31/1`) reading above high threshold.
    FlowHigh = 0x04,
    /// Bit 3 (`0x08`): S-Single-Stage Controller (`0x33/1`) flow control error band exceeded.
    FlowControl = 0x08,
    /// Bit 4 (`0x10`): Control valve actuator (`0x32/1`) below low threshold.
    ValveLow = 0x10,
    /// Bit 5 (`0x20`): Control valve actuator (`0x32/1`) above high threshold.
    ValveHigh = 0x20,
}

/// EMFC Device Exception Detail Byte 1 bitmasks (CIP Vol. 1 §6-39.9.1 Table 6-39.10).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmfcDeviceException1Bit {
    /// Bit 0 (`0x01`): Upstream pressure sensor (`0x31/2`) reading below low threshold.
    PressureLow = 0x01,
    /// Bit 1 (`0x02`): Upstream pressure sensor (`0x31/2`) reading above high threshold.
    PressureHigh = 0x02,
    /// Bit 2 (`0x04`): Upstream gas temperature sensor (`0x31/3`) reading below low threshold.
    TempLow = 0x04,
    /// Bit 3 (`0x08`): Upstream gas temperature sensor (`0x31/3`) reading above high threshold.
    TempHigh = 0x08,
    /// Bit 4 (`0x10`): Upstream pressure sensor (`0x31/2`) reading not valid (Warning Detail only; always `0` in Alarm).
    PressureNotReadingValid = 0x10,
    /// Bit 5 (`0x20`): Upstream temperature sensor (`0x31/3`) reading not valid (Warning Detail only; always `0` in Alarm).
    TempNotReadingValid = 0x20,
}

/// Default Poll mapping, CIP Volume 1 Ed. 3.37, Tables 6-39.6/7.
///
/// cbindgen:ignore
pub const DEFAULT_POLL: PollConfig = PollConfig {
    input_instance: assembly::INPUT_2,
    output_instance: assembly::OUTPUT_7,
    input_size: assembly::SIZE_INPUT_2_U8,
    output_size: assembly::SIZE_OUTPUT_7_U8,
};

/// Constructs an EMFC [`Identity`] with `device_type` set to [`DEVICE_TYPE`] (`0x27`).
#[must_use]
pub const fn identity(
    vendor_id: u16,
    product_code: u16,
    major_revision: u8,
    minor_revision: u8,
    serial_number: u32,
) -> Identity {
    Identity {
        vendor_id,
        device_type: DEVICE_TYPE,
        product_code,
        major_revision,
        minor_revision,
        serial_number,
    }
}

/// [`Device`] specialized for an [`Emfc`] profile application.
pub type EmfcDevice<A, S = NoStorage, const EXP_CAP: usize = 64, const IO_CAP: usize = 255> =
    Device<Emfc<A>, S, EXP_CAP, IO_CAP>;

/// Constructs an [`EmfcDevice`] hosting an [`Emfc`] object dictionary.
#[must_use]
pub fn new_device<
    A: SemiconductorDevice,
    S: NonvolatileStore,
    const EXP_CAP: usize,
    const IO_CAP: usize,
>(
    config: DeviceConfig,
    app: A,
) -> EmfcDevice<A, S, EXP_CAP, IO_CAP> {
    Device::new(config, Emfc::new(app))
}

/// Initializes an [`EmfcDevice`] directly in caller-owned [`MaybeUninit`] storage without
/// stack temporaries.
pub fn init_device_in_place<
    A: SemiconductorDevice,
    S: NonvolatileStore,
    const EXP_CAP: usize,
    const IO_CAP: usize,
>(
    slot: &mut MaybeUninit<EmfcDevice<A, S, EXP_CAP, IO_CAP>>,
    config: DeviceConfig,
    app: A,
) -> &mut EmfcDevice<A, S, EXP_CAP, IO_CAP> {
    Device::init_in_place(slot, config, Emfc::new(app))
}

/// Enhanced Mass Flow Controller CIP profile dictionary (`0x04` + `0x30..=0x34`, `3` sensors).
///
/// Delegates Assembly routing, Class `0` attributes, `Data_Type` persistence, and
/// INT/REAL mutual exclusion to [`FlowControllerProfile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emfc<A> {
    profile: FlowControllerProfile<A, SENSOR_INSTANCES>,
}

impl<A: SemiconductorDevice> Emfc<A> {
    /// Wraps an application [`SemiconductorDevice`] as an EMFC CIP profile dictionary.
    #[must_use]
    pub const fn new(app: A) -> Self {
        Self {
            profile: FlowControllerProfile::new(app),
        }
    }

    /// Initializes an [`Emfc`] directly inside caller-owned [`MaybeUninit`] storage.
    pub fn init_in_place(slot: &mut MaybeUninit<Self>, app: A) -> &mut Self {
        slot.write(Self::new(app))
    }

    /// Wraps an already-constructed three-sensor [`FlowControllerProfile`].
    #[must_use]
    pub const fn from_profile(profile: FlowControllerProfile<A, SENSOR_INSTANCES>) -> Self {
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

    /// Unwraps and returns the underlying application device.
    #[must_use]
    pub fn into_app(self) -> A {
        self.profile.into_device()
    }

    /// Borrows the underlying shared [`FlowControllerProfile`].
    #[must_use]
    pub const fn profile(&self) -> &FlowControllerProfile<A, SENSOR_INSTANCES> {
        &self.profile
    }

    /// Mutably borrows the underlying shared [`FlowControllerProfile`].
    #[must_use]
    pub fn profile_mut(&mut self) -> &mut FlowControllerProfile<A, SENSOR_INSTANCES> {
        &mut self.profile
    }

    /// Returns the static capability flags reported by the application.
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

    /// Resolves and validates an `(input, output)` Poll Assembly pair.
    ///
    /// Rejects unknown instances, unsupported capabilities, reversed directions, and
    /// mixed `INT`/`REAL` representations.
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

    /// Resolves and validates a predefined I/O `(input, output)` Assembly pair.
    ///
    /// An instance ID of `0` denotes an unused direction (input-only or output-only).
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

impl<A: SemiconductorDevice> PollAssemblyMap for Emfc<A> {
    fn poll_config(&self, input: u16, output: u16) -> Result<PollConfig, CipError> {
        Emfc::poll_config(self, input, output)
    }

    fn predefined_config(
        &self,
        kind: PredefinedConnection,
        input: u16,
        output: u16,
    ) -> Result<PollConfig, CipError> {
        Emfc::predefined_config(self, kind, input, output)
    }
}

impl<A: SemiconductorDevice> ObjectDictionary for Emfc<A> {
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

impl<A: SemiconductorDevice> RoutedDictionary for Emfc<A> {
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        self.profile.declares(path, service)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devicenet_core::{Node, TxOutcome};

    struct TestEmfc {
        caps: DeviceCapabilities,
        state: SupervisorState,
        int_flow: i16,
        int_sp: i16,
        int_valve: i16,
        int_pressure: i16,
        int_temp: i16,
        real_flow: f32,
        real_sp: f32,
        real_valve: f32,
        real_pressure: f32,
        real_temp: f32,
        override_mode: ValveOverride,
        nv_data_types: [u8; 5],
        nv_backed: bool,
        fail_nv: bool,
        active_gas_sensor: u16,
        gas_std_id: u16,
        gas_factor: f32,
        sensor_35: [u16; 3],
        resets: [Option<ResetKind>; 4],
        reset_count: usize,
    }

    impl TestEmfc {
        fn new(caps: DeviceCapabilities) -> Self {
            Self {
                caps,
                state: SupervisorState::Idle,
                int_flow: 1000,
                int_sp: 2000,
                int_valve: 300,
                int_pressure: 500,
                int_temp: -10,
                real_flow: 1.25,
                real_sp: -2.5,
                real_valve: 0.125,
                real_pressure: 9.25,
                real_temp: -18.5,
                override_mode: ValveOverride::Normal,
                nv_data_types: [DataType::Int.to_raw(); 5],
                nv_backed: false,
                fail_nv: false,
                active_gas_sensor: 1,
                gas_std_id: 13,
                gas_factor: 1.0,
                sensor_35: [0; 3],
                resets: [None; 4],
                reset_count: 0,
            }
        }

        fn nv_slot(class: u16, inst: u16) -> Option<usize> {
            match (class, inst) {
                (0x31, 1) => Some(0),
                (0x31, 2) => Some(1),
                (0x31, 3) => Some(2),
                (0x32, 1) => Some(3),
                (0x33, 1) => Some(4),
                _ => None,
            }
        }
    }

    impl SemiconductorDevice for TestEmfc {
        fn capabilities(&self) -> DeviceCapabilities {
            self.caps
        }

        fn product_name(&self) -> &str {
            "Enhanced Mass Flow Controller"
        }

        fn int_inputs(&self) -> IntInputs {
            IntInputs {
                status: 0x01,
                flow: self.int_flow,
                setpoint: self.int_sp,
                valve: self.int_valve,
                override_mode: self.override_mode,
                upstream: Some(IntUpstream {
                    pressure: self.int_pressure,
                    temperature: self.int_temp,
                }),
            }
        }

        fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
            if let Some(sp) = update.setpoint {
                self.int_sp = sp;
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
                status: 0x05,
                flow: self.real_flow,
                setpoint: self.real_sp,
                valve: self.real_valve,
                override_mode: self.override_mode,
                upstream: Some(RealUpstream {
                    pressure: self.real_pressure,
                    temperature: self.real_temp,
                }),
            })
        }

        fn apply_real_outputs(&mut self, update: RealOutputUpdate) -> Result<(), CipError> {
            if !self.caps.supports_real() {
                return Err(CipError::AttributeNotSupported);
            }
            if let Some(sp) = update.setpoint {
                self.real_sp = sp;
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
            if path.attribute == Some(3)
                && let Some(idx) = Self::nv_slot(path.class, path.instance)
            {
                if !self.nv_backed {
                    return Err(CipError::AttributeNotSupported);
                }
                return Ok(StandardValue::Usint(self.nv_data_types[idx]));
            }
            match (path.class, path.instance, path.attribute) {
                (0x30, 1, Some(3)) => Ok(StandardValue::ShortString(ShortText::new("EMFC")?)),
                (0x31, inst @ 1..=3, Some(35)) => {
                    Ok(StandardValue::Uint(self.sensor_35[usize::from(inst - 1)]))
                }
                (0x34, 0, Some(0x4B)) => {
                    let mut buf = [0u8; 8];
                    buf[0..2].copy_from_slice(&1u16.to_le_bytes());
                    buf[2..4].copy_from_slice(&1u16.to_le_bytes());
                    buf[4..6].copy_from_slice(&self.gas_std_id.to_le_bytes());
                    buf[6..8].copy_from_slice(&self.active_gas_sensor.to_le_bytes());
                    StandardValue::bytes(&buf)
                }
                (0x34, 1, Some(3)) => Ok(StandardValue::Uint(self.gas_std_id)),
                (0x34, 1, Some(4)) => Ok(StandardValue::Uint(self.active_gas_sensor)),
                (0x34, 1, Some(7)) => Ok(StandardValue::Real(self.gas_factor)),
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            if path.attribute == Some(3)
                && let Some(idx) = Self::nv_slot(path.class, path.instance)
            {
                if !self.nv_backed {
                    return Err(CipError::ResourceUnavailable);
                }
                if self.fail_nv {
                    return Err(CipError::StoreOperationFailure);
                }
                let StandardValue::Usint(raw) = value else {
                    return Err(CipError::InvalidAttributeValue);
                };
                self.nv_data_types[idx] = raw;
                return Ok(());
            }
            match (path.class, path.instance, path.attribute, value) {
                (0x31, inst @ 1..=3, Some(35), StandardValue::Uint(v)) => {
                    self.sensor_35[usize::from(inst - 1)] = v;
                    Ok(())
                }
                (0x34, 1, Some(7), StandardValue::Real(f)) => {
                    self.gas_factor = f;
                    Ok(())
                }
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            Ok(self.state)
        }

        fn reset_application(&mut self, kind: ResetKind) {
            if self.reset_count < self.resets.len() {
                self.resets[self.reset_count] = Some(kind);
                self.reset_count += 1;
            }
            if kind == ResetKind::RestoreDefaults {
                self.int_sp = 0;
                self.real_sp = 0.0;
                self.override_mode = ValveOverride::Normal;
                self.active_gas_sensor = 1;
                self.gas_std_id = 13;
                self.sensor_35 = [0; 3];
            }
        }
    }

    fn req(
        class: u16,
        instance: u16,
        attribute: Option<u16>,
        service: u8,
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

    fn get(class: u16, instance: u16, attr: u16) -> Request<'static> {
        req(class, instance, Some(attr), 0x0E, &[])
    }

    fn set(class: u16, instance: u16, attr: u16, data: &[u8]) -> Request<'_> {
        req(class, instance, Some(attr), 0x10, data)
    }

    #[test]
    fn all_ten_emfc_assemblies_layouts_and_direction_representation_checks() {
        let mut emfc = Emfc::new(TestEmfc::new(DeviceCapabilities::emfc().with_real()));

        // All valid INT and REAL EMFC Poll pairs: {2, 6, 7, 8, 14, 18, 19, 20, 21, 23}
        for (input, output, in_len, out_len) in [
            (2, 7, 3, 2),
            (6, 8, 8, 3),
            (21, 7, 7, 2),
            (14, 19, 5, 4),
            (18, 20, 14, 5),
            (23, 19, 13, 4),
        ] {
            let poll = emfc.poll_config(input, output).unwrap();
            assert_eq!(
                (
                    poll.input_instance,
                    poll.output_instance,
                    poll.input_size,
                    poll.output_size
                ),
                (input, output, in_len, out_len)
            );
            let pre = emfc
                .predefined_config(PredefinedConnection::Poll, input, output)
                .unwrap();
            assert_eq!(pre, poll);
        }

        // Unidirectional predefined configs
        let in_only = emfc
            .predefined_config(PredefinedConnection::ChangeOfState, 23, 0)
            .unwrap();
        assert_eq!((in_only.input_size, in_only.output_size), (13, 0));
        let out_only = emfc
            .predefined_config(PredefinedConnection::Cyclic, 0, 8)
            .unwrap();
        assert_eq!((out_only.input_size, out_only.output_size), (0, 3));

        // BitStrobe and Explicit connection constraints
        let strobe = emfc
            .predefined_config(PredefinedConnection::BitStrobe, 2, 0)
            .unwrap();
        assert_eq!((strobe.input_size, strobe.output_size), (3, 0));
        assert_eq!(
            emfc.predefined_config(PredefinedConnection::BitStrobe, 18, 0)
                .unwrap_err(),
            CipError::InvalidParameter
        );
        assert_eq!(
            emfc.predefined_config(PredefinedConnection::BitStrobe, 2, 7)
                .unwrap_err(),
            CipError::InvalidParameter
        );
        assert_eq!(
            emfc.predefined_config(PredefinedConnection::Explicit, 0, 0)
                .unwrap(),
            PollConfig {
                input_instance: 0,
                output_instance: 0,
                input_size: 0,
                output_size: 0,
            }
        );
        assert_eq!(
            emfc.predefined_config(PredefinedConnection::Explicit, 2, 0)
                .unwrap_err(),
            CipError::InvalidParameter
        );
        assert_eq!(
            emfc.predefined_config(PredefinedConnection::Explicit, 0, 7)
                .unwrap_err(),
            CipError::InvalidParameter
        );

        // Reversed directions rejected
        for (input, output) in [(7, 2), (8, 6), (19, 14), (20, 18), (7, 21), (19, 23)] {
            assert_eq!(
                emfc.poll_config(input, output).unwrap_err(),
                CipError::InvalidAttributeValue
            );
        }

        // Mixed INT/REAL rejected
        for (input, output) in [(2, 19), (21, 20), (14, 7), (23, 8)] {
            assert_eq!(
                emfc.poll_config(input, output).unwrap_err(),
                CipError::InvalidAttributeValue
            );
        }

        // Explicit assembly reads & writes across all 10 assemblies
        let mut out = [0u8; 16];
        // Input 2: [status, flow_le]
        assert_eq!(emfc.dispatch(get(0x04, 2, 3), &mut out), Ok(3));
        assert_eq!(&out[..3], &[0x01, 0xE8, 0x03]);
        // Input 6: [status, flow, sp, valve, override]
        assert_eq!(emfc.dispatch(get(0x04, 6, 3), &mut out), Ok(8));
        assert_eq!(
            &out[..8],
            &[
                0x01,
                0xE8,
                0x03,
                0xD0,
                0x07,
                0x2C,
                0x01,
                ValveOverride::Normal as u8
            ]
        );
        // Input 21: [status, flow, pressure, temperature]
        assert_eq!(emfc.dispatch(get(0x04, 21, 3), &mut out), Ok(7));
        assert_eq!(&out[..7], &[0x01, 0xE8, 0x03, 0xF4, 0x01, 0xF6, 0xFF]);
        // Input 14: [status, flow_f32]
        assert_eq!(emfc.dispatch(get(0x04, 14, 3), &mut out), Ok(5));
        assert_eq!(out[0], 0x05);
        assert_eq!(&out[1..5], &1.25f32.to_le_bytes());
        // Input 18: [status, flow, sp, valve, override]
        assert_eq!(emfc.dispatch(get(0x04, 18, 3), &mut out), Ok(14));
        assert_eq!(&out[1..5], &1.25f32.to_le_bytes());
        assert_eq!(&out[5..9], &(-2.5f32).to_le_bytes());
        assert_eq!(&out[9..13], &0.125f32.to_le_bytes());
        assert_eq!(out[13], ValveOverride::Normal as u8);
        // Input 23: [status, flow, pressure, temperature]
        assert_eq!(emfc.dispatch(get(0x04, 23, 3), &mut out), Ok(13));
        assert_eq!(&out[5..9], &9.25f32.to_le_bytes());
        assert_eq!(&out[9..13], &(-18.5f32).to_le_bytes());

        // Output 7, 8, 19, 20
        assert_eq!(
            emfc.dispatch(set(0x04, 7, 3, &1234i16.to_le_bytes()), &mut []),
            Ok(0)
        );
        assert_eq!(emfc.app().int_sp, 1234);
        assert_eq!(
            emfc.dispatch(
                set(0x04, 8, 3, &[ValveOverride::Hold as u8, 0x34, 0x12]),
                &mut []
            ),
            Ok(0)
        );
        assert_eq!(emfc.app().override_mode, ValveOverride::Hold);
        assert_eq!(emfc.app().int_sp, 0x1234);
        assert_eq!(
            emfc.dispatch(set(0x04, 19, 3, &4.5f32.to_le_bytes()), &mut []),
            Ok(0)
        );
        assert_eq!(emfc.app().real_sp.to_bits(), 4.5f32.to_bits());
        let mut out20 = [0u8; 5];
        out20[0] = ValveOverride::Open as u8;
        out20[1..5].copy_from_slice(&7.25f32.to_le_bytes());
        assert_eq!(emfc.dispatch(set(0x04, 20, 3, &out20), &mut []), Ok(0));
        assert_eq!(emfc.app().override_mode, ValveOverride::Open);
        assert_eq!(emfc.app().real_sp.to_bits(), 7.25f32.to_bits());

        // Input assembly does not support SET (0x10) -> ServiceNotSupported (0x08)
        assert_eq!(
            emfc.dispatch(set(0x04, 21, 3, &[0; 7]), &mut []),
            Err(CipError::ServiceNotSupported)
        );
    }

    #[test]
    fn assembly_class0_and_attr4_size_reflect_capabilities() {
        let mut out = [0u8; 8];

        // Full EMFC (actuator + real): {2, 6, 7, 8, 14, 18, 19, 20, 21, 23} => max=23, count=10
        let mut full = Emfc::new(TestEmfc::new(DeviceCapabilities::emfc().with_real()));
        assert_eq!(full.dispatch(get(0x04, 0, 1), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 2);
        assert_eq!(full.dispatch(get(0x04, 0, 2), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 23);
        assert_eq!(full.dispatch(get(0x04, 0, 3), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 10);

        for (inst, expected_size, is_output) in [
            (2u16, 3u16, false),
            (6, 8, false),
            (7, 2, true),
            (8, 3, true),
            (14, 5, false),
            (18, 14, false),
            (19, 4, true),
            (20, 5, true),
            (21, 7, false),
            (23, 13, false),
        ] {
            assert_eq!(full.dispatch(get(0x04, inst, 4), &mut out), Ok(2));
            assert_eq!(u16::from_le_bytes([out[0], out[1]]), expected_size);
            let expected_err = if is_output {
                CipError::AttributeNotSettable
            } else {
                CipError::ServiceNotSupported
            };
            assert_eq!(
                full.dispatch(set(0x04, inst, 4, &expected_size.to_le_bytes()), &mut []),
                Err(expected_err)
            );
        }

        // Minimal EMFC (no actuator, no real): {2, 7, 21} => max=21, count=3
        let mut minimal = Emfc::new(TestEmfc::new(
            DeviceCapabilities::mfc().with_gas_calibration(),
        ));
        assert_eq!(minimal.dispatch(get(0x04, 0, 2), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 21);
        assert_eq!(minimal.dispatch(get(0x04, 0, 3), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 3);
        assert_eq!(
            minimal.dispatch(get(0x04, 6, 4), &mut out),
            Err(CipError::ObjectDoesNotExist)
        );
        assert_eq!(
            minimal.dispatch(get(0x04, 23, 4), &mut out),
            Err(CipError::ObjectDoesNotExist)
        );
        assert_eq!(
            minimal.dispatch(set(0x04, 0, 1, &[2, 0]), &mut []),
            Err(CipError::ServiceNotSupported)
        );
    }

    #[test]
    fn three_sensor_instances_and_gas_calibration_0x4b() {
        let mut emfc = Emfc::new(TestEmfc::new(DeviceCapabilities::emfc().with_real()));
        let mut out = [0u8; 16];

        // Class 0x31 Instance 0: Max Instance = 3, Num Instances = 3
        assert_eq!(emfc.dispatch(get(0x31, 0, 2), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 3);
        assert_eq!(emfc.dispatch(get(0x31, 0, 3), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 3);

        // Sensor 1..=3 INT values, Instance 4 -> ObjectDoesNotExist
        assert_eq!(emfc.dispatch(get(0x31, 1, 6), &mut out), Ok(2));
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 1000);
        assert_eq!(emfc.dispatch(get(0x31, 2, 6), &mut out), Ok(2));
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 500);
        assert_eq!(emfc.dispatch(get(0x31, 3, 6), &mut out), Ok(2));
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), -10);
        assert_eq!(
            emfc.dispatch(get(0x31, 4, 6), &mut out),
            Err(CipError::ObjectDoesNotExist)
        );

        // Subclass attr 99 only on sensor instance 1
        assert_eq!(emfc.dispatch(get(0x31, 1, 99), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 1);
        assert_eq!(
            emfc.dispatch(get(0x31, 2, 99), &mut out),
            Err(CipError::AttributeNotSupported)
        );

        // Class 0x34 Gas Calibration: Class 0 attrs & service 0x4B Get_All_Instances
        assert_eq!(emfc.dispatch(get(0x34, 0, 2), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 1);
        assert_eq!(
            emfc.dispatch(req(0x34, 0, None, 0x4B, &[]), &mut out),
            Ok(8)
        );
        assert_eq!(&out[..8], &[1, 0, 1, 0, 13, 0, 1, 0]);
        assert_eq!(
            emfc.dispatch(req(0x34, 0, None, 0x4B, &[0]), &mut out),
            Err(CipError::TooMuchData)
        );

        // Sensor Attr 35 cross-validation with 0x34/1/4 (currently sensor 1)
        assert_eq!(
            emfc.dispatch(set(0x31, 2, 35, &1u16.to_le_bytes()), &mut []),
            Err(CipError::ObjectStateConflict)
        );
        assert_eq!(
            emfc.dispatch(set(0x31, 1, 35, &1u16.to_le_bytes()), &mut []),
            Ok(0)
        );
        emfc.app_mut().active_gas_sensor = 2;
        assert_eq!(
            emfc.dispatch(set(0x31, 2, 35, &1u16.to_le_bytes()), &mut []),
            Ok(0)
        );
        // RO attrs 3 and 4 rejected with AttributeNotSettable (0x0E)
        assert_eq!(
            emfc.dispatch(set(0x34, 1, 4, &2u16.to_le_bytes()), &mut []),
            Err(CipError::AttributeNotSettable)
        );

        // class_ids includes 0x32 and 0x34 when enabled
        let mut classes = [0u16; 8];
        let count = emfc.class_ids(&mut classes);
        assert_eq!(&classes[..count], &[0x04, 0x30, 0x31, 0x32, 0x33, 0x34]);
        assert!(emfc.declares(
            ObjectPath {
                class: 0x34,
                instance: 0,
                attribute: None
            },
            0x4B
        ));
    }

    #[test]
    fn int_real_mutual_exclusion_and_reset_kinds() {
        let mut emfc = Emfc::new(TestEmfc::new(DeviceCapabilities::emfc().with_real()));
        emfc.app_mut().nv_backed = true;
        let mut out = [0u8; 8];

        // Switch sensor 2 to REAL while Idle and no I/O active
        assert_eq!(emfc.dispatch(get(0x31, 2, 3), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Int.to_raw());
        assert_eq!(
            emfc.dispatch(set(0x31, 2, 3, &[DataType::Real.to_raw()]), &mut []),
            Ok(0)
        );
        assert_eq!(emfc.dispatch(get(0x31, 2, 6), &mut out), Ok(4));
        assert_eq!(&out[..4], &9.25f32.to_le_bytes());

        // Type 0 (PowerCycle) retains NV/cached REAL DataType
        emfc.reset_application(ResetKind::PowerCycle);
        assert_eq!(emfc.app().resets[0], Some(ResetKind::PowerCycle));
        assert_eq!(emfc.dispatch(get(0x31, 2, 3), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Real.to_raw());

        // Open INT I/O connection (21 / 7) -> blocks REAL I/O and Data_Type writes
        emfc.validate_io_assemblies(Some(21), Some(7)).unwrap();
        emfc.io_connection_opened(Some(21), Some(7));
        assert_eq!(
            emfc.validate_io_assemblies(Some(23), Some(19)),
            Err(CipError::ObjectStateConflict)
        );
        assert_eq!(
            emfc.dispatch(set(0x31, 1, 3, &[DataType::Real.to_raw()]), &mut []),
            Err(CipError::ObjectStateConflict)
        );

        // Close I/O connection -> releases lock so REAL I/O is allowed
        emfc.io_connection_closed(Some(21), Some(7));
        emfc.validate_io_assemblies(Some(23), Some(19)).unwrap();

        // Type 1 (RestoreDefaults) resets DataType slots to INT (0xC3) and resets app defaults
        emfc.reset_application(ResetKind::RestoreDefaults);
        assert_eq!(emfc.app().resets[1], Some(ResetKind::RestoreDefaults));
        assert_eq!(emfc.dispatch(get(0x31, 2, 3), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Int.to_raw());
        assert_eq!(emfc.app().nv_data_types, [DataType::Int.to_raw(); 5]);
    }

    #[test]
    fn emfc_device_group2_poll_and_identity_reset_types() {
        let cfg = DeviceConfig::group2_only(
            MacId::new(2).unwrap(),
            identity(0x1234, 0x0027, 1, 2, 0xAABB_CCDD),
        );
        let mut dev: EmfcDevice<_, NoStorage, 64, 16> =
            new_device(cfg, TestEmfc::new(DeviceCapabilities::emfc().with_real()));
        dev.select_poll(DEFAULT_POLL.input_instance, DEFAULT_POLL.output_instance)
            .unwrap();

        // Complete Duplicate MAC check -> Online
        assert_eq!(dev.pending_tx().unwrap().id(), 0x417);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(1_000);
        assert_eq!(dev.pending_tx().unwrap().id(), 0x417);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(2_000);
        assert_eq!(dev.state(), NetworkState::Online);

        // Check Identity Device Type (0x01/1/2 = 0x27) & Message Router Object_list (0x02/1/1)
        let mut out = [0u8; 32];
        assert_eq!(dev.dispatch(get(0x01, 1, 2), &mut out), Ok(2));
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), DEVICE_TYPE);
        let list_len = dev.dispatch(get(0x02, 1, 1), &mut out).unwrap();
        let count = u16::from_le_bytes([out[0], out[1]]) as usize;
        assert_eq!(list_len, 2 + count * 2);
        let mut has_gas_cal = false;
        let mut has_sensor = false;
        let (pairs, remainder) = out[2..list_len].as_chunks::<2>();
        assert!(remainder.is_empty());
        for &pair in pairs {
            let class_id = u16::from_le_bytes(pair);
            if class_id == 0x34 {
                has_gas_cal = true;
            }
            if class_id == 0x31 {
                has_sensor = true;
            }
        }
        assert!(has_sensor && has_gas_cal);

        // Local Identity Reset Type 0 vs Type 1
        dev.dispatch(set(0x31, 3, 3, &[DataType::Real.to_raw()]), &mut [])
            .unwrap();
        assert_eq!(dev.dispatch(get(0x31, 3, 3), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Real.to_raw());

        // Type 0 retains DataType
        dev.dispatch(req(0x01, 1, None, 0x05, &[0]), &mut out)
            .unwrap();
        assert_eq!(
            dev.dictionary().app().resets[0],
            Some(ResetKind::PowerCycle)
        );
        assert_eq!(dev.dispatch(get(0x31, 3, 3), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Real.to_raw());

        // Type 1 restores INT default
        dev.dispatch(req(0x01, 1, None, 0x05, &[1]), &mut out)
            .unwrap();
        assert_eq!(
            dev.dictionary().app().resets[1],
            Some(ResetKind::RestoreDefaults)
        );
        assert_eq!(dev.dispatch(get(0x31, 3, 3), &mut out), Ok(1));
        assert_eq!(out[0], DataType::Int.to_raw());

        // Invalid reset type rejected with InvalidParameter (0x20)
        assert_eq!(
            dev.dispatch(req(0x01, 1, None, 0x05, &[2]), &mut out),
            Err(CipError::InvalidParameter)
        );
    }

    #[test]
    fn standard_emfc_enums_match_vol1_section_6_39() {
        assert_eq!(EmfcDeviceType::Emfc as u16, DEVICE_TYPE);
        assert_eq!(
            SENSOR_INSTANCES,
            cip_semiconductor_objects::protocol::EMFC_SENSOR_INSTANCES
        );
        assert_eq!(EmfcSensorInstance::Flow as u16, 1);
        assert_eq!(EmfcSensorInstance::Pressure as u16, 2);
        assert_eq!(EmfcSensorInstance::Temperature as u16, 3);
        assert_eq!(EmfcActuatorInstance::Valve as u16, 1);
        assert_eq!(EmfcControllerInstance::Flow as u16, 1);
        assert_eq!(EmfcAssembly::InputRealStatusFlow as u16, 14);
        assert_eq!(EmfcAssembly::InputRealStatusFlow.byte_len(), 5);
        assert!(EmfcAssembly::InputRealStatusFlow.is_real());
        assert_eq!(EmfcAssembly::InputFlowPressureTemp as u16, 21);
        assert_eq!(EmfcAssembly::InputFlowPressureTemp.byte_len(), 7);
        assert!(!EmfcAssembly::InputFlowPressureTemp.is_real());
        assert_eq!(EmfcAssembly::InputRealFlowPressureTemp as u16, 23);
        assert_eq!(EmfcAssembly::InputRealFlowPressureTemp.byte_len(), 13);
        assert!(EmfcAssembly::InputRealFlowPressureTemp.is_real());
        assert_eq!(EmfcAssembly::InputExcAlarmWarning.byte_len(), 17);
        assert!(EmfcAssembly::OutputRealOverrideSetpoint.is_output());
        assert!(!EmfcAssembly::InputFlowPressureTemp.is_output());
    }
}
