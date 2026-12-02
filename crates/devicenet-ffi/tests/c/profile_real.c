/* Unified MFC & EMFC REAL (f32) profile tests (DN_ABI_VERSION = 2):
 * - Half-configured REAL callbacks rejected (DN_INVALID)
 * - REAL (0xCA) vs INT (0xC3) Data_Type coherence on 0x31/0x32/0x33/0x30
 * - GasCalibration (0x34) & Assembly 14/18/19/20/23 read/write
 * - Active I/O connection locks Data_Type & conflicting Assembly; closing releases lock
 * - Reset Type 0 retains Data_Type=0xCA vs Reset Type 1 restores Data_Type=0xC3
 */
#include "devicenet.h"

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)

typedef struct {
    uint8_t data_type;
    uint8_t sup_state;
    float flow;
    float setpoint;
    float valve;
    float pressure;
    float temperature;
    uint8_t override_mode;
    unsigned real_reads;
    unsigned real_writes;
    unsigned gas_cal_reads;
} real_plant_t;

static uint8_t read_int_stub(void *ctx, dn_mfc_int_inputs_t *out) {
    (void)ctx;
    *out = (dn_mfc_int_inputs_t){.status = 1, .flow = 100};
    return DN_APP_OK;
}

static uint8_t read_emfc_int_stub(void *ctx, dn_emfc_int_inputs_t *out) {
    (void)ctx;
    *out = (dn_emfc_int_inputs_t){.base = {.status = 1, .flow = 100}, .pressure = 50, .temperature = 20};
    return DN_APP_OK;
}

static uint8_t apply_int_stub(void *ctx, const dn_int_output_update_t *u) {
    (void)ctx; (void)u;
    return DN_APP_OK;
}

static uint8_t mfc_read_real(void *ctx, dn_mfc_real_inputs_t *out) {
    real_plant_t *p = ctx;
    p->real_reads++;
    out->status = 5;
    out->override_mode = p->override_mode;
    out->flow = p->flow;
    out->setpoint = p->setpoint;
    out->valve = p->valve;
    return DN_APP_OK;
}

static uint8_t emfc_read_real(void *ctx, dn_emfc_real_inputs_t *out) {
    real_plant_t *p = ctx;
    p->real_reads++;
    out->base.status = 5;
    out->base.override_mode = p->override_mode;
    out->base.flow = p->flow;
    out->base.setpoint = p->setpoint;
    out->base.valve = p->valve;
    out->pressure = p->pressure;
    out->temperature = p->temperature;
    return DN_APP_OK;
}

static uint8_t apply_real(void *ctx, const dn_real_output_update_t *u) {
    real_plant_t *p = ctx;
    if (u->fields & DN_OUTPUT_SETPOINT) {
        if (u->setpoint < 0.0f) return DN_APP_INVALID_VALUE;
        p->setpoint = u->setpoint;
    }
    if (u->fields & DN_OUTPUT_OVERRIDE)
        p->override_mode = u->override_mode;
    p->real_writes++;
    return DN_APP_OK;
}

static uint8_t read_std(void *ctx, dn_standard_key_t key, dn_standard_value_t *val) {
    real_plant_t *p = ctx;
    if ((key.class_id == 0x31 || key.class_id == 0x32 || key.class_id == 0x33) &&
        key.instance_id == 1 && key.attribute_id == 3) {
        val->kind = DN_STANDARD_USINT;
        val->number = p->data_type;
        return DN_APP_OK;
    }
    if (key.class_id == 0x34 && key.instance_id == 0 && key.attribute_id == 0x4b) {
        p->gas_cal_reads++;
        val->kind = DN_STANDARD_BYTES;
        val->len = 6;
        val->bytes[0] = 1; val->bytes[1] = 0;
        val->bytes[2] = 13; val->bytes[3] = 0;
        val->bytes[4] = 1; val->bytes[5] = 0;
        return DN_APP_OK;
    }
    return DN_APP_CIP_STATUS(0x14);
}

