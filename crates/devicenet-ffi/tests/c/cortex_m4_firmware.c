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

static dn_cip_status_t mfc_read_int(void *ctx, dn_mfc_int_inputs_t *out) {
    const firmware_plant_t *p = ctx;
    out->status = 1;
    out->override_mode = p->override_mode;
    out->flow = p->i_flow;
    out->setpoint = p->i_sp;
    out->valve = 0;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t mfc_write_int(void *ctx, const dn_int_output_update_t *u) {
    firmware_plant_t *p = ctx;
    if (u->fields & DN_OUTPUT_SETPOINT) p->i_sp = u->setpoint;
    if (u->fields & DN_OUTPUT_OVERRIDE) p->override_mode = u->override_mode;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t mfc_read_real(void *ctx, dn_mfc_real_inputs_t *out) {
    const firmware_plant_t *p = ctx;
    out->status = 2;
    out->override_mode = p->override_mode;
    out->flow = p->flow;
    out->setpoint = p->setpoint;
    out->valve = 0.25f;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t mfc_write_real(void *ctx, const dn_real_output_update_t *u) {
    firmware_plant_t *p = ctx;
    if (u->fields & DN_OUTPUT_SETPOINT) p->setpoint = u->setpoint;
    if (u->fields & DN_OUTPUT_OVERRIDE) p->override_mode = u->override_mode;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t emfc_read_int(void *ctx, dn_emfc_int_inputs_t *out) {
    const firmware_plant_t *p = ctx;
    out->base.status = 1;
    out->base.override_mode = p->override_mode;
    out->base.flow = p->i_flow;
    out->base.setpoint = p->i_sp;
    out->base.valve = 0;
    out->pressure = 100;
    out->temperature = 25;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t emfc_read_real(void *ctx, dn_emfc_real_inputs_t *out) {
    const firmware_plant_t *p = ctx;
    out->base.status = 2;
    out->base.override_mode = p->override_mode;
    out->base.flow = p->flow;
    out->base.setpoint = p->setpoint;
    out->base.valve = 0.5f;
    out->pressure = p->pressure;
    out->temperature = p->temperature;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t visit_emfc_gases(void *ctx,
                                        dn_gas_calibration_visit_fn visit,
                                        void *visit_ctx) {
    (void)ctx;
    const dn_gas_calibration_entry_t entry = {
        .instance_id = 1u,
        .gas_standard_number = 13u,
        .valid_sensor_instance = 1u,
    };
    visit(visit_ctx, &entry);
    return DN_CIP_STATUS_SUCCESS;
}

int main(void) {
    const dn_device_config_t mfc_cfg = {
        .major_revision = 1, .minor_revision = 1,
        .mac_id = 2, .product_code = 1, .vendor_id = 0x1234, .serial_number = 1,
    };
    const dn_device_config_t emfc_cfg = {
        .major_revision = 1, .minor_revision = 1,
        .mac_id = 3, .product_code = 1, .vendor_id = 0x1234, .serial_number = 2,
    };
    const dn_mfc_hooks_t mfc_hooks = {
        .ctx = &mfc_plant,
        .capabilities = DN_PROFILE_CAP_ACTUATOR | DN_PROFILE_CAP_REAL | DN_PROFILE_CAP_GAS_CALIBRATION,
        .read_int_inputs = mfc_read_int,
        .apply_int_outputs = mfc_write_int,
        .read_real_inputs = mfc_read_real,
        .apply_real_outputs = mfc_write_real,
    };
    const dn_emfc_hooks_t emfc_hooks = {
        .ctx = &emfc_plant,
        .capabilities = DN_PROFILE_CAP_EMFC_DEFAULT | DN_PROFILE_CAP_REAL,
        .read_int_inputs = emfc_read_int,
        .apply_int_outputs = mfc_write_int,
        .read_real_inputs = emfc_read_real,
        .apply_real_outputs = mfc_write_real,
        .visit_gas_calibrations = visit_emfc_gases,
    };
    const dn_request_t mfc_asm14 = {4, 14, 3, 0x0e, 1};
    const dn_request_t emfc_asm23 = {4, 23, 3, 0x0e, 1};
    const dn_request_t emfc_gases = {0x34, 0, 0, 0x4b, 0};
    uint8_t buf[DN_SESSION_EXPLICIT_CAP];
    size_t written = 0;
    uint8_t boi = 0xffu;
    dn_indicator_status_t ind = {0};

    CHECK(dn_mfc_init(&mfc_dev, sizeof mfc_dev, &mfc_cfg, NULL, &mfc_hooks) == DN_OK);
    CHECK(dn_emfc_init(&emfc_dev, sizeof emfc_dev, &emfc_cfg, NULL, &emfc_hooks) == DN_OK);

    /* Exercise hard-float REAL assemblies, BOI query, indicator status, and gas visitor on Cortex-M4F */
    CHECK(dn_device_dispatch(&mfc_dev, &mfc_asm14, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 5 && buf[0] == 2);
    CHECK(dn_device_dispatch(&emfc_dev, &emfc_asm23, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 13 && buf[0] == 2);
    CHECK(dn_device_dispatch(&emfc_dev, &emfc_gases, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 8 && buf[0] == 1 && buf[4] == 13);
    CHECK(dn_device_boi(&emfc_dev, &boi) == DN_OK && boi == 0u);
    CHECK(dn_device_indicator_status(&emfc_dev, &ind) == DN_OK && ind.net_state == DN_NET_CHECKING);

    /* Exercise static Group 2, UCMM, and Scanner storage initialization */
    CHECK(dn_group2_init(&g2_sess, sizeof g2_sess, 1, 2) == DN_OK);
    CHECK(dn_ucmm_init(&ucmm_sess, sizeof ucmm_sess, 1, 3, 3, 2) == DN_OK);
    CHECK(dn_scanner_init(&scanner, sizeof scanner, 1) == DN_OK);
    CHECK(dn_scanner_start_network(&scanner, 0x1234, 99) == DN_OK);

    dn_can_frame_t frame;
    dn_tx_token_t tok = 0;
    CHECK(dn_scanner_pending_tx(&scanner, &frame, &tok) == DN_OK &&
          dn_scanner_tx_complete(&scanner, tok, 1) == DN_OK);

    CHECK(dn_scanner_deinit(&scanner) == DN_OK);
    CHECK(dn_ucmm_deinit(&ucmm_sess) == DN_OK);
    CHECK(dn_group2_deinit(&g2_sess) == DN_OK);
    CHECK(dn_device_deinit(&emfc_dev) == DN_OK);
    CHECK(dn_device_deinit(&mfc_dev) == DN_OK);
    return 0;
}
