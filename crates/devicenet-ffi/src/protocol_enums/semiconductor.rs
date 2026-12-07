//! CIP Semiconductor S-Series (`0x30..=0x34`) C-ABI protocol enums (`devicenet_semiconductor.h`).

use cip_semiconductor_objects::protocol::{
    ActuatorAttr, ActuatorSafeState, ActuatorStatus, CommonException0, CommonException1,
    ControllerAttr, ControllerControlMode, ControllerSafeState, ControllerStatus,
    EngineeringUnitGroup, GasCalAttr, GasCalService, GasCalSubclass, SEMI_ATTR_SUBCLASS,
    SEMI_DEFAULT_CLASS_REVISION, SEMI_DIAG_TEST_DEVICE_MAX, SEMI_DIAG_TEST_DEVICE_MIN,
    SEMI_DIAG_TEST_MFG_MAX, SEMI_DIAG_TEST_MFG_MIN, SEMI_DIAG_TEST_STANDARD,
    SEMI_GAS_CAL_FULL_SCALE_BYTES, SEMI_GAS_CAL_LIST_ENTRY_BYTES, SEMI_SUP_CLASS_REVISION,
    SemiClassId, SensorAttr, SensorSafeState, SensorService, SensorStatus, SensorSubclass,
    SupervisorAttr, SupervisorService,
};
use cip_semiconductor_objects::{DataType, ExceptionStatus, SupervisorState, ValveOverride};

/// Shared Subclass attribute ID (`99`) across S-series objects.
pub const C_SEMI_ATTR_SUBCLASS: u16 = 99;
/// S-Device Supervisor (`0x30`) Class Revision (`2`).
pub const C_SEMI_SUP_CLASS_REVISION: u16 = 2;
/// Default Class Revision for S-series classes `0x31..=0x34` (`1`).
pub const C_SEMI_DEFAULT_CLASS_REVISION: u16 = 1;
/// Standard `Perform_Diagnostics` (`0x4E`) test ID (`0`).
pub const C_SEMI_DIAG_TEST_STANDARD: u8 = 0;
/// Lowest device-profile `Perform_Diagnostics` test ID (`64`).
pub const C_SEMI_DIAG_TEST_DEVICE_MIN: u8 = 64;
/// Highest device-profile `Perform_Diagnostics` test ID (`127`).
pub const C_SEMI_DIAG_TEST_DEVICE_MAX: u8 = 127;
/// Lowest manufacturer-specific `Perform_Diagnostics` test ID (`128`).
pub const C_SEMI_DIAG_TEST_MFG_MIN: u8 = 128;
/// Highest manufacturer-specific `Perform_Diagnostics` test ID (`255`).
pub const C_SEMI_DIAG_TEST_MFG_MAX: u8 = 255;
/// Encoded byte length of `0x34/<inst>/6` (`Full_Scale`, `REAL` + `ENGUNIT`).
pub const C_SEMI_GAS_CAL_FULL_SCALE_BYTES: usize = 6;
/// Encoded byte length of each entry in `0x34/0/0x4B` (`Get_All_Instances`).
pub const C_SEMI_GAS_CAL_LIST_ENTRY_BYTES: usize = 6;

/// CIP Semiconductor S-Series Object Class IDs (CIP Vol. 1 §5A-35..§5A-39).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiClassIdAbi {
    /// S-Device Supervisor (`0x30`).
    Supervisor = 0x30,
    /// S-Analog Sensor (`0x31`).
    Sensor = 0x31,
    /// S-Analog Actuator (`0x32`).
    Actuator = 0x32,
    /// S-Single-Stage Controller (`0x33`).
    Controller = 0x33,
    /// S-Gas Calibration (`0x34`).
    GasCalibration = 0x34,
}

/// Semiconductor numeric `Data_Type` attribute values (`0xC3` INT, `0xCA` REAL).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiDataTypeAbi {
    /// Signed 16-bit integer (`0xC3`).
    Int = 0xC3,
    /// 32-bit IEEE 754 float (`0xCA`).
    Real = 0xCA,
}

