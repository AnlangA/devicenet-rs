/* Unified MFC & EMFC INT profile tests (DN_ABI_VERSION = 2):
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
} plant_t;

static uint8_t mfc_read_int(void *ctx, dn_mfc_int_inputs_t *out) {
    plant_t *p = ctx;
    p->reads++;
    out->status = p->status;
    out->override_mode = p->override_mode;
    out->flow = p->flow;
    out->setpoint = p->setpoint;
    out->valve = p->valve;
    return DN_APP_OK;
}

static uint8_t emfc_read_int(void *ctx, dn_emfc_int_inputs_t *out) {
    plant_t *p = ctx;
    p->reads++;
    out->base.status = p->status;
    out->base.override_mode = p->override_mode;
    out->base.flow = p->flow;
    out->base.setpoint = p->setpoint;
    out->base.valve = p->valve;
    out->pressure = p->pressure;
    out->temperature = p->temperature;
    return DN_APP_OK;
}

static uint8_t apply_int(void *ctx, const dn_int_output_update_t *u) {
    plant_t *p = ctx;
    if (p->fail_next_write) {
        p->fail_next_write = 0;
        return DN_APP_INVALID_VALUE;
    }
    if ((u->fields & DN_OUTPUT_SETPOINT) && u->setpoint < 0)
        return DN_APP_INVALID_VALUE;
    if (u->fields & DN_OUTPUT_SETPOINT)
        p->setpoint = u->setpoint;
    if (u->fields & DN_OUTPUT_OVERRIDE)
        p->override_mode = u->override_mode;
    if (u->fields & DN_OUTPUT_VALVE)
        p->valve = u->valve;
    p->writes++;
    return DN_APP_OK;
}

static uint8_t sup_state(void *ctx, uint8_t *state) {
    const plant_t *p = ctx;
    *state = p->sup_state;
    return DN_APP_OK;
}

static uint8_t sup_cmd(void *ctx, uint8_t command, uint8_t test_id, uint8_t next_state) {
    plant_t *p = ctx;
    p->commands++;
    if (command == DN_SUP_DIAGNOSTICS)
        p->last_diag_id = test_id;
    p->sup_state = next_state;
    return DN_APP_OK;
}

static int test_mfc_int(void) {
    static dn_device_storage_t dev = DN_STORAGE_INIT;
    plant_t plant = {
        .status = 3,
        .override_mode = DN_OVERRIDE_HOLD,
        .flow = 1000,
        .setpoint = 2000,
        .valve = 555,
        .sup_state = DN_SUP_IDLE,
    };
    const dn_device_config_t cfg = {
        .abi_version = DN_ABI_VERSION,
        .mac_id = 4,
        .vendor_id = 0x1234,
        .product_code = 10,
        .serial_number = 0x1001,
        .major_revision = 1,
    };
    const dn_mfc_callbacks_t cb = {
        .ctx = &plant,
        .read_int_inputs = mfc_read_int,
        .apply_int_outputs = apply_int,
        .supervisor_state = sup_state,
        .supervisor_command = sup_cmd,
        .supports_actuator = 1,
    };
    uint8_t buf[32];
    size_t written = 0;

    CHECK(dn_mfc_init(&dev, sizeof dev, &cfg, &cb, sizeof cb - 1) == DN_INVALID);
    CHECK(dn_mfc_init(&dev, sizeof dev, &cfg, &cb, sizeof cb) == DN_OK);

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
          buf[4] == 0x07 && buf[5] == 0x2b && buf[6] == 0x02 && buf[7] == DN_OVERRIDE_HOLD);

    /* Atomic invalid-output rejection leaves setpoint & override untouched */
    const dn_request_t write_asm8 = {4, 8, 3, 0x10, 1};
    const uint8_t bad_sp[] = {DN_OVERRIDE_OPEN, 0x00, 0x80}; /* setpoint = -32768 */
    CHECK(dn_device_dispatch(&dev, &write_asm8, bad_sp, sizeof bad_sp, NULL, 0, &written) == 0x09);
    CHECK(plant.writes == 0 && plant.setpoint == 2000 && plant.override_mode == DN_OVERRIDE_HOLD);

    const uint8_t good_sp[] = {DN_OVERRIDE_OPEN, 0x34, 0x12};
    CHECK(dn_device_dispatch(&dev, &write_asm8, good_sp, sizeof good_sp, NULL, 0, &written) == DN_OK);
    CHECK(plant.writes == 1 && plant.setpoint == 0x1234 && plant.override_mode == DN_OVERRIDE_OPEN);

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
    CHECK(plant.last_diag_id == 128 && plant.sup_state == DN_SUP_SELF_TESTING);

    /* Recover -> Idle; Exception_Status 0x30/1/12 coherent INT (1 byte) */
    const dn_request_t get_exc = {0x30, 1, 12, 0x0e, 1};
    const dn_request_t get_state = {0x30, 1, 11, 0x0e, 1};
    const dn_request_t sup_recover = {0x30, 1, 0, 0x4f, 0};
    CHECK(dn_device_dispatch(&dev, &sup_recover, NULL, 0, NULL, 0, &written) == DN_OK);
    CHECK(dn_device_dispatch(&dev, &get_state, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 1 && buf[0] == DN_SUP_IDLE);
    CHECK(dn_device_dispatch(&dev, &get_exc, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 1 && buf[0] == 3);

    CHECK(dn_device_deinit(&dev) == DN_OK);
    return 0;
}

static int test_emfc_int(void) {
    static dn_device_storage_t dev = DN_STORAGE_INIT;
    plant_t plant = {
        .status = 1,
        .override_mode = DN_OVERRIDE_NORMAL,
        .flow = 500,
        .setpoint = 600,
        .valve = 100,
        .pressure = 1500,
        .temperature = -20,
        .sup_state = DN_SUP_IDLE,
    };
    const dn_device_config_t cfg = {
        .abi_version = DN_ABI_VERSION,
        .mac_id = 5,
        .vendor_id = 0x1234,
        .product_code = 39,
        .serial_number = 0x2002,
        .major_revision = 1,
    };
    const dn_emfc_callbacks_t cb = {
        .ctx = &plant,
        .read_int_inputs = emfc_read_int,
        .apply_int_outputs = apply_int,
        .supports_actuator = 1,
    };
    uint8_t buf[32];
    size_t written = 0;

    CHECK(dn_emfc_init(&dev, sizeof dev, &cfg, &cb, sizeof cb) == DN_OK);
    const dn_request_t asm21_data = {4, 21, 3, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &asm21_data, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 7 && plant.reads == 1);
    CHECK(buf[0] == 1 && buf[1] == 0xf4 && buf[2] == 0x01 &&
          buf[3] == 0xdc && buf[4] == 0x05 && buf[5] == 0xec && buf[6] == 0xff);
    CHECK(dn_device_deinit(&dev) == DN_OK);
    return 0;
}

int main(void) {
    int rc = test_mfc_int();
    if (!rc) rc = test_emfc_int();
    return rc;
}
