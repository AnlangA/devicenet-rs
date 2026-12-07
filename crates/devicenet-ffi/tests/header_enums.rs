//! Integration tests verifying all 7 `cbindgen`-generated C headers match `devicenet-ffi`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use devicenet_ffi::protocol_enums::cip::{
    AckHandlerAttr, AckHandlerService, AssemblyAttr, CIP_ID_STATUS_EXT_SHIFT, CIP_SVC_REPLY_BIT,
    CipClassAttr, CipClassId, CipDataTypeAbi, CipGeneralStatusAbi, CipInstanceId, CipService,
    ConnectionAttr, ConnectionInstanceType, ConnectionStateAbi, ConnectionWatchdogActionAbi,
    DN_MAC_ID_MAX, DN_MAC_ID_OUT_OF_BOX, DeviceNetAdditionalStatus, DeviceNetAllocFlag,
    DeviceNetAttr, DeviceNetBoi, DeviceNetService, IdentityAttr, IdentityExtStatusAbi,
    IdentityResetType, IdentityStatusBit, MessageRouterAttr, PredefinedConnectionInstance,
    UcmmService,
};
use devicenet_ffi::protocol_enums::emfc::{
    C_EMFC_DEVICE_TYPE, C_EMFC_EXC_COMMON_RESERVED_0, C_EMFC_EXC_COMMON_RESERVED_1,
    C_EMFC_EXC_DEVICE_RESERVED_0, C_EMFC_EXC_DEVICE_RESERVED_1, C_EMFC_SENSOR_COUNT,
    C_EMFC_SIZE_INPUT_14, C_EMFC_SIZE_INPUT_21, C_EMFC_SIZE_INPUT_23, C_EMFC_SIZE_INPUT_25,
    EmfcActuatorInstanceAbi, EmfcAssemblyAbi, EmfcControllerInstanceAbi,
    EmfcDeviceException0BitAbi, EmfcDeviceException1BitAbi, EmfcDeviceTypeAbi,
    EmfcSensorInstanceAbi,
};
use devicenet_ffi::protocol_enums::mfc::{
    C_MFC_DEVICE_TYPE, C_MFC_SENSOR_COUNT, C_MFC_SIZE_INPUT_2, C_MFC_SIZE_INPUT_6,
    C_MFC_SIZE_INPUT_14, C_MFC_SIZE_INPUT_18, C_MFC_SIZE_OUTPUT_7, C_MFC_SIZE_OUTPUT_8,
    C_MFC_SIZE_OUTPUT_19, C_MFC_SIZE_OUTPUT_20, MfcActuatorInstanceAbi, MfcAssemblyAbi,
    MfcControllerInstanceAbi, MfcDeviceExceptionBitAbi, MfcDeviceTypeAbi, MfcSensorInstanceAbi,
};
use devicenet_ffi::protocol_enums::semiconductor::{
    C_SEMI_ATTR_SUBCLASS, C_SEMI_DEFAULT_CLASS_REVISION, C_SEMI_DIAG_TEST_DEVICE_MAX,
    C_SEMI_DIAG_TEST_DEVICE_MIN, C_SEMI_DIAG_TEST_MFG_MAX, C_SEMI_DIAG_TEST_MFG_MIN,
    C_SEMI_DIAG_TEST_STANDARD, C_SEMI_GAS_CAL_FULL_SCALE_BYTES, C_SEMI_GAS_CAL_LIST_ENTRY_BYTES,
    C_SEMI_SUP_CLASS_REVISION, SemiActuatorAttrAbi, SemiActuatorOverrideAbi,
    SemiActuatorSafeStateAbi, SemiActuatorStatusBitAbi, SemiClassIdAbi, SemiCommonException0BitAbi,
    SemiCommonException1BitAbi, SemiControllerAttrAbi, SemiControllerControlModeAbi,
    SemiControllerSafeStateAbi, SemiControllerStatusBitAbi, SemiDataTypeAbi,
    SemiEngineeringUnitGroupAbi, SemiExceptionStatusBitAbi, SemiGasCalAttrAbi,
    SemiGasCalServiceAbi, SemiGasCalSubclassAbi, SemiSensorAttrAbi, SemiSensorSafeStateAbi,
    SemiSensorServiceAbi, SemiSensorStatusBitAbi, SemiSensorSubclassAbi, SemiSupervisorAttrAbi,
    SemiSupervisorDeviceStatusAbi, SemiSupervisorServiceAbi,
};

fn parse_c_constants(path: &Path) -> BTreeMap<String, i64> {
    let text = fs::read_to_string(path).expect("read generated C header");
    let mut map = BTreeMap::new();
    let mut in_enum = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with("/*")
            || line.starts_with('*')
            || line.starts_with("//")
        {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#define ") {
            let mut parts = rest.split_whitespace();
            if let (Some(name), Some(val_str)) = (parts.next(), parts.next())
                && parts.next().is_none()
                && let Ok(val) = parse_c_int(val_str)
            {
                assert!(
                    map.insert(name.to_string(), val).is_none(),
                    "duplicate #define {name} in {}",
                    path.display()
                );
            }
            continue;
        }
        if line == "{" {
            in_enum = true;
            continue;
        }
        if line == "};" {
            in_enum = false;
            continue;
        }
        if in_enum && let Some((name, rhs)) = line.split_once('=') {
            let name = name.trim();
            let rhs = rhs.trim().trim_end_matches(',');
            let val = parse_c_int(rhs)
                .unwrap_or_else(|e| panic!("failed to parse `{line}` in {}: {e}", path.display()));
            assert!(
                map.insert(name.to_string(), val).is_none(),
                "duplicate enumerator {name} in {}",
                path.display()
            );
        }
    }

    map
}

