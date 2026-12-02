/* DeviceNet Vol. 3 Ed. 1.16 §§2-3, 2-7.2, 2-9.3, 3-3 and CIP Vol. 1
 * Ed. 3.37 §5A-2. A configuration tool at MAC 5 reads the scanner at MAC 3. */
#include "devicenet_host.h"

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)

static dn_scanner_storage_t scanner = DN_STORAGE_INIT;
static const dn_scanner_identity_t identity = {
    .serial_number = 0x5678abcd, .vendor_id = 0x1234, .device_type = 12,
    .product_code = 0x1819, .major_revision = 4, .minor_revision = 2
};
static const dn_can_frame_t duplicate = {0x41f, 7, {0, 0x34, 0x12, 0xcd, 0xab, 0x78, 0x56}};
static const dn_can_frame_t open = {0x785, 4, {3, 0x4b, 0, 0x32}};
static const dn_can_frame_t opened = {0x743, 6, {5, 0xcb, 0, 4, 6, 0}};
static const dn_can_frame_t close = {0x785, 4, {0x43, 0x4c, 6, 0}};
static const dn_can_frame_t closed = {0x743, 2, {0x45, 0xcc}};
static const dn_can_frame_t get_name = {0x685, 5, {3, 0x0e, 1, 1, 7}};

static int matches(const dn_can_frame_t *got, const dn_can_frame_t *expected)
{
    if (got->id != expected->id || got->len != expected->len)
        return 0;
    for (uint8_t i = 0; i < got->len; ++i)
        if (got->data[i] != expected->data[i])
            return 0;
    return 1;
}

static int take(const dn_can_frame_t *expected)
{
    dn_can_frame_t got;
    uint32_t token;
    return dn_scanner_pending_tx_tagged(&scanner, &got, &token) == DN_OK && matches(&got, expected)
        && dn_scanner_tx_complete(&scanner, token, 1) == DN_OK;
}

static int exchange(const dn_can_frame_t *request, const dn_can_frame_t *response)
{
    return dn_scanner_on_frame(&scanner, request) == DN_OK && take(response);
}

static int is_state(uint8_t expected)
{
    uint8_t value;
    return dn_scanner_network_state(&scanner, &value) == DN_OK && value == expected;
}

static int admit(uint64_t start)
{
    uint64_t deadline;
    dn_can_frame_t frame;
    CHECK(is_state(DN_NET_CHECKING));
    CHECK(dn_scanner_on_time(&scanner, start) == DN_OK && take(&duplicate));
    CHECK(dn_scanner_on_frame(&scanner, &open) == DN_OK); /* No reply before admission. */
    CHECK(dn_scanner_pending_tx(&scanner, &frame) == DN_EMPTY);
    CHECK(dn_scanner_next_deadline(&scanner, &deadline) == DN_OK && deadline == start + 1000);
    CHECK(dn_scanner_on_time(&scanner, deadline) == DN_OK && take(&duplicate));
    CHECK(dn_scanner_next_deadline(&scanner, &deadline) == DN_OK && deadline == start + 2000);
    CHECK(dn_scanner_on_time(&scanner, deadline) == DN_OK && is_state(DN_NET_ONLINE));
    return 0;
}

static int short_identity(void)
{
    uint8_t short_name[] = "S3";
    uint8_t oversized[33] = {0};
    uint8_t state;
    dn_can_frame_t frame;
    const dn_can_frame_t get_product = {0x685, 5, {0x43, 0x0e, 1, 1, 3}};
    const dn_can_frame_t product = {0x703, 4, {0x45, 0x8e, 0x19, 0x18}};
    const dn_can_frame_t name = {0x703, 5, {5, 0x8e, 2, 'S', '3'}};
    const dn_can_frame_t invalid_attr = {0x685, 5, {3, 0x0e, 1, 1, 0xee}};
    const dn_can_frame_t rejected_attr = {0x703, 4, {5, 0x94, 0x14, 0xff}};

    CHECK(dn_scanner_init(&scanner, sizeof(scanner), DN_ABI_VERSION, 3) == DN_OK);
    CHECK(dn_scanner_network_state(&scanner, &state) == DN_EMPTY);
    CHECK(dn_scanner_set_identity(&scanner, &identity, oversized, sizeof(oversized)) == DN_INVALID);
    CHECK(dn_scanner_set_identity(&scanner, &identity, (const uint8_t[]){0xff}, 1) == DN_INVALID);
    CHECK(dn_scanner_set_identity(&scanner, &identity, short_name, sizeof(short_name) - 1) == DN_OK);
    short_name[0] = 'X'; /* The scanner owns its copy of the configured name. */
    CHECK(dn_scanner_start_network(&scanner, identity.vendor_id, identity.serial_number) == DN_OK);
    int result = admit(0);
    if (result) return result;
    CHECK(exchange(&open, &opened));
    CHECK(exchange(&get_product, &product));
    CHECK(exchange(&invalid_attr, &rejected_attr));
    CHECK(exchange(&get_name, &name));
    CHECK(exchange(&close, &closed));
    CHECK(dn_scanner_on_frame(&scanner, &get_name) == DN_OK);
    CHECK(dn_scanner_pending_tx(&scanner, &frame) == DN_EMPTY);
    CHECK(dn_scanner_deinit(&scanner) == DN_OK);
    return 0;
}

