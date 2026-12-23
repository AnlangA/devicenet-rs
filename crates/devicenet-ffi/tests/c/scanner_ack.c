/* Nonempty acknowledged Cyclic I/O in both directions, DeviceNet Vol. 3
 * Ed. 1.16 §§2-9.2 and 3-13. The EMFC returns its 13-byte upstream
 * sample in the ACK to a scanner production, independently of its 5-byte input. */
#include "devicenet_host.h"

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)
enum { SCANNER = 0, DEVICE = 1, PEER = 2, DEPTH = 16 };

static dn_device_storage_t device = DN_STORAGE_INIT;
static dn_scanner_storage_t scanner = DN_STORAGE_INIT;
static struct { dn_can_frame_t data[DEPTH]; unsigned head, count; } inbox[2];
static unsigned ack_first, ack_last, scanner_ack, primary_command, ack_command;

static dn_cip_status_t read_int(void *ctx, dn_emfc_int_inputs_t *out) {
    (void)ctx; (void)out;
    return DN_CIP_STATUS_RESOURCE_UNAVAILABLE;
}
static dn_cip_status_t apply_int(void *ctx, const dn_int_output_update_t *update) {
    (void)ctx; (void)update;
    return DN_CIP_STATUS_RESOURCE_UNAVAILABLE;
}
static dn_cip_status_t read_real(void *ctx, dn_emfc_real_inputs_t *out) {
    (void)ctx;
    *out = (dn_emfc_real_inputs_t){ .base = {.status = 1, .flow = 1.0f},
                                   .pressure = 2.0f, .temperature = 3.0f };
    return DN_CIP_STATUS_SUCCESS;
}
static dn_cip_status_t apply_real(void *ctx, const dn_real_output_update_t *out) {
    (void)ctx;
    if (out->fields != DN_OUTPUT_SETPOINT) return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    if (out->setpoint == 1.0f) ++primary_command;
    if (out->setpoint == 2.0f) ++ack_command;
    return DN_CIP_STATUS_SUCCESS;
}
static dn_cip_status_t format(void *ctx, dn_standard_key_t key, dn_standard_value_t *out) {
    (void)ctx;
    if (key.class_id == DN_SEMI_CLASS_SUPERVISOR &&
        key.attribute_id == DN_SEMI_SUP_ATTR_DEVICE_STATUS) {
        out->kind = DN_STANDARD_USINT;
        out->data.usint_val = DN_SEMI_DEV_STATUS_EXECUTING;
        return DN_CIP_STATUS_SUCCESS;
    }
    if (key.attribute_id != 3) return DN_CIP_STATUS_ATTRIBUTE_NOT_SUPPORTED;
    out->kind = DN_STANDARD_USINT;
    out->data.usint_val = 0xc3;
    return DN_CIP_STATUS_SUCCESS;
}

static int equal(const uint8_t *a, const uint8_t *b, size_t len) {
    for (size_t i = 0; i < len; ++i)
        if (a[i] != b[i]) return 0;
    return 1;
}

static int pump(uint64_t now) {
    CHECK(dn_scanner_on_time(&scanner, now) == DN_OK && dn_device_on_time(&device, now) == DN_OK);
    for (unsigned round = 0; round < 128; ++round) {
        for (unsigned node = 0; node < 2; ++node) {
            while (inbox[node].count) {
                const dn_can_frame_t *f = &inbox[node].data[inbox[node].head];
                int32_t rc = node == SCANNER ? dn_scanner_on_frame(&scanner, f)
                                             : dn_device_on_frame(&device, f);
                if (rc == DN_BUSY) break;
                CHECK(rc == DN_OK);
                inbox[node].head = (inbox[node].head + 1) % DEPTH;
                --inbox[node].count;
            }
        }
        dn_can_frame_t a, b;
        uint32_t tok_a = 0, tok_b = 0;
        int32_t sa = dn_scanner_pending_tx(&scanner, &a, &tok_a);
        int32_t sb = dn_device_pending_tx(&device, &b, &tok_b);
        CHECK((sa == DN_EMPTY || sa == DN_OK) && (sb == DN_EMPTY || sb == DN_OK));
        if (sa == DN_EMPTY && sb == DN_EMPTY) {
            CHECK(inbox[0].count == 0 && inbox[1].count == 0);
            return 0;
        }
        unsigned target;
        dn_can_frame_t f;
        if (sa == DN_OK && (sb == DN_EMPTY || a.id < b.id)) {
            CHECK(dn_scanner_tx_complete(&scanner, tok_a, 1) == DN_OK);
            f = a;
            target = DEVICE;
            if (f.id == 0x412 && f.len == 4 && equal(f.data, (uint8_t[]){0,0,0,0x40}, 4))
                ++scanner_ack;
        } else {
            CHECK(dn_device_tx_complete(&device, tok_b, 1) == DN_OK);
            f = b;
            target = SCANNER;
            if (f.id == 0x3c2 && f.len == 8 && f.data[0] == 0) ++ack_first;
            if (f.id == 0x3c2 && f.len == 7 && f.data[0] == 0x81) ++ack_last;
        }
        CHECK(inbox[target].count < DEPTH);
        inbox[target].data[(inbox[target].head + inbox[target].count) % DEPTH] = f;
        ++inbox[target].count;
    }
    return __LINE__;
}

