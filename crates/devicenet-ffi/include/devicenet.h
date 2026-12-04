#ifndef DEVICENET_H
#define DEVICENET_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include "devicenet_cip.h"

#ifdef __cplusplus
#define DN_ALIGNAS(n) alignas(n)
extern "C" {
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
#define DN_ALIGNAS(n) _Alignas(n)
#elif defined(__GNUC__) || defined(__clang__)
#define DN_ALIGNAS(n) __attribute__((aligned(n)))
#elif defined(_MSC_VER)
#define DN_ALIGNAS(n) __declspec(align(n))
#else
#define DN_ALIGNAS(n) _Alignas(n)
#endif

#define DN_STORAGE_INIT {0}

typedef int32_t dn_status_t;

enum {
    DN_OK = 0,
    DN_EMPTY = -1,     /* No pending frame, deadline, or result. */
    DN_INVALID = -2,   /* Invalid argument, size, pointer, or alignment. */
    DN_STATE = -3,     /* Incorrect storage lifecycle or precondition. */
    DN_BUSY = -4,      /* Retry later; input was not consumed. */
    DN_TOO_SMALL = -5, /* Output buffer too small; pending result preserved. */
    DN_CONFLICT = -6   /* Resource or channel configuration conflict. */
};

typedef struct {
    uint16_t id;
    uint8_t len;
    uint8_t data[8]; /* Receivers need initialize only the first len bytes. */
} dn_can_frame_t;

typedef struct {
    uint16_t class_id;
    uint16_t instance_id;
    uint16_t attribute_id;
    uint8_t service;
    uint8_t has_attribute; /* 0 or 1 */
} dn_request_t;

typedef uint8_t dn_net_state_t;
enum {
    DN_NET_AWAITING_IDENTITY = 0,
    DN_NET_CHECKING = 1,
    DN_NET_ONLINE = 2,
    DN_NET_FAULT = 3
};

/* Aggregated Module/Network status indicator inputs (Vol. 3 Ed. 1.16 Ch. 9). */
typedef struct {
    dn_net_state_t net_state;
    bool has_established_conn;
    bool has_io_timed_out;
    bool mod_minor_recoverable;
    bool mod_major_recoverable;
    bool mod_unrecoverable;
    bool mac_switch_mismatch;
    bool baud_switch_mismatch;
} dn_indicator_status_t;

typedef uint8_t dn_baud_rate_t;
enum {
    DN_BAUD_125K = 0,
    DN_BAUD_250K = 1,
    DN_BAUD_500K = 2
};

typedef uint8_t dn_reset_type_t;
enum {
    DN_RESET_POWER_CYCLE = 0,
    DN_RESET_RESTORE_DEFAULTS = 1
};

/*
 * Returns a non-NULL pointer to a static NUL-terminated ASCII string describing
 * the compiled devicenet-rs stack version and enabled features, and its byte
 * length excluding the trailing NUL terminator (always equal to
 * strlen(dn_stack_version())).
 */
const char *dn_stack_version(void);
size_t dn_stack_version_len(void);

/*
 * Storage and pointer contract for all dn_*_storage_t types (dn_device_storage_t,
 * dn_host_storage_t, dn_group2_storage_t, dn_ucmm_storage_t, dn_scanner_storage_t):
 * Zero-initialize storage (DN_STORAGE_INIT) before first use and supply
 * sizeof(*storage) at init. Keep initialized storage at a fixed address and
 * serialize access, including ISR access. Retire pending driver completions
 * before deinit and reuse. All pointer arguments must be valid, aligned, and
 * disjoint for the duration of the call. Output byte buffers may be uninitialized
 * on entry; only the reported written/length bytes are initialized on success.
 * Calls and callbacks are synchronous without unwinding or longjmp through Rust.
 */

/* For a standalone host/scanner build (--no-default-features --features host),
 * define DN_HOST_ONLY before including devicenet.h (or include devicenet_host.h). */
#ifndef DN_HOST_ONLY

#define DN_EXPLICIT_CAPACITY 64u
#define DN_IO_CAPACITY 255u
#define DN_DEVICE_STORAGE_BYTES 4096u

typedef struct {
    DN_ALIGNAS(8) uint8_t bytes[DN_DEVICE_STORAGE_BYTES];
} dn_device_storage_t;

enum {
    DN_MODE_DEFAULT = 0,
    DN_MODE_GROUP2_ONLY = 1,
    DN_MODE_UCMM = 2
};

/* DeviceNet (0x03) MAC / Baud switch mode at power-up or reset (Vol. 3 Ed. 1.16 §5-4.2). */
enum {
    DN_SWITCH_DEFAULT = 0,  /* Locked to config.mac_id / config.baud_rate (no NV switch sync) */
    DN_SWITCH_HARDWARE = 1, /* Hardware switches: MAC 0..=63 / Baud 0..=2 lock & sync NV; MAC >=64 / Baud >=3 enter PGM Software mode */
    DN_SWITCH_SOFTWARE = 2  /* Software PGM mode: NV (3,1,1)/(3,1,2) or defaults; *_switch_value reported in 0x03/1/8..=9 */
};

typedef struct {
    uint8_t mac_switch_mode;   /* DN_SWITCH_DEFAULT..DN_SWITCH_SOFTWARE */
    uint8_t baud_switch_mode;  /* DN_SWITCH_DEFAULT..DN_SWITCH_SOFTWARE */
    uint8_t mac_switch_value;  /* Raw switch value (must be 0 when DN_SWITCH_DEFAULT) */
    uint8_t baud_switch_value; /* Raw switch value (must be 0 when DN_SWITCH_DEFAULT) */
} dn_switch_config_t;

typedef struct {
    uint32_t serial_number;
    uint16_t vendor_id;
    uint16_t product_code;
    uint16_t cos_sample_period_ms; /* 0 selects default 1 ms; use dn_device_set_cos_sample_period_ms(0) for notify-only. */
    uint8_t major_revision;
    uint8_t minor_revision;
    uint8_t mac_id;
    uint8_t baud_rate; /* dn_baud_rate_t: DN_BAUD_125K..DN_BAUD_500K */
    uint8_t mode;      /* DN_MODE_DEFAULT..DN_MODE_UCMM */
    dn_switch_config_t switches;
} dn_device_config_t;

/* DeviceNet Vol. 3 Ed. 1.16 Table 2-7.4. Each mask bit enables one
 * Message Body Format for a dynamic UCMM connection. */
enum {
    DN_UCMM_ENABLE_8_8 = 1u << 0,
    DN_UCMM_ENABLE_8_16 = 1u << 1,
    DN_UCMM_ENABLE_16_16 = 1u << 2,
    DN_UCMM_ENABLE_16_8 = 1u << 3
};

/* One connection bit from the DeviceNet Allocation Choice byte (Vol. 3 Table 3-5.2). */
typedef uint8_t dn_predefined_connection_t;
enum {
    DN_CONNECTION_EXPLICIT = 0x01,
    DN_CONNECTION_POLL = 0x02,
    DN_CONNECTION_BIT_STROBE = 0x04,
    DN_CONNECTION_MULTICAST_POLL = 0x08,
    DN_CONNECTION_COS = 0x10,
    DN_CONNECTION_CYCLIC = 0x20
};

typedef uint8_t dn_predefined_capability_t;
enum {
    DN_CAP_DISABLED = 0,    /* Cargo feature off for this ABI. */
    DN_CAP_RESERVED = 1,    /* Reserved ABI value. */
    DN_CAP_UNAVAILABLE = 2, /* Mode or Assembly configuration lacks this connection. */
    DN_CAP_ALLOCATABLE = 3  /* Connection supported, subject to normal allocation rules. */
};

typedef struct {
    void *context;
    uint16_t (*status)(void *context);                /* application bits 2, 8..11 */
    void (*reset)(void *context, uint8_t reset_type); /* DN_RESET_POWER_CYCLE / DN_RESET_RESTORE_DEFAULTS */
} dn_product_callbacks_t;

typedef struct {
    uint16_t class_id;
    uint16_t instance_id;
    uint16_t attribute_id;
} dn_nv_key_t;

enum {
    DN_NV_OK = 0,
    DN_NV_NOT_FOUND = 1,
    DN_NV_ERROR = 2
};

typedef struct {
    void *ctx;
    int32_t (*load)(void *ctx, dn_nv_key_t key, uint8_t *dest, size_t capacity, size_t *written);
    int32_t (*save)(void *ctx, dn_nv_key_t key, const uint8_t *data, size_t len);
    int32_t (*clear_all)(void *ctx); /* Optional; may be NULL. */
} dn_nv_callbacks_t;

/*
 * Device storage follows the shared dn_*_storage_t lifecycle, fixed-address,
 * serialization, and disjoint-pointer contract documented at the top of this
 * header. Callback structs are copied by value into the device slot; user
 * contexts must stay valid until dn_device_deinit.
 */
int32_t dn_device_init(dn_device_storage_t *storage, size_t storage_bytes,
                       const dn_device_config_t *config, uint16_t device_type);
int32_t dn_device_deinit(dn_device_storage_t *storage);

/* Bind once while NetworkState is AwaitingIdentity or Checking (before Online
 * and before any 0x03/1/3 access). Supply sizeof(*callbacks). In
 * DN_SWITCH_SOFTWARE mode, callbacks are also queried/saved for (3,1,1) (MAC)
 * and (3,1,2) (BaudRate); unstored keys must return DN_NV_NOT_FOUND. */
int32_t dn_device_bind_storage(dn_device_storage_t *device,
                               const dn_nv_callbacks_t *callbacks,
                               size_t callbacks_bytes);

/* Configure product name (1..=32 UTF-8 bytes) and optional Identity status/reset
 * callbacks on either generic or MFC/EMFC devices before Online. Pass
 * callbacks=NULL and callbacks_bytes=0 to set only the product name. */
int32_t dn_device_set_product_info(dn_device_storage_t *device,
                                   const uint8_t *name, size_t length,
                                   const dn_product_callbacks_t *callbacks,
                                   size_t callbacks_bytes);

/* Select UCMM short message body formats while no dynamic UCMM connection is open. */
int32_t dn_device_set_ucmm_body_formats(dn_device_storage_t *device, uint8_t mask);

/* Configure COS sampling period (0 = sample on dn_device_notify_cos_dirty or heartbeat). */
int32_t dn_device_set_cos_sample_period_ms(dn_device_storage_t *device, uint64_t period_ms);
int32_t dn_device_notify_cos_dirty(dn_device_storage_t *device);
int32_t dn_device_take_retry_limit_reached(dn_device_storage_t *device, uint8_t *out);

int32_t dn_device_predefined_capability(dn_device_storage_t *device,
                                        dn_predefined_connection_t choice,
                                        dn_predefined_capability_t *capability);
int32_t dn_device_select_predefined(dn_device_storage_t *device,
                                    dn_predefined_connection_t allocation_choice,
                                    uint16_t input_assembly, uint16_t output_assembly);
int32_t dn_device_select_ack(dn_device_storage_t *device,
                             uint16_t input_assembly, uint16_t output_assembly);

int32_t dn_device_network_state(dn_device_storage_t *storage, uint8_t *state);
dn_status_t dn_device_indicator_status(dn_device_storage_t *storage,
                                       dn_indicator_status_t *out);
int32_t dn_device_update_hardware_switches(dn_device_storage_t *storage,
                                           uint8_t mac_switch, uint8_t baud_switch);
int32_t dn_device_mac_id(dn_device_storage_t *storage, uint8_t *mac_id);
int32_t dn_device_baud_rate(dn_device_storage_t *storage, uint8_t *baud_rate);
int32_t dn_device_pending_baud_rate(dn_device_storage_t *storage, uint8_t *baud_rate);
int32_t dn_device_bus_off(dn_device_storage_t *storage);
int32_t dn_device_reset(dn_device_storage_t *storage, uint8_t reset_type);
int32_t dn_device_on_frame(dn_device_storage_t *storage, const dn_can_frame_t *frame);
int32_t dn_device_on_time(dn_device_storage_t *storage, uint64_t now_ms);
int32_t dn_device_next_deadline(dn_device_storage_t *storage, uint64_t *deadline_ms);
int32_t dn_device_pending_tx(dn_device_storage_t *device,
                             dn_can_frame_t *frame, uint32_t *token);
int32_t dn_device_tx_complete(dn_device_storage_t *device, uint32_t token, uint8_t sent);

int32_t dn_device_dispatch(dn_device_storage_t *storage, const dn_request_t *req,
                           const uint8_t *input, size_t input_len,
                           uint8_t *output, size_t output_capacity, size_t *written);

#endif /* DN_HOST_ONLY */

#ifdef __cplusplus
}
#endif

#if !defined(DN_HOST_ONLY) && (defined(DN_ENABLE_MFC) || defined(DN_ENABLE_EMFC))
#include "devicenet_profiles.h"
#endif

#if defined(DN_HOST_ONLY) || defined(DN_ENABLE_HOST)
#include "devicenet_host.h"
#endif

#endif /* DEVICENET_H */
