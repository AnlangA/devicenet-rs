//! Canonical CIP Semiconductor (`0x30..=0x34`) and MFC/EMFC Assembly constants, enums, and bitflags.
//!
//! References:
//! - CIP Vol. 1 Ed. 3.37 §5A-35..§5A-39 (Semiconductor S-Series Objects)
//! - CIP Vol. 1 Ed. 3.37 §6-29 (MFC `0x1A`), §6-39 (EMFC `0x27`), Appendix D (Engineering Units)

use core::fmt;
use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign};

use devicenet_core::CipError;

macro_rules! define_u8_bitflags {
    (
        $(#[$meta:meta])*
        $vis:vis struct $Name:ident {
            $(
                $(#[$flag_meta:meta])*
                const $FLAG:ident = $val:expr;
            )*
        }
    ) => {
        $(#[$meta])*
        #[repr(transparent)]
        #[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
        $vis struct $Name(u8);

        impl $Name {
            /// Empty bitmask (`0x00`).
            pub const EMPTY: Self = Self(0);
            $(
                $(#[$flag_meta])*
                pub const $FLAG: Self = Self($val);
            )*

            /// Wraps a raw 8-bit bitmask.
            #[must_use]
            pub const fn from_bits(bits: u8) -> Self {
                Self(bits)
            }

            /// Returns the raw 8-bit bitmask.
            #[must_use]
            pub const fn bits(self) -> u8 {
                self.0
            }

            /// Returns `true` when no bits are set.
            #[must_use]
            pub const fn is_empty(self) -> bool {
                self.0 == 0
            }

            /// Returns `true` if every bit in `other` is set in `self`.
            #[must_use]
            pub const fn contains(self, other: Self) -> bool {
                (self.0 & other.0) == other.0
            }

            /// Returns `true` if any bit in `other` is set in `self`.
            #[must_use]
            pub const fn intersects(self, other: Self) -> bool {
                (self.0 & other.0) != 0
            }

            /// Returns the bitwise OR of `self` and `other`.
            #[must_use]
            pub const fn union(self, other: Self) -> Self {
                Self(self.0 | other.0)
            }

            /// Returns the bitwise AND of `self` and `other`.
            #[must_use]
            pub const fn intersection(self, other: Self) -> Self {
                Self(self.0 & other.0)
            }

            /// Returns `self` with all bits in `other` cleared.
            #[must_use]
            pub const fn difference(self, other: Self) -> Self {
                Self(self.0 & !other.0)
            }
        }

        impl From<$Name> for u8 {
            fn from(flags: $Name) -> Self {
                flags.bits()
            }
        }

        impl From<u8> for $Name {
            fn from(bits: u8) -> Self {
                Self::from_bits(bits)
            }
        }

        impl BitOr for $Name {
            type Output = Self;

            fn bitor(self, rhs: Self) -> Self::Output {
                self.union(rhs)
            }
        }

        impl BitOrAssign for $Name {
            fn bitor_assign(&mut self, rhs: Self) {
                self.0 |= rhs.0;
            }
        }

        impl BitAnd for $Name {
            type Output = Self;

            fn bitand(self, rhs: Self) -> Self::Output {
                self.intersection(rhs)
            }
        }

        impl BitAndAssign for $Name {
            fn bitand_assign(&mut self, rhs: Self) {
                self.0 &= rhs.0;
            }
        }

        impl fmt::LowerHex for $Name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::LowerHex::fmt(&self.0, f)
            }
        }

        impl fmt::UpperHex for $Name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::UpperHex::fmt(&self.0, f)
            }
        }

        impl fmt::Binary for $Name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Binary::fmt(&self.0, f)
            }
        }
    };
}

pub(crate) use define_u8_bitflags;

/// CIP Semiconductor S-Series Object Class IDs (CIP Vol. 1 Ed. 3.37 §5A-35..§5A-39).
#[non_exhaustive]
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiClassId {
    /// S-Device Supervisor (`0x30`, CIP Vol. 1 §5A-35).
    Supervisor = 0x30,
    /// S-Analog Sensor (`0x31`, CIP Vol. 1 §5A-36).
    Sensor = 0x31,
    /// S-Analog Actuator (`0x32`, CIP Vol. 1 §5A-37).
    Actuator = 0x32,
    /// S-Single-Stage Controller (`0x33`, CIP Vol. 1 §5A-38).
    Controller = 0x33,
    /// S-Gas Calibration (`0x34`, CIP Vol. 1 §5A-39).
    GasCalibration = 0x34,
}

impl SemiClassId {
    /// Returns the raw CIP class identifier.
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self as u16
    }

    /// Decodes a raw CIP class identifier (`0x30..=0x34`).
    #[must_use]
    pub const fn from_u16(raw: u16) -> Option<Self> {
        match raw {
            0x30 => Some(Self::Supervisor),
            0x31 => Some(Self::Sensor),
            0x32 => Some(Self::Actuator),
            0x33 => Some(Self::Controller),
            0x34 => Some(Self::GasCalibration),
            _ => None,
        }
    }
}

impl From<SemiClassId> for u16 {
    fn from(id: SemiClassId) -> Self {
        id.as_u16()
    }
}

impl TryFrom<u16> for SemiClassId {
    type Error = CipError;

    fn try_from(raw: u16) -> Result<Self, Self::Error> {
        Self::from_u16(raw).ok_or(CipError::ObjectDoesNotExist)
    }
}

/// Shared Subclass attribute ID (`99`) used across S-series objects (CIP Vol. 1 §5A-35..§5A-39).
pub const SEMI_ATTR_SUBCLASS: u16 = 99;
/// S-Device Supervisor (`0x30`) Class Revision (`2`, CIP Vol. 1 §5A-35.1 Table 5A-35.1).
pub const SEMI_SUP_CLASS_REVISION: u16 = 2;
/// Default S-series Class Revision for `0x31..=0x34` (`1`, CIP Vol. 1 §5A-36..§5A-39).
pub const SEMI_DEFAULT_CLASS_REVISION: u16 = 1;

/// S-Device Supervisor (`0x30`) explicit service codes (CIP Vol. 1 §5A-35.4 Table 5A-35.7 & §5A-35.5).
#[non_exhaustive]
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SupervisorService {
    /// `Reset` (`0x05`) restarts the supervisor's power-up self-test.
    Reset = 0x05,
    /// `Start` (`0x06`): transitions the device from `Idle` into `Executing`.
    Start = 0x06,
    /// `Stop` (`0x07`): halts normal execution and returns from `Executing` to `Idle`.
    Stop = 0x07,
    /// `Abort` (`0x4B`): immediately aborts operation and enters the `Abort` state.
    Abort = 0x4B,
    /// `Recover` (`0x4C`) exits `Abort` to `Idle` or restarts the self-test.
    Recover = 0x4C,
    /// `Perform_Diagnostics` (`0x4E`): executes the requested diagnostic test ID.
    PerformDiagnostics = 0x4E,
}

impl SupervisorService {
    /// Returns the raw CIP service code.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a raw CIP service code for S-Device Supervisor (`0x30`).
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0x05 => Some(Self::Reset),
            0x06 => Some(Self::Start),
            0x07 => Some(Self::Stop),
            0x4B => Some(Self::Abort),
            0x4C => Some(Self::Recover),
            0x4E => Some(Self::PerformDiagnostics),
            _ => None,
        }
    }
}

impl From<SupervisorService> for u8 {
    fn from(svc: SupervisorService) -> Self {
        svc.as_u8()
    }
}

impl TryFrom<u8> for SupervisorService {
    type Error = CipError;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(CipError::ServiceNotSupported)
    }
}

/// Standard S-Device Supervisor (`0x30`) `Perform_Diagnostics` (`0x4E`) test ID (`0`, Table 5A-35.10).
pub const SEMI_DIAG_TEST_STANDARD: u8 = 0;
/// Lowest device-profile `Perform_Diagnostics` (`0x4E`) test ID (`64`, Table 5A-35.10).
pub const SEMI_DIAG_TEST_DEVICE_MIN: u8 = 64;
/// Highest device-profile `Perform_Diagnostics` (`0x4E`) test ID (`127`, Table 5A-35.10).
pub const SEMI_DIAG_TEST_DEVICE_MAX: u8 = 127;
/// Lowest manufacturer-specific `Perform_Diagnostics` (`0x4E`) test ID (`128`, Table 5A-35.10).
pub const SEMI_DIAG_TEST_MFG_MIN: u8 = 128;
/// Highest manufacturer-specific `Perform_Diagnostics` (`0x4E`) test ID (`255`, Table 5A-35.10).
pub const SEMI_DIAG_TEST_MFG_MAX: u8 = 255;