fn parse_c_int(s: &str) -> Result<i64, String> {
    let s = s.trim_end_matches(['u', 'U', 'l', 'L']);
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).map_err(|e| e.to_string())
    } else {
        s.parse::<i64>().map_err(|e| e.to_string())
    }
}

fn header_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("include")
        .join(name)
}

fn usize_i64(val: usize) -> i64 {
    i64::try_from(val).expect("constant fits in i64")
}

fn assert_entries(actual: &BTreeMap<String, i64>, expected: &[(&str, i64)]) {
    for &(name, val) in expected {
        assert_eq!(actual.get(name).copied(), Some(val), "mismatch for {name}");
    }
}

fn cip_class_and_service_expected() -> Vec<(&'static str, i64)> {
    vec![
        ("DN_CIP_CLASS_IDENTITY", CipClassId::Identity as i64),
        (
            "DN_CIP_CLASS_MESSAGE_ROUTER",
            CipClassId::MessageRouter as i64,
        ),
        ("DN_CIP_CLASS_DEVICE_NET", CipClassId::DeviceNet as i64),
        ("DN_CIP_CLASS_ASSEMBLY", CipClassId::Assembly as i64),
        ("DN_CIP_CLASS_CONNECTION", CipClassId::Connection as i64),
        (
            "DN_CIP_CLASS_CONNECTION_MANAGER",
            CipClassId::ConnectionManager as i64,
        ),
        ("DN_CIP_CLASS_ACK_HANDLER", CipClassId::AckHandler as i64),
        ("DN_CIP_INSTANCE_CLASS", CipInstanceId::Class as i64),
        ("DN_CIP_INSTANCE_DEFAULT", CipInstanceId::Default as i64),
        (
            "DN_DN_CONN_INSTANCE_EXPLICIT",
            PredefinedConnectionInstance::Explicit as i64,
        ),
        (
            "DN_DN_CONN_INSTANCE_POLL",
            PredefinedConnectionInstance::Poll as i64,
        ),
        (
            "DN_DN_CONN_INSTANCE_BIT_STROBE",
            PredefinedConnectionInstance::BitStrobe as i64,
        ),
        (
            "DN_DN_CONN_INSTANCE_COS_CYCLIC",
            PredefinedConnectionInstance::CosCyclic as i64,
        ),
        (
            "DN_DN_CONN_INSTANCE_MULTICAST_POLL",
            PredefinedConnectionInstance::MulticastPoll as i64,
        ),
        (
            "DN_CIP_SVC_GET_ATTRIBUTES_ALL",
            CipService::GetAttributesAll as i64,
        ),
        (
            "DN_CIP_SVC_GET_ATTRIBUTE_SINGLE",
            CipService::GetAttributeSingle as i64,
        ),
        (
            "DN_CIP_SVC_SET_ATTRIBUTE_SINGLE",
            CipService::SetAttributeSingle as i64,
        ),
        ("DN_CIP_SVC_RESET", CipService::Reset as i64),
        (
            "DN_CIP_SVC_MULTIPLE_SERVICE_PACKET",
            CipService::MultipleServicePacket as i64,
        ),
        ("DN_CIP_SVC_REPLY_BIT", i64::from(CIP_SVC_REPLY_BIT)),
        (
            "DN_CIP_SVC_ERROR_RESPONSE",
            CipService::ErrorResponse as i64,
        ),
        (
            "DN_DN_SVC_ALLOCATE_MASTER_SLAVE",
            DeviceNetService::AllocateMasterSlave as i64,
        ),
        (
            "DN_DN_SVC_RELEASE_MASTER_SLAVE",
            DeviceNetService::ReleaseMasterSlave as i64,
        ),
        ("DN_DN_UCMM_SVC_OPEN", UcmmService::Open as i64),
        ("DN_DN_UCMM_SVC_CLOSE", UcmmService::Close as i64),
        ("DN_DN_UCMM_SVC_OPEN_REPLY", UcmmService::OpenReply as i64),
        ("DN_DN_UCMM_SVC_CLOSE_REPLY", UcmmService::CloseReply as i64),
        (
            "DN_CIP_ACK_SVC_ADD_ACKDATA_PATH",
            AckHandlerService::AddAckdataPath as i64,
        ),
        (
            "DN_CIP_ACK_SVC_REMOVE_ACKDATA_PATH",
            AckHandlerService::RemoveAckdataPath as i64,
        ),
    ]
}