static int long_identity_and_reset(void)
{
    const uint8_t name[] = "scanner-west-01";
    const dn_can_frame_t first = {0x703, 8, {0x85, 0, 0x8e, 15, 's', 'c', 'a', 'n'}};
    const dn_can_frame_t middle = {0x703, 8, {0x85, 0x41, 'n', 'e', 'r', '-', 'w', 'e'}};
    const dn_can_frame_t last = {0x703, 7, {0x85, 0x82, 's', 't', '-', '0', '1'}};
    dn_can_frame_t ack = {0x685, 3, {0x83, 0xc0, 0}};
    const dn_can_frame_t reset = {0x685, 5, {3, 0x05, 1, 1, 0}};
    const dn_can_frame_t resetting = {0x703, 2, {5, 0x85}};
    const dn_can_frame_t bad_reset = {0x685, 5, {3, 0x05, 1, 1, 1}};
    const dn_can_frame_t rejected = {0x703, 4, {5, 0x94, 0x20, 0xff}};
    dn_can_frame_t frame;
    uint32_t token;

    CHECK(dn_scanner_init(&scanner, sizeof(scanner), DN_ABI_VERSION, 3) == DN_OK);
    CHECK(dn_scanner_set_identity(&scanner, &identity, name, sizeof(name) - 1) == DN_OK);
    CHECK(dn_scanner_start_network(&scanner, identity.vendor_id, identity.serial_number) == DN_OK);
    int result = admit(0);
    if (result) return result;
    CHECK(exchange(&open, &opened));
    CHECK(dn_scanner_on_frame(&scanner, &get_name) == DN_OK);
    CHECK(dn_scanner_pending_tx_tagged(&scanner, &frame, &token) == DN_OK && matches(&frame, &first));
    CHECK(dn_scanner_tx_complete(&scanner, token, 0) == DN_OK);
    CHECK(dn_scanner_on_frame(&scanner, &get_name) == DN_BUSY);
    CHECK(take(&first));
    CHECK(exchange(&ack, &middle));
    ack.data[1] = 0xc1;
    CHECK(exchange(&ack, &last));
    ack.data[1] = 0xc2;
    CHECK(dn_scanner_on_frame(&scanner, &ack) == DN_OK);
    CHECK(dn_scanner_pending_tx(&scanner, &frame) == DN_EMPTY);

    CHECK(exchange(&bad_reset, &rejected) && is_state(DN_NET_ONLINE));
    CHECK(dn_scanner_on_frame(&scanner, &reset) == DN_OK);
    CHECK(dn_scanner_pending_tx_tagged(&scanner, &frame, &token) == DN_OK && matches(&frame, &resetting));
    CHECK(dn_scanner_tx_complete(&scanner, token, 0) == DN_OK && is_state(DN_NET_ONLINE));
    CHECK(take(&resetting) && is_state(DN_NET_CHECKING));
    CHECK(dn_scanner_tx_complete(&scanner, token, 1) == DN_STATE); /* Old completion after Reset. */
    result = admit(2000);
    if (result) return result;
    CHECK(dn_scanner_on_frame(&scanner, &get_name) == DN_OK);
    CHECK(dn_scanner_pending_tx(&scanner, &frame) == DN_EMPTY);
    CHECK(exchange(&open, &opened) && exchange(&close, &closed));
    CHECK(dn_scanner_deinit(&scanner) == DN_OK);
    return 0;
}

int main(void)
{
    int result = short_identity();
    return result ? result : long_identity_and_reset();
}
