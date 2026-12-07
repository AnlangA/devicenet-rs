//! Enhanced Mass Flow Controller (`0x27`) C-ABI protocol enums & constants (`devicenet_emfc.h`).

use cip_semiconductor_objects::ExceptionDetail;
use cip_semiconductor_objects::protocol::assembly;
use devicenet_emfc::{
    ACTUATOR_INSTANCE, CONTROLLER_INSTANCE, DEVICE_TYPE, EmfcDeviceException0,
    EmfcDeviceException1, FLOW_SENSOR_INSTANCE, PRESSURE_SENSOR_INSTANCE, SENSOR_INSTANCES,
    TEMPERATURE_SENSOR_INSTANCE,
};

/// CIP Device Type for Enhanced Mass Flow Controller (`0x27` = `39`, CIP Vol. 1 §6-39).
pub const C_EMFC_DEVICE_TYPE: u16 = 0x27;
/// Number of S-Analog Sensor (`0x31`) instances for EMFC (`3`).
pub const C_EMFC_SENSOR_COUNT: u16 = 3;

/// Reserved bit mask for EMFC Common Exception Detail byte 0 (CIP Vol. 1 Table 6-39.10).
pub const C_EMFC_EXC_COMMON_RESERVED_0: u8 = 0xA0;
/// Reserved bit mask for EMFC Common Exception Detail byte 1 (CIP Vol. 1 Table 6-39.10).
pub const C_EMFC_EXC_COMMON_RESERVED_1: u8 = 0x82;
/// Reserved bit mask for EMFC Device Exception Detail byte 0 (CIP Vol. 1 Table 6-39.10).
pub const C_EMFC_EXC_DEVICE_RESERVED_0: u8 = 0xC0;
/// Reserved bit mask for EMFC Device Exception Detail byte 1 (CIP Vol. 1 Table 6-39.10).
pub const C_EMFC_EXC_DEVICE_RESERVED_1: u8 = 0xC0;

/// Byte width of EMFC Input Assembly `1` (`2`).
pub const C_EMFC_SIZE_INPUT_1: usize = 2;
/// Byte width of EMFC Input Assembly `2` (`3`).
pub const C_EMFC_SIZE_INPUT_2: usize = 3;
/// Byte width of EMFC Input Assembly `3` (`5`).
pub const C_EMFC_SIZE_INPUT_3: usize = 5;
/// Byte width of EMFC Input Assembly `4` (`5`).
pub const C_EMFC_SIZE_INPUT_4: usize = 5;
/// Byte width of EMFC Input Assembly `5` (`7`).
pub const C_EMFC_SIZE_INPUT_5: usize = 7;
/// Byte width of EMFC Input Assembly `6` (`8`).
pub const C_EMFC_SIZE_INPUT_6: usize = 8;
/// Byte width of EMFC Output Assembly `7` (`2`).
pub const C_EMFC_SIZE_OUTPUT_7: usize = 2;
/// Byte width of EMFC Output Assembly `8` (`3`).
pub const C_EMFC_SIZE_OUTPUT_8: usize = 3;
/// Byte width of EMFC Input Assembly `9` (`1`).
pub const C_EMFC_SIZE_INPUT_9: usize = 1;
/// Byte width of EMFC Input Assembly `13` (`4`).
pub const C_EMFC_SIZE_INPUT_13: usize = 4;
/// Byte width of EMFC Input Assembly `14` (`5`).
pub const C_EMFC_SIZE_INPUT_14: usize = 5;
/// Byte width of EMFC Input Assembly `15` (`9`).
pub const C_EMFC_SIZE_INPUT_15: usize = 9;
/// Byte width of EMFC Input Assembly `16` (`9`).
pub const C_EMFC_SIZE_INPUT_16: usize = 9;
/// Byte width of EMFC Input Assembly `17` (`13`).
pub const C_EMFC_SIZE_INPUT_17: usize = 13;
/// Byte width of EMFC Input Assembly `18` (`14`).
pub const C_EMFC_SIZE_INPUT_18: usize = 14;
/// Byte width of EMFC Output Assembly `19` (`4`).
pub const C_EMFC_SIZE_OUTPUT_19: usize = 4;
/// Byte width of EMFC Output Assembly `20` (`5`).
pub const C_EMFC_SIZE_OUTPUT_20: usize = 5;
/// Byte width of EMFC Input Assembly `21` (`7`).
pub const C_EMFC_SIZE_INPUT_21: usize = 7;
/// Byte width of EMFC Input Assembly `22` (`9`).
pub const C_EMFC_SIZE_INPUT_22: usize = 9;
/// Byte width of EMFC Input Assembly `23` (`13`).
pub const C_EMFC_SIZE_INPUT_23: usize = 13;
/// Byte width of EMFC Input Assembly `24` (`17`).
pub const C_EMFC_SIZE_INPUT_24: usize = 17;
/// Byte width of EMFC Input Assembly `25` (`17`).
pub const C_EMFC_SIZE_INPUT_25: usize = 17;

