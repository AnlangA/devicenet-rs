/* Identity Object Class 0x01: dn_device_set_product_info on generic & MFC devices,
 * all-attribute Get_Attributes_All, and Reset service Type 0 / Type 1. */
#include "devicenet.h"
#include <stddef.h>

#define CHECK(c) do { if (!(c)) return __LINE__; } while (0)

typedef struct {
    unsigned resets;
    uint8_t last_reset_type;
    unsigned status_reads;
} identity_state_t;

static uint16_t status(void *p) {
    identity_state_t *st = (identity_state_t *)p;
    st->status_reads++;
    return 0x0104u;
}

static void reset(void *p, uint8_t reset_type) {
    identity_state_t *st = (identity_state_t *)p;
    st->resets++;
    st->last_reset_type = reset_type;
}

#ifdef DN_ENABLE_MFC
static dn_cip_status_t mfc_read(void *ctx, dn_mfc_int_inputs_t *out) {
    (void)ctx;
    out->status = 0;
    out->override_mode = DN_SEMI_ACTUATOR_OVERRIDE_NORMAL;
    out->flow = 100;
    out->setpoint = 0;
    out->valve = 0;
    return DN_CIP_STATUS_SUCCESS;
}
static dn_cip_status_t mfc_write(void *ctx, const dn_int_output_update_t *u) {
    (void)ctx;
    (void)u;
    return DN_CIP_STATUS_SUCCESS;
}
#endif

static int test_generic(void) {
    static dn_device_storage_t device = DN_STORAGE_INIT;
    identity_state_t st = {0};
    dn_device_config_t config = {
        .serial_number = 0x44332211, .vendor_id = 7,
        .product_code = 23, .major_revision = 1, .minor_revision = 2, .mac_id = 3
    };
    dn_device_hooks_t hooks = {
        .ctx = &st,
        .identity_status = status,
        .on_reset = reset,
    };
    uint8_t bytes[48];
    size_t written;
    const uint8_t name[] = {'D', 'U', 'T'};
    dn_request_t req = {.class_id = 1, .instance_id = 1, .service = 1};

    CHECK(dn_device_init(&device, sizeof device, &config, 0x1a, &hooks) == DN_OK);
    CHECK(dn_device_set_product_name(&device, name, sizeof name) == DN_OK);
    CHECK(dn_device_dispatch(&device, &req, NULL, 0, bytes, sizeof bytes, &written) == DN_OK);
    CHECK(written == 18 && bytes[0] == 7 && bytes[2] == 0x1a && bytes[4] == 23 &&
          bytes[6] == 1 && bytes[7] == 2);
    CHECK(bytes[8] == 4 && bytes[9] == 1 && bytes[10] == 0x11 && bytes[13] == 0x44 &&
          bytes[14] == 3 && bytes[17] == 'T');
    CHECK(st.status_reads == 1);
    CHECK(dn_device_dispatch(&device, &req, NULL, 0, bytes, 17, &written) ==
          DN_CIP_STATUS_REPLY_DATA_TOO_LARGE);

    req.has_attribute = 1; req.attribute_id = 5; req.service = 0x10;
    CHECK(dn_device_dispatch(&device, &req, NULL, 0, NULL, 0, &written) ==
          DN_CIP_STATUS_SERVICE_NOT_SUPPORTED);

    req.has_attribute = 0; req.service = 5;
    const uint8_t bad_reset = 3;
    const uint8_t reset_t1 = DN_CIP_RESET_RESTORE_OUT_OF_BOX;
    CHECK(dn_device_dispatch(&device, &req, &bad_reset, 1, NULL, 0, &written) == 0x20 &&
          st.resets == 0);
    CHECK(dn_device_dispatch(&device, &req, NULL, 0, NULL, 0, &written) == DN_OK &&
          st.resets == 1 && st.last_reset_type == DN_CIP_RESET_POWER_CYCLE);
    CHECK(dn_device_dispatch(&device, &req, &reset_t1, 1, NULL, 0, &written) == DN_OK &&
          st.resets == 2 && st.last_reset_type == DN_CIP_RESET_RESTORE_OUT_OF_BOX);

    CHECK(dn_device_deinit(&device) == DN_OK);
    CHECK(dn_device_init(&device, sizeof device, &config, 0x1a, NULL) == DN_OK);
    CHECK(dn_device_set_product_name(&device, name, sizeof name) == DN_OK);
    req.service = 1;
    CHECK(dn_device_dispatch(&device, &req, NULL, 0, bytes, sizeof bytes, &written) == DN_OK);
    CHECK(written == 18 && bytes[14] == 3 && bytes[17] == 'T');
    CHECK(dn_device_deinit(&device) == DN_OK);
    return 0;
}

