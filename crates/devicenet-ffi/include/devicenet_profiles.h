#ifndef DEVICENET_PROFILES_H
#define DEVICENET_PROFILES_H

#include "devicenet.h"

#if !defined(DN_HOST_ONLY) && (defined(DN_ENABLE_MFC) || defined(DN_ENABLE_EMFC))

#ifdef __cplusplus
extern "C" {
#endif

enum {
    DN_APP_OK = 0,
    DN_APP_UNAVAILABLE = 1,
    DN_APP_INVALID_VALUE = 2
};
#define DN_APP_CIP_STATUS(code) ((uint8_t)(0x80u | (uint8_t)(code)))

enum {
    DN_OUTPUT_SETPOINT = 1,
    DN_OUTPUT_OVERRIDE = 2,
    DN_OUTPUT_VALVE = 4
};

enum {
    DN_OVERRIDE_NORMAL = 0,
    DN_OVERRIDE_ZERO = 1,
    DN_OVERRIDE_CLOSED = 1,
    DN_OVERRIDE_MAXIMUM = 2,
    DN_OVERRIDE_OPEN = 2,
    DN_OVERRIDE_HOLD = 3,
    DN_OVERRIDE_SAFE_STATE = 4,
    DN_OVERRIDE_SAFE = 4
};

enum {
    DN_STANDARD_BOOL = 1,
    DN_STANDARD_USINT = 2,
    DN_STANDARD_UINT = 3,
    DN_STANDARD_TEXT = 4,
    DN_STANDARD_EXCEPTION_DETAIL = 5,
    DN_STANDARD_UDINT = 6,
    DN_STANDARD_INT = 7,
    DN_STANDARD_DINT = 8,
    DN_STANDARD_REAL = 9,
    DN_STANDARD_BYTES = 10
};

enum {
    DN_SUP_RESET = 0,
    DN_SUP_START = 1,
    DN_SUP_STOP = 2,
    DN_SUP_ABORT = 3,
    DN_SUP_RECOVER = 4,
    DN_SUP_DIAGNOSTICS = 5
};

enum {
    DN_SUP_SELF_TESTING = 1,
    DN_SUP_IDLE = 2,
    DN_SUP_SELF_TEST_EXCEPTION = 3,
    DN_SUP_EXECUTING = 4,
    DN_SUP_ABORTED = 5,
    DN_SUP_CRITICAL_FAULT = 6
};

typedef struct {
    uint16_t class_id;
    uint16_t instance_id;
    uint16_t attribute_id;
} dn_standard_key_t;

/*
 * Standard attribute value exchanged with read_standard / write_standard.
 * - BOOL/USINT/UINT: number
 * - INT/DINT: signed_val
 * - UDINT: unsigned_val
 * - REAL: real_val
 * - TEXT: len (<=64) + bytes[0..len]
 * - EXCEPTION_DETAIL: len=5, bytes[0..2]=common, bytes[2..4]=device, bytes[4]=manufacturer
 * - BYTES: len (<=32) + bytes[0..len]
 */
typedef struct {
    uint8_t kind;
    uint8_t len;
    uint16_t number;
    int32_t signed_val;
    uint32_t unsigned_val;
    float real_val;
    uint8_t bytes[64];
} dn_standard_value_t;

typedef struct {
    uint8_t fields;
    uint8_t override_mode;
    int16_t setpoint;
    int16_t valve;
} dn_int_output_update_t;

typedef struct {
    uint8_t fields;
    uint8_t override_mode;
    float setpoint;
    float valve;
} dn_real_output_update_t;

typedef struct {
    uint8_t status;
    uint8_t override_mode;
    int16_t flow;
    int16_t setpoint;
    int16_t valve;
} dn_mfc_int_inputs_t;

typedef struct {
    uint8_t status;
    uint8_t override_mode;
    float flow;
    float setpoint;
    float valve;
} dn_mfc_real_inputs_t;

#ifdef DN_ENABLE_MFC
/* Callback struct is validated (callbacks_bytes == sizeof(*callbacks)) and
 * copied by value into device storage at dn_mfc_init. Optional pointers may
 * be NULL; both read_real_inputs and apply_real_outputs must be non-NULL to
 * enable REAL (0xCA) assemblies, or both NULL to disable REAL. */
typedef struct {
    void *ctx;
    uint8_t (*read_int_inputs)(void *ctx, dn_mfc_int_inputs_t *out);
    uint8_t (*apply_int_outputs)(void *ctx, const dn_int_output_update_t *update);
    uint8_t (*read_real_inputs)(void *ctx, dn_mfc_real_inputs_t *out);
    uint8_t (*apply_real_outputs)(void *ctx, const dn_real_output_update_t *update);
    uint8_t (*read_standard)(void *ctx, dn_standard_key_t key, dn_standard_value_t *value);
    uint8_t (*write_standard)(void *ctx, dn_standard_key_t key, const dn_standard_value_t *value);
    uint8_t (*supervisor_state)(void *ctx, uint8_t *state);
    uint8_t (*supervisor_command)(void *ctx, uint8_t command, uint8_t test_id, uint8_t next_state);
    void (*supervisor_io_state)(void *ctx, uint8_t next_state);
    uint16_t (*identity_status)(void *ctx);
    void (*reset_application)(void *ctx, uint8_t reset_type);
    uint8_t supports_actuator;
    uint8_t supports_gas_calibration;
} dn_mfc_callbacks_t;

int32_t dn_mfc_init(dn_device_storage_t *storage, size_t storage_bytes,
                    const dn_device_config_t *config,
                    const dn_mfc_callbacks_t *callbacks, size_t callbacks_bytes);
#endif /* DN_ENABLE_MFC */

#ifdef DN_ENABLE_EMFC
typedef struct {
    dn_mfc_int_inputs_t base;
    int16_t pressure;
    int16_t temperature;
} dn_emfc_int_inputs_t;

typedef struct {
    dn_mfc_real_inputs_t base;
    float pressure;
    float temperature;
} dn_emfc_real_inputs_t;

typedef struct {
    void *ctx;
    uint8_t (*read_int_inputs)(void *ctx, dn_emfc_int_inputs_t *out);
    uint8_t (*apply_int_outputs)(void *ctx, const dn_int_output_update_t *update);
    uint8_t (*read_real_inputs)(void *ctx, dn_emfc_real_inputs_t *out);
    uint8_t (*apply_real_outputs)(void *ctx, const dn_real_output_update_t *update);
    uint8_t (*read_standard)(void *ctx, dn_standard_key_t key, dn_standard_value_t *value);
    uint8_t (*write_standard)(void *ctx, dn_standard_key_t key, const dn_standard_value_t *value);
    uint8_t (*supervisor_state)(void *ctx, uint8_t *state);
    uint8_t (*supervisor_command)(void *ctx, uint8_t command, uint8_t test_id, uint8_t next_state);
    void (*supervisor_io_state)(void *ctx, uint8_t next_state);
    uint16_t (*identity_status)(void *ctx);
    void (*reset_application)(void *ctx, uint8_t reset_type);
    uint8_t supports_actuator;
    uint8_t supports_gas_calibration;
} dn_emfc_callbacks_t;

int32_t dn_emfc_init(dn_device_storage_t *storage, size_t storage_bytes,
                     const dn_device_config_t *config,
                     const dn_emfc_callbacks_t *callbacks, size_t callbacks_bytes);
#endif /* DN_ENABLE_EMFC */

#ifdef __cplusplus
}
#endif

#endif /* !DN_HOST_ONLY && (DN_ENABLE_MFC || DN_ENABLE_EMFC) */

#endif /* DEVICENET_PROFILES_H */