/// S-Device Supervisor (`0x30`) explicit service codes (CIP Vol. 1 §5A-35.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiSupervisorServiceAbi {
    /// `Reset` (`0x05`).
    Reset = 0x05,
    /// `Start` (`0x06`).
    Start = 0x06,
    /// `Stop` (`0x07`).
    Stop = 0x07,
    /// `Abort` (`0x4B`).
    Abort = 0x4B,
    /// `Recover` (`0x4C`).
    Recover = 0x4C,
    /// `Perform_Diagnostics` (`0x4E`).
    PerformDiagnostics = 0x4E,
}

/// S-Device Supervisor (`0x30`) standard instance attribute IDs (CIP Vol. 1 Table 5A-35.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiSupervisorAttrAbi {
    /// `Number of Attributes` (`1`).
    NumAttributes = 1,
    /// `Attribute List` (`2`).
    AttributeList = 2,
    /// `Device_Type` (`3`).
    DeviceType = 3,
    /// `SEMI_Standard_Revision` (`4`).
    SemiStdRev = 4,
    /// `Manufacturer_Name` (`5`).
    MfgName = 5,
    /// `Manufacturer_Model_Number` (`6`).
    MfgModelNumber = 6,
    /// `Software_Revision_Level` (`7`).
    SwRevLevel = 7,
    /// `Hardware_Revision_Level` (`8`).
    HwRevLevel = 8,
    /// `Manufacturer_Serial_Number` (`9`).
    MfgSerialNumber = 9,
    /// `Device_Configuration` (`10`).
    DeviceConfig = 10,
    /// `Device_Status` (`11`).
    DeviceStatus = 11,
    /// `Exception_Status` (`12`).
    ExceptionStatus = 12,
    /// `Exception_Detail_Alarm` (`13`).
    ExceptionDetailAlarm = 13,
    /// `Exception_Detail_Warning` (`14`).
    ExceptionDetailWarning = 14,
    /// `Alarm_Enable` (`15`).
    AlarmEnable = 15,
    /// `Warning_Enable` (`16`).
    WarningEnable = 16,
    /// `Time` (`17`).
    Time = 17,
    /// `Clock_Power_Cycle` (`18`).
    ClockPowerCycle = 18,
    /// `Last_Maintenance_Date` (`19`).
    LastMaintDate = 19,
    /// `Next_Maintenance_Date` (`20`).
    NextMaintDate = 20,
    /// `Maintenance_Expiration_Timer` (`21`).
    MaintExpirationTimer = 21,
    /// `Maintenance_Expiration_Warning_Enable` (`22`).
    MaintExpirationWarnEn = 22,
    /// `Run_Hours` (`23`).
    RunHours = 23,
    /// `Endpoint` (`24`).
    Endpoint = 24,
    /// `Recipe` (`25`).
    Recipe = 25,
    /// `Subclass` (`99`).
    Subclass = 99,
}

/// S-Device Supervisor (`0x30/1/11`) `Device_Status` state values (CIP Vol. 1 Table 5A-35.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiSupervisorDeviceStatusAbi {
    /// Undefined (`0`).
    Undefined = 0,
    /// Self-Testing (`1`).
    SelfTesting = 1,
    /// Idle (`2`).
    Idle = 2,
    /// Self-Test Exception (`3`).
    SelfTestException = 3,
    /// Executing (`4`).
    Executing = 4,
    /// Abort (`5`).
    Abort = 5,
    /// Critical Fault (`6`).
    CriticalFault = 6,
}

/// S-Device Supervisor (`0x30/1/12`) `Exception_Status` summary bitflags (Table 5A-35.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiExceptionStatusBitAbi {
    /// Bit `0`: Common Exception Alarm (`0x01`).
    AlarmCommon = 0x01,
    /// Bit `1`: Device Exception Alarm (`0x02`).
    AlarmDevice = 0x02,
    /// Bit `2`: Manufacturer Alarm (`0x04`).
    AlarmMfg = 0x04,
    /// Bit `4`: Common Exception Warning (`0x10`).
    WarningCommon = 0x10,
    /// Bit `5`: Device Exception Warning (`0x20`).
    WarningDevice = 0x20,
    /// Bit `6`: Manufacturer Warning (`0x40`).
    WarningMfg = 0x40,
    /// Bit `7`: Expanded Exception Detail populated (`0x80`).
    Expanded = 0x80,
}

