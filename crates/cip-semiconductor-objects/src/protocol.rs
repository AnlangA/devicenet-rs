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
    /// `Reset` (`0x05`): resets the supervisor to its power-up self-test or idle state.
    Reset = 0x05,
    /// `Start` (`0x06`): transitions the device from `Idle` into `Executing`.
    Start = 0x06,
    /// `Stop` (`0x07`): halts normal execution and returns from `Executing` to `Idle`.
    Stop = 0x07,
    /// `Abort` (`0x4B`): immediately aborts operation and enters the `Abort` state.
    Abort = 0x4B,
    /// `Recover` (`0x4C`): clears `Abort`, `SelfTesting`, or `SelfTestException` to `Idle`.
    Recover = 0x4C,
    /// `Perform_Diagnostics` (`0x4E`): executes the requested diagnostic test ID.
    PerformDiagnostics = 0x4E,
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

/// S-Device Supervisor (`0x30/1/11`) `Device_Status` enumeration (CIP Vol. 1 §5A-35.3.6 Table 5A-35.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SupervisorDeviceStatus {
    /// Undefined or uninitialized supervisor state (`0`).
    Undefined = 0,
    /// Power-up or diagnostic self-test in progress (`1`).
    SelfTesting = 1,
    /// Ready and idle; accepts configuration and `Start` (`2`).
    Idle = 2,
    /// Recoverable failure detected during self-test (`3`).
    SelfTestException = 3,
    /// Normal active process execution (`4`).
    Executing = 4,
    /// Operation aborted; outputs inhibited until `Recover` or `Reset` (`5`).
    Abort = 5,
    /// Unrecoverable critical fault (`6`).
    CriticalFault = 6,
}

/// S-Device Supervisor (`0x30/1/12`) `Exception_Status` bitmasks (CIP Vol. 1 §5A-35.3.7 Table 5A-35.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ExceptionStatusBit {
    /// Bit `0` (`0x01`): one or more common exception alarms are active.
    AlarmCommon = 0x01,
    /// Bit `1` (`0x02`): one or more device-profile exception alarms are active.
    AlarmDevice = 0x02,
    /// Bit `2` (`0x04`): one or more manufacturer-specific alarms are active.
    AlarmMfg = 0x04,
    /// Bit `4` (`0x10`): one or more common exception warnings are active.
    WarningCommon = 0x10,
    /// Bit `5` (`0x20`): one or more device-profile exception warnings are active.
    WarningDevice = 0x20,
    /// Bit `6` (`0x40`): one or more manufacturer-specific warnings are active.
    WarningMfg = 0x40,
    /// Bit `7` (`0x80`): expanded exception detail attributes (`13`/`14`) are populated.
    Expanded = 0x80,
}

/// S-Device Supervisor Common Exception Detail Byte 0 bitmasks (CIP Vol. 1 §5A-35.3.9 Table 5A-35.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CommonException0Bit {
    /// Bit `0` (`0x01`): internal diagnostic check failed.
    Diagnostic = 0x01,
    /// Bit `1` (`0x02`): microprocessor fault detected.
    Microprocessor = 0x02,
    /// Bit `2` (`0x04`): program EPROM/flash integrity fault.
    Eprom = 0x04,
    /// Bit `3` (`0x08`): non-volatile EEPROM read or write failure.
    Eeprom = 0x08,
    /// Bit `4` (`0x10`): RAM integrity test failure.
    Ram = 0x10,
    /// Bit `6` (`0x40`): real-time execution deadline or clock fault.
    RealTime = 0x40,
}

/// S-Device Supervisor Common Exception Detail Byte 1 bitmasks (CIP Vol. 1 §5A-35.3.9 Table 5A-35.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CommonException1Bit {
    /// Bit `0` (`0x01`): power supply over-current condition.
    PsOvercurrent = 0x01,
    /// Bit `2` (`0x04`): internal power supply output voltage out of range.
    PsOutputVoltage = 0x04,
    /// Bit `3` (`0x08`): external power supply input voltage out of range.
    PsInputVoltage = 0x08,
    /// Bit `4` (`0x10`): scheduled device maintenance is due.
    MaintDue = 0x10,
    /// Bit `5` (`0x20`): non-specific condition requiring manufacturer service.
    NotifyMfg = 0x20,
    /// Bit `6` (`0x40`): unexpected device reset occurred.
    Reset = 0x40,
}

