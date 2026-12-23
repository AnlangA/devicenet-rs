/* Connected explicit messaging through the C ABI.
 * DeviceNet Vol. 3 Ed. 1.16 §2-9.3, CT31.4 GT-2000-D log records 55–63
 * (incorrect/correct first ACK).
 * Build with MFC feature and -DDN_ENABLE_MFC. */
#include "devicenet.h"

#define CHECK(condition) do { if (!(condition)) return __LINE__; } while (0)

struct process {
    dn_device_storage_t *device;
    unsigned reads, writes;
    uint8_t override_mode;
    int16_t setpoint;
    int32_t reentry;
};

static dn_cip_status_t sample(void *ctx, dn_mfc_int_inputs_t *out)
{
    struct process *process = ctx;
    uint8_t state;
    process->reentry = dn_device_network_state(process->device, &state);
    ++process->reads;
    out->status = 1;
    out->override_mode = process->override_mode;
    out->flow = 0x1234;
    out->setpoint = process->setpoint;
    out->valve = 0x2345;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t apply(void *ctx, const dn_int_output_update_t *update)
{
    struct process *process = ctx;
    if (update->fields != (DN_OUTPUT_OVERRIDE | DN_OUTPUT_SETPOINT))
        return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    ++process->writes;
    process->override_mode = update->override_mode;
    process->setpoint = update->setpoint;
    return DN_CIP_STATUS_SUCCESS;
}

static uint32_t last_tx_token;

static int matches(dn_device_storage_t *device, uint16_t id, const uint8_t *bytes, size_t size)
{
    dn_can_frame_t frame;
    if (dn_device_pending_tx(device, &frame, &last_tx_token) != DN_OK || frame.id != id || frame.len != size)
        return 0;
    for (size_t i = 0; i != size; ++i)
        if (frame.data[i] != bytes[i]) return 0;
    return 1;
}

static int start(dn_device_storage_t *device)
{
    const uint8_t check[] = {0, 0x34, 0x12, 1, 0, 0, 0};
    const dn_can_frame_t allocate = {0x416, 6, {1, 0x4b, 3, 1, 1, 1}};
    const uint8_t allocated[] = {1, 0xcb, 0};
    for (unsigned i = 0; i != 2; ++i) {
        CHECK(dn_device_on_time(device, i * 1000u) == DN_OK);
        CHECK(matches(device, 0x417, check, sizeof(check)));
        CHECK(dn_device_tx_complete(device, last_tx_token, 1) == DN_OK);
    }
    CHECK(dn_device_on_time(device, 2000) == DN_OK);
    CHECK(dn_device_on_frame(device, &allocate) == DN_OK);
    CHECK(matches(device, 0x413, allocated, sizeof(allocated)));
    CHECK(dn_device_tx_complete(device, last_tx_token, 1) == DN_OK);
    return 0;
}

int main(void)
{
    static dn_device_storage_t device = DN_STORAGE_INIT;
    const dn_device_config_t config = {
        .major_revision = 1, .minor_revision = 1,
        .serial_number = 1, .product_code = 1, .vendor_id = 0x1234, .mac_id = 2
    };
    struct process process = {.device = &device, .setpoint = 0x4567, .override_mode = 2};
    const dn_mfc_hooks_t hooks = {
        .ctx = &process,
        .capabilities = DN_PROFILE_CAP_ACTUATOR,
        .read_int_inputs = sample,
        .apply_int_outputs = apply,
    };
    const dn_can_frame_t get = {0x414, 5, {1, 0x0e, 4, 6, 3}};
    const dn_request_t capacity = {
        .class_id = 5, .instance_id = 1, .attribute_id = 7, .service = 0x0e, .has_attribute = 1
    };
    const dn_can_frame_t wrong = {0x414, 3, {0x81, 0xc3, 0}};
    const dn_can_frame_t ack0 = {0x414, 3, {0x81, 0xc0, 0}};
    const dn_can_frame_t ack1 = {0x414, 3, {0x81, 0xc1, 0}};
    const uint8_t first[] = {0x81, 0, 0x8e, 1, 0x34, 0x12, 0x67, 0x45};
    const uint8_t last[] = {0x81, 0x81, 2, 0x45, 0x23};
    const dn_can_frame_t set_first = {0x414, 8, {0xc1, 0, 0x10, 4, 8, 3, 3, 0xef}};
    const dn_can_frame_t set_last = {0x414, 3, {0xc1, 0x81, 0x02}};
    const uint8_t rx_first_ack[] = {0xc1, 0xc0, 0};
    const uint8_t rx_last_ack[] = {0xc1, 0xc1, 0};
    const uint8_t set_ok[] = {0x41, 0x90};
    dn_can_frame_t frame;
    uint32_t token;
    uint64_t deadline;
    uint8_t size[2];
    size_t written;
    int result;

    CHECK(dn_mfc_init(&device, sizeof(device), &config, NULL, &hooks) == DN_OK);
    result = start(&device);
    if (result != 0) return result;
    CHECK(dn_device_dispatch(&device, &capacity, NULL, 0, size, sizeof(size), &written) == DN_OK);
    CHECK(written == sizeof(size) && size[0] == DN_EXPLICIT_CAPACITY && size[1] == 0);

    CHECK(dn_device_on_frame(&device, &get) == DN_OK);
    CHECK(process.reads == 1 && process.reentry == DN_BUSY);
    CHECK(matches(&device, 0x413, first, sizeof(first)));
    CHECK(dn_device_pending_tx(&device, &frame, &token) == DN_OK);
    CHECK(dn_device_tx_complete(&device, token, 0) == DN_OK);
    CHECK(dn_device_tx_complete(&device, token, 1) == DN_OK);
    CHECK(dn_device_on_frame(&device, &wrong) == DN_OK);
    CHECK(dn_device_pending_tx(&device, &frame, NULL) == DN_EMPTY);
    CHECK(dn_device_next_deadline(&device, &deadline) == DN_OK && deadline == 3000);
    CHECK(dn_device_on_time(&device, deadline) == DN_OK);
    CHECK(matches(&device, 0x413, first, sizeof(first)));
    CHECK(dn_device_tx_complete(&device, last_tx_token, 1) == DN_OK);
    process.override_mode = 1; /* Value changes after the input snapshot. */
    CHECK(dn_device_on_frame(&device, &ack0) == DN_OK);
    CHECK(matches(&device, 0x413, last, sizeof(last)) && process.reads == 1);
    CHECK(dn_device_tx_complete(&device, last_tx_token, 1) == DN_OK);
    CHECK(dn_device_on_frame(&device, &ack1) == DN_OK);

    CHECK(dn_device_on_frame(&device, &set_first) == DN_OK);
    CHECK(matches(&device, 0x413, rx_first_ack, sizeof(rx_first_ack)));
    CHECK(dn_device_on_frame(&device, &set_last) == DN_BUSY && process.writes == 0);
    CHECK(dn_device_tx_complete(&device, last_tx_token, 1) == DN_OK);
    CHECK(dn_device_on_frame(&device, &set_last) == DN_OK);
    CHECK(matches(&device, 0x413, rx_last_ack, sizeof(rx_last_ack)));
    CHECK(process.writes == 0);
    CHECK(dn_device_tx_complete(&device, last_tx_token, 1) == DN_OK);
    CHECK(process.writes == 1 && process.override_mode == 3 && process.setpoint == 0x02ef);
    CHECK(matches(&device, 0x413, set_ok, sizeof(set_ok)));
    CHECK(dn_device_tx_complete(&device, last_tx_token, 1) == DN_OK);
    /* Vol. 3 §2-10.2: once the unfragmented Explicit Response leaves CAN, completed request
     * reception is retired so a late stray final fragment is ignored without false ACK or re-apply. */
    CHECK(dn_device_on_frame(&device, &set_last) == DN_OK);
    CHECK(dn_device_pending_tx(&device, &frame, NULL) == DN_EMPTY && process.writes == 1);

    CHECK(dn_device_on_frame(&device, &get) == DN_OK);
    CHECK(dn_device_pending_tx(&device, &frame, &token) == DN_OK);
    CHECK(dn_device_bus_off(&device) == DN_OK);
    CHECK(dn_device_reset(&device, DN_CIP_RESET_POWER_CYCLE) == DN_OK);
    CHECK(dn_device_tx_complete(&device, token, 1) == DN_STATE);
    CHECK(dn_device_pending_tx(&device, &frame, NULL) == DN_OK && frame.id == 0x417);
    CHECK(dn_device_deinit(&device) == DN_OK);
    return 0;
}