/// S-Device Supervisor (`0x30`) standard instance attribute IDs (CIP Vol. 1 §5A-35.2 Table 5A-35.2).
#[non_exhaustive]
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SupervisorAttr {
    /// Attribute `1` (`Number of Attributes`): count of implemented instance attributes.
    NumAttributes = 1,
    /// Attribute `2` (`Attribute List`): list of supported instance attribute IDs.
    AttributeList = 2,
    /// Attribute `3` (`Device_Type`, `SHORT_STRING`): human-readable semiconductor device type name.
    DeviceType = 3,
    /// Attribute `4` (`SEMI_Standard_Revision`, `SHORT_STRING`): implemented SEMI standard revision.
    SemiStdRev = 4,
    /// Attribute `5` (`Manufacturer_Name`, `SHORT_STRING`): device manufacturer name.
    MfgName = 5,
    /// Attribute `6` (`Manufacturer_Model_Number`, `SHORT_STRING`): manufacturer model designation.
    MfgModelNumber = 6,
    /// Attribute `7` (`Software_Revision_Level`, `SHORT_STRING`): firmware or software revision string.
    SwRevLevel = 7,
    /// Attribute `8` (`Hardware_Revision_Level`, `SHORT_STRING`): hardware revision string.
    HwRevLevel = 8,
    /// Attribute `9` (`Manufacturer_Serial_Number`, `SHORT_STRING`): unique factory serial number.
    MfgSerialNumber = 9,
    /// Attribute `10` (`Device_Configuration`, `SHORT_STRING`): vendor-defined configuration string.
    DeviceConfig = 10,
    /// Attribute `11` (`Device_Status`, `USINT`): current supervisor state (`1..=6`).
    DeviceStatus = 11,
    /// Attribute `12` (`Exception_Status`, `BYTE`): summary bitmask of active alarms and warnings.
    ExceptionStatus = 12,
    /// Attribute `13` (`Exception_Detail_Alarm`): counted common, device, and vendor alarm bytes.
    ExceptionDetailAlarm = 13,
    /// Attribute `14` (`Exception_Detail_Warning`): counted common, device, and vendor warning bytes.
    ExceptionDetailWarning = 14,
    /// Attribute `15` (`Alarm_Enable`, `BOOL`): globally enables or disables alarm reporting.
    AlarmEnable = 15,
    /// Attribute `16` (`Warning_Enable`, `BOOL`): globally enables or disables warning reporting.
    WarningEnable = 16,
    /// Attribute `17` (`Time`): device clock or elapsed time value.
    Time = 17,
    /// Attribute `18` (`Clock_Power_Cycle`): elapsed time since the last power cycle.
    ClockPowerCycle = 18,
    /// Attribute `19` (`Last_Maintenance_Date`): recorded date of the most recent maintenance.
    LastMaintDate = 19,
    /// Attribute `20` (`Next_Maintenance_Date`): scheduled date for the next maintenance event.
    NextMaintDate = 20,
    /// Attribute `21` (`Maintenance_Expiration_Timer`): remaining time until maintenance is due.
    MaintExpirationTimer = 21,
    /// Attribute `22` (`Maintenance_Expiration_Warning_Enable`): enables maintenance-due warnings.
    MaintExpirationWarnEn = 22,
    /// Attribute `23` (`Run_Hours`): cumulative operating hours of the device.
    RunHours = 23,
    /// Attribute `24` (`Endpoint`): process endpoint indication attribute.
    Endpoint = 24,
    /// Attribute `25` (`Recipe`): active process recipe identifier.
    Recipe = 25,
    /// Attribute `99` (`Subclass`, `UINT`): optional S-Device Supervisor subclass identifier.
    Subclass = 99,
}

impl SupervisorAttr {
    /// Returns the raw CIP attribute identifier.
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self as u16
    }
}

impl From<SupervisorAttr> for u16 {
    fn from(attr: SupervisorAttr) -> Self {
        attr.as_u16()
    }
}

define_u8_bitflags! {
    /// S-Device Supervisor Common Exception Detail Byte 0 bitflags (CIP Vol. 1 §5A-35.3.9 Table 5A-35.5).
    pub struct CommonException0 {
        /// Bit `0` (`0x01`): internal diagnostic check failed.
        const DIAGNOSTIC = 0x01;
        /// Bit `1` (`0x02`): microprocessor fault detected.
        const MICROPROCESSOR = 0x02;
        /// Bit `2` (`0x04`): program EPROM/flash integrity fault.
        const EPROM = 0x04;
        /// Bit `3` (`0x08`): non-volatile EEPROM read or write failure.
        const EEPROM = 0x08;
        /// Bit `4` (`0x10`): RAM integrity test failure.
        const RAM = 0x10;
        /// Bit `6` (`0x40`): real-time execution deadline or clock fault.
        const REAL_TIME = 0x40;
    }
}

define_u8_bitflags! {
    /// S-Device Supervisor Common Exception Detail Byte 1 bitflags (CIP Vol. 1 §5A-35.3.9 Table 5A-35.5).
    pub struct CommonException1 {
        /// Bit `0` (`0x01`): power supply over-current condition.
        const PS_OVERCURRENT = 0x01;
        /// Bit `2` (`0x04`): internal power supply output voltage out of range.
        const PS_OUTPUT_VOLTAGE = 0x04;
        /// Bit `3` (`0x08`): external power supply input voltage out of range.
        const PS_INPUT_VOLTAGE = 0x08;
        /// Bit `4` (`0x10`): scheduled device maintenance is due.
        const MAINT_DUE = 0x10;
        /// Bit `5` (`0x20`): non-specific condition requiring manufacturer service.
        const NOTIFY_MFG = 0x20;
        /// Bit `6` (`0x40`): unexpected device reset occurred.
        const RESET = 0x40;
    }
}

/// S-Analog Sensor (`0x31`) object-specific service codes (CIP Vol. 1 §5A-36.5 Table 5A-36.7).
#[non_exhaustive]
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SensorService {
    /// `Zero_Adjust` (`0x4B`): adjusts sensor zero offset with an optional reference value.
    ZeroAdjust = 0x4B,
    /// `Gain_Adjust` (`0x4C`): adjusts sensor gain against a required reference value.
    GainAdjust = 0x4C,
}

impl SensorService {
    /// Returns the raw CIP service code.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a raw CIP service code for S-Analog Sensor (`0x31`).
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0x4B => Some(Self::ZeroAdjust),
            0x4C => Some(Self::GainAdjust),
            _ => None,
        }
    }
}

impl From<SensorService> for u8 {
    fn from(svc: SensorService) -> Self {
        svc.as_u8()
    }
}

impl TryFrom<u8> for SensorService {
    type Error = CipError;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(CipError::ServiceNotSupported)
    }
}

