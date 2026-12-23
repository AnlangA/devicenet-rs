//! CIP Semiconductor S-Series (`0x30`–`0x34`) objects and shared MFC/EMFC profile routing.
//!
//! Provides a zero-heap, `#![no_std]`, `#![forbid(unsafe_code)]` implementation of the CIP
//! Semiconductor Flow Controller profiles (CIP Vol. 1 Ed. 3.37 §5A-5, §5A-35..§5A-39,
//! §6-29 MFC `0x1A`, and §6-39 EMFC `0x27`).
//!
//! # Choosing an API
//!
//! Implement [`SemiconductorDevice`] on the application that owns the process
//! values. Use [`FlowController`] to select a default MFC or EMFC configuration,
//! or [`FlowControllerProfile`] to manage connection events directly.
//! [`AssemblyLayout::supported`] and [`visit_profile_classes`] enumerate the
//! product's standard objects without creating a device.
//!
//! For offline descriptors, [`ProfileKind::device_type`] identifies the
//! controller type and [`ProductIdentity`] holds the manufacturing data.
//! [`MfcDeviceException`], [`EmfcDeviceException0`] and [`EmfcDeviceException1`]
//! describe the profile-specific bytes of [`ExceptionDetail`].
//!
//! # Architecture
//!
//! - [`SemiconductorDevice`]: Device trait providing:
//!   - identity: [`SemiconductorDevice::product_name`]
//!   - atomic fallible `INT` / optional `REAL` process snapshots ([`ProcessInputs`]) and typed
//!     output commands ([`OutputCommand`]): [`SemiconductorDevice::int_inputs`],
//!     [`SemiconductorDevice::apply_int_outputs`], [`SemiconductorDevice::real_inputs`], and
//!     [`SemiconductorDevice::apply_real_outputs`]
//!   - standard S-series attribute hooks and zero-heap gas calibration enumeration:
//!     [`SemiconductorDevice::read_standard`], [`SemiconductorDevice::write_standard`], and
//!     [`SemiconductorDevice::visit_gas_calibrations`]
//!   - supervisor, calibration, and reset hooks: [`SemiconductorDevice::supervisor_state`],
//!     [`SemiconductorDevice::supervisor_event`], [`SemiconductorDevice::supervisor_command`],
//!     [`SemiconductorDevice::supervisor_event_with_state`], [`SemiconductorDevice::supervisor_command_with_state`],
//!     [`SemiconductorDevice::connection_timed_out`], [`SemiconductorDevice::calibrate_sensor`],
//!     and [`SemiconductorDevice::reset_application`]
//!   - optional validated vendor-specific Assembly (`0x04`, `100..=199`) hooks:
//!     [`SemiconductorDevice::vendor_assemblies`],
//!     [`SemiconductorDevice::read_vendor_assembly`], and
//!     [`SemiconductorDevice::write_vendor_assembly`]
//! - [`DeviceCapabilities`]: Static capability bitflags (`ACTUATOR`, `REAL`, `GAS_CALIBRATION`,
//!   `EXTENDED_EXCEPTION`) locked immutably at [`FlowControllerProfile::new`] construction.
//! - Each class is a [`devicenet_core::ClassServer`] using a borrowed context.
//!   S-series classes implement [`devicenet_core::AttributeServer`] for common services.
//!   [`visit_profile_classes`] and [`visit_standard_assemblies`] expose the same
//!   capability filters to offline descriptors.
//! - [`FlowControllerProfile`]: Shared [`devicenet_core::ObjectDictionary`],
//!   [`devicenet_core::IoAssemblyMap`], and [`devicenet_core::RoutedDictionary`] implementation
//!   (`SENSORS = 1` for MFC, `SENSORS = 3` for EMFC) enforcing active standard I/O `INT`/`REAL`
//!   mutual exclusion (pure-vendor I/O connections never mutate or lock `Data_Type`) and leaving
//!   vendor ranges (CIP Vol. 1 Tables 4-10.5, 4-10.6 and 4-10.8) open to extensions via
//!   [`devicenet_core::ExtendedDictionary`].
//! - [`protocol`]: Canonical CIP Semiconductor S-series constants, typed enums
//!   ([`protocol::SemiClassId`], [`protocol::SupervisorService`], [`protocol::SensorSafeState`],
//!   [`protocol::ActuatorSafeState`], [`protocol::ControllerControlMode`],
//!   [`protocol::ControllerSafeState`]), and bitflag newtypes ([`protocol::CommonException0`],
//!   [`protocol::CommonException1`], [`protocol::SensorStatus`], [`protocol::ActuatorStatus`],
//!   [`protocol::ControllerStatus`]).
//!
//! # Object & Capability Matrix
//!
//! | Class | Object | Condition | Class `0` Rev / Max / Num / Subclass | Key Attributes & Services |
//! | --- | --- | --- | --- | --- |
//! | `0x04` | Assembly | Always | `3` / dynamic (`7..=23`, or up to `199` with vendor assemblies) / dynamic (`2..=10` + distinct vendor) / — | Attr `3` (`Data`), Attr `4` (`Size` `UINT`); standard `{2, 6, 7, 8, 14, 18, 19, 20, 21, 23}` + vendor `100..=199` ([`VendorAssemblySpec`]) |
//! | `0x30` | S-Device Supervisor | Always | `2` / `1` / `1` / optional `99` | Attr `3..=11`, coherent `12` (`Exception_Status`), gated `13..=14`, `15..=16`; services `0x05` (`Reset`), `0x06` (`Start`), `0x07` (`Stop`), `0x4B` (`Abort`), `0x4C` (`Recover`), `0x4E` (`Perform_Diagnostics`) |
//! | `0x31` | S-Analog Sensor | Always | `1` / `SENSORS` / `SENSORS` / optional `99` | Attr `3` (`Data_Type`), `4` (`Data_Units`), `6` (`Value`), `8..=9`, `25` (`Safe_State`), gated `35` (`Active_Gas_Calibration_Instance`), inst `1` attr `99 = 1`; services `0x4B` (`Zero_Adjust`), `0x4C` (`Gain_Adjust`) |
//! | `0x32` | S-Analog Actuator | [`DeviceCapabilities::ACTUATOR`] | `1` / `1` / `1` / optional `99` | Attr `3` (`Data_Type`), `4` (`Data_Units`), `5` ([`ValveOverride`]), `6` (`Value`), `7` (`Status`), `8..=9`, `21` (`Safe_State`) |
//! | `0x33` | S-Single-Stage Controller | Always | `1` / `1` / `1` / optional `99` | Attr `3` (`Data_Type`), `4` (`Data_Units`), `5` (`Control_Mode`), `6` (`Setpoint`), EMFC `7` (`Process_Variable`), `10` (`Status`), `11..=12`, `17` (`Safe_State`) |
//! | `0x34` | S-Gas Calibration | [`DeviceCapabilities::GAS_CALIBRATION`] | `1` / dynamic (default `1`) / dynamic (default `1`) / optional `99` | Class service `0x4B` (`Get_All_Instances`), Attr `3` (`Gas_Standard_Number`), `4` (`Valid_Sensor_Instance`, `0..=SENSORS`), `5..=10`, `95..=96`, optional `99` (`Subclass = 1`) |
//!
//! # Features
//!
//! - `host-codec`: enables scanner/host-side process assembly codecs
//!   (`decode_int_input_assembly`, `encode_int_output_assembly`,
//!   `decode_real_input_assembly`, and `encode_real_output_assembly`).
//!
//! # Examples
//!
//! ```
//! # fn main() -> Result<(), devicenet_core::ExplicitError> {
//! use cip_semiconductor_objects::{
//!     DeviceCapabilities, FlowControllerProfile, IntInputs, IntOutputCommand, SemiconductorDevice,
//! };
//! use devicenet_core::{CipError, ObjectDictionary, Request};
//!
//! struct SimpleMfc {
//!     setpoint: i16,
//! }
//!
//! impl SemiconductorDevice for SimpleMfc {
//!     fn int_inputs(&self) -> Result<IntInputs, CipError> {
//!         Ok(IntInputs {
//!             flow: self.setpoint,
//!             setpoint: self.setpoint,
//!             ..IntInputs::default()
//!         })
//!     }
//!
//!     fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
//!         if let Some(sp) = command.setpoint() {
//!             self.setpoint = sp;
//!         }
//!         Ok(())
//!     }
//! }
//!
//! let mut profile =
//!     FlowControllerProfile::<_, 1>::new(SimpleMfc { setpoint: 500 }, DeviceCapabilities::mfc().without_real());
//! let mut buf = [0u8; 8];
//! let len = profile.dispatch(Request::get_attribute(0x04, 2, 3), &mut buf)?;
//! assert_eq!(&buf[..len], &[0x00, 0xF4, 0x01]);
//! # Ok(())
//! # }
//! ```

