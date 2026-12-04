//! Canonical CIP Semiconductor (`0x30..=0x34`) and MFC/EMFC Assembly constants and enumerations.
//!
//! References:
//! - CIP Vol. 1 Ed. 3.37 §5A-35..§5A-39 (Semiconductor S-Series Objects)
//! - CIP Vol. 1 Ed. 3.37 §6-29 (MFC `0x1A`), §6-39 (EMFC `0x27`), Appendix D (Engineering Units)

/// CIP Semiconductor S-Series Object Class IDs (CIP Vol. 1 Ed. 3.37 §5A-35..§5A-39).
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

/// Shared Subclass attribute ID (`99`) used across S-series objects (CIP Vol. 1 §5A-35..§5A-39).
pub const SEMI_ATTR_SUBCLASS: u16 = 99;
/// S-Device Supervisor (`0x30`) Class Revision (`2`, CIP Vol. 1 §5A-35.1 Table 5A-35.1).
pub const SEMI_SUP_CLASS_REVISION: u16 = 2;
/// Default S-series Class Revision for `0x31..=0x34` (`1`, CIP Vol. 1 §5A-36..§5A-39).
pub const SEMI_DEFAULT_CLASS_REVISION: u16 = 1;

/// S-Device Supervisor (`0x30`) explicit service codes (CIP Vol. 1 §5A-35.4 Table 5A-35.7 & §5A-35.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SupervisorService {
    Reset = 0x05,
    Start = 0x06,
    Stop = 0x07,
    Abort = 0x4B,
    Recover = 0x4C,
    PerformDiagnostics = 0x4E,
}

/// Standard S-Device Supervisor (`0x30`) `Perform_Diagnostics` (`0x4E`) Test ID bounds (Table 5A-35.10).
pub const SEMI_DIAG_TEST_STANDARD: u8 = 0;
pub const SEMI_DIAG_TEST_DEVICE_MIN: u8 = 64;
pub const SEMI_DIAG_TEST_DEVICE_MAX: u8 = 127;
pub const SEMI_DIAG_TEST_MFG_MIN: u8 = 128;
pub const SEMI_DIAG_TEST_MFG_MAX: u8 = 255;

/// S-Device Supervisor (`0x30`) standard instance attribute IDs (CIP Vol. 1 §5A-35.2 Table 5A-35.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SupervisorAttr {
    NumAttributes = 1,
    AttributeList = 2,
    DeviceType = 3,
    SemiStdRev = 4,
    MfgName = 5,
    MfgModelNumber = 6,
    SwRevLevel = 7,
    HwRevLevel = 8,
    MfgSerialNumber = 9,
    DeviceConfig = 10,
    DeviceStatus = 11,
    ExceptionStatus = 12,
    ExceptionDetailAlarm = 13,
    ExceptionDetailWarning = 14,
    AlarmEnable = 15,
    WarningEnable = 16,
    Time = 17,
    ClockPowerCycle = 18,
    LastMaintDate = 19,
    NextMaintDate = 20,
    MaintExpirationTimer = 21,
    MaintExpirationWarnEn = 22,
    RunHours = 23,
    Endpoint = 24,
    Recipe = 25,
    Subclass = 99,
}

/// S-Device Supervisor (`0x30/1/11`) `Device_Status` enumeration (CIP Vol. 1 §5A-35.3.6 Table 5A-35.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SupervisorDeviceStatus {
    Undefined = 0,
    SelfTesting = 1,
    Idle = 2,
    SelfTestException = 3,
    Executing = 4,
    Abort = 5,
    CriticalFault = 6,
}

/// S-Device Supervisor (`0x30/1/12`) `Exception_Status` bitmasks (CIP Vol. 1 §5A-35.3.7 Table 5A-35.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ExceptionStatusBit {
    AlarmCommon = 0x01,
    AlarmDevice = 0x02,
    AlarmMfg = 0x04,
    WarningCommon = 0x10,
    WarningDevice = 0x20,
    WarningMfg = 0x40,
    Expanded = 0x80,
}