/// S-Analog Sensor (`0x31`) standard instance attribute IDs (CIP Vol. 1 §5A-36.2 Table 5A-36.2 & §5A-36.8.1).
#[non_exhaustive]
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SensorAttr {
    /// Attribute `1` (`Number of Attributes`): count of implemented sensor instance attributes.
    NumAttributes = 1,
    /// Attribute `2` (`Attribute List`): list of supported sensor instance attribute IDs.
    AttributeList = 2,
    /// Attribute `3` (`Data_Type`, `USINT`): numeric format (`0xC3` `INT` or `0xCA` `REAL`).
    DataType = 3,
    /// Attribute `4` (`Data_Units`, `ENGUNIT`/`UINT`): CIP engineering unit code for `Value`.
    DataUnits = 4,
    /// Attribute `5` (`Reading_Valid`, `BOOL`): indicates whether `Value` is currently valid.
    ReadingValid = 5,
    /// Attribute `6` (`Value`, `INT`/`REAL`): live sensor measurement encoded per `Data_Type`.
    Value = 6,
    /// Attribute `7` (`Status`, `BYTE`): active high/low alarm and warning bitmask.
    Status = 7,
    /// Attribute `8` (`Alarm_Enable`, `BOOL`): enables or disables sensor trip alarms.
    AlarmEnable = 8,
    /// Attribute `9` (`Warning_Enable`, `BOOL`): enables or disables sensor trip warnings.
    WarningEnable = 9,
    /// Attribute `10` (`Full_Scale`): calibrated full-scale range of the sensor.
    FullScale = 10,
    /// Attribute `11` (`Offset_A_Data_Type`): CIP data type of `Offset_A`.
    OffsetADataType = 11,
    /// Attribute `12` (`Offset_A`): primary zero-point calibration offset.
    OffsetA = 12,
    /// Attribute `13` (`Gain_Data_Type`): CIP data type of `Gain`.
    GainDataType = 13,
    /// Attribute `14` (`Gain`): multiplicative calibration gain factor.
    Gain = 14,
    /// Attribute `15` (`Unity_Gain_Reference`): raw count representing unity gain (`1.0`).
    UnityGainRef = 15,
    /// Attribute `16` (`Offset_B`): secondary post-gain calibration offset.
    OffsetB = 16,
    /// Attribute `17` (`Alarm_Trip_Point_High`): upper threshold triggering a high alarm.
    AlarmTripHigh = 17,
    /// Attribute `18` (`Alarm_Trip_Point_Low`): lower threshold triggering a low alarm.
    AlarmTripLow = 18,
    /// Attribute `19` (`Alarm_Hysteresis`): deadband required to clear an active alarm.
    AlarmHysteresis = 19,
    /// Attribute `20` (`Alarm_Settling_Time`): debounce duration before asserting an alarm.
    AlarmSettlingTime = 20,
    /// Attribute `21` (`Warning_Trip_Point_High`): upper threshold triggering a high warning.
    WarningTripHigh = 21,
    /// Attribute `22` (`Warning_Trip_Point_Low`): lower threshold triggering a low warning.
    WarningTripLow = 22,
    /// Attribute `23` (`Warning_Hysteresis`): deadband required to clear an active warning.
    WarningHysteresis = 23,
    /// Attribute `24` (`Warning_Settling_Time`): debounce duration before asserting a warning.
    WarningSettlingTime = 24,
    /// Attribute `25` (`Safe_State`, `USINT`): output behavior selected during a fault.
    SafeState = 25,
    /// Attribute `26` (`Safe_Value`): substituted reading when `Safe_State` is `UseSafeValue`.
    SafeValue = 26,
    /// Attribute `27` (`Autozero_Enable`, `BOOL`): enables automatic zero-drift correction.
    AutozeroEnable = 27,
    /// Attribute `28` (`Autozero_Status`): status of the active or last autozero cycle.
    AutozeroStatus = 28,
    /// Attribute `29` (`Autorange_Enable`, `BOOL`): enables automatic range switching.
    AutorangeEnable = 29,
    /// Attribute `30` (`Range_Multiplier`): active range scaling multiplier.
    RangeMultiplier = 30,
    /// Attribute `31` (`Averaging_Time`): smoothing window duration applied to readings.
    AveragingTime = 31,
    /// Attribute `32` (`Overrange`): indicates reading exceeds the upper measurable limit.
    Overrange = 32,
    /// Attribute `33` (`Underrange`): indicates reading falls below the lower measurable limit.
    Underrange = 33,
    /// Attribute `34` (`Produce_Trigger_Delta`): minimum change triggering COS production.
    ProduceTriggerDelta = 34,
    /// Attribute `35` (`Active_Gas_Calibration_Instance`, `UINT`): selected `0x34` instance (`0` = none).
    CalibrationInstance = 35,
    /// Attribute `36` (`Produce_Trigger_Delta_Type`): selects absolute or percentage COS delta.
    ProduceTriggerDeltaType = 36,
    /// Attribute `37` (`Value_Descriptor`): describes the physical measurement semantics of `Value`.
    ValueDescriptor = 37,
    /// Attribute `95` (`Flow_Totalizer`): cumulative totalized mass flow (`FlowDiagnostics` subclass).
    FlowTotalizer = 95,
    /// Attribute `96` (`Flow_Hours`): cumulative hours with active gas flow (`FlowDiagnostics` subclass).
    FlowHours = 96,
    /// Attribute `99` (`Subclass`, `UINT`): sensor subclass ID (`1` = `FlowDiagnostics` on instance `1`).
    Subclass = 99,
}

impl SensorAttr {
    /// Returns the raw CIP attribute identifier.
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self as u16
    }
}

impl From<SensorAttr> for u16 {
    fn from(attr: SensorAttr) -> Self {
        attr.as_u16()
    }
}

define_u8_bitflags! {
    /// S-Analog Sensor (`0x31/<inst>/7`) Status bitflags (CIP Vol. 1 §5A-36.3.4 Table 5A-36.3).
    pub struct SensorStatus {
        /// Bit `0` (`0x01`): sensor reading exceeds the high alarm trip point.
        const HIGH_ALARM = 0x01;
        /// Bit `1` (`0x02`): sensor reading falls below the low alarm trip point.
        const LOW_ALARM = 0x02;
        /// Bit `2` (`0x04`): sensor reading exceeds the high warning trip point.
        const HIGH_WARNING = 0x04;
        /// Bit `3` (`0x08`): sensor reading falls below the low warning trip point.
        const LOW_WARNING = 0x08;
    }
}

/// S-Analog Sensor (`0x31/<inst>/25`) Safe State values (CIP Vol. 1 §5A-36.3.6 Table 5A-36.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum SensorSafeState {
    /// Report zero (`0`) while in safe state.
    #[default]
    Zero = 0,
    /// Report full scale (`1`) while in safe state.
    FullScale = 1,
    /// Hold the last valid reading (`2`) while in safe state.
    HoldLastValue = 2,
    /// Report the configured `Safe_Value` attribute (`3`).
    UseSafeValue = 3,
    /// Continue reporting live sensor readings (`4`).
    ContinueSensing = 4,
}

impl SensorSafeState {
    /// Returns the raw `USINT` safe state value.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a raw `USINT` safe state value (`0..=4`).
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Zero),
            1 => Some(Self::FullScale),
            2 => Some(Self::HoldLastValue),
            3 => Some(Self::UseSafeValue),
            4 => Some(Self::ContinueSensing),
            _ => None,
        }
    }
}

impl From<SensorSafeState> for u8 {
    fn from(state: SensorSafeState) -> Self {
        state.as_u8()
    }
}

impl TryFrom<u8> for SensorSafeState {
    type Error = CipError;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(CipError::InvalidAttributeValue)
    }
}

/// S-Analog Sensor (`0x31/<inst>/99`) Subclass values (CIP Vol. 1 §5A-36.2 Table 5A-36.2).
#[non_exhaustive]
#[repr(u16)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum SensorSubclass {
    /// No sensor subclass extensions (`0`).
    #[default]
    None = 0,
    /// Flow Diagnostics subclass (`1`), adding flow totalizer and flow hours attributes.
    FlowDiagnostics = 1,
}

impl SensorSubclass {
    /// Returns the raw `UINT` subclass code.
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self as u16
    }

    /// Decodes a raw `UINT` subclass code.
    #[must_use]
    pub const fn from_u16(raw: u16) -> Option<Self> {
        match raw {
            0 => Some(Self::None),
            1 => Some(Self::FlowDiagnostics),
            _ => None,
        }
    }
}

impl From<SensorSubclass> for u16 {
    fn from(subclass: SensorSubclass) -> Self {
        subclass.as_u16()
    }
}

impl TryFrom<u16> for SensorSubclass {
    type Error = CipError;

    fn try_from(raw: u16) -> Result<Self, Self::Error> {
        Self::from_u16(raw).ok_or(CipError::InvalidAttributeValue)
    }
}

