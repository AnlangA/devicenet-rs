/* Fragmented Group 2 & UCMM session regression tests:
 * - Fragmented dn_group2_explicit request & response
 * - Fragmented dn_group2_poll (14-byte MFC REAL Assembly 18 input > 8-byte CAN frame)
 * - Fragmented dn_ucmm_explicit request & response
 * - DN_TOO_SMALL non-destructive retry via dn_group2_take_result & dn_ucmm_take_result
 * - Collision-free dn_status_t error codes
 */
#include "devicenet_host.h"

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)

typedef struct {
    float flow;
    float setpoint;
    float valve;
    uint8_t override_mode;
} plant_t;

static dn_cip_status_t read_int(void *ctx, dn_mfc_int_inputs_t *out) {
    (void)ctx;
    *out = (dn_mfc_int_inputs_t){.status = 1, .flow = 100};
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t apply_int(void *ctx, const dn_int_output_update_t *u) {
    (void)ctx; (void)u;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t read_real(void *ctx, dn_mfc_real_inputs_t *out) {
    const plant_t *p = ctx;
    out->status = 3;
    out->override_mode = p->override_mode;
    out->flow = p->flow;
    out->setpoint = p->setpoint;
    out->valve = p->valve;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t apply_real(void *ctx, const dn_real_output_update_t *u) {
    plant_t *p = ctx;
    if (u->fields & DN_OUTPUT_SETPOINT) p->setpoint = u->setpoint;
    if (u->fields & DN_OUTPUT_OVERRIDE) p->override_mode = u->override_mode;
    return DN_CIP_STATUS_SUCCESS;
}

static int equal_bytes(const uint8_t *a, const uint8_t *b, size_t len) {
    for (size_t i = 0; i < len; ++i)
        if (a[i] != b[i]) return 0;
    return 1;
}

static int bring_device_online(dn_device_storage_t *dev, uint64_t *now) {
    dn_can_frame_t frame;
    uint32_t tok = 0;
    CHECK(dn_device_on_time(dev, *now) == DN_OK);
    for (int i = 0; i < 2; ++i) {
        CHECK(dn_device_pending_tx(dev, &frame, &tok) == DN_OK);
        CHECK(dn_device_tx_complete(dev, tok, 1) == DN_OK);
        CHECK(dn_device_next_deadline(dev, now) == DN_OK);
        CHECK(dn_device_on_time(dev, *now) == DN_OK);
    }
    return 0;
}

static int pump_group2(dn_group2_storage_t *g2, dn_device_storage_t *dev, uint64_t *now,
                       unsigned *c2d_frames, unsigned *d2c_frames) {
    for (unsigned round = 0; round < 64; ++round) {
        dn_can_frame_t f;
        dn_tx_token_t tok = 0;
        int moved = 0;
        while (dn_group2_pending_tx(g2, &f, &tok) == DN_OK) {
            CHECK(dn_group2_tx_complete(g2, tok, 1) == DN_OK);
            CHECK(dn_device_on_frame(dev, &f) == DN_OK);
            if (c2d_frames) (*c2d_frames)++;
            moved = 1;
        }
        while (dn_device_pending_tx(dev, &f, &tok) == DN_OK) {
            CHECK(dn_device_tx_complete(dev, tok, 1) == DN_OK);
            CHECK(dn_group2_on_frame(g2, &f) == DN_OK);
            if (d2c_frames) (*d2c_frames)++;
            moved = 1;
        }
        if (!moved) {
            uint64_t next_g2 = 0;
            if (dn_group2_next_deadline(g2, &next_g2) == DN_OK && next_g2 >= *now &&
                next_g2 - *now <= 1000) {
                *now = next_g2;
                CHECK(dn_device_on_time(dev, *now) == DN_OK);
                CHECK(dn_group2_on_time(g2, *now) == DN_OK);
                continue;
            }
            return 0;
        }
    }
    return __LINE__;
}

static int pump_ucmm(dn_ucmm_storage_t *ucmm, dn_device_storage_t *dev,
                     unsigned *c2d_frames, unsigned *d2c_frames) {
    for (unsigned round = 0; round < 64; ++round) {
        dn_can_frame_t f;
        dn_tx_token_t tok = 0;
        int moved = 0;
        while (dn_ucmm_pending_tx(ucmm, &f, &tok) == DN_OK) {
            CHECK(dn_ucmm_tx_complete(ucmm, tok, 1) == DN_OK);
            CHECK(dn_device_on_frame(dev, &f) == DN_OK);
            if (c2d_frames) (*c2d_frames)++;
            moved = 1;
        }
        while (dn_device_pending_tx(dev, &f, &tok) == DN_OK) {
            CHECK(dn_device_tx_complete(dev, tok, 1) == DN_OK);
            CHECK(dn_ucmm_on_frame(ucmm, &f) == DN_OK);
            if (d2c_frames) (*d2c_frames)++;
            moved = 1;
        }
        if (!moved) return 0;
    }
    return __LINE__;
}

static int check_distinct_error_codes(void) {
    const int32_t codes[] = {
        DN_OK, DN_EMPTY, DN_INVALID, DN_STATE, DN_BUSY, DN_TOO_SMALL, DN_CONFLICT,
        DN_HOST_DUPLICATE, DN_HOST_FULL, DN_HOST_UNKNOWN,
        DN_COMPETING_CONTROLLER, DN_GROUP2_UCMM_CAPABLE, DN_GROUP2_OPEN_REJECTED,
        DN_GROUP2_UNEXPECTED_RESPONSE, DN_GROUP2_CLOSE_UNCONFIRMED,
        DN_POLL_NOT_CONFIGURED, DN_UNSUPPORTED_FORMAT, DN_FRAGMENTED_RESPONSE,
        DN_MALFORMED_RESPONSE, DN_TIMEOUT, DN_LINK_LOST, DN_REMOTE_ERROR,
        DN_TOO_LARGE, DN_FRAGMENT_REJECTED,
    };
    const size_t n = sizeof(codes) / sizeof(codes[0]);
    for (size_t i = 0; i < n; ++i)
        for (size_t j = i + 1; j < n; ++j)
            CHECK(codes[i] != codes[j]);
    return 0;
}

static int test_group2_fragments(void) {
    static dn_device_storage_t dev = DN_STORAGE_INIT;
    static dn_group2_storage_t g2 = DN_STORAGE_INIT;
    static const uint8_t long_name[] = "MFC-Fragmented-Session-Device-28";
    plant_t plant = {.flow = 2.5f, .setpoint = 1.25f, .valve = 0.5f, .override_mode = DN_SEMI_ACTUATOR_OVERRIDE_HOLD};
    const dn_device_config_t cfg = {
        .major_revision = 1, .minor_revision = 1,
        .mac_id = 2, .mode = DN_MODE_GROUP2_ONLY,
        .vendor_id = 0x1234, .product_code = 77, .serial_number = 0x99887766,
    };
    const dn_mfc_hooks_t hooks = {
        .ctx = &plant,
        .capabilities = DN_PROFILE_CAP_ACTUATOR | DN_PROFILE_CAP_REAL,
        .read_int_inputs = read_int,
        .apply_int_outputs = apply_int,
        .read_real_inputs = read_real,
        .apply_real_outputs = apply_real,
    };
    uint8_t buf[DN_SESSION_EXPLICIT_CAP];
    dn_session_result_t res;
    uint64_t now = 0;
    uint16_t peek = 0;
    unsigned tx_f = 0, rx_f = 0;

    CHECK(dn_mfc_init(&dev, sizeof dev, &cfg, NULL, &hooks) == DN_OK);
    CHECK(dn_device_set_product_name(&dev, long_name, sizeof long_name - 1) == DN_OK);
    CHECK(dn_device_select_predefined(&dev, DN_DN_ALLOC_POLL, 18, 20) == DN_OK);
    if (bring_device_online(&dev, &now)) return __LINE__;

    CHECK(dn_group2_init(&g2, sizeof g2, 1, 2) == DN_OK);
    CHECK(dn_group2_on_time(&g2, now) == DN_OK);
    if (pump_group2(&g2, &dev, &now, NULL, NULL)) return __LINE__;
    CHECK(dn_group2_take_result(&g2, buf, sizeof buf, &res) == DN_OK &&
          res.status == DN_OK && res.service == 0xcb && res.length == 0);

    /* Fragmented response: Product Name (1 + 32 = 33 bytes), verify DN_TOO_SMALL retry */
    const dn_request_t get_name = {1, 1, 7, 0x0e, 1};
    CHECK(dn_group2_explicit(&g2, &get_name, NULL, 0) == DN_OK);
    if (pump_group2(&g2, &dev, &now, &tx_f, &rx_f)) return __LINE__;
    CHECK(rx_f >= 5);
    CHECK(dn_group2_peek_result_len(&g2, &peek) == DN_OK && peek == 33);
    CHECK(dn_group2_take_result(&g2, buf, 8, &res) == DN_TOO_SMALL && res.length == 33);
    CHECK(dn_group2_take_result(&g2, buf, sizeof buf, &res) == DN_OK &&
          res.status == DN_OK && res.service == 0x8e && res.length == 33);
    CHECK(buf[0] == 32 && equal_bytes(buf + 1, long_name, 32));

    /* Fragmented request: oversized payload triggers DN_REMOTE_ERROR TooMuchData (0x15) */
    tx_f = 0; rx_f = 0;
    CHECK(dn_group2_explicit(&g2, &get_name, long_name, 16) == DN_OK);
    if (pump_group2(&g2, &dev, &now, &tx_f, &rx_f)) return __LINE__;
    CHECK(tx_f >= 3);
    CHECK(dn_group2_take_result(&g2, buf, sizeof buf, &res) == DN_OK &&
          res.status == DN_REMOTE_ERROR && res.general == 0x15);

    /* Fragmented Poll: configure EPR + 14-byte input / 5-byte output */
    CHECK(dn_group2_configure_poll(&g2, 50) == DN_OK);
    if (pump_group2(&g2, &dev, &now, NULL, NULL)) return __LINE__;
    CHECK(dn_group2_take_result(&g2, buf, sizeof buf, &res) == DN_OK && res.status == DN_OK);
    CHECK(dn_group2_set_poll_sizes(&g2, 14, 5) == DN_OK);

    const uint8_t poll_out[5] = {DN_SEMI_ACTUATOR_OVERRIDE_MAXIMUM, 0x00, 0x00, 0x80, 0x3f}; /* 1.0f */
    tx_f = 0; rx_f = 0;
    CHECK(dn_group2_poll(&g2, poll_out, sizeof poll_out) == DN_OK);
    if (pump_group2(&g2, &dev, &now, &tx_f, &rx_f)) return __LINE__;
    CHECK(rx_f >= 2);
    CHECK(dn_group2_take_result(&g2, buf, 4, &res) == DN_TOO_SMALL && res.length == 14);
    CHECK(dn_group2_take_result(&g2, buf, sizeof buf, &res) == DN_OK &&
          res.status == DN_OK && res.length == 14 && res.service == 0);
    CHECK(plant.setpoint == 1.0f && plant.override_mode == DN_SEMI_ACTUATOR_OVERRIDE_MAXIMUM);
    CHECK(buf[0] == 3 && buf[9] == DN_SEMI_ACTUATOR_OVERRIDE_MAXIMUM &&
          buf[10] == 0x00 && buf[11] == 0x00 && buf[12] == 0x00 && buf[13] == 0x3f);

    CHECK(dn_group2_deinit(&g2) == DN_OK);
    CHECK(dn_device_deinit(&dev) == DN_OK);
    return 0;
}

static int test_ucmm_fragments(void) {
    static dn_device_storage_t dev = DN_STORAGE_INIT;
    static dn_ucmm_storage_t ucmm = DN_STORAGE_INIT;
    static const uint8_t long_name[] = "UCMM-Dynamic-Fragmented-Name-01";
    const dn_device_config_t cfg = {
        .major_revision = 1, .minor_revision = 1,
        .mac_id = 12, .mode = DN_MODE_UCMM,
        .vendor_id = 0x5678, .product_code = 99, .serial_number = 0x11223344,
    };
    uint8_t buf[DN_SESSION_EXPLICIT_CAP];
    dn_session_result_t res;
    uint64_t now = 0;
    uint16_t peek = 0;
    unsigned tx_f = 0, rx_f = 0;

    CHECK(dn_device_init(&dev, sizeof dev, &cfg, 12, NULL) == DN_OK);
    CHECK(dn_device_set_product_name(&dev, long_name, sizeof long_name - 1) == DN_OK);
    if (bring_device_online(&dev, &now)) return __LINE__;

    CHECK(dn_ucmm_init(&ucmm, sizeof ucmm, 3, 12, 3, 2) == DN_OK);
    CHECK(dn_ucmm_on_time(&ucmm, now) == DN_OK);
    if (pump_ucmm(&ucmm, &dev, NULL, NULL)) return __LINE__;
    CHECK(dn_ucmm_take_result(&ucmm, buf, sizeof buf, &res) == DN_OK &&
          res.status == DN_OK && res.service == 0xcb);

    const dn_request_t get_name = {1, 1, 7, 0x0e, 1};
    CHECK(dn_ucmm_explicit(&ucmm, &get_name, NULL, 0) == DN_OK);
    if (pump_ucmm(&ucmm, &dev, &tx_f, &rx_f)) return __LINE__;
    CHECK(rx_f >= 5);
    CHECK(dn_ucmm_peek_result_len(&ucmm, &peek) == DN_OK && peek == 32);
    CHECK(dn_ucmm_take_result(&ucmm, buf, 4, &res) == DN_TOO_SMALL && res.length == 32);
    CHECK(dn_ucmm_take_result(&ucmm, buf, sizeof buf, &res) == DN_OK &&
          res.status == DN_OK && res.service == 0x8e && res.length == 32);
    CHECK(buf[0] == 31 && equal_bytes(buf + 1, long_name, 31));

    CHECK(dn_ucmm_explicit(&ucmm, &get_name, long_name, 16) == DN_OK);
    if (pump_ucmm(&ucmm, &dev, &tx_f, &rx_f)) return __LINE__;
    CHECK(tx_f >= 3);
    CHECK(dn_ucmm_take_result(&ucmm, buf, sizeof buf, &res) == DN_OK &&
          res.status == DN_REMOTE_ERROR && res.general == 0x15);

    CHECK(dn_ucmm_close(&ucmm) == DN_OK);
    if (pump_ucmm(&ucmm, &dev, NULL, NULL)) return __LINE__;
    CHECK(dn_ucmm_take_result(&ucmm, buf, sizeof buf, &res) == DN_OK && res.status == DN_OK);

    CHECK(dn_ucmm_deinit(&ucmm) == DN_OK);
    CHECK(dn_device_deinit(&dev) == DN_OK);
    return 0;
}

int main(void) {
    int rc = check_distinct_error_codes();
    if (!rc) rc = test_group2_fragments();
    if (!rc) rc = test_ucmm_fragments();
    return rc;
}