/// CIP Device Type enum for EMFC (`0x27`).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EmfcDeviceTypeAbi {
    /// Enhanced Mass Flow Controller (`39`).
    Emfc = 0x27,
}

/// EMFC S-Analog Sensor (`0x31`) instance IDs.
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EmfcSensorInstanceAbi {
    /// Primary mass flow sensor (`1`).
    Flow = 1,
    /// Upstream gas pressure sensor (`2`).
    Pressure = 2,
    /// Upstream gas temperature sensor (`3`).
    Temperature = 3,
}

/// EMFC S-Analog Actuator (`0x32`) instance IDs.
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EmfcActuatorInstanceAbi {
    /// Control valve actuator (`1`).
    Valve = 1,
}

/// EMFC S-Single-Stage Controller (`0x33`) instance IDs.
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EmfcControllerInstanceAbi {
    /// Mass flow closed-loop controller (`1`).
    Flow = 1,
}

/// Standard EMFC Assembly (`0x04`) instance IDs (CIP Vol. 1 §6-39 Tables 6-39.6/7).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EmfcAssemblyAbi {
    /// Input `1`: `INT` Flow (`2 B`).
    InputFlow = 1,
    /// Input `2`: `INT` Exception Status + Flow (`3 B`).
    InputStatusFlow = 2,
    /// Input `3`: `INT` Exception Status + Flow + Valve (`5 B`).
    InputStatusFlowValve = 3,
    /// Input `4`: `INT` Exception Status + Flow + Setpoint (`5 B`).
    InputStatusFlowSp = 4,
    /// Input `5`: `INT` Exception Status + Flow + Setpoint + Valve (`7 B`).
    InputStatusFlowSpValve = 5,
    /// Input `6`: `INT` Extended (`8 B`).
    InputExtended = 6,
    /// Output `7`: `INT` Setpoint (`2 B`).
    OutputSetpoint = 7,
    /// Output `8`: `INT` Override + Setpoint (`3 B`).
    OutputOverrideSetpoint = 8,
    /// Input `9`: Exception Status (`1 B`).
    InputStatus = 9,
    /// Input `13`: `REAL` Flow (`4 B`).
    InputRealFlow = 13,
    /// Input `14`: `REAL` Exception Status + Flow (`5 B`).
    InputRealStatusFlow = 14,
    /// Input `15`: `REAL` Exception Status + Flow + Valve (`9 B`).
    InputRealStatusFlowValve = 15,
    /// Input `16`: `REAL` Exception Status + Flow + Setpoint (`9 B`).
    InputRealStatusFlowSp = 16,
    /// Input `17`: `REAL` Exception Status + Flow + Setpoint + Valve (`13 B`).
    InputRealStatusFlowSpValve = 17,
    /// Input `18`: `REAL` Extended (`14 B`).
    InputRealExtended = 18,
    /// Output `19`: `REAL` Setpoint (`4 B`).
    OutputRealSetpoint = 19,
    /// Output `20`: `REAL` Override + Setpoint (`5 B`).
    OutputRealOverrideSetpoint = 20,
    /// Input `21`: `INT` Status + Flow + Pressure + Temperature (`7 B`).
    InputFlowPressureTemp = 21,
    /// Input `22`: `INT` Status + Flow + Valve + Pressure + Temperature (`9 B`).
    InputFlowValvePressureTemp = 22,
    /// Input `23`: `REAL` Status + Flow + Pressure + Temperature (`13 B`).
    InputRealFlowPressureTemp = 23,
    /// Input `24`: `REAL` Status + Flow + Valve + Pressure + Temperature (`17 B`).
    InputRealFlowValvePressureTemp = 24,
    /// Input `25`: Exception Status + Alarm & Warning Details (`17 B`).
    InputExcAlarmWarning = 25,
}

