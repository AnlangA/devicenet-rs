# Run from Windows with Cargo, Clang/LLD and the MSVC SDK available.
# -CortexM0 also requires thumbv6m-none-eabi and thumbv7em-none-eabihf Rust targets.
# -CortexM4 runs the Cortex-M4F (thumbv7em-none-eabihf) hard-float + -fshort-enums check
# and Link-Time Trimming Verification Matrix.
param([switch]$CortexM0, [switch]$CortexM4, [switch]$PackageSdk)
$ErrorActionPreference = 'Stop'

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Program failed with exit code $LASTEXITCODE"
    }
}

function Write-TrimProbeSources([string]$Root, [string]$TrimSrcDir) {
    New-Item -ItemType Directory -Force -Path (Join-Path $Root $TrimSrcDir) | Out-Null
    $utf8NoBom = [Text.UTF8Encoding]::new($false)

    $minimalSrc = @'
#include "devicenet.h"

static dn_device_storage_t g_dev = DN_STORAGE_INIT;
static volatile int32_t g_sink = 0;

int main(void) {
    const dn_device_config_t cfg = {
        .serial_number = 0x11223344u,
        .vendor_id = 0x1234u,
        .product_code = 1u,
        .major_revision = 1u,
        .minor_revision = 1u,
        .mac_id = 5u,
        .baud_rate = DN_BAUD_125K,
        .mode = DN_MODE_GROUP2_ONLY,
    };
    dn_can_frame_t frame = {.id = 0x42Eu, .len = 6u, .data = {1u, 0x4Bu, 3u, 1u, 3u, 1u}};
    dn_tx_token_t tok = 0u;
    uint64_t next_ms = 0u;
    dn_indicator_status_t ind = {0};
    uint8_t buf[32];
    size_t written = 0u;
    const dn_request_t req = {DN_CIP_CLASS_IDENTITY, 1u, 1u, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u};

    g_sink += dn_device_init(&g_dev, sizeof g_dev, &cfg, 0u, NULL);
    g_sink += dn_device_set_product_name(&g_dev, (const uint8_t *)"MIN", 3u);
    g_sink += dn_device_on_time(&g_dev, 1000u);
    g_sink += dn_device_on_frame(&g_dev, &frame);
    if (dn_device_pending_tx(&g_dev, &frame, &tok) == DN_OK) {
        g_sink += dn_device_tx_complete(&g_dev, tok, 1u);
    }
    g_sink += dn_device_next_deadline(&g_dev, &next_ms);
    g_sink += dn_device_dispatch(&g_dev, &req, NULL, 0u, buf, sizeof buf, &written);
    g_sink += dn_device_indicator_status(&g_dev, &ind);
    g_sink += dn_device_bus_off(&g_dev);
    g_sink += dn_device_reset(&g_dev, DN_CIP_RESET_POWER_CYCLE);
    g_sink += dn_device_deinit(&g_dev);
    return (int)(g_sink + (int32_t)written + (int32_t)next_ms + (int32_t)ind.net_state);
}
'@

    $mfcSrc = @'
#include "devicenet.h"

static dn_device_storage_t g_dev = DN_STORAGE_INIT;
static volatile int32_t g_sink = 0;

static dn_cip_status_t read_mfc_int(void *ctx, dn_mfc_int_inputs_t *out) {
    (void)ctx;
    out->status = 1u;
    out->flow = 100;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t apply_int(void *ctx, const dn_int_output_update_t *u) {
    (void)ctx;
    g_sink += (int32_t)u->setpoint;
    return DN_CIP_STATUS_SUCCESS;
}

int main(void) {
    const dn_device_config_t cfg = {
        .serial_number = 0x11223344u,
        .vendor_id = 0x1234u,
        .product_code = 0x001Au,
        .major_revision = 1u,
        .minor_revision = 1u,
        .mac_id = 5u,
        .baud_rate = DN_BAUD_125K,
        .mode = DN_MODE_GROUP2_ONLY,
    };
    const dn_mfc_hooks_t hooks = {
        .capabilities = DN_PROFILE_CAP_MFC_DEFAULT,
        .read_int_inputs = read_mfc_int,
        .apply_int_outputs = apply_int,
    };
    dn_can_frame_t frame = {.id = 0x42Eu, .len = 6u, .data = {1u, 0x4Bu, 3u, 1u, 3u, 1u}};
    dn_tx_token_t tok = 0u;
    uint64_t next_ms = 0u;
    dn_indicator_status_t ind = {0};
    uint8_t buf[32];
    size_t written = 0u;
    const dn_request_t req = {DN_SEMI_CLASS_SENSOR, 1u, 6u, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u};

    g_sink += dn_mfc_init(&g_dev, sizeof g_dev, &cfg, NULL, &hooks);
    g_sink += dn_device_select_predefined(&g_dev, DN_DN_ALLOC_POLL, 6u, 8u);
    g_sink += dn_device_on_time(&g_dev, 1000u);
    g_sink += dn_device_on_frame(&g_dev, &frame);
    if (dn_device_pending_tx(&g_dev, &frame, &tok) == DN_OK) {
        g_sink += dn_device_tx_complete(&g_dev, tok, 1u);
    }
    g_sink += dn_device_next_deadline(&g_dev, &next_ms);
    g_sink += dn_device_dispatch(&g_dev, &req, NULL, 0u, buf, sizeof buf, &written);
    g_sink += dn_device_indicator_status(&g_dev, &ind);
    g_sink += dn_device_bus_off(&g_dev);
    g_sink += dn_device_reset(&g_dev, DN_CIP_RESET_POWER_CYCLE);
    g_sink += dn_device_deinit(&g_dev);
    return (int)(g_sink + (int32_t)written + (int32_t)next_ms + (int32_t)ind.net_state);
}
'@

    $emfcSrc = @'
#include "devicenet.h"

static dn_device_storage_t g_dev = DN_STORAGE_INIT;
static volatile int32_t g_sink = 0;

static dn_cip_status_t read_emfc_int(void *ctx, dn_emfc_int_inputs_t *out) {
    (void)ctx;
    out->base.status = 1u;
    out->base.flow = 100;
    out->pressure = 200;
    out->temperature = 300;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t apply_int(void *ctx, const dn_int_output_update_t *u) {
    (void)ctx;
    g_sink += (int32_t)u->setpoint;
    return DN_CIP_STATUS_SUCCESS;
}

int main(void) {
    const dn_device_config_t cfg = {
        .serial_number = 0x11223344u,
        .vendor_id = 0x1234u,
        .product_code = 0x0027u,
        .major_revision = 1u,
        .minor_revision = 1u,
        .mac_id = 5u,
        .baud_rate = DN_BAUD_125K,
        .mode = DN_MODE_GROUP2_ONLY,
    };
    const dn_emfc_hooks_t hooks = {
        .capabilities = DN_PROFILE_CAP_EMFC_DEFAULT,
        .read_int_inputs = read_emfc_int,
        .apply_int_outputs = apply_int,
    };
    dn_can_frame_t frame = {.id = 0x42Eu, .len = 6u, .data = {1u, 0x4Bu, 3u, 1u, 3u, 1u}};
    dn_tx_token_t tok = 0u;
    uint64_t next_ms = 0u;
    dn_indicator_status_t ind = {0};
    uint8_t buf[32];
    size_t written = 0u;
    const dn_request_t req = {DN_SEMI_CLASS_SENSOR, 1u, 6u, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u};

    g_sink += dn_emfc_init(&g_dev, sizeof g_dev, &cfg, NULL, &hooks);
    g_sink += dn_device_select_predefined(&g_dev, DN_DN_ALLOC_POLL, 21u, 8u);
    g_sink += dn_device_on_time(&g_dev, 1000u);
    g_sink += dn_device_on_frame(&g_dev, &frame);
    if (dn_device_pending_tx(&g_dev, &frame, &tok) == DN_OK) {
        g_sink += dn_device_tx_complete(&g_dev, tok, 1u);
    }
    g_sink += dn_device_next_deadline(&g_dev, &next_ms);
    g_sink += dn_device_dispatch(&g_dev, &req, NULL, 0u, buf, sizeof buf, &written);
    g_sink += dn_device_indicator_status(&g_dev, &ind);
    g_sink += dn_device_bus_off(&g_dev);
    g_sink += dn_device_reset(&g_dev, DN_CIP_RESET_POWER_CYCLE);
    g_sink += dn_device_deinit(&g_dev);
    return (int)(g_sink + (int32_t)written + (int32_t)next_ms + (int32_t)ind.net_state);
}
'@

    $h06EmfcSrc = @'
#include "devicenet.h"

static dn_device_storage_t g_dev = DN_STORAGE_INIT;
static volatile int32_t g_sink = 0;

static dn_cip_status_t read_emfc_int(void *ctx, dn_emfc_int_inputs_t *out) {
    (void)ctx;
    out->base.status = 1u;
    out->base.flow = 100;
    out->pressure = 200;
    out->temperature = 300;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t apply_int(void *ctx, const dn_int_output_update_t *u) {
    (void)ctx;
    g_sink += (int32_t)u->setpoint;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t read_asm(void *ctx, uint16_t inst, uint8_t *out, size_t cap, size_t *len) {
    (void)ctx; (void)inst;
    if (cap < 4u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
    out[0] = 1u; out[1] = 2u; out[2] = 3u; out[3] = 4u;
    *len = 4u;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t write_asm(void *ctx, uint16_t inst, const uint8_t *data, size_t len) {
    (void)ctx; (void)inst;
    if (len > 0u) g_sink += (int32_t)data[0];
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t read_attr(void *ctx, uint16_t cls, uint16_t inst, uint16_t attr,
                                 uint8_t *out, size_t cap, size_t *len) {
    (void)ctx; (void)cls; (void)inst; (void)attr;
    if (cap < 4u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
    out[0] = 0u; out[1] = 0u; out[2] = 0u; out[3] = 0u;
    *len = 4u;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t write_attr(void *ctx, uint16_t cls, uint16_t inst, uint16_t attr,
                                  const uint8_t *data, size_t len) {
    (void)ctx; (void)cls; (void)inst; (void)attr;
    if (len > 0u) g_sink += (int32_t)data[0];
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t custom_cls_cb(void *ctx, const dn_request_t *req, const uint8_t *in_data,
                                     size_t in_len, uint8_t *out, size_t cap, size_t *len,
                                     uint8_t *add, uint8_t *has_add) {
    (void)ctx; (void)req; (void)in_data; (void)in_len; (void)out; (void)cap; (void)add; (void)has_add;
    *len = 0u;
    return DN_CIP_STATUS_SUCCESS;
}

int main(void) {
    const dn_device_config_t cfg = {
        .serial_number = 0x11223344u,
        .vendor_id = 0x1234u,
        .product_code = 0x0027u,
        .major_revision = 1u,
        .minor_revision = 1u,
        .mac_id = 5u,
        .baud_rate = DN_BAUD_125K,
        .mode = DN_MODE_GROUP2_ONLY,
    };
    const dn_emfc_hooks_t hooks = {
        .capabilities = DN_PROFILE_CAP_EMFC_DEFAULT,
        .read_int_inputs = read_emfc_int,
        .apply_int_outputs = apply_int,
    };
    const dn_assembly_spec_t asms[2] = {
        {.instance_id = 100u, .direction = DN_IO_DIR_INPUT, .byte_len = 4u},
        {.instance_id = 101u, .direction = DN_IO_DIR_OUTPUT, .byte_len = 2u},
    };
    const dn_assembly_hooks_t asm_hooks = {
        .assemblies = asms, .assembly_count = 2u,
        .read_assembly = read_asm, .write_assembly = write_asm,
    };
    const dn_custom_attr_spec_t attrs[1] = {
        {.class_id = DN_SEMI_CLASS_SENSOR, .instance_id = 0u, .attr_id = 110u, .access = DN_ATTR_ACCESS_RW},
    };
    const dn_custom_attr_hooks_t attr_hooks = {
        .attrs = attrs, .attr_count = 1u,
        .read_attr = read_attr, .write_attr = write_attr,
    };
    const uint16_t cls_ids[1] = {0x65u};
    const dn_custom_class_hooks_t cls_hooks = {
        .dispatch = custom_cls_cb, .class_ids = cls_ids, .class_count = 1u,
    };
    dn_can_frame_t frame = {.id = 0x42Eu, .len = 6u, .data = {1u, 0x4Bu, 3u, 1u, 3u, 1u}};
    dn_tx_token_t tok = 0u;
    uint64_t next_ms = 0u;
    dn_indicator_status_t ind = {0};
    dn_device_diagnostics_t diag = {0};
    uint8_t buf[32];
    size_t written = 0u;
    const dn_request_t req = {DN_CIP_CLASS_MESSAGE_ROUTER, 1u, 0u, DN_CIP_SVC_MULTIPLE_SERVICE_PACKET, 0u};

    g_sink += dn_emfc_init(&g_dev, sizeof g_dev, &cfg, NULL, &hooks);
    g_sink += dn_device_set_assemblies(&g_dev, &asm_hooks);
    g_sink += dn_device_set_custom_attributes(&g_dev, &attr_hooks);
    g_sink += dn_device_set_custom_classes(&g_dev, &cls_hooks);
    g_sink += dn_device_select_predefined(&g_dev, DN_DN_ALLOC_POLL, 100u, 101u);
    g_sink += dn_device_on_time(&g_dev, 1000u);
    g_sink += dn_device_on_frame(&g_dev, &frame);
    if (dn_device_pending_tx(&g_dev, &frame, &tok) == DN_OK) {
        g_sink += dn_device_tx_complete(&g_dev, tok, 1u);
    }
    g_sink += dn_device_next_deadline(&g_dev, &next_ms);
    g_sink += dn_device_dispatch(&g_dev, &req, NULL, 0u, buf, sizeof buf, &written);
    g_sink += dn_device_diagnostics(&g_dev, &diag);
    g_sink += dn_device_reset_diagnostics(&g_dev);
    g_sink += dn_device_indicator_status(&g_dev, &ind);
    g_sink += dn_device_bus_off(&g_dev);
    g_sink += dn_device_reset(&g_dev, DN_CIP_RESET_POWER_CYCLE);
    g_sink += dn_device_deinit(&g_dev);
    return (int)(g_sink + (int32_t)written + (int32_t)next_ms + (int32_t)diag.rx_frames + (int32_t)ind.net_state);
}
'@

    $hostSrc = @'
#include "devicenet_host.h"

static dn_scanner_storage_t g_sc = DN_STORAGE_INIT;
static volatile int32_t g_sink = 0;

int main(void) {
    dn_can_frame_t frame = {.id = 0x42Fu, .len = 7u};
    dn_tx_token_t tok = 0u;
    uint64_t next_ms = 0u;
    uint8_t rsp[32];
    dn_scanner_result_t res = {0};
    const dn_io_config_t io = {
        .input_size = 4u,
        .output_size = 2u,
        .remote = 5u,
        .mode = DN_DN_ALLOC_POLL,
    };
    const dn_request_t req = {DN_CIP_CLASS_IDENTITY, 1u, 1u, DN_CIP_SVC_GET_ATTRIBUTE_SINGLE, 1u};

    g_sink += dn_scanner_init(&g_sc, sizeof g_sc, 1u);
    g_sink += dn_scanner_start_network(&g_sc, 0x1234u, 0x11223344u);
    g_sink += dn_scanner_add(&g_sc, 5u, 100u, 1000u);
    g_sink += dn_scanner_configure_io(&g_sc, &io);
    g_sink += dn_scanner_on_time(&g_sc, 1000u);
    g_sink += dn_scanner_on_frame(&g_sc, &frame);
    if (dn_scanner_pending_tx(&g_sc, &frame, &tok) == DN_OK) {
        g_sink += dn_scanner_tx_complete(&g_sc, tok, 1u);
    }
    g_sink += dn_scanner_next_deadline(&g_sc, &next_ms);
    g_sink += dn_scanner_explicit(&g_sc, 5u, &req, NULL, 0u);
    g_sink += dn_scanner_take_response(&g_sc, 5u, rsp, (uint16_t)sizeof rsp, &res);
    g_sink += dn_scanner_deinit(&g_sc);
    return (int)(g_sink + (int32_t)res.length + (int32_t)next_ms);
}
'@

    $allSrc = @'
#include "devicenet.h"

static dn_device_storage_t g_dev = DN_STORAGE_INIT;
static dn_device_storage_t g_mfc = DN_STORAGE_INIT;
static dn_scanner_storage_t g_sc = DN_STORAGE_INIT;
static volatile int32_t g_sink = 0;

static dn_cip_status_t read_mfc_int(void *ctx, dn_mfc_int_inputs_t *out) {
    (void)ctx;
    out->flow = 10;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t read_emfc_int(void *ctx, dn_emfc_int_inputs_t *out) {
    (void)ctx;
    out->base.flow = 10;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t apply_int(void *ctx, const dn_int_output_update_t *u) {
    (void)ctx;
    g_sink += (int32_t)u->setpoint;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t read_asm(void *ctx, uint16_t inst, uint8_t *out, size_t cap, size_t *len) {
    (void)ctx; (void)inst;
    if (cap < 2u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
    out[0] = 1u; out[1] = 2u; *len = 2u;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t read_attr(void *ctx, uint16_t cls, uint16_t inst, uint16_t attr,
                                 uint8_t *out, size_t cap, size_t *len) {
    (void)ctx; (void)cls; (void)inst; (void)attr;
    if (cap < 1u) return DN_CIP_STATUS_REPLY_DATA_TOO_LARGE;
    out[0] = 1u; *len = 1u;
    return DN_CIP_STATUS_SUCCESS;
}

static dn_cip_status_t custom_cls_cb(void *ctx, const dn_request_t *req, const uint8_t *in_data,
                                     size_t in_len, uint8_t *out, size_t cap, size_t *len,
                                     uint8_t *add, uint8_t *has_add) {
    (void)ctx; (void)req; (void)in_data; (void)in_len; (void)out; (void)cap; (void)add; (void)has_add;
    *len = 0u;
    return DN_CIP_STATUS_SUCCESS;
}

int main(void) {
    const dn_device_config_t cfg = {
        .serial_number = 0x11223344u,
        .vendor_id = 0x1234u,
        .product_code = 0x0027u,
        .major_revision = 1u,
        .minor_revision = 1u,
        .mac_id = 5u,
        .baud_rate = DN_BAUD_125K,
        .mode = DN_MODE_UCMM,
    };
    const dn_mfc_hooks_t mfc_hooks = {
        .capabilities = DN_PROFILE_CAP_MFC_DEFAULT,
        .read_int_inputs = read_mfc_int,
        .apply_int_outputs = apply_int,
    };
    const dn_emfc_hooks_t emfc_hooks = {
        .capabilities = DN_PROFILE_CAP_EMFC_DEFAULT,
        .read_int_inputs = read_emfc_int,
        .apply_int_outputs = apply_int,
    };
    const dn_assembly_spec_t asms[1] = {{.instance_id = 100u, .direction = DN_IO_DIR_INPUT, .byte_len = 2u}};
    const dn_assembly_hooks_t asm_hooks = {.assemblies = asms, .assembly_count = 1u, .read_assembly = read_asm};
    const dn_custom_attr_spec_t attrs[1] = {{.class_id = DN_SEMI_CLASS_SENSOR, .instance_id = 0u, .attr_id = 110u, .access = DN_ATTR_ACCESS_RO}};
    const dn_custom_attr_hooks_t attr_hooks = {.attrs = attrs, .attr_count = 1u, .read_attr = read_attr};
    const uint16_t cls_ids[1] = {0x65u};
    const dn_custom_class_hooks_t cls_hooks = {.dispatch = custom_cls_cb, .class_ids = cls_ids, .class_count = 1u};
    dn_can_frame_t frame = {.id = 0x42Eu, .len = 6u};
    dn_tx_token_t tok = 0u;
    dn_device_diagnostics_t diag = {0};
    uint8_t buf[32];
    size_t written = 0u;
    const dn_request_t req = {DN_CIP_CLASS_MESSAGE_ROUTER, 1u, 0u, DN_CIP_SVC_MULTIPLE_SERVICE_PACKET, 0u};

    g_sink += dn_emfc_init(&g_dev, sizeof g_dev, &cfg, NULL, &emfc_hooks);
    g_sink += dn_mfc_init(&g_mfc, sizeof g_mfc, &cfg, NULL, &mfc_hooks);
    g_sink += dn_device_set_assemblies(&g_dev, &asm_hooks);
    g_sink += dn_device_set_custom_attributes(&g_dev, &attr_hooks);
    g_sink += dn_device_set_custom_classes(&g_dev, &cls_hooks);
    g_sink += dn_device_set_ucmm_body_formats(&g_dev, DN_UCMM_ENABLE_8_8);
    g_sink += dn_device_select_predefined(&g_dev, DN_DN_ALLOC_POLL, 100u, 8u);
    g_sink += dn_device_select_predefined(&g_dev, DN_DN_ALLOC_BIT_STROBE, 100u, 0u);
    g_sink += dn_device_select_predefined(&g_dev, DN_DN_ALLOC_MULTICAST_POLL, 100u, 8u);
    g_sink += dn_device_select_predefined(&g_dev, DN_DN_ALLOC_COS, 100u, 0u);
    g_sink += dn_device_select_ack(&g_dev, DN_DN_ALLOC_COS, 8u);
    g_sink += dn_device_notify_cos_dirty(&g_dev);
    g_sink += dn_device_on_time(&g_dev, 1000u);
    g_sink += dn_device_on_frame(&g_dev, &frame);
    if (dn_device_pending_tx(&g_dev, &frame, &tok) == DN_OK) {
        g_sink += dn_device_tx_complete(&g_dev, tok, 1u);
    }
    g_sink += dn_device_dispatch(&g_dev, &req, NULL, 0u, buf, sizeof buf, &written);
    g_sink += dn_device_diagnostics(&g_dev, &diag);
    g_sink += dn_scanner_init(&g_sc, sizeof g_sc, 1u);
    g_sink += dn_scanner_on_time(&g_sc, 1000u);
    g_sink += dn_scanner_on_frame(&g_sc, &frame);
    if (dn_scanner_pending_tx(&g_sc, &frame, &tok) == DN_OK) {
        g_sink += dn_scanner_tx_complete(&g_sc, tok, 1u);
    }
    g_sink += dn_scanner_deinit(&g_sc);
    g_sink += dn_device_deinit(&g_mfc);
    g_sink += dn_device_deinit(&g_dev);
    return (int)(g_sink + (int32_t)written + (int32_t)diag.rx_frames);
}
'@

    [IO.File]::WriteAllText((Join-Path $Root "$TrimSrcDir/minimal.c"), $minimalSrc, $utf8NoBom)
    [IO.File]::WriteAllText((Join-Path $Root "$TrimSrcDir/mfc.c"), $mfcSrc, $utf8NoBom)
    [IO.File]::WriteAllText((Join-Path $Root "$TrimSrcDir/emfc.c"), $emfcSrc, $utf8NoBom)
    [IO.File]::WriteAllText((Join-Path $Root "$TrimSrcDir/h06_emfc.c"), $h06EmfcSrc, $utf8NoBom)
    [IO.File]::WriteAllText((Join-Path $Root "$TrimSrcDir/host.c"), $hostSrc, $utf8NoBom)
    [IO.File]::WriteAllText((Join-Path $Root "$TrimSrcDir/all_features.c"), $allSrc, $utf8NoBom)
}

function Invoke-TrimmingMatrix(
    [string]$Root,
    [string]$Ffi,
    [string]$TrimRoot,
    [string]$Triple,
    [string[]]$ClangArchFlags,
    [string[]]$ArchiveArgs
) {
    $trimSrcDir = "$TrimRoot/src"
    Write-TrimProbeSources -Root $Root -TrimSrcDir $trimSrcDir

    $targetDir = "$TrimRoot/$Triple"
    New-Item -ItemType Directory -Force -Path (Join-Path $Root $targetDir) | Out-Null

    $commonForbidden = @(
        @{ Label = 'heap allocator'; Pattern = '__rust_(alloc|realloc|dealloc)|\s(malloc|calloc|realloc|free)$' },
        @{ Label = 'slice sort bloat'; Pattern = 'small_sort_network|quicksort|driftsort|ipnsort' }
    )
    $noTransports = @(
        @{ Label = 'ucmm'; Pattern = '(?i)\bucmm\b|devicenet_device::ucmm' },
        @{ Label = 'cos_cyclic'; Pattern = 'cos_cyclic|CosCyclic' },
        @{ Label = 'bit_strobe'; Pattern = 'bit_strobe|BitStrobe' },
        @{ Label = 'multicast'; Pattern = 'multicast|Multicast' }
    )
    $noHost = @(
        @{ Label = 'host/Scanner'; Pattern = 'devicenet_host::|\bScanner\b|\bdn_(host|group2|ucmm|scanner)_' }
    )
    $noMfc = @(
        @{ Label = 'mfc'; Pattern = 'devicenet_mfc::|\bdn_mfc_|ProfileDictionary::Mfc\b|\bMfcReaders\b' }
    )
    $noEmfc = @(
        @{ Label = 'emfc'; Pattern = 'devicenet_emfc::|\bdn_emfc_|ProfileDictionary::Emfc\b|\bEmfcReaders\b' }
    )
    $noSemi = @(
        @{ Label = 'semiconductor profiles'; Pattern = 'cip_semiconductor_objects::' }
    )
    $noMsp = @(
        @{ Label = 'multiple_service_packet'; Pattern = 'multiple_service_packet|MultipleService|devicenet_device::msp' }
    )
    $noDiag = @(
        @{ Label = 'diagnostics'; Pattern = 'DeviceDiagnostics|\bdn_device_(reset_)?diagnostics\b|devicenet_device::[^:]*diagnostics' }
    )
    $noCustom = @(
        @{ Label = 'custom extensions'; Pattern = 'devicenet_ffi::device::custom|\bdn_device_set_(custom|assemblies)|CustomClassTable|CustomAttrTable|GenericAssemblies|VendorAssemblyTable' }
    )
    $noDevice = @(
        @{ Label = 'device stack'; Pattern = 'devicenet_device::|devicenet_mfc::|devicenet_emfc::|cip_semiconductor_objects::|\bdn_(device|mfc|emfc)_' }
    )

    $profiles = @(
        @{
            Name = 'minimal'
            FeaturesLabel = 'group2-only,poll'
            CargoFeatureArgs = @('--no-default-features', '--features', 'group2-only,poll')
            Defines = @('-DDN_DISABLE_CUSTOM_OBJECTS', '-DDN_DISABLE_DIAGNOSTICS')
            Source = 'minimal.c'
            Required = @('\bdn_device_init\b', '\bdn_device_on_frame\b')
            Forbidden = $commonForbidden + $noTransports + $noMfc + $noEmfc + $noSemi + $noHost + $noMsp + $noDiag + $noCustom
        },
        @{
            Name = 'mfc'
            FeaturesLabel = 'group2-only,poll,mfc'
            CargoFeatureArgs = @('--no-default-features', '--features', 'group2-only,poll,mfc')
            Defines = @('-DDN_ENABLE_MFC', '-DDN_DISABLE_CUSTOM_OBJECTS', '-DDN_DISABLE_DIAGNOSTICS')
            Source = 'mfc.c'
            Required = @('\bdn_mfc_init\b', '\bdn_device_on_frame\b')
            Forbidden = $commonForbidden + $noTransports + $noEmfc + $noHost + $noMsp + $noDiag + $noCustom
        },
        @{
            Name = 'emfc'
            FeaturesLabel = 'group2-only,poll,emfc'
            CargoFeatureArgs = @('--no-default-features', '--features', 'group2-only,poll,emfc')
            Defines = @('-DDN_ENABLE_EMFC', '-DDN_DISABLE_CUSTOM_OBJECTS', '-DDN_DISABLE_DIAGNOSTICS')
            Source = 'emfc.c'
            Required = @('\bdn_emfc_init\b', '\bdn_device_on_frame\b')
            Forbidden = $commonForbidden + $noTransports + $noMfc + $noHost + $noMsp + $noDiag + $noCustom
        },
        @{
            Name = 'h06-emfc'
            FeaturesLabel = 'group2-only,poll,emfc,custom-objects,multiple-service-packet,diagnostics'
            CargoFeatureArgs = @('--no-default-features', '--features', 'group2-only,poll,emfc,custom-objects,multiple-service-packet,diagnostics')
            Defines = @('-DDN_ENABLE_EMFC')
            Source = 'h06_emfc.c'
            Required = @('\bdn_emfc_init\b', '\bdn_device_set_custom_attributes\b', '\bdn_device_set_assemblies\b', '\bdn_device_diagnostics\b')
            Forbidden = $commonForbidden + $noTransports + $noMfc + $noHost
        },
        @{
            Name = 'host'
            FeaturesLabel = 'host'
            CargoFeatureArgs = @('--no-default-features', '--features', 'host')
            Defines = @('-DDN_HOST_ONLY')
            Source = 'host.c'
            Required = @('\bdn_scanner_init\b', '\bdn_scanner_on_frame\b')
            Forbidden = $commonForbidden + $noDevice
        },
        @{
            Name = 'all-features'
            FeaturesLabel = '--all-features'
            CargoFeatureArgs = @('--all-features')
            Defines = @('-DDN_ENABLE_MFC', '-DDN_ENABLE_EMFC', '-DDN_ENABLE_HOST')
            Source = 'all_features.c'
            Required = @('\bdn_emfc_init\b', '\bdn_mfc_init\b', '\bdn_scanner_init\b', '\bdn_device_diagnostics\b')
            Forbidden = $commonForbidden
        }
    )

    $rows = [Collections.Generic.List[object]]::new()
    foreach ($p in $profiles) {
        $cargoCmd = @('rustc', '--locked', '-p', 'devicenet-ffi', '--release') + $p.CargoFeatureArgs + @('--target', $Triple) + $ArchiveArgs
        Invoke-Checked cargo $cargoCmd

        $obj = "$targetDir/$($p.Name).o"
        $elf = "$targetDir/$($p.Name).elf"
        $clangArgs = @('-std=c11', '-Wall', '-Wextra', '-Werror', "-I$Ffi/include",
                       "--target=$Triple", '-ffreestanding', '-fno-builtin', '-Os', '-c') +
                     $ClangArchFlags + $p.Defines + @("$trimSrcDir/$($p.Source)", '-o', $obj)
        Invoke-Checked clang $clangArgs
        Invoke-Checked ld.lld @('--gc-sections', '--no-undefined', '--entry=main', $obj,
                                "target/$Triple/release/libdevicenet_ffi.a", '-o', $elf)

        $symbols = Invoke-Checked llvm-nm @('--defined-only', '-C', $elf)
        foreach ($req in $p.Required) {
            if (-not ($symbols -match $req)) {
                throw "[$Triple/$($p.Name)] expected live symbol matching '$req' was stripped or missing"
            }
        }
        foreach ($rule in $p.Forbidden) {
            $hits = @($symbols | Where-Object { $_ -cmatch $rule.Pattern })
            if ($hits.Count -gt 0) {
                $sample = ($hits | Select-Object -First 5) -join "`n  "
                throw "[$Triple/$($p.Name)] forbidden '$($rule.Label)' symbol(s) linked into ${elf}:`n  $sample"
            }
        }

        $sizeLines = Invoke-Checked llvm-size @($elf)
        $dataLine = ($sizeLines | Select-Object -Skip 1 | Where-Object { $_.Trim() -ne '' } | Select-Object -First 1)
        if (-not $dataLine) {
            throw "[$Triple/$($p.Name)] failed to parse llvm-size output for $elf"
        }
        $cols = $dataLine.Trim() -split '\s+'
        $rows.Add([pscustomobject]@{
            Target   = $Triple
            Profile  = $p.Name
            Features = $p.FeaturesLabel
            Text     = [int]$cols[0]
            Data     = [int]$cols[1]
            Bss      = [int]$cols[2]
            Total    = [int]$cols[3]
        })
    }

    return $rows
}

$root = Split-Path $PSScriptRoot -Parent
Push-Location $root
try {
    $ffi = 'crates/devicenet-ffi'
    $out = 'target/ffi-check'
    New-Item -ItemType Directory -Force -Path $out | Out-Null

    if (Get-Command cbindgen -ErrorAction SilentlyContinue) {
        Invoke-Checked pwsh @('-File', 'scripts/gen-headers.ps1', '-Check')
    }

    # Strict standalone and combined C99 / C11 / C++17 header probes.
    $probeInputs = @(
        @{ Name = 'cip_only'; Header = 'devicenet_cip.h'; Defines = @() },
        @{ Name = 'semi_only'; Header = 'devicenet_semiconductor.h'; Defines = @() },
        @{ Name = 'mfc_only'; Header = 'devicenet_mfc.h'; Defines = @() },
        @{ Name = 'emfc_only'; Header = 'devicenet_emfc.h'; Defines = @() },
        @{ Name = 'dev_only'; Header = 'devicenet.h'; Defines = @() },
        @{ Name = 'dev_no_custom'; Header = 'devicenet.h'; Defines = @('-DDN_DISABLE_CUSTOM_OBJECTS') },
        @{ Name = 'dev_no_diag'; Header = 'devicenet.h'; Defines = @('-DDN_DISABLE_DIAGNOSTICS') },
        @{ Name = 'dev_minimal'; Header = 'devicenet.h'; Defines = @('-DDN_DISABLE_CUSTOM_OBJECTS', '-DDN_DISABLE_DIAGNOSTICS') },
        @{ Name = 'dev_mfc_emfc'; Header = 'devicenet.h'; Defines = @('-DDN_ENABLE_MFC', '-DDN_ENABLE_EMFC') },
        @{ Name = 'dev_all'; Header = 'devicenet.h'; Defines = @('-DDN_ENABLE_MFC', '-DDN_ENABLE_EMFC', '-DDN_ENABLE_HOST') },
        @{ Name = 'dev_mfc'; Header = 'devicenet.h'; Defines = @('-DDN_ENABLE_MFC') },
        @{ Name = 'dev_emfc'; Header = 'devicenet.h'; Defines = @('-DDN_ENABLE_EMFC') },
        @{ Name = 'dev_host_only'; Header = 'devicenet_host.h'; Defines = @('-DDN_HOST_ONLY') }
    )
    foreach ($probe in $probeInputs) {
        $cPath = "$out/probe_$($probe.Name).c"
        [IO.File]::WriteAllText((Join-Path $root $cPath), "#include `"$($probe.Header)`"`nint probe_fn(void) { return DN_CIP_CLASS_IDENTITY; }`n", [Text.UTF8Encoding]::new($false))
        foreach ($stdFlag in @('-std=c99', '-std=c11')) {
            Invoke-Checked clang (@($stdFlag, '-pedantic-errors', '-Wall', '-Wextra', '-Werror', '-fsyntax-only', "-I$ffi/include") + $probe.Defines + @($cPath))
        }
        if (Get-Command clang++ -ErrorAction SilentlyContinue) {
            Invoke-Checked clang++ (@('-x', 'c++', '-std=c++17', '-Wall', '-Wextra', '-Werror', '-fsyntax-only', "-I$ffi/include") + $probe.Defines + @($cPath))
        }
    }

    $cases = @('examples/scanner.c', 'examples/smoke.c', 'examples/group2_session.c',
               'examples/ucmm_session.c', 'tests/c/persistence.c',
               'tests/c/explicit_fragments.c', 'tests/c/product_identity.c',
               'tests/c/profile_int.c', 'tests/c/profile_real.c', 'tests/c/profile_isolation.c',
               'tests/c/predefined_io.c', 'tests/c/scanner_mesh.c', 'tests/c/scanner_ack.c',
               'tests/c/scanner_local.c', 'tests/c/session_fragments.c',
               'tests/c/cortex_m4_firmware.c', 'tests/c/switches_and_cal.c',
               'tests/c/standard_enums.c', 'tests/c/custom_objects.c')
    $common = @('-std=c11', '-Wall', '-Wextra', '-Werror', "-I$ffi/include",
                '-DDN_ENABLE_MFC', '-DDN_ENABLE_EMFC')
    $cargoArgs = @('rustc', '--locked', '-p', 'devicenet-ffi', '--release', '--all-features')
    $archiveArgs = @('--crate-type', 'staticlib', '--', '--cfg', 'devicenet_staticlib')
    Invoke-Checked cargo ($cargoArgs + $archiveArgs)
    foreach ($case in $cases) {
        $name = [IO.Path]::GetFileNameWithoutExtension($case)
        $exe = "$out/$name.exe"
        Invoke-Checked clang ($common + @('-fuse-ld=lld', "$ffi/$case",
                                         'target/release/devicenet_ffi.lib', '-o', $exe))
        Invoke-Checked (Resolve-Path $exe).Path @()
    }

    $trimSummary = [Collections.Generic.List[object]]::new()

    if ($CortexM0 -or $PackageSdk) {
        $triple = 'thumbv6m-none-eabi'
        Invoke-Checked cargo ($cargoArgs + @('--target', $triple) + $archiveArgs)
        foreach ($case in $cases) {
            $name = [IO.Path]::GetFileNameWithoutExtension($case)
            $obj = "$out/$name.o"
            $elf = "$out/$name.elf"
            Invoke-Checked clang ($common + @("--target=$triple", '-mcpu=cortex-m0', '-mthumb',
                            '-ffreestanding', '-fno-builtin', '-Os', '-c', "$ffi/$case", '-o', $obj))
            Invoke-Checked ld.lld @('--gc-sections', '--no-undefined', '--entry=main', $obj,
                                    "target/$triple/release/libdevicenet_ffi.a", '-o', $elf)
            $symbols = Invoke-Checked llvm-nm @('--defined-only', $elf)
            if ($symbols -match '__rust_(alloc|realloc|dealloc)|\s(malloc|calloc|realloc|free)$') {
                throw "$elf links a heap allocator"
            }
            Invoke-Checked llvm-size @($elf)
        }
        $m0Rows = Invoke-TrimmingMatrix -Root $root -Ffi $ffi -TrimRoot "$out/trim" `
            -Triple $triple -ClangArchFlags @('-mcpu=cortex-m0', '-mthumb') -ArchiveArgs $archiveArgs
        foreach ($r in $m0Rows) { $trimSummary.Add($r) }
        if ($PackageSdk) {
            Invoke-Checked cargo ($cargoArgs + @('--target', $triple) + $archiveArgs)
        }
    }

    if ($CortexM4 -or $CortexM0 -or $PackageSdk) {
        $m4Triple = 'thumbv7em-none-eabihf'
        $m4Out = "$out/cortex-m4"
        New-Item -ItemType Directory -Force -Path $m4Out | Out-Null
        Invoke-Checked cargo ($cargoArgs + @('--target', $m4Triple) + $archiveArgs)
        foreach ($m4Case in @('tests/c/cortex_m4_firmware.c', 'tests/c/switches_and_cal.c', 'tests/c/standard_enums.c', 'tests/c/custom_objects.c')) {
            $name = [IO.Path]::GetFileNameWithoutExtension($m4Case)
            $obj = "$m4Out/$name.o"
            $elf = "$m4Out/$name.elf"
            Invoke-Checked clang ($common + @("--target=$m4Triple", '-mcpu=cortex-m4', '-mthumb',
                            '-mfpu=fpv4-sp-d16', '-mfloat-abi=hard', '-fshort-enums',
                            '-ffreestanding', '-fno-builtin', '-Os', '-c', "$ffi/$m4Case", '-o', $obj))
            Invoke-Checked ld.lld @('--gc-sections', '--no-undefined', '--entry=main', $obj,
                                    "target/$m4Triple/release/libdevicenet_ffi.a", '-o', $elf)
            $symbols = Invoke-Checked llvm-nm @('--defined-only', $elf)
            if ($symbols -match '__rust_(alloc|realloc|dealloc)|\s(malloc|calloc|realloc|free)$') {
                throw "$elf links a heap allocator"
            }
            Invoke-Checked llvm-size @($elf)
        }
        $m4Rows = Invoke-TrimmingMatrix -Root $root -Ffi $ffi -TrimRoot "$out/trim" `
            -Triple $m4Triple `
            -ClangArchFlags @('-mcpu=cortex-m4', '-mthumb', '-mfpu=fpv4-sp-d16', '-mfloat-abi=hard', '-fshort-enums') `
            -ArchiveArgs $archiveArgs
        foreach ($r in $m4Rows) { $trimSummary.Add($r) }
        if ($PackageSdk) {
            Invoke-Checked cargo ($cargoArgs + @('--target', $m4Triple) + $archiveArgs)
        }
    }

    if ($trimSummary.Count -gt 0) {
        Write-Output ''
        Write-Output '=== Link-Time Trimming Verification Matrix (llvm-size, bytes) ==='
        $trimSummary | Format-Table -AutoSize Target, Profile, Text, Data, Bss, Total, Features | Out-String -Width 200 | Write-Output
    }

    if ($CortexM0 -or $PackageSdk) {
        # Keep the CI input separate from the human-readable table. Only the
        # current build's fixtures may count towards the emulation checks.
        $images = foreach ($case in $cases) {
            [IO.Path]::GetFileNameWithoutExtension($case) + '.elf'
        }
        @{ images = @($images); sizes = $trimSummary } |
            ConvertTo-Json -Depth 4 |
            Set-Content -LiteralPath "$out/artifacts.json" -Encoding utf8NoBOM
    }

    if ($PackageSdk) {
        $metadata = (Invoke-Checked cargo @('metadata','--no-deps','--format-version','1','--locked')) | ConvertFrom-Json
        $version = ($metadata.packages | Where-Object name -eq 'devicenet-ffi').version
        $package = "target/devicenet-$version-c-sdk"
        $winLib = "$package/lib/x86_64-pc-windows-msvc"
        $m0Lib = "$package/lib/thumbv6m-none-eabi"
        $m4Lib = "$package/lib/thumbv7em-none-eabihf"
        New-Item -ItemType Directory -Force -Path "$package/include","$package/examples",$winLib,$m0Lib,$m4Lib | Out-Null
        Copy-Item -Path "$ffi/include/*.h" -Destination "$package/include" -Force
        Copy-Item -Path "$ffi/examples/*.c" -Destination "$package/examples" -Force
        foreach ($example in @('profile_int.c', 'profile_real.c', 'switches_and_cal.c', 'predefined_io.c', 'scanner_mesh.c', 'product_identity.c', 'custom_objects.c')) {
            Copy-Item -LiteralPath "$ffi/tests/c/$example" -Destination "$package/examples" -Force
        }
        Copy-Item -LiteralPath 'target/release/devicenet_ffi.lib' -Destination $winLib -Force
        Copy-Item -LiteralPath 'target/thumbv6m-none-eabi/release/libdevicenet_ffi.a' -Destination $m0Lib -Force
        Copy-Item -LiteralPath 'target/thumbv7em-none-eabihf/release/libdevicenet_ffi.a' -Destination $m4Lib -Force
        Copy-Item -LiteralPath 'README.md' -Destination "$package/README.md" -Force
        Compress-Archive -Path "$package/*" -DestinationPath "$package.zip" -Force
        Write-Output (Resolve-Path "$package.zip").Path
    }
} finally {
    Pop-Location
}