fn cip_status_expected() -> Vec<(&'static str, i64)> {
    vec![
        ("DN_CIP_STATUS_SUCCESS", CipGeneralStatusAbi::Success as i64),
        (
            "DN_CIP_STATUS_CONNECTION_FAILURE",
            CipGeneralStatusAbi::ConnectionFailure as i64,
        ),
        (
            "DN_CIP_STATUS_ATTRIBUTE_NOT_SUPPORTED",
            CipGeneralStatusAbi::AttributeNotSupported as i64,
        ),
        (
            "DN_CIP_STATUS_EMBEDDED_SERVICE_ERROR",
            CipGeneralStatusAbi::EmbeddedServiceError as i64,
        ),
        (
            "DN_CIP_STATUS_SVC_NOT_SUPPORTED_FOR_PATH",
            CipGeneralStatusAbi::SvcNotSupportedForPath as i64,
        ),
        (
            "DN_DN_EXT_STATUS_ALLOC_CONFLICT",
            DeviceNetAdditionalStatus::AllocConflict as i64,
        ),
        (
            "DN_DN_EXT_STATUS_INVALID_CHOICE",
            DeviceNetAdditionalStatus::InvalidChoice as i64,
        ),
        (
            "DN_DN_EXT_STATUS_G2O_INVALID_MSG6",
            DeviceNetAdditionalStatus::G2oInvalidMsg6 as i64,
        ),
        (
            "DN_DN_EXT_STATUS_MULTICAST_NO_CONSUMED_ID",
            DeviceNetAdditionalStatus::MulticastNoConsumedId as i64,
        ),
        (
            "DN_DN_EXT_STATUS_PIT_EXCEEDS_EPR",
            DeviceNetAdditionalStatus::PitExceedsEpr as i64,
        ),
        (
            "DN_DN_EXT_STATUS_NONE",
            DeviceNetAdditionalStatus::None as i64,
        ),
        ("DN_CIP_TYPE_INT", CipDataTypeAbi::Int as i64),
        ("DN_CIP_TYPE_REAL", CipDataTypeAbi::Real as i64),
        (
            "DN_CIP_TYPE_SHORT_STRING",
            CipDataTypeAbi::ShortString as i64,
        ),
    ]
}

fn cip_attr_expected() -> Vec<(&'static str, i64)> {
    vec![
        ("DN_CIP_CLASS_ATTR_REVISION", CipClassAttr::Revision as i64),
        ("DN_CIP_ID_ATTR_VENDOR_ID", IdentityAttr::VendorId as i64),
        ("DN_CIP_ID_STATUS_OWNED", IdentityStatusBit::Owned as i64),
        (
            "DN_CIP_ID_STATUS_EXT_SHIFT",
            i64::from(CIP_ID_STATUS_EXT_SHIFT),
        ),
        (
            "DN_CIP_ID_EXT_SELF_TESTING",
            IdentityExtStatusAbi::SelfTesting as i64,
        ),
        (
            "DN_CIP_ID_EXT_MAJOR_FAULT",
            IdentityExtStatusAbi::MajorFault as i64,
        ),
        (
            "DN_CIP_ID_EXT_NOT_APPLICABLE",
            IdentityExtStatusAbi::NotApplicable as i64,
        ),
        (
            "DN_CIP_RESET_POWER_CYCLE",
            IdentityResetType::PowerCycle as i64,
        ),
        (
            "DN_CIP_RESET_RESTORE_OUT_OF_BOX",
            IdentityResetType::RestoreOutOfBox as i64,
        ),
        (
            "DN_CIP_RESET_RESTORE_KEEP_NET",
            IdentityResetType::RestoreKeepNet as i64,
        ),
        (
            "DN_CIP_MR_ATTR_OBJECT_LIST",
            MessageRouterAttr::ObjectList as i64,
        ),
        ("DN_DN_ATTR_MAC_ID", DeviceNetAttr::MacId as i64),
        ("DN_DN_BOI_HOLD", DeviceNetBoi::Hold as i64),
        (
            "DN_DN_BOI_RESET_AND_RESUME",
            DeviceNetBoi::ResetAndResume as i64,
        ),
        ("DN_DN_ALLOC_EXPLICIT", DeviceNetAllocFlag::Explicit as i64),
        (
            "DN_DN_ALLOC_ACK_SUPPRESS",
            DeviceNetAllocFlag::AckSuppress as i64,
        ),
        ("DN_DN_MAC_ID_MAX", i64::from(DN_MAC_ID_MAX)),
        ("DN_DN_MAC_ID_OUT_OF_BOX", i64::from(DN_MAC_ID_OUT_OF_BOX)),
        ("DN_CIP_ASM_ATTR_DATA", AssemblyAttr::Data as i64),
        ("DN_CIP_CONN_ATTR_STATE", ConnectionAttr::State as i64),
        (
            "DN_CIP_CONN_STATE_NON_EXISTENT",
            ConnectionStateAbi::NonExistent as i64,
        ),
        (
            "DN_CIP_CONN_TYPE_EXPLICIT",
            ConnectionInstanceType::Explicit as i64,
        ),
        (
            "DN_CIP_CONN_WTA_TIMED_OUT",
            ConnectionWatchdogActionAbi::TimedOut as i64,
        ),
        ("DN_CIP_ACK_ATTR_ACK_TIMER", AckHandlerAttr::AckTimer as i64),
    ]
}