/// S-Analog Sensor (`0x31`) object-specific service codes (CIP Vol. 1 §5A-36.5 Table 5A-36.7).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SensorService {
    /// `Zero_Adjust` (`0x4B`): adjusts sensor zero offset with an optional reference value.
    ZeroAdjust = 0x4B,
    /// `Gain_Adjust` (`0x4C`): adjusts sensor gain against a required reference value.
    GainAdjust = 0x4C,
}

/// S-Analog Sensor (`0x31`) standard instance attribute IDs (CIP Vol. 1 §5A-36.2 Table 5A-36.2 & §5A-36.8.1).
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

/// S-Analog Sensor (`0x31/<inst>/7`) Status bitmasks (CIP Vol. 1 §5A-36.3.4 Table 5A-36.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SensorStatusBit {
    /// Bit `0` (`0x01`): sensor reading exceeds the high alarm trip point.
    HighAlarm = 0x01,
    /// Bit `1` (`0x02`): sensor reading falls below the low alarm trip point.
    LowAlarm = 0x02,
    /// Bit `2` (`0x04`): sensor reading exceeds the high warning trip point.
    HighWarning = 0x04,
    /// Bit `3` (`0x08`): sensor reading falls below the low warning trip point.
    LowWarning = 0x08,
}

/// S-Analog Sensor (`0x31/<inst>/25`) Safe State values (CIP Vol. 1 §5A-36.3.6 Table 5A-36.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SensorSafeState {
    /// Report zero (`0`) while in safe state.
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

/// S-Analog Sensor (`0x31/<inst>/99`) Subclass values (CIP Vol. 1 §5A-36.2 Table 5A-36.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SensorSubclass {
    /// No sensor subclass extensions (`0`).
    None = 0,
    /// Flow Diagnostics subclass (`1`), adding flow totalizer and flow hours attributes.
    FlowDiagnostics = 1,
}

/// S-Analog Actuator (`0x32`) standard instance attribute IDs (CIP Vol. 1 §5A-37.2 Table 5A-37.2).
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

/// S-Analog Actuator (`0x32/<inst>/7`) Status bitmasks (CIP Vol. 1 §5A-37.2.2.3 Table 5A-37.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ActuatorStatusBit {
    /// Bit `0` (`0x01`): actuator value exceeds the high alarm trip point.
    HighAlarm = 0x01,
    /// Bit `1` (`0x02`): actuator value falls below the low alarm trip point.
    LowAlarm = 0x02,
    /// Bit `2` (`0x04`): actuator value exceeds the high warning trip point.
    HighWarning = 0x04,
    /// Bit `3` (`0x08`): actuator value falls below the low warning trip point.
    LowWarning = 0x08,
}

/// S-Analog Actuator (`0x32/<inst>/5`) Override values (CIP Vol. 1 §5A-37.2.2.6 Table 5A-37.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ActuatorOverride {
    /// Normal closed-loop controller operation (`0`).
    Normal = 0,
    /// Force actuator to zero / valve closed (`1`).
    Zero = 1,
    /// Force actuator to maximum / valve fully open (`2`).
    Maximum = 2,
    /// Hold the current actuator position (`3`).
    Hold = 3,
    /// Drive actuator according to the configured `Safe_State` (`4`).
    SafeState = 4,
}

/// S-Analog Actuator (`0x32/<inst>/21`) Safe State values (CIP Vol. 1 §5A-37.2.2.7 Table 5A-37.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ActuatorSafeState {
    /// Drive actuator to zero / valve closed (`0`).
    Zero = 0,
    /// Drive actuator to maximum / valve fully open (`1`).
    Maximum = 1,
    /// Hold the last commanded actuator position (`2`).
    HoldLastValue = 2,
    /// Drive actuator to the configured `Safe_Value` attribute (`3`).
    UseSafeValue = 3,
}

/// S-Single-Stage Controller (`0x33`) standard instance attribute IDs (CIP Vol. 1 §5A-38.2 Table 5A-38.2).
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