/// S-Analog Actuator (`0x32`) standard instance attribute IDs (CIP Vol. 1 §5A-37.2 Table 5A-37.2).
#[non_exhaustive]
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ActuatorAttr {
    /// Attribute `1` (`Number of Attributes`): count of implemented actuator instance attributes.
    NumAttributes = 1,
    /// Attribute `2` (`Attribute List`): list of supported actuator instance attribute IDs.
    AttributeList = 2,
    /// Attribute `3` (`Data_Type`, `USINT`): numeric format (`0xC3` `INT` or `0xCA` `REAL`).
    DataType = 3,
    /// Attribute `4` (`Data_Units`, `ENGUNIT`/`UINT`): CIP engineering unit code for `Value`.
    DataUnits = 4,
    /// Attribute `5` (`Override`, `USINT`): manual valve override mode (`0..=4`).
    Override = 5,
    /// Attribute `6` (`Value`, `INT`/`REAL`): commanded or measured actuator position per `Data_Type`.
    Value = 6,
    /// Attribute `7` (`Status`, `BYTE`): active high/low alarm and warning bitmask.
    Status = 7,
    /// Attribute `8` (`Alarm_Enable`, `BOOL`): enables or disables actuator trip alarms.
    AlarmEnable = 8,
    /// Attribute `9` (`Warning_Enable`, `BOOL`): enables or disables actuator trip warnings.
    WarningEnable = 9,
    /// Attribute `10` (`Offset`): zero-point calibration offset for actuator position.
    Offset = 10,
    /// Attribute `11` (`Bias`): constant additive bias applied to actuator output.
    Bias = 11,
    /// Attribute `12` (`Gain_Data_Type`): CIP data type of `Gain`.
    GainDataType = 12,
    /// Attribute `13` (`Gain`): multiplicative calibration gain factor.
    Gain = 13,
    /// Attribute `14` (`Unity_Gain_Reference`): raw count representing unity gain (`1.0`).
    UnityGainRef = 14,
    /// Attribute `15` (`Alarm_Trip_Point_High`): upper threshold triggering a high alarm.
    AlarmTripHigh = 15,
    /// Attribute `16` (`Alarm_Trip_Point_Low`): lower threshold triggering a low alarm.
    AlarmTripLow = 16,
    /// Attribute `17` (`Alarm_Hysteresis`): deadband required to clear an active alarm.
    AlarmHysteresis = 17,
    /// Attribute `18` (`Warning_Trip_Point_High`): upper threshold triggering a high warning.
    WarningTripHigh = 18,
    /// Attribute `19` (`Warning_Trip_Point_Low`): lower threshold triggering a low warning.
    WarningTripLow = 19,
    /// Attribute `20` (`Warning_Hysteresis`): deadband required to clear an active warning.
    WarningHysteresis = 20,
    /// Attribute `21` (`Safe_State`, `USINT`): actuator action selected during a fault (`0..=3`).
    SafeState = 21,
    /// Attribute `22` (`Safe_Value`): actuator position driven when `Safe_State` is `UseSafeValue`.
    SafeValue = 22,
    /// Attribute `99` (`Subclass`, `UINT`): optional actuator subclass identifier.
    Subclass = 99,
}

impl ActuatorAttr {
    /// Returns the raw CIP attribute identifier.
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self as u16
    }
}

impl From<ActuatorAttr> for u16 {
    fn from(attr: ActuatorAttr) -> Self {
        attr.as_u16()
    }
}

define_u8_bitflags! {
    /// S-Analog Actuator (`0x32/<inst>/7`) Status bitflags (CIP Vol. 1 §5A-37.2.2.3 Table 5A-37.3).
    pub struct ActuatorStatus {
        /// Bit `0` (`0x01`): actuator value exceeds the high alarm trip point.
        const HIGH_ALARM = 0x01;
        /// Bit `1` (`0x02`): actuator value falls below the low alarm trip point.
        const LOW_ALARM = 0x02;
        /// Bit `2` (`0x04`): actuator value exceeds the high warning trip point.
        const HIGH_WARNING = 0x04;
        /// Bit `3` (`0x08`): actuator value falls below the low warning trip point.
        const LOW_WARNING = 0x08;
    }
}

/// S-Analog Actuator (`0x32/<inst>/21`) Safe State values (CIP Vol. 1 §5A-37.2.2.7 Table 5A-37.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ActuatorSafeState {
    /// Drive actuator to zero / valve closed (`0`).
    #[default]
    Zero = 0,
    /// Drive actuator to maximum / valve fully open (`1`).
    Maximum = 1,
    /// Hold the last commanded actuator position (`2`).
    HoldLastValue = 2,
    /// Drive actuator to the configured `Safe_Value` attribute (`3`).
    UseSafeValue = 3,
}

impl ActuatorSafeState {
    /// Returns the raw `USINT` safe state value.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a raw `USINT` safe state value (`0..=3`).
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Zero),
            1 => Some(Self::Maximum),
            2 => Some(Self::HoldLastValue),
            3 => Some(Self::UseSafeValue),
            _ => None,
        }
    }
}

impl From<ActuatorSafeState> for u8 {
    fn from(state: ActuatorSafeState) -> Self {
        state.as_u8()
    }
}

impl TryFrom<u8> for ActuatorSafeState {
    type Error = CipError;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(CipError::InvalidAttributeValue)
    }
}

/// S-Single-Stage Controller (`0x33`) standard instance attribute IDs (CIP Vol. 1 §5A-38.2 Table 5A-38.2).
#[non_exhaustive]
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ControllerAttr {
    /// Attribute `1` (`Number of Attributes`): count of implemented controller instance attributes.
    NumAttributes = 1,
    /// Attribute `2` (`Attribute List`): list of supported controller instance attribute IDs.
    AttributeList = 2,
    /// Attribute `3` (`Data_Type`, `USINT`): numeric format (`0xC3` `INT` or `0xCA` `REAL`).
    DataType = 3,
    /// Attribute `4` (`Data_Units`, `ENGUNIT`/`UINT`): CIP engineering unit code for setpoint and PV.
    DataUnits = 4,
    /// Attribute `5` (`Control_Mode`, `USINT`): controller operating mode (`0..=4`).
    ControlMode = 5,
    /// Attribute `6` (`Setpoint`, `INT`/`REAL`): commanded flow setpoint encoded per `Data_Type`.
    Setpoint = 6,
    /// Attribute `7` (`Process_Variable`, `INT`/`REAL`): measured process variable readback.
    ProcessVariable = 7,
    /// Attribute `8` (`Control_Variable_Data_Type`, `USINT`): numeric format of `Control_Variable`.
    CvDataType = 8,
    /// Attribute `9` (`Control_Variable`): controller output driving the actuator.
    ControlVariable = 9,
    /// Attribute `10` (`Status`, `BYTE`): active controller alarm and warning bitmask.
    Status = 10,
    /// Attribute `11` (`Alarm_Enable`, `BOOL`): enables or disables setpoint-tracking alarms.
    AlarmEnable = 11,
    /// Attribute `12` (`Warning_Enable`, `BOOL`): enables or disables setpoint-tracking warnings.
    WarningEnable = 12,
    /// Attribute `13` (`Alarm_Settling_Time`): settling window before asserting a tracking alarm.
    AlarmSettlingTime = 13,
    /// Attribute `14` (`Alarm_Error_Band`): maximum PV-to-setpoint error before alarming.
    AlarmErrorBand = 14,
    /// Attribute `15` (`Warning_Settling_Time`): settling window before asserting a tracking warning.
    WarningSettlingTime = 15,
    /// Attribute `16` (`Warning_Error_Band`): maximum PV-to-setpoint error before warning.
    WarningErrorBand = 16,
    /// Attribute `17` (`Safe_State`, `USINT`): controller action selected during a fault (`0..=3`).
    SafeState = 17,
    /// Attribute `18` (`Safe_Value`): setpoint applied when `Safe_State` is `UseSafeValue`.
    SafeValue = 18,
    /// Attribute `19` (`Ramp_Rate`): slew-rate limit applied to setpoint transitions.
    RampRate = 19,
    /// Attribute `99` (`Subclass`, `UINT`): optional controller subclass identifier.
    Subclass = 99,
}

impl ControllerAttr {
    /// Returns the raw CIP attribute identifier.
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self as u16
    }
}

impl From<ControllerAttr> for u16 {
    fn from(attr: ControllerAttr) -> Self {
        attr.as_u16()
    }
}

define_u8_bitflags! {
    /// S-Single-Stage Controller (`0x33/<inst>/10`) Status bitflags (CIP Vol. 1 §5A-38.3.4 Table 5A-38.3).
    pub struct ControllerStatus {
        /// Bit `0` (`0x01`): setpoint-tracking alarm exception is active.
        const ALARM_EXCEPTION = 0x01;
        /// Bit `1` (`0x02`): setpoint-tracking warning exception is active.
        const WARNING_EXCEPTION = 0x02;
    }
}

/// S-Single-Stage Controller (`0x33/<inst>/5`) Control Mode values (CIP Vol. 1 §5A-38.3.5 Table 5A-38.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ControllerControlMode {
    /// Normal closed-loop control tracking `Setpoint` (`0`).
    #[default]
    Normal = 0,
    /// Force controller output to zero (`1`).
    Zero = 1,
    /// Force controller output to full scale (`2`).
    Full = 2,
    /// Freeze controller output at its current value (`3`).
    Hold = 3,
    /// Apply the controller's configured `Safe_State` action (`4`).
    SafeState = 4,
}

