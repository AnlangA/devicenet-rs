/* Build with the host Cargo feature. The generic device responds natively
 * (with DN_EXPLICIT_CAPACITY = 64 byte explicit buffers) on the dynamic
 * connection negotiated by the UCMM client. */
#include "devicenet_host.h"

#define CHECK(condition) do { if (!(condition)) return __LINE__; } while (0)

static dn_ucmm_storage_t client = DN_STORAGE_INIT;
static dn_device_storage_t device = DN_STORAGE_INIT;

static int exchange(dn_can_frame_t *sent, uint8_t *buf, uint16_t cap,
                    dn_session_result_t *result, dn_status_t expected_status)
{
    dn_can_frame_t reply;
    dn_tx_token_t token = 0;
    CHECK(dn_ucmm_pending_tx(&client, sent, &token) == DN_OK);
    CHECK(dn_ucmm_tx_complete(&client, token, 1) == DN_OK);
    CHECK(dn_device_on_frame(&device, sent) == DN_OK);
    CHECK(dn_device_pending_tx(&device, &reply, &token) == DN_OK);
    CHECK(dn_device_tx_complete(&device, token, 1) == DN_OK);
    CHECK(dn_ucmm_on_frame(&client, &reply) == DN_OK);
    CHECK(dn_ucmm_take_result(&client, buf, cap, result) == DN_OK &&
          result->status == expected_status);
    return 0;
}

static int run_session(int wide_paths)
{
    const dn_device_config_t config = {
        .mode = DN_MODE_UCMM, .mac_id = 12,
        .vendor_id = 0x1234, .product_code = 3, .serial_number = 0x12345678,
        .major_revision = 1, .minor_revision = 1,
    };
    const dn_request_t get_vendor = {
        .class_id = 1, .instance_id = 1, .attribute_id = 1,
        .service = 0x0e, .has_attribute = 1,
    };
    const dn_request_t wide_miss = {
        .class_id = 0x0101, .instance_id = 0x0201, .attribute_id = 1,
        .service = 0x0e, .has_attribute = 1,
    };
    uint8_t buf[DN_SESSION_EXPLICIT_CAP];
    dn_can_frame_t sent;
    dn_session_result_t result;
    dn_tx_token_t token = 0;
    uint64_t now = 0;
    uint8_t state;
    uint16_t instance;
    uint16_t reported_instance;

    CHECK(dn_device_init(&device, sizeof device, &config, 2, NULL) == DN_OK);
    if (wide_paths) {
        CHECK(dn_device_set_ucmm_body_formats(&device, DN_UCMM_ENABLE_8_8 | DN_UCMM_ENABLE_16_16) == DN_OK);
        CHECK(dn_device_set_ucmm_body_formats(&device, 0) == 0x20);
        CHECK(dn_device_set_ucmm_body_formats(&device, 0x80) == 0x20);
    }
    for (unsigned check = 0; check < 2; ++check) {
        CHECK(dn_device_pending_tx(&device, &sent, &token) == DN_OK && sent.id == 0x467);
        CHECK(dn_device_tx_complete(&device, token, 1) == DN_OK);
        CHECK(dn_device_next_deadline(&device, &now) == DN_OK);
        CHECK(dn_device_on_time(&device, now) == DN_OK);
    }
    CHECK(dn_device_network_state(&device, &state) == DN_OK && state == DN_NET_ONLINE);

    /* Local MAC 3 is admitted. Reserve its Group 3 message ID 3 for this
     * connection (Vol. 3 Ed. 1.16 §§2-7.2, 2-7.3, 3-3). */
    CHECK(dn_ucmm_init(&client, sizeof client, 3, 12, 3, 3) == DN_OK);
    CHECK(dn_ucmm_on_time(&client, now) == DN_OK);
    CHECK(exchange(&sent, buf, sizeof buf, &result, DN_OK) == 0);
    CHECK(sent.id == 0x783 && sent.data[1] == 0x4b && sent.data[3] == 0x33);
    CHECK(result.service == 0xcb && result.length == 0);
    CHECK((result.body_format & 0x0fu) == (wide_paths ? 2 : 0));
    CHECK(dn_device_set_ucmm_body_formats(&device, DN_UCMM_ENABLE_8_8) == 0x0c);
    instance = result.connection_instance;
    CHECK(instance != 0);
    CHECK(dn_ucmm_instance(&client, &reported_instance) == DN_OK && reported_instance == instance);
    CHECK(dn_ucmm_state(&client, &state) == DN_OK && state == DN_UCMM_OPEN);

    CHECK(dn_ucmm_explicit(&client, &get_vendor, NULL, 0) == DN_OK);
    CHECK(exchange(&sent, buf, sizeof buf, &result, DN_OK) == 0);
    CHECK(sent.id == 0x6c3 && sent.len == (wide_paths ? 7 : 5));
    CHECK(result.service == 0x8e && result.length == 2 && buf[0] == 0x34 && buf[1] == 0x12);
    for (uint16_t attr = 7; attr <= 8; ++attr) {
        const dn_request_t conn_size = {
            .class_id = 5, .instance_id = instance, .attribute_id = attr,
            .service = 0x0e, .has_attribute = 1,
        };
        CHECK(dn_ucmm_explicit(&client, &conn_size, NULL, 0) == DN_OK);
        CHECK(exchange(&sent, buf, sizeof buf, &result, DN_OK) == 0);
        CHECK(result.service == 0x8e && result.length == 2 &&
              buf[0] == DN_EXPLICIT_CAPACITY && buf[1] == 0);
    }
    if (wide_paths) {
        /* These unassigned IDs share their low bytes with the preceding Identity path. */
        CHECK(dn_ucmm_explicit(&client, &wide_miss, NULL, 0) == DN_OK);
        CHECK(exchange(&sent, buf, sizeof buf, &result, DN_REMOTE_ERROR) == 0);
        CHECK(sent.len == 7 && sent.data[2] == 1 && sent.data[3] == 1 &&
              sent.data[4] == 1 && sent.data[5] == 2 && result.general == 0x05);
    }

    CHECK(dn_ucmm_close(&client) == DN_OK);
    CHECK(exchange(&sent, buf, sizeof buf, &result, DN_OK) == 0);
    CHECK(sent.id == 0x783 && sent.data[1] == 0x4c &&
          sent.data[2] == (uint8_t)instance && sent.data[3] == (uint8_t)(instance >> 8));
    CHECK(result.service == 0xcc);
    CHECK(dn_ucmm_state(&client, &state) == DN_OK && state == DN_UCMM_CLOSED);
    CHECK(dn_device_set_ucmm_body_formats(&device, DN_UCMM_ENABLE_8_8) == DN_OK);

    /* A local read of the former Connection Object must report Object Does Not Exist. */
    const dn_request_t read_state = {5, instance, 1, 0x0e, 1};
    size_t written;
    CHECK(dn_device_dispatch(&device, &read_state, NULL, 0, &state, 1, &written) == 0x16);
    CHECK(dn_ucmm_deinit(&client) == DN_OK);
    CHECK(dn_device_deinit(&device) == DN_OK);
    return 0;
}

int main(void)
{
    int status = run_session(0);
    if (status == 0) status = run_session(1);
    return status;
}
