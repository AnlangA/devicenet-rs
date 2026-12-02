/* Non-volatile BOI storage callbacks, stale TX token rejection, and Reset Type 0 vs Type 1. */
#include "devicenet.h"

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)

typedef struct {
    uint8_t valid, value, fail;
    unsigned saves, clears;
} memory_t;
static memory_t memory;

static int is_boi(dn_nv_key_t key) {
    return key.class_id == 3 && key.instance_id == 1 && key.attribute_id == 3;
}

static int32_t load(void *ctx, dn_nv_key_t key, uint8_t *out, size_t cap, size_t *written) {
    memory_t *m = (memory_t *)ctx;
    if (!is_boi(key) || cap < 1) return DN_NV_ERROR;
    if (!m->valid) return DN_NV_NOT_FOUND;
    out[0] = m->value;
    *written = 1;
    return DN_NV_OK;
}

static int32_t save(void *ctx, dn_nv_key_t key, const uint8_t *data, size_t len) {
    memory_t *m = (memory_t *)ctx;
    if (!is_boi(key) || len != 1 || m->fail) return DN_NV_ERROR;
    m->saves++;
    m->value = data[0];
    m->valid = 1;
    return DN_NV_OK;
}

static int32_t clear_all(void *ctx) {
    memory_t *m = (memory_t *)ctx;
    if (m->fail) return DN_NV_ERROR;
    m->clears++;
    m->valid = 0;
    m->value = 0;
    return DN_NV_OK;
}

static dn_device_storage_t storage = DN_STORAGE_INIT;
static const dn_nv_callbacks_t nv = { &memory, load, save, clear_all };
static const dn_device_config_t config = {
    .abi_version = DN_ABI_VERSION, .serial_number = 1, .vendor_id = 1, .mac_id = 2
};

int main(void) {
    dn_request_t boi = {.class_id = 3, .instance_id = 1, .attribute_id = 3,
                        .service = 0x10, .has_attribute = 1};
    uint8_t data = 2, stored = 0;
    size_t written;
    uint32_t old, fresh;
    dn_can_frame_t frame;

    CHECK(dn_device_init(&storage, sizeof(storage), &config, 0) == DN_OK);
    CHECK(dn_device_bind_storage(&storage, &nv, sizeof(nv) - 1) == DN_INVALID);
    CHECK(dn_device_bind_storage(&storage, &nv, sizeof(nv)) == DN_OK);
    CHECK(dn_device_bind_storage(&storage, &nv, sizeof(nv)) == DN_STATE);
    CHECK(dn_device_dispatch(&storage, &boi, &data, 1, NULL, 0, &written) == 0x09);
    CHECK(memory.saves == 0);
    data = 1;
    CHECK(dn_device_dispatch(&storage, &boi, &data, 1, NULL, 0, &written) == DN_OK);
    CHECK(memory.saves == 1);
    memory.fail = 1;
    data = 0;
    CHECK(dn_device_dispatch(&storage, &boi, &data, 1, NULL, 0, &written) == 0x19);
    CHECK(dn_device_deinit(&storage) == DN_OK);

    memory.fail = 0;
    CHECK(dn_device_init(&storage, sizeof(storage), &config, 0) == DN_OK);
    CHECK(dn_device_bind_storage(&storage, &nv, sizeof(nv)) == DN_OK);
    boi.service = 0x0e;
    CHECK(dn_device_dispatch(&storage, &boi, NULL, 0, &stored, 1, &written) == DN_OK);
    CHECK(written == 1 && stored == 1 && memory.saves == 1);

    /* Reset Type 0 retains NV BOI and invalidates stale TX tokens. */
    CHECK(dn_device_pending_tx_tagged(&storage, &frame, &old) == DN_OK);
    CHECK(dn_device_reset_with(&storage, DN_RESET_POWER_CYCLE) == DN_OK);
    CHECK(dn_device_pending_tx_tagged(&storage, &frame, &fresh) == DN_OK && fresh != old);
    CHECK(dn_device_tx_complete(&storage, old, 1) == DN_STATE);
    CHECK(dn_device_tx_complete(&storage, fresh, 1) == DN_OK);
    CHECK(dn_device_tx_complete(&storage, fresh, 1) == DN_STATE);
    CHECK(memory.clears == 0);
    CHECK(dn_device_dispatch(&storage, &boi, NULL, 0, &stored, 1, &written) == DN_OK);
    CHECK(written == 1 && stored == 1);

    /* Reset Type 1 clears NV storage and restores BOI = 0. */
    CHECK(dn_device_reset_with(&storage, DN_RESET_RESTORE_DEFAULTS) == DN_OK);
    CHECK(memory.clears == 1 && memory.valid == 0);
    CHECK(dn_device_dispatch(&storage, &boi, NULL, 0, &stored, 1, &written) == DN_OK);
    CHECK(written == 1 && stored == 0);

    CHECK(dn_device_deinit(&storage) == DN_OK);
    return 0;
}