#[test]
fn devicenet_cip_header_matches_rust_enums() {
    let c = parse_c_constants(&header_path("devicenet_cip.h"));
    assert_entries(&c, &cip_class_and_service_expected());
    assert_entries(&c, &cip_status_expected());
    assert_entries(&c, &cip_attr_expected());
    assert!(
        !c.keys().any(|k| k.contains("MASTER_MAC")),
        "non-standard MASTER_MAC must not exist in devicenet_cip.h"
    );
}

fn semi_supervisor_expected() -> Vec<(&'static str, i64)> {
    vec![
        (
            "DN_SEMI_CLASS_SUPERVISOR",
            SemiClassIdAbi::Supervisor as i64,
        ),
        ("DN_SEMI_CLASS_SENSOR", SemiClassIdAbi::Sensor as i64),
        ("DN_SEMI_CLASS_ACTUATOR", SemiClassIdAbi::Actuator as i64),
        (
            "DN_SEMI_CLASS_CONTROLLER",
            SemiClassIdAbi::Controller as i64,
        ),
        (
            "DN_SEMI_CLASS_GAS_CALIBRATION",
            SemiClassIdAbi::GasCalibration as i64,
        ),
        ("DN_SEMI_ATTR_SUBCLASS", i64::from(C_SEMI_ATTR_SUBCLASS)),
        (
            "DN_SEMI_SUP_CLASS_REVISION",
            i64::from(C_SEMI_SUP_CLASS_REVISION),
        ),
        (
            "DN_SEMI_DEFAULT_CLASS_REVISION",
            i64::from(C_SEMI_DEFAULT_CLASS_REVISION),
        ),
        ("DN_SEMI_DATA_TYPE_INT", SemiDataTypeAbi::Int as i64),
        ("DN_SEMI_DATA_TYPE_REAL", SemiDataTypeAbi::Real as i64),
        (
            "DN_SEMI_SUP_SVC_RESET",
            SemiSupervisorServiceAbi::Reset as i64,
        ),
        (
            "DN_SEMI_SUP_SVC_PERFORM_DIAGNOSTICS",
            SemiSupervisorServiceAbi::PerformDiagnostics as i64,
        ),
        (
            "DN_SEMI_DIAG_TEST_STANDARD",
            i64::from(C_SEMI_DIAG_TEST_STANDARD),
        ),
        (
            "DN_SEMI_DIAG_TEST_DEVICE_MIN",
            i64::from(C_SEMI_DIAG_TEST_DEVICE_MIN),
        ),
        (
            "DN_SEMI_DIAG_TEST_DEVICE_MAX",
            i64::from(C_SEMI_DIAG_TEST_DEVICE_MAX),
        ),
        (
            "DN_SEMI_DIAG_TEST_MFG_MIN",
            i64::from(C_SEMI_DIAG_TEST_MFG_MIN),
        ),
        (
            "DN_SEMI_DIAG_TEST_MFG_MAX",
            i64::from(C_SEMI_DIAG_TEST_MFG_MAX),
        ),
        (
            "DN_SEMI_SUP_ATTR_DEVICE_STATUS",
            SemiSupervisorAttrAbi::DeviceStatus as i64,
        ),
        (
            "DN_SEMI_DEV_STATUS_CRITICAL_FAULT",
            SemiSupervisorDeviceStatusAbi::CriticalFault as i64,
        ),
        (
            "DN_SEMI_EXC_STATUS_ALARM_COMMON",
            SemiExceptionStatusBitAbi::AlarmCommon as i64,
        ),
        (
            "DN_SEMI_COMMON_EXC0_DIAGNOSTIC",
            SemiCommonException0BitAbi::Diagnostic as i64,
        ),
        (
            "DN_SEMI_COMMON_EXC1_RESET",
            SemiCommonException1BitAbi::Reset as i64,
        ),
    ]
}

