/* Freestanding C11 Cortex-M4F firmware smoke entry (zero libc, zero heap).
 * Links combined MFC INT/REAL (f32) + EMFC INT/REAL (f32) + Group 2 / UCMM
 * sessions + Scanner static allocations in a single binary image. */
#include <stddef.h>
#include <stdint.h>
#include "devicenet_host.h"

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)

typedef struct {
    float flow;
    float setpoint;
    float pressure;
    float temperature;
    int16_t i_flow;
    int16_t i_sp;
    uint8_t override_mode;
} firmware_plant_t;

static dn_device_storage_t mfc_dev = DN_STORAGE_INIT;
static dn_device_storage_t emfc_dev = DN_STORAGE_INIT;
static dn_group2_storage_t g2_sess = DN_STORAGE_INIT;
static dn_ucmm_storage_t ucmm_sess = DN_STORAGE_INIT;
static dn_scanner_storage_t scanner = DN_STORAGE_INIT;
static firmware_plant_t mfc_plant = {.flow = 1.5f, .setpoint = 2.0f, .i_flow = 150, .i_sp = 200};
static firmware_plant_t emfc_plant = {.flow = 3.5f, .setpoint = 4.0f, .pressure = 12.0f, .temperature = 25.0f, .i_flow = 350, .i_sp = 400};

static uint8_t mfc_read_int(void *ctx, dn_mfc_int_inputs_t *out) {
    const firmware_plant_t *p = ctx;
    out->status = 1;
    out->override_mode = p->override_mode;
    out->flow = p->i_flow;
    out->setpoint = p->i_sp;
    out->valve = 0;
    return DN_APP_OK;
}

static uint8_t mfc_write_int(void *ctx, const dn_int_output_update_t *u) {
    firmware_plant_t *p = ctx;
    if (u->fields & DN_OUTPUT_SETPOINT) p->i_sp = u->setpoint;
    if (u->fields & DN_OUTPUT_OVERRIDE) p->override_mode = u->override_mode;
    return DN_APP_OK;
}

static uint8_t mfc_read_real(void *ctx, dn_mfc_real_inputs_t *out) {
    const firmware_plant_t *p = ctx;
    out->status = 2;
    out->override_mode = p->override_mode;
    out->flow = p->flow;
    out->setpoint = p->setpoint;
    out->valve = 0.25f;
    return DN_APP_OK;
}

static uint8_t mfc_write_real(void *ctx, const dn_real_output_update_t *u) {
    firmware_plant_t *p = ctx;
    if (u->fields & DN_OUTPUT_SETPOINT) p->setpoint = u->setpoint;
    if (u->fields & DN_OUTPUT_OVERRIDE) p->override_mode = u->override_mode;
    return DN_APP_OK;
}

static uint8_t emfc_read_int(void *ctx, dn_emfc_int_inputs_t *out) {
    const firmware_plant_t *p = ctx;
    out->base.status = 1;
    out->base.override_mode = p->override_mode;
    out->base.flow = p->i_flow;
    out->base.setpoint = p->i_sp;
    out->base.valve = 0;
    out->pressure = 100;
    out->temperature = 25;
    return DN_APP_OK;
}

static uint8_t emfc_read_real(void *ctx, dn_emfc_real_inputs_t *out) {
    const firmware_plant_t *p = ctx;
    out->base.status = 2;
    out->base.override_mode = p->override_mode;
    out->base.flow = p->flow;
    out->base.setpoint = p->setpoint;
    out->base.valve = 0.5f;
    out->pressure = p->pressure;
    out->temperature = p->temperature;
    return DN_APP_OK;
}

int main(void) {
    const dn_device_config_t mfc_cfg = {
        .abi_version = DN_ABI_VERSION, .mac_id = 2, .vendor_id = 0x1234, .serial_number = 1,
    };
    const dn_device_config_t emfc_cfg = {
        .abi_version = DN_ABI_VERSION, .mac_id = 3, .vendor_id = 0x1234, .serial_number = 2,
    };
    const dn_mfc_callbacks_t mfc_cb = {
        .ctx = &mfc_plant,
        .read_int_inputs = mfc_read_int,
        .apply_int_outputs = mfc_write_int,
        .read_real_inputs = mfc_read_real,
        .apply_real_outputs = mfc_write_real,
        .supports_actuator = 1,
        .supports_gas_calibration = 1,
    };
    const dn_emfc_callbacks_t emfc_cb = {
        .ctx = &emfc_plant,
        .read_int_inputs = emfc_read_int,
        .apply_int_outputs = mfc_write_int,
        .read_real_inputs = emfc_read_real,
        .apply_real_outputs = mfc_write_real,
        .supports_actuator = 1,
        .supports_gas_calibration = 1,
    };
    const dn_request_t mfc_asm14 = {4, 14, 3, 0x0e, 1};
    const dn_request_t emfc_asm23 = {4, 23, 3, 0x0e, 1};
    uint8_t buf[DN_SESSION_EXPLICIT_CAP];
    size_t written = 0;

    CHECK(dn_mfc_init(&mfc_dev, sizeof mfc_dev, &mfc_cfg, &mfc_cb, sizeof mfc_cb) == DN_OK);
    CHECK(dn_emfc_init(&emfc_dev, sizeof emfc_dev, &emfc_cfg, &emfc_cb, sizeof emfc_cb) == DN_OK);

    /* Exercise hard-float REAL assemblies directly on Cortex-M4F */
    CHECK(dn_device_dispatch(&mfc_dev, &mfc_asm14, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 5 && buf[0] == 2);
    CHECK(dn_device_dispatch(&emfc_dev, &emfc_asm23, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 13 && buf[0] == 2);

    /* Exercise static Group 2, UCMM, and Scanner storage initialization */
    CHECK(dn_group2_init(&g2_sess, sizeof g2_sess, DN_ABI_VERSION, 1, 2) == DN_OK);
    CHECK(dn_ucmm_init(&ucmm_sess, sizeof ucmm_sess, DN_ABI_VERSION, 1, 3, 2) == DN_OK);
    CHECK(dn_scanner_init(&scanner, sizeof scanner, DN_ABI_VERSION, 1) == DN_OK);
    CHECK(dn_scanner_start_network(&scanner, 0x1234, 99) == DN_OK);

    dn_can_frame_t frame;
    CHECK(dn_scanner_pending_tx(&scanner, &frame) == DN_OK &&
          dn_scanner_tx_result(&scanner, 1) == DN_OK);

    CHECK(dn_scanner_deinit(&scanner) == DN_OK);
    CHECK(dn_ucmm_deinit(&ucmm_sess) == DN_OK);
    CHECK(dn_group2_deinit(&g2_sess) == DN_OK);
    CHECK(dn_device_deinit(&emfc_dev) == DN_OK);
    CHECK(dn_device_deinit(&mfc_dev) == DN_OK);
    return 0;
}