int main(void) {
    static const dn_emfc_hooks_t hooks = {
        .capabilities = DN_PROFILE_CAP_EMFC_DEFAULT | DN_PROFILE_CAP_REAL,
        .read_int_inputs = read_int,
        .apply_int_outputs = apply_int,
        .read_real_inputs = read_real,
        .apply_real_outputs = apply_real,
        .read_standard = format,
    };
    const dn_device_config_t config = { .major_revision = 1, .minor_revision = 1, .mode = DN_MODE_GROUP2_ONLY,
        .mac_id = PEER, .product_code = 1, .vendor_id = 1, .serial_number = 3 };
    const dn_io_config_t channel = { .remote = PEER, .mode = DN_DN_ALLOC_CYCLIC,
        .flags = DN_IO_FLAG_ACKNOWLEDGED | DN_IO_FLAG_PRODUCE, .input_size = 5, .output_size = 4,
        .interval_ms = 50, .reply_timeout_ms = 20, .ack_retries = 1 };
    const uint8_t primary_out[] = {0,0,0x80,0x3f}, ack_out[] = {0,0,0,0x40};
    const uint8_t expected[] = {1, 0,0,0x80,0x3f, 0,0,0,0x40, 0,0,0x40,0x40};
    uint8_t state, bytes[sizeof expected];
    uint16_t size;
    uint64_t now = 0;
    CHECK(dn_emfc_init(&device, sizeof device, &config, NULL, &hooks) == DN_OK);
    CHECK(dn_device_select_predefined(&device, DN_DN_ALLOC_CYCLIC, 14, 19) == DN_OK);
    CHECK(dn_device_select_ack(&device, 23, 19) == DN_OK);
    CHECK(dn_scanner_init(&scanner, sizeof scanner, 1) == DN_OK);
    CHECK(dn_scanner_start_network(&scanner, 10, 11) == DN_OK);
    for (; now <= 2000; ++now) { int rc = pump(now); if (rc) return rc; }
    CHECK(dn_scanner_add(&scanner, PEER, 100, 500) == DN_OK);
    CHECK(dn_scanner_configure_io(&scanner, &channel) == DN_OK);
    CHECK(dn_scanner_configure_ack(&scanner, PEER, DN_DN_ALLOC_CYCLIC, 4, 13) == DN_OK);
    for (; now < 6000; ++now) {
        int rc = pump(now); if (rc) return rc;
        CHECK(dn_scanner_status(&scanner, PEER, &state) == DN_OK);
        if (state == DN_PEER_GROUP2_ONLINE) break;
    }
    CHECK(now < 6000);
    CHECK(dn_scanner_epr_ms(&scanner, PEER, 4, &size) == DN_OK && size == channel.interval_ms);
    CHECK(dn_scanner_write_output(&scanner, PEER, DN_DN_ALLOC_CYCLIC, primary_out, 4) == DN_OK);
    CHECK(dn_scanner_write_ack(&scanner, PEER, DN_DN_ALLOC_CYCLIC, ack_out, 4) == DN_OK);
    for (uint64_t end = now + 200; now < end; ++now) { int rc = pump(now); if (rc) return rc; }
    CHECK(primary_command > 0 && ack_command > 0 && scanner_ack > 0);
    CHECK(ack_first > 0 && ack_last > 0);
    CHECK(dn_scanner_read_input(&scanner, PEER, DN_DN_ALLOC_CYCLIC, bytes, sizeof bytes, &size) == DN_OK);
    CHECK(size == 5 && equal(bytes, expected, size));
    CHECK(dn_scanner_read_ack(&scanner, PEER, DN_DN_ALLOC_CYCLIC, bytes, 12, &size) == DN_TOO_SMALL);
    CHECK(size == sizeof expected);
    CHECK(dn_scanner_read_ack(&scanner, PEER, DN_DN_ALLOC_CYCLIC, bytes, sizeof bytes, &size) == DN_OK);
    CHECK(size == sizeof expected && equal(bytes, expected, size));
    CHECK(dn_scanner_deinit(&scanner) == DN_OK && dn_device_deinit(&device) == DN_OK);
    return 0;
}