/// S-Device Supervisor Common Exception Detail Byte 0 bitflags (Table 5A-35.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiCommonException0BitAbi {
    /// Bit `0`: Diagnostic fault (`0x01`).
    Diagnostic = 0x01,
    /// Bit `1`: Microprocessor fault (`0x02`).
    Microprocessor = 0x02,
    /// Bit `2`: EPROM/flash integrity fault (`0x04`).
    Eprom = 0x04,
    /// Bit `3`: EEPROM fault (`0x08`).
    Eeprom = 0x08,
    /// Bit `4`: RAM integrity fault (`0x10`).
    Ram = 0x10,
    /// Bit `6`: Real-time execution fault (`0x40`).
    RealTime = 0x40,
}

/// S-Device Supervisor Common Exception Detail Byte 1 bitflags (Table 5A-35.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiCommonException1BitAbi {
    /// Bit `0`: Power supply over-current (`0x01`).
    PsOvercurrent = 0x01,
    /// Bit `2`: Power supply output voltage out of range (`0x04`).
    PsOutputVoltage = 0x04,
    /// Bit `3`: Power supply input voltage out of range (`0x08`).
    PsInputVoltage = 0x08,
    /// Bit `4`: Maintenance due (`0x10`).
    MaintDue = 0x10,
    /// Bit `5`: Notify manufacturer (`0x20`).
    NotifyMfg = 0x20,
    /// Bit `6`: Unexpected device reset (`0x40`).
    Reset = 0x40,
}

/// S-Analog Sensor (`0x31`) object-specific service codes (CIP Vol. 1 Table 5A-36.7).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiSensorServiceAbi {
    /// `Zero_Adjust` (`0x4B`).
    ZeroAdjust = 0x4B,
    /// `Gain_Adjust` (`0x4C`).
    GainAdjust = 0x4C,
}

/// S-Analog Sensor (`0x31`) standard instance attribute IDs (CIP Vol. 1 Table 5A-36.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiSensorAttrAbi {
    /// `Number of Attributes` (`1`).
    NumAttributes = 1,
    /// `Attribute List` (`2`).
    AttributeList = 2,
    /// `Data_Type` (`3`).
    DataType = 3,
    /// `Data_Units` (`4`).
    DataUnits = 4,
    /// `Reading_Valid` (`5`).
    ReadingValid = 5,
    /// `Value` (`6`).
    Value = 6,
    /// `Status` (`7`).
    Status = 7,
    /// `Alarm_Enable` (`8`).
    AlarmEnable = 8,
    /// `Warning_Enable` (`9`).
    WarningEnable = 9,
    /// `Full_Scale` (`10`).
    FullScale = 10,
    /// `Offset_A_Data_Type` (`11`).
    OffsetADataType = 11,
    /// `Offset_A` (`12`).
    OffsetA = 12,
    /// `Gain_Data_Type` (`13`).
    GainDataType = 13,
    /// `Gain` (`14`).
    Gain = 14,
    /// `Unity_Gain_Reference` (`15`).
    UnityGainRef = 15,
    /// `Offset_B` (`16`).
    OffsetB = 16,
    /// `Alarm_Trip_Point_High` (`17`).
    AlarmTripHigh = 17,
    /// `Alarm_Trip_Point_Low` (`18`).
    AlarmTripLow = 18,
    /// `Alarm_Hysteresis` (`19`).
    AlarmHysteresis = 19,
    /// `Alarm_Settling_Time` (`20`).
    AlarmSettlingTime = 20,
    /// `Warning_Trip_Point_High` (`21`).
    WarningTripHigh = 21,
    /// `Warning_Trip_Point_Low` (`22`).
    WarningTripLow = 22,
    /// `Warning_Hysteresis` (`23`).
    WarningHysteresis = 23,
    /// `Warning_Settling_Time` (`24`).
    WarningSettlingTime = 24,
    /// `Safe_State` (`25`).
    SafeState = 25,
    /// `Safe_Value` (`26`).
    SafeValue = 26,
    /// `Autozero_Enable` (`27`).
    AutozeroEnable = 27,
    /// `Autozero_Status` (`28`).
    AutozeroStatus = 28,
    /// `Autorange_Enable` (`29`).
    AutorangeEnable = 29,
    /// `Range_Multiplier` (`30`).
    RangeMultiplier = 30,
    /// `Averaging_Time` (`31`).
    AveragingTime = 31,
    /// `Overrange` (`32`).
    Overrange = 32,
    /// `Underrange` (`33`).
    Underrange = 33,
    /// `Produce_Trigger_Delta` (`34`).
    ProduceTriggerDelta = 34,
    /// `Active_Gas_Calibration_Instance` (`35`).
    CalibrationInstance = 35,
    /// `Produce_Trigger_Delta_Type` (`36`).
    ProduceTriggerDeltaType = 36,
    /// `Value_Descriptor` (`37`).
    ValueDescriptor = 37,
    /// `Flow_Totalizer` (`95`).
    FlowTotalizer = 95,
    /// `Flow_Hours` (`96`).
    FlowHours = 96,
    /// `Subclass` (`99`).
    Subclass = 99,
}