/// S-Device Supervisor Common Exception Detail Byte 0 bitmasks (CIP Vol. 1 §5A-35.3.9 Table 5A-35.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CommonException0Bit {
    Diagnostic = 0x01,
    Microprocessor = 0x02,
    Eprom = 0x04,
    Eeprom = 0x08,
    Ram = 0x10,
    RealTime = 0x40,
}

/// S-Device Supervisor Common Exception Detail Byte 1 bitmasks (CIP Vol. 1 §5A-35.3.9 Table 5A-35.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CommonException1Bit {
    PsOvercurrent = 0x01,
    PsOutputVoltage = 0x04,
    PsInputVoltage = 0x08,
    MaintDue = 0x10,
    NotifyMfg = 0x20,
    Reset = 0x40,
}

/// S-Analog Sensor (`0x31`) object-specific service codes (CIP Vol. 1 §5A-36.5 Table 5A-36.7).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SensorService {
    ZeroAdjust = 0x4B,
    GainAdjust = 0x4C,
}

/// S-Analog Sensor (`0x31`) standard instance attribute IDs (CIP Vol. 1 §5A-36.2 Table 5A-36.2 & §5A-36.8.1).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SensorAttr {
    NumAttributes = 1,
    AttributeList = 2,
    DataType = 3,
    DataUnits = 4,
    ReadingValid = 5,
    Value = 6,
    Status = 7,
    AlarmEnable = 8,
    WarningEnable = 9,
    FullScale = 10,
    OffsetADataType = 11,
    OffsetA = 12,
    GainDataType = 13,
    Gain = 14,
    UnityGainRef = 15,
    OffsetB = 16,
    AlarmTripHigh = 17,
    AlarmTripLow = 18,
    AlarmHysteresis = 19,
    AlarmSettlingTime = 20,
    WarningTripHigh = 21,
    WarningTripLow = 22,
    WarningHysteresis = 23,
    WarningSettlingTime = 24,
    SafeState = 25,
    SafeValue = 26,
    AutozeroEnable = 27,
    AutozeroStatus = 28,
    AutorangeEnable = 29,
    RangeMultiplier = 30,
    AveragingTime = 31,
    Overrange = 32,
    Underrange = 33,
    ProduceTriggerDelta = 34,
    CalibrationInstance = 35,
    ProduceTriggerDeltaType = 36,
    ValueDescriptor = 37,
    FlowTotalizer = 95,
    FlowHours = 96,
    Subclass = 99,
}

/// S-Analog Sensor (`0x31/<inst>/7`) Status bitmasks (CIP Vol. 1 §5A-36.3.4 Table 5A-36.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SensorStatusBit {
    HighAlarm = 0x01,
    LowAlarm = 0x02,
    HighWarning = 0x04,
    LowWarning = 0x08,
}

/// S-Analog Sensor (`0x31/<inst>/25`) Safe State values (CIP Vol. 1 §5A-36.3.6 Table 5A-36.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SensorSafeState {
    Zero = 0,
    FullScale = 1,
    HoldLastValue = 2,
    UseSafeValue = 3,
    ContinueSensing = 4,
}

/// S-Analog Sensor (`0x31/<inst>/99`) Subclass values (CIP Vol. 1 §5A-36.2 Table 5A-36.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SensorSubclass {
    None = 0,
    FlowDiagnostics = 1,
}

/// S-Analog Actuator (`0x32`) standard instance attribute IDs (CIP Vol. 1 §5A-37.2 Table 5A-37.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ActuatorAttr {
    NumAttributes = 1,
    AttributeList = 2,
    DataType = 3,
    DataUnits = 4,
    Override = 5,
    Value = 6,
    Status = 7,
    AlarmEnable = 8,
    WarningEnable = 9,
    Offset = 10,
    Bias = 11,
    GainDataType = 12,
    Gain = 13,
    UnityGainRef = 14,
    AlarmTripHigh = 15,
    AlarmTripLow = 16,
    AlarmHysteresis = 17,
    WarningTripHigh = 18,
    WarningTripLow = 19,
    WarningHysteresis = 20,
    SafeState = 21,
    SafeValue = 22,
    Subclass = 99,
}

