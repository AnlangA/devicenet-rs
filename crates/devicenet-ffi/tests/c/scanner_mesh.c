/* C11 mixed scanner bus. DeviceNet Vol. 3 Ed. 1.16 §§2-7, 2-9.3, 3-11, 3-15.
 * The scanner owns an MFC on Group 2, uses UCMM with another device and
 * proxies a third-party tool to the MFC. Build with host and mfc. */
#include "devicenet_host.h"

static int bytes_equal(const uint8_t *left, const uint8_t *right, size_t length)
{
    for (size_t i = 0; i < length; ++i)
        if (left[i] != right[i])
            return 0;
    return 1;
}

#define CHECK(test)                                                                                \
    do {                                                                                           \
        if (!(test))                                                                               \
            return __LINE__;                                                                       \
    } while (0)
#define TRY(call)                                                                                  \
    do {                                                                                           \
        int error_ = (call);                                                                       \
        if (error_)                                                                                \
            return error_;                                                                         \
    } while (0)

enum { SCANNER, GROUP2, DYNAMIC, TOOL, COUNT };
enum { LOCAL_MAC = 3, GROUP2_MAC = 16, DYNAMIC_MAC = 12, TOOL_MAC = 5 };
static dn_scanner_storage_t scanner;
static dn_device_storage_t group2, dynamic;
static dn_ucmm_storage_t tool;
static uint8_t active[COUNT];
static uint64_t now;
static int16_t setpoint;
static unsigned writes, request_fragments, response_fragments;
static unsigned duplicate_checks;
static uint32_t tx_token[COUNT], retired_token;
static const uint8_t product_name[] = "Group 2 mass flow controller";

static dn_cip_status_t read_flow(void *ctx, dn_mfc_int_inputs_t *inputs)
{
    inputs->flow = *(const int16_t *)ctx;
    inputs->status = 1;
    inputs->override_mode = DN_SEMI_ACTUATOR_OVERRIDE_NORMAL;
    inputs->setpoint = inputs->flow;
    inputs->valve = 0;
    return DN_CIP_STATUS_SUCCESS;
}
static dn_cip_status_t apply_flow(void *ctx, const dn_int_output_update_t *update)
{
    if (update->fields != DN_OUTPUT_SETPOINT)
        return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    *(int16_t *)ctx = update->setpoint;
    ++writes;
    return DN_CIP_STATUS_SUCCESS;
}
static dn_device_storage_t *device(unsigned i) { return i == GROUP2 ? &group2 : &dynamic; }
static int32_t tick(unsigned i)
{
    if (i == SCANNER)
        return dn_scanner_on_time(&scanner, now);
    if (i == TOOL)
        return dn_ucmm_on_time(&tool, now);
    return dn_device_on_time(device(i), now);
}
static int32_t receive(unsigned i, const dn_can_frame_t *f)
{
    if (i == SCANNER)
        return dn_scanner_on_frame(&scanner, f);
    if (i == TOOL)
        return dn_ucmm_on_frame(&tool, f);
    return dn_device_on_frame(device(i), f);
}
static int32_t pending(unsigned i, dn_can_frame_t *f)
{
    if (i == SCANNER)
        return dn_scanner_pending_tx(&scanner, f, &tx_token[i]);
    if (i == TOOL)
        return dn_ucmm_pending_tx(&tool, f, &tx_token[i]);
    return dn_device_pending_tx(device(i), f, &tx_token[i]);
}
static int32_t confirm(unsigned i)
{
    if (i == SCANNER)
        return dn_scanner_tx_complete(&scanner, tx_token[i], 1);
    if (i == TOOL)
        return dn_ucmm_tx_complete(&tool, tx_token[i], 1);
    return dn_device_tx_complete(device(i), tx_token[i], 1);
}

/* Each listener has its own bounded FIFO so DN_BUSY retains the original
 * frame. Arbitration selects the lowest CAN identifier each round. */