/// S-Analog Sensor (`0x31/<inst>/7`) Status bitflags (Table 5A-36.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiSensorStatusBitAbi {
    /// Bit `0`: High Alarm (`0x01`).
    HighAlarm = 0x01,
    /// Bit `1`: Low Alarm (`0x02`).
    LowAlarm = 0x02,
    /// Bit `2`: High Warning (`0x04`).
    HighWarning = 0x04,
    /// Bit `3`: Low Warning (`0x08`).
    LowWarning = 0x08,
}

/// S-Analog Sensor (`0x31/<inst>/25`) Safe State values (Table 5A-36.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiSensorSafeStateAbi {
    /// Report zero (`0`).
    Zero = 0,
    /// Report full scale (`1`).
    FullScale = 1,
    /// Hold last valid value (`2`).
    HoldLastValue = 2,
    /// Report `Safe_Value` (`3`).
    UseSafeValue = 3,
    /// Continue sensing (`4`).
    ContinueSensing = 4,
}

/// S-Analog Sensor (`0x31/<inst>/99`) Subclass values (Table 5A-36.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiSensorSubclassAbi {
    /// None (`0`).
    None = 0,
    /// Flow Diagnostics (`1`).
    FlowDiagnostics = 1,
}

/// S-Analog Actuator (`0x32`) standard instance attribute IDs (CIP Vol. 1 Table 5A-37.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiActuatorAttrAbi {
    /// `Number of Attributes` (`1`).
    NumAttributes = 1,
    /// `Attribute List` (`2`).
    AttributeList = 2,
    /// `Data_Type` (`3`).
    DataType = 3,
    /// `Data_Units` (`4`).
    DataUnits = 4,
    /// `Override` (`5`).
    Override = 5,
    /// `Value` (`6`).
    Value = 6,
    /// `Status` (`7`).
    Status = 7,
    /// `Alarm_Enable` (`8`).
    AlarmEnable = 8,
    /// `Warning_Enable` (`9`).
    WarningEnable = 9,
    /// `Offset` (`10`).
    Offset = 10,
    /// `Bias` (`11`).
    Bias = 11,
    /// `Gain_Data_Type` (`12`).
    GainDataType = 12,
    /// `Gain` (`13`).
    Gain = 13,
    /// `Unity_Gain_Reference` (`14`).
    UnityGainRef = 14,
    /// `Alarm_Trip_Point_High` (`15`).
    AlarmTripHigh = 15,
    /// `Alarm_Trip_Point_Low` (`16`).
    AlarmTripLow = 16,
    /// `Alarm_Hysteresis` (`17`).
    AlarmHysteresis = 17,
    /// `Warning_Trip_Point_High` (`18`).
    WarningTripHigh = 18,
    /// `Warning_Trip_Point_Low` (`19`).
    WarningTripLow = 19,
    /// `Warning_Hysteresis` (`20`).
    WarningHysteresis = 20,
    /// `Safe_State` (`21`).
    SafeState = 21,
    /// `Safe_Value` (`22`).
    SafeValue = 22,
    /// `Subclass` (`99`).
    Subclass = 99,
}

/// S-Analog Actuator (`0x32/<inst>/7`) Status bitflags (Table 5A-37.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiActuatorStatusBitAbi {
    /// Bit `0`: High Alarm (`0x01`).
    HighAlarm = 0x01,
    /// Bit `1`: Low Alarm (`0x02`).
    LowAlarm = 0x02,
    /// Bit `2`: High Warning (`0x04`).
    HighWarning = 0x04,
    /// Bit `3`: Low Warning (`0x08`).
    LowWarning = 0x08,
}