impl ControllerControlMode {
    /// Returns the raw `USINT` control mode value.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a raw `USINT` control mode value (`0..=4`).
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Normal),
            1 => Some(Self::Zero),
            2 => Some(Self::Full),
            3 => Some(Self::Hold),
            4 => Some(Self::SafeState),
            _ => None,
        }
    }
}

impl From<ControllerControlMode> for u8 {
    fn from(mode: ControllerControlMode) -> Self {
        mode.as_u8()
    }
}

impl TryFrom<u8> for ControllerControlMode {
    type Error = CipError;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(CipError::InvalidAttributeValue)
    }
}

/// S-Single-Stage Controller (`0x33/<inst>/17`) Safe State values (CIP Vol. 1 §5A-38.3.6 Table 5A-38.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ControllerSafeState {
    /// Drive controller target to zero (`0`).
    #[default]
    Zero = 0,
    /// Drive controller target to full scale (`1`).
    FullScale = 1,
    /// Hold the last active setpoint (`2`).
    HoldLastValue = 2,
    /// Apply the configured `Safe_Value` attribute (`3`).
    UseSafeValue = 3,
}

impl ControllerSafeState {
    /// Returns the raw `USINT` safe state value.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a raw `USINT` safe state value (`0..=3`).
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Zero),
            1 => Some(Self::FullScale),
            2 => Some(Self::HoldLastValue),
            3 => Some(Self::UseSafeValue),
            _ => None,
        }
    }
}

impl From<ControllerSafeState> for u8 {
    fn from(state: ControllerSafeState) -> Self {
        state.as_u8()
    }
}

impl TryFrom<u8> for ControllerSafeState {
    type Error = CipError;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(CipError::InvalidAttributeValue)
    }
}

/// S-Gas Calibration (`0x34`) class-level service codes (CIP Vol. 1 §5A-39.5 Table 5A-39.4).
#[non_exhaustive]
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GasCalService {
    /// `Get_All_Instances` (`0x4B`): lists `[count: UINT]` plus 6-byte `(instance, gas_std, sensor)` entries.
    GetAllInstances = 0x4B,
}

impl GasCalService {
    /// Returns the raw CIP service code.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

impl From<GasCalService> for u8 {
    fn from(svc: GasCalService) -> Self {
        svc.as_u8()
    }
}

/// S-Gas Calibration (`0x34`) standard instance attribute IDs (CIP Vol. 1 §5A-39.2 Table 5A-39.2 & §5A-39.7.1).
#[non_exhaustive]
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GasCalAttr {
    /// Attribute `1` (`Number of Attributes`): count of implemented calibration instance attributes.
    NumAttributes = 1,
    /// Attribute `2` (`Attribute List`): list of supported calibration instance attribute IDs.
    AttributeList = 2,
    /// Attribute `3` (`Gas_Standard_Number`, `UINT`): SEMI E52 standard gas code.
    GasStdNumber = 3,
    /// Attribute `4` (`Valid_Sensor_Instance`, `UINT`): S-Analog Sensor instance calibrated by this slot.
    ValidSensorInstance = 4,
    /// Attribute `5` (`Gas_Symbol`, `SHORT_STRING`): chemical formula or gas symbol (e.g. `"N2"`).
    GasSymbol = 5,
    /// Attribute `6` (`Full_Scale`, `REAL` + `ENGUNIT`): 6-byte full-scale magnitude and unit code.
    FullScale = 6,
    /// Attribute `7` (`Additional_Scaler`, `REAL`): user-writable gas scaling factor.
    AdditionalScaler = 7,
    /// Attribute `8` (`Calibration_Date`, `UINT`): factory calibration date code.
    CalibrationDate = 8,
    /// Attribute `9` (`Calibration_Gas_Number`, `UINT`): surrogate gas ID used during calibration.
    CalibrationGasNumber = 9,
    /// Attribute `10` (`Gas_Correction_Factor`, `REAL`): relative gas conversion factor.
    GasCorrectionFactor = 10,
    /// Attribute `95` (`Calibration_Pressure`, `REAL`): reference pressure (`StdTp` subclass).
    CalibrationPressure = 95,
    /// Attribute `96` (`Calibration_Temperature`, `REAL`): reference temperature (`StdTp` subclass).
    CalibrationTemperature = 96,
    /// Attribute `99` (`Subclass`, `UINT`): calibration subclass (`1` = `StdTp`).
    Subclass = 99,
}

impl GasCalAttr {
    /// Returns the raw CIP attribute identifier.
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self as u16
    }
}

impl From<GasCalAttr> for u16 {
    fn from(attr: GasCalAttr) -> Self {
        attr.as_u16()
    }
}

/// S-Gas Calibration (`0x34/<inst>/99`) Subclass values (CIP Vol. 1 §5A-39.2 Table 5A-39.2).
#[non_exhaustive]
#[repr(u16)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum GasCalSubclass {
    /// No gas calibration subclass extensions (`0`).
    #[default]
    None = 0,
    /// Standard Temperature and Pressure subclass (`1`), enabling attributes `95` and `96`.
    StdTp = 1,
}

impl GasCalSubclass {
    /// Returns the raw `UINT` subclass code.
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self as u16
    }

    /// Decodes a raw `UINT` subclass code.
    #[must_use]
    pub const fn from_u16(raw: u16) -> Option<Self> {
        match raw {
            0 => Some(Self::None),
            1 => Some(Self::StdTp),
            _ => None,
        }
    }
}

impl From<GasCalSubclass> for u16 {
    fn from(subclass: GasCalSubclass) -> Self {
        subclass.as_u16()
    }
}

impl TryFrom<u16> for GasCalSubclass {
    type Error = CipError;

    fn try_from(raw: u16) -> Result<Self, Self::Error> {
        Self::from_u16(raw).ok_or(CipError::InvalidAttributeValue)
    }
}

/// Encoded byte length of `0x34/<inst>/6` (`Full_Scale`, `REAL` + `ENGUNIT`).
pub const SEMI_GAS_CAL_FULL_SCALE_BYTES: usize = 6;
/// Encoded byte length of each entry in `0x34/0/0x4B` (`Get_All_Instances`).
pub const SEMI_GAS_CAL_LIST_ENTRY_BYTES: usize = 6;

/// Standard CIP Engineering Unit high-byte (MSB) groups used by S-series objects (CIP Vol. 1 Appendix D §D-1.2).
#[non_exhaustive]
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EngineeringUnitGroup {
    /// General dimensionless, count, and ratio units (`0x10xx`).
    General = 0x10,
    /// Time duration units (`0x11xx`).
    Time = 0x11,
    /// Temperature units (`0x12xx`).
    Temperature = 0x12,
    /// Pressure units (`0x13xx`).
    Pressure = 0x13,
    /// Volumetric and mass flow units (`0x14xx`).
    Flow = 0x14,
    /// Electrical current units (`0x1Cxx`).
    Current = 0x1C,
    /// Electrical voltage units (`0x2Dxx`).
    Voltage = 0x2D,
}

impl EngineeringUnitGroup {
    /// Returns the raw CIP engineering unit group MSB byte.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes the high byte of a CIP `ENGUNIT` code into a known group.
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0x10 => Some(Self::General),
            0x11 => Some(Self::Time),
            0x12 => Some(Self::Temperature),
            0x13 => Some(Self::Pressure),
            0x14 => Some(Self::Flow),
            0x1C => Some(Self::Current),
            0x2D => Some(Self::Voltage),
            _ => None,
        }
    }
}

impl From<EngineeringUnitGroup> for u8 {
    fn from(group: EngineeringUnitGroup) -> Self {
        group.as_u8()
    }
}

impl TryFrom<u8> for EngineeringUnitGroup {
    type Error = CipError;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_u8(raw).ok_or(CipError::InvalidAttributeValue)
    }
}

/// Number of S-Analog Sensor (`0x31`) instances for MFC (`1`, CIP Vol. 1 §6-29).
pub const MFC_SENSOR_INSTANCES: u16 = 1;
/// Number of S-Analog Sensor (`0x31`) instances for EMFC (`3`, CIP Vol. 1 §6-39).
pub const EMFC_SENSOR_INSTANCES: u16 = 3;

pub mod sensor_instance {
    //! S-Analog Sensor (`0x31`) instance IDs (CIP Vol. 1 §6-29, §6-39).
    //!
    //! Canonical 1-based S-Analog Sensor (`0x31`) instance numbers for MFC and EMFC channels.

    /// Mass-flow sensor instance (`1`, mandatory on MFC and EMFC).
    pub const MASSFLOW: u16 = 1;
    /// Upstream gas pressure sensor instance (`2`, EMFC only).
    pub const PRESSURE: u16 = 2;
    /// Upstream gas temperature sensor instance (`3`, EMFC only).
    pub const TEMPERATURE: u16 = 3;
}