#![no_std]
#![forbid(unsafe_code)]

use core::fmt;
use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign};

use devicenet_core::{AssemblyEndpoint, CipError, IoMapping, ObjectPath, ResetKind};

mod assembly;
mod controller;
mod numeric;
mod product;
mod profile;
pub mod protocol;
mod standard;

pub use assembly::{AssemblyLayout, VendorAssemblySpec, visit_standard_assemblies};
#[cfg(feature = "host-codec")]
pub use assembly::{
    decode_int_input_assembly, decode_real_input_assembly, encode_int_output_assembly,
    encode_real_output_assembly,
};
pub use controller::FlowController;
pub use numeric::DataType;
pub use product::{
    EmfcDeviceException0, EmfcDeviceException1, MfcDeviceException, ProductIdentity,
};
pub use profile::{FlowControllerProfile, visit_profile_classes};
pub use standard::{
    ExceptionDetail, GasCalibrationEntry, GasCalibrationSlot, GasFullScale, ProfileKind, ShortText,
    StandardBytes, StandardValue, SupervisorCommand, SupervisorEvent, SupervisorState,
    encode_gas_calibration_list, ensure_gas_calibration_instance, read_gas_slot_attribute,
    visit_gas_slots, write_gas_slot_attribute,
};

/// Default Poll I/O mapping (`Input 2` = `3` bytes, `Output 7` = `2` bytes).
///
/// CIP Vol. 1 Ed. 3.37 Tables 6-29.6/7 (MFC) and 6-39.6/7 (EMFC).
pub const DEFAULT_POLL_MAPPING: IoMapping = IoMapping::new(
    AssemblyEndpoint::new(
        protocol::assembly::INPUT_2,
        protocol::assembly::SIZE_INPUT_2_U16,
    ),
    AssemblyEndpoint::new(
        protocol::assembly::OUTPUT_7,
        protocol::assembly::SIZE_OUTPUT_7_U16,
    ),
);