/// S-Analog Actuator (`0x32/<inst>/5`) Override values (Table 5A-37.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiActuatorOverrideAbi {
    /// Normal closed-loop control (`0`).
    Normal = 0,
    /// Force valve closed / zero (`1`).
    Zero = 1,
    /// Force valve fully open / maximum (`2`).
    Maximum = 2,
    /// Hold current valve position (`3`).
    Hold = 3,
    /// Drive valve to configured `Safe_State` (`4`).
    SafeState = 4,
}

/// S-Analog Actuator (`0x32/<inst>/21`) Safe State values (Table 5A-37.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiActuatorSafeStateAbi {
    /// Zero / closed (`0`).
    Zero = 0,
    /// Maximum / open (`1`).
    Maximum = 1,
    /// Hold last value (`2`).
    HoldLastValue = 2,
    /// Use `Safe_Value` (`3`).
    UseSafeValue = 3,
}

/// S-Single-Stage Controller (`0x33`) standard instance attribute IDs (CIP Vol. 1 Table 5A-38.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiControllerAttrAbi {
    /// `Number of Attributes` (`1`).
    NumAttributes = 1,
    /// `Attribute List` (`2`).
    AttributeList = 2,
    /// `Data_Type` (`3`).
    DataType = 3,
    /// `Data_Units` (`4`).
    DataUnits = 4,
    /// `Control_Mode` (`5`).
    ControlMode = 5,
    /// `Setpoint` (`6`).
    Setpoint = 6,
    /// `Process_Variable` (`7`).
    ProcessVariable = 7,
    /// `Control_Variable_Data_Type` (`8`).
    CvDataType = 8,
    /// `Control_Variable` (`9`).
    ControlVariable = 9,
    /// `Status` (`10`).
    Status = 10,
    /// `Alarm_Enable` (`11`).
    AlarmEnable = 11,
    /// `Warning_Enable` (`12`).
    WarningEnable = 12,
    /// `Alarm_Settling_Time` (`13`).
    AlarmSettlingTime = 13,
    /// `Alarm_Error_Band` (`14`).
    AlarmErrorBand = 14,
    /// `Warning_Settling_Time` (`15`).
    WarningSettlingTime = 15,
    /// `Warning_Error_Band` (`16`).
    WarningErrorBand = 16,
    /// `Safe_State` (`17`).
    SafeState = 17,
    /// `Safe_Value` (`18`).
    SafeValue = 18,
    /// `Ramp_Rate` (`19`).
    RampRate = 19,
    /// `Subclass` (`99`).
    Subclass = 99,
}

/// S-Single-Stage Controller (`0x33/<inst>/10`) Status bitflags (Table 5A-38.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiControllerStatusBitAbi {
    /// Bit `0`: Alarm exception (`0x01`).
    AlarmException = 0x01,
    /// Bit `1`: Warning exception (`0x02`).
    WarningException = 0x02,
}

/// S-Single-Stage Controller (`0x33/<inst>/5`) Control Mode values (Table 5A-38.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiControllerControlModeAbi {
    /// Normal (`0`).
    Normal = 0,
    /// Zero (`1`).
    Zero = 1,
    /// Full (`2`).
    Full = 2,
    /// Hold (`3`).
    Hold = 3,
    /// Safe State (`4`).
    SafeState = 4,
}

/// S-Single-Stage Controller (`0x33/<inst>/17`) Safe State values (Table 5A-38.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiControllerSafeStateAbi {
    /// Zero (`0`).
    Zero = 0,
    /// Full Scale (`1`).
    FullScale = 1,
    /// Hold Last Value (`2`).
    HoldLastValue = 2,
    /// Use `Safe_Value` (`3`).
    UseSafeValue = 3,
}

/// S-Gas Calibration (`0x34`) class-level service codes (CIP Vol. 1 Table 5A-39.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiGasCalServiceAbi {
    /// `Get_All_Instances` (`0x4B`).
    GetAllInstances = 0x4B,
}