pub mod class_id {
    //! CIP Semiconductor object class IDs (CIP Vol. 1 §5A-35..§5A-39).
    //!
    //! Raw `u16` class IDs corresponding to [`SemiClassId`].

    use super::SemiClassId;

    /// S-Device Supervisor class ID (`0x30`).
    pub const SUPERVISOR: u16 = SemiClassId::Supervisor.as_u16();
    /// S-Analog Sensor class ID (`0x31`).
    pub const SENSOR: u16 = SemiClassId::Sensor.as_u16();
    /// S-Analog Actuator class ID (`0x32`).
    pub const ACTUATOR: u16 = SemiClassId::Actuator.as_u16();
    /// S-Single-Stage Controller class ID (`0x33`).
    pub const CONTROLLER: u16 = SemiClassId::Controller.as_u16();
    /// S-Gas Calibration class ID (`0x34`).
    pub const GAS_CALIBRATION: u16 = SemiClassId::GasCalibration.as_u16();
}

pub mod s_service {
    //! S-series explicit service codes.
    //!
    //! Raw `u8` explicit service codes for S-series classes `0x30`, `0x31`, and `0x34`.

    use super::{GasCalService, SensorService, SupervisorService};

    /// S-Device Supervisor `Reset` service (`0x05`).
    pub const SUPERVISOR_RESET: u8 = SupervisorService::Reset.as_u8();
    /// S-Device Supervisor `Start` service (`0x06`).
    pub const SUPERVISOR_START: u8 = SupervisorService::Start.as_u8();
    /// S-Device Supervisor `Stop` service (`0x07`).
    pub const SUPERVISOR_STOP: u8 = SupervisorService::Stop.as_u8();
    /// S-Device Supervisor `Abort` service (`0x4B`).
    pub const SUPERVISOR_ABORT: u8 = SupervisorService::Abort.as_u8();
    /// S-Device Supervisor `Recover` service (`0x4C`).
    pub const SUPERVISOR_RECOVER: u8 = SupervisorService::Recover.as_u8();
    /// S-Device Supervisor `Perform_Diagnostics` service (`0x4E`).
    pub const SUPERVISOR_PERFORM_DIAGNOSTICS: u8 = SupervisorService::PerformDiagnostics.as_u8();

    /// S-Analog Sensor `Zero_Adjust` service (`0x4B`).
    pub const SENSOR_ZERO_ADJUST: u8 = SensorService::ZeroAdjust.as_u8();
    /// S-Analog Sensor `Gain_Adjust` service (`0x4C`).
    pub const SENSOR_GAIN_ADJUST: u8 = SensorService::GainAdjust.as_u8();

    /// S-Gas Calibration class `Get_All_Instances` service (`0x4B`).
    pub const GAS_CAL_GET_ALL_INSTANCES: u8 = GasCalService::GetAllInstances.as_u8();
}

pub mod attr {
    //! S-series object class revisions and attribute IDs (CIP Vol. 1 §5A-35..§5A-39).
    //!
    //! Class revision constants and per-class instance attribute ID submodules.

    /// S-Device Supervisor (`0x30`) class revision (`2`).
    pub const SUPERVISOR_CLASS_REVISION: u16 = super::SEMI_SUP_CLASS_REVISION;
    /// Default class revision (`1`) for S-series classes `0x31..=0x34`.
    pub const DEFAULT_CLASS_REVISION: u16 = super::SEMI_DEFAULT_CLASS_REVISION;
    /// CIP Assembly (`0x04`) revision from CIP Vol. 1 Ed. 3.37 Table 5A-5.3.
    pub const ASSEMBLY_CLASS_REVISION: u16 = devicenet_core::classes::ASSEMBLY.revision;
    /// Shared `Subclass` attribute ID (`99`) across S-series objects.
    pub const SUBCLASS: u16 = super::SEMI_ATTR_SUBCLASS;

    pub mod supervisor {
        //! S-Device Supervisor (`0x30`) instance attribute IDs (CIP Vol. 1 §5A-35.2).

        use super::super::SupervisorAttr;

        /// `Device_Status` attribute ID (`11`).
        pub const DEVICE_STATUS: u16 = SupervisorAttr::DeviceStatus.as_u16();
        /// `Exception_Status` attribute ID (`12`).
        pub const EXCEPTION_STATUS: u16 = SupervisorAttr::ExceptionStatus.as_u16();
        /// `Exception_Detail_Alarm` attribute ID (`13`).
        pub const EXCEPTION_DETAIL_ALARM: u16 = SupervisorAttr::ExceptionDetailAlarm.as_u16();
        /// `Exception_Detail_Warning` attribute ID (`14`).
        pub const EXCEPTION_DETAIL_WARNING: u16 = SupervisorAttr::ExceptionDetailWarning.as_u16();
        /// `Alarm_Enable` attribute ID (`15`).
        pub const ALARM_ENABLE: u16 = SupervisorAttr::AlarmEnable.as_u16();
        /// `Warning_Enable` attribute ID (`16`).
        pub const WARNING_ENABLE: u16 = SupervisorAttr::WarningEnable.as_u16();
    }

    pub mod sensor {
        //! S-Analog Sensor (`0x31`) instance attribute IDs (CIP Vol. 1 §5A-36.2).

        use super::super::SensorAttr;

        /// `Data_Type` attribute ID (`3`).
        pub const DATA_TYPE: u16 = SensorAttr::DataType.as_u16();
        /// `Data_Units` attribute ID (`4`).
        pub const DATA_UNITS: u16 = SensorAttr::DataUnits.as_u16();
        /// `Reading_Valid` attribute ID (`5`).
        pub const READING_VALID: u16 = SensorAttr::ReadingValid.as_u16();
        /// `Value` attribute ID (`6`).
        pub const VALUE: u16 = SensorAttr::Value.as_u16();
        /// `Status` attribute ID (`7`).
        pub const STATUS: u16 = SensorAttr::Status.as_u16();
        /// `Alarm_Enable` attribute ID (`8`).
        pub const ALARM_ENABLE: u16 = SensorAttr::AlarmEnable.as_u16();
        /// `Warning_Enable` attribute ID (`9`).
        pub const WARNING_ENABLE: u16 = SensorAttr::WarningEnable.as_u16();
        /// `Safe_State` attribute ID (`25`).
        pub const SAFE_STATE: u16 = SensorAttr::SafeState.as_u16();
        /// `Active_Gas_Calibration_Instance` attribute ID (`35`).
        pub const ACTIVE_GAS_CAL_INSTANCE: u16 = SensorAttr::CalibrationInstance.as_u16();
        /// `Subclass` attribute ID (`99`).
        pub const SUBCLASS: u16 = SensorAttr::Subclass.as_u16();
    }

    pub mod actuator {
        //! S-Analog Actuator (`0x32`) instance attribute IDs (CIP Vol. 1 §5A-37.2 Table 5A-37.2).

        use super::super::ActuatorAttr;

        /// `Data_Type` attribute ID (`3`).
        pub const DATA_TYPE: u16 = ActuatorAttr::DataType.as_u16();
        /// `Data_Units` attribute ID (`4`).
        pub const DATA_UNITS: u16 = ActuatorAttr::DataUnits.as_u16();
        /// `Override` attribute ID (`5`).
        pub const OVERRIDE: u16 = ActuatorAttr::Override.as_u16();
        /// `Value` attribute ID (`6`).
        pub const VALUE: u16 = ActuatorAttr::Value.as_u16();
        /// `Status` attribute ID (`7`).
        pub const STATUS: u16 = ActuatorAttr::Status.as_u16();
        /// `Alarm_Enable` attribute ID (`8`).
        pub const ALARM_ENABLE: u16 = ActuatorAttr::AlarmEnable.as_u16();
        /// `Warning_Enable` attribute ID (`9`).
        pub const WARNING_ENABLE: u16 = ActuatorAttr::WarningEnable.as_u16();
        /// `Safe_State` attribute ID (`21`).
        pub const SAFE_STATE: u16 = ActuatorAttr::SafeState.as_u16();
    }

    pub mod controller {
        //! S-Single-Stage Controller (`0x33`) instance attribute IDs (CIP Vol. 1 §5A-38.2 Table 5A-38.2).

        use super::super::ControllerAttr;