/// S-Analog Actuator (`0x32/<inst>/7`) Status bitmasks (CIP Vol. 1 §5A-37.2.2.3 Table 5A-37.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ActuatorStatusBit {
    HighAlarm = 0x01,
    LowAlarm = 0x02,
    HighWarning = 0x04,
    LowWarning = 0x08,
}

/// S-Analog Actuator (`0x32/<inst>/5`) Override values (CIP Vol. 1 §5A-37.2.2.6 Table 5A-37.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ActuatorOverride {
    Normal = 0,
    Zero = 1,
    Maximum = 2,
    Hold = 3,
    SafeState = 4,
}

/// S-Analog Actuator (`0x32/<inst>/21`) Safe State values (CIP Vol. 1 §5A-37.2.2.7 Table 5A-37.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ActuatorSafeState {
    Zero = 0,
    Maximum = 1,
    HoldLastValue = 2,
    UseSafeValue = 3,
}

/// S-Single-Stage Controller (`0x33`) standard instance attribute IDs (CIP Vol. 1 §5A-38.2 Table 5A-38.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ControllerAttr {
    NumAttributes = 1,
    AttributeList = 2,
    DataType = 3,
    DataUnits = 4,
    ControlMode = 5,
    Setpoint = 6,
    ProcessVariable = 7,
    CvDataType = 8,
    ControlVariable = 9,
    Status = 10,
    AlarmEnable = 11,
    WarningEnable = 12,
    AlarmSettlingTime = 13,
    AlarmErrorBand = 14,
    WarningSettlingTime = 15,
    WarningErrorBand = 16,
    SafeState = 17,
    SafeValue = 18,
    RampRate = 19,
    Subclass = 99,
}

/// S-Single-Stage Controller (`0x33/<inst>/10`) Status bitmasks (CIP Vol. 1 §5A-38.3.4 Table 5A-38.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ControllerStatusBit {
    AlarmException = 0x01,
    WarningException = 0x02,
}

/// S-Single-Stage Controller (`0x33/<inst>/5`) Control Mode values (CIP Vol. 1 §5A-38.3.5 Table 5A-38.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ControllerControlMode {
    Normal = 0,
    Zero = 1,
    Full = 2,
    Hold = 3,
    SafeState = 4,
}

/// S-Single-Stage Controller (`0x33/<inst>/17`) Safe State values (CIP Vol. 1 §5A-38.3.6 Table 5A-38.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ControllerSafeState {
    Zero = 0,
    FullScale = 1,
    HoldLastValue = 2,
    UseSafeValue = 3,
}

/// S-Gas Calibration (`0x34`) class-level service codes (CIP Vol. 1 §5A-39.5 Table 5A-39.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GasCalService {
    GetAllInstances = 0x4B,
}

/// S-Gas Calibration (`0x34`) standard instance attribute IDs (CIP Vol. 1 §5A-39.2 Table 5A-39.2 & §5A-39.7.1).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GasCalAttr {
    NumAttributes = 1,
    AttributeList = 2,
    GasStdNumber = 3,
    ValidSensorInstance = 4,
    GasSymbol = 5,
    FullScale = 6,
    AdditionalScaler = 7,
    CalibrationDate = 8,
    CalibrationGasNumber = 9,
    GasCorrectionFactor = 10,
    CalibrationPressure = 95,
    CalibrationTemperature = 96,
    Subclass = 99,
}

/// S-Gas Calibration (`0x34/<inst>/99`) Subclass values (CIP Vol. 1 §5A-39.2 Table 5A-39.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GasCalSubclass {
    None = 0,
    StdTp = 1,
}