fn semi_objects_expected() -> Vec<(&'static str, i64)> {
    vec![
        (
            "DN_SEMI_SENSOR_SVC_ZERO_ADJUST",
            SemiSensorServiceAbi::ZeroAdjust as i64,
        ),
        (
            "DN_SEMI_SENSOR_SVC_GAIN_ADJUST",
            SemiSensorServiceAbi::GainAdjust as i64,
        ),
        (
            "DN_SEMI_SENSOR_ATTR_FLOW_TOTALIZER",
            SemiSensorAttrAbi::FlowTotalizer as i64,
        ),
        (
            "DN_SEMI_SENSOR_STATUS_HIGH_ALARM",
            SemiSensorStatusBitAbi::HighAlarm as i64,
        ),
        (
            "DN_SEMI_SENSOR_SAFE_STATE_CONTINUE_SENSING",
            SemiSensorSafeStateAbi::ContinueSensing as i64,
        ),
        (
            "DN_SEMI_SENSOR_SUBCLASS_FLOW_DIAGNOSTICS",
            SemiSensorSubclassAbi::FlowDiagnostics as i64,
        ),
        (
            "DN_SEMI_ACTUATOR_ATTR_SAFE_STATE",
            SemiActuatorAttrAbi::SafeState as i64,
        ),
        (
            "DN_SEMI_ACTUATOR_STATUS_LOW_WARNING",
            SemiActuatorStatusBitAbi::LowWarning as i64,
        ),
        (
            "DN_SEMI_ACTUATOR_OVERRIDE_SAFE_STATE",
            SemiActuatorOverrideAbi::SafeState as i64,
        ),
        (
            "DN_SEMI_ACTUATOR_SAFE_STATE_USE_SAFE_VALUE",
            SemiActuatorSafeStateAbi::UseSafeValue as i64,
        ),
        (
            "DN_SEMI_CONTROLLER_ATTR_CONTROL_VARIABLE",
            SemiControllerAttrAbi::ControlVariable as i64,
        ),
        (
            "DN_SEMI_CONTROLLER_STATUS_WARNING_EXCEPTION",
            SemiControllerStatusBitAbi::WarningException as i64,
        ),
        (
            "DN_SEMI_CONTROLLER_MODE_SAFE_STATE",
            SemiControllerControlModeAbi::SafeState as i64,
        ),
        (
            "DN_SEMI_CONTROLLER_SAFE_STATE_USE_SAFE_VALUE",
            SemiControllerSafeStateAbi::UseSafeValue as i64,
        ),
        (
            "DN_SEMI_GAS_CAL_SVC_GET_ALL_INSTANCES",
            SemiGasCalServiceAbi::GetAllInstances as i64,
        ),
        (
            "DN_SEMI_GAS_CAL_ATTR_GAS_STD_NUMBER",
            SemiGasCalAttrAbi::GasStdNumber as i64,
        ),
        (
            "DN_SEMI_GAS_CAL_SUBCLASS_STD_TP",
            SemiGasCalSubclassAbi::StdTp as i64,
        ),
        (
            "DN_SEMI_GAS_CAL_FULL_SCALE_BYTES",
            usize_i64(C_SEMI_GAS_CAL_FULL_SCALE_BYTES),
        ),
        (
            "DN_SEMI_GAS_CAL_LIST_ENTRY_BYTES",
            usize_i64(C_SEMI_GAS_CAL_LIST_ENTRY_BYTES),
        ),
        (
            "DN_SEMI_ENGUNIT_GROUP_FLOW",
            SemiEngineeringUnitGroupAbi::Flow as i64,
        ),
        (
            "DN_SEMI_ENGUNIT_GROUP_VOLTAGE",
            SemiEngineeringUnitGroupAbi::Voltage as i64,
        ),
    ]
}

#[test]
fn devicenet_semiconductor_header_matches_rust_enums() {
    let c = parse_c_constants(&header_path("devicenet_semiconductor.h"));
    assert_entries(&c, &semi_supervisor_expected());
    assert_entries(&c, &semi_objects_expected());
    assert!(
        c.keys().all(|k| k.starts_with("DN_SEMI_")),
        "unexpected non-DN_SEMI_* symbol in devicenet_semiconductor.h"
    );
}

fn mfc_expected() -> Vec<(&'static str, i64)> {
    vec![
        ("DN_DEV_TYPE_MFC", i64::from(C_MFC_DEVICE_TYPE)),
        ("DN_MFC_DEVICE_TYPE_MFC", MfcDeviceTypeAbi::Mfc as i64),
        ("DN_MFC_SENSOR_COUNT", i64::from(C_MFC_SENSOR_COUNT)),
        (
            "DN_MFC_SENSOR_INSTANCE_FLOW",
            MfcSensorInstanceAbi::Flow as i64,
        ),
        (
            "DN_MFC_ACTUATOR_INSTANCE_VALVE",
            MfcActuatorInstanceAbi::Valve as i64,
        ),
        (
            "DN_MFC_CONTROLLER_INSTANCE_FLOW",
            MfcControllerInstanceAbi::Flow as i64,
        ),
        ("DN_MFC_ASM_INPUT_FLOW", MfcAssemblyAbi::InputFlow as i64),
        (
            "DN_MFC_ASM_INPUT_STATUS_FLOW",
            MfcAssemblyAbi::InputStatusFlow as i64,
        ),
        (
            "DN_MFC_ASM_INPUT_EXTENDED",
            MfcAssemblyAbi::InputExtended as i64,
        ),
        (
            "DN_MFC_ASM_OUTPUT_SETPOINT",
            MfcAssemblyAbi::OutputSetpoint as i64,
        ),
        (
            "DN_MFC_ASM_OUTPUT_OVERRIDE_SETPOINT",
            MfcAssemblyAbi::OutputOverrideSetpoint as i64,
        ),
        (
            "DN_MFC_ASM_INPUT_REAL_STATUS_FLOW",
            MfcAssemblyAbi::InputRealStatusFlow as i64,
        ),
        (
            "DN_MFC_ASM_INPUT_REAL_EXTENDED",
            MfcAssemblyAbi::InputRealExtended as i64,
        ),
        (
            "DN_MFC_ASM_OUTPUT_REAL_SETPOINT",
            MfcAssemblyAbi::OutputRealSetpoint as i64,
        ),
        (
            "DN_MFC_ASM_OUTPUT_REAL_OVERRIDE_SETPOINT",
            MfcAssemblyAbi::OutputRealOverrideSetpoint as i64,
        ),
        ("DN_MFC_ASM_SIZE_INPUT_2", usize_i64(C_MFC_SIZE_INPUT_2)),
        ("DN_MFC_ASM_SIZE_INPUT_6", usize_i64(C_MFC_SIZE_INPUT_6)),
        ("DN_MFC_ASM_SIZE_OUTPUT_7", usize_i64(C_MFC_SIZE_OUTPUT_7)),
        ("DN_MFC_ASM_SIZE_OUTPUT_8", usize_i64(C_MFC_SIZE_OUTPUT_8)),
        ("DN_MFC_ASM_SIZE_INPUT_14", usize_i64(C_MFC_SIZE_INPUT_14)),
        ("DN_MFC_ASM_SIZE_INPUT_18", usize_i64(C_MFC_SIZE_INPUT_18)),
        ("DN_MFC_ASM_SIZE_OUTPUT_19", usize_i64(C_MFC_SIZE_OUTPUT_19)),
        ("DN_MFC_ASM_SIZE_OUTPUT_20", usize_i64(C_MFC_SIZE_OUTPUT_20)),
        (
            "DN_MFC_DEV_EXC_READING_NOT_VALID",
            MfcDeviceExceptionBitAbi::ReadingNotValid as i64,
        ),
        (
            "DN_MFC_DEV_EXC_VALVE_HIGH",
            MfcDeviceExceptionBitAbi::ValveHigh as i64,
        ),
    ]
}