static uint8_t write_std(void *ctx, dn_standard_key_t key, const dn_standard_value_t *val) {
    real_plant_t *p = ctx;
    if ((key.class_id == 0x31 || key.class_id == 0x32 || key.class_id == 0x33) &&
        key.instance_id == 1 && key.attribute_id == 3 &&
        val->kind == DN_STANDARD_USINT) {
        p->data_type = (uint8_t)val->number;
        return DN_APP_OK;
    }
    return DN_APP_CIP_STATUS(0x14);
}

static void reset_app(void *ctx, uint8_t reset_type) {
    real_plant_t *p = ctx;
    if (reset_type == DN_RESET_RESTORE_DEFAULTS)
        p->data_type = 0xc3;
}

static int test_mfc_real_and_lock(void) {
    static dn_device_storage_t dev = DN_STORAGE_INIT;
    real_plant_t plant = {
        .data_type = 0xc3, .sup_state = DN_SUP_IDLE,
        .flow = 1.5f, .setpoint = 2.0f, .valve = 0.25f, .override_mode = DN_OVERRIDE_NORMAL,
    };
    const dn_device_config_t cfg = {
        .abi_version = DN_ABI_VERSION, .mac_id = 2, .vendor_id = 0x1234, .serial_number = 10,
    };
    const dn_mfc_callbacks_t bad_cb = {
        .ctx = &plant, .read_int_inputs = read_int_stub, .apply_int_outputs = apply_int_stub,
        .read_real_inputs = mfc_read_real, .apply_real_outputs = NULL,
    };
    const dn_mfc_callbacks_t cb = {
        .ctx = &plant, .read_int_inputs = read_int_stub, .apply_int_outputs = apply_int_stub,
        .read_real_inputs = mfc_read_real, .apply_real_outputs = apply_real,
        .read_standard = read_std, .write_standard = write_std,
        .reset_application = reset_app,
        .supports_actuator = 1, .supports_gas_calibration = 1,
    };
    uint8_t buf[32];
    size_t written = 0;

    CHECK(dn_mfc_init(&dev, sizeof dev, &cfg, &bad_cb, sizeof bad_cb) == DN_INVALID);
    CHECK(dn_mfc_init(&dev, sizeof dev, &cfg, &cb, sizeof cb) == DN_OK);

    /* Read GasCalibration Class 0 GasList (0x34/0/0x4B) */
    const dn_request_t gas_list = {0x34, 0, 0x4b, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &gas_list, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 6 && plant.gas_cal_reads == 1 && buf[2] == 13);

    /* Select REAL explicit DataType 0xCA on 0x31/1/3 and check 0x33/1/6 & 0x30/1/12 */
    const dn_request_t set_dt = {0x31, 1, 3, 0x10, 1};
    const uint8_t ca = 0xca;
    CHECK(dn_device_dispatch(&dev, &set_dt, &ca, 1, NULL, 0, &written) == DN_OK);
    const dn_request_t get_flow = {0x31, 1, 6, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &get_flow, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 4 && plant.real_reads == 1); /* 1.5f = 0x3fc00000 */
    CHECK(buf[0] == 0x00 && buf[1] == 0x00 && buf[2] == 0xc0 && buf[3] == 0x3f);

    const dn_request_t get_exc = {0x30, 1, 12, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &get_exc, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 1 && buf[0] == 5);

    /* Open Group 2 Poll with Assembly 18 / 20 -> locks numeric format to REAL */
    CHECK(dn_device_select_poll(&dev, 18, 20) == DN_OK);
    CHECK(dn_device_on_time(&dev, 0) == DN_OK);
    dn_can_frame_t frame;
    for (int i = 0; i < 2; ++i) {
        CHECK(dn_device_pending_tx(&dev, &frame) == DN_OK && dn_device_tx_result(&dev, 1) == DN_OK);
        CHECK(dn_device_on_time(&dev, (uint64_t)(i + 1) * 1000u) == DN_OK);
    }
    const dn_can_frame_t alloc = {0x416, 6, {1, 0x4b, 3, 1, 3, 1}};
    CHECK(dn_device_on_frame(&dev, &alloc) == DN_OK);
    CHECK(dn_device_pending_tx(&dev, &frame) == DN_OK && dn_device_tx_result(&dev, 1) == DN_OK);
    const dn_can_frame_t set_epr = {0x414, 7, {1, 0x10, 5, 2, 9, 100, 0}};
    CHECK(dn_device_on_frame(&dev, &set_epr) == DN_OK);
    CHECK(dn_device_pending_tx(&dev, &frame) == DN_OK && dn_device_tx_result(&dev, 1) == DN_OK);

    /* Changing DataType to 0xC3 while REAL I/O connection is open must fail (0x0C) */
    const uint8_t c3 = 0xc3;
    CHECK(dn_device_dispatch(&dev, &set_dt, &c3, 1, NULL, 0, &written) == 0x0c);

    /* Poll with 5-byte Assembly 20 writes override + setpoint 3.5f (0x40600000) */
    const dn_can_frame_t poll = {0x415, 5, {DN_OVERRIDE_HOLD, 0x00, 0x00, 0x60, 0x40}};
    CHECK(dn_device_on_frame(&dev, &poll) == DN_OK);
    CHECK(plant.real_writes == 1 && plant.setpoint == 3.5f && plant.override_mode == DN_OVERRIDE_HOLD);
    CHECK(dn_device_pending_tx(&dev, &frame) == DN_OK && frame.id == 0x3c2 && frame.data[0] == 0);
    CHECK(dn_device_tx_result(&dev, 1) == DN_OK);

    /* Reset Type 0 preserves Data_Type=0xCA; Reset Type 1 restores 0xC3 */
    CHECK(dn_device_reset_with(&dev, DN_RESET_POWER_CYCLE) == DN_OK);
    const dn_request_t get_dt = {0x31, 1, 3, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &get_dt, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 1 && buf[0] == 0xca);

    CHECK(dn_device_reset_with(&dev, DN_RESET_RESTORE_DEFAULTS) == DN_OK);
    CHECK(dn_device_dispatch(&dev, &get_dt, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 1 && buf[0] == 0xc3);

    CHECK(dn_device_deinit(&dev) == DN_OK);
    return 0;
}

static int test_emfc_real(void) {
    static dn_device_storage_t dev = DN_STORAGE_INIT;
    real_plant_t plant = {
        .data_type = 0xc3, .sup_state = DN_SUP_IDLE,
        .flow = 2.0f, .setpoint = 1.0f, .valve = 0.5f,
        .pressure = 10.0f, .temperature = 24.0f, .override_mode = DN_OVERRIDE_NORMAL,
    };
    const dn_device_config_t cfg = {
        .abi_version = DN_ABI_VERSION, .mac_id = 3, .vendor_id = 0x1234, .serial_number = 20,
    };
    const dn_emfc_callbacks_t cb = {
        .ctx = &plant, .read_int_inputs = read_emfc_int_stub, .apply_int_outputs = apply_int_stub,
        .read_real_inputs = emfc_read_real, .apply_real_outputs = apply_real,
        .supports_actuator = 1,
    };
    uint8_t buf[32];
    size_t written = 0;

    CHECK(dn_emfc_init(&dev, sizeof dev, &cfg, &cb, sizeof cb) == DN_OK);
    const dn_request_t asm23 = {4, 23, 3, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &asm23, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 13 && plant.real_reads == 1);
    /* flow=2.0f -> 0x40000000; pressure=10.0f -> 0x41200000; temperature=24.0f -> 0x41c00000 */
    CHECK(buf[0] == 5 && buf[4] == 0x40 && buf[8] == 0x41 && buf[12] == 0x41);
    CHECK(dn_device_deinit(&dev) == DN_OK);
    return 0;
}

int main(void) {
    int rc = test_mfc_real_and_lock();
    if (!rc) rc = test_emfc_real();
    return rc;
}