protocol::define_u8_bitflags! {
    /// S-Device Supervisor (`0x30/1/12`) `Exception_Status` summary bitflags.
    ///
    /// CIP Vol. 1 Ed. 3.37 §5A-35.3.7 Table 5A-35.4.
    pub struct ExceptionStatus {
        /// Bit `0` (`0x01`): one or more common exception alarms are active.
        const ALARM_COMMON = 0x01;
        /// Bit `1` (`0x02`): one or more device-profile exception alarms are active.
        const ALARM_DEVICE = 0x02;
        /// Bit `2` (`0x04`): one or more manufacturer-specific alarms are active.
        const ALARM_MFG = 0x04;
        /// Bit `4` (`0x10`): one or more common exception warnings are active.
        const WARNING_COMMON = 0x10;
        /// Bit `5` (`0x20`): one or more device-profile exception warnings are active.
        const WARNING_DEVICE = 0x20;
        /// Bit `6` (`0x40`): one or more manufacturer-specific warnings are active.
        const WARNING_MFG = 0x40;
        /// Bit `7` (`0x80`): expanded exception detail attributes (`13`/`14`) are populated.
        const EXPANDED = 0x80;
    }
}

impl ExceptionStatus {
    // Vol. 1 §5A-35.3.7, Table 5A-35.4. MFC and EMFC use the same
    // low seven bits in basic and expanded mode. Bit 3 is reserved.
    const fn for_profile(self, capabilities: DeviceCapabilities) -> Self {
        let reserved = Self::from_bits(0x08);
        if capabilities.supports_extended_exception() {
            self.difference(reserved)
        } else {
            self.difference(reserved.union(Self::EXPANDED))
        }
    }
}

/// Static capability bitflags exposed by a `DeviceNet` Semiconductor MFC/EMFC device.
///
/// Reflects the optional and conditional object/assembly capabilities defined in
/// CIP Vol. 1 Ed. 3.37 §6-29 (MFC) and §6-39 (EMFC). Locked immutably when constructing
/// [`FlowControllerProfile`].
///
/// Tables 6-29.1 and 6-39.1 require both Actuator and Controller on a flow
/// controller. EMFC also requires at least one Gas Calibration instance.
/// Explicitly reduced capabilities are useful for custom devices and testing
/// but do not represent a complete controller profile.
///
/// [`Default`] selects [`Self::mfc`]. Enable only the capabilities implemented
/// by the application hooks. Combining flags does not install those hooks.
///
/// # Examples
///
/// ```
/// use cip_semiconductor_objects::DeviceCapabilities;
///
/// let caps = DeviceCapabilities::mfc().with_gas_calibration();
/// assert!(caps.supports_actuator() && caps.supports_gas_calibration());
/// assert_eq!(DeviceCapabilities::from_bits_truncate(caps.bits()), caps);
/// ```
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeviceCapabilities(u8);

impl DeviceCapabilities {
    /// Empty capability set for reduced, integer-only configurations.
    pub const EMPTY: Self = Self(0);
    /// S-Analog Actuator (`0x32`) and actuator assemblies (`6`/`8`, `18`/`20`).
    pub const ACTUATOR: Self = Self(1 << 0);
    /// `REAL` (`0xCA`) process representation and `REAL` assemblies (`14`/`18`/`19`/`20`/`23`).
    pub const REAL: Self = Self(1 << 1);
    /// S-Gas Calibration (`0x34`) and Sensor attribute `35`.
    pub const GAS_CALIBRATION: Self = Self(1 << 2);
    /// Extended exception detail attributes (`0x30/1/13..=14`).
    pub const EXTENDED_EXCEPTION: Self = Self(1 << 3);
    const VALID_MASK: u8 =
        Self::ACTUATOR.0 | Self::REAL.0 | Self::GAS_CALIBRATION.0 | Self::EXTENDED_EXCEPTION.0;