/// Encoded byte length of `0x34/<inst>/6` (`Full_Scale`, `REAL` + `ENGUNIT`).
pub const SEMI_GAS_CAL_FULL_SCALE_BYTES: usize = 6;
/// Encoded byte length of each entry in `0x34/0/0x4B` (`Get_All_Instances`).
pub const SEMI_GAS_CAL_LIST_ENTRY_BYTES: usize = 6;

/// Standard CIP Engineering Unit high-byte (MSB) groups used by S-series objects (CIP Vol. 1 Appendix D §D-1.2).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EngineeringUnitGroup {
    General = 0x10,
    Time = 0x11,
    Temperature = 0x12,
    Pressure = 0x13,
    Flow = 0x14,
    Current = 0x1C,
    Voltage = 0x2D,
}

/// Number of S-Analog Sensor (`0x31`) instances for MFC (`1`) vs EMFC (`3`).
///
/// cbindgen:ignore
pub const MFC_SENSOR_INSTANCES: u16 = 1;
/// cbindgen:ignore
pub const EMFC_SENSOR_INSTANCES: u16 = 3;

/// S-Analog Sensor (`0x31`) instance IDs (CIP Vol. 1 §6-29, §6-39).
///
/// cbindgen:ignore
pub mod sensor_instance {
    pub const MASSFLOW: u16 = 1;
    pub const PRESSURE: u16 = 2;
    pub const TEMPERATURE: u16 = 3;
}

/// CIP Semiconductor object class IDs (CIP Vol. 1 §5A-35..§5A-39).
///
/// cbindgen:ignore
pub mod class_id {
    use super::SemiClassId;

    pub const SUPERVISOR: u16 = SemiClassId::Supervisor as u16;
    pub const SENSOR: u16 = SemiClassId::Sensor as u16;
    pub const ACTUATOR: u16 = SemiClassId::Actuator as u16;
    pub const CONTROLLER: u16 = SemiClassId::Controller as u16;
    pub const GAS_CALIBRATION: u16 = SemiClassId::GasCalibration as u16;
}

/// S-series explicit service codes.
///
/// cbindgen:ignore
pub mod s_service {
    use super::{GasCalService, SensorService, SupervisorService};

    pub const SUPERVISOR_RESET: u8 = SupervisorService::Reset as u8;
    pub const SUPERVISOR_START: u8 = SupervisorService::Start as u8;
    pub const SUPERVISOR_STOP: u8 = SupervisorService::Stop as u8;
    pub const SUPERVISOR_ABORT: u8 = SupervisorService::Abort as u8;
    pub const SUPERVISOR_RECOVER: u8 = SupervisorService::Recover as u8;
    pub const SUPERVISOR_PERFORM_DIAGNOSTICS: u8 = SupervisorService::PerformDiagnostics as u8;

    pub const SENSOR_ZERO_ADJUST: u8 = SensorService::ZeroAdjust as u8;
    pub const SENSOR_GAIN_ADJUST: u8 = SensorService::GainAdjust as u8;

    pub const GAS_CAL_GET_ALL_INSTANCES: u8 = GasCalService::GetAllInstances as u8;
}

/// S-series object class revisions and attribute IDs (CIP Vol. 1 §5A-35..§5A-39).
///
/// cbindgen:ignore
pub mod attr {
    pub const SUPERVISOR_CLASS_REVISION: u16 = super::SEMI_SUP_CLASS_REVISION;
    pub const DEFAULT_CLASS_REVISION: u16 = super::SEMI_DEFAULT_CLASS_REVISION;
    pub const ASSEMBLY_CLASS_REVISION: u16 = 2;
    pub const SUBCLASS: u16 = super::SEMI_ATTR_SUBCLASS;

    /// S-Device Supervisor (`0x30`) instance attributes.
    pub mod supervisor {
        use super::super::SupervisorAttr;

