#ifndef DEVICENET_PROFILES_H
#define DEVICENET_PROFILES_H

#include "devicenet.h"

#if !defined(DN_HOST_ONLY) && (defined(DN_ENABLE_MFC) || defined(DN_ENABLE_EMFC))

#include "devicenet_semiconductor.h"
#ifdef DN_ENABLE_MFC
#include "devicenet_mfc.h"
#endif
#ifdef DN_ENABLE_EMFC
#include "devicenet_emfc.h"
#endif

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

/* EMFC ExceptionDetail reserved bit masks (CIP Vol. 1 Table 6-39.10). */
enum {
    DN_EMFC_EXC_COMMON_RESERVED_0 = 0xA0u,
    DN_EMFC_EXC_COMMON_RESERVED_1 = 0x82u,
    DN_EMFC_EXC_DEVICE_RESERVED_0 = 0xC0u,
    DN_EMFC_EXC_DEVICE_RESERVED_1 = 0xC0u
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
 * - BYTES: len (<=64) + bytes[0..len]
 *   For 0x34/0/0x4B (GasCalibration Get_All_Instances), wire layout is:
 *   [count: u16 LE] + N * [inst: u16 LE, gas_std: u16 LE, valid_sensor: u16 LE]
 *   (up to 10 slots / 62 bytes inside the 64-byte buffer).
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

/* S-Analog Sensor (0x31) Zero_Adjust (0x4B) / Gain_Adjust (0x4C) hook types. */
enum {
    DN_CAL_ZERO_ADJUST = 0,
    DN_CAL_GAIN_ADJUST = 1
};

enum {
    DN_CAL_TARGET_NONE = 0,
    DN_CAL_TARGET_INT = 1,
    DN_CAL_TARGET_REAL = 2
};

typedef struct {
    uint16_t instance_id;
    uint8_t command;     /* DN_CAL_ZERO_ADJUST / DN_CAL_GAIN_ADJUST */
    uint8_t target_kind; /* DN_CAL_TARGET_NONE / DN_CAL_TARGET_INT / DN_CAL_TARGET_REAL */
    int16_t int_val;
    uint16_t reserved;
    float real_val;
} dn_sensor_calibration_t;

typedef uint8_t (*dn_sensor_calibration_fn)(void *ctx, const dn_sensor_calibration_t *cmd);

int32_t dn_device_set_sensor_calibration_callback(dn_device_storage_t *storage,
                                                  dn_sensor_calibration_fn cb,
                                                  void *ctx);

/* Vendor-specific Assembly (0x04, instances 100..=199) hook types. */
#define DN_MAX_VENDOR_ASSEMBLIES 8u

typedef struct {
    uint16_t instance;
    uint8_t is_output;
    uint8_t byte_len;
} dn_vendor_assembly_spec_t;

typedef uint8_t (*dn_read_vendor_assembly_fn)(void *ctx, uint16_t instance,
                                             uint8_t *out, size_t cap,
                                             size_t *out_len);
typedef uint8_t (*dn_write_vendor_assembly_fn)(void *ctx, uint16_t instance,
                                              const uint8_t *data, size_t len);

int32_t dn_device_set_vendor_assemblies(dn_device_storage_t *storage,
                                        const dn_vendor_assembly_spec_t *specs,
                                        size_t spec_count,
                                        dn_read_vendor_assembly_fn read_cb,
                                        dn_write_vendor_assembly_fn write_cb,
                                        void *ctx);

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