/// EMFC Device Exception Detail Byte 0 bitflags (CIP Vol. 1 Table 6-39.10).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EmfcDeviceException0BitAbi {
    /// Bit `0`: Flow sensor reading not valid (`0x01`).
    FlowNotReadingValid = 0x01,
    /// Bit `1`: Flow below low threshold (`0x02`).
    FlowLow = 0x02,
    /// Bit `2`: Flow above high threshold (`0x04`).
    FlowHigh = 0x04,
    /// Bit `3`: Flow control error band exceeded (`0x08`).
    FlowControl = 0x08,
    /// Bit `4`: Valve position below low threshold (`0x10`).
    ValveLow = 0x10,
    /// Bit `5`: Valve position above high threshold (`0x20`).
    ValveHigh = 0x20,
}

/// EMFC Device Exception Detail Byte 1 bitflags (CIP Vol. 1 Table 6-39.10).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EmfcDeviceException1BitAbi {
    /// Bit `0`: Pressure below low threshold (`0x01`).
    PressureLow = 0x01,
    /// Bit `1`: Pressure above high threshold (`0x02`).
    PressureHigh = 0x02,
    /// Bit `2`: Temperature below low threshold (`0x04`).
    TempLow = 0x04,
    /// Bit `3`: Temperature above high threshold (`0x08`).
    TempHigh = 0x08,
    /// Bit `4`: Pressure reading not valid (`0x10`).
    PressureNotReadingValid = 0x10,
    /// Bit `5`: Temperature reading not valid (`0x20`).
    TempNotReadingValid = 0x20,
}