        pub const DEVICE_STATUS: u16 = SupervisorAttr::DeviceStatus as u16;
        pub const EXCEPTION_STATUS: u16 = SupervisorAttr::ExceptionStatus as u16;
        pub const EXCEPTION_DETAIL_ALARM: u16 = SupervisorAttr::ExceptionDetailAlarm as u16;
        pub const EXCEPTION_DETAIL_WARNING: u16 = SupervisorAttr::ExceptionDetailWarning as u16;
        pub const ALARM_ENABLE: u16 = SupervisorAttr::AlarmEnable as u16;
        pub const WARNING_ENABLE: u16 = SupervisorAttr::WarningEnable as u16;
    }

    /// S-Analog Sensor (`0x31`) instance attributes.
    pub mod sensor {
        use super::super::SensorAttr;

        pub const DATA_TYPE: u16 = SensorAttr::DataType as u16;
        pub const DATA_UNITS: u16 = SensorAttr::DataUnits as u16;
        pub const READING_VALID: u16 = SensorAttr::ReadingValid as u16;
        pub const VALUE: u16 = SensorAttr::Value as u16;
        pub const STATUS: u16 = SensorAttr::Status as u16;
        pub const ACTIVE_GAS_CAL_INSTANCE: u16 = SensorAttr::CalibrationInstance as u16;
        pub const SUBCLASS: u16 = SensorAttr::Subclass as u16;
    }

    /// S-Analog Actuator (`0x32`) instance attributes (CIP Vol. 1 §5A-37.2 Table 5A-37.2).
    pub mod actuator {
        use super::super::ActuatorAttr;

        pub const DATA_TYPE: u16 = ActuatorAttr::DataType as u16;
        pub const DATA_UNITS: u16 = ActuatorAttr::DataUnits as u16;
        pub const OVERRIDE: u16 = ActuatorAttr::Override as u16;
        pub const VALUE: u16 = ActuatorAttr::Value as u16;
        pub const STATUS: u16 = ActuatorAttr::Status as u16;
        pub const ALARM_ENABLE: u16 = ActuatorAttr::AlarmEnable as u16;
        pub const WARNING_ENABLE: u16 = ActuatorAttr::WarningEnable as u16;
        pub const SAFE_STATE: u16 = ActuatorAttr::SafeState as u16;
    }

    /// S-Single-Stage Controller (`0x33`) instance attributes (CIP Vol. 1 §5A-38.2 Table 5A-38.2).
    pub mod controller {
        use super::super::ControllerAttr;

        pub const DATA_TYPE: u16 = ControllerAttr::DataType as u16;
        pub const DATA_UNITS: u16 = ControllerAttr::DataUnits as u16;
        pub const CONTROL_MODE: u16 = ControllerAttr::ControlMode as u16;
        pub const SETPOINT: u16 = ControllerAttr::Setpoint as u16;
        pub const PROCESS_VARIABLE: u16 = ControllerAttr::ProcessVariable as u16;
        pub const CV_DATA_TYPE: u16 = ControllerAttr::CvDataType as u16;
        pub const CONTROL_VARIABLE: u16 = ControllerAttr::ControlVariable as u16;
        pub const STATUS: u16 = ControllerAttr::Status as u16;
    }

    /// S-Gas Calibration (`0x34`) instance attributes.
    pub mod gas_calibration {
        use super::super::GasCalAttr;

        pub const GAS_STD_NUMBER: u16 = GasCalAttr::GasStdNumber as u16;
        pub const VALID_SENSOR_INSTANCE: u16 = GasCalAttr::ValidSensorInstance as u16;
        pub const GAS_SYMBOL: u16 = GasCalAttr::GasSymbol as u16;
        pub const FULL_SCALE: u16 = GasCalAttr::FullScale as u16;
        pub const ADDITIONAL_SCALER: u16 = GasCalAttr::AdditionalScaler as u16;
        pub const CALIBRATION_DATE: u16 = GasCalAttr::CalibrationDate as u16;
        pub const CALIBRATION_GAS_NUMBER: u16 = GasCalAttr::CalibrationGasNumber as u16;
        pub const GAS_CORRECTION_FACTOR: u16 = GasCalAttr::GasCorrectionFactor as u16;
        pub const CALIBRATION_PRESSURE: u16 = GasCalAttr::CalibrationPressure as u16;
        pub const CALIBRATION_TEMPERATURE: u16 = GasCalAttr::CalibrationTemperature as u16;
        pub const SUBCLASS: u16 = GasCalAttr::Subclass as u16;
    }
}

