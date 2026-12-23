#include "devicenet.h"

/* A C11 application can place each node and its process data in static RAM.
 * Return the source line on failure, including when linked as a freestanding
 * smoke image without a console or libc. */
#define CHECK(condition) do { if (!(condition)) return __LINE__; } while (0)

static const dn_device_config_t config = {
    .mac_id = 2, .vendor_id = 0x1234,
    .serial_number = 0x12345678, .product_code = 1, .major_revision = 1, .minor_revision = 1,
};

static int matches(const dn_can_frame_t *frame, const dn_can_frame_t *expected)
{
    if (frame->id != expected->id || frame->len != expected->len)
        return 0;
    for (uint8_t i = 0; i < expected->len; ++i)
        if (frame->data[i] != expected->data[i])
            return 0;
    return 1;
}

static int exchange(dn_device_storage_t *node, const dn_can_frame_t *request,
                    const dn_can_frame_t *expected)
{
    dn_can_frame_t response;
    uint32_t token = 0;
    return dn_device_on_frame(node, request) == DN_OK
        && dn_device_pending_tx(node, &response, &token) == DN_OK
        && matches(&response, expected)
        && dn_device_tx_complete(node, token, 1) == DN_OK;
}

/* DeviceNet Vol. 3 Ed. 1.16 §2-3 and §3-14. Local MAC 2, scanner MAC 1. */
static int open_group2(dn_device_storage_t *node, uint8_t allocation)
{
    const dn_can_frame_t duplicate = {
        .id = 0x417, .len = 7, .data = {0, 0x34, 0x12, 0x78, 0x56, 0x34, 0x12}
    };
    const dn_can_frame_t allocate = {
        .id = 0x416, .len = 6, .data = {1, 0x4b, 3, 1, allocation, 1}
    };
    const dn_can_frame_t allocated = {.id = 0x413, .len = 3, .data = {1, 0xcb, 0}};
    dn_can_frame_t frame;
    uint32_t token = 0;
    uint64_t deadline;

    CHECK(dn_device_on_time(node, 0) == DN_OK);
    for (unsigned check = 0; check < 2; ++check) {
        CHECK(dn_device_pending_tx(node, &frame, &token) == DN_OK && matches(&frame, &duplicate));
        CHECK(dn_device_tx_complete(node, token, 0) == DN_OK);
        CHECK(dn_device_pending_tx(node, &frame, &token) == DN_OK && matches(&frame, &duplicate));
        CHECK(dn_device_tx_complete(node, token, 1) == DN_OK);
        CHECK(dn_device_next_deadline(node, &deadline) == DN_OK);
        CHECK(deadline == (check + 1u) * 1000u);
        CHECK(dn_device_on_time(node, deadline) == DN_OK);
    }
    CHECK(exchange(node, &allocate, &allocated));
    return 0;
}

#if defined(DN_ENABLE_MFC) || defined(DN_ENABLE_EMFC)
struct process {
    dn_device_storage_t *node;
    uint8_t status;
    int16_t flow;
    int16_t setpoint;
    unsigned reads;
    unsigned writes;
    uint8_t write_result;
};

static dn_cip_status_t apply_outputs(void *ctx, const dn_int_output_update_t *update)
{
    struct process *process = ctx;
    uint8_t state;
    if (update->fields != DN_OUTPUT_SETPOINT || dn_device_network_state(process->node, &state) != DN_BUSY)
        return DN_CIP_STATUS_INVALID_ATTRIBUTE_VALUE;
    ++process->writes;
    if (process->write_result == DN_CIP_STATUS_SUCCESS)
        process->setpoint = update->setpoint;
    return process->write_result;
}

