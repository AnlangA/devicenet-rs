/* Standard CIP / DeviceNet / Semiconductor / MFC / EMFC enum parity test (C99 & C11). */
#include "devicenet.h"
#include "devicenet_cip.h"
#include "devicenet_semiconductor.h"
#include "devicenet_mfc.h"
#include "devicenet_emfc.h"

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(DN_CIP_CLASS_IDENTITY == 0x01, "Identity class ID");
_Static_assert(DN_CIP_CLASS_MESSAGE_ROUTER == 0x02, "Message Router class ID");
_Static_assert(DN_CIP_CLASS_DEVICE_NET == 0x03, "DeviceNet class ID");
_Static_assert(DN_CIP_CLASS_ASSEMBLY == 0x04, "Assembly class ID");
_Static_assert(DN_CIP_CLASS_CONNECTION == 0x05, "Connection class ID");
_Static_assert(DN_CIP_CLASS_CONNECTION_MANAGER == 0x06, "Connection Manager class ID");
_Static_assert(DN_CIP_CLASS_ACK_HANDLER == 0x2B, "Ack Handler class ID");

_Static_assert(DN_CIP_ACK_ATTR_DATA_WITH_ACK_PATH_LIST_SIZE == 6, "0x2B attr 6");
_Static_assert(DN_CIP_ACK_ATTR_DATA_WITH_ACK_PATH_LIST == 7, "0x2B attr 7");

_Static_assert(DN_SEMI_CLASS_SUPERVISOR == 0x30, "Supervisor class ID");
_Static_assert(DN_SEMI_CLASS_SENSOR == 0x31, "Sensor class ID");
_Static_assert(DN_SEMI_CLASS_ACTUATOR == 0x32, "Actuator class ID");
_Static_assert(DN_SEMI_CLASS_CONTROLLER == 0x33, "Controller class ID");
_Static_assert(DN_SEMI_CLASS_GAS_CALIBRATION == 0x34, "Gas Calibration class ID");

_Static_assert(DN_SEMI_ACTUATOR_ATTR_ALARM_ENABLE == 8, "0x32 attr 8 Alarm_Enable");
_Static_assert(DN_SEMI_ACTUATOR_ATTR_WARNING_ENABLE == 9, "0x32 attr 9 Warning_Enable");
_Static_assert(DN_SEMI_CONTROLLER_ATTR_CV_DATA_TYPE == 8, "0x33 attr 8 CV_Data_Type");
_Static_assert(DN_SEMI_CONTROLLER_ATTR_CONTROL_VARIABLE == 9, "0x33 attr 9 Control_Variable");

_Static_assert(DN_DEV_TYPE_MFC == 0x1A, "MFC device type");
_Static_assert(DN_MFC_SENSOR_COUNT == 1, "MFC sensor count");
_Static_assert(DN_MFC_ASM_INPUT_REAL_STATUS_FLOW == 14, "MFC asm 14");
_Static_assert(DN_MFC_ASM_SIZE_INPUT_14 == 5, "MFC asm 14 size");

_Static_assert(DN_DEV_TYPE_EMFC == 0x27, "EMFC device type");
_Static_assert(DN_EMFC_SENSOR_COUNT == 3, "EMFC sensor count");
_Static_assert(DN_EMFC_SENSOR_INSTANCE_FLOW == 1, "EMFC sensor 1");
_Static_assert(DN_EMFC_SENSOR_INSTANCE_PRESSURE == 2, "EMFC sensor 2");
_Static_assert(DN_EMFC_SENSOR_INSTANCE_TEMPERATURE == 3, "EMFC sensor 3");
_Static_assert(DN_EMFC_ASM_INPUT_REAL_STATUS_FLOW == 14, "EMFC asm 14 is REAL Status+Flow");
_Static_assert(DN_EMFC_ASM_SIZE_INPUT_14 == 5, "EMFC asm 14 size is 5B");
_Static_assert(DN_EMFC_ASM_INPUT_FLOW_PRESSURE_TEMP == 21, "EMFC asm 21 is INT Flow+Pressure+Temp");
_Static_assert(DN_EMFC_ASM_SIZE_INPUT_21 == 7, "EMFC asm 21 size is 7B");
_Static_assert(DN_EMFC_ASM_INPUT_REAL_FLOW_PRESSURE_TEMP == 23, "EMFC asm 23 is REAL Flow+Pressure+Temp");
_Static_assert(DN_EMFC_ASM_SIZE_INPUT_23 == 13, "EMFC asm 23 size is 13B");