    /// MFC controller with the required actuator and both numeric representations
    /// (CIP Vol. 1 Ed. 3.37 Tables 6-29.1, 6-29.11 through 6-29.13).
    #[must_use]
    pub const fn mfc() -> Self {
        Self(Self::ACTUATOR.0 | Self::REAL.0)
    }

    /// Compatibility alias for [`Self::mfc`].
    #[must_use]
    pub const fn mfc_with_actuator() -> Self {
        Self::mfc()
    }

    /// Standard EMFC (Device Type `0x27`) baseline capabilities (actuator, `REAL`, gas cal, extended exception).
    #[must_use]
    pub const fn emfc() -> Self {
        Self(Self::ACTUATOR.0 | Self::REAL.0 | Self::GAS_CALIBRATION.0 | Self::EXTENDED_EXCEPTION.0)
    }

    /// Wraps raw capability bits, clearing any unknown reserved bits.
    #[must_use]
    pub const fn from_bits_truncate(bits: u8) -> Self {
        Self(bits & Self::VALID_MASK)
    }

    /// Returns the raw capability bitmask.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns `true` when no optional capability flags are set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` if every capability flag in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Returns the bitwise union of `self` and `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns the bitwise intersection of `self` and `other`.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Returns `self` with all flags in `other` cleared.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Enables S-Analog Actuator (`0x32`) and actuator assemblies (`6`/`8` and `18`/`20`).
    #[must_use]
    pub const fn with_actuator(self) -> Self {
        self.union(Self::ACTUATOR)
    }

    /// Disables S-Analog Actuator (`0x32`) and actuator assemblies.
    #[must_use]
    pub const fn without_actuator(self) -> Self {
        self.difference(Self::ACTUATOR)
    }

    /// Enables `REAL` (`0xCA`) process representation and assemblies (`14`/`18`/`19`/`20`/`23`).
    #[must_use]
    pub const fn with_real(self) -> Self {
        self.union(Self::REAL)
    }

    /// Disables `REAL` (`0xCA`) process representation and assemblies.
    #[must_use]
    pub const fn without_real(self) -> Self {
        self.difference(Self::REAL)
    }

    /// Enables S-Gas Calibration (`0x34`) and Sensor attribute `35`.
    #[must_use]
    pub const fn with_gas_calibration(self) -> Self {
        self.union(Self::GAS_CALIBRATION)
    }

    /// Disables S-Gas Calibration (`0x34`) and Sensor attribute `35`.
    #[must_use]
    pub const fn without_gas_calibration(self) -> Self {
        self.difference(Self::GAS_CALIBRATION)
    }

    /// Enables `Exception_Detail_Alarm` (`0x30/1/13`) and `Exception_Detail_Warning` (`0x30/1/14`).
    #[must_use]
    pub const fn with_extended_exception(self) -> Self {
        self.union(Self::EXTENDED_EXCEPTION)
    }

    /// Disables extended exception detail attributes (`0x30/1/13..=14`).
    #[must_use]
    pub const fn without_extended_exception(self) -> Self {
        self.difference(Self::EXTENDED_EXCEPTION)
    }

    /// Returns `true` if S-Analog Actuator (`0x32`) and actuator assemblies are supported.
    #[must_use]
    pub const fn supports_actuator(self) -> bool {
        self.contains(Self::ACTUATOR)
    }

    /// Returns `true` if `REAL` (`0xCA`) representation and REAL assemblies are supported.
    #[must_use]
    pub const fn supports_real(self) -> bool {
        self.contains(Self::REAL)
    }

    /// Returns `true` if S-Gas Calibration (`0x34`) and Sensor attribute `35` are supported.
    #[must_use]
    pub const fn supports_gas_calibration(self) -> bool {
        self.contains(Self::GAS_CALIBRATION)
    }

    /// Returns `true` if extended exception detail attributes (`0x30/1/13..=14`) are supported.
    #[must_use]
    pub const fn supports_extended_exception(self) -> bool {
        self.contains(Self::EXTENDED_EXCEPTION)
    }
}

impl Default for DeviceCapabilities {
    fn default() -> Self {
        Self::mfc()
    }
}

impl From<DeviceCapabilities> for u8 {
    fn from(caps: DeviceCapabilities) -> Self {
        caps.bits()
    }
}

impl BitOr for DeviceCapabilities {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for DeviceCapabilities {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for DeviceCapabilities {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        self.intersection(rhs)
    }
}

impl BitAndAssign for DeviceCapabilities {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl fmt::LowerHex for DeviceCapabilities {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, f)
    }
}

impl fmt::UpperHex for DeviceCapabilities {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::UpperHex::fmt(&self.0, f)
    }
}

impl fmt::Binary for DeviceCapabilities {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Binary::fmt(&self.0, f)
    }
}

