use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use cip_semiconductor_objects::DataType;
use cip_semiconductor_objects::protocol::{
    ActuatorAttr, ActuatorOverride, ActuatorSafeState, ActuatorStatusBit, CommonException0Bit,
    CommonException1Bit, ControllerAttr, ControllerControlMode, ControllerSafeState,
    ControllerStatusBit, EngineeringUnitGroup, ExceptionStatusBit, GasCalAttr, GasCalService,
    GasCalSubclass, SEMI_ATTR_SUBCLASS, SEMI_DEFAULT_CLASS_REVISION, SEMI_DIAG_TEST_DEVICE_MAX,
    SEMI_DIAG_TEST_DEVICE_MIN, SEMI_DIAG_TEST_MFG_MAX, SEMI_DIAG_TEST_MFG_MIN,
    SEMI_DIAG_TEST_STANDARD, SEMI_GAS_CAL_FULL_SCALE_BYTES, SEMI_GAS_CAL_LIST_ENTRY_BYTES,
    SEMI_SUP_CLASS_REVISION, SemiClassId, SensorAttr, SensorSafeState, SensorService,
    SensorStatusBit, SensorSubclass, SupervisorAttr, SupervisorDeviceStatus, SupervisorService,
};
use devicenet_core::protocol::{
    AckHandlerAttr, AckHandlerService, AssemblyAttr, CipClassAttr, CipClassId, CipDataType,
    CipGeneralStatus, CipInstanceId, CipService, ConnectionAttr, ConnectionInstanceType,
    ConnectionState, ConnectionWatchdogAction, DEVICENET_MAC_ID_MAX, DEVICENET_MAC_ID_OUT_OF_BOX,
    DeviceNetAdditionalStatus, DeviceNetAllocFlag, DeviceNetAttr, DeviceNetBoi, DeviceNetService,
    IDENTITY_STATUS_EXT_SHIFT, IdentityAttr, IdentityExtStatus, IdentityResetType,
    IdentityStatusBit, MessageRouterAttr, PredefinedConnectionInstance, UcmmService,
};
use devicenet_emfc::{
    DEVICE_TYPE as EMFC_DEVICE_TYPE, EmfcActuatorInstance, EmfcAssembly, EmfcControllerInstance,
    EmfcDeviceException0Bit, EmfcDeviceException1Bit, EmfcDeviceType, EmfcSensorInstance,
    SENSOR_INSTANCES as EMFC_SENSOR_COUNT, assembly_size as emfc_size,
};
use devicenet_mfc::{
    DEVICE_TYPE as MFC_DEVICE_TYPE, MfcActuatorInstance, MfcAssembly, MfcControllerInstance,
    MfcDeviceExceptionBit, MfcDeviceType, MfcSensorInstance, SENSOR_COUNT as MFC_SENSOR_COUNT,
    assembly_size as mfc_size,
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

fn header_path(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("include")
        .join(name)
}

#[test]
fn devicenet_cip_header_matches_rust_enums() {
    let c = parse_c_constants(&header_path("devicenet_cip.h"));

    let expected: Vec<(&str, i64)> = vec![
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
            "DN_CIP_SVC_SET_ATTRIBUTES_ALL",
            CipService::SetAttributesAll as i64,
        ),
        (
            "DN_CIP_SVC_GET_ATTRIBUTE_LIST",
            CipService::GetAttributeList as i64,
        ),
        (
            "DN_CIP_SVC_SET_ATTRIBUTE_LIST",
            CipService::SetAttributeList as i64,
        ),
        ("DN_CIP_SVC_RESET", CipService::Reset as i64),
        ("DN_CIP_SVC_START", CipService::Start as i64),
        ("DN_CIP_SVC_STOP", CipService::Stop as i64),
        ("DN_CIP_SVC_CREATE", CipService::Create as i64),
        ("DN_CIP_SVC_DELETE", CipService::Delete as i64),
        (
            "DN_CIP_SVC_MULTIPLE_SERVICE_PACKET",
            CipService::MultipleServicePacket as i64,
        ),
        (
            "DN_CIP_SVC_APPLY_ATTRIBUTES",
            CipService::ApplyAttributes as i64,
        ),
        (
            "DN_CIP_SVC_GET_ATTRIBUTE_SINGLE",
            CipService::GetAttributeSingle as i64,
        ),
        (
            "DN_CIP_SVC_SET_ATTRIBUTE_SINGLE",
            CipService::SetAttributeSingle as i64,
        ),
        (
            "DN_CIP_SVC_FIND_NEXT_OBJECT_INSTANCE",
            CipService::FindNextObjectInstance as i64,
        ),
        (
            "DN_CIP_SVC_ERROR_RESPONSE_BASE",
            CipService::ErrorResponseBase as i64,
        ),
        ("DN_CIP_SVC_RESTORE", CipService::Restore as i64),
        ("DN_CIP_SVC_SAVE", CipService::Save as i64),
        ("DN_CIP_SVC_NOP", CipService::Nop as i64),
        ("DN_CIP_SVC_GET_MEMBER", CipService::GetMember as i64),
        ("DN_CIP_SVC_SET_MEMBER", CipService::SetMember as i64),
        ("DN_CIP_SVC_INSERT_MEMBER", CipService::InsertMember as i64),
        ("DN_CIP_SVC_REMOVE_MEMBER", CipService::RemoveMember as i64),
        ("DN_CIP_SVC_GROUP_SYNC", CipService::GroupSync as i64),
        (
            "DN_CIP_SVC_GET_CONN_POINT_MEMBER_LIST",
            CipService::GetConnPointMemberList as i64,
        ),
        ("DN_CIP_SVC_REPLY_BIT", CipService::ReplyBit as i64),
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
        (
            "DN_DN_SVC_CLEAR_DIAGNOSTICS",
            DeviceNetService::ClearDiagnostics as i64,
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
        ("DN_CIP_STATUS_SUCCESS", CipGeneralStatus::Success as i64),
        (
            "DN_CIP_STATUS_CONNECTION_FAILURE",
            CipGeneralStatus::ConnectionFailure as i64,
        ),
        (
            "DN_CIP_STATUS_ATTRIBUTE_NOT_SUPPORTED",
            CipGeneralStatus::AttributeNotSupported as i64,
        ),
        (
            "DN_CIP_STATUS_SVC_NOT_SUPPORTED_FOR_PATH",
            CipGeneralStatus::SvcNotSupportedForPath as i64,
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
            "DN_DN_EXT_STATUS_RESOURCE_UNAVAILABLE",
            DeviceNetAdditionalStatus::ResourceUnavailable as i64,
        ),
        (
            "DN_DN_EXT_STATUS_NONE",
            DeviceNetAdditionalStatus::None as i64,
        ),
        ("DN_CIP_TYPE_UTIME", CipDataType::Utime as i64),
        ("DN_CIP_TYPE_INT", CipDataType::Int as i64),
        ("DN_CIP_TYPE_REAL", CipDataType::Real as i64),
        ("DN_CIP_TYPE_SHORT_STRING", CipDataType::ShortString as i64),
        ("DN_CIP_TYPE_NTIME", CipDataType::Ntime as i64),
        ("DN_CIP_CLASS_ATTR_REVISION", CipClassAttr::Revision as i64),
        (
            "DN_CIP_CLASS_ATTR_NUM_INSTANCES_UDINT",
            CipClassAttr::NumInstancesUdint as i64,
        ),
        ("DN_CIP_ID_ATTR_VENDOR_ID", IdentityAttr::VendorId as i64),
        (
            "DN_CIP_ID_ATTR_PROTECTION_MODE",
            IdentityAttr::ProtectionMode as i64,
        ),
        ("DN_CIP_ID_STATUS_OWNED", IdentityStatusBit::Owned as i64),
        (
            "DN_CIP_ID_STATUS_CONFIGURED",
            IdentityStatusBit::Configured as i64,
        ),
        (
            "DN_CIP_ID_STATUS_EXT_MASK",
            IdentityStatusBit::ExtMask as i64,
        ),
        (
            "DN_CIP_ID_STATUS_EXT_SHIFT",
            i64::from(IDENTITY_STATUS_EXT_SHIFT),
        ),
        (
            "DN_CIP_ID_STATUS_MAJOR_UNRECOV_FAULT",
            IdentityStatusBit::MajorUnrecovFault as i64,
        ),
        (
            "DN_CIP_ID_EXT_SELF_TESTING",
            IdentityExtStatus::SelfTesting as i64,
        ),
        ("DN_CIP_ID_EXT_NA", IdentityExtStatus::Na as i64),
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
        (
            "DN_CIP_MR_ATTR_ACTIVE_CONNECTIONS",
            MessageRouterAttr::ActiveConnections as i64,
        ),
        ("DN_DN_ATTR_MAC_ID", DeviceNetAttr::MacId as i64),
        (
            "DN_DN_ATTR_ACTIVE_NODE_TABLE",
            DeviceNetAttr::ActiveNodeTable as i64,
        ),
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
        ("DN_DN_MAC_ID_MAX", i64::from(DEVICENET_MAC_ID_MAX)),
        (
            "DN_DN_MAC_ID_OUT_OF_BOX",
            i64::from(DEVICENET_MAC_ID_OUT_OF_BOX),
        ),
        ("DN_CIP_ASM_ATTR_DATA", AssemblyAttr::Data as i64),
        ("DN_CIP_ASM_ATTR_SIZE", AssemblyAttr::Size as i64),
        ("DN_CIP_CONN_ATTR_STATE", ConnectionAttr::State as i64),
        (
            "DN_CIP_CONN_ATTR_BINDING_LIST",
            ConnectionAttr::BindingList as i64,
        ),
        (
            "DN_CIP_CONN_STATE_NON_EXISTENT",
            ConnectionState::NonExistent as i64,
        ),
        (
            "DN_CIP_CONN_STATE_WAITING_FOR_ID",
            ConnectionState::WaitingForId as i64,
        ),
        ("DN_CIP_CONN_STATE_CLOSING", ConnectionState::Closing as i64),
        (
            "DN_CIP_CONN_TYPE_EXPLICIT",
            ConnectionInstanceType::Explicit as i64,
        ),
        (
            "DN_CIP_CONN_TYPE_CIP_BRIDGED",
            ConnectionInstanceType::CipBridged as i64,
        ),
        (
            "DN_CIP_CONN_WTA_TIMED_OUT",
            ConnectionWatchdogAction::TimedOut as i64,
        ),
        (
            "DN_CIP_CONN_WTA_DEFERRED_DELETE",
            ConnectionWatchdogAction::DeferredDelete as i64,
        ),
        ("DN_CIP_ACK_ATTR_ACK_TIMER", AckHandlerAttr::AckTimer as i64),
        (
            "DN_CIP_ACK_ATTR_DATA_WITH_ACK_PATH_LIST_SIZE",
            AckHandlerAttr::DataWithAckPathListSize as i64,
        ),
        (
            "DN_CIP_ACK_ATTR_DATA_WITH_ACK_PATH_LIST",
            AckHandlerAttr::DataWithAckPathList as i64,
        ),
    ];

    for (name, val) in expected {
        assert_eq!(c.get(name).copied(), Some(val), "mismatch for {name}");
    }
    assert!(
        !c.keys().any(|k| k.contains("MASTER_MAC")),
        "non-standard MASTER_MAC must not exist in devicenet_cip.h"
    );
}

#[test]
fn devicenet_semiconductor_header_matches_rust_enums() {
    let c = parse_c_constants(&header_path("devicenet_semiconductor.h"));

    let expected: Vec<(&str, i64)> = vec![
        ("DN_SEMI_CLASS_SUPERVISOR", SemiClassId::Supervisor as i64),
        ("DN_SEMI_CLASS_SENSOR", SemiClassId::Sensor as i64),
        ("DN_SEMI_CLASS_ACTUATOR", SemiClassId::Actuator as i64),
        ("DN_SEMI_CLASS_CONTROLLER", SemiClassId::Controller as i64),
        (
            "DN_SEMI_CLASS_GAS_CALIBRATION",
            SemiClassId::GasCalibration as i64,
        ),
        ("DN_SEMI_ATTR_SUBCLASS", i64::from(SEMI_ATTR_SUBCLASS)),
        (
            "DN_SEMI_SUP_CLASS_REVISION",
            i64::from(SEMI_SUP_CLASS_REVISION),
        ),
        (
            "DN_SEMI_DEFAULT_CLASS_REVISION",
            i64::from(SEMI_DEFAULT_CLASS_REVISION),
        ),
        ("DN_SEMI_DATA_TYPE_INT", DataType::Int as i64),
        ("DN_SEMI_DATA_TYPE_REAL", DataType::Real as i64),
        ("DN_SEMI_SUP_SVC_RESET", SupervisorService::Reset as i64),
        (
            "DN_SEMI_SUP_SVC_PERFORM_DIAGNOSTICS",
            SupervisorService::PerformDiagnostics as i64,
        ),
        (
            "DN_SEMI_DIAG_TEST_STANDARD",
            i64::from(SEMI_DIAG_TEST_STANDARD),
        ),
        (
            "DN_SEMI_DIAG_TEST_DEVICE_MIN",
            i64::from(SEMI_DIAG_TEST_DEVICE_MIN),
        ),
        (
            "DN_SEMI_DIAG_TEST_DEVICE_MAX",
            i64::from(SEMI_DIAG_TEST_DEVICE_MAX),
        ),
        (
            "DN_SEMI_DIAG_TEST_MFG_MIN",
            i64::from(SEMI_DIAG_TEST_MFG_MIN),
        ),
        (
            "DN_SEMI_DIAG_TEST_MFG_MAX",
            i64::from(SEMI_DIAG_TEST_MFG_MAX),
        ),
        (
            "DN_SEMI_SUP_ATTR_DEVICE_STATUS",
            SupervisorAttr::DeviceStatus as i64,
        ),
        ("DN_SEMI_SUP_ATTR_RECIPE", SupervisorAttr::Recipe as i64),
        (
            "DN_SEMI_DEV_STATUS_UNDEFINED",
            SupervisorDeviceStatus::Undefined as i64,
        ),
        (
            "DN_SEMI_DEV_STATUS_CRITICAL_FAULT",
            SupervisorDeviceStatus::CriticalFault as i64,
        ),
        (
            "DN_SEMI_EXC_STATUS_ALARM_COMMON",
            ExceptionStatusBit::AlarmCommon as i64,
        ),
        (
            "DN_SEMI_EXC_STATUS_EXPANDED",
            ExceptionStatusBit::Expanded as i64,
        ),
        (
            "DN_SEMI_COMMON_EXC0_DIAGNOSTIC",
            CommonException0Bit::Diagnostic as i64,
        ),
        (
            "DN_SEMI_COMMON_EXC1_RESET",
            CommonException1Bit::Reset as i64,
        ),
        (
            "DN_SEMI_SENSOR_SVC_ZERO_ADJUST",
            SensorService::ZeroAdjust as i64,
        ),
        (
            "DN_SEMI_SENSOR_SVC_GAIN_ADJUST",
            SensorService::GainAdjust as i64,
        ),
        (
            "DN_SEMI_SENSOR_ATTR_CALIBRATION_INSTANCE",
            SensorAttr::CalibrationInstance as i64,
        ),
        (
            "DN_SEMI_SENSOR_ATTR_FLOW_TOTALIZER",
            SensorAttr::FlowTotalizer as i64,
        ),
        (
            "DN_SEMI_SENSOR_STATUS_HIGH_ALARM",
            SensorStatusBit::HighAlarm as i64,
        ),
        (
            "DN_SEMI_SENSOR_SAFE_STATE_CONTINUE_SENSING",
            SensorSafeState::ContinueSensing as i64,
        ),
        (
            "DN_SEMI_SENSOR_SUBCLASS_FLOW_DIAGNOSTICS",
            SensorSubclass::FlowDiagnostics as i64,
        ),
        (
            "DN_SEMI_ACTUATOR_ATTR_ALARM_ENABLE",
            ActuatorAttr::AlarmEnable as i64,
        ),
        (
            "DN_SEMI_ACTUATOR_ATTR_WARNING_ENABLE",
            ActuatorAttr::WarningEnable as i64,
        ),
        (
            "DN_SEMI_ACTUATOR_ATTR_SAFE_STATE",
            ActuatorAttr::SafeState as i64,
        ),
        (
            "DN_SEMI_ACTUATOR_STATUS_LOW_WARNING",
            ActuatorStatusBit::LowWarning as i64,
        ),
        (
            "DN_SEMI_ACTUATOR_OVERRIDE_SAFE_STATE",
            ActuatorOverride::SafeState as i64,
        ),
        (
            "DN_SEMI_ACTUATOR_SAFE_STATE_USE_SAFE_VALUE",
            ActuatorSafeState::UseSafeValue as i64,
        ),
        (
            "DN_SEMI_CONTROLLER_ATTR_CV_DATA_TYPE",
            ControllerAttr::CvDataType as i64,
        ),
        (
            "DN_SEMI_CONTROLLER_ATTR_CONTROL_VARIABLE",
            ControllerAttr::ControlVariable as i64,
        ),
        (
            "DN_SEMI_CONTROLLER_STATUS_WARNING_EXCEPTION",
            ControllerStatusBit::WarningException as i64,
        ),
        (
            "DN_SEMI_CONTROLLER_MODE_SAFE_STATE",
            ControllerControlMode::SafeState as i64,
        ),
        (
            "DN_SEMI_CONTROLLER_SAFE_STATE_USE_SAFE_VALUE",
            ControllerSafeState::UseSafeValue as i64,
        ),
        (
            "DN_SEMI_GAS_CAL_SVC_GET_ALL_INSTANCES",
            GasCalService::GetAllInstances as i64,
        ),
        (
            "DN_SEMI_GAS_CAL_ATTR_GAS_STD_NUMBER",
            GasCalAttr::GasStdNumber as i64,
        ),
        (
            "DN_SEMI_GAS_CAL_ATTR_CALIBRATION_TEMPERATURE",
            GasCalAttr::CalibrationTemperature as i64,
        ),
        (
            "DN_SEMI_GAS_CAL_SUBCLASS_STD_TP",
            GasCalSubclass::StdTp as i64,
        ),
        (
            "DN_SEMI_GAS_CAL_FULL_SCALE_BYTES",
            SEMI_GAS_CAL_FULL_SCALE_BYTES as i64,
        ),
        (
            "DN_SEMI_GAS_CAL_LIST_ENTRY_BYTES",
            SEMI_GAS_CAL_LIST_ENTRY_BYTES as i64,
        ),
        (
            "DN_SEMI_ENGUNIT_GROUP_FLOW",
            EngineeringUnitGroup::Flow as i64,
        ),
        (
            "DN_SEMI_ENGUNIT_GROUP_VOLTAGE",
            EngineeringUnitGroup::Voltage as i64,
        ),
    ];

    for (name, val) in expected {
        assert_eq!(c.get(name).copied(), Some(val), "mismatch for {name}");
    }
    assert!(
        c.keys().all(|k| k.starts_with("DN_SEMI_")),
        "unexpected non-DN_SEMI_* symbol in devicenet_semiconductor.h: {:?}",
        c.keys()
            .filter(|k| !k.starts_with("DN_SEMI_"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn devicenet_mfc_and_emfc_headers_match_rust_enums_and_have_no_collisions() {
    let cip = parse_c_constants(&header_path("devicenet_cip.h"));
    let semi = parse_c_constants(&header_path("devicenet_semiconductor.h"));
    let mfc = parse_c_constants(&header_path("devicenet_mfc.h"));
    let emfc = parse_c_constants(&header_path("devicenet_emfc.h"));

    let mfc_expected = [
        ("DN_DEV_TYPE_MFC", i64::from(MFC_DEVICE_TYPE)),
        ("DN_MFC_DEVICE_TYPE_MFC", MfcDeviceType::Mfc as i64),
        ("DN_MFC_SENSOR_COUNT", i64::from(MFC_SENSOR_COUNT)),
        (
            "DN_MFC_SENSOR_INSTANCE_FLOW",
            MfcSensorInstance::Flow as i64,
        ),
        (
            "DN_MFC_ACTUATOR_INSTANCE_VALVE",
            MfcActuatorInstance::Valve as i64,
        ),
        (
            "DN_MFC_CONTROLLER_INSTANCE_FLOW",
            MfcControllerInstance::Flow as i64,
        ),
        ("DN_MFC_ASM_INPUT_FLOW", MfcAssembly::InputFlow as i64),
        (
            "DN_MFC_ASM_INPUT_STATUS_FLOW",
            MfcAssembly::InputStatusFlow as i64,
        ),
        (
            "DN_MFC_ASM_INPUT_EXTENDED",
            MfcAssembly::InputExtended as i64,
        ),
        (
            "DN_MFC_ASM_OUTPUT_SETPOINT",
            MfcAssembly::OutputSetpoint as i64,
        ),
        (
            "DN_MFC_ASM_OUTPUT_OVERRIDE_SETPOINT",
            MfcAssembly::OutputOverrideSetpoint as i64,
        ),
        (
            "DN_MFC_ASM_INPUT_REAL_STATUS_FLOW",
            MfcAssembly::InputRealStatusFlow as i64,
        ),
        (
            "DN_MFC_ASM_INPUT_REAL_EXTENDED",
            MfcAssembly::InputRealExtended as i64,
        ),
        (
            "DN_MFC_ASM_OUTPUT_REAL_SETPOINT",
            MfcAssembly::OutputRealSetpoint as i64,
        ),
        (
            "DN_MFC_ASM_OUTPUT_REAL_OVERRIDE_SETPOINT",
            MfcAssembly::OutputRealOverrideSetpoint as i64,
        ),
        ("DN_MFC_ASM_SIZE_INPUT_2", mfc_size::SIZE_INPUT_2 as i64),
        ("DN_MFC_ASM_SIZE_INPUT_6", mfc_size::SIZE_INPUT_6 as i64),
        ("DN_MFC_ASM_SIZE_OUTPUT_7", mfc_size::SIZE_OUTPUT_7 as i64),
        ("DN_MFC_ASM_SIZE_OUTPUT_8", mfc_size::SIZE_OUTPUT_8 as i64),
        ("DN_MFC_ASM_SIZE_INPUT_14", mfc_size::SIZE_INPUT_14 as i64),
        ("DN_MFC_ASM_SIZE_INPUT_18", mfc_size::SIZE_INPUT_18 as i64),
        ("DN_MFC_ASM_SIZE_OUTPUT_19", mfc_size::SIZE_OUTPUT_19 as i64),
        ("DN_MFC_ASM_SIZE_OUTPUT_20", mfc_size::SIZE_OUTPUT_20 as i64),
        (
            "DN_MFC_DEV_EXC_READING_VALID",
            MfcDeviceExceptionBit::ReadingValid as i64,
        ),
        (
            "DN_MFC_DEV_EXC_VALVE_HIGH",
            MfcDeviceExceptionBit::ValveHigh as i64,
        ),
    ];
    for (name, val) in mfc_expected {
        assert_eq!(mfc.get(name).copied(), Some(val), "mismatch for {name}");
    }

    let emfc_expected = [
        ("DN_DEV_TYPE_EMFC", i64::from(EMFC_DEVICE_TYPE)),
        ("DN_EMFC_DEVICE_TYPE_EMFC", EmfcDeviceType::Emfc as i64),
        ("DN_EMFC_SENSOR_COUNT", i64::from(EMFC_SENSOR_COUNT)),
        (
            "DN_EMFC_SENSOR_INSTANCE_FLOW",
            EmfcSensorInstance::Flow as i64,
        ),
        (
            "DN_EMFC_SENSOR_INSTANCE_PRESSURE",
            EmfcSensorInstance::Pressure as i64,
        ),
        (
            "DN_EMFC_SENSOR_INSTANCE_TEMPERATURE",
            EmfcSensorInstance::Temperature as i64,
        ),
        (
            "DN_EMFC_ACTUATOR_INSTANCE_VALVE",
            EmfcActuatorInstance::Valve as i64,
        ),
        (
            "DN_EMFC_CONTROLLER_INSTANCE_FLOW",
            EmfcControllerInstance::Flow as i64,
        ),
        (
            "DN_EMFC_ASM_INPUT_REAL_STATUS_FLOW",
            EmfcAssembly::InputRealStatusFlow as i64,
        ),
        (
            "DN_EMFC_ASM_INPUT_FLOW_PRESSURE_TEMP",
            EmfcAssembly::InputFlowPressureTemp as i64,
        ),
        (
            "DN_EMFC_ASM_INPUT_REAL_FLOW_PRESSURE_TEMP",
            EmfcAssembly::InputRealFlowPressureTemp as i64,
        ),
        ("DN_EMFC_ASM_SIZE_INPUT_14", emfc_size::SIZE_INPUT_14 as i64),
        ("DN_EMFC_ASM_SIZE_INPUT_21", emfc_size::SIZE_INPUT_21 as i64),
        ("DN_EMFC_ASM_SIZE_INPUT_23", emfc_size::SIZE_INPUT_23 as i64),
        ("DN_EMFC_ASM_SIZE_INPUT_25", emfc_size::SIZE_INPUT_25 as i64),
        (
            "DN_EMFC_DEV_EXC0_FLOW_NOT_READING_VALID",
            EmfcDeviceException0Bit::FlowNotReadingValid as i64,
        ),
        (
            "DN_EMFC_DEV_EXC1_TEMP_NOT_READING_VALID",
            EmfcDeviceException1Bit::TempNotReadingValid as i64,
        ),
    ];
    for (name, val) in emfc_expected {
        assert_eq!(emfc.get(name).copied(), Some(val), "mismatch for {name}");
    }

    // Verify Assembly 14 (5B REAL) vs Assembly 21 (7B INT) are strictly spec-accurate.
    assert_eq!(emfc["DN_EMFC_ASM_INPUT_REAL_STATUS_FLOW"], 14);
    assert_eq!(emfc["DN_EMFC_ASM_SIZE_INPUT_14"], 5);
    assert_eq!(emfc["DN_EMFC_ASM_INPUT_FLOW_PRESSURE_TEMP"], 21);
    assert_eq!(emfc["DN_EMFC_ASM_SIZE_INPUT_21"], 7);

    // Ensure expected prefix discipline and zero symbol collisions across all 4 generated headers.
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
                "duplicate symbol {key} across generated headers"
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