fn emfc_expected() -> Vec<(&'static str, i64)> {
    vec![
        ("DN_DEV_TYPE_EMFC", i64::from(C_EMFC_DEVICE_TYPE)),
        ("DN_EMFC_DEVICE_TYPE_EMFC", EmfcDeviceTypeAbi::Emfc as i64),
        ("DN_EMFC_SENSOR_COUNT", i64::from(C_EMFC_SENSOR_COUNT)),
        (
            "DN_EMFC_EXC_COMMON_RESERVED_0",
            i64::from(C_EMFC_EXC_COMMON_RESERVED_0),
        ),
        (
            "DN_EMFC_EXC_COMMON_RESERVED_1",
            i64::from(C_EMFC_EXC_COMMON_RESERVED_1),
        ),
        (
            "DN_EMFC_EXC_DEVICE_RESERVED_0",
            i64::from(C_EMFC_EXC_DEVICE_RESERVED_0),
        ),
        (
            "DN_EMFC_EXC_DEVICE_RESERVED_1",
            i64::from(C_EMFC_EXC_DEVICE_RESERVED_1),
        ),
        (
            "DN_EMFC_SENSOR_INSTANCE_FLOW",
            EmfcSensorInstanceAbi::Flow as i64,
        ),
        (
            "DN_EMFC_SENSOR_INSTANCE_PRESSURE",
            EmfcSensorInstanceAbi::Pressure as i64,
        ),
        (
            "DN_EMFC_SENSOR_INSTANCE_TEMPERATURE",
            EmfcSensorInstanceAbi::Temperature as i64,
        ),
        (
            "DN_EMFC_ACTUATOR_INSTANCE_VALVE",
            EmfcActuatorInstanceAbi::Valve as i64,
        ),
        (
            "DN_EMFC_CONTROLLER_INSTANCE_FLOW",
            EmfcControllerInstanceAbi::Flow as i64,
        ),
        (
            "DN_EMFC_ASM_INPUT_REAL_STATUS_FLOW",
            EmfcAssemblyAbi::InputRealStatusFlow as i64,
        ),
        (
            "DN_EMFC_ASM_INPUT_FLOW_PRESSURE_TEMP",
            EmfcAssemblyAbi::InputFlowPressureTemp as i64,
        ),
        (
            "DN_EMFC_ASM_INPUT_REAL_FLOW_PRESSURE_TEMP",
            EmfcAssemblyAbi::InputRealFlowPressureTemp as i64,
        ),
        ("DN_EMFC_ASM_SIZE_INPUT_14", usize_i64(C_EMFC_SIZE_INPUT_14)),
        ("DN_EMFC_ASM_SIZE_INPUT_21", usize_i64(C_EMFC_SIZE_INPUT_21)),
        ("DN_EMFC_ASM_SIZE_INPUT_23", usize_i64(C_EMFC_SIZE_INPUT_23)),
        ("DN_EMFC_ASM_SIZE_INPUT_25", usize_i64(C_EMFC_SIZE_INPUT_25)),
        (
            "DN_EMFC_DEV_EXC0_FLOW_NOT_READING_VALID",
            EmfcDeviceException0BitAbi::FlowNotReadingValid as i64,
        ),
        (
            "DN_EMFC_DEV_EXC1_TEMP_NOT_READING_VALID",
            EmfcDeviceException1BitAbi::TempNotReadingValid as i64,
        ),
    ]
}

