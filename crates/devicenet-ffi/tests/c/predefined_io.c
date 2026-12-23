/* DeviceNet Vol. 3 Ed. 1.16 §§3-8, 3-10, 3-12, 3-13; CIP Vol. 1
 * Ed. 3.37 §5A-31. Exercise all 5 predefined I/O modes through the C11 FFI. */
#include "devicenet.h"

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)

static dn_device_storage_t device = DN_STORAGE_INIT;
static uint32_t last_tx_token;
static struct process {
    int16_t flow, setpoint;
    unsigned writes;
    uint8_t override_mode, last_fields;
} app;

static const dn_device_config_t config = {
    .mac_id = 9, .mode = DN_MODE_GROUP2_ONLY,
    .product_code = 1, .vendor_id = 0x1234, .serial_number = 1, .major_revision = 1, .minor_revision = 1
};

static dn_cip_status_t read_inputs(void *context, dn_mfc_int_inputs_t *out)
{
    const struct process *process = context;
    out->status = 0;
    out->override_mode = process->override_mode;
    out->flow = process->flow;
    out->setpoint = process->setpoint;
    out->valve = 0x5678;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t write_outputs(void *context, const dn_int_output_update_t *update)
{
    struct process *process = context;
    if (update->fields == (DN_OUTPUT_SETPOINT | DN_OUTPUT_OVERRIDE))
        process->override_mode = update->override_mode;
    else if (update->fields != DN_OUTPUT_SETPOINT)
        return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    process->last_fields = update->fields;
    process->setpoint = update->setpoint;
    ++process->writes;
    return DN_CIP_STATUS_SUCCESS;
}

static int32_t receive(uint16_t id, const uint8_t *bytes, uint8_t length)
{
    dn_can_frame_t frame = {.id = id, .len = length};
    for (uint8_t i = 0; i < length; ++i)
        frame.data[i] = bytes[i];
    return dn_device_on_frame(&device, &frame);
}

static int pending(uint16_t id, const uint8_t *bytes, uint8_t length)
{
    dn_can_frame_t frame;
    if (dn_device_pending_tx(&device, &frame, &last_tx_token) != DN_OK || frame.id != id || frame.len != length)
        return 0;
    for (uint8_t i = 0; i < length; ++i)
        if (frame.data[i] != bytes[i])
            return 0;
    return 1;
}

static int take(uint16_t id, const uint8_t *bytes, uint8_t length)
{
    return pending(id, bytes, length) && dn_device_tx_complete(&device, last_tx_token, 1) == DN_OK;
}

static int empty(void)
{
    dn_can_frame_t frame;
    return dn_device_pending_tx(&device, &frame, NULL) == DN_EMPTY;
}

static int set_word(uint8_t instance, uint8_t attribute, uint16_t value)
{
    const uint8_t request[] = {1, 0x10, 5, instance, attribute, (uint8_t)value, (uint8_t)(value >> 8)};
    const uint8_t response[] = {1, 0x90, (uint8_t)value, (uint8_t)(value >> 8)};
    return receive(0x44c, request, sizeof(request)) == DN_OK
        && take(0x44b, response, attribute == 9 ? 4 : 2);
}

/* Each independent node uses MAC 9. Its controller owns MAC 1. */
static int admit(uint8_t choice, uint8_t modifier)
{
    const uint8_t duplicate[] = {0, 0x34, 0x12, 1, 0, 0, 0};
    const uint8_t allocate[] = {1, 0x4b, 3, 1, (uint8_t)(1 | choice | modifier), 1};
    uint8_t capability;
    CHECK(dn_device_predefined_capability(&device, choice, &capability) == DN_OK);
    CHECK(capability == DN_CAP_ALLOCATABLE);
    CHECK(take(0x44f, duplicate, sizeof(duplicate)));
    CHECK(dn_device_on_time(&device, 1000) == DN_OK);
    CHECK(take(0x44f, duplicate, sizeof(duplicate)));
    CHECK(dn_device_on_time(&device, 2000) == DN_OK);
    CHECK(receive(0x44e, allocate, sizeof(allocate)) == DN_OK);
    CHECK(take(0x44b, (uint8_t[]){1, 0xcb, 0}, 3));
    return 0;
}

static int start(uint8_t choice, uint8_t modifier, uint16_t output_assembly, uint8_t actuator)
{
    const dn_mfc_hooks_t hooks = {
        .ctx = &app,
        .capabilities = actuator ? DN_PROFILE_CAP_ACTUATOR : 0u,
        .read_int_inputs = read_inputs,
        .apply_int_outputs = write_outputs,
    };
    app = (struct process){.flow = 0x1234};
    CHECK(dn_mfc_init(&device, sizeof(device), &config, NULL, &hooks) == DN_OK);
    CHECK(dn_device_select_predefined(&device, choice, 2, output_assembly) == DN_OK);
    return admit(choice, modifier);
}

static int strobed(void)
{
    const uint8_t bitmap[8] = {0, 2}; /* MAC 9 corresponds to byte 1, bit 1. */
    const uint8_t image[] = {0, 0x34, 0x12};
    int result = start(DN_DN_ALLOC_BIT_STROBE, 0, 0, 0);
    if (result) return result;
    CHECK(set_word(3, 9, 10));
    CHECK(receive(0x448, bitmap, 8) == DN_OK && empty()); /* wrong controller */
    CHECK(receive(0x408, bitmap, 8) == DN_OK);
    CHECK(receive(0x408, bitmap, 8) == DN_BUSY);
    dn_can_frame_t retry_frame;
    uint32_t retry_tok = 0;
    CHECK(dn_device_pending_tx(&device, &retry_frame, &retry_tok) == DN_OK);
    CHECK(dn_device_tx_complete(&device, retry_tok, 0) == DN_OK);
    CHECK(receive(0x408, bitmap, 7) == DN_OK);
    CHECK(take(0x389, image, sizeof(image)));
    CHECK(receive(0x408, NULL, 0) == DN_OK);
    CHECK(take(0x389, image, sizeof(image)) && app.writes == 0);
    uint8_t action = 0xff;
    CHECK(dn_device_take_timeout(&device, 3, &action) == DN_EMPTY && action == 0xff);
    CHECK(dn_device_on_time(&device, 2040) == DN_OK); /* watchdog: 4 * EPR */
    CHECK(dn_device_take_timeout(&device, 3, &action) == DN_OK && action == DN_CIP_CONN_WTA_TIMED_OUT);
    CHECK(dn_device_take_timeout(&device, 3, &action) == DN_EMPTY);
    CHECK(receive(0x408, bitmap, 8) == DN_OK && empty());
    CHECK(dn_device_deinit(&device) == DN_OK);
    return 0;
}

static int multicast(void)
{
    const uint8_t output[] = {0x56, 0x34};
    const uint8_t image[] = {0, 0x34, 0x12};
    int result = start(DN_DN_ALLOC_MULTICAST_POLL, 0, 7, 0);
    if (result) return result;
    CHECK(receive(0x44c, (uint8_t[]){1,0x10,5,5,9,100,0}, 7) == DN_OK);
    CHECK(take(0x44b, (uint8_t[]){1,0x94,9,5}, 4)); /* assign a multicast CAN ID first */
    CHECK(set_word(5, 5, 0x461));
    CHECK(set_word(5, 9, 100));
    CHECK(receive(0x449, output, sizeof(output)) == DN_OK && empty());
    CHECK(receive(0x461, output, sizeof(output)) == DN_OK);
    CHECK(receive(0x461, output, sizeof(output)) == DN_BUSY);
    CHECK(take(0x309, image, sizeof(image)) && app.writes == 1 && app.setpoint == 0x3456);
    CHECK(set_word(5, 5, 0x5f1));
    CHECK(receive(0x461, output, sizeof(output)) == DN_OK && empty());
    CHECK(receive(0x5f1, NULL, 0) == DN_OK);
    CHECK(take(0x309, image, sizeof(image)) && app.writes == 1);
    CHECK(dn_device_deinit(&device) == DN_OK);
    return 0;
}

static int cos_acknowledged(void)
{
    const uint8_t initial[] = {0, 0x34, 0x12};
    const uint8_t changed[] = {0, 0x67, 0x45};
    uint8_t reached = 0;
    int result = start(DN_DN_ALLOC_COS, 0, 0, 0);
    if (result) return result;
    CHECK(set_word(4, 9, 100));
    CHECK(take(0x349, initial, sizeof(initial)));
    CHECK(receive(0x44a, (uint8_t[]){1}, 1) == DN_OK); /* invalid ACK */
    CHECK(dn_device_on_time(&device, 2015) == DN_OK && empty());
    CHECK(dn_device_on_time(&device, 2016) == DN_OK);
    CHECK(take(0x349, initial, sizeof(initial))); /* default 16 ms ACK timeout */
    CHECK(dn_device_take_retry_limit_reached(&device, &reached) == DN_OK && reached == 1);
    CHECK(dn_device_take_retry_limit_reached(&device, &reached) == DN_OK && reached == 0);
    CHECK(receive(0x44a, NULL, 0) == DN_OK);
    app.flow = 0x4567;
    /* Default cos_sample_period_ms == 0 is notify-only until dn_device_notify_cos_dirty(). */
    CHECK(dn_device_on_time(&device, 2017) == DN_OK && empty());
    CHECK(dn_device_notify_cos_dirty(&device) == DN_OK);
    CHECK(take(0x349, changed, sizeof(changed)));
    CHECK(receive(0x44a, NULL, 0) == DN_OK);
    CHECK(dn_device_on_time(&device, 2033) == DN_OK && empty());
    /* Enabling a 1 ms periodic sample interval detects changes on dn_device_on_time(). */
    CHECK(dn_device_set_cos_sample_period_ms(&device, 1) == DN_OK);
    app.flow = 0x1234;
    CHECK(dn_device_on_time(&device, 2034) == DN_OK);
    CHECK(take(0x349, initial, sizeof(initial)));
    CHECK(receive(0x44a, NULL, 0) == DN_OK);
    CHECK(dn_device_deinit(&device) == DN_OK);
    return 0;
}

static int cyclic_suppressed(void)
{
    uint64_t next = 0;
    int result = start(DN_DN_ALLOC_CYCLIC, 0x40, 0, 0);
    if (result) return result;
    CHECK(set_word(4, 9, 100));
    CHECK(take(0x349, (uint8_t[]){0,0x34,0x12}, 3));
    app.flow = 0x4567;
    CHECK(dn_device_next_deadline(&device, &next) == DN_OK && next == 2100);
    CHECK(dn_device_on_time(&device, 2099) == DN_OK && empty());
    CHECK(dn_device_on_time(&device, 2100) == DN_OK);
    CHECK(take(0x349, (uint8_t[]){0,0x67,0x45}, 3));
    CHECK(dn_device_deinit(&device) == DN_OK);
    return 0;
}

/* Vol. 3 §§3-13.2–3-13.5. Inputs/outputs are named from the device perspective.
 * DATA uses MFC Assemblies 2/7, ACK uses 6/8, so a misrouted frame has a
 * different length and field mask (CIP Vol. 1 Ed. 3.37 Table 6-29.6). */
static int cyclic_with_ack_data(void)
{
    static const dn_mfc_hooks_t hooks = {
        .ctx = &app,
        .capabilities = DN_PROFILE_CAP_ACTUATOR,
        .read_int_inputs = read_inputs,
        .apply_int_outputs = write_outputs,
    };
    const uint8_t data_in[] = {0, 0x34, 0x12};
    const uint8_t ack_out[] = {DN_SEMI_ACTUATOR_OVERRIDE_HOLD, 0x56, 0x34};
    const uint8_t ack_in[] = {0, 0x34, 0x12, 0x67, 0x45, DN_SEMI_ACTUATOR_OVERRIDE_HOLD, 0x78, 0x56};
    app = (struct process){.flow = 0x1234};
    CHECK(dn_mfc_init(&device, sizeof(device), &config, NULL, &hooks) == DN_OK);
    CHECK(dn_device_select_predefined(&device, DN_DN_ALLOC_CYCLIC, 2, 7) == DN_OK);
    CHECK(dn_device_select_ack(&device, 6, 8) == DN_OK);
    int result = admit(DN_DN_ALLOC_CYCLIC, 0);
    if (result) return result;
    CHECK(set_word(2, 9, 100));
    CHECK(set_word(4, 9, 100));
    CHECK(take(0x349, data_in, sizeof(data_in)));

    /* An oversized ACK and another peer's ACK leave the outstanding production live. */
    CHECK(receive(0x44a, (uint8_t[]){DN_SEMI_ACTUATOR_OVERRIDE_HOLD, 0x56, 0x34, 0}, 4) == DN_OK);
    CHECK(receive(0x442, ack_out, sizeof(ack_out)) == DN_OK && app.writes == 0);
    CHECK(dn_device_on_time(&device, 2016) == DN_OK);
    CHECK(take(0x349, data_in, sizeof(data_in)));
    CHECK(receive(0x44a, ack_out, sizeof(ack_out)) == DN_OK && empty());
    CHECK(app.writes == 1 && app.last_fields == (DN_OUTPUT_OVERRIDE | DN_OUTPUT_SETPOINT));
    CHECK(app.setpoint == 0x3456 && app.override_mode == DN_SEMI_ACTUATOR_OVERRIDE_HOLD);

    /* The reverse DATA updates only the setpoint. Its ACK contains the full Assembly 6. */
    CHECK(receive(0x44d, (uint8_t[]){0x67, 0x45}, 2) == DN_OK);
    CHECK(pending(0x3c9, ack_in, sizeof(ack_in)));
    CHECK(receive(0x44d, (uint8_t[]){0x68, 0x45}, 2) == DN_BUSY);
    CHECK(take(0x3c9, ack_in, sizeof(ack_in)));
    CHECK(app.writes == 2 && app.last_fields == DN_OUTPUT_SETPOINT && app.setpoint == 0x4567);

    /* Short complete ACKs confirm transport. Only a complete Assembly 8 updates fields. */
    CHECK(dn_device_on_time(&device, 2100) == DN_OK && take(0x349, data_in, sizeof(data_in)));
    CHECK(receive(0x44a, NULL, 0) == DN_OK);
    CHECK(dn_device_on_time(&device, 2116) == DN_OK && empty());
    CHECK(dn_device_on_time(&device, 2200) == DN_OK && take(0x349, data_in, sizeof(data_in)));
    CHECK(receive(0x44a, (uint8_t[]){DN_SEMI_ACTUATOR_OVERRIDE_ZERO}, 1) == DN_OK);
    CHECK(dn_device_on_time(&device, 2216) == DN_OK && empty());
    CHECK(app.writes == 2 && app.setpoint == 0x4567 && app.override_mode == DN_SEMI_ACTUATOR_OVERRIDE_HOLD);
    CHECK(dn_device_deinit(&device) == DN_OK);
    return 0;
}

int main(void)
{
    int result = strobed();
    if (!result) result = multicast();
    if (!result) result = cos_acknowledged();
    if (!result) result = cyclic_suppressed();
    if (!result) result = cyclic_with_ack_data();
    return result;
}