/// S-Single-Stage Controller (`0x33/<inst>/10`) Status bitmasks (CIP Vol. 1 §5A-38.3.4 Table 5A-38.3).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ControllerStatusBit {
    /// Bit `0` (`0x01`): setpoint-tracking alarm exception is active.
    AlarmException = 0x01,
    /// Bit `1` (`0x02`): setpoint-tracking warning exception is active.
    WarningException = 0x02,
}

/// S-Single-Stage Controller (`0x33/<inst>/5`) Control Mode values (CIP Vol. 1 §5A-38.3.5 Table 5A-38.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ControllerControlMode {
    /// Normal closed-loop control tracking `Setpoint` (`0`).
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

/// S-Single-Stage Controller (`0x33/<inst>/17`) Safe State values (CIP Vol. 1 §5A-38.3.6 Table 5A-38.5).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ControllerSafeState {
    /// Drive controller target to zero (`0`).
    Zero = 0,
    /// Drive controller target to full scale (`1`).
    FullScale = 1,
    /// Hold the last active setpoint (`2`).
    HoldLastValue = 2,
    /// Apply the configured `Safe_Value` attribute (`3`).
    UseSafeValue = 3,
}

/// S-Gas Calibration (`0x34`) class-level service codes (CIP Vol. 1 §5A-39.5 Table 5A-39.4).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GasCalService {
    /// `Get_All_Instances` (`0x4B`): lists `[count: UINT]` plus 6-byte `(instance, gas_std, sensor)` entries.
    GetAllInstances = 0x4B,
}

/// S-Gas Calibration (`0x34`) standard instance attribute IDs (CIP Vol. 1 §5A-39.2 Table 5A-39.2 & §5A-39.7.1).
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

/// S-Gas Calibration (`0x34/<inst>/99`) Subclass values (CIP Vol. 1 §5A-39.2 Table 5A-39.2).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GasCalSubclass {
    /// No gas calibration subclass extensions (`0`).
    None = 0,
    /// Standard Temperature and Pressure subclass (`1`), enabling attributes `95` and `96`.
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

/// Number of S-Analog Sensor (`0x31`) instances for MFC (`1`, CIP Vol. 1 §6-29).
///
/// cbindgen:ignore
pub const MFC_SENSOR_INSTANCES: u16 = 1;
/// Number of S-Analog Sensor (`0x31`) instances for EMFC (`3`, CIP Vol. 1 §6-39).
///
/// cbindgen:ignore
pub const EMFC_SENSOR_INSTANCES: u16 = 3;

pub mod sensor_instance {
    //! S-Analog Sensor (`0x31`) instance IDs (CIP Vol. 1 §6-29, §6-39).
    //!
    //! Canonical 1-based S-Analog Sensor (`0x31`) instance numbers for MFC and EMFC channels.
    //!
    //! cbindgen:ignore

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
    //!
    //! cbindgen:ignore

    use super::SemiClassId;

    /// S-Device Supervisor class ID (`0x30`).
    pub const SUPERVISOR: u16 = SemiClassId::Supervisor as u16;
    /// S-Analog Sensor class ID (`0x31`).
    pub const SENSOR: u16 = SemiClassId::Sensor as u16;
    /// S-Analog Actuator class ID (`0x32`).
    pub const ACTUATOR: u16 = SemiClassId::Actuator as u16;
    /// S-Single-Stage Controller class ID (`0x33`).
    pub const CONTROLLER: u16 = SemiClassId::Controller as u16;
    /// S-Gas Calibration class ID (`0x34`).
    pub const GAS_CALIBRATION: u16 = SemiClassId::GasCalibration as u16;
}

pub mod s_service {
    //! S-series explicit service codes.
    //!
    //! Raw `u8` explicit service codes for S-series classes `0x30`, `0x31`, and `0x34`.
    //!
    //! cbindgen:ignore

    use super::{GasCalService, SensorService, SupervisorService};

