/* Freestanding C11 tests for the unified C extension APIs:
 * - Custom CIP classes (`dn_device_set_custom_classes`)
 * - Custom CIP attributes on built-in & profile classes (`dn_device_set_custom_attributes`)
 * - Unified custom/generic assemblies across Generic and EMFC (`dn_device_set_assemblies`)
 * - Message Router Multiple_Service_Packet (0x0A) and device diagnostics APIs.
 *
 * Protocol references:
 * - CIP Vol. 1 Ed. 3.37 §§5A-2 (Identity), 5A-3 (Message Router / 0x0A), 5A-5 (Assembly),
 *   5A-36 (S-Analog Sensor 0x31), 6-39 (EMFC), App. A-4.10
 * - DeviceNet Vol. 3 Ed. 1.16 §§2-7.3.4, 3-5, 3-11
 */
#include "devicenet.h"

_Static_assert(DN_MAX_CUSTOM_CLASSES == 8u, "DN_MAX_CUSTOM_CLASSES must be 8");
_Static_assert(DN_MAX_CUSTOM_ASSEMBLIES == 8u, "DN_MAX_CUSTOM_ASSEMBLIES must be 8");
_Static_assert(DN_MAX_CUSTOM_ATTRS == 16u, "DN_MAX_CUSTOM_ATTRS must be 16");
_Static_assert(DN_CUSTOM_ATTR_MIN_ID == 100u, "DN_CUSTOM_ATTR_MIN_ID must be 100");
_Static_assert(DN_ATTR_ACCESS_RO == 0u, "DN_ATTR_ACCESS_RO must be 0");
_Static_assert(DN_ATTR_ACCESS_RW == 1u, "DN_ATTR_ACCESS_RW must be 1");
_Static_assert(sizeof(dn_assembly_spec_t) == 4u, "dn_assembly_spec_t layout mismatch");
_Static_assert(sizeof(dn_custom_attr_spec_t) == 8u, "dn_custom_attr_spec_t layout mismatch");
_Static_assert(sizeof(dn_device_diagnostics_t) == 40u, "dn_device_diagnostics_t layout mismatch");
_Static_assert(DN_CIP_SVC_MULTIPLE_SERVICE_PACKET == 0x0Au, "Multiple_Service_Packet service ID");
_Static_assert(DN_CIP_STATUS_EMBEDDED_SERVICE_ERROR == 0x1Eu, "EmbeddedServiceError status code");

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)

static dn_device_storage_t g_dev = DN_STORAGE_INIT;
static dn_tx_token_t g_last_tok = 0u;

typedef struct {
    uint16_t reg_val;
    uint16_t id_attr100_ro;
    uint16_t id_attr101_rw;
    uint32_t sensor_ufs[3]; /* 0x31 instances 1..=3 attr 110 */
    uint8_t input_img[4];
    uint8_t output_img[2];
    uint32_t custom_calls;
    uint32_t attr_reads;
    uint32_t attr_writes;
    uint32_t asm_reads;
    uint32_t asm_writes;
    int16_t emfc_flow;
    int16_t emfc_sp;
} test_app_t;

typedef struct {
    uint8_t in100[4];
    uint8_t out101[2];
    uint8_t in102[2];
    uint32_t reads;
    uint32_t writes;
} emfc_vendor_asm_ctx_t;

static test_app_t g_app;
static emfc_vendor_asm_ctx_t g_emfc_asm;

static dn_cip_status_t custom_dispatch(void *ctx,
                                       const dn_request_t *req,
                                       const uint8_t *in_data,
                                       size_t in_len,
                                       uint8_t *out_data,
                                       size_t out_cap,
                                       size_t *out_len,
                                       uint8_t *out_additional,
                                       uint8_t *out_has_additional) {
    test_app_t *app = ctx;
    app->custom_calls++;
    if (req->instance_id != 1u) {
        *out_additional = 0x55u;
        *out_has_additional = 1u;
        return DN_CIP_STATUS_OBJECT_DOES_NOT_EXIST;
    }
    if (req->service == DN_CIP_SVC_GET_ATTRIBUTE_SINGLE &&
        req->has_attribute == 1u && req->attribute_id == 1u) {
        if (out_cap < 2u || out_data == NULL) {
            return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
        }
        out_data[0] = (uint8_t)(app->reg_val & 0xFFu);
        out_data[1] = (uint8_t)(app->reg_val >> 8);
        *out_len = 2u;
        return DN_CIP_STATUS_SUCCESS;
    }
    if (req->service == DN_CIP_SVC_SET_ATTRIBUTE_SINGLE &&
        req->has_attribute == 1u && req->attribute_id == 1u) {
        if (in_len < 2u || in_data == NULL) {
            return DN_CIP_STATUS_NOT_ENOUGH_DATA;
        }
        if (in_len > 2u) {
            return DN_CIP_STATUS_TOO_MUCH_DATA;
        }
        app->reg_val = (uint16_t)((uint16_t)in_data[0] | ((uint16_t)in_data[1] << 8));
        *out_len = 0u;
        return DN_CIP_STATUS_SUCCESS;
    }
    if (req->service == 0x4Bu && req->has_attribute == 0u) {
        if (out_cap < 1u || out_data == NULL) {
            return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
        }
        out_data[0] = (uint8_t)(req->class_id & 0xFFu);
        *out_len = 1u;
        return DN_CIP_STATUS_SUCCESS;
    }
    return DN_CIP_STATUS_ATTRIBUTE_NOT_SUPPORTED;
}