static int exercise_profile(dn_device_storage_t *node, struct process *process)
{
    /* CIP Vol. 1 Ed. 3.37 §6-29 and §6-39: read flow as INT, read
     * Assembly 2 as status + flow, and write Assembly 7 as a setpoint. */
    const dn_can_frame_t get_flow = {.id = 0x414, .len = 5, .data = {1, 0x0e, 0x31, 1, 6}};
    const dn_can_frame_t flow = {
        .id = 0x413, .len = 4,
        .data = {1, 0x8e, (uint8_t)process->flow, (uint8_t)((uint16_t)process->flow >> 8)}
    };
    const dn_can_frame_t set_output = {
        .id = 0x414, .len = 7, .data = {0x41, 0x10, 4, 7, 3, 0x56, 0x34}
    };
    const dn_can_frame_t output_applied = {.id = 0x413, .len = 2, .data = {0x41, 0x90}};
    const dn_can_frame_t set_poll_rate = {.id = 0x414, .len = 7, .data = {1, 0x10, 5, 2, 9, 100, 0}};
    const dn_can_frame_t poll_rate = {.id = 0x413, .len = 4, .data = {1, 0x90, 100, 0}};
    const dn_can_frame_t poll = {.id = 0x415, .len = 2, .data = {0x21, 0x43}};
    const dn_can_frame_t poll_response = {
        .id = 0x3c2, .len = 3, .data = {process->status, flow.data[2], flow.data[3]}
    };
    const dn_request_t input = {
        .class_id = 4, .instance_id = 2, .attribute_id = 3, .service = 0x0e, .has_attribute = 1
    };
    const dn_request_t setpoint = {
        .class_id = 0x33, .instance_id = 1, .attribute_id = 6, .service = 0x10, .has_attribute = 1
    };
    const uint8_t command[] = {0x21, 0x43};
    uint8_t bytes[3];
    size_t written;
    int result = open_group2(node, 3); /* Allocate explicit and Poll. */
    if (result != 0)
        return result;

    CHECK(exchange(node, &get_flow, &flow) && process->reads == 1);
    CHECK(dn_device_dispatch(node, &input, NULL, 0, bytes, sizeof(bytes), &written) == DN_OK);
    CHECK(written == 3 && bytes[0] == process->status);
    CHECK(bytes[1] == flow.data[2] && bytes[2] == flow.data[3] && process->reads == 2);

    CHECK(exchange(node, &set_output, &output_applied));
    CHECK(process->writes == 1 && process->setpoint == 0x3456);
    CHECK(dn_device_dispatch(node, &setpoint, command, 1, NULL, 0, &written) == 0x13);
    CHECK(process->writes == 1);
    CHECK(exchange(node, &set_poll_rate, &poll_rate));
    CHECK(exchange(node, &poll, &poll_response));
    CHECK(process->writes == 2 && process->reads == 3 && process->setpoint == 0x4321);
    process->write_result = DN_CIP_STATUS_RESOURCE_UNAVAILABLE;
    CHECK(dn_device_dispatch(node, &setpoint, command, 2, NULL, 0, &written) == DN_CIP_STATUS_RESOURCE_UNAVAILABLE);
    CHECK(process->writes == 3 && process->setpoint == 0x4321);
    return 0;
}
#endif

#ifdef DN_ENABLE_MFC
static dn_cip_status_t read_mfc(void *ctx, dn_mfc_int_inputs_t *inputs)
{
    struct process *process = ctx;
    ++process->reads;
    inputs->flow = process->flow;
    inputs->status = process->status;
    inputs->override_mode = DN_SEMI_ACTUATOR_OVERRIDE_NORMAL;
    inputs->setpoint = process->setpoint;
    inputs->valve = 0;
    return DN_CIP_STATUS_SUCCESS;
}
#endif

#ifdef DN_ENABLE_EMFC
static dn_cip_status_t read_emfc(void *ctx, dn_emfc_int_inputs_t *inputs)
{
    struct process *process = ctx;
    ++process->reads;
    inputs->base.flow = process->flow;
    inputs->base.status = process->status;
    inputs->base.override_mode = DN_SEMI_ACTUATOR_OVERRIDE_NORMAL;
    inputs->base.setpoint = process->setpoint;
    inputs->base.valve = 0;
    inputs->pressure = 1000;
    inputs->temperature = 25;
    return DN_CIP_STATUS_SUCCESS;
}
#endif