/// Valve override mode for S-Analog Actuator (`0x32/1/5`) and Output Assemblies (`8`/`20`).
///
/// CIP Vol. 1 Ed. 3.37 §5A-37.2.2.6 Table 5A-37.4.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ValveOverride {
    /// Normal closed-loop controller operation (`0`).
    #[default]
    Normal = 0,
    /// Force valve closed / zero output (`1`).
    Closed = 1,
    /// Force valve fully open / maximum output (`2`).
    Open = 2,
    /// Freeze valve at its current position (`3`).
    Hold = 3,
    /// Drive valve according to the actuator's configured `Safe_State` (`4`).
    Safe = 4,
}

impl ValveOverride {
    /// Returns the raw `USINT` valve override code (`0..=4`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a raw `USINT` valve override value (`0..=4`).
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Normal),
            1 => Some(Self::Closed),
            2 => Some(Self::Open),
            3 => Some(Self::Hold),
            4 => Some(Self::Safe),
            _ => None,
        }
    }
}

impl TryFrom<u8> for ValveOverride {
    type Error = CipError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_u8(value).ok_or(CipError::InvalidAttributeValue)
    }
}

impl From<ValveOverride> for u8 {
    fn from(mode: ValveOverride) -> Self {
        mode.as_u8()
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

/// Upstream gas pressure and temperature telemetry (EMFC Sensors `2`–`3`, Assemblies `21`/`23`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct UpstreamReadings<T> {
    /// Upstream gas pressure reading mapped to Sensor instance `2`.
    pub pressure: T,
    /// Upstream gas temperature reading mapped to Sensor instance `3`.
    pub temperature: T,
}

/// Upstream pressure and temperature snapshot in `INT` (`i16`) representation (EMFC Assembly `21`).
pub type IntUpstream = UpstreamReadings<i16>;

/// Upstream pressure and temperature snapshot in `REAL` (`f32`) representation (EMFC Assembly `23`).
pub type RealUpstream = UpstreamReadings<f32>;

/// Atomic process snapshot returned by [`SemiconductorDevice::int_inputs`] or
/// [`SemiconductorDevice::real_inputs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ProcessInputs<T> {
    /// S-Device Supervisor (`0x30/1/12`) `Exception_Status` summary bitmask.
    ///
    /// When [`ExceptionStatus::EXPANDED`] and the extended capability are
    /// set, the profile derives the summary from the normalized alarm and
    /// warning details returned by [`SemiconductorDevice::read_standard`].
    /// Keep those detail values consistent with this process sample.
    pub status: ExceptionStatus,
    /// Mass-flow reading mapped to Sensor instance `1`.
    pub flow: T,
    /// Active controller setpoint mapped to Controller (`0x33/1/6`).
    pub setpoint: T,
    /// Valve position mapped to Actuator (`0x32/1/6`).
    pub valve: T,
    /// Active valve override mode mapped to Actuator (`0x32/1/5`).
    pub override_mode: ValveOverride,
    /// EMFC upstream pressure and temperature readings. Required when reading
    /// Assemblies `21`/`23` and Sensor instances `2`–`3`. An absent sample
    /// reports [`CipError::ResourceUnavailable`] for these endpoints.
    pub upstream: Option<UpstreamReadings<T>>,
}

impl<T> ProcessInputs<T> {
    // Vol. 1 Tables 6-39.7–8 map these fields to measured values. Missing
    // telemetry and a valid sample with both channels at zero are distinct.
    fn upstream_sample(&self) -> Result<&UpstreamReadings<T>, CipError> {
        self.upstream.as_ref().ok_or(CipError::ResourceUnavailable)
    }
}

/// Atomic `INT` (`i16`) process snapshot returned by [`SemiconductorDevice::int_inputs`].
pub type IntInputs = ProcessInputs<i16>;

/// Atomic `REAL` (`f32`) process snapshot returned by [`SemiconductorDevice::real_inputs`].
pub type RealInputs = ProcessInputs<f32>;

/// Atomic output command targeting Controller (`0x33`) and/or Actuator (`0x32`) outputs.
///
/// Encoding the exact legal CIP write shapes as variants makes empty updates and
/// conflicting simultaneous setpoint + direct-valve writes unrepresentable.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputCommand<T> {
    /// Write controller setpoint (`0x33/1/6` or Output Assembly `7`/`19`).
    Setpoint(T),
    /// Write actuator valve override mode (`0x32/1/5`).
    Override(ValveOverride),
    /// Write direct actuator valve command (`0x32/1/6`).
    Valve(T),
    /// Write actuator valve override mode and controller setpoint together
    /// (Output Assembly `8`/`20`).
    OverrideAndSetpoint {
        /// Requested actuator valve override mode.
        override_mode: ValveOverride,
        /// Requested controller flow setpoint.
        setpoint: T,
    },
}