    /// S-Device Supervisor `Reset` service (`0x05`).
    pub const SUPERVISOR_RESET: u8 = SupervisorService::Reset as u8;
    /// S-Device Supervisor `Start` service (`0x06`).
    pub const SUPERVISOR_START: u8 = SupervisorService::Start as u8;
    /// S-Device Supervisor `Stop` service (`0x07`).
    pub const SUPERVISOR_STOP: u8 = SupervisorService::Stop as u8;
    /// S-Device Supervisor `Abort` service (`0x4B`).
    pub const SUPERVISOR_ABORT: u8 = SupervisorService::Abort as u8;
    /// S-Device Supervisor `Recover` service (`0x4C`).
    pub const SUPERVISOR_RECOVER: u8 = SupervisorService::Recover as u8;
    /// S-Device Supervisor `Perform_Diagnostics` service (`0x4E`).
    pub const SUPERVISOR_PERFORM_DIAGNOSTICS: u8 = SupervisorService::PerformDiagnostics as u8;

    /// S-Analog Sensor `Zero_Adjust` service (`0x4B`).
    pub const SENSOR_ZERO_ADJUST: u8 = SensorService::ZeroAdjust as u8;
    /// S-Analog Sensor `Gain_Adjust` service (`0x4C`).
    pub const SENSOR_GAIN_ADJUST: u8 = SensorService::GainAdjust as u8;

    /// S-Gas Calibration class `Get_All_Instances` service (`0x4B`).
    pub const GAS_CAL_GET_ALL_INSTANCES: u8 = GasCalService::GetAllInstances as u8;
}

pub mod attr {
    //! S-series object class revisions and attribute IDs (CIP Vol. 1 §5A-35..§5A-39).
    //!
    //! Class revision constants and per-class instance attribute ID submodules.
    //!
    //! cbindgen:ignore

    /// S-Device Supervisor (`0x30`) class revision (`2`).
    pub const SUPERVISOR_CLASS_REVISION: u16 = super::SEMI_SUP_CLASS_REVISION;
    /// Default class revision (`1`) for S-series classes `0x31..=0x34`.
    pub const DEFAULT_CLASS_REVISION: u16 = super::SEMI_DEFAULT_CLASS_REVISION;
    /// CIP Assembly (`0x04`) class revision (`2`).
    pub const ASSEMBLY_CLASS_REVISION: u16 = 2;
    /// Shared `Subclass` attribute ID (`99`) across S-series objects.
    pub const SUBCLASS: u16 = super::SEMI_ATTR_SUBCLASS;

    pub mod supervisor {
        //! S-Device Supervisor (`0x30`) instance attribute IDs (CIP Vol. 1 §5A-35.2).

        use super::super::SupervisorAttr;

        /// `Device_Status` attribute ID (`11`).
        pub const DEVICE_STATUS: u16 = SupervisorAttr::DeviceStatus as u16;
        /// `Exception_Status` attribute ID (`12`).
        pub const EXCEPTION_STATUS: u16 = SupervisorAttr::ExceptionStatus as u16;
        /// `Exception_Detail_Alarm` attribute ID (`13`).
        pub const EXCEPTION_DETAIL_ALARM: u16 = SupervisorAttr::ExceptionDetailAlarm as u16;
        /// `Exception_Detail_Warning` attribute ID (`14`).
        pub const EXCEPTION_DETAIL_WARNING: u16 = SupervisorAttr::ExceptionDetailWarning as u16;
        /// `Alarm_Enable` attribute ID (`15`).
        pub const ALARM_ENABLE: u16 = SupervisorAttr::AlarmEnable as u16;
        /// `Warning_Enable` attribute ID (`16`).
        pub const WARNING_ENABLE: u16 = SupervisorAttr::WarningEnable as u16;
    }

    pub mod sensor {
        //! S-Analog Sensor (`0x31`) instance attribute IDs (CIP Vol. 1 §5A-36.2).

        use super::super::SensorAttr;

        /// `Data_Type` attribute ID (`3`).
        pub const DATA_TYPE: u16 = SensorAttr::DataType as u16;
        /// `Data_Units` attribute ID (`4`).
        pub const DATA_UNITS: u16 = SensorAttr::DataUnits as u16;
        /// `Reading_Valid` attribute ID (`5`).
        pub const READING_VALID: u16 = SensorAttr::ReadingValid as u16;
        /// `Value` attribute ID (`6`).
        pub const VALUE: u16 = SensorAttr::Value as u16;
        /// `Status` attribute ID (`7`).
        pub const STATUS: u16 = SensorAttr::Status as u16;
        /// `Active_Gas_Calibration_Instance` attribute ID (`35`).
        pub const ACTIVE_GAS_CAL_INSTANCE: u16 = SensorAttr::CalibrationInstance as u16;
        /// `Subclass` attribute ID (`99`).
        pub const SUBCLASS: u16 = SensorAttr::Subclass as u16;
    }