static dn_cip_status_t read_custom_attr(void *ctx,
                                        uint16_t class_id,
                                        uint16_t instance_id,
                                        uint16_t attr_id,
                                        uint8_t *out_data,
                                        size_t out_cap,
                                        size_t *out_len) {
    test_app_t *app = ctx;
    app->attr_reads++;
    if (class_id == DN_CIP_CLASS_IDENTITY && instance_id == 1u && attr_id == 100u) {
        if (out_cap < 2u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
        out_data[0] = (uint8_t)(app->id_attr100_ro & 0xFFu);
        out_data[1] = (uint8_t)(app->id_attr100_ro >> 8);
        *out_len = 2u;
        return DN_CIP_STATUS_SUCCESS;
    }
    if (class_id == DN_CIP_CLASS_IDENTITY && instance_id == 1u && attr_id == 101u) {
        if (out_cap < 2u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
        out_data[0] = (uint8_t)(app->id_attr101_rw & 0xFFu);
        out_data[1] = (uint8_t)(app->id_attr101_rw >> 8);
        *out_len = 2u;
        return DN_CIP_STATUS_SUCCESS;
    }
    if (class_id == DN_SEMI_CLASS_SENSOR && attr_id == 110u &&
        instance_id >= 1u && instance_id <= 3u) {
        if (out_cap < 4u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
        uint32_t v = app->sensor_ufs[instance_id - 1u];
        out_data[0] = (uint8_t)(v & 0xFFu);
        out_data[1] = (uint8_t)((v >> 8) & 0xFFu);
        out_data[2] = (uint8_t)((v >> 16) & 0xFFu);
        out_data[3] = (uint8_t)((v >> 24) & 0xFFu);
        *out_len = 4u;
        return DN_CIP_STATUS_SUCCESS;
    }
    if (class_id == DN_SEMI_CLASS_SENSOR && instance_id == 1u && attr_id == 111u) {
        if (out_cap < 1u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
        out_data[0] = 0x5Au;
        *out_len = 1u;
        return DN_CIP_STATUS_SUCCESS;
    }
    return DN_CIP_STATUS_ATTRIBUTE_NOT_SUPPORTED;
}

static dn_cip_status_t write_custom_attr(void *ctx,
                                         uint16_t class_id,
                                         uint16_t instance_id,
                                         uint16_t attr_id,
                                         const uint8_t *data,
                                         size_t len) {
    test_app_t *app = ctx;
    app->attr_writes++;
    if (class_id == DN_CIP_CLASS_IDENTITY && instance_id == 1u && attr_id == 101u) {
        if (len < 2u) return DN_CIP_STATUS_NOT_ENOUGH_DATA;
        if (len > 2u) return DN_CIP_STATUS_TOO_MUCH_DATA;
        app->id_attr101_rw = (uint16_t)((uint16_t)data[0] | ((uint16_t)data[1] << 8));
        return DN_CIP_STATUS_SUCCESS;
    }
    if (class_id == DN_SEMI_CLASS_SENSOR && attr_id == 110u &&
        instance_id >= 1u && instance_id <= 3u) {
        if (len < 4u) return DN_CIP_STATUS_NOT_ENOUGH_DATA;
        if (len > 4u) return DN_CIP_STATUS_TOO_MUCH_DATA;
        app->sensor_ufs[instance_id - 1u] =
            (uint32_t)data[0] | ((uint32_t)data[1] << 8) |
            ((uint32_t)data[2] << 16) | ((uint32_t)data[3] << 24);
        return DN_CIP_STATUS_SUCCESS;
    }
    return DN_CIP_STATUS_ATTRIBUTE_NOT_SUPPORTED;
}

static dn_cip_status_t read_generic_asm(void *ctx,
                                        uint16_t instance_id,
                                        uint8_t *out,
                                        size_t cap,
                                        size_t *written) {
    test_app_t *app = ctx;
    app->asm_reads++;
    if (instance_id == 100u) {
        if (cap < 4u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
        for (size_t i = 0; i < 4u; ++i) out[i] = app->input_img[i];
        *written = 4u;
        return DN_CIP_STATUS_SUCCESS;
    }
    if (instance_id == 101u) {
        if (cap < 2u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
        out[0] = app->output_img[0];
        out[1] = app->output_img[1];
        *written = 2u;
        return DN_CIP_STATUS_SUCCESS;
    }
    return DN_CIP_STATUS_OBJECT_DOES_NOT_EXIST;
}

static dn_cip_status_t write_generic_asm(void *ctx,
                                         uint16_t instance_id,
                                         const uint8_t *data,
                                         size_t len) {
    test_app_t *app = ctx;
    if (instance_id != 101u || len != 2u) {
        return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    }
    app->asm_writes++;
    app->output_img[0] = data[0];
    app->output_img[1] = data[1];
    /* Mirror consumed output into input bytes [2..4] so Poll echoes the command. */
    app->input_img[2] = data[0];
    app->input_img[3] = data[1];
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t read_emfc_vendor_asm(void *ctx,
                                            uint16_t instance_id,
                                            uint8_t *out,
                                            size_t cap,
                                            size_t *written) {
    emfc_vendor_asm_ctx_t *v = ctx;
    v->reads++;
    if (instance_id == 100u) {
        if (cap < 4u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
        for (size_t i = 0; i < 4u; ++i) out[i] = v->in100[i];
        *written = 4u;
        return DN_CIP_STATUS_SUCCESS;
    }
    if (instance_id == 101u) {
        if (cap < 2u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
        out[0] = v->out101[0];
        out[1] = v->out101[1];
        *written = 2u;
        return DN_CIP_STATUS_SUCCESS;
    }
    if (instance_id == 102u) {
        if (cap < 2u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
        out[0] = v->in102[0];
        out[1] = v->in102[1];
        *written = 2u;
        return DN_CIP_STATUS_SUCCESS;
    }
    return DN_CIP_STATUS_OBJECT_DOES_NOT_EXIST;
}

static dn_cip_status_t write_emfc_vendor_asm(void *ctx,
                                             uint16_t instance_id,
                                             const uint8_t *data,
                                             size_t len) {
    emfc_vendor_asm_ctx_t *v = ctx;
    if (instance_id != 101u || len != 2u) {
        return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    }
    v->writes++;
    v->out101[0] = data[0];
    v->out101[1] = data[1];
    v->in100[2] = data[0];
    v->in100[3] = data[1];
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t emfc_read_int(void *ctx, dn_emfc_int_inputs_t *out) {
    const test_app_t *app = ctx;
    out->base.status = 0x01u;
    out->base.override_mode = DN_SEMI_ACTUATOR_OVERRIDE_NORMAL;
    out->base.flow = app->emfc_flow;
    out->base.setpoint = app->emfc_sp;
    out->base.valve = 50;
    out->pressure = 700;
    out->temperature = 250;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t emfc_apply_int(void *ctx, const dn_int_output_update_t *u) {
    test_app_t *app = ctx;
    if (u->fields & DN_OUTPUT_SETPOINT) {
        app->emfc_sp = u->setpoint;
    }
    return DN_CIP_STATUS_SUCCESS;
}

static int object_list_has(const uint8_t *buf, size_t len, uint16_t cls) {
    if (len < 2u) return 0;
    uint16_t count = (uint16_t)((uint16_t)buf[0] | ((uint16_t)buf[1] << 8));
    if (len != 2u + (size_t)count * 2u) return 0;
    for (uint16_t i = 0; i < count; ++i) {
        size_t off = 2u + (size_t)i * 2u;
        uint16_t cur = (uint16_t)((uint16_t)buf[off] | ((uint16_t)buf[off + 1u] << 8));
        if (cur == cls) return 1;
    }
    return 0;
}

static size_t build_msp(uint8_t *dst,
                        size_t cap,
                        const uint8_t *const *subs,
                        const size_t *lens,
                        uint16_t count) {
    size_t cursor = 2u + (size_t)count * 2u;
    if (cursor > cap) return 0u;
    dst[0] = (uint8_t)(count & 0xFFu);
    dst[1] = (uint8_t)(count >> 8);
    for (uint16_t i = 0; i < count; ++i) {
        size_t off_slot = 2u + (size_t)i * 2u;
        dst[off_slot] = (uint8_t)(cursor & 0xFFu);
        dst[off_slot + 1u] = (uint8_t)(cursor >> 8);
        if (cursor + lens[i] > cap) return 0u;
        for (size_t j = 0; j < lens[i]; ++j) {
            dst[cursor + j] = subs[i][j];
        }
        cursor += lens[i];
    }
    return cursor;
}

static dn_status_t send_frame(uint16_t id, const uint8_t *bytes, uint8_t len) {
    dn_can_frame_t frame = {.id = id, .len = len};
    for (uint8_t i = 0; i < len; ++i) {
        frame.data[i] = bytes[i];
    }
    return dn_device_on_frame(&g_dev, &frame);
}

static int take_frame(uint16_t id, const uint8_t *expected, uint8_t len) {
    dn_can_frame_t frame;
    if (dn_device_pending_tx(&g_dev, &frame, &g_last_tok) != DN_OK) return 0;
    if (frame.id != id || frame.len != len) return 0;
    for (uint8_t i = 0; i < len; ++i) {
        if (frame.data[i] != expected[i]) return 0;
    }
    return dn_device_tx_complete(&g_dev, g_last_tok, 1u) == DN_OK;
}

static int test_generic_slave_extensions_msp_and_diagnostics(void) {
    const dn_device_config_t cfg = {
        .serial_number = 0x11223344u,
        .vendor_id = 0x1234u,
        .product_code = 0x0077u,
        .major_revision = 1u,
        .minor_revision = 2u,
        .mac_id = 5u,
        .baud_rate = DN_BAUD_125K,
        .mode = DN_MODE_GROUP2_ONLY,
    };
    const dn_assembly_spec_t specs[2] = {
        {.instance_id = 100u, .direction = DN_IO_DIR_INPUT, .byte_len = 4u},
        {.instance_id = 101u, .direction = DN_IO_DIR_OUTPUT, .byte_len = 2u},
    };
    const uint16_t custom_cls[1] = {0x64u};
    const uint16_t bad_cls[1] = {DN_CIP_CLASS_ASSEMBLY};

    g_app = (test_app_t){
        .reg_val = 0x2211u,
        .id_attr100_ro = 0xBEEFu,
        .id_attr101_rw = 0x1020u,
        .input_img = {0x10u, 0x20u, 0x00u, 0x00u},
        .output_img = {0x00u, 0x00u},
    };

    CHECK(dn_device_init(&g_dev, sizeof g_dev, &cfg, 0x00u, NULL) == DN_OK);

    /* Reject non-vendor classes (0x04, 0x63, 0xC8, 0xF1..=0xF6, 0x2FF, 0x500) and accept boundaries. */
    const uint16_t rejected_cls[] = {
        bad_cls[0], 0x0063u, 0x00C8u, 0x00F1u, 0x00F2u, 0x00F3u, 0x00F4u, 0x00F5u, 0x00F6u, 0x02FFu, 0x0500u
    };
    for (size_t i = 0; i < sizeof(rejected_cls) / sizeof(rejected_cls[0]); ++i) {
        const dn_custom_class_hooks_t bad_custom = {
            .ctx = &g_app,
            .dispatch = custom_dispatch,
            .class_ids = &rejected_cls[i],
            .class_count = 1u,
        };
        CHECK(dn_device_set_custom_classes(&g_dev, &bad_custom) == DN_INVALID);
    }

    const uint16_t boundary_cls[4] = {0x0064u, 0x00C7u, 0x0300u, 0x04FFu};
    const dn_custom_class_hooks_t boundary_custom = {
        .ctx = &g_app,
        .dispatch = custom_dispatch,
        .class_ids = boundary_cls,
        .class_count = 4u,
    };
    CHECK(dn_device_set_custom_classes(&g_dev, &boundary_custom) == DN_OK);

    /* Validate custom attribute rejection rules: <100, class 0, bad access, RW w/o writer, overlap. */
    const dn_custom_attr_spec_t bad_low[1] = {
        {.class_id = DN_CIP_CLASS_IDENTITY, .instance_id = 1u, .attr_id = 99u, .access = DN_ATTR_ACCESS_RO},
    };
    const dn_custom_attr_hooks_t bad_low_hooks = {
        .ctx = &g_app, .attrs = bad_low, .attr_count = 1u, .read_attr = read_custom_attr,
    };
    CHECK(dn_device_set_custom_attributes(&g_dev, &bad_low_hooks) == DN_INVALID);

    /* CIP Vol. 1 Ed. 3.37 Table 4-10.6 reserves the gap after 199. */
    dn_custom_attr_spec_t boundary_attr = bad_low[0];
    dn_custom_attr_hooks_t boundary_attrs = bad_low_hooks;
    boundary_attrs.attrs = &boundary_attr;
    boundary_attr.attr_id = 200u;
    CHECK(dn_device_set_custom_attributes(&g_dev, &boundary_attrs) == DN_INVALID);
    boundary_attr.attr_id = 0x900u;
    CHECK(dn_device_set_custom_attributes(&g_dev, &boundary_attrs) == DN_OK);

    const dn_custom_attr_spec_t bad_zero_cls[1] = {
        {.class_id = 0u, .instance_id = 1u, .attr_id = 100u, .access = DN_ATTR_ACCESS_RO},
    };
    const dn_custom_attr_hooks_t bad_zero_hooks = {
        .ctx = &g_app, .attrs = bad_zero_cls, .attr_count = 1u, .read_attr = read_custom_attr,
    };
    CHECK(dn_device_set_custom_attributes(&g_dev, &bad_zero_hooks) == DN_INVALID);

    const dn_custom_attr_spec_t bad_access[1] = {
        {.class_id = DN_CIP_CLASS_IDENTITY, .instance_id = 1u, .attr_id = 100u, .access = 2u},
    };
    const dn_custom_attr_hooks_t bad_access_hooks = {
        .ctx = &g_app, .attrs = bad_access, .attr_count = 1u, .read_attr = read_custom_attr,
    };
    CHECK(dn_device_set_custom_attributes(&g_dev, &bad_access_hooks) == DN_INVALID);

    const dn_custom_attr_spec_t rw_no_writer[1] = {
        {.class_id = DN_CIP_CLASS_IDENTITY, .instance_id = 1u, .attr_id = 101u, .access = DN_ATTR_ACCESS_RW},
    };
    const dn_custom_attr_hooks_t rw_no_writer_hooks = {
        .ctx = &g_app, .attrs = rw_no_writer, .attr_count = 1u, .read_attr = read_custom_attr,
    };
    CHECK(dn_device_set_custom_attributes(&g_dev, &rw_no_writer_hooks) == DN_INVALID);

    const dn_custom_attr_spec_t overlap_specs[2] = {
        {.class_id = DN_CIP_CLASS_IDENTITY, .instance_id = 0u, .attr_id = 101u, .access = DN_ATTR_ACCESS_RW},
        {.class_id = DN_CIP_CLASS_IDENTITY, .instance_id = 1u, .attr_id = 101u, .access = DN_ATTR_ACCESS_RW},
    };
    const dn_custom_attr_hooks_t overlap_hooks = {
        .ctx = &g_app,
        .attrs = overlap_specs,
        .attr_count = 2u,
        .read_attr = read_custom_attr,
        .write_attr = write_custom_attr,
    };
    CHECK(dn_device_set_custom_attributes(&g_dev, &overlap_hooks) == DN_INVALID);

    /* Register generic I/O assemblies, custom class 0x64, and Identity custom attrs 100 (RO) / 101 (RW). */
    const dn_assembly_hooks_t asm_hooks = {
        .ctx = &g_app,
        .assemblies = specs,
        .assembly_count = 2u,
        .read_assembly = read_generic_asm,
        .write_assembly = write_generic_asm,
    };
    const dn_custom_class_hooks_t custom_hooks = {
        .ctx = &g_app,
        .dispatch = custom_dispatch,
        .class_ids = custom_cls,
        .class_count = 1u,
    };
    const dn_custom_attr_spec_t id_attrs[2] = {
        {.class_id = DN_CIP_CLASS_IDENTITY, .instance_id = 1u, .attr_id = 100u, .access = DN_ATTR_ACCESS_RO},
        {.class_id = DN_CIP_CLASS_IDENTITY, .instance_id = 0u, .attr_id = 101u, .access = DN_ATTR_ACCESS_RW},
    };
    const dn_custom_attr_hooks_t attr_hooks = {
        .ctx = &g_app,
        .attrs = id_attrs,
        .attr_count = 2u,
        .read_attr = read_custom_attr,
        .write_attr = write_custom_attr,
    };
    CHECK(dn_device_set_assemblies(&g_dev, &asm_hooks) == DN_OK);
    CHECK(dn_device_set_custom_classes(&g_dev, &custom_hooks) == DN_OK);
    CHECK(dn_device_set_custom_attributes(&g_dev, &attr_hooks) == DN_OK);

    /* Verify RO enforcement in Rust (0x0E without invoking C write_attr) and non-existent instance 0x01/2 -> 0x16. */
    uint8_t buf[128];
    size_t written = 0u;
    const dn_request_t get_id100 = {DN_CIP_CLASS_IDENTITY, 1u, 100u, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u};
    const dn_request_t set_id100 = {DN_CIP_CLASS_IDENTITY, 1u, 100u, DN_CIP_SVC_SET_ATTRIBUTE_SINGLE, 1u};
    const dn_request_t get_id2_101 = {DN_CIP_CLASS_IDENTITY, 2u, 101u, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u};
    const uint8_t two_bytes[2] = {0x34u, 0x12u};
    /* Static Assembly class revision and class-level services (Tables 5A-5.3 and 5A-5.5). */
    const dn_request_t get_rev = {DN_CIP_CLASS_ASSEMBLY, 0u, DN_CIP_CLASS_ATTR_REVISION,
                                  DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u};
    const dn_request_t set_rev = {DN_CIP_CLASS_ASSEMBLY, 0u, DN_CIP_CLASS_ATTR_REVISION,
                                  DN_CIP_SVC_SET_ATTRIBUTE_SINGLE, 1u};
    CHECK(dn_device_dispatch(&g_dev, &get_rev, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 2u && buf[0] == 3u && buf[1] == 0u);
    CHECK(dn_device_dispatch(&g_dev, &set_rev, two_bytes, 2u, NULL, 0u, &written) ==
          DN_CIP_STATUS_SERVICE_NOT_SUPPORTED);
    CHECK(dn_device_dispatch(&g_dev, &get_id100, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 2u && buf[0] == 0xEFu && buf[1] == 0xBEu);
    CHECK(dn_device_dispatch(&g_dev, &set_id100, two_bytes, 2u, NULL, 0u, &written) ==
          DN_CIP_STATUS_ATTRIBUTE_NOT_SETTABLE);
    CHECK(g_app.attr_writes == 0u);
    CHECK(dn_device_dispatch(&g_dev, &get_id2_101, NULL, 0u, buf, sizeof buf, &written) ==
          DN_CIP_STATUS_OBJECT_DOES_NOT_EXIST);

    /* Bind Poll (100 input / 101 output) and verify capability becomes Allocatable. */
    CHECK(dn_device_select_predefined(&g_dev, DN_DN_ALLOC_POLL, 100u, 101u) == DN_OK);
    dn_predefined_capability_t cap = DN_CAP_DISABLED;
    CHECK(dn_device_predefined_capability(&g_dev, DN_DN_ALLOC_POLL, &cap) == DN_OK);
    CHECK(cap == DN_CAP_ALLOCATABLE);
    CHECK(dn_device_set_assemblies(&g_dev, &asm_hooks) == DN_STATE);

    /* 0x02/1/1 Object_list must include both Assembly (0x04) and custom class 0x64. */
    const dn_request_t obj_list_req = {
        DN_CIP_CLASS_MESSAGE_ROUTER, DN_CIP_INSTANCE_DEFAULT,
        DN_CIP_MR_ATTR_OBJECT_LIST, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u,
    };
    CHECK(dn_device_dispatch(&g_dev, &obj_list_req, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
    CHECK(object_list_has(buf, written, DN_CIP_CLASS_ASSEMBLY));
    CHECK(object_list_has(buf, written, 0x64u));

    /* Local Multiple_Service_Packet (0x0A): GET 0x01/1/1 + SET 0x01/1/101 + GET 0x01/1/101 + SET/GET 0x64/1/1. */
    const uint8_t sub1[] = {0x0Eu, 0x03u, 0x20u, 0x01u, 0x24u, 0x01u, 0x30u, 0x01u};
    const uint8_t sub2[] = {0x10u, 0x03u, 0x20u, 0x01u, 0x24u, 0x01u, 0x30u, 0x65u, 0x34u, 0x12u};
    const uint8_t sub3[] = {0x0Eu, 0x03u, 0x20u, 0x01u, 0x24u, 0x01u, 0x30u, 0x65u};
    const uint8_t sub4[] = {0x10u, 0x03u, 0x20u, 0x64u, 0x24u, 0x01u, 0x30u, 0x01u, 0x78u, 0x56u};
    const uint8_t sub5[] = {0x0Eu, 0x03u, 0x20u, 0x64u, 0x24u, 0x01u, 0x30u, 0x01u};
    const uint8_t *const subs_ok[5] = {sub1, sub2, sub3, sub4, sub5};
    const size_t lens_ok[5] = {sizeof sub1, sizeof sub2, sizeof sub3, sizeof sub4, sizeof sub5};
    uint8_t msp_in[96];
    size_t msp_in_len = build_msp(msp_in, sizeof msp_in, subs_ok, lens_ok, 5u);
    CHECK(msp_in_len > 0u);

    const dn_request_t msp_req = {
        DN_CIP_CLASS_MESSAGE_ROUTER, DN_CIP_INSTANCE_DEFAULT, 0u,
        DN_CIP_SVC_MULTIPLE_SERVICE_PACKET, 0u,
    };
    CHECK(dn_device_dispatch(&g_dev, &msp_req, msp_in, msp_in_len, buf, sizeof buf, &written) == DN_OK);
    /* Header: count=5, offsets=[12, 18, 22, 28, 32]; replies: 6B + 4B + 6B + 4B + 6B = 38B total. */
    CHECK(written == 38u && buf[0] == 5u && buf[1] == 0u);
    CHECK(buf[2] == 12u && buf[4] == 18u && buf[6] == 22u && buf[8] == 28u && buf[10] == 32u);
    CHECK(buf[12] == 0x8Eu && buf[14] == 0u && buf[16] == 0x34u && buf[17] == 0x12u);
    CHECK(buf[18] == 0x90u && buf[20] == 0u);
    CHECK(buf[22] == 0x8Eu && buf[24] == 0u && buf[26] == 0x34u && buf[27] == 0x12u);
    CHECK(buf[28] == 0x90u && buf[30] == 0u);
    CHECK(buf[32] == 0x8Eu && buf[34] == 0u && buf[36] == 0x78u && buf[37] == 0x56u);
    CHECK(g_app.id_attr101_rw == 0x1234u && g_app.reg_val == 0x5678u && g_app.attr_writes == 1u);

    /* Multiple_Service_Packet with one failing embedded request returns 0x1E. */
    const uint8_t sub_bad[] = {0x0Eu, 0x03u, 0x20u, 0x64u, 0x24u, 0x09u, 0x30u, 0x01u};
    const uint8_t *const subs_err[2] = {sub1, sub_bad};
    const size_t lens_err[2] = {sizeof sub1, sizeof sub_bad};
    msp_in_len = build_msp(msp_in, sizeof msp_in, subs_err, lens_err, 2u);
    CHECK(msp_in_len > 0u);
    CHECK(dn_device_dispatch(&g_dev, &msp_req, msp_in, msp_in_len, buf, sizeof buf, &written) ==
          DN_CIP_STATUS_EMBEDDED_SERVICE_ERROR);

    /* Early frame while Checking increments silent_drop_inactive_state. */
    const uint8_t alloc_req[] = {1u, DN_DN_SVC_ALLOCATE_MASTER_SLAVE, 3u, 1u,
                                 (uint8_t)(DN_DN_ALLOC_EXPLICIT | DN_DN_ALLOC_POLL), 1u};
    CHECK(send_frame(0x42Eu, alloc_req, sizeof alloc_req) == DN_OK);

    /* Complete Duplicate MAC admission for MAC 5 (CAN ID 0x42F). */
    const uint8_t dup_mac[] = {0u, 0x34u, 0x12u, 0x44u, 0x33u, 0x22u, 0x11u};
    CHECK(take_frame(0x42Fu, dup_mac, sizeof dup_mac));
    CHECK(dn_device_on_time(&g_dev, 1000u) == DN_OK);
    CHECK(take_frame(0x42Fu, dup_mac, sizeof dup_mac));
    CHECK(dn_device_on_time(&g_dev, 2000u) == DN_OK);
    CHECK(dn_device_set_custom_classes(&g_dev, &custom_hooks) == DN_STATE);
    CHECK(dn_device_set_custom_attributes(&g_dev, &attr_hooks) == DN_STATE);

    /* Allocate Explicit + Poll, configure Poll EPR, and run one Poll I/O exchange. */
    CHECK(send_frame(0x42Eu, alloc_req, sizeof alloc_req) == DN_OK);
    CHECK(take_frame(0x42Bu, (const uint8_t[]){1u, 0xCBu, 0u}, 3u));

    const uint8_t set_epr[] = {1u, DN_CIP_SVC_SET_ATTRIBUTE_SINGLE,
                               DN_CIP_CLASS_CONNECTION, DN_DN_CONN_INSTANCE_POLL,
                               DN_CIP_CONN_ATTR_EXPECTED_PACKET_RATE, 100u, 0u};
    CHECK(send_frame(0x42Cu, set_epr, sizeof set_epr) == DN_OK);
    CHECK(take_frame(0x42Bu, (const uint8_t[]){1u, 0x90u, 100u, 0u}, 4u));

    const uint8_t poll_cmd[] = {0xABu, 0xCDu};
    CHECK(send_frame(0x42Du, poll_cmd, sizeof poll_cmd) == DN_OK);
    CHECK(take_frame(0x3C5u, (const uint8_t[]){0x10u, 0x20u, 0xABu, 0xCDu}, 4u));
    CHECK(g_app.asm_writes == 1u && g_app.output_img[0] == 0xABu && g_app.output_img[1] == 0xCDu);

    /* Wire custom object error carries general status 0x16 and additional status 0x55. */
    const uint8_t bad_custom_wire[] = {1u, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 0x64u, 9u, 1u};
    CHECK(send_frame(0x42Cu, bad_custom_wire, sizeof bad_custom_wire) == DN_OK);
    CHECK(take_frame(0x42Bu, (const uint8_t[]){1u, DN_CIP_SVC_ERROR_RESPONSE,
                                               DN_CIP_STATUS_OBJECT_DOES_NOT_EXIST, 0x55u}, 4u));

    /* Trigger silent_drop_invalid_service (>0x7F), silent_drop_io_malformed, and bus_off_events. */
    const uint8_t invalid_svc[] = {1u, 0x8Eu, 0x01u, 0x01u, 0x01u};
    CHECK(send_frame(0x42Cu, invalid_svc, sizeof invalid_svc) == DN_OK);
    const uint8_t bad_poll_len[] = {0x01u, 0x02u, 0x03u};
    CHECK(send_frame(0x42Du, bad_poll_len, sizeof bad_poll_len) == DN_OK);
    CHECK(dn_device_bus_off(&g_dev) == DN_OK);
    CHECK(dn_device_reset(&g_dev, DN_CIP_RESET_POWER_CYCLE) == DN_OK);

    dn_device_diagnostics_t diag = {0};
    CHECK(dn_device_diagnostics(&g_dev, &diag) == DN_OK);
    CHECK(diag.rx_frames == 7u);
    CHECK(diag.tx_frames == 6u);
    CHECK(diag.silent_drop_inactive_state == 1u);
    CHECK(diag.silent_drop_invalid_service == 1u);
    CHECK(diag.silent_drop_io_malformed == 1u);
    CHECK(diag.bus_off_events == 1u);

    CHECK(dn_device_reset_diagnostics(&g_dev) == DN_OK);
    CHECK(dn_device_diagnostics(&g_dev, &diag) == DN_OK);
    CHECK(diag.rx_frames == 0u && diag.tx_frames == 0u && diag.rx_busy_drops == 0u &&
          diag.silent_drop_invalid_service == 0u && diag.silent_drop_io_malformed == 0u &&
          diag.silent_drop_inactive_state == 0u && diag.explicit_frag_errors == 0u &&
          diag.explicit_frag_retries == 0u && diag.io_frag_errors == 0u &&
          diag.bus_off_events == 0u);

    CHECK(dn_device_deinit(&g_dev) == DN_OK);
    return 0;
}

static int test_emfc_unified_assemblies_custom_attrs_vendor_class_and_msp(void) {
    const dn_device_config_t cfg = {
        .serial_number = 0x55667788u,
        .vendor_id = 0x1234u,
        .product_code = 0x0027u,
        .major_revision = 1u,
        .minor_revision = 0u,
        .mac_id = 6u,
        .baud_rate = DN_BAUD_250K,
        .mode = DN_MODE_GROUP2_ONLY,
    };
    const dn_emfc_hooks_t emfc_hooks = {
        .ctx = &g_app,
        .capabilities = DN_PROFILE_CAP_EMFC_DEFAULT & ~DN_PROFILE_CAP_REAL,
        .read_int_inputs = emfc_read_int,
        .apply_int_outputs = emfc_apply_int,
    };
    const uint16_t semi_cls[1] = {DN_SEMI_CLASS_SUPERVISOR};
    const uint16_t vendor_cls[1] = {0x65u};

    g_app = (test_app_t){
        .reg_val = 0xCAFEu,
        .sensor_ufs = {1000u, 2000u, 3000u},
        .emfc_flow = 321,
        .emfc_sp = 400,
    };
    g_emfc_asm = (emfc_vendor_asm_ctx_t){
        .in100 = {0xAAu, 0xBBu, 0x00u, 0x00u},
        .out101 = {0x00u, 0x00u},
        .in102 = {0x33u, 0x44u},
    };
    CHECK(dn_emfc_init(&g_dev, sizeof g_dev, &cfg, NULL, &emfc_hooks) == DN_OK);

    /* EMFC validates vendor assembly range 100..=199 and rejects S-series class collisions. */
    const dn_assembly_spec_t bad_low_asm[1] = {
        {.instance_id = 99u, .direction = DN_IO_DIR_INPUT, .byte_len = 2u},
    };
    const dn_assembly_hooks_t bad_low_asm_hooks = {
        .ctx = &g_emfc_asm,
        .assemblies = bad_low_asm,
        .assembly_count = 1u,
        .read_assembly = read_emfc_vendor_asm,
    };
    CHECK(dn_device_set_assemblies(&g_dev, &bad_low_asm_hooks) == DN_INVALID);

    const dn_assembly_spec_t bad_high_asm[1] = {
        {.instance_id = 200u, .direction = DN_IO_DIR_INPUT, .byte_len = 2u},
    };
    const dn_assembly_hooks_t bad_high_asm_hooks = {
        .ctx = &g_emfc_asm,
        .assemblies = bad_high_asm,
        .assembly_count = 1u,
        .read_assembly = read_emfc_vendor_asm,
    };
    CHECK(dn_device_set_assemblies(&g_dev, &bad_high_asm_hooks) == DN_INVALID);

    const dn_custom_class_hooks_t bad_semi = {
        .ctx = &g_app,
        .dispatch = custom_dispatch,
        .class_ids = semi_cls,
        .class_count = 1u,
    };
    CHECK(dn_device_set_custom_classes(&g_dev, &bad_semi) == DN_INVALID);

    /* Register EMFC vendor assemblies 100/101/102 via unified API with its own distinct ctx. */
    const dn_assembly_spec_t vendor_asms[3] = {
        {.instance_id = 100u, .direction = DN_IO_DIR_INPUT, .byte_len = 4u},
        {.instance_id = 101u, .direction = DN_IO_DIR_OUTPUT, .byte_len = 2u},
        {.instance_id = 102u, .direction = DN_IO_DIR_INPUT, .byte_len = 2u},
    };
    const dn_assembly_hooks_t vendor_asm_hooks = {
        .ctx = &g_emfc_asm,
        .assemblies = vendor_asms,
        .assembly_count = 3u,
        .read_assembly = read_emfc_vendor_asm,
        .write_assembly = write_emfc_vendor_asm,
    };
    CHECK(dn_device_set_assemblies(&g_dev, &vendor_asm_hooks) == DN_OK);

    /* Standard EMFC INT Poll selection (21/7) must NOT lock vendor assembly registration. */
    CHECK(dn_device_select_predefined(&g_dev, DN_DN_ALLOC_POLL,
                                      DN_EMFC_ASM_INPUT_FLOW_PRESSURE_TEMP,
                                      DN_MFC_ASM_OUTPUT_SETPOINT) == DN_OK);
    CHECK(dn_device_set_assemblies(&g_dev, &vendor_asm_hooks) == DN_OK);

    /* Selecting a vendor assembly pair (100/101) locks vendor assembly registration. */
    CHECK(dn_device_select_predefined(&g_dev, DN_DN_ALLOC_POLL, 100u, 101u) == DN_OK);
    CHECK(dn_device_set_assemblies(&g_dev, &vendor_asm_hooks) == DN_STATE);

    /* Verify Assembly class attr 2 (Max_Instance >= 102) and explicit read/write of 100/101/102. */
    uint8_t buf[128];
    size_t written = 0u;
    const dn_request_t asm_max_req = {
        DN_CIP_CLASS_ASSEMBLY, DN_CIP_INSTANCE_CLASS, 2u, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u,
    };
    CHECK(dn_device_dispatch(&g_dev, &asm_max_req, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 2u);
    uint16_t max_inst = (uint16_t)((uint16_t)buf[0] | ((uint16_t)buf[1] << 8));
    CHECK(max_inst == 102u);

    const dn_request_t set_asm101 = {
        DN_CIP_CLASS_ASSEMBLY, 101u, DN_CIP_ASM_ATTR_DATA, DN_CIP_SVC_SET_ATTRIBUTE_SINGLE, 1u,
    };
    const uint8_t v_cmd[2] = {0x55u, 0x66u};
    CHECK(dn_device_dispatch(&g_dev, &set_asm101, v_cmd, 2u, NULL, 0u, &written) == DN_OK);
    CHECK(g_emfc_asm.writes == 1u && g_emfc_asm.out101[0] == 0x55u && g_emfc_asm.out101[1] == 0x66u);

    const dn_request_t get_asm102 = {
        DN_CIP_CLASS_ASSEMBLY, 102u, DN_CIP_ASM_ATTR_DATA, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u,
    };
    CHECK(dn_device_dispatch(&g_dev, &get_asm102, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 2u && buf[0] == 0x33u && buf[1] == 0x44u);

    /* Register custom attributes on EMFC S-Analog Sensor (0x31): wildcard attr 110 (RW) + exact 1/111 (RO). */
    const dn_custom_attr_spec_t sensor_attrs[2] = {
        {.class_id = DN_SEMI_CLASS_SENSOR, .instance_id = 0u, .attr_id = 110u, .access = DN_ATTR_ACCESS_RW},
        {.class_id = DN_SEMI_CLASS_SENSOR, .instance_id = 1u, .attr_id = 111u, .access = DN_ATTR_ACCESS_RO},
    };
    const dn_custom_attr_hooks_t sensor_attr_hooks = {
        .ctx = &g_app,
        .attrs = sensor_attrs,
        .attr_count = 2u,
        .read_attr = read_custom_attr,
        .write_attr = write_custom_attr,
    };
    CHECK(dn_device_set_custom_attributes(&g_dev, &sensor_attr_hooks) == DN_OK);

    /* Wildcard attr 110 works across all 3 EMFC Sensor instances; instance 4 returns ObjectDoesNotExist (0x16). */
    for (uint16_t inst = 1u; inst <= 3u; ++inst) {
        const dn_request_t get_ufs = {
            DN_SEMI_CLASS_SENSOR, inst, 110u, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u,
        };
        CHECK(dn_device_dispatch(&g_dev, &get_ufs, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
        uint32_t expected = (uint32_t)inst * 1000u;
        uint32_t actual = (uint32_t)buf[0] | ((uint32_t)buf[1] << 8) |
                          ((uint32_t)buf[2] << 16) | ((uint32_t)buf[3] << 24);
        CHECK(written == 4u && actual == expected);
    }
    const dn_request_t set_ufs2 = {DN_SEMI_CLASS_SENSOR, 2u, 110u, DN_CIP_SVC_SET_ATTRIBUTE_SINGLE, 1u};
    const uint8_t new_ufs2[4] = {0x88u, 0x13u, 0x00u, 0x00u}; /* 5000 */
    CHECK(dn_device_dispatch(&g_dev, &set_ufs2, new_ufs2, 4u, NULL, 0u, &written) == DN_OK);
    CHECK(g_app.sensor_ufs[1] == 5000u);

    const dn_request_t bad_inst4 = {DN_SEMI_CLASS_SENSOR, 4u, 110u, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u};
    CHECK(dn_device_dispatch(&g_dev, &bad_inst4, NULL, 0u, buf, sizeof buf, &written) ==
          DN_CIP_STATUS_OBJECT_DOES_NOT_EXIST);

    /* Exact attr 111 is RO on instance 1 (SET -> 0x0E) and unsupported on instance 2 (0x14). */
    const dn_request_t get_111_i1 = {DN_SEMI_CLASS_SENSOR, 1u, 111u, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u};
    const dn_request_t set_111_i1 = {DN_SEMI_CLASS_SENSOR, 1u, 111u, DN_CIP_SVC_SET_ATTRIBUTE_SINGLE, 1u};
    const dn_request_t get_111_i2 = {DN_SEMI_CLASS_SENSOR, 2u, 111u, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u};
    const uint8_t one_byte[1] = {0xFFu};
    CHECK(dn_device_dispatch(&g_dev, &get_111_i1, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 1u && buf[0] == 0x5Au);
    CHECK(dn_device_dispatch(&g_dev, &set_111_i1, one_byte, 1u, NULL, 0u, &written) ==
          DN_CIP_STATUS_ATTRIBUTE_NOT_SETTABLE);
    CHECK(dn_device_dispatch(&g_dev, &get_111_i2, NULL, 0u, buf, sizeof buf, &written) ==
          DN_CIP_STATUS_ATTRIBUTE_NOT_SUPPORTED);

    /* Register vendor class 0x65 alongside EMFC S-series objects. */
    const dn_custom_class_hooks_t good_vendor = {
        .ctx = &g_app,
        .dispatch = custom_dispatch,
        .class_ids = vendor_cls,
        .class_count = 1u,
    };
    CHECK(dn_device_set_custom_classes(&g_dev, &good_vendor) == DN_OK);

    const dn_request_t obj_list_req = {
        DN_CIP_CLASS_MESSAGE_ROUTER, DN_CIP_INSTANCE_DEFAULT,
        DN_CIP_MR_ATTR_OBJECT_LIST, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u,
    };
    CHECK(dn_device_dispatch(&g_dev, &obj_list_req, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
    CHECK(object_list_has(buf, written, DN_SEMI_CLASS_SUPERVISOR));
    CHECK(object_list_has(buf, written, DN_SEMI_CLASS_SENSOR));
    CHECK(object_list_has(buf, written, DN_SEMI_CLASS_ACTUATOR));
    CHECK(object_list_has(buf, written, DN_SEMI_CLASS_CONTROLLER));
    CHECK(object_list_has(buf, written, DN_SEMI_CLASS_GAS_CALIBRATION));
    CHECK(object_list_has(buf, written, 0x65u));

    /* Batch 0x31/1/6 (standard) + 0x31/2/110 (custom attr) + 0x04/100/3 (vendor asm) + 0x65/1/1 (custom class). */
    const uint8_t sub_flow[] = {0x0Eu, 0x03u, 0x20u, 0x31u, 0x24u, 0x01u, 0x30u, 0x06u};
    const uint8_t sub_ufs2[] = {0x0Eu, 0x03u, 0x20u, 0x31u, 0x24u, 0x02u, 0x30u, 0x6Eu};
    const uint8_t sub_asm100[] = {0x0Eu, 0x03u, 0x20u, 0x04u, 0x24u, 0x64u, 0x30u, 0x03u};
    const uint8_t sub_v65[] = {0x0Eu, 0x03u, 0x20u, 0x65u, 0x24u, 0x01u, 0x30u, 0x01u};
    const uint8_t *const subs[4] = {sub_flow, sub_ufs2, sub_asm100, sub_v65};
    const size_t lens[4] = {sizeof sub_flow, sizeof sub_ufs2, sizeof sub_asm100, sizeof sub_v65};
    uint8_t msp_in[64];
    size_t msp_in_len = build_msp(msp_in, sizeof msp_in, subs, lens, 4u);
    CHECK(msp_in_len > 0u);

    const dn_request_t msp_req = {
        DN_CIP_CLASS_MESSAGE_ROUTER, DN_CIP_INSTANCE_DEFAULT, 0u,
        DN_CIP_SVC_MULTIPLE_SERVICE_PACKET, 0u,
    };
    CHECK(dn_device_dispatch(&g_dev, &msp_req, msp_in, msp_in_len, buf, sizeof buf, &written) == DN_OK);
    /* count=4, offsets=[10, 16, 24, 32]; replies: 6B (flow=321) + 8B (5000) + 8B (AA BB 55 66) + 6B (CAFE) = 38B. */
    CHECK(written == 38u && buf[0] == 4u);
    CHECK(buf[10] == 0x8Eu && buf[14] == 0x41u && buf[15] == 0x01u);
    CHECK(buf[16] == 0x8Eu && buf[20] == 0x88u && buf[21] == 0x13u && buf[22] == 0x00u && buf[23] == 0x00u);
    CHECK(buf[24] == 0x8Eu && buf[28] == 0xAAu && buf[29] == 0xBBu && buf[30] == 0x55u && buf[31] == 0x66u);
    CHECK(buf[32] == 0x8Eu && buf[36] == 0xFEu && buf[37] == 0xCAu);

    /* Custom service 0x4B on vendor class 0x65/1 returns class low byte 0x65. */
    const dn_request_t v65_svc = {0x65u, 1u, 0u, 0x4Bu, 0u};
    CHECK(dn_device_dispatch(&g_dev, &v65_svc, NULL, 0u, buf, sizeof buf, &written) == DN_OK);
    CHECK(written == 1u && buf[0] == 0x65u);

    CHECK(dn_device_deinit(&g_dev) == DN_OK);
    return 0;
}

int main(void) {
    int rc = test_generic_slave_extensions_msp_and_diagnostics();
    if (rc != 0) return rc;
    return test_emfc_unified_assemblies_custom_attrs_vendor_class_and_msp();
}