_Static_assert(DN_CIP_ID_EXT_MAJOR_FAULT == 5, "Identity ext status major fault");
_Static_assert(DN_CIP_ID_EXT_NOT_APPLICABLE == 8, "Identity ext status not applicable");
_Static_assert(DN_MFC_DEV_EXC_READING_NOT_VALID == 0x01, "MFC reading not valid bit");
_Static_assert(DN_DN_EXT_STATUS_MULTICAST_NO_CONSUMED_ID == 5, "DeviceNet multicast ext status");
_Static_assert(DN_DN_EXT_STATUS_PIT_EXCEEDS_EPR == 0x11, "DeviceNet PIT exceeds EPR");
_Static_assert(sizeof(dn_can_frame_t) == 12u, "dn_can_frame_t layout");
_Static_assert(sizeof(dn_request_t) == 8u, "dn_request_t layout");
_Static_assert(sizeof(dn_nv_key_t) == 6u, "dn_nv_key_t layout");
_Static_assert(sizeof(dn_indicator_status_t) == 5u, "dn_indicator_status_t layout");
_Static_assert(sizeof(dn_standard_value_t) == 68u, "dn_standard_value_t layout");
#endif

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)

typedef struct {
    uint8_t data_type;
} enum_plant_t;

static dn_cip_status_t mfc_read_int(void *ctx, dn_mfc_int_inputs_t *out) {
    (void)ctx;
    out->status = DN_SEMI_EXC_STATUS_ALARM_COMMON;
    out->override_mode = DN_SEMI_ACTUATOR_OVERRIDE_NORMAL;
    out->flow = 100;
    out->setpoint = 200;
    out->valve = 300;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t mfc_read_real(void *ctx, dn_mfc_real_inputs_t *out) {
    (void)ctx;
    out->status = DN_SEMI_EXC_STATUS_WARNING_DEVICE;
    out->override_mode = DN_SEMI_ACTUATOR_OVERRIDE_NORMAL;
    out->flow = 1.5f;
    out->setpoint = 2.5f;
    out->valve = 0.5f;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t emfc_read_int(void *ctx, dn_emfc_int_inputs_t *out) {
    (void)ctx;
    out->base.status = DN_SEMI_EXC_STATUS_ALARM_DEVICE;
    out->base.override_mode = DN_SEMI_ACTUATOR_OVERRIDE_NORMAL;
    out->base.flow = 123;
    out->base.setpoint = 456;
    out->base.valve = 789;
    out->pressure = 101;
    out->temperature = 25;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t emfc_read_real(void *ctx, dn_emfc_real_inputs_t *out) {
    (void)ctx;
    out->base.status = DN_SEMI_EXC_STATUS_WARNING_COMMON;
    out->base.override_mode = DN_SEMI_ACTUATOR_OVERRIDE_NORMAL;
    out->base.flow = 3.5f;
    out->base.setpoint = 4.5f;
    out->base.valve = 0.25f;
    out->pressure = 14.7f;
    out->temperature = 22.5f;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t apply_int_stub(void *ctx, const dn_int_output_update_t *u) {
    (void)ctx;
    (void)u;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t apply_real_stub(void *ctx, const dn_real_output_update_t *u) {
    (void)ctx;
    (void)u;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t read_std(void *ctx, dn_standard_key_t key, dn_standard_value_t *val) {
    const enum_plant_t *p = (const enum_plant_t *)ctx;
    if (key.class_id == DN_SEMI_CLASS_SENSOR &&
        key.instance_id == DN_EMFC_SENSOR_INSTANCE_FLOW &&
        key.attribute_id == DN_SEMI_SENSOR_ATTR_DATA_TYPE) {
        val->kind = DN_STANDARD_USINT;
        val->data.usint_val = p->data_type;
        return DN_CIP_STATUS_SUCCESS;
    }
    return DN_CIP_STATUS_ATTRIBUTE_NOT_SUPPORTED;
}

static int test_mfc_standard_enums(void) {
    static dn_device_storage_t mfc = DN_STORAGE_INIT;
    enum_plant_t plant = { DN_CIP_TYPE_INT };
    const dn_device_config_t cfg = {
        .serial_number = 0x10001u,
        .vendor_id = 0x0715u,
        .product_code = 1u,
        .major_revision = 1u,
        .minor_revision = 0u,
        .mac_id = 2u,
        .baud_rate = DN_BAUD_500K
    };
    const dn_mfc_hooks_t hooks = {
        .ctx = &plant,
        .capabilities = DN_PROFILE_CAP_ACTUATOR | DN_PROFILE_CAP_REAL,
        .read_int_inputs = mfc_read_int,
        .apply_int_outputs = apply_int_stub,
        .read_real_inputs = mfc_read_real,
        .apply_real_outputs = apply_real_stub,
        .read_standard = read_std,
    };
    uint8_t buf[32];
    size_t written = 0u;

    CHECK(dn_mfc_init(&mfc, sizeof mfc, &cfg, NULL, &hooks) == DN_OK);

    {
        const dn_request_t req_dev_type = {
            DN_CIP_CLASS_IDENTITY,
            DN_CIP_INSTANCE_DEFAULT,
            DN_CIP_ID_ATTR_DEVICE_TYPE,
            DN_CIP_SVC_GET_ATTRIBUTE_SINGLE,
            1u
        };
        CHECK(dn_device_dispatch(&mfc, &req_dev_type, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
        CHECK(written == 2u && ((uint16_t)buf[0] | ((uint16_t)buf[1] << 8)) == DN_DEV_TYPE_MFC);
    }

    {
        const dn_request_t req_asm14_size = {
            DN_CIP_CLASS_ASSEMBLY,
            DN_MFC_ASM_INPUT_REAL_STATUS_FLOW,
            DN_CIP_ASM_ATTR_SIZE,
            DN_CIP_SVC_GET_ATTRIBUTE_SINGLE,
            1u
        };
        CHECK(dn_device_dispatch(&mfc, &req_asm14_size, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
        CHECK(written == 2u &&
              ((uint16_t)buf[0] | ((uint16_t)buf[1] << 8)) == DN_MFC_ASM_SIZE_INPUT_14);
    }

    CHECK(dn_device_deinit(&mfc) == DN_OK);
    return 0;
}

static int test_emfc_standard_enums(void) {
    static dn_device_storage_t emfc = DN_STORAGE_INIT;
    enum_plant_t plant = { DN_CIP_TYPE_INT };
    const dn_device_config_t cfg = {
        .serial_number = 0x20002u,
        .vendor_id = 0x0715u,
        .product_code = 2u,
        .major_revision = 1u,
        .minor_revision = 0u,
        .mac_id = 3u,
        .baud_rate = DN_BAUD_500K
    };
    const dn_emfc_hooks_t hooks = {
        .ctx = &plant,
        .capabilities = DN_PROFILE_CAP_EMFC_DEFAULT | DN_PROFILE_CAP_REAL,
        .read_int_inputs = emfc_read_int,
        .apply_int_outputs = apply_int_stub,
        .read_real_inputs = emfc_read_real,
        .apply_real_outputs = apply_real_stub,
        .read_standard = read_std,
    };
    uint8_t buf[32];
    size_t written = 0u;

    CHECK(dn_emfc_init(&emfc, sizeof emfc, &cfg, NULL, &hooks) == DN_OK);

    /* Identity Device Type == 0x27 */
    {
        const dn_request_t req_dev_type = {
            DN_CIP_CLASS_IDENTITY,
            DN_CIP_INSTANCE_DEFAULT,
            DN_CIP_ID_ATTR_DEVICE_TYPE,
            DN_CIP_SVC_GET_ATTRIBUTE_SINGLE,
            1u
        };
        CHECK(dn_device_dispatch(&emfc, &req_dev_type, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
        CHECK(written == 2u && ((uint16_t)buf[0] | ((uint16_t)buf[1] << 8)) == DN_DEV_TYPE_EMFC);
    }

    /* Sensor Class Max_Instance == DN_EMFC_SENSOR_COUNT (3) */
    {
        const dn_request_t req_max_sensor = {
            DN_SEMI_CLASS_SENSOR,
            DN_CIP_INSTANCE_CLASS,
            DN_CIP_CLASS_ATTR_MAX_INSTANCE,
            DN_CIP_SVC_GET_ATTRIBUTE_SINGLE,
            1u
        };
        CHECK(dn_device_dispatch(&emfc, &req_max_sensor, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
        CHECK(written == 2u && ((uint16_t)buf[0] | ((uint16_t)buf[1] << 8)) == DN_EMFC_SENSOR_COUNT);
    }

    /* EMFC Assembly 14 = REAL Status + Flow (5B), Assembly 21 = INT Flow+Pressure+Temp (7B) */
    {
        const dn_request_t req_asm14_size = {
            DN_CIP_CLASS_ASSEMBLY,
            DN_EMFC_ASM_INPUT_REAL_STATUS_FLOW,
            DN_CIP_ASM_ATTR_SIZE,
            DN_CIP_SVC_GET_ATTRIBUTE_SINGLE,
            1u
        };
        const dn_request_t req_asm14_data = {
            DN_CIP_CLASS_ASSEMBLY,
            DN_EMFC_ASM_INPUT_REAL_STATUS_FLOW,
            DN_CIP_ASM_ATTR_DATA,
            DN_CIP_SVC_GET_ATTRIBUTE_SINGLE,
            1u
        };
        const dn_request_t req_asm21_size = {
            DN_CIP_CLASS_ASSEMBLY,
            DN_EMFC_ASM_INPUT_FLOW_PRESSURE_TEMP,
            DN_CIP_ASM_ATTR_SIZE,
            DN_CIP_SVC_GET_ATTRIBUTE_SINGLE,
            1u
        };
        const dn_request_t req_asm21_data = {
            DN_CIP_CLASS_ASSEMBLY,
            DN_EMFC_ASM_INPUT_FLOW_PRESSURE_TEMP,
            DN_CIP_ASM_ATTR_DATA,
            DN_CIP_SVC_GET_ATTRIBUTE_SINGLE,
            1u
        };
        CHECK(dn_device_dispatch(&emfc, &req_asm14_size, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
        CHECK(written == 2u &&
              ((uint16_t)buf[0] | ((uint16_t)buf[1] << 8)) == DN_EMFC_ASM_SIZE_INPUT_14);
        CHECK(dn_device_dispatch(&emfc, &req_asm14_data, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
        CHECK(written == DN_EMFC_ASM_SIZE_INPUT_14 && buf[0] == DN_SEMI_EXC_STATUS_WARNING_COMMON);

        CHECK(dn_device_dispatch(&emfc, &req_asm21_size, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
        CHECK(written == 2u &&
              ((uint16_t)buf[0] | ((uint16_t)buf[1] << 8)) == DN_EMFC_ASM_SIZE_INPUT_21);
        CHECK(dn_device_dispatch(&emfc, &req_asm21_data, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
        CHECK(written == DN_EMFC_ASM_SIZE_INPUT_21 && buf[0] == DN_SEMI_EXC_STATUS_ALARM_DEVICE);
        CHECK(buf[1] == 123u && buf[3] == 101u && buf[5] == 25u);
    }

    /* 0x33 Controller attrs 8 (CV_Data_Type) & 9 (Control_Variable) return AttributeNotSupported */
    {
        const dn_request_t req_cv_dt = {
            DN_SEMI_CLASS_CONTROLLER,
            DN_EMFC_CONTROLLER_INSTANCE_FLOW,
            DN_SEMI_CONTROLLER_ATTR_CV_DATA_TYPE,
            DN_CIP_SVC_GET_ATTRIBUTE_SINGLE,
            1u
        };
        const dn_request_t req_cv = {
            DN_SEMI_CLASS_CONTROLLER,
            DN_EMFC_CONTROLLER_INSTANCE_FLOW,
            DN_SEMI_CONTROLLER_ATTR_CONTROL_VARIABLE,
            DN_CIP_SVC_GET_ATTRIBUTE_SINGLE,
            1u
        };
        CHECK(dn_device_dispatch(&emfc, &req_cv_dt, NULL, 0u, buf, sizeof buf, &written) ==
              DN_CIP_STATUS_ATTRIBUTE_NOT_SUPPORTED);
        CHECK(dn_device_dispatch(&emfc, &req_cv, NULL, 0u, buf, sizeof buf, &written) ==
              DN_CIP_STATUS_ATTRIBUTE_NOT_SUPPORTED);
    }

    /* 0x31/1/3 Data_Type defaults to DN_CIP_TYPE_INT (0xC3) and matches DN_SEMI_DATA_TYPE_INT */
    {
        const dn_request_t req_dt = {
            DN_SEMI_CLASS_SENSOR,
            DN_EMFC_SENSOR_INSTANCE_FLOW,
            DN_SEMI_SENSOR_ATTR_DATA_TYPE,
            DN_CIP_SVC_GET_ATTRIBUTE_SINGLE,
            1u
        };
        CHECK(dn_device_dispatch(&emfc, &req_dt, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
        CHECK(written == 1u && buf[0] == DN_CIP_TYPE_INT && buf[0] == DN_SEMI_DATA_TYPE_INT);
    }

    CHECK(dn_device_deinit(&emfc) == DN_OK);
    return 0;
}

int main(void) {
    int rc = test_mfc_standard_enums();
    if (!rc) {
        rc = test_emfc_standard_enums();
    }
    return rc;
}