    pub mod actuator {
        //! S-Analog Actuator (`0x32`) instance attribute IDs (CIP Vol. 1 §5A-37.2 Table 5A-37.2).

        use super::super::ActuatorAttr;

        /// `Data_Type` attribute ID (`3`).
        pub const DATA_TYPE: u16 = ActuatorAttr::DataType as u16;
        /// `Data_Units` attribute ID (`4`).
        pub const DATA_UNITS: u16 = ActuatorAttr::DataUnits as u16;
        /// `Override` attribute ID (`5`).
        pub const OVERRIDE: u16 = ActuatorAttr::Override as u16;
        /// `Value` attribute ID (`6`).
        pub const VALUE: u16 = ActuatorAttr::Value as u16;
        /// `Status` attribute ID (`7`).
        pub const STATUS: u16 = ActuatorAttr::Status as u16;
        /// `Alarm_Enable` attribute ID (`8`).
        pub const ALARM_ENABLE: u16 = ActuatorAttr::AlarmEnable as u16;
        /// `Warning_Enable` attribute ID (`9`).
        pub const WARNING_ENABLE: u16 = ActuatorAttr::WarningEnable as u16;
        /// `Safe_State` attribute ID (`21`).
        pub const SAFE_STATE: u16 = ActuatorAttr::SafeState as u16;
    }

    pub mod controller {
        //! S-Single-Stage Controller (`0x33`) instance attribute IDs (CIP Vol. 1 §5A-38.2 Table 5A-38.2).

        use super::super::ControllerAttr;

        /// `Data_Type` attribute ID (`3`).
        pub const DATA_TYPE: u16 = ControllerAttr::DataType as u16;
        /// `Data_Units` attribute ID (`4`).
        pub const DATA_UNITS: u16 = ControllerAttr::DataUnits as u16;
        /// `Control_Mode` attribute ID (`5`).
        pub const CONTROL_MODE: u16 = ControllerAttr::ControlMode as u16;
        /// `Setpoint` attribute ID (`6`).
        pub const SETPOINT: u16 = ControllerAttr::Setpoint as u16;
        /// `Process_Variable` attribute ID (`7`).
        pub const PROCESS_VARIABLE: u16 = ControllerAttr::ProcessVariable as u16;
        /// `Control_Variable_Data_Type` attribute ID (`8`).
        pub const CV_DATA_TYPE: u16 = ControllerAttr::CvDataType as u16;
        /// `Control_Variable` attribute ID (`9`).
        pub const CONTROL_VARIABLE: u16 = ControllerAttr::ControlVariable as u16;
        /// `Status` attribute ID (`10`).
        pub const STATUS: u16 = ControllerAttr::Status as u16;
    }

    pub mod gas_calibration {
        //! S-Gas Calibration (`0x34`) instance attribute IDs (CIP Vol. 1 §5A-39.2).

        use super::super::GasCalAttr;

        /// `Gas_Standard_Number` attribute ID (`3`).
        pub const GAS_STD_NUMBER: u16 = GasCalAttr::GasStdNumber as u16;
        /// `Valid_Sensor_Instance` attribute ID (`4`).
        pub const VALID_SENSOR_INSTANCE: u16 = GasCalAttr::ValidSensorInstance as u16;
        /// `Gas_Symbol` attribute ID (`5`).
        pub const GAS_SYMBOL: u16 = GasCalAttr::GasSymbol as u16;
        /// `Full_Scale` attribute ID (`6`).
        pub const FULL_SCALE: u16 = GasCalAttr::FullScale as u16;
        /// `Additional_Scaler` attribute ID (`7`).
        pub const ADDITIONAL_SCALER: u16 = GasCalAttr::AdditionalScaler as u16;
        /// `Calibration_Date` attribute ID (`8`).
        pub const CALIBRATION_DATE: u16 = GasCalAttr::CalibrationDate as u16;
        /// `Calibration_Gas_Number` attribute ID (`9`).
        pub const CALIBRATION_GAS_NUMBER: u16 = GasCalAttr::CalibrationGasNumber as u16;
        /// `Gas_Correction_Factor` attribute ID (`10`).
        pub const GAS_CORRECTION_FACTOR: u16 = GasCalAttr::GasCorrectionFactor as u16;
        /// `Calibration_Pressure` attribute ID (`95`).
        pub const CALIBRATION_PRESSURE: u16 = GasCalAttr::CalibrationPressure as u16;
        /// `Calibration_Temperature` attribute ID (`96`).
        pub const CALIBRATION_TEMPERATURE: u16 = GasCalAttr::CalibrationTemperature as u16;
        /// `Subclass` attribute ID (`99`).
        pub const SUBCLASS: u16 = GasCalAttr::Subclass as u16;
    }
}

