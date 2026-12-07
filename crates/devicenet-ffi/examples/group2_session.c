/* Build with the host and mfc Cargo features and -DDN_ENABLE_MFC.
 * One admitted scanner and one MFC exchange actual CAN frames in memory. */
#include "devicenet_host.h"

#define CHECK(condition) do { if (!(condition)) return __LINE__; } while (0)

static dn_group2_storage_t client = DN_STORAGE_INIT;
static dn_device_storage_t device = DN_STORAGE_INIT;

struct process {
    int16_t setpoint;
    unsigned updates;
};

static dn_cip_status_t read_inputs(void *ctx, dn_mfc_int_inputs_t *inputs)
{
    const struct process *process = ctx;
    inputs->status = 0;
    inputs->override_mode = DN_SEMI_ACTUATOR_OVERRIDE_NORMAL;
    inputs->flow = 1234;
    inputs->setpoint = process->setpoint;
    inputs->valve = 0;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t apply_outputs(void *ctx, const dn_int_output_update_t *update)
{
    struct process *process = ctx;
    if (update->fields != DN_OUTPUT_SETPOINT)
        return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    process->setpoint = update->setpoint;
    ++process->updates;
    return DN_CIP_STATUS_SUCCESS;
}

/* Transfer a confirmed client TX to the device, then any device response. */
static int exchange(void)
{
    dn_can_frame_t frame;
    dn_tx_token_t token = 0;
    dn_status_t status;
    CHECK(dn_group2_pending_tx(&client, &frame, &token) == DN_OK);
    CHECK(dn_group2_tx_complete(&client, token, 1) == DN_OK);
    CHECK(dn_device_on_frame(&device, &frame) == DN_OK);
    status = dn_device_pending_tx(&device, &frame, &token);
    if (status == DN_EMPTY)
        return 0;
    CHECK(status == DN_OK);
    CHECK(dn_device_tx_complete(&device, token, 1) == DN_OK);
    CHECK(dn_group2_on_frame(&client, &frame) == DN_OK);
    return 0;
}

int main(void)
{
    static struct process process;
    const dn_device_config_t config = {
        .mac_id = 2, .vendor_id = 0x1234,
        .product_code = 1, .major_revision = 1, .serial_number = 123,
    };
    const dn_mfc_hooks_t hooks = {
        .ctx = &process,
        .capabilities = DN_PROFILE_CAP_MFC_DEFAULT,
        .read_int_inputs = read_inputs,
        .apply_int_outputs = apply_outputs,
    };
    const dn_request_t get_type = {
        .class_id = 1, .instance_id = 1, .attribute_id = 2,
        .service = 0x0e, .has_attribute = 1,
    };
    const uint8_t output[2] = {0x34, 0x12};
    uint8_t buf[DN_SESSION_EXPLICIT_CAP];
    dn_session_result_t result;
    dn_can_frame_t frame;
    dn_tx_token_t token = 0;
    uint64_t now = 0;
    uint8_t state;

    CHECK(dn_mfc_init(&device, sizeof device, &config, NULL, &hooks) == DN_OK);
    /* Vol. 3 Ed. 1.16 §2-3. There are no other nodes claiming MAC 2. */
    for (unsigned check = 0; check < 2; ++check) {
        CHECK(dn_device_pending_tx(&device, &frame, &token) == DN_OK && frame.id == 0x417);
        CHECK(dn_device_tx_complete(&device, token, 1) == DN_OK);
        CHECK(dn_device_next_deadline(&device, &now) == DN_OK);
        CHECK(dn_device_on_time(&device, now) == DN_OK);
    }
    CHECK(dn_device_network_state(&device, &state) == DN_OK && state == DN_NET_ONLINE);

    /* The adapter has already admitted the scanner's MAC 1. §3-15.1
     * admission sends two UCMM Open requests before Group 2 allocation. */
    CHECK(dn_group2_init(&client, sizeof client, 1, 2) == DN_OK);
    CHECK(dn_group2_on_time(&client, now) == DN_OK);
    for (unsigned attempt = 0; attempt < 2; ++attempt) {
        CHECK(dn_group2_pending_tx(&client, &frame, NULL) == DN_OK && frame.id == 0x781);
        CHECK(exchange() == 0);
        CHECK(dn_group2_next_deadline(&client, &now) == DN_OK);
        CHECK(dn_device_on_time(&device, now) == DN_OK);
        CHECK(dn_group2_on_time(&client, now) == DN_OK);
    }
    CHECK(dn_group2_pending_tx(&client, &frame, NULL) == DN_OK && frame.id == 0x416);
    CHECK(exchange() == 0);
    CHECK(dn_group2_take_result(&client, buf, sizeof buf, &result) == DN_OK &&
          result.status == DN_OK && result.service == 0xcb);

    CHECK(dn_group2_explicit(&client, &get_type, NULL, 0) == DN_OK);
    CHECK(exchange() == 0);
    CHECK(dn_group2_take_result(&client, buf, sizeof buf, &result) == DN_OK &&
          result.status == DN_OK && result.service == 0x8e);
    CHECK(result.length == 2 && buf[0] == 0x1a && buf[1] == 0);

    CHECK(dn_group2_configure_poll(&client, 100) == DN_OK);
    CHECK(exchange() == 0);
    CHECK(dn_group2_take_result(&client, buf, sizeof buf, &result) == DN_OK &&
          result.status == DN_OK);
    CHECK(dn_group2_state(&client, &state) == DN_OK && state == DN_GROUP2_READY);
    CHECK(dn_group2_poll(&client, output, sizeof output) == DN_OK);
    CHECK(exchange() == 0);
    CHECK(dn_group2_take_result(&client, buf, sizeof buf, &result) == DN_OK &&
          result.status == DN_OK && result.service == 0);
    CHECK(result.length == 3 && buf[0] == 0 && buf[1] == 0xd2 && buf[2] == 4);
    CHECK(process.updates == 1 && process.setpoint == 0x1234);

    CHECK(dn_group2_release(&client) == DN_OK);
    CHECK(exchange() == 0);
    CHECK(dn_group2_take_result(&client, buf, sizeof buf, &result) == DN_OK &&
          result.status == DN_OK);
    CHECK(dn_group2_state(&client, &state) == DN_OK && state == DN_GROUP2_CLOSED);
    CHECK(dn_group2_deinit(&client) == DN_OK);
    CHECK(dn_device_deinit(&device) == DN_OK);
    return 0;
}