/// Semiconductor Flow Controller Assembly (`0x04`) instance IDs & sizes (CIP Vol. 1 §6-29, §6-39).
///
/// cbindgen:ignore
pub mod assembly {
    pub const INPUT_2: u16 = 2;
    pub const INPUT_6: u16 = 6;
    pub const INPUT_14: u16 = 14;
    pub const INPUT_18: u16 = 18;
    pub const INPUT_21: u16 = 21;
    pub const INPUT_23: u16 = 23;
    pub const OUTPUT_7: u16 = 7;
    pub const OUTPUT_8: u16 = 8;
    pub const OUTPUT_19: u16 = 19;
    pub const OUTPUT_20: u16 = 20;

    pub const SIZE_INPUT_1: usize = 2;
    pub const SIZE_INPUT_2: usize = 3;
    pub const SIZE_INPUT_3: usize = 5;
    pub const SIZE_INPUT_4: usize = 5;
    pub const SIZE_INPUT_5: usize = 7;
    pub const SIZE_INPUT_6: usize = 8;
    pub const SIZE_OUTPUT_7: usize = 2;
    pub const SIZE_OUTPUT_8: usize = 3;
    pub const SIZE_INPUT_9: usize = 1;
    pub const SIZE_INPUT_10: usize = 8;
    pub const SIZE_INPUT_11: usize = 8;
    pub const SIZE_INPUT_12: usize = 15;
    pub const SIZE_INPUT_13: usize = 4;
    pub const SIZE_INPUT_14: usize = 5;
    pub const SIZE_INPUT_15: usize = 9;
    pub const SIZE_INPUT_16: usize = 9;
    pub const SIZE_INPUT_17: usize = 13;
    pub const SIZE_INPUT_18: usize = 14;
    pub const SIZE_OUTPUT_19: usize = 4;
    pub const SIZE_OUTPUT_20: usize = 5;
    pub const SIZE_INPUT_21: usize = 7;
    pub const SIZE_INPUT_22: usize = 9;
    pub const SIZE_INPUT_23: usize = 13;
    pub const SIZE_INPUT_24: usize = 17;
    pub const SIZE_INPUT_25: usize = 17;

    /// Byte width of default Poll input Assembly `2` as `u8`.
    pub const SIZE_INPUT_2_U8: u8 = 3;
    /// Byte width of default Poll output Assembly `7` as `u8`.
    pub const SIZE_OUTPUT_7_U8: u8 = 2;
}

/// Miscellaneous S-series protocol limits and defaults.
///
/// cbindgen:ignore
pub mod limits {
    use super::{ActuatorSafeState, SEMI_DIAG_TEST_MFG_MIN};

    pub const DATA_TYPE_INT: u8 = 0xC3;
    pub const DATA_TYPE_REAL: u8 = 0xCA;
    /// Default `Full_Scale` engineering units: CIP Vol. 1 Appendix D §D-1.2 Flow group (`0x14`),
    /// code `0x1401` (sccm, standard cm³/min).
    pub const GAS_FULL_SCALE_DEFAULT_UNITS: u16 = 0x1401;
    pub const GAS_FULL_SCALE_BYTES: usize = super::SEMI_GAS_CAL_FULL_SCALE_BYTES;
    pub const GAS_LIST_ENTRY_BYTES: usize = super::SEMI_GAS_CAL_LIST_ENTRY_BYTES;
    pub const DIAG_INVALID_ID_START: u8 = 1;
    pub const DIAG_INVALID_ID_END_EXCL: u8 = SEMI_DIAG_TEST_MFG_MIN;
    pub const ACTUATOR_MAX_SAFE_ACTION: u8 = ActuatorSafeState::UseSafeValue as u8;
    pub const EXCEPTION_DETAIL_MAX_LEN: usize = 8;
}