impl<T: Copy> OutputCommand<T> {
    /// Returns the setpoint carried by this command, if any.
    #[must_use]
    pub const fn setpoint(self) -> Option<T> {
        match self {
            Self::Setpoint(sp) | Self::OverrideAndSetpoint { setpoint: sp, .. } => Some(sp),
            Self::Override(_) | Self::Valve(_) => None,
        }
    }

    /// Returns the valve override mode carried by this command, if any.
    #[must_use]
    pub const fn override_mode(self) -> Option<ValveOverride> {
        match self {
            Self::Override(mode)
            | Self::OverrideAndSetpoint {
                override_mode: mode,
                ..
            } => Some(mode),
            Self::Setpoint(_) | Self::Valve(_) => None,
        }
    }

    /// Returns the direct valve command carried by this command, if any.
    #[must_use]
    pub const fn valve(self) -> Option<T> {
        match self {
            Self::Valve(v) => Some(v),
            Self::Setpoint(_) | Self::Override(_) | Self::OverrideAndSetpoint { .. } => None,
        }
    }
}

/// `INT` (`i16`) controller/actuator output command.
pub type IntOutputCommand = OutputCommand<i16>;

/// `REAL` (`f32`) controller/actuator output command.
pub type RealOutputCommand = OutputCommand<f32>;

/// Scalar calibration reference passed to [`SensorCalibrationCommand`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SensorCalibrationValue {
    /// Signed 16-bit integer reference used when the sensor's `Data_Type` is [`DataType::Int`].
    Int(i16),
    /// Finite IEEE-754 single-precision reference used when `Data_Type` is [`DataType::Real`].
    Real(f32),
}

/// Explicit calibration service targeting S-Analog Sensor (`0x31`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SensorCalibrationCommand {
    /// `Zero_Adjust` (`0x4B`): optional target matching the sensor's `Data_Type`.
    ZeroAdjust {
        /// 1-based S-Analog Sensor (`0x31`) instance ID.
        instance: u16,
        /// Optional zero-point reference (`None` calibrates against the implicit zero reference).
        target: Option<SensorCalibrationValue>,
    },
    /// `Gain_Adjust` (`0x4C`): required target matching the sensor's `Data_Type`.
    GainAdjust {
        /// 1-based S-Analog Sensor (`0x31`) instance ID.
        instance: u16,
        /// Required gain reference value matching the sensor's active `Data_Type`.
        target: SensorCalibrationValue,
    },
}