enum { FIFO_SIZE = 32 };
static struct {
    dn_can_frame_t frames[FIFO_SIZE];
    unsigned head, length;
} rx[COUNT];
static int pump(void)
{
    for (unsigned i = 0; i < COUNT; ++i)
        if (active[i])
            CHECK(tick(i) == DN_OK);
    for (unsigned round = 0; round < 512; ++round) {
        unsigned winner = COUNT;
        dn_can_frame_t best = {0}, candidate;
        for (unsigned i = 0; i < COUNT; ++i) {
            if (!active[i])
                continue;
            while (rx[i].length) {
                int32_t result = receive(i, &rx[i].frames[rx[i].head]);
                if (result == DN_BUSY)
                    break;
                CHECK(result == DN_OK);
                rx[i].head = (rx[i].head + 1) % FIFO_SIZE;
                --rx[i].length;
            }
        }
        for (unsigned i = 0; i < COUNT; ++i) {
            if (!active[i])
                continue;
            int32_t status = pending(i, &candidate);
            CHECK(status == DN_OK || status == DN_EMPTY);
            if (status == DN_OK && (winner == COUNT || candidate.id < best.id)) {
                best = candidate;
                winner = i;
            }
        }
        if (winner == COUNT) {
            for (unsigned i = 0; i < COUNT; ++i)
                CHECK(!active[i] || !rx[i].length);
            return 0;
        }
        if (winner == SCANNER && best.id == 0x41f) {
            const uint8_t identity[] = {0, 0x11, 0x22, 4, 3, 2, 1};
            CHECK(best.len == sizeof identity && bytes_equal(best.data, identity, sizeof identity));
            if (duplicate_checks == 1) {
                CHECK(tx_token[SCANNER] != retired_token);
                CHECK(dn_scanner_tx_complete(&scanner, retired_token, 1) == DN_STATE);
                CHECK(now == 1000);
            }
            retired_token = tx_token[SCANNER];
            ++duplicate_checks;
        }
        CHECK(confirm(winner) == DN_OK);
        if (best.len >= 2 && (best.data[0] & 0x80u) && (best.data[1] & 0xc0u) != 0xc0u) {
            if (winner == SCANNER && best.id == 0x484u)
                ++request_fragments;
            if (winner == GROUP2 && best.id == 0x483u)
                ++response_fragments;
        }
        for (unsigned i = 0; i < COUNT; ++i)
            if (active[i] && i != winner) {
                CHECK(rx[i].length < FIFO_SIZE);
                rx[i].frames[(rx[i].head + rx[i].length) % FIFO_SIZE] = best;
                ++rx[i].length;
            }
    }
    return __LINE__;
}
static int advance(unsigned ticks)
{
    for (unsigned i = 0; i < ticks; ++i) {
        ++now;
        TRY(pump());
    }
    return 0;
}
static int status_is(uint8_t mac, uint8_t expected)
{
    uint8_t state;
    return dn_scanner_status(&scanner, mac, &state) == DN_OK && state == expected;
}
static int init_group2(void)
{
    const dn_device_config_t c = {.mac_id = GROUP2_MAC,
                                  .mode = DN_MODE_GROUP2_ONLY,
                                  .vendor_id = 0x4310,
                                  .product_code = 7,
                                  .serial_number = GROUP2_MAC,
                                  .major_revision = 1, .minor_revision = 1};
    static const dn_mfc_hooks_t io = {
        .ctx = &setpoint,
        .capabilities = 0u,
        .read_int_inputs = read_flow,
        .apply_int_outputs = apply_flow,
    };
    CHECK(dn_mfc_init(&group2, sizeof group2, &c, NULL, &io) == DN_OK);
    CHECK(dn_device_set_product_name(&group2, product_name, sizeof product_name - 1) == DN_OK);
    active[GROUP2] = 1;
    return 0;
}
static int vendor(uint8_t peer, uint16_t expected)
{
    const dn_request_t req = {1, 1, 1, 0x0e, 1};
    dn_scanner_result_t result;
    uint8_t bytes[2];
    CHECK(dn_scanner_explicit(&scanner, peer, &req, NULL, 0) == DN_OK);
    TRY(pump());
    CHECK(dn_scanner_take_response(&scanner, peer, bytes, sizeof bytes, &result) == DN_OK);
    CHECK(result.length == 2 && ((uint16_t)bytes[0] | ((uint16_t)bytes[1] << 8)) == expected);
    return 0;
}