/// S-Gas Calibration (`0x34`) standard instance attribute IDs (CIP Vol. 1 Table 5A-39.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiGasCalAttrAbi {
    /// `Number of Attributes` (`1`).
    NumAttributes = 1,
    /// `Attribute List` (`2`).
    AttributeList = 2,
    /// `Gas_Standard_Number` (`3`).
    GasStdNumber = 3,
    /// `Valid_Sensor_Instance` (`4`).
    ValidSensorInstance = 4,
    /// `Gas_Symbol` (`5`).
    GasSymbol = 5,
    /// `Full_Scale` (`6`).
    FullScale = 6,
    /// `Additional_Scaler` (`7`).
    AdditionalScaler = 7,
    /// `Calibration_Date` (`8`).
    CalibrationDate = 8,
    /// `Calibration_Gas_Number` (`9`).
    CalibrationGasNumber = 9,
    /// `Gas_Correction_Factor` (`10`).
    GasCorrectionFactor = 10,
    /// `Calibration_Pressure` (`95`).
    CalibrationPressure = 95,
    /// `Calibration_Temperature` (`96`).
    CalibrationTemperature = 96,
    /// `Subclass` (`99`).
    Subclass = 99,
}

/// S-Gas Calibration (`0x34/<inst>/99`) Subclass values (Table 5A-39.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiGasCalSubclassAbi {
    /// None (`0`).
    None = 0,
    /// Standard Temperature and Pressure (`1`).
    StdTp = 1,
}

/// Standard CIP Engineering Unit MSB groups (CIP Vol. 1 Appendix D §D-1.2).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemiEngineeringUnitGroupAbi {
    /// General (`0x10xx`).
    General = 0x10,
    /// Time (`0x11xx`).
    Time = 0x11,
    /// Temperature (`0x12xx`).
    Temperature = 0x12,
    /// Pressure (`0x13xx`).
    Pressure = 0x13,
    /// Flow (`0x14xx`).
    Flow = 0x14,
    /// Current (`0x1Cxx`).
    Current = 0x1C,
    /// Voltage (`0x2Dxx`).
    Voltage = 0x2D,
}

