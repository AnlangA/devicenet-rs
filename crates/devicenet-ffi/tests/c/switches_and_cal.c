/* Freestanding C11 tests for switch, baud, bus-off, and 0x31 calibration APIs. */
#include "devicenet.h"

_Static_assert(DN_DEVICE_STORAGE_BYTES == 4096u, "DN_DEVICE_STORAGE_BYTES must remain 4096");
_Static_assert(sizeof(dn_device_storage_t) == DN_DEVICE_STORAGE_BYTES, "storage size mismatch");
_Static_assert(_Alignof(dn_device_storage_t) == 8u, "storage alignment mismatch");
_Static_assert(sizeof(dn_device_config_t) == 20u, "dn_device_config_t size mismatch");
_Static_assert(sizeof(dn_switch_config_t) == 4u, "dn_switch_config_t size mismatch");
_Static_assert(sizeof(dn_indicator_status_t) == 5u, "dn_indicator_status_t size mismatch");
_Static_assert(sizeof(dn_standard_value_t) == 68u, "dn_standard_value_t size mismatch");
_Static_assert(sizeof(dn_assembly_spec_t) == 4u, "dn_assembly_spec_t size mismatch");
_Static_assert(sizeof(dn_custom_attr_spec_t) == 8u, "dn_custom_attr_spec_t size mismatch");
_Static_assert(sizeof(dn_sensor_calibration_t) == 12u, "dn_sensor_calibration_t size mismatch");
_Static_assert(DN_EMFC_EXC_COMMON_RESERVED_0 == 0xA0u, "EMFC common[0] reserved mask");
_Static_assert(DN_EMFC_EXC_COMMON_RESERVED_1 == 0x82u, "EMFC common[1] reserved mask");
_Static_assert(DN_EMFC_EXC_DEVICE_RESERVED_0 == 0xC0u, "EMFC device[0] reserved mask");
_Static_assert(DN_EMFC_EXC_DEVICE_RESERVED_1 == 0xC0u, "EMFC device[1] reserved mask");

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)

typedef struct {
    uint8_t has_mac, mac;
    uint8_t has_baud, baud;
    uint8_t has_boi, boi;
    unsigned clears;
} nv_mem_t;

static int32_t nv_load(void *ctx, dn_nv_key_t key, uint8_t *dest, size_t cap, size_t *written) {
    nv_mem_t *nv = ctx;
    if (key.class_id != 3 || key.instance_id != 1 || cap < 1) return DN_NV_ERROR;
    if (key.attribute_id == 1) {
        if (!nv->has_mac) return DN_NV_NOT_FOUND;
        dest[0] = nv->mac;
        *written = 1;
        return DN_NV_OK;
    }
    if (key.attribute_id == 2) {
        if (!nv->has_baud) return DN_NV_NOT_FOUND;
        dest[0] = nv->baud;
        *written = 1;
        return DN_NV_OK;
    }
    if (key.attribute_id == 3) {
        if (!nv->has_boi) return DN_NV_NOT_FOUND;
        dest[0] = nv->boi;
        *written = 1;
        return DN_NV_OK;
    }
    return DN_NV_NOT_FOUND;
}

static int32_t nv_save(void *ctx, dn_nv_key_t key, const uint8_t *data, size_t len) {
    nv_mem_t *nv = ctx;
    if (key.class_id != 3 || key.instance_id != 1 || len != 1) return DN_NV_ERROR;
    if (key.attribute_id == 1) {
        nv->mac = data[0];
        nv->has_mac = 1;
        return DN_NV_OK;
    }
    if (key.attribute_id == 2) {
        nv->baud = data[0];
        nv->has_baud = 1;
        return DN_NV_OK;
    }
    if (key.attribute_id == 3) {
        nv->boi = data[0];
        nv->has_boi = 1;
        return DN_NV_OK;
    }
    return DN_NV_ERROR;
}

static int32_t nv_clear(void *ctx) {
    nv_mem_t *nv = ctx;
    nv->has_mac = 0;
    nv->has_baud = 0;
    nv->has_boi = 0;
    nv->clears++;
    return DN_NV_OK;
}

typedef struct {
    unsigned cal_calls;
    dn_sensor_calibration_t last_cal;
    dn_cip_status_t cal_status;
} cal_ctx_t;

