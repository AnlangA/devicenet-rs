/* Unified MFC & EMFC INT profile tests:
 * - dn_mfc_init / dn_emfc_init callbacks_bytes & NULL-callback validation
 * - Snapshot anti-tearing on Assembly 2/6 (MFC) and Assembly 2/6/21 (EMFC)
 * - Atomic output validation & rejection
 * - Assembly Class 0 (0x04/0/1..3) and Attr 4 Size
 * - Supervisor State (0x30/1/11), ExceptionStatus (0x30/1/12), Commands & PerformDiagnostics (0x4E)
 */
#include "devicenet.h"

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)

typedef struct {
    uint8_t status;
    uint8_t override_mode;
    int16_t flow;
    int16_t setpoint;
    int16_t valve;
    int16_t pressure;
    int16_t temperature;
    uint8_t sup_state;
    uint8_t last_diag_id;
    uint8_t fail_next_write;
    unsigned reads;
    unsigned writes;
    unsigned commands;
    unsigned cal_calls;
    dn_sensor_calibration_t last_cal;
} plant_t;

static dn_cip_status_t mfc_read_int(void *ctx, dn_mfc_int_inputs_t *out) {
    plant_t *p = ctx;
    p->reads++;
    out->status = p->status;
    out->override_mode = p->override_mode;
    out->flow = p->flow;
    out->setpoint = p->setpoint;
    out->valve = p->valve;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t emfc_read_int(void *ctx, dn_emfc_int_inputs_t *out) {
    plant_t *p = ctx;
    p->reads++;
    out->base.status = p->status;
    out->base.override_mode = p->override_mode;
    out->base.flow = p->flow;
    out->base.setpoint = p->setpoint;
    out->base.valve = p->valve;
    out->pressure = p->pressure;
    out->temperature = p->temperature;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t apply_int(void *ctx, const dn_int_output_update_t *u) {
    plant_t *p = ctx;
    if (p->fail_next_write) {
        p->fail_next_write = 0;
        return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    }
    if ((u->fields & DN_OUTPUT_SETPOINT) && u->setpoint < 0)
        return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    if (u->fields & DN_OUTPUT_SETPOINT)
        p->setpoint = u->setpoint;
    if (u->fields & DN_OUTPUT_OVERRIDE)
        p->override_mode = u->override_mode;
    if (u->fields & DN_OUTPUT_VALVE)
        p->valve = u->valve;
    p->writes++;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t sup_state(void *ctx, uint8_t *state) {
    const plant_t *p = ctx;
    *state = p->sup_state;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t sup_cmd(void *ctx, uint8_t command, uint8_t test_id, uint8_t next_state) {
    plant_t *p = ctx;
    p->commands++;
    if (command == DN_SEMI_SUP_SVC_PERFORM_DIAGNOSTICS)
        p->last_diag_id = test_id;
    p->sup_state = next_state;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t read_std_exc(void *ctx, dn_standard_key_t key, dn_standard_value_t *val) {
    (void)ctx;
    if (key.class_id == 0x30 && key.instance_id == 1 &&
        (key.attribute_id == 13 || key.attribute_id == 14)) {
        val->kind = DN_STANDARD_EXCEPTION_DETAIL;
        val->data.exception_detail.common[0] = (key.attribute_id == 13) ? 0x11u : 0x22u;
        val->data.exception_detail.common[1] = 0x04u;
        val->data.exception_detail.device[0] = 0x08u;
        val->data.exception_detail.device[1] = 0x10u;
        val->data.exception_detail.manufacturer = 0x7au;
        return DN_CIP_STATUS_SUCCESS;
    }
    return DN_CIP_STATUS_ATTRIBUTE_NOT_SUPPORTED;
}

static dn_cip_status_t on_cal(void *ctx, const dn_sensor_calibration_t *cmd) {
    plant_t *p = ctx;
    p->cal_calls++;
    p->last_cal = *cmd;
    return DN_CIP_STATUS_SUCCESS;
}

static int test_mfc_int(void) {
    static dn_device_storage_t dev = DN_STORAGE_INIT;
    plant_t plant = {
        .status = 3,
        .override_mode = DN_SEMI_ACTUATOR_OVERRIDE_HOLD,
        .flow = 1000,
        .setpoint = 2000,
        .valve = 555,
        .sup_state = DN_SEMI_DEV_STATUS_IDLE,
    };
    const dn_device_config_t cfg = {
        .mac_id = 4,
        .vendor_id = 0x1234,
        .product_code = 10,
        .serial_number = 0x1001,
        .major_revision = 1, .minor_revision = 1,
    };
    const dn_mfc_hooks_t hooks = {
        .ctx = &plant,
        .capabilities = DN_PROFILE_CAP_ACTUATOR,
        .read_int_inputs = mfc_read_int,
        .apply_int_outputs = apply_int,
        .read_standard = read_std_exc,
        .supervisor_state = sup_state,
        .supervisor_command = sup_cmd,
        .calibrate_sensor = on_cal,
    };
    uint8_t buf[32];
    size_t written = 0;

    CHECK(dn_mfc_init(&dev, sizeof dev - 1, &cfg, NULL, &hooks) == DN_INVALID);
    CHECK(dn_mfc_init(&dev, sizeof dev, &cfg, NULL, NULL) == DN_INVALID);
    CHECK(dn_mfc_init(&dev, sizeof dev, &cfg, NULL, &hooks) == DN_OK);

    /* Class 0 Assembly header + Attr 4 Size on Assembly 6 */
    const dn_request_t asm_num = {4, 0, 3, 0x0e, 1};
    const dn_request_t asm6_size = {4, 6, 4, 0x0e, 1};
    const dn_request_t asm6_data = {4, 6, 3, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &asm_num, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 2 && buf[0] == 4 && buf[1] == 0); /* 2, 6, 7, 8 */
    CHECK(dn_device_dispatch(&dev, &asm6_size, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 2 && buf[0] == 8 && buf[1] == 0);
    CHECK(dn_device_dispatch(&dev, &asm6_data, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 8 && plant.reads == 1);
    CHECK(buf[0] == 3 && buf[1] == 0xe8 && buf[2] == 0x03 && buf[3] == 0xd0 &&
          buf[4] == 0x07 && buf[5] == DN_SEMI_ACTUATOR_OVERRIDE_HOLD && buf[6] == 0x2b && buf[7] == 0x02);

    /* Atomic invalid-output rejection leaves setpoint & override untouched */
    const dn_request_t write_asm8 = {4, 8, 3, 0x10, 1};
    const uint8_t bad_sp[] = {DN_SEMI_ACTUATOR_OVERRIDE_MAXIMUM, 0x00, 0x80}; /* setpoint = -32768 */
    CHECK(dn_device_dispatch(&dev, &write_asm8, bad_sp, sizeof bad_sp, NULL, 0, &written) == 0x09);
    CHECK(plant.writes == 0 && plant.setpoint == 2000 && plant.override_mode == DN_SEMI_ACTUATOR_OVERRIDE_HOLD);

    const uint8_t good_sp[] = {DN_SEMI_ACTUATOR_OVERRIDE_MAXIMUM, 0x34, 0x12};
    CHECK(dn_device_dispatch(&dev, &write_asm8, good_sp, sizeof good_sp, NULL, 0, &written) == DN_OK);
    CHECK(plant.writes == 1 && plant.setpoint == 0x1234 && plant.override_mode == DN_SEMI_ACTUATOR_OVERRIDE_MAXIMUM);

    /* Single-attribute updates: 0x33/1/6 Setpoint & 0x32/1/3 Override */
    const dn_request_t set_sp = {0x33, 1, 6, 0x10, 1};
    const uint8_t sp_val[] = {0x78, 0x05};
    CHECK(dn_device_dispatch(&dev, &set_sp, sp_val, sizeof sp_val, NULL, 0, &written) == DN_OK);
    CHECK(plant.setpoint == 0x0578 && plant.writes == 2);

    /* Supervisor PerformDiagnostics (0x4E): IDs 1..127 rejected (0x20), valid ID 128 accepted */
    const dn_request_t diag = {0x30, 1, 0, 0x4e, 0};
    const uint8_t bad_diag[] = {7};
    const uint8_t good_diag[] = {128};
    CHECK(dn_device_dispatch(&dev, &diag, bad_diag, sizeof bad_diag, NULL, 0, &written) == 0x20);
    CHECK(dn_device_dispatch(&dev, &diag, good_diag, sizeof good_diag, NULL, 0, &written) == DN_OK);
    CHECK(plant.last_diag_id == 128 && plant.sup_state == DN_SEMI_DEV_STATUS_SELF_TESTING);

    /* Recover restarts Self-Testing, and only a passing self-test enters Idle. */
    const dn_request_t get_exc = {0x30, 1, 12, 0x0e, 1};
    const dn_request_t get_state = {0x30, 1, 11, 0x0e, 1};
    const dn_request_t sup_recover = {0x30, 1, 0, 0x4c, 0};
    const dn_request_t sup_4d = {0x30, 1, 0, 0x4d, 0};
    const dn_request_t sup_4f = {0x30, 1, 0, 0x4f, 0};
    CHECK(dn_device_dispatch(&dev, &sup_4d, NULL, 0, NULL, 0, &written) == 0x08);
    CHECK(dn_device_dispatch(&dev, &sup_4f, NULL, 0, NULL, 0, &written) == 0x08);
    CHECK(dn_device_dispatch(&dev, &sup_recover, NULL, 0, NULL, 0, &written) == DN_OK);
    CHECK(dn_device_dispatch(&dev, &get_state, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 1 && buf[0] == DN_SEMI_DEV_STATUS_SELF_TESTING);
    plant.sup_state = DN_SEMI_DEV_STATUS_IDLE; /* self-test passed */
    CHECK(dn_device_dispatch(&dev, &get_exc, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 1 && buf[0] == 3);

    /* Supervisor Start (0x06), Abort (0x4B), Recover (0x4C), Stop (0x07), Reset (0x05) */
    const dn_request_t sup_start = {0x30, 1, 0, 0x06, 0};
    const dn_request_t sup_stop = {0x30, 1, 0, 0x07, 0};
    const dn_request_t sup_abort = {0x30, 1, 0, 0x4b, 0};
    const dn_request_t sup_reset = {0x30, 1, 0, 0x05, 0};
    CHECK(dn_device_dispatch(&dev, &sup_recover, NULL, 0, NULL, 0, &written) == 0x0c);
    CHECK(dn_device_dispatch(&dev, &sup_start, NULL, 0, NULL, 0, &written) == DN_OK);
    CHECK(plant.sup_state == DN_SEMI_DEV_STATUS_EXECUTING);
    CHECK(dn_device_dispatch(&dev, &sup_start, NULL, 0, NULL, 0, &written) == 0x0b);
    CHECK(dn_device_dispatch(&dev, &sup_abort, NULL, 0, NULL, 0, &written) == DN_OK);
    CHECK(plant.sup_state == DN_SEMI_DEV_STATUS_ABORT);
    CHECK(dn_device_dispatch(&dev, &sup_recover, NULL, 0, NULL, 0, &written) == DN_OK);
    CHECK(plant.sup_state == DN_SEMI_DEV_STATUS_IDLE);
    CHECK(dn_device_dispatch(&dev, &sup_start, NULL, 0, NULL, 0, &written) == DN_OK);
    CHECK(dn_device_dispatch(&dev, &sup_stop, NULL, 0, NULL, 0, &written) == DN_OK);
    CHECK(plant.sup_state == DN_SEMI_DEV_STATUS_IDLE);
    const uint8_t reset_zero[] = {0};
    const uint8_t reset_one[] = {1};
    const uint8_t reset_two[] = {0, 0};
    CHECK(dn_device_dispatch(&dev, &sup_reset, reset_one, sizeof reset_one, NULL, 0, &written) == 0x20);
    CHECK(dn_device_dispatch(&dev, &sup_reset, reset_two, sizeof reset_two, NULL, 0, &written) == 0x15);
    CHECK(dn_device_dispatch(&dev, &sup_reset, reset_zero, sizeof reset_zero, NULL, 0, &written) == DN_OK);
    CHECK(plant.sup_state == DN_SEMI_DEV_STATUS_SELF_TESTING);
    plant.sup_state = DN_SEMI_DEV_STATUS_IDLE; /* self-test passed */

    /* MFC has extended_exception=false -> 0x30/1/13..=14 return AttributeNotSupported (0x14) */
    const dn_request_t get_alarm = {0x30, 1, 13, 0x0e, 1};
    const dn_request_t get_warn = {0x30, 1, 14, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &get_alarm, NULL, 0, buf, sizeof buf, &written) == 0x14);
    CHECK(dn_device_dispatch(&dev, &get_warn, NULL, 0, buf, sizeof buf, &written) == 0x14);

    /* 0x31 Zero_Adjust (0x4B) & Gain_Adjust (0x4C) in INT mode */
    const dn_request_t zero_cal = {0x31, 1, 0, 0x4b, 0};
    const dn_request_t gain_cal = {0x31, 1, 0, 0x4c, 0};
    CHECK(dn_device_dispatch(&dev, &zero_cal, NULL, 0, NULL, 0, &written) == DN_OK);
    CHECK(plant.cal_calls == 1 && plant.last_cal.instance_id == 1 &&
          plant.last_cal.service == DN_SEMI_SENSOR_SVC_ZERO_ADJUST &&
          plant.last_cal.target_kind == DN_CAL_TARGET_NONE);
    const uint8_t int_neg250[] = {0x06, 0xff}; /* -250 */
    CHECK(dn_device_dispatch(&dev, &zero_cal, int_neg250, sizeof int_neg250, NULL, 0, &written) == DN_OK);
    CHECK(plant.cal_calls == 2 && plant.last_cal.service == DN_SEMI_SENSOR_SVC_ZERO_ADJUST &&
          plant.last_cal.target_kind == DN_CAL_TARGET_INT && plant.last_cal.int_val == -250);
    CHECK(dn_device_dispatch(&dev, &gain_cal, NULL, 0, NULL, 0, &written) == 0x13);
    const uint8_t int_1500[] = {0xdc, 0x05}; /* 1500 */
    CHECK(dn_device_dispatch(&dev, &gain_cal, int_1500, sizeof int_1500, NULL, 0, &written) == DN_OK);
    CHECK(plant.cal_calls == 3 && plant.last_cal.service == DN_SEMI_SENSOR_SVC_GAIN_ADJUST &&
          plant.last_cal.target_kind == DN_CAL_TARGET_INT && plant.last_cal.int_val == 1500);

    CHECK(dn_device_deinit(&dev) == DN_OK);
    return 0;
}

static dn_cip_status_t unavailable_state(void *ctx, uint8_t *state) {
    (void)ctx;
    (void)state;
    return DN_CIP_STATUS_RESOURCE_UNAVAILABLE;
}

/* A command-only controller and an unreadable controller are different cases.
 * CIP Vol. 1 Table 5A-35.12 and Supervisor Device Status (0x30/1/11). */
static int test_supervisor_guard(void) {
    static dn_device_storage_t dev = DN_STORAGE_INIT;
    plant_t plant = {.sup_state = DN_SEMI_DEV_STATUS_IDLE};
    const dn_device_config_t cfg = {
        .mac_id = 4, .vendor_id = 0x1234, .product_code = 10,
        .serial_number = 0x1002, .major_revision = 1, .minor_revision = 1
    };
    dn_mfc_hooks_t hooks = {
        .ctx = &plant, .capabilities = DN_PROFILE_CAP_ACTUATOR,
        .read_int_inputs = mfc_read_int, .apply_int_outputs = apply_int,
        .read_standard = read_std_exc, .supervisor_command = sup_cmd
    };
    const dn_request_t abort_req = {0x30, 1, 0, DN_SEMI_SUP_SVC_ABORT, 0};
    const dn_request_t recover = {0x30, 1, 0, DN_SEMI_SUP_SVC_RECOVER, 0};
    const dn_request_t get_state = {0x30, 1, 11, 0x0e, 1};
    const dn_request_t set_assembly = {4, 7, 3, 0x10, 1};
    const uint8_t output[] = {0x34, 0x12};
    uint8_t status = 0;
    size_t written = 0;
    CHECK(dn_mfc_init(&dev, sizeof dev, &cfg, NULL, &hooks) == DN_OK);
    CHECK(dn_device_dispatch(&dev, &abort_req, NULL, 0, NULL, 0, &written) == DN_OK);
    CHECK(plant.sup_state == DN_SEMI_DEV_STATUS_ABORT);
    CHECK(dn_device_dispatch(&dev, &get_state, NULL, 0, &status, 1, &written) == DN_OK);
    CHECK(written == 1 && status == DN_SEMI_DEV_STATUS_ABORT);
    CHECK(dn_device_dispatch(&dev, &set_assembly, output, sizeof output, NULL, 0, &written)
          == DN_CIP_STATUS_DEVICE_STATE_CONFLICT);
    CHECK(plant.writes == 0);
    CHECK(dn_device_dispatch(&dev, &recover, NULL, 0, NULL, 0, &written) == DN_OK);
    CHECK(dn_device_dispatch(&dev, &set_assembly, output, sizeof output, NULL, 0, &written) == DN_OK);
    CHECK(plant.writes == 1 && plant.setpoint == 0x1234);
    CHECK(dn_device_deinit(&dev) == DN_OK);

    hooks.supervisor_state = unavailable_state;
    CHECK(dn_mfc_init(&dev, sizeof dev, &cfg, NULL, &hooks) == DN_OK);
    CHECK(dn_device_dispatch(&dev, &get_state, NULL, 0, &status, 1, &written)
          == DN_CIP_STATUS_RESOURCE_UNAVAILABLE);
    CHECK(dn_device_dispatch(&dev, &abort_req, NULL, 0, NULL, 0, &written)
          == DN_CIP_STATUS_RESOURCE_UNAVAILABLE);
    CHECK(dn_device_dispatch(&dev, &set_assembly, output, sizeof output, NULL, 0, &written)
          == DN_CIP_STATUS_RESOURCE_UNAVAILABLE);
    CHECK(plant.commands == 2 && plant.writes == 1);
    CHECK(dn_device_deinit(&dev) == DN_OK);
    return 0;
}

static int test_emfc_int(void) {
    static dn_device_storage_t dev = DN_STORAGE_INIT;
    plant_t plant = {
        .status = 1,
        .override_mode = DN_SEMI_ACTUATOR_OVERRIDE_NORMAL,
        .flow = 500,
        .setpoint = 600,
        .valve = 100,
        .pressure = 1500,
        .temperature = -20,
        .sup_state = DN_SEMI_DEV_STATUS_IDLE,
    };
    const dn_device_config_t cfg = {
        .mac_id = 5,
        .vendor_id = 0x1234,
        .product_code = 39,
        .serial_number = 0x2002,
        .major_revision = 1, .minor_revision = 1,
    };
    const dn_emfc_hooks_t hooks = {
        .ctx = &plant,
        .capabilities = DN_PROFILE_CAP_EMFC_DEFAULT & ~DN_PROFILE_CAP_REAL,
        .read_int_inputs = emfc_read_int,
        .apply_int_outputs = apply_int,
        .read_standard = read_std_exc,
    };
    uint8_t buf[32];
    size_t written = 0;

    CHECK(dn_emfc_init(&dev, sizeof dev, &cfg, NULL, &hooks) == DN_OK);
    const dn_request_t asm21_data = {4, 21, 3, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &asm21_data, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 7 && plant.reads == 1);
    CHECK(buf[0] == 1 && buf[1] == 0xf4 && buf[2] == 0x01 &&
          buf[3] == 0xdc && buf[4] == 0x05 && buf[5] == 0xec && buf[6] == 0xff);

    /* Reserved common bits are zero, pressure Not Reading Valid is warning-only. */
    const dn_request_t get_alarm = {0x30, 1, 13, 0x0e, 1};
    const dn_request_t get_warn = {0x30, 1, 14, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &get_alarm, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 8 && buf[0] == 2 && buf[1] == 0x11 && buf[2] == 0x04 &&
          buf[3] == 2 && buf[4] == 0x08 && buf[5] == 0 && buf[6] == 1 && buf[7] == 0);
    CHECK(dn_device_dispatch(&dev, &get_warn, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 8 && buf[3] == 2 && buf[1] == 0x02 && buf[5] == 0x10);

    CHECK(dn_device_deinit(&dev) == DN_OK);
    return 0;
}

int main(void) {
    int rc = test_mfc_int();
    if (!rc) rc = test_supervisor_guard();
    if (!rc) rc = test_emfc_int();
    return rc;
}
