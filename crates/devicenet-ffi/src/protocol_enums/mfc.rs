//! Mass Flow Controller (`0x1A`) C-ABI protocol enums & constants (`devicenet_mfc.h`).

use cip_semiconductor_objects::protocol::assembly;
use devicenet_mfc::{
    ACTUATOR_INSTANCE, CONTROLLER_INSTANCE, DEVICE_TYPE, FLOW_SENSOR_INSTANCE, MfcDeviceException,
    SENSOR_INSTANCES,
};

/// CIP Device Type for Mass Flow Controller (`0x1A` = `26`, CIP Vol. 1 §6-29).
pub const C_MFC_DEVICE_TYPE: u16 = 0x1A;
/// Number of S-Analog Sensor (`0x31`) instances for MFC (`1`).
pub const C_MFC_SENSOR_COUNT: u16 = 1;

/// Byte width of MFC Input Assembly `1` (`2`).
pub const C_MFC_SIZE_INPUT_1: usize = 2;
/// Byte width of MFC Input Assembly `2` (`3`).
pub const C_MFC_SIZE_INPUT_2: usize = 3;
/// Byte width of MFC Input Assembly `3` (`5`).
pub const C_MFC_SIZE_INPUT_3: usize = 5;
/// Byte width of MFC Input Assembly `4` (`5`).
pub const C_MFC_SIZE_INPUT_4: usize = 5;
/// Byte width of MFC Input Assembly `5` (`7`).
pub const C_MFC_SIZE_INPUT_5: usize = 7;
/// Byte width of MFC Input Assembly `6` (`8`).
pub const C_MFC_SIZE_INPUT_6: usize = 8;
/// Byte width of MFC Output Assembly `7` (`2`).
pub const C_MFC_SIZE_OUTPUT_7: usize = 2;
/// Byte width of MFC Output Assembly `8` (`3`).
pub const C_MFC_SIZE_OUTPUT_8: usize = 3;
/// Byte width of MFC Input Assembly `9` (`1`).
pub const C_MFC_SIZE_INPUT_9: usize = 1;
/// Byte width of MFC Input Assembly `10` (`8`).
pub const C_MFC_SIZE_INPUT_10: usize = 8;
/// Byte width of MFC Input Assembly `11` (`8`).
pub const C_MFC_SIZE_INPUT_11: usize = 8;
/// Byte width of MFC Input Assembly `12` (`15`).
pub const C_MFC_SIZE_INPUT_12: usize = 15;
/// Byte width of MFC Input Assembly `13` (`4`).
pub const C_MFC_SIZE_INPUT_13: usize = 4;
/// Byte width of MFC Input Assembly `14` (`5`).
pub const C_MFC_SIZE_INPUT_14: usize = 5;
/// Byte width of MFC Input Assembly `15` (`9`).
pub const C_MFC_SIZE_INPUT_15: usize = 9;
/// Byte width of MFC Input Assembly `16` (`9`).
pub const C_MFC_SIZE_INPUT_16: usize = 9;
/// Byte width of MFC Input Assembly `17` (`13`).
pub const C_MFC_SIZE_INPUT_17: usize = 13;
/// Byte width of MFC Input Assembly `18` (`14`).
pub const C_MFC_SIZE_INPUT_18: usize = 14;
/// Byte width of MFC Output Assembly `19` (`4`).
pub const C_MFC_SIZE_OUTPUT_19: usize = 4;
/// Byte width of MFC Output Assembly `20` (`5`).
pub const C_MFC_SIZE_OUTPUT_20: usize = 5;

/// CIP Device Type enum for MFC (`0x1A`).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MfcDeviceTypeAbi {
    /// Mass Flow Controller (`26`).
    Mfc = 0x1A,
}

/// MFC S-Analog Sensor (`0x31`) instance IDs.
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MfcSensorInstanceAbi {
    /// Mass flow sensor (`1`).
    Flow = 1,
}

/// MFC S-Analog Actuator (`0x32`) instance IDs.
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MfcActuatorInstanceAbi {
    /// Control valve actuator (`1`).
    Valve = 1,
}

/// MFC S-Single-Stage Controller (`0x33`) instance IDs.
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MfcControllerInstanceAbi {
    /// Mass flow closed-loop controller (`1`).
    Flow = 1,
}