static dn_cip_status_t mfc_read_stub(void *ctx, dn_mfc_int_inputs_t *out) {
    (void)ctx;
    *out = (dn_mfc_int_inputs_t){.status = 1, .flow = 10};
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t emfc_read_stub(void *ctx, dn_emfc_int_inputs_t *out) {
    (void)ctx;
    *out = (dn_emfc_int_inputs_t){.base = {.status = 1, .flow = 10}, .pressure = 20, .temperature = 30};
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t apply_stub(void *ctx, const dn_int_output_update_t *u) {
    (void)ctx;
    (void)u;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t on_cal(void *ctx, const dn_sensor_calibration_t *cmd) {
    cal_ctx_t *c = ctx;
    c->cal_calls++;
    c->last_cal = *cmd;
    return c->cal_status;
}

static int test_hardware_switches_and_bus_off(void) {
    static dn_device_storage_t dev = DN_STORAGE_INIT;
    const dn_device_config_t base_cfg = {
        .major_revision = 1, .minor_revision = 1,
        .serial_number = 0x55667788u,
        .vendor_id = 0x0102u,
        .product_code = 0x0027u,
        .mac_id = 5,
        .baud_rate = DN_BAUD_125K,
    };
    const dn_switch_config_t bad_def = {DN_SWITCH_DEFAULT, DN_SWITCH_DEFAULT, 1, 0};
    const dn_switch_config_t bad_mode = {3, DN_SWITCH_DEFAULT, 0, 0};
    const dn_switch_config_t fault_hw = {DN_SWITCH_HARDWARE, DN_SWITCH_HARDWARE, 64, DN_BAUD_125K};
    const dn_switch_config_t good_hw = {DN_SWITCH_HARDWARE, DN_SWITCH_HARDWARE, 14, DN_BAUD_250K};
    dn_device_config_t cfg = base_cfg;

    CHECK(dn_device_init(&dev, sizeof dev, NULL, 0x27, NULL) == DN_INVALID);
    CHECK(dn_device_init(&dev, sizeof dev - 1, &cfg, 0x27, NULL) == DN_INVALID);
    cfg.switches = bad_def;
    CHECK(dn_device_init(&dev, sizeof dev, &cfg, 0x27, NULL) == DN_INVALID);
    cfg.switches = bad_mode;
    CHECK(dn_device_init(&dev, sizeof dev, &cfg, 0x27, NULL) == DN_INVALID);

    /* HW switch >= 64 (MAC) / >= 3 (Baud) normalizes cleanly into PGM/Software mode */
    cfg.switches = fault_hw;
    CHECK(dn_device_init(&dev, sizeof dev, &cfg, 0x27, NULL) == DN_OK);
    uint8_t state = 0xffu;
    dn_indicator_status_t ind = {0};
    CHECK(dn_device_network_state(&dev, &state) == DN_OK && state == DN_NET_CHECKING);
    CHECK(dn_device_indicator_status(&dev, NULL) == DN_INVALID);
    CHECK(dn_device_indicator_status(&dev, &ind) == DN_OK);
    CHECK(ind.net_state == DN_NET_CHECKING && !ind.has_established_conn && !ind.has_io_timed_out);
    CHECK(ind.module_faults == 0u && ind.switch_mismatches == 0u);
    CHECK(dn_device_deinit(&dev) == DN_OK);

    /* Valid HW switch overrides cfg.mac_id / cfg.baud_rate */
    cfg.switches = good_hw;
    CHECK(dn_device_init(&dev, sizeof dev, &cfg, 0x27, NULL) == DN_OK);
    uint8_t mac = 0xffu, baud = 0xffu, pending = 0xffu;
    CHECK(dn_device_mac_id(&dev, &mac) == DN_OK && mac == 14);
    CHECK(dn_device_baud_rate(&dev, &baud) == DN_OK && baud == DN_BAUD_250K);
    CHECK(dn_device_pending_baud_rate(&dev, &pending) == DN_OK && pending == DN_BAUD_250K);

    /* Runtime Baud -> PGM (3) latches Attr 7 (Baud_Switch_Changed) without fault or mismatch */
    CHECK(dn_device_update_hardware_switches(&dev, 14, 3) == DN_OK);
    uint8_t buf[8];
    size_t written = 0;
    const dn_request_t sw7_check = {3, 1, 7, 0x0e, 1};
    const dn_request_t sw9_check = {3, 1, 9, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &sw7_check, NULL, 0, buf, sizeof buf, &written) == DN_OK && buf[0] == 1);
    CHECK(dn_device_dispatch(&dev, &sw9_check, NULL, 0, buf, sizeof buf, &written) == DN_OK && buf[0] == 3);
    CHECK(dn_device_indicator_status(&dev, &ind) == DN_OK &&
          !(ind.switch_mismatches & DN_SWITCH_MISMATCH_BAUD) &&
          !(ind.module_faults & DN_MOD_FAULT_MINOR_RECOVERABLE));

    /* Runtime update_hardware_switches latches 0x03/1/6..=9 and 0x01/1/5 Bit 8 (0x0100) */
    CHECK(dn_device_update_hardware_switches(&dev, 22, DN_BAUD_500K) == DN_OK);
    const uint8_t expected_attrs[4] = {1u, 1u, 22u, DN_BAUD_500K};
    for (uint16_t i = 0; i < 4; ++i) {
        const dn_request_t req = {3, 1, (uint16_t)(6u + i), 0x0e, 1};
        CHECK(dn_device_dispatch(&dev, &req, NULL, 0, buf, sizeof buf, &written) == DN_OK);
        CHECK(written == 1 && buf[0] == expected_attrs[i]);
    }
    const dn_request_t id_status = {1, 1, 5, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &id_status, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    uint16_t status_word = (uint16_t)((uint16_t)buf[0] | ((uint16_t)buf[1] << 8));
    CHECK(written == 2 && (status_word & 0x0100u) == 0x0100u && (status_word & 0x0200u) == 0u);
    CHECK((status_word & 0xF00Au) == 0u);
    CHECK(dn_device_indicator_status(&dev, &ind) == DN_OK);
    CHECK(ind.switch_mismatches == (DN_SWITCH_MISMATCH_MAC | DN_SWITCH_MISMATCH_BAUD));
    CHECK((ind.module_faults & DN_MOD_FAULT_MINOR_RECOVERABLE) == DN_MOD_FAULT_MINOR_RECOVERABLE);

    /* Dialing back clears Bit 8 (0x0100) and mismatch immediately while Attr 6/7 remain 1 */
    CHECK(dn_device_update_hardware_switches(&dev, 14, DN_BAUD_250K) == DN_OK);
    CHECK(dn_device_dispatch(&dev, &id_status, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    status_word = (uint16_t)((uint16_t)buf[0] | ((uint16_t)buf[1] << 8));
    CHECK(written == 2 && (status_word & 0x0100u) == 0u);
    CHECK(dn_device_indicator_status(&dev, &ind) == DN_OK);
    CHECK(ind.switch_mismatches == 0u && ind.module_faults == 0u);

    /* Move again, then Reset applies new HW switch values and clears 0x03/1/6..=7 */
    CHECK(dn_device_update_hardware_switches(&dev, 22, DN_BAUD_500K) == DN_OK);
    CHECK(dn_device_reset(&dev, DN_CIP_RESET_POWER_CYCLE) == DN_OK);
    CHECK(dn_device_mac_id(&dev, &mac) == DN_OK && mac == 22);
    CHECK(dn_device_baud_rate(&dev, &baud) == DN_OK && baud == DN_BAUD_500K);
    const dn_request_t sw6 = {3, 1, 6, 0x0e, 1};
    const dn_request_t sw7 = {3, 1, 7, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &sw6, NULL, 0, buf, sizeof buf, &written) == DN_OK && buf[0] == 0);
    CHECK(dn_device_dispatch(&dev, &sw7, NULL, 0, buf, sizeof buf, &written) == DN_OK && buf[0] == 0);

    /* 0x03/1/4 bus_off_counter reset-to-0; Bus-Off must NOT set DN_MOD_FAULT_MAJOR_RECOVERABLE */
    CHECK(dn_device_bus_off(&dev) == DN_OK);
    CHECK(dn_device_indicator_status(&dev, &ind) == DN_OK);
    CHECK(ind.net_state == DN_NET_FAULT && !(ind.module_faults & DN_MOD_FAULT_MAJOR_RECOVERABLE));
    const dn_request_t bo_get = {3, 1, 4, 0x0e, 1};
    const dn_request_t bo_set = {3, 1, 4, 0x10, 1};
    CHECK(dn_device_dispatch(&dev, &bo_get, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 1 && buf[0] == 1);
    const uint8_t nonzero = 7;
    CHECK(dn_device_dispatch(&dev, &bo_set, &nonzero, 1, NULL, 0, &written) == DN_OK);
    CHECK(dn_device_dispatch(&dev, &bo_get, NULL, 0, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 1 && buf[0] == 0);

    CHECK(dn_device_deinit(&dev) == DN_OK);
    return 0;
}

static int test_software_switches_and_profile_hooks(void) {
    static dn_device_storage_t dev = DN_STORAGE_INIT;
    static dn_device_storage_t mfc = DN_STORAGE_INIT;
    static dn_device_storage_t emfc = DN_STORAGE_INIT;
    nv_mem_t nv = {.has_mac = 1, .mac = 21, .has_baud = 1, .baud = DN_BAUD_500K};
    const dn_device_hooks_t nv_hooks = {
        .ctx = &nv,
        .nv_load = nv_load,
        .nv_save = nv_save,
        .nv_clear_all = nv_clear,
    };
    const dn_device_config_t cfg = {
        .major_revision = 1, .minor_revision = 1,
        .serial_number = 0x11223344u,
        .vendor_id = 0x1234u,
        .product_code = 39u,
        .mac_id = 9,
        .baud_rate = DN_BAUD_125K,
        .switches = {DN_SWITCH_SOFTWARE, DN_SWITCH_SOFTWARE, 64, 3},
    };
    cal_ctx_t cal_ctx = {.cal_status = DN_CIP_STATUS_SUCCESS};

    CHECK(dn_device_init(&dev, sizeof dev, &cfg, 0x27, &nv_hooks) == DN_OK);

    uint8_t mac = 0, baud = 0, pending = 0, boi = 0xffu;
    CHECK(dn_device_mac_id(&dev, &mac) == DN_OK && mac == 21);
    CHECK(dn_device_baud_rate(&dev, &baud) == DN_OK && baud == DN_BAUD_500K);
    CHECK(dn_device_pending_baud_rate(&dev, &pending) == DN_OK && pending == DN_BAUD_500K);
    CHECK(dn_device_boi(&dev, &boi) == DN_OK && boi == DN_DN_BOI_HOLD);

    /* 0x03/1/8..=9 report raw PGM values (64, 3) */
    uint8_t buf[8];
    size_t written = 0;
    const dn_request_t sw8 = {3, 1, 8, 0x0e, 1};
    const dn_request_t sw9 = {3, 1, 9, 0x0e, 1};
    CHECK(dn_device_dispatch(&dev, &sw8, NULL, 0, buf, sizeof buf, &written) == DN_OK && buf[0] == 64);
    CHECK(dn_device_dispatch(&dev, &sw9, NULL, 0, buf, sizeof buf, &written) == DN_OK && buf[0] == 3);

    /* 0x03/1/2 SET updates pending_baud_rate + NV without changing active baud until reset */
    const dn_request_t set_baud = {3, 1, 2, 0x10, 1};
    const uint8_t new_baud = DN_BAUD_250K;
    CHECK(dn_device_dispatch(&dev, &set_baud, &new_baud, 1, NULL, 0, &written) == DN_OK);
    CHECK(nv.has_baud == 1 && nv.baud == DN_BAUD_250K);
    CHECK(dn_device_baud_rate(&dev, &baud) == DN_OK && baud == DN_BAUD_500K);
    CHECK(dn_device_pending_baud_rate(&dev, &pending) == DN_OK && pending == DN_BAUD_250K);

    CHECK(dn_device_reset(&dev, DN_CIP_RESET_POWER_CYCLE) == DN_OK);
    CHECK(dn_device_baud_rate(&dev, &baud) == DN_OK && baud == DN_BAUD_250K);

    CHECK(dn_device_reset(&dev, DN_CIP_RESET_RESTORE_OUT_OF_BOX) == DN_OK);
    CHECK(nv.clears == 1 && nv.has_mac && nv.mac == DN_DN_MAC_ID_OUT_OF_BOX);
    CHECK(nv.has_baud && nv.baud == DN_BAUD_125K);
    CHECK(dn_device_deinit(&dev) == DN_OK);
    /* Simulate power loss by rebuilding the device against the same store. */
    CHECK(dn_device_init(&dev, sizeof dev, &cfg, 0x27, &nv_hooks) == DN_OK);
    CHECK(dn_device_mac_id(&dev, &mac) == DN_OK && mac == DN_DN_MAC_ID_OUT_OF_BOX);
    CHECK(dn_device_baud_rate(&dev, &baud) == DN_OK && baud == DN_BAUD_125K);
    CHECK(dn_device_deinit(&dev) == DN_OK);

    /* MFC & EMFC init with embedded switches + sensor calibration callback */
    const dn_mfc_hooks_t mfc_hooks = {
        .capabilities = 0u,
        .read_int_inputs = mfc_read_stub,
        .apply_int_outputs = apply_stub,
    };
    const dn_emfc_hooks_t emfc_hooks = {
        .ctx = &cal_ctx,
        .capabilities = DN_PROFILE_CAP_EMFC_DEFAULT & ~DN_PROFILE_CAP_REAL,
        .read_int_inputs = emfc_read_stub,
        .apply_int_outputs = apply_stub,
        .calibrate_sensor = on_cal,
    };
    dn_device_config_t mfc_cfg = cfg;
    mfc_cfg.switches = (dn_switch_config_t){DN_SWITCH_HARDWARE, DN_SWITCH_DEFAULT, 18, 0};
    dn_device_config_t emfc_cfg = cfg;
    emfc_cfg.switches = (dn_switch_config_t){DN_SWITCH_HARDWARE, DN_SWITCH_HARDWARE, 19, DN_BAUD_500K};
    CHECK(dn_mfc_init(&mfc, sizeof mfc, &mfc_cfg, NULL, &mfc_hooks) == DN_OK);
    CHECK(dn_emfc_init(&emfc, sizeof emfc, &emfc_cfg, NULL, &emfc_hooks) == DN_OK);
    CHECK(dn_device_mac_id(&mfc, &mac) == DN_OK && mac == 18);
    CHECK(dn_device_baud_rate(&mfc, &baud) == DN_OK && baud == DN_BAUD_125K);
    CHECK(dn_device_mac_id(&emfc, &mac) == DN_OK && mac == 19);
    CHECK(dn_device_baud_rate(&emfc, &baud) == DN_OK && baud == DN_BAUD_500K);

    const dn_request_t zero_s3 = {0x31, 3, 0, 0x4b, 0};
    CHECK(dn_device_dispatch(&emfc, &zero_s3, NULL, 0, NULL, 0, &written) == DN_OK);
    CHECK(cal_ctx.cal_calls == 1 && cal_ctx.last_cal.instance_id == 3 &&
          cal_ctx.last_cal.service == DN_SEMI_SENSOR_SVC_ZERO_ADJUST);

    cal_ctx.cal_status = DN_CIP_STATUS_OBJECT_STATE_CONFLICT;
    CHECK(dn_device_dispatch(&emfc, &zero_s3, NULL, 0, NULL, 0, &written) == DN_CIP_STATUS_OBJECT_STATE_CONFLICT);
    CHECK(cal_ctx.cal_calls == 2);

    /* Without calibrate_sensor (mfc_hooks), Zero_Adjust returns ServiceNotSupported (0x08) */
    const dn_request_t zero_s1 = {0x31, 1, 0, 0x4b, 0};
    CHECK(dn_device_dispatch(&mfc, &zero_s1, NULL, 0, NULL, 0, &written) ==
          DN_CIP_STATUS_SERVICE_NOT_SUPPORTED);
    CHECK(cal_ctx.cal_calls == 2);

    CHECK(dn_device_deinit(&emfc) == DN_OK);
    CHECK(dn_device_deinit(&mfc) == DN_OK);
    return 0;
}

int main(void) {
    int rc = test_hardware_switches_and_bus_off();
    if (!rc) rc = test_software_switches_and_profile_hooks();
    return rc;
}