#[test]
fn devicenet_mfc_and_emfc_headers_match_rust_enums_and_have_no_collisions() {
    let cip = parse_c_constants(&header_path("devicenet_cip.h"));
    let semi = parse_c_constants(&header_path("devicenet_semiconductor.h"));
    let mfc = parse_c_constants(&header_path("devicenet_mfc.h"));
    let emfc = parse_c_constants(&header_path("devicenet_emfc.h"));

    assert_entries(&mfc, &mfc_expected());
    assert_entries(&emfc, &emfc_expected());

    assert_eq!(
        emfc.get("DN_EMFC_ASM_INPUT_REAL_STATUS_FLOW").copied(),
        Some(14),
        "Assembly 14 ID must be 14"
    );
    assert_eq!(
        emfc.get("DN_EMFC_ASM_SIZE_INPUT_14").copied(),
        Some(5),
        "Assembly 14 size must be 5"
    );
    assert_eq!(
        emfc.get("DN_EMFC_ASM_INPUT_FLOW_PRESSURE_TEMP").copied(),
        Some(21),
        "Assembly 21 ID must be 21"
    );
    assert_eq!(
        emfc.get("DN_EMFC_ASM_SIZE_INPUT_21").copied(),
        Some(7),
        "Assembly 21 size must be 7"
    );

    assert!(
        cip.keys()
            .all(|k| k.starts_with("DN_CIP_") || k.starts_with("DN_DN_")),
        "unexpected prefix in devicenet_cip.h"
    );
    assert!(
        semi.keys().all(|k| k.starts_with("DN_SEMI_")),
        "unexpected prefix in devicenet_semiconductor.h"
    );
    assert!(
        mfc.keys()
            .all(|k| k.starts_with("DN_MFC_") || k == "DN_DEV_TYPE_MFC"),
        "unexpected prefix in devicenet_mfc.h"
    );
    assert!(
        emfc.keys()
            .all(|k| k.starts_with("DN_EMFC_") || k == "DN_DEV_TYPE_EMFC"),
        "unexpected prefix in devicenet_emfc.h"
    );

    let mut seen = BTreeSet::new();
    for map in [&cip, &semi, &mfc, &emfc] {
        for key in map.keys() {
            assert!(
                seen.insert(key.as_str()),
                "duplicate symbol {key} across generated protocol headers"
            );
            assert!(
                !key.contains("USER_FULL_SCALE")
                    && !key.contains("SLOT1")
                    && !key.contains("MASTER_MAC"),
                "non-standard symbol {key} leaked into generated header"
            );
        }
    }
}

fn collect_rust_exported_fns(dir: &Path, out: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_rust_exported_fns(&path, out);
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let text = fs::read_to_string(&path).expect("read rust source");
        for line in text.lines() {
            let trimmed = line.trim();
            let after = trimmed
                .strip_prefix("pub unsafe extern \"C\" fn ")
                .or_else(|| trimmed.strip_prefix("pub extern \"C\" fn "));
            if let Some(rest) = after
                && let Some(name) = rest.split('(').next()
            {
                assert!(
                    out.insert(name.trim().to_string()),
                    "duplicate extern C fn {name} in {}",
                    path.display()
                );
            }
        }
    }
}

fn header_declares_fn(header_text: &str, name: &str) -> bool {
    let needle = format!(" {name}(");
    let ptr_needle = format!("*{name}(");
    header_text.lines().any(|line| {
        let t = line.trim();
        !t.starts_with('*')
            && !t.starts_with("/*")
            && !t.starts_with("//")
            && (t.contains(&needle) || t.contains(&ptr_needle))
    })
}