int main(void)
{
    static dn_device_storage_t generic = DN_STORAGE_INIT;
    const dn_can_frame_t get_vendor = {.id = 0x414, .len = 5, .data = {1, 0x0e, 1, 1, 1}};
    const dn_can_frame_t vendor = {.id = 0x413, .len = 4, .data = {1, 0x8e, 0x34, 0x12}};
    uint8_t state;
    int result;
    CHECK(dn_device_init(&generic, 1, &config, 0, NULL) == DN_INVALID);
    CHECK(dn_device_init(&generic, sizeof(generic), &config, 0, NULL) == DN_OK);
    result = open_group2(&generic, 1); /* Allocate explicit only. */
    if (result != 0)
        return result;
    CHECK(exchange(&generic, &get_vendor, &vendor));
    CHECK(dn_device_network_state(&generic, &state) == DN_OK && state == DN_NET_ONLINE);
    CHECK(dn_device_bus_off(&generic) == DN_OK);
    CHECK(dn_device_network_state(&generic, &state) == DN_OK && state == DN_NET_FAULT);
    CHECK(dn_device_reset(&generic, DN_CIP_RESET_POWER_CYCLE) == DN_OK);
    CHECK(dn_device_network_state(&generic, &state) == DN_OK && state == DN_NET_CHECKING);
    CHECK(dn_device_deinit(&generic) == DN_OK);

#ifdef DN_ENABLE_MFC
    static dn_device_storage_t mfc = DN_STORAGE_INIT;
    static struct process mfc_data = {.node = &mfc, .status = 1, .flow = 0x1234};
    const dn_mfc_hooks_t mfc_hooks = {
        .ctx = &mfc_data,
        .capabilities = 0u,
        .read_int_inputs = read_mfc,
        .apply_int_outputs = apply_outputs,
    };
    CHECK(dn_mfc_init(&mfc, sizeof(mfc), &config, NULL, &mfc_hooks) == DN_OK);
#endif
#ifdef DN_ENABLE_EMFC
    static dn_device_storage_t emfc = DN_STORAGE_INIT;
    static struct process emfc_data = {.node = &emfc, .status = 2, .flow = -100};
    const dn_emfc_hooks_t emfc_hooks = {
        .ctx = &emfc_data,
        .capabilities = DN_PROFILE_CAP_EMFC_DEFAULT & ~DN_PROFILE_CAP_REAL,
        .read_int_inputs = read_emfc,
        .apply_int_outputs = apply_outputs,
    };
    CHECK(dn_emfc_init(&emfc, sizeof(emfc), &config, NULL, &emfc_hooks) == DN_OK);
#endif
#ifdef DN_ENABLE_MFC
    result = exercise_profile(&mfc, &mfc_data);
    if (result != 0)
        return result;
    CHECK(dn_device_deinit(&mfc) == DN_OK);
#endif
#ifdef DN_ENABLE_EMFC
    CHECK(emfc_data.reads == 0 && emfc_data.writes == 0 && emfc_data.setpoint == 0);
    result = exercise_profile(&emfc, &emfc_data);
    if (result != 0)
        return result;
    /* EMFC has an additional S-Analog Sensor instance for pressure. */
    const dn_request_t pressure = {
        .class_id = 0x31, .instance_id = 2, .attribute_id = 6, .service = 0x0e, .has_attribute = 1
    };
    uint8_t raw_pressure[2];
    size_t written;
    CHECK(dn_device_dispatch(&emfc, &pressure, NULL, 0, raw_pressure, sizeof(raw_pressure), &written) == DN_OK);
    CHECK(written == 2 && raw_pressure[0] == 0xe8 && raw_pressure[1] == 0x03);
    CHECK(dn_device_deinit(&emfc) == DN_OK);
#endif
    return 0;
}