/// Profile-facing device abstraction implemented by MFC and EMFC products.
///
/// Profile routing, Assembly (`0x04`) packing/unpacking, `Data_Type` caching/persistence,
/// Class `0` attributes, and INT/REAL mutual exclusion are implemented once in
/// [`FlowControllerProfile`]. Static device capabilities are locked when wrapping the
/// implementation in [`FlowControllerProfile::new`].
///
/// # Implementing the application
///
/// - [`Self::int_inputs`] and [`Self::apply_int_outputs`] are required. For
///   [`DeviceCapabilities::REAL`], also implement [`Self::real_inputs`] and
///   [`Self::apply_real_outputs`]. Both controller defaults include this flag.
/// - Return measurements from one sampling instant in each [`ProcessInputs`].
///   For EMFC, include pressure and temperature in [`ProcessInputs::upstream`].
/// - Validate a complete [`OutputCommand`] before changing hardware. For
///   [`OutputCommand::OverrideAndSetpoint`], apply both fields together. An
///   error should leave the previous output image intact.
/// - Return [`CipError::AttributeNotSupported`] for unimplemented optional
///   attributes. Return [`CipError::StoreOperationFailure`] if a supported
///   nonvolatile write fails. The profile can then abort the open and recover
///   previous settings.
///
/// See [`FlowController`] for a minimal implementation and
/// [`VendorAssemblySpec`] for a custom process image.
pub trait SemiconductorDevice {
    /// Device product name reported via CIP Identity (`0x01/1/7`).
    ///
    /// Use at most 32 characters representable in ISO-8859-1 (CIP Vol. 1 §5A-2.3.1.7).
    #[expect(
        clippy::unnecessary_literal_bound,
        reason = "implementors such as FFI ProductInfo borrow dynamically stored names from self"
    )]
    fn product_name(&self) -> &str {
        "DeviceNet Flow Controller"
    }

    /// Reads an atomic `INT` process snapshot.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the device cannot produce a valid snapshot (for example
    /// [`CipError::ResourceUnavailable`] or [`CipError::DeviceStateConflict`]).
    fn int_inputs(&self) -> Result<IntInputs, CipError>;

    /// Applies an `INT` setpoint, override mode, and/or valve command.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the application rejects the output command.
    fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError>;

    /// Reads an atomic `REAL` process snapshot when [`DeviceCapabilities::REAL`] is enabled.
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
    fn apply_real_outputs(&mut self, _command: RealOutputCommand) -> Result<(), CipError> {
        Err(CipError::AttributeNotSupported)
    }

    /// Reads an optional or device-specific standard S-series attribute (`0x30..=0x34`).
    ///
    /// For `Data_Type` (attribute 3 on `0x31..=0x33`), only
    /// [`CipError::AttributeNotSupported`] selects the RAM-backed fallback.
    /// A temporary failure such as [`CipError::ResourceUnavailable`] is
    /// propagated without caching a default or overwriting the stored value.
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
    /// Return [`CipError::AttributeNotSupported`] for an absent `Data_Type`
    /// persistence hook. A failed write must preserve the old value.
    /// The profile skips writes when the read hook confirms the desired
    /// value and attempts to compensate earlier writes if a later slot fails.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::AttributeNotSupported`] when the attribute is not implemented,
    /// or another [`CipError`] describing why the write was rejected.
    fn write_standard(&mut self, _path: ObjectPath, _value: StandardValue) -> Result<(), CipError> {
        Err(CipError::AttributeNotSupported)
    }

    /// Visits every S-Gas Calibration (`0x34`) instance entry for Class `0` `Get_All_Instances`
    /// (`0x4B`), Class `0` instance stats, and Sensor attribute `35` cross-validation.
    ///
    /// Returning `Ok(false)` indicates that the device does not provide a gas calibration table
    /// (falling back to single-instance `0x34/1` probing via [`Self::read_standard`]).
    /// Returning `Ok(true)` indicates that every active `0x34` instance was passed to `visit`.
    /// Supply each nonzero instance exactly once. This table is authoritative for
    /// class statistics, `Get_All_Instances`, instance attributes 3 and 4, and sensor
    /// selection. An empty table represents zero instances. EMFC requires at least
    /// one slot (CIP Vol. 1 Ed. 3.37 Table 6-39.1).
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the device fails while enumerating gas calibration slots.
    fn visit_gas_calibrations(
        &self,
        _visit: &mut dyn FnMut(GasCalibrationEntry),
    ) -> Result<bool, CipError> {
        Ok(false)
    }

    /// Current S-Device Supervisor (`0x30`) state, if tracked by the application.
    ///
    /// # Errors
    ///
    /// Return [`CipError::AttributeNotSupported`] to use [`Self::read_standard`]
    /// for Device Status. When both sources are absent the profile tracks its
    /// own successful commands and I/O transitions. All other errors inhibit
    /// output writes and are returned to the requester.
    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        Err(CipError::AttributeNotSupported)
    }

    /// Reports a connection watchdog expiry before the configured action
    /// (CIP Vol. 1 §3-4.6.2), including automatic resets with no close event.
    /// Explicit and I/O connections both report their instance number.
    fn connection_timed_out(
        &mut self,
        _instance: u16,
        _action: devicenet_core::protocol::WatchdogTimeoutAction,
    ) {
    }

    /// Notifies the application of an I/O connection lifecycle event.
    fn supervisor_event(&mut self, _event: SupervisorEvent) {}

    /// Delivers an I/O event with the profile's validated transition (Table 5A-35.12).
    ///
    /// `target` is `None` when the event has no transition or the state could
    /// not be read. The default keeps delivering the raw lifecycle event.
    fn supervisor_event_with_state(
        &mut self,
        event: SupervisorEvent,
        _target: Option<SupervisorState>,
    ) {
        self.supervisor_event(event);
    }

    /// Executes an S-Device Supervisor (`0x30`) explicit service command.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ServiceNotSupported`] by default or a state/device error if rejected.
    fn supervisor_command(&mut self, _command: SupervisorCommand) -> Result<(), CipError> {
        Err(CipError::ServiceNotSupported)
    }

    /// Executes a command with the validated target from [`SupervisorCommand::target_state`].
    ///
    /// The default forwards to [`Self::supervisor_command`]. The profile records
    /// the target only after the command succeeds. Report asynchronous changes
    /// such as self-test completion through a state reader.
    ///
    /// # Errors
    ///
    /// Returns the application's service error if it cannot perform the command.
    fn supervisor_command_with_state(
        &mut self,
        command: SupervisorCommand,
        _target: SupervisorState,
    ) -> Result<(), CipError> {
        self.supervisor_command(command)
    }

    /// Executes an S-Analog Sensor (`0x31`) `Zero_Adjust` (`0x4B`) or `Gain_Adjust` (`0x4C`) service.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ServiceNotSupported`] by default or a [`CipError`] if the sensor
    /// rejects the calibration command.
    fn calibrate_sensor(&mut self, _command: SensorCalibrationCommand) -> Result<(), CipError> {
        Err(CipError::ServiceNotSupported)
    }

    /// Resets application state in response to Identity Reset (`Type 0` or `Type 1`).
    fn reset_application(&mut self, _kind: ResetKind) {}

    /// Declares optional validated vendor-specific Assembly (`0x04`, instances `100..=199`)
    /// descriptors.
    ///
    /// Return a stable table while an I/O binding is active. Use unique instance
    /// IDs across both directions. Lookup uses the first descriptor for each ID
    /// and the class instance count includes each ID once.
    fn vendor_assemblies(&self) -> &[VendorAssemblySpec] {
        &[]
    }

    /// Reads the raw wire image of a vendor-specific Assembly (`0x04`, `100..=199`).
    ///
    /// The profile passes exactly [`VendorAssemblySpec::byte_len_usize`] bytes.
    /// Fill the entire slice and return its length, including for readback of
    /// a consumed image through `Get_Attribute_Single`.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ObjectDoesNotExist`] by default or an application read error.
    fn read_vendor_assembly(&self, _instance: u16, _output: &mut [u8]) -> Result<usize, CipError> {
        Err(CipError::ObjectDoesNotExist)
    }

    /// Writes the raw wire image of a vendor-specific Output Assembly (`0x04`, `100..=199`).
    ///
    /// Exact payload length and S-Device Supervisor writability are validated before invoking
    /// this method.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ObjectDoesNotExist`] by default or an application write error.
    fn write_vendor_assembly(&mut self, _instance: u16, _data: &[u8]) -> Result<(), CipError> {
        Err(CipError::ObjectDoesNotExist)
    }
}

