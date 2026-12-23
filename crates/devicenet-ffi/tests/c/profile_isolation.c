/* Simultaneous multi-instance MFC + EMFC callback & context isolation test.
 * Verifies two concurrent profile devices keep completely independent ctx pointers,
 * callbacks, product info, and state machines when interleaved on CAN frames & dispatch.
 */
#include "devicenet.h"

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)

typedef struct {
    uint32_t magic;
    int16_t flow;
    int16_t setpoint;
    int16_t pressure;
    unsigned resets;
    uint8_t last_reset;
} slot_ctx_t;

static dn_cip_status_t mfc_read(void *ctx, dn_mfc_int_inputs_t *out) {
    slot_ctx_t *s = ctx;
    if (!s || s->magic != 0x11112222u) return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    out->status = 1;
    out->override_mode = DN_SEMI_ACTUATOR_OVERRIDE_NORMAL;
    out->flow = s->flow;
    out->setpoint = s->setpoint;
    out->valve = 10;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t mfc_apply(void *ctx, const dn_int_output_update_t *u) {
    slot_ctx_t *s = ctx;
    if (!s || s->magic != 0x11112222u || !(u->fields & DN_OUTPUT_SETPOINT))
        return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    s->setpoint = u->setpoint;
    return DN_CIP_STATUS_SUCCESS;
}

static void mfc_reset(void *ctx, uint8_t reset_type) {
    slot_ctx_t *s = ctx;
    if (s && s->magic == 0x11112222u) {
        s->resets++;
        s->last_reset = reset_type;
    }
}

static dn_cip_status_t emfc_read(void *ctx, dn_emfc_int_inputs_t *out) {
    slot_ctx_t *s = ctx;
    if (!s || s->magic != 0x33334444u) return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    out->base.status = 2;
    out->base.override_mode = DN_SEMI_ACTUATOR_OVERRIDE_HOLD;
    out->base.flow = s->flow;
    out->base.setpoint = s->setpoint;
    out->base.valve = 20;
    out->pressure = s->pressure;
    out->temperature = 300;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t emfc_apply(void *ctx, const dn_int_output_update_t *u) {
    slot_ctx_t *s = ctx;
    if (!s || s->magic != 0x33334444u || !(u->fields & DN_OUTPUT_SETPOINT))
        return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    s->setpoint = u->setpoint;
    return DN_CIP_STATUS_SUCCESS;
}

static void emfc_reset(void *ctx, uint8_t reset_type) {
    slot_ctx_t *s = ctx;
    if (s && s->magic == 0x33334444u) {
        s->resets++;
        s->last_reset = reset_type;
    }
}

static int bring_online_poll(dn_device_storage_t *dev, uint8_t mac) {
    dn_can_frame_t tx;
    uint32_t tok = 0;
    uint16_t dup_id = (uint16_t)((0x407u) | ((uint16_t)mac << 3));
    uint16_t alloc_id = (uint16_t)((0x406u) | ((uint16_t)mac << 3));
    uint16_t exp_id = (uint16_t)((0x404u) | ((uint16_t)mac << 3));
    uint16_t rsp_id = (uint16_t)((0x403u) | ((uint16_t)mac << 3));
    CHECK(dn_device_on_time(dev, 0) == DN_OK);
    for (int i = 0; i < 2; ++i) {
        CHECK(dn_device_pending_tx(dev, &tx, &tok) == DN_OK && tx.id == dup_id);
        CHECK(dn_device_tx_complete(dev, tok, 1) == DN_OK);
        CHECK(dn_device_on_time(dev, (uint64_t)(i + 1) * 1000u) == DN_OK);
    }
    const dn_can_frame_t alloc = {alloc_id, 6, {1, 0x4b, 3, 1, 3, 1}};
    CHECK(dn_device_on_frame(dev, &alloc) == DN_OK);
    CHECK(dn_device_pending_tx(dev, &tx, &tok) == DN_OK && tx.id == rsp_id);
    CHECK(dn_device_tx_complete(dev, tok, 1) == DN_OK);
    const dn_can_frame_t set_epr = {exp_id, 7, {1, 0x10, 5, 2, 9, 100, 0}};
    CHECK(dn_device_on_frame(dev, &set_epr) == DN_OK);
    CHECK(dn_device_pending_tx(dev, &tx, &tok) == DN_OK && tx.id == rsp_id);
    CHECK(dn_device_tx_complete(dev, tok, 1) == DN_OK);
    return 0;
}

int main(void) {
    static dn_device_storage_t mfc_dev = DN_STORAGE_INIT;
    static dn_device_storage_t emfc_dev = DN_STORAGE_INIT;
    slot_ctx_t mfc_ctx = {.magic = 0x11112222u, .flow = 111, .setpoint = 10};
    slot_ctx_t emfc_ctx = {.magic = 0x33334444u, .flow = 222, .setpoint = 20, .pressure = 777};

    const dn_device_config_t mfc_cfg = {
        .major_revision = 1, .minor_revision = 1,
        .mac_id = 2, .product_code = 1, .vendor_id = 0x1111, .serial_number = 1,
    };
    const dn_device_config_t emfc_cfg = {
        .major_revision = 1, .minor_revision = 1,
        .mac_id = 3, .product_code = 1, .vendor_id = 0x2222, .serial_number = 2,
    };
    const dn_device_hooks_t mfc_dev_hooks = {
        .ctx = &mfc_ctx,
        .on_reset = mfc_reset,
    };
    const dn_device_hooks_t emfc_dev_hooks = {
        .ctx = &emfc_ctx,
        .on_reset = emfc_reset,
    };
    const dn_mfc_hooks_t mfc_hooks = {
        .ctx = &mfc_ctx,
        .capabilities = 0u,
        .read_int_inputs = mfc_read,
        .apply_int_outputs = mfc_apply,
    };
    const dn_emfc_hooks_t emfc_hooks = {
        .ctx = &emfc_ctx,
        .capabilities = DN_PROFILE_CAP_ACTUATOR,
        .read_int_inputs = emfc_read,
        .apply_int_outputs = emfc_apply,
    };

    CHECK(dn_mfc_init(&mfc_dev, sizeof mfc_dev, &mfc_cfg, &mfc_dev_hooks, &mfc_hooks) == DN_OK);
    CHECK(dn_emfc_init(&emfc_dev, sizeof emfc_dev, &emfc_cfg, &emfc_dev_hooks, &emfc_hooks) == DN_OK);
    CHECK(dn_device_set_product_name(&mfc_dev, (const uint8_t *)"MFC-A", 5) == DN_OK);
    CHECK(dn_device_set_product_name(&emfc_dev, (const uint8_t *)"EMFC-B", 6) == DN_OK);
    CHECK(dn_device_select_predefined(&mfc_dev, DN_DN_ALLOC_POLL, 2, 7) == DN_OK);
    CHECK(dn_device_select_predefined(&emfc_dev, DN_DN_ALLOC_POLL, 21, 7) == DN_OK);

    if (bring_online_poll(&mfc_dev, 2) != 0) return __LINE__;
    if (bring_online_poll(&emfc_dev, 3) != 0) return __LINE__;

    /* Interleaved Poll frames route exclusively to each device's own ctx */
    const dn_can_frame_t poll_mfc = {0x415, 2, {0x34, 0x12}};
    const dn_can_frame_t poll_emfc = {0x41d, 2, {0x78, 0x05}};
    dn_can_frame_t tx;
    uint32_t tok = 0;

    CHECK(dn_device_on_frame(&mfc_dev, &poll_mfc) == DN_OK);
    CHECK(dn_device_on_frame(&emfc_dev, &poll_emfc) == DN_OK);
    CHECK(mfc_ctx.setpoint == 0x1234 && emfc_ctx.setpoint == 0x0578);

    CHECK(dn_device_pending_tx(&mfc_dev, &tx, &tok) == DN_OK && tx.id == 0x3c2 && tx.len == 3 &&
          tx.data[0] == 1 && tx.data[1] == 111 && tx.data[2] == 0);
    CHECK(dn_device_tx_complete(&mfc_dev, tok, 1) == DN_OK);

    CHECK(dn_device_pending_tx(&emfc_dev, &tx, &tok) == DN_OK && tx.id == 0x3c3 && tx.len == 7 &&
          tx.data[0] == 2 && tx.data[1] == 222 && tx.data[3] == 0x09 && tx.data[4] == 0x03);
    CHECK(dn_device_tx_complete(&emfc_dev, tok, 1) == DN_OK);

    /* Independent Identity Reset on EMFC only touches emfc_ctx */
    const dn_request_t reset_req = {1, 1, 0, 5, 0};
    const uint8_t t1 = DN_CIP_RESET_RESTORE_OUT_OF_BOX;
    size_t written = 0;
    CHECK(dn_device_dispatch(&emfc_dev, &reset_req, &t1, 1, NULL, 0, &written) == DN_OK);
    CHECK(emfc_ctx.resets == 1 && emfc_ctx.last_reset == DN_CIP_RESET_RESTORE_OUT_OF_BOX &&
          mfc_ctx.resets == 0);

    CHECK(dn_device_deinit(&mfc_dev) == DN_OK);
    CHECK(dn_device_deinit(&emfc_dev) == DN_OK);
    return 0;
}