#[test]
fn all_seven_generated_headers_are_hygienic_and_partition_every_extern_c_symbol() {
    let headers = [
        "devicenet_cip.h",
        "devicenet_semiconductor.h",
        "devicenet_mfc.h",
        "devicenet_emfc.h",
        "devicenet.h",
        "devicenet_profiles.h",
        "devicenet_host.h",
    ];
    let mut texts = BTreeMap::new();
    for name in headers {
        let text = fs::read_to_string(header_path(name)).expect("read generated header");
        assert!(
            !text.contains("Option<"),
            "Rust Option<...> leaked into {name}"
        );
        assert!(
            !text.contains("uintptr_t"),
            "uintptr_t leaked into {name} (usize_is_size_t must emit size_t)"
        );
        texts.insert(name, text);
    }

    // ABI headers must never put bare C `enum` types in structs or signatures (-fshort-enums safety).
    for api_header in ["devicenet.h", "devicenet_profiles.h", "devicenet_host.h"] {
        let text = &texts[api_header];
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with("/*") || t.starts_with('*') || t.starts_with("//") {
                continue;
            }
            assert!(
                !t.starts_with("enum ") && !t.contains(" enum "),
                "bare C enum found in ABI header {api_header}: `{t}`"
            );
        }
    }

    // Every exported `extern "C" fn` in `crates/devicenet-ffi/src/` must appear in exactly one API header.
    let mut rust_fns = BTreeSet::new();
    collect_rust_exported_fns(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut rust_fns,
    );
    assert!(
        !rust_fns.is_empty(),
        "expected exported extern C functions in src/"
    );
    for fn_name in &rust_fns {
        let matches: Vec<&str> = ["devicenet.h", "devicenet_profiles.h", "devicenet_host.h"]
            .into_iter()
            .filter(|h| header_declares_fn(&texts[*h], fn_name))
            .collect();
        assert_eq!(
            matches.len(),
            1,
            "extern C function `{fn_name}` must appear in exactly 1 API header, found in {matches:?}"
        );
    }

    // Verify core + profile ABI constants match Rust exports.
    let core = parse_c_constants(&header_path("devicenet.h"));
    assert_entries(
        &core,
        &[
            ("DN_OK", i64::from(devicenet_ffi::DN_OK)),
            ("DN_EMPTY", i64::from(devicenet_ffi::DN_EMPTY)),
            ("DN_INVALID", i64::from(devicenet_ffi::DN_INVALID)),
            ("DN_STATE", i64::from(devicenet_ffi::DN_STATE)),
            ("DN_BUSY", i64::from(devicenet_ffi::DN_BUSY)),
            ("DN_TOO_SMALL", i64::from(devicenet_ffi::DN_TOO_SMALL)),
            ("DN_CONFLICT", i64::from(devicenet_ffi::DN_CONFLICT)),
        ],
    );

    #[cfg(feature = "device")]
    assert_entries(
        &core,
        &[
            (
                "DN_DEVICE_STORAGE_BYTES",
                usize_i64(devicenet_ffi::DN_DEVICE_STORAGE_BYTES),
            ),
            (
                "DN_DEVICE_STORAGE_WORDS",
                usize_i64(devicenet_ffi::DN_DEVICE_STORAGE_WORDS),
            ),
            ("DN_CAP_DISABLED", i64::from(devicenet_ffi::DN_CAP_DISABLED)),
            (
                "DN_CAP_UNAVAILABLE",
                i64::from(devicenet_ffi::DN_CAP_UNAVAILABLE),
            ),
            (
                "DN_CAP_ALLOCATABLE",
                i64::from(devicenet_ffi::DN_CAP_ALLOCATABLE),
            ),
        ],
    );

    #[cfg(feature = "custom-objects")]
    assert_entries(
        &core,
        &[
            ("DN_IO_DIR_INPUT", i64::from(devicenet_ffi::DN_IO_DIR_INPUT)),
            (
                "DN_IO_DIR_OUTPUT",
                i64::from(devicenet_ffi::DN_IO_DIR_OUTPUT),
            ),
            (
                "DN_MAX_CUSTOM_ASSEMBLIES",
                usize_i64(devicenet_ffi::DN_MAX_CUSTOM_ASSEMBLIES),
            ),
            (
                "DN_MAX_CUSTOM_CLASSES",
                usize_i64(devicenet_ffi::DN_MAX_CUSTOM_CLASSES),
            ),
            (
                "DN_MAX_CUSTOM_ATTRS",
                usize_i64(devicenet_ffi::DN_MAX_CUSTOM_ATTRS),
            ),
            (
                "DN_CUSTOM_ATTR_MIN_ID",
                i64::from(devicenet_ffi::DN_CUSTOM_ATTR_MIN_ID),
            ),
            (
                "DN_ATTR_ACCESS_RO",
                i64::from(devicenet_ffi::DN_ATTR_ACCESS_RO),
            ),
            (
                "DN_ATTR_ACCESS_RW",
                i64::from(devicenet_ffi::DN_ATTR_ACCESS_RW),
            ),
        ],
    );

    #[cfg(any(feature = "mfc", feature = "emfc"))]
    {
        let prof = parse_c_constants(&header_path("devicenet_profiles.h"));
        assert_entries(
            &prof,
            &[
                (
                    "DN_STANDARD_GAS_FULL_SCALE",
                    i64::from(devicenet_ffi::DN_STANDARD_GAS_FULL_SCALE),
                ),
                (
                    "DN_STANDARD_BYTES",
                    i64::from(devicenet_ffi::DN_STANDARD_BYTES),
                ),
            ],
        );
        #[cfg(feature = "mfc")]
        assert_entries(
            &prof,
            &[(
                "DN_PROFILE_CAP_MFC_DEFAULT",
                i64::from(devicenet_ffi::DN_PROFILE_CAP_MFC_DEFAULT),
            )],
        );
        #[cfg(feature = "emfc")]
        assert_entries(
            &prof,
            &[(
                "DN_PROFILE_CAP_EMFC_DEFAULT",
                i64::from(devicenet_ffi::DN_PROFILE_CAP_EMFC_DEFAULT),
            )],
        );
    }

    #[cfg(feature = "host")]
    {
        let host = parse_c_constants(&header_path("devicenet_host.h"));
        assert_entries(
            &host,
            &[
                (
                    "DN_HOST_STORAGE_BYTES",
                    usize_i64(devicenet_ffi::DN_HOST_STORAGE_BYTES),
                ),
                (
                    "DN_GROUP2_STORAGE_BYTES",
                    usize_i64(devicenet_ffi::DN_GROUP2_STORAGE_BYTES),
                ),
                (
                    "DN_UCMM_STORAGE_BYTES",
                    usize_i64(devicenet_ffi::DN_UCMM_STORAGE_BYTES),
                ),
                (
                    "DN_SCANNER_STORAGE_BYTES",
                    usize_i64(devicenet_ffi::DN_SCANNER_STORAGE_BYTES),
                ),
                (
                    "DN_FRAGMENT_REJECTED",
                    i64::from(devicenet_ffi::DN_FRAGMENT_REJECTED),
                ),
            ],
        );
    }
}