        /// `Data_Type` attribute ID (`3`).
        pub const DATA_TYPE: u16 = ControllerAttr::DataType.as_u16();
        /// `Data_Units` attribute ID (`4`).
        pub const DATA_UNITS: u16 = ControllerAttr::DataUnits.as_u16();
        /// `Control_Mode` attribute ID (`5`).
        pub const CONTROL_MODE: u16 = ControllerAttr::ControlMode.as_u16();
        /// `Setpoint` attribute ID (`6`).
        pub const SETPOINT: u16 = ControllerAttr::Setpoint.as_u16();
        /// `Process_Variable` attribute ID (`7`).
        pub const PROCESS_VARIABLE: u16 = ControllerAttr::ProcessVariable.as_u16();
        /// `Control_Variable_Data_Type` attribute ID (`8`).
        pub const CV_DATA_TYPE: u16 = ControllerAttr::CvDataType.as_u16();
        /// `Control_Variable` attribute ID (`9`).
        pub const CONTROL_VARIABLE: u16 = ControllerAttr::ControlVariable.as_u16();
        /// `Status` attribute ID (`10`).
        pub const STATUS: u16 = ControllerAttr::Status.as_u16();
        /// `Alarm_Enable` attribute ID (`11`).
        pub const ALARM_ENABLE: u16 = ControllerAttr::AlarmEnable.as_u16();
        /// `Warning_Enable` attribute ID (`12`).
        pub const WARNING_ENABLE: u16 = ControllerAttr::WarningEnable.as_u16();
        /// `Safe_State` attribute ID (`17`).
        pub const SAFE_STATE: u16 = ControllerAttr::SafeState.as_u16();
    }

    pub mod gas_calibration {
        //! S-Gas Calibration (`0x34`) instance attribute IDs (CIP Vol. 1 §5A-39.2).

        use super::super::GasCalAttr;

        /// `Gas_Standard_Number` attribute ID (`3`).
        pub const GAS_STD_NUMBER: u16 = GasCalAttr::GasStdNumber.as_u16();
        /// `Valid_Sensor_Instance` attribute ID (`4`).
        pub const VALID_SENSOR_INSTANCE: u16 = GasCalAttr::ValidSensorInstance.as_u16();
        /// `Gas_Symbol` attribute ID (`5`).
        pub const GAS_SYMBOL: u16 = GasCalAttr::GasSymbol.as_u16();
        /// `Full_Scale` attribute ID (`6`).
        pub const FULL_SCALE: u16 = GasCalAttr::FullScale.as_u16();
        /// `Additional_Scaler` attribute ID (`7`).
        pub const ADDITIONAL_SCALER: u16 = GasCalAttr::AdditionalScaler.as_u16();
        /// `Calibration_Date` attribute ID (`8`).
        pub const CALIBRATION_DATE: u16 = GasCalAttr::CalibrationDate.as_u16();
        /// `Calibration_Gas_Number` attribute ID (`9`).
        pub const CALIBRATION_GAS_NUMBER: u16 = GasCalAttr::CalibrationGasNumber.as_u16();
        /// `Gas_Correction_Factor` attribute ID (`10`).
        pub const GAS_CORRECTION_FACTOR: u16 = GasCalAttr::GasCorrectionFactor.as_u16();
        /// `Calibration_Pressure` attribute ID (`95`).
        pub const CALIBRATION_PRESSURE: u16 = GasCalAttr::CalibrationPressure.as_u16();
        /// `Calibration_Temperature` attribute ID (`96`).
        pub const CALIBRATION_TEMPERATURE: u16 = GasCalAttr::CalibrationTemperature.as_u16();
        /// `Subclass` attribute ID (`99`).
        pub const SUBCLASS: u16 = GasCalAttr::Subclass.as_u16();
    }
}

pub mod assembly {
    //! Semiconductor Flow Controller Assembly (`0x04`) instance IDs & sizes (CIP Vol. 1 §6-29, §6-39).
    //!
    //! Standard MFC/EMFC Assembly (`0x04`) instance numbers and fixed payload lengths in bytes.

    /// Input Assembly `2`: `INT` Exception Status + Flow (`3` bytes).
    pub const INPUT_2: u16 = 2;
    /// Input Assembly `6`: `INT` Extended (Status, Flow, Setpoint, Override, Valve; `8` bytes).
    pub const INPUT_6: u16 = 6;
    /// Input Assembly `14`: `REAL` Exception Status + Flow (`5` bytes).
    pub const INPUT_14: u16 = 14;
    /// Input Assembly `18`: `REAL` Extended (Status, Flow, Setpoint, Override, Valve; `14` bytes).
    pub const INPUT_18: u16 = 18;
    /// EMFC Input Assembly `21`: `INT` Status, Flow, Pressure, and Temperature (`7` bytes).
    pub const INPUT_21: u16 = 21;
    /// EMFC Input Assembly `23`: `REAL` Status, Flow, Pressure, and Temperature (`13` bytes).
    pub const INPUT_23: u16 = 23;
    /// Output Assembly `7`: `INT` Setpoint (`2` bytes).
    pub const OUTPUT_7: u16 = 7;
    /// Output Assembly `8`: `INT` Valve Override + Setpoint (`3` bytes).
    pub const OUTPUT_8: u16 = 8;
    /// Output Assembly `19`: `REAL` Setpoint (`4` bytes).
    pub const OUTPUT_19: u16 = 19;
    /// Output Assembly `20`: `REAL` Valve Override + Setpoint (`5` bytes).
    pub const OUTPUT_20: u16 = 20;

    pub(crate) const LEN_INPUT_1: u8 = 2;
    pub(crate) const LEN_INPUT_2: u8 = 3;
    pub(crate) const LEN_INPUT_3: u8 = 5;
    pub(crate) const LEN_INPUT_4: u8 = 5;
    pub(crate) const LEN_INPUT_5: u8 = 7;
    pub(crate) const LEN_INPUT_6: u8 = 8;
    pub(crate) const LEN_OUTPUT_7: u8 = 2;
    pub(crate) const LEN_OUTPUT_8: u8 = 3;
    pub(crate) const LEN_INPUT_9: u8 = 1;
    pub(crate) const LEN_INPUT_10: u8 = 8;
    pub(crate) const LEN_INPUT_11: u8 = 8;
    pub(crate) const LEN_INPUT_12: u8 = 15;
    pub(crate) const LEN_INPUT_13: u8 = 4;
    pub(crate) const LEN_INPUT_14: u8 = 5;
    pub(crate) const LEN_INPUT_15: u8 = 9;
    pub(crate) const LEN_INPUT_16: u8 = 9;
    pub(crate) const LEN_INPUT_17: u8 = 13;
    pub(crate) const LEN_INPUT_18: u8 = 14;
    pub(crate) const LEN_OUTPUT_19: u8 = 4;
    pub(crate) const LEN_OUTPUT_20: u8 = 5;
    pub(crate) const LEN_INPUT_21: u8 = 7;
    pub(crate) const LEN_INPUT_22: u8 = 9;
    pub(crate) const LEN_INPUT_23: u8 = 13;
    pub(crate) const LEN_INPUT_24: u8 = 17;
    pub(crate) const LEN_INPUT_25: u8 = 17;