/// Maps `Instance` errors: returns `ObjectDoesNotExist` for unknown non-zero instances.
#[must_use]
pub(crate) const fn unsupported_instance(instance: u16) -> CipError {
    if instance == 0 {
        CipError::AttributeNotSupported
    } else {
        CipError::ObjectDoesNotExist
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<DeviceCapabilities>();
        assert_send_sync::<ExceptionStatus>();
        assert_send_sync::<ValveOverride>();
        assert_send_sync::<DataType>();
        assert_send_sync::<AssemblyLayout>();
        assert_send_sync::<VendorAssemblySpec>();
        assert_send_sync::<IntInputs>();
        assert_send_sync::<RealInputs>();
        assert_send_sync::<IntOutputCommand>();
        assert_send_sync::<RealOutputCommand>();
        assert_send_sync::<SensorCalibrationValue>();
        assert_send_sync::<SensorCalibrationCommand>();
        assert_send_sync::<ProfileKind>();
        assert_send_sync::<ShortText>();
        assert_send_sync::<StandardBytes>();
        assert_send_sync::<ExceptionDetail>();
        assert_send_sync::<GasFullScale>();
        assert_send_sync::<GasCalibrationEntry>();
        assert_send_sync::<GasCalibrationSlot>();
        assert_send_sync::<StandardValue>();
        assert_send_sync::<SupervisorState>();
        assert_send_sync::<SupervisorCommand>();
        assert_send_sync::<SupervisorEvent>();
    };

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
            assert_eq!(mode.as_u8(), raw);
        }
        assert_eq!(
            ValveOverride::try_from(5),
            Err(CipError::InvalidAttributeValue)
        );
    }

    #[test]
    fn device_capabilities_and_exception_status_bitflags_work() {
        let caps = DeviceCapabilities::ACTUATOR | DeviceCapabilities::REAL;
        assert!(caps.supports_actuator(), "actuator flag should be set");
        assert!(caps.supports_real(), "real flag should be set");
        assert!(
            !caps.supports_gas_calibration(),
            "gas calibration should be unset"
        );
        assert_eq!(
            DeviceCapabilities::from_bits_truncate(0xFF).bits(),
            0x0F,
            "reserved capability bits must be masked"
        );

        let exc = ExceptionStatus::ALARM_COMMON | ExceptionStatus::WARNING_DEVICE;
        assert!(exc.contains(ExceptionStatus::ALARM_COMMON), "alarm common");
        assert!(
            exc.contains(ExceptionStatus::WARNING_DEVICE),
            "warning device"
        );
        assert_eq!(exc.bits(), 0x21);
    }

    #[test]
    fn output_command_accessors_match_variants() {
        let sp = IntOutputCommand::Setpoint(100);
        assert_eq!(
            (sp.setpoint(), sp.override_mode(), sp.valve()),
            (Some(100), None, None)
        );

        let ov = IntOutputCommand::Override(ValveOverride::Hold);
        assert_eq!(
            (ov.setpoint(), ov.override_mode(), ov.valve()),
            (None, Some(ValveOverride::Hold), None)
        );

        let v = IntOutputCommand::Valve(-50);
        assert_eq!(
            (v.setpoint(), v.override_mode(), v.valve()),
            (None, None, Some(-50))
        );

        let both = IntOutputCommand::OverrideAndSetpoint {
            override_mode: ValveOverride::Open,
            setpoint: 250,
        };
        assert_eq!(
            (both.setpoint(), both.override_mode(), both.valve()),
            (Some(250), Some(ValveOverride::Open), None)
        );
    }
}