pub mod assembly {
    //! Semiconductor Flow Controller Assembly (`0x04`) instance IDs & sizes (CIP Vol. 1 §6-29, §6-39).
    //!
    //! Standard MFC/EMFC Assembly (`0x04`) instance numbers and fixed payload lengths in bytes.
    //!
    //! cbindgen:ignore

    /// Input Assembly `2`: `INT` Exception Status + Flow (`3` bytes).
    pub const INPUT_2: u16 = 2;
    /// Input Assembly `6`: `INT` Extended (Status, Flow, Setpoint, Valve, Override; `8` bytes).
    pub const INPUT_6: u16 = 6;
    /// Input Assembly `14`: `REAL` Exception Status + Flow (`5` bytes).
    pub const INPUT_14: u16 = 14;
    /// Input Assembly `18`: `REAL` Extended (Status, Flow, Setpoint, Valve, Override; `14` bytes).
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

    /// Byte width of Input Assembly `1`: `INT` Flow (`2` bytes).
    pub const SIZE_INPUT_1: usize = 2;
    /// Byte width of Input Assembly `2`: `INT` Status + Flow (`3` bytes).
    pub const SIZE_INPUT_2: usize = 3;
    /// Byte width of Input Assembly `3`: `INT` Status + Flow + Valve (`5` bytes).
    pub const SIZE_INPUT_3: usize = 5;
    /// Byte width of Input Assembly `4`: `INT` Status + Flow + Setpoint (`5` bytes).
    pub const SIZE_INPUT_4: usize = 5;
    /// Byte width of Input Assembly `5`: `INT` Status + Flow + Setpoint + Valve (`7` bytes).
    pub const SIZE_INPUT_5: usize = 7;
    /// Byte width of Input Assembly `6`: `INT` Extended (`8` bytes).
    pub const SIZE_INPUT_6: usize = 8;
    /// Byte width of Output Assembly `7`: `INT` Setpoint (`2` bytes).
    pub const SIZE_OUTPUT_7: usize = 2;
    /// Byte width of Output Assembly `8`: `INT` Override + Setpoint (`3` bytes).
    pub const SIZE_OUTPUT_8: usize = 3;
    /// Byte width of Input Assembly `9`: Exception Status (`1` byte).
    pub const SIZE_INPUT_9: usize = 1;
    /// Byte width of MFC Input Assembly `10`: Exception Status + Alarm Detail (`8` bytes).
    pub const SIZE_INPUT_10: usize = 8;
    /// Byte width of MFC Input Assembly `11`: Exception Status + Warning Detail (`8` bytes).
    pub const SIZE_INPUT_11: usize = 8;
    /// Byte width of MFC Input Assembly `12`: Exception Status + Alarm & Warning Details (`15` bytes).
    pub const SIZE_INPUT_12: usize = 15;
    /// Byte width of Input Assembly `13`: `REAL` Flow (`4` bytes).
    pub const SIZE_INPUT_13: usize = 4;
    /// Byte width of Input Assembly `14`: `REAL` Status + Flow (`5` bytes).
    pub const SIZE_INPUT_14: usize = 5;
    /// Byte width of Input Assembly `15`: `REAL` Status + Flow + Valve (`9` bytes).
    pub const SIZE_INPUT_15: usize = 9;
    /// Byte width of Input Assembly `16`: `REAL` Status + Flow + Setpoint (`9` bytes).
    pub const SIZE_INPUT_16: usize = 9;
    /// Byte width of Input Assembly `17`: `REAL` Status + Flow + Setpoint + Valve (`13` bytes).
    pub const SIZE_INPUT_17: usize = 13;
    /// Byte width of Input Assembly `18`: `REAL` Extended (`14` bytes).
    pub const SIZE_INPUT_18: usize = 14;
    /// Byte width of Output Assembly `19`: `REAL` Setpoint (`4` bytes).
    pub const SIZE_OUTPUT_19: usize = 4;
    /// Byte width of Output Assembly `20`: `REAL` Override + Setpoint (`5` bytes).
    pub const SIZE_OUTPUT_20: usize = 5;
    /// Byte width of EMFC Input Assembly `21`: `INT` Status, Flow, Pressure, Temperature (`7` bytes).
    pub const SIZE_INPUT_21: usize = 7;
    /// Byte width of EMFC Input Assembly `22`: `INT` Status, Flow, Valve, Pressure, Temperature (`9` bytes).
    pub const SIZE_INPUT_22: usize = 9;
    /// Byte width of EMFC Input Assembly `23`: `REAL` Status, Flow, Pressure, Temperature (`13` bytes).
    pub const SIZE_INPUT_23: usize = 13;
    /// Byte width of EMFC Input Assembly `24`: `REAL` Status, Flow, Valve, Pressure, Temperature (`17` bytes).
    pub const SIZE_INPUT_24: usize = 17;
    /// Byte width of EMFC Input Assembly `25`: Exception Status + Alarm & Warning Details (`17` bytes).
    pub const SIZE_INPUT_25: usize = 17;