int main(void)
{
    const dn_device_config_t c = {.mac_id = DYNAMIC_MAC,
                                  .mode = DN_MODE_UCMM,
                                  .vendor_id = 0x430c,
                                  .product_code = 3,
                                  .serial_number = DYNAMIC_MAC,
                                  .major_revision = 1, .minor_revision = 1};
    const dn_io_config_t channel = {.remote = GROUP2_MAC,
                                    .mode = DN_DN_ALLOC_POLL,
                                    .input_size = 3,
                                    .output_size = 2,
                                    .interval_ms = 25,
                                    .reply_timeout_ms = 15};
    const dn_request_t get_name = {1, 1, 7, 0x0e, 1};
    const dn_request_t get_vendor = {1, 1, 1, 0x0e, 1};
    const dn_request_t get_product_code = {1, 1, 3, 0x0e, 1};
    dn_scanner_result_t result;
    dn_session_result_t tool_result;
    uint8_t bytes[DN_SESSION_EXPLICIT_CAP], state;
    uint16_t size;
    TRY(init_group2());
    CHECK(dn_device_init(&dynamic, sizeof dynamic, &c, 12, NULL) == DN_OK);
    active[DYNAMIC] = 1;
    CHECK(dn_scanner_init(&scanner, sizeof scanner, LOCAL_MAC) == DN_OK);
    const dn_scanner_identity_t scanner_identity = {
        .vendor_id = 0x2211, .serial_number = 0x01020304, .device_type = 12,
        .product_code = 0x4523, .major_revision = 1, .minor_revision = 1
    };
    CHECK(dn_scanner_set_identity(&scanner, &scanner_identity,
                                  (const uint8_t *)"Scanner", 7) == DN_OK);
    CHECK(dn_scanner_start_network(&scanner, 0x2211, 0x01020304) == DN_OK);
    active[SCANNER] = 1;
    TRY(pump());
    TRY(advance(2000));
    CHECK(duplicate_checks == 2);
    CHECK(dn_scanner_network_state(&scanner, &state) == DN_OK && state == DN_NET_ONLINE);
    CHECK(dn_scanner_add(&scanner, GROUP2_MAC, 100, 500) == DN_OK);
    CHECK(dn_scanner_add(&scanner, DYNAMIC_MAC, 100, 500) == DN_OK);
    CHECK(dn_scanner_configure_io(&scanner, &channel) == DN_OK);
    TRY(pump());
    TRY(advance(2001));
    CHECK(status_is(GROUP2_MAC, DN_PEER_GROUP2_ONLINE) &&
          status_is(DYNAMIC_MAC, DN_PEER_UCMM_ONLINE));
    TRY(vendor(GROUP2_MAC, 0x4310));
    TRY(vendor(DYNAMIC_MAC, 0x430c));

    /* The name needs a fragmented explicit response. A short C destination
     * leaves the complete service data available for the following call. */
    CHECK(dn_scanner_explicit(&scanner, GROUP2_MAC, &get_name, NULL, 0) == DN_OK);
    TRY(pump());
    CHECK(dn_scanner_take_response(&scanner, GROUP2_MAC, bytes, 2, &result) ==
          DN_TOO_SMALL);
    CHECK(dn_scanner_take_response(&scanner, GROUP2_MAC, bytes, sizeof bytes, &result) == DN_OK);
    CHECK(result.length == sizeof product_name && bytes[0] == sizeof product_name - 1);
    CHECK(bytes_equal(bytes + 1, product_name, sizeof product_name - 1) && response_fragments >= 2);
    /* Extra data on Get_Attribute_Single forces a multi-frame request. The
     * real Identity object rejects its assembled payload with Too Much Data. */
    CHECK(dn_scanner_explicit(&scanner, GROUP2_MAC, &get_name, product_name, 16) == DN_OK);
    TRY(pump());
    CHECK(dn_scanner_take_response(&scanner, GROUP2_MAC, bytes, sizeof bytes, &result) ==
          DN_REMOTE_ERROR);
    CHECK(request_fragments >= 2 && result.general == 0x15);

    const uint8_t command[] = {0x34, 0x12};
    CHECK(dn_scanner_write_output(&scanner, GROUP2_MAC, DN_DN_ALLOC_POLL, command, sizeof command) ==
          DN_OK);
    TRY(advance(26));
    CHECK(dn_scanner_io_status(&scanner, GROUP2_MAC, DN_DN_ALLOC_POLL, &state) == DN_OK &&
          state == DN_IO_STATE_ACTIVE);
    CHECK(dn_scanner_read_input(&scanner, GROUP2_MAC, DN_DN_ALLOC_POLL, bytes, sizeof bytes, &size) ==
          DN_OK);
    CHECK(size == 3 && bytes[1] == 0x34 && bytes[2] == 0x12 && setpoint == 0x1234 && writes > 0);

    CHECK(dn_ucmm_init(&tool, sizeof tool, TOOL_MAC, GROUP2_MAC, 3, 4) == DN_OK);
    active[TOOL] = 1;
    TRY(pump());
    CHECK(dn_ucmm_take_result(&tool, bytes, sizeof bytes, &tool_result) == DN_OK &&
          tool_result.status == DN_OK);
    CHECK(tool_result.connection_instance == 1);
    CHECK(dn_ucmm_explicit(&tool, &get_vendor, NULL, 0) == DN_OK);
    TRY(pump());
    CHECK(dn_ucmm_take_result(&tool, bytes, sizeof bytes, &tool_result) == DN_OK &&
          tool_result.status == DN_OK);
    CHECK(tool_result.length == 2 && bytes[0] == 0x10 && bytes[1] == 0x43);
    CHECK(dn_ucmm_close(&tool) == DN_OK);
    TRY(pump());
    CHECK(dn_ucmm_take_result(&tool, bytes, sizeof bytes, &tool_result) == DN_OK &&
          tool_result.status == DN_OK);
    CHECK(dn_ucmm_state(&tool, &state) == DN_OK && state == DN_UCMM_CLOSED);
    CHECK(dn_ucmm_deinit(&tool) == DN_OK);
    /* Reopen a distinct source port, this time addressed to the scanner's own
     * Identity. The two remote nodes continue exchanging I/O on the bus. */
    CHECK(dn_ucmm_init(&tool, sizeof tool, TOOL_MAC, LOCAL_MAC, 3, 3) == DN_OK);
    TRY(pump());
    CHECK(dn_ucmm_take_result(&tool, bytes, sizeof bytes, &tool_result) == DN_OK &&
          tool_result.status == DN_OK);
    CHECK(dn_ucmm_explicit(&tool, &get_product_code, NULL, 0) == DN_OK);
    TRY(pump());
    CHECK(dn_ucmm_take_result(&tool, bytes, sizeof bytes, &tool_result) == DN_OK &&
          tool_result.status == DN_OK);
    CHECK(tool_result.length == 2 && bytes[0] == 0x23 && bytes[1] == 0x45);
    CHECK(dn_ucmm_close(&tool) == DN_OK);
    TRY(pump());
    CHECK(dn_ucmm_take_result(&tool, bytes, sizeof bytes, &tool_result) == DN_OK &&
          tool_result.status == DN_OK);
    CHECK(dn_ucmm_deinit(&tool) == DN_OK);
    active[TOOL] = 0;

    CHECK(dn_device_deinit(&group2) == DN_OK);
    active[GROUP2] = 0;
    TRY(advance(41));
    CHECK(status_is(GROUP2_MAC, DN_PEER_RECOVERING) && status_is(DYNAMIC_MAC, DN_PEER_UCMM_ONLINE));
    TRY(vendor(DYNAMIC_MAC, 0x430c));
    TRY(init_group2());
    for (unsigned i = 0; i < 8000 && !status_is(GROUP2_MAC, DN_PEER_GROUP2_ONLINE); ++i) {
        TRY(advance(1));
        CHECK(status_is(DYNAMIC_MAC, DN_PEER_UCMM_ONLINE));
    }
    CHECK(status_is(GROUP2_MAC, DN_PEER_GROUP2_ONLINE));
    TRY(vendor(GROUP2_MAC, 0x4310));
    CHECK(dn_scanner_bus_off(&scanner) == DN_OK);
    CHECK(dn_scanner_network_state(&scanner, &state) == DN_OK && state == DN_NET_FAULT);
    CHECK(dn_scanner_deinit(&scanner) == DN_OK);
    CHECK(dn_device_deinit(&group2) == DN_OK && dn_device_deinit(&dynamic) == DN_OK);
    return 0;
}