// Compile-time value parity checks against `cip-semiconductor-objects`.
const _: () = {
    assert!(C_SEMI_ATTR_SUBCLASS == SEMI_ATTR_SUBCLASS, "SUBCLASS drift");
    assert!(
        C_SEMI_SUP_CLASS_REVISION == SEMI_SUP_CLASS_REVISION,
        "SUP_CLASS_REVISION drift"
    );
    assert!(
        C_SEMI_DEFAULT_CLASS_REVISION == SEMI_DEFAULT_CLASS_REVISION,
        "DEFAULT_CLASS_REVISION drift"
    );
    assert!(
        C_SEMI_DIAG_TEST_STANDARD == SEMI_DIAG_TEST_STANDARD,
        "DIAG_TEST_STANDARD drift"
    );
    assert!(
        C_SEMI_DIAG_TEST_DEVICE_MIN == SEMI_DIAG_TEST_DEVICE_MIN,
        "DIAG_TEST_DEVICE_MIN drift"
    );
    assert!(
        C_SEMI_DIAG_TEST_DEVICE_MAX == SEMI_DIAG_TEST_DEVICE_MAX,
        "DIAG_TEST_DEVICE_MAX drift"
    );
    assert!(
        C_SEMI_DIAG_TEST_MFG_MIN == SEMI_DIAG_TEST_MFG_MIN,
        "DIAG_TEST_MFG_MIN drift"
    );
    assert!(
        C_SEMI_DIAG_TEST_MFG_MAX == SEMI_DIAG_TEST_MFG_MAX,
        "DIAG_TEST_MFG_MAX drift"
    );
    assert!(
        C_SEMI_GAS_CAL_FULL_SCALE_BYTES == SEMI_GAS_CAL_FULL_SCALE_BYTES,
        "GAS_CAL_FULL_SCALE_BYTES drift"
    );
    assert!(
        C_SEMI_GAS_CAL_LIST_ENTRY_BYTES == SEMI_GAS_CAL_LIST_ENTRY_BYTES,
        "GAS_CAL_LIST_ENTRY_BYTES drift"
    );

    assert!(
        SemiClassIdAbi::Supervisor as u16 == SemiClassId::Supervisor.as_u16(),
        "SemiClass Supervisor drift"
    );
    assert!(
        SemiClassIdAbi::GasCalibration as u16 == SemiClassId::GasCalibration.as_u16(),
        "SemiClass GasCal drift"
    );
    assert!(
        SemiDataTypeAbi::Int as u8 == DataType::Int as u8,
        "DataType Int drift"
    );
    assert!(
        SemiDataTypeAbi::Real as u8 == DataType::Real as u8,
        "DataType Real drift"
    );
    assert!(
        SemiSupervisorServiceAbi::PerformDiagnostics as u8
            == SupervisorService::PerformDiagnostics.as_u8(),
        "SupSvc PerformDiagnostics drift"
    );
    assert!(
        SemiSupervisorAttrAbi::Subclass as u16 == SupervisorAttr::Subclass.as_u16(),
        "SupAttr Subclass drift"
    );
    assert!(
        SemiSupervisorDeviceStatusAbi::CriticalFault as u8 == SupervisorState::CriticalFault as u8,
        "SupState CriticalFault drift"
    );
    assert!(
        SemiExceptionStatusBitAbi::Expanded as u8 == ExceptionStatus::EXPANDED.bits(),
        "ExceptionStatus Expanded drift"
    );
    assert!(
        SemiCommonException0BitAbi::RealTime as u8 == CommonException0::REAL_TIME.bits(),
        "CommonException0 RealTime drift"
    );
    assert!(
        SemiCommonException1BitAbi::Reset as u8 == CommonException1::RESET.bits(),
        "CommonException1 Reset drift"
    );
    assert!(
        SemiSensorServiceAbi::GainAdjust as u8 == SensorService::GainAdjust.as_u8(),
        "SensorSvc GainAdjust drift"
    );
    assert!(
        SemiSensorAttrAbi::Subclass as u16 == SensorAttr::Subclass.as_u16(),
        "SensorAttr Subclass drift"
    );
    assert!(
        SemiSensorStatusBitAbi::LowWarning as u8 == SensorStatus::LOW_WARNING.bits(),
        "SensorStatus LowWarning drift"
    );
    assert!(
        SemiSensorSafeStateAbi::ContinueSensing as u8 == SensorSafeState::ContinueSensing.as_u8(),
        "SensorSafeState ContinueSensing drift"
    );
    assert!(
        SemiSensorSubclassAbi::FlowDiagnostics as u16 == SensorSubclass::FlowDiagnostics.as_u16(),
        "SensorSubclass FlowDiagnostics drift"
    );
    assert!(
        SemiActuatorAttrAbi::Subclass as u16 == ActuatorAttr::Subclass.as_u16(),
        "ActuatorAttr Subclass drift"
    );
    assert!(
        SemiActuatorStatusBitAbi::LowWarning as u8 == ActuatorStatus::LOW_WARNING.bits(),
        "ActuatorStatus LowWarning drift"
    );
    assert!(
        SemiActuatorOverrideAbi::SafeState as u8 == ValveOverride::Safe as u8,
        "ValveOverride SafeState drift"
    );
    assert!(
        SemiActuatorSafeStateAbi::UseSafeValue as u8 == ActuatorSafeState::UseSafeValue.as_u8(),
        "ActuatorSafeState UseSafeValue drift"
    );
    assert!(
        SemiControllerAttrAbi::Subclass as u16 == ControllerAttr::Subclass.as_u16(),
        "ControllerAttr Subclass drift"
    );
    assert!(
        SemiControllerStatusBitAbi::WarningException as u8
            == ControllerStatus::WARNING_EXCEPTION.bits(),
        "ControllerStatus WarningException drift"
    );
    assert!(
        SemiControllerControlModeAbi::SafeState as u8 == ControllerControlMode::SafeState.as_u8(),
        "ControllerControlMode SafeState drift"
    );
    assert!(
        SemiControllerSafeStateAbi::UseSafeValue as u8 == ControllerSafeState::UseSafeValue.as_u8(),
        "ControllerSafeState UseSafeValue drift"
    );
    assert!(
        SemiGasCalServiceAbi::GetAllInstances as u8 == GasCalService::GetAllInstances.as_u8(),
        "GasCalSvc GetAllInstances drift"
    );
    assert!(
        SemiGasCalAttrAbi::Subclass as u16 == GasCalAttr::Subclass.as_u16(),
        "GasCalAttr Subclass drift"
    );
    assert!(
        SemiGasCalSubclassAbi::StdTp as u16 == GasCalSubclass::StdTp.as_u16(),
        "GasCalSubclass StdTp drift"
    );
    assert!(
        SemiEngineeringUnitGroupAbi::Voltage as u8 == EngineeringUnitGroup::Voltage.as_u8(),
        "EngineeringUnitGroup Voltage drift"
    );
};