#ifdef DN_ENABLE_MFC
static int test_mfc(void) {
    static dn_device_storage_t device = DN_STORAGE_INIT;
    identity_state_t st = {0};
    dn_device_config_t config = {
        .serial_number = 0x11223344, .vendor_id = 9,
        .product_code = 42, .major_revision = 2, .minor_revision = 5, .mac_id = 4
    };
    dn_device_hooks_t dev_hooks = {
        .ctx = &st,
        .on_reset = reset,
    };
    dn_mfc_hooks_t mfc_hooks = {
        .ctx = &st,
        .capabilities = DN_PROFILE_CAP_MFC_DEFAULT,
        .read_int_inputs = mfc_read,
        .apply_int_outputs = mfc_write,
    };
    const uint8_t name[] = {'M', 'F', 'C', '-', '1'};
    uint8_t bytes[48];
    size_t written;
    dn_request_t req = {.class_id = 1, .instance_id = 1, .service = 1};
    const uint8_t reset_t1 = DN_CIP_RESET_RESTORE_OUT_OF_BOX;

    CHECK(dn_mfc_init(&device, sizeof device, &config, &dev_hooks, &mfc_hooks) == DN_OK);
    CHECK(dn_device_set_product_name(&device, name, sizeof name) == DN_OK);
    CHECK(dn_device_dispatch(&device, &req, NULL, 0, bytes, sizeof bytes, &written) == DN_OK);
    CHECK(written == 20 && bytes[0] == 9 && bytes[2] == 0x1a && bytes[14] == 5 && bytes[19] == '1');
    req.service = 5;
    CHECK(dn_device_dispatch(&device, &req, &reset_t1, 1, NULL, 0, &written) == DN_OK);
    CHECK(st.resets == 1 && st.last_reset_type == DN_CIP_RESET_RESTORE_OUT_OF_BOX);
    CHECK(dn_device_deinit(&device) == DN_OK);
    return 0;
}
#endif

static int test_stack_version(void) {
    const char *ver = dn_stack_version();
    size_t declared_len = dn_stack_version_len();
    size_t measured_len = 0;
    const char needle[] = "0.1.0";
    size_t needle_len = sizeof(needle) - 1u;
    int found = 0;

    CHECK(ver != NULL);
    CHECK(declared_len > 0u);
    while (ver[measured_len] != '\0') {
        unsigned char ch = (unsigned char)ver[measured_len];
        CHECK(ch >= 0x20u && ch <= 0x7Eu);
        measured_len++;
    }
    CHECK(measured_len == declared_len);
    for (size_t i = 0; i + needle_len <= measured_len; ++i) {
        size_t j = 0;
        while (j < needle_len && ver[i + j] == needle[j]) {
            j++;
        }
        if (j == needle_len) {
            found = 1;
            break;
        }
    }
    CHECK(found);
    return 0;
}

int main(void) {
    int rc = test_stack_version();
    if (!rc) rc = test_generic();
#ifdef DN_ENABLE_MFC
    if (!rc) rc = test_mfc();
#endif
    return rc;
}