    /// Byte width of default Poll input Assembly `2` as `u8`.
    pub const SIZE_INPUT_2_U8: u8 = 3;
    /// Byte width of default Poll output Assembly `7` as `u8`.
    pub const SIZE_OUTPUT_7_U8: u8 = 2;
}

pub mod limits {
    //! Miscellaneous S-series protocol limits and defaults.
    //!
    //! Wire type codes, size limits, and validation bounds shared across S-series handlers.
    //!
    //! cbindgen:ignore

    use super::{ActuatorSafeState, SEMI_DIAG_TEST_MFG_MIN};

    /// CIP elementary data type code for `INT` (`0xC3`, signed 16-bit integer).
    pub const DATA_TYPE_INT: u8 = 0xC3;
    /// CIP elementary data type code for `REAL` (`0xCA`, IEEE-754 single-precision float).
    pub const DATA_TYPE_REAL: u8 = 0xCA;
    /// Default `Full_Scale` engineering units: CIP Vol. 1 Appendix D §D-1.2 Flow group (`0x14`),
    /// code `0x1401` (sccm, standard cm³/min).
    pub const GAS_FULL_SCALE_DEFAULT_UNITS: u16 = 0x1401;
    /// Encoded byte length (`6`) of S-Gas Calibration `Full_Scale` (`REAL` + `ENGUNIT`).
    pub const GAS_FULL_SCALE_BYTES: usize = super::SEMI_GAS_CAL_FULL_SCALE_BYTES;
    /// Encoded byte length (`6`) of one S-Gas Calibration `Get_All_Instances` list entry.
    pub const GAS_LIST_ENTRY_BYTES: usize = super::SEMI_GAS_CAL_LIST_ENTRY_BYTES;
    /// Lowest disallowed `Perform_Diagnostics` (`0x4E`) test ID (`1`, inclusive).
    pub const DIAG_INVALID_ID_START: u8 = 1;
    /// Upper bound of disallowed `Perform_Diagnostics` (`0x4E`) test IDs (`128`, exclusive).
    pub const DIAG_INVALID_ID_END_EXCL: u8 = SEMI_DIAG_TEST_MFG_MIN;
    /// Maximum valid `USINT` value (`3`) for S-Analog Actuator `Safe_State` (`0x32/1/21`).
    pub const ACTUATOR_MAX_SAFE_ACTION: u8 = ActuatorSafeState::UseSafeValue as u8;
    /// Maximum encoded byte length (`8`) of an EMFC `Exception_Detail` record.
    pub const EXCEPTION_DETAIL_MAX_LEN: usize = 8;
}