const _: () = {
    assert!(C_EMFC_DEVICE_TYPE == DEVICE_TYPE, "EMFC DEVICE_TYPE drift");
    assert!(
        C_EMFC_SENSOR_COUNT == SENSOR_INSTANCES,
        "EMFC SENSOR_INSTANCES drift"
    );
    assert!(
        C_EMFC_EXC_COMMON_RESERVED_0 == ExceptionDetail::COMMON_RESERVED_MASK[0],
        "EMFC COMMON_RESERVED_MASK[0] drift"
    );
    assert!(
        C_EMFC_EXC_COMMON_RESERVED_1 == ExceptionDetail::COMMON_RESERVED_MASK[1],
        "EMFC COMMON_RESERVED_MASK[1] drift"
    );
    assert!(
        C_EMFC_EXC_DEVICE_RESERVED_0 == ExceptionDetail::DEVICE_RESERVED_MASK[0],
        "EMFC DEVICE_RESERVED_MASK[0] drift"
    );
    assert!(
        C_EMFC_EXC_DEVICE_RESERVED_1 == ExceptionDetail::DEVICE_RESERVED_MASK[1],
        "EMFC DEVICE_RESERVED_MASK[1] drift"
    );
    assert!(
        EmfcSensorInstanceAbi::Flow as u16 == FLOW_SENSOR_INSTANCE,
        "EMFC FLOW_SENSOR_INSTANCE drift"
    );
    assert!(
        EmfcSensorInstanceAbi::Pressure as u16 == PRESSURE_SENSOR_INSTANCE,
        "EMFC PRESSURE_SENSOR_INSTANCE drift"
    );
    assert!(
        EmfcSensorInstanceAbi::Temperature as u16 == TEMPERATURE_SENSOR_INSTANCE,
        "EMFC TEMPERATURE_SENSOR_INSTANCE drift"
    );
    assert!(
        EmfcActuatorInstanceAbi::Valve as u16 == ACTUATOR_INSTANCE,
        "EMFC ACTUATOR_INSTANCE drift"
    );
    assert!(
        EmfcControllerInstanceAbi::Flow as u16 == CONTROLLER_INSTANCE,
        "EMFC CONTROLLER_INSTANCE drift"
    );
    assert!(
        EmfcDeviceException0BitAbi::ValveHigh as u8 == EmfcDeviceException0::VALVE_HIGH.bits(),
        "EMFC EXC0 VALVE_HIGH drift"
    );
    assert!(
        EmfcDeviceException1BitAbi::TempNotReadingValid as u8
            == EmfcDeviceException1::TEMP_NOT_READING_VALID.bits(),
        "EMFC EXC1 TEMP_NOT_READING_VALID drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_1 == assembly::SIZE_INPUT_1,
        "EMFC SIZE_INPUT_1 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_2 == assembly::SIZE_INPUT_2,
        "EMFC SIZE_INPUT_2 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_3 == assembly::SIZE_INPUT_3,
        "EMFC SIZE_INPUT_3 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_4 == assembly::SIZE_INPUT_4,
        "EMFC SIZE_INPUT_4 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_5 == assembly::SIZE_INPUT_5,
        "EMFC SIZE_INPUT_5 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_6 == assembly::SIZE_INPUT_6,
        "EMFC SIZE_INPUT_6 drift"
    );
    assert!(
        C_EMFC_SIZE_OUTPUT_7 == assembly::SIZE_OUTPUT_7,
        "EMFC SIZE_OUTPUT_7 drift"
    );
    assert!(
        C_EMFC_SIZE_OUTPUT_8 == assembly::SIZE_OUTPUT_8,
        "EMFC SIZE_OUTPUT_8 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_9 == assembly::SIZE_INPUT_9,
        "EMFC SIZE_INPUT_9 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_13 == assembly::SIZE_INPUT_13,
        "EMFC SIZE_INPUT_13 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_14 == assembly::SIZE_INPUT_14,
        "EMFC SIZE_INPUT_14 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_15 == assembly::SIZE_INPUT_15,
        "EMFC SIZE_INPUT_15 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_16 == assembly::SIZE_INPUT_16,
        "EMFC SIZE_INPUT_16 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_17 == assembly::SIZE_INPUT_17,
        "EMFC SIZE_INPUT_17 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_18 == assembly::SIZE_INPUT_18,
        "EMFC SIZE_INPUT_18 drift"
    );
    assert!(
        C_EMFC_SIZE_OUTPUT_19 == assembly::SIZE_OUTPUT_19,
        "EMFC SIZE_OUTPUT_19 drift"
    );
    assert!(
        C_EMFC_SIZE_OUTPUT_20 == assembly::SIZE_OUTPUT_20,
        "EMFC SIZE_OUTPUT_20 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_21 == assembly::SIZE_INPUT_21,
        "EMFC SIZE_INPUT_21 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_22 == assembly::SIZE_INPUT_22,
        "EMFC SIZE_INPUT_22 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_23 == assembly::SIZE_INPUT_23,
        "EMFC SIZE_INPUT_23 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_24 == assembly::SIZE_INPUT_24,
        "EMFC SIZE_INPUT_24 drift"
    );
    assert!(
        C_EMFC_SIZE_INPUT_25 == assembly::SIZE_INPUT_25,
        "EMFC SIZE_INPUT_25 drift"
    );
};