    /// Byte width of Input Assembly `1`: `INT` Flow (`2` bytes).
    pub const SIZE_INPUT_1: usize = LEN_INPUT_1 as usize;
    /// Byte width of Input Assembly `2`: `INT` Status + Flow (`3` bytes).
    pub const SIZE_INPUT_2: usize = LEN_INPUT_2 as usize;
    /// Byte width of Input Assembly `3`: `INT` Status + Flow + Valve (`5` bytes).
    pub const SIZE_INPUT_3: usize = LEN_INPUT_3 as usize;
    /// Byte width of Input Assembly `4`: `INT` Status + Flow + Setpoint (`5` bytes).
    pub const SIZE_INPUT_4: usize = LEN_INPUT_4 as usize;
    /// Byte width of Input Assembly `5`: `INT` Status + Flow + Setpoint + Valve (`7` bytes).
    pub const SIZE_INPUT_5: usize = LEN_INPUT_5 as usize;
    /// Byte width of Input Assembly `6`: `INT` Extended (`8` bytes).
    pub const SIZE_INPUT_6: usize = LEN_INPUT_6 as usize;
    /// Byte width of Output Assembly `7`: `INT` Setpoint (`2` bytes).
    pub const SIZE_OUTPUT_7: usize = LEN_OUTPUT_7 as usize;
    /// Byte width of Output Assembly `8`: `INT` Override + Setpoint (`3` bytes).
    pub const SIZE_OUTPUT_8: usize = LEN_OUTPUT_8 as usize;
    /// Byte width of Input Assembly `9`: Exception Status (`1` byte).
    pub const SIZE_INPUT_9: usize = LEN_INPUT_9 as usize;
    /// Byte width of MFC Input Assembly `10`: Exception Status + Alarm Detail (`8` bytes).
    pub const SIZE_INPUT_10: usize = LEN_INPUT_10 as usize;
    /// Byte width of MFC Input Assembly `11`: Exception Status + Warning Detail (`8` bytes).
    pub const SIZE_INPUT_11: usize = LEN_INPUT_11 as usize;
    /// Byte width of MFC Input Assembly `12`: Exception Status + Alarm & Warning Details (`15` bytes).
    pub const SIZE_INPUT_12: usize = LEN_INPUT_12 as usize;
    /// Byte width of Input Assembly `13`: `REAL` Flow (`4` bytes).
    pub const SIZE_INPUT_13: usize = LEN_INPUT_13 as usize;
    /// Byte width of Input Assembly `14`: `REAL` Status + Flow (`5` bytes).
    pub const SIZE_INPUT_14: usize = LEN_INPUT_14 as usize;
    /// Byte width of Input Assembly `15`: `REAL` Status + Flow + Valve (`9` bytes).
    pub const SIZE_INPUT_15: usize = LEN_INPUT_15 as usize;
    /// Byte width of Input Assembly `16`: `REAL` Status + Flow + Setpoint (`9` bytes).
    pub const SIZE_INPUT_16: usize = LEN_INPUT_16 as usize;
    /// Byte width of Input Assembly `17`: `REAL` Status + Flow + Setpoint + Valve (`13` bytes).
    pub const SIZE_INPUT_17: usize = LEN_INPUT_17 as usize;
    /// Byte width of Input Assembly `18`: `REAL` Extended (`14` bytes).
    pub const SIZE_INPUT_18: usize = LEN_INPUT_18 as usize;
    /// Byte width of Output Assembly `19`: `REAL` Setpoint (`4` bytes).
    pub const SIZE_OUTPUT_19: usize = LEN_OUTPUT_19 as usize;
    /// Byte width of Output Assembly `20`: `REAL` Override + Setpoint (`5` bytes).
    pub const SIZE_OUTPUT_20: usize = LEN_OUTPUT_20 as usize;
    /// Byte width of EMFC Input Assembly `21`: `INT` Status, Flow, Pressure, Temperature (`7` bytes).
    pub const SIZE_INPUT_21: usize = LEN_INPUT_21 as usize;
    /// Byte width of EMFC Input Assembly `22`: `INT` Status, Flow, Valve, Pressure, Temperature (`9` bytes).
    pub const SIZE_INPUT_22: usize = LEN_INPUT_22 as usize;
    /// Byte width of EMFC Input Assembly `23`: `REAL` Status, Flow, Pressure, Temperature (`13` bytes).
    pub const SIZE_INPUT_23: usize = LEN_INPUT_23 as usize;
    /// Byte width of EMFC Input Assembly `24`: `REAL` Status, Flow, Valve, Pressure, Temperature (`17` bytes).
    pub const SIZE_INPUT_24: usize = LEN_INPUT_24 as usize;
    /// Byte width of EMFC Input Assembly `25`: Exception Status + Alarm & Warning Details (`17` bytes).
    pub const SIZE_INPUT_25: usize = LEN_INPUT_25 as usize;

    /// Byte width of default Poll input Assembly `2` as `u16`.
    pub const SIZE_INPUT_2_U16: u16 = LEN_INPUT_2 as u16;
    /// Byte width of default Poll output Assembly `7` as `u16`.
    pub const SIZE_OUTPUT_7_U16: u16 = LEN_OUTPUT_7 as u16;

    /// Returns the canonical byte width of any standard MFC/EMFC Assembly (`1..=25`) as `u8`.
    ///
    /// References CIP Vol. 1 Ed. 3.37 §6-29 Table 6-29.7 and §6-39 Table 6-39.7.
    #[must_use]
    pub const fn standard_size_u8(instance: u16) -> Option<u8> {
        match instance {
            1 => Some(LEN_INPUT_1),
            2 => Some(LEN_INPUT_2),
            3 => Some(LEN_INPUT_3),
            4 => Some(LEN_INPUT_4),
            5 => Some(LEN_INPUT_5),
            6 => Some(LEN_INPUT_6),
            7 => Some(LEN_OUTPUT_7),
            8 => Some(LEN_OUTPUT_8),
            9 => Some(LEN_INPUT_9),
            10 => Some(LEN_INPUT_10),
            11 => Some(LEN_INPUT_11),
            12 => Some(LEN_INPUT_12),
            13 => Some(LEN_INPUT_13),
            14 => Some(LEN_INPUT_14),
            15 => Some(LEN_INPUT_15),
            16 => Some(LEN_INPUT_16),
            17 => Some(LEN_INPUT_17),
            18 => Some(LEN_INPUT_18),
            19 => Some(LEN_OUTPUT_19),
            20 => Some(LEN_OUTPUT_20),
            21 => Some(LEN_INPUT_21),
            22 => Some(LEN_INPUT_22),
            23 => Some(LEN_INPUT_23),
            24 => Some(LEN_INPUT_24),
            25 => Some(LEN_INPUT_25),
            _ => None,
        }
    }

    /// Returns the canonical byte width of any standard MFC/EMFC Assembly (`1..=25`).
    #[must_use]
    pub const fn standard_size(instance: u16) -> Option<usize> {
        match standard_size_u8(instance) {
            Some(len) => Some(len as usize),
            None => None,
        }
    }
}

pub mod limits {
    //! Miscellaneous S-series protocol limits and defaults.
    //!
    //! Wire type codes, size limits, and validation bounds shared across S-series handlers.

    use super::SEMI_DIAG_TEST_MFG_MIN;

    /// CIP elementary data type code for `INT` (`0xC3`, signed 16-bit integer).
    pub const DATA_TYPE_INT: u8 = 0xC3;
    /// CIP elementary data type code for `REAL` (`0xCA`, IEEE-754 single-precision float).
    pub const DATA_TYPE_REAL: u8 = 0xCA;
    /// Standard cubic centimeters per minute (CIP Vol. 1 Appendix D §D-2.7).
    pub const SCCM: u16 = 0x1400;
    /// Standard liters per minute (CIP Vol. 1 Appendix D §D-2.7).
    pub const SLM: u16 = 0x1401;
    /// Default `Full_Scale` engineering units: CIP Vol. 1 Appendix D §D-2.7 Flow group (`0x14`),
    /// code `0x1401` (`SLM`, standard liters/min).
    pub const GAS_FULL_SCALE_DEFAULT_UNITS: u16 = SLM;
    /// Default `Calibration_Pressure` for S-Gas Calibration (`0x34`) `StdTp` subclass (`101.32` kPa, CIP Vol. 1 Table 5A-39.6).
    pub const GAS_CAL_DEFAULT_PRESSURE_KPA: f32 = 101.32;
    /// Default `Calibration_Temperature` for S-Gas Calibration (`0x34`) `StdTp` subclass (`0.0` °C, CIP Vol. 1 Table 5A-39.6).
    pub const GAS_CAL_DEFAULT_TEMPERATURE_C: f32 = 0.0;
    /// Encoded byte length (`6`) of S-Gas Calibration `Full_Scale` (`REAL` + `ENGUNIT`).
    pub const GAS_FULL_SCALE_BYTES: usize = super::SEMI_GAS_CAL_FULL_SCALE_BYTES;
    /// Encoded byte length (`6`) of one S-Gas Calibration `Get_All_Instances` list entry.
    pub const GAS_LIST_ENTRY_BYTES: usize = super::SEMI_GAS_CAL_LIST_ENTRY_BYTES;
    /// Lowest disallowed `Perform_Diagnostics` (`0x4E`) test ID (`1`, inclusive).
    pub const DIAG_INVALID_ID_START: u8 = 1;
    /// Upper bound of disallowed `Perform_Diagnostics` (`0x4E`) test IDs (`128`, exclusive; `1..=63` reserved and `64..=127` undefined in profile per CIP PCTS §5.2 p. 268).
    pub const DIAG_INVALID_ID_END_EXCL: u8 = SEMI_DIAG_TEST_MFG_MIN;
    /// Maximum encoded byte length (`8`) of an EMFC `Exception_Detail` record.
    pub const EXCEPTION_DETAIL_MAX_LEN: usize = 8;
}