/// Standard MFC Assembly (`0x04`) instance IDs (CIP Vol. 1 §6-29 Tables 6-29.6/7).
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MfcAssemblyAbi {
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
    /// Input `10`: Exception Status + Alarm Detail (`8 B`).
    InputExcAlarm = 10,
    /// Input `11`: Exception Status + Warning Detail (`8 B`).
    InputExcWarning = 11,
    /// Input `12`: Exception Status + Alarm & Warning Details (`15 B`).
    InputExcAlarmWarning = 12,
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
}

/// MFC Device Exception Detail byte bitflags (CIP Vol. 1 Table 6-29.10).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MfcDeviceExceptionBitAbi {
    /// Bit `0`: Sensor reading not valid (`0x01`).
    ReadingNotValid = 0x01,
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

const _: () = {
    assert!(C_MFC_DEVICE_TYPE == DEVICE_TYPE, "MFC DEVICE_TYPE drift");
    assert!(
        C_MFC_SENSOR_COUNT == SENSOR_INSTANCES,
        "MFC SENSOR_INSTANCES drift"
    );
    assert!(
        MfcSensorInstanceAbi::Flow as u16 == FLOW_SENSOR_INSTANCE,
        "MFC FLOW_SENSOR_INSTANCE drift"
    );
    assert!(
        MfcActuatorInstanceAbi::Valve as u16 == ACTUATOR_INSTANCE,
        "MFC ACTUATOR_INSTANCE drift"
    );
    assert!(
        MfcControllerInstanceAbi::Flow as u16 == CONTROLLER_INSTANCE,
        "MFC CONTROLLER_INSTANCE drift"
    );
    assert!(
        MfcDeviceExceptionBitAbi::ReadingNotValid as u8
            == MfcDeviceException::READING_NOT_VALID.bits(),
        "MFC READING_NOT_VALID drift"
    );
    assert!(
        MfcDeviceExceptionBitAbi::ValveHigh as u8 == MfcDeviceException::VALVE_HIGH.bits(),
        "MFC VALVE_HIGH drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_1 == assembly::SIZE_INPUT_1,
        "MFC SIZE_INPUT_1 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_2 == assembly::SIZE_INPUT_2,
        "MFC SIZE_INPUT_2 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_3 == assembly::SIZE_INPUT_3,
        "MFC SIZE_INPUT_3 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_4 == assembly::SIZE_INPUT_4,
        "MFC SIZE_INPUT_4 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_5 == assembly::SIZE_INPUT_5,
        "MFC SIZE_INPUT_5 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_6 == assembly::SIZE_INPUT_6,
        "MFC SIZE_INPUT_6 drift"
    );
    assert!(
        C_MFC_SIZE_OUTPUT_7 == assembly::SIZE_OUTPUT_7,
        "MFC SIZE_OUTPUT_7 drift"
    );
    assert!(
        C_MFC_SIZE_OUTPUT_8 == assembly::SIZE_OUTPUT_8,
        "MFC SIZE_OUTPUT_8 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_9 == assembly::SIZE_INPUT_9,
        "MFC SIZE_INPUT_9 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_10 == assembly::SIZE_INPUT_10,
        "MFC SIZE_INPUT_10 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_11 == assembly::SIZE_INPUT_11,
        "MFC SIZE_INPUT_11 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_12 == assembly::SIZE_INPUT_12,
        "MFC SIZE_INPUT_12 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_13 == assembly::SIZE_INPUT_13,
        "MFC SIZE_INPUT_13 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_14 == assembly::SIZE_INPUT_14,
        "MFC SIZE_INPUT_14 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_15 == assembly::SIZE_INPUT_15,
        "MFC SIZE_INPUT_15 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_16 == assembly::SIZE_INPUT_16,
        "MFC SIZE_INPUT_16 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_17 == assembly::SIZE_INPUT_17,
        "MFC SIZE_INPUT_17 drift"
    );
    assert!(
        C_MFC_SIZE_INPUT_18 == assembly::SIZE_INPUT_18,
        "MFC SIZE_INPUT_18 drift"
    );
    assert!(
        C_MFC_SIZE_OUTPUT_19 == assembly::SIZE_OUTPUT_19,
        "MFC SIZE_OUTPUT_19 drift"
    );
    assert!(
        C_MFC_SIZE_OUTPUT_20 == assembly::SIZE_OUTPUT_20,
        "MFC SIZE_OUTPUT_20 drift"
    );
};
