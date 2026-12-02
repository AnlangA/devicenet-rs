#ifndef DEVICENET_HOST_H
#define DEVICENET_HOST_H

#include "devicenet.h"

#ifdef __cplusplus
extern "C" {
#endif

/* ---- Host Ping (Node Ping inventory) ---- */
#define DN_HOST_CAPACITY 8u
#define DN_HOST_STORAGE_BYTES 512u

enum {
    DN_HOST_DUPLICATE = -16,
    DN_HOST_FULL = -17,
    DN_HOST_UNKNOWN = -18
};

typedef struct {
    DN_ALIGNAS(8) uint8_t bytes[DN_HOST_STORAGE_BYTES];
} dn_host_storage_t;

enum {
    DN_HOST_QUEUED = 0,
    DN_HOST_SENDING = 1,
    DN_HOST_WAITING = 2,
    DN_HOST_UCMM_RESPONDED = 3,
    DN_HOST_NO_RESPONSE = 4
};

int32_t dn_host_init(dn_host_storage_t *host, size_t storage_bytes,
                     uint32_t abi_version, uint8_t mac_id);
int32_t dn_host_deinit(dn_host_storage_t *host);
int32_t dn_host_set_link_online(dn_host_storage_t *host, uint8_t online);
int32_t dn_host_add(dn_host_storage_t *host, uint8_t mac_id);
int32_t dn_host_remove(dn_host_storage_t *host, uint8_t mac_id);
int32_t dn_host_rescan(dn_host_storage_t *host, uint8_t mac_id);
int32_t dn_host_status(dn_host_storage_t *host, uint8_t mac_id, uint8_t *status);
int32_t dn_host_on_time(dn_host_storage_t *host, uint64_t now_ms);
int32_t dn_host_next_deadline(dn_host_storage_t *host, uint64_t *out_ms);
int32_t dn_host_on_frame(dn_host_storage_t *host, const dn_can_frame_t *frame);
int32_t dn_host_pending_tx(dn_host_storage_t *host, dn_can_frame_t *out);
int32_t dn_host_tx_result(dn_host_storage_t *host, uint8_t sent);

/* ---- Client / Session / Scanner Protocol Error Codes (-32..-44) ---- */
enum {
    DN_GROUP2_UCMM_CAPABLE = -32,
    DN_GROUP2_OPEN_REJECTED = -33,
    DN_GROUP2_UNEXPECTED_RESPONSE = -34,
    DN_GROUP2_CLOSE_UNCONFIRMED = -35,
    DN_TIMEOUT = -36,
    DN_UNSUPPORTED_FORMAT = -37,
    DN_FRAGMENTED_RESPONSE = -38,
    DN_MALFORMED_RESPONSE = -39,
    DN_REMOTE_ERROR = -40,
    DN_POLL_NOT_CONFIGURED = -41,
    DN_LINK_LOST = -42,
    DN_TOO_LARGE = -43,
    DN_COMPETING_CONTROLLER = -44
};

#define DN_GROUP2_TIMEOUT DN_TIMEOUT
#define DN_GROUP2_UNSUPPORTED_FORMAT DN_UNSUPPORTED_FORMAT
#define DN_GROUP2_FRAGMENTED_RESPONSE DN_FRAGMENTED_RESPONSE
#define DN_GROUP2_MALFORMED_RESPONSE DN_MALFORMED_RESPONSE
#define DN_GROUP2_REMOTE_ERROR DN_REMOTE_ERROR
#define DN_GROUP2_POLL_NOT_CONFIGURED DN_POLL_NOT_CONFIGURED
#define DN_GROUP2_LINK_LOST DN_LINK_LOST
#define DN_GROUP2_TOO_LARGE DN_TOO_LARGE
#define DN_GROUP2_COMPETING_CONTROLLER DN_COMPETING_CONTROLLER

#define DN_UCMM_TIMEOUT DN_TIMEOUT
#define DN_UCMM_UNSUPPORTED_FORMAT DN_UNSUPPORTED_FORMAT
#define DN_UCMM_FRAGMENTED_RESPONSE DN_FRAGMENTED_RESPONSE
#define DN_UCMM_MALFORMED_RESPONSE DN_MALFORMED_RESPONSE
#define DN_UCMM_REMOTE_ERROR DN_REMOTE_ERROR
#define DN_UCMM_LINK_LOST DN_LINK_LOST
#define DN_UCMM_TOO_LARGE DN_TOO_LARGE

/* ---- Standalone Group 2 Only & UCMM Client Sessions ---- */
#define DN_SESSION_EXPLICIT_CAP 64u
#define DN_SESSION_IO_CAP 16u
#define DN_GROUP2_STORAGE_BYTES 512u
#define DN_UCMM_STORAGE_BYTES 512u

typedef struct {
    DN_ALIGNAS(8) uint8_t bytes[DN_GROUP2_STORAGE_BYTES];
} dn_group2_storage_t;

typedef struct {
    DN_ALIGNAS(8) uint8_t bytes[DN_UCMM_STORAGE_BYTES];
} dn_ucmm_storage_t;

enum {
    DN_GROUP2_ADMITTING = 0,
    DN_GROUP2_ALLOCATING = 1,
    DN_GROUP2_CONFIGURING_POLL = 2,
    DN_GROUP2_READY = 3,
    DN_GROUP2_UNCERTAIN = 4,
    DN_GROUP2_CLOSED = 5
};

enum {
    DN_UCMM_OPENING = 0,
    DN_UCMM_OPEN = 1,
    DN_UCMM_CLOSING = 2,
    DN_UCMM_UNCERTAIN = 3,
    DN_UCMM_CLOSED = 4
};

typedef struct {
    int32_t status;               /* DN_OK or a DN_* error. */
    uint16_t length;              /* Payload bytes written (or required on DN_TOO_SMALL). */
    uint16_t connection_instance; /* Connection instance (1 for Group 2, dynamic instance for UCMM). */
    uint8_t service;              /* Reply service code (e.g. 0x8E, 0xCB, 0xCC, or 0 for Poll). */
    uint8_t general;              /* CIP general status on OPEN_REJECTED or REMOTE_ERROR. */
    uint8_t additional;           /* CIP additional status on OPEN_REJECTED or REMOTE_ERROR. */
} dn_group2_result_t;

typedef dn_group2_result_t dn_ucmm_result_t;

int32_t dn_group2_init(dn_group2_storage_t *session, size_t storage_bytes,
                       uint32_t abi_version, uint8_t local, uint8_t remote);
int32_t dn_group2_deinit(dn_group2_storage_t *session);
int32_t dn_group2_state(dn_group2_storage_t *session, uint8_t *state);
int32_t dn_group2_on_time(dn_group2_storage_t *session, uint64_t now_ms);
int32_t dn_group2_next_deadline(dn_group2_storage_t *session, uint64_t *out_ms);
int32_t dn_group2_on_frame(dn_group2_storage_t *session, const dn_can_frame_t *frame);
int32_t dn_group2_pending_tx(dn_group2_storage_t *session, dn_can_frame_t *out);
int32_t dn_group2_tx_result(dn_group2_storage_t *session, uint8_t sent);
int32_t dn_group2_link_lost(dn_group2_storage_t *session);

/* Explicit requests up to DN_SESSION_EXPLICIT_CAP bytes (including service+path). */
int32_t dn_group2_explicit(dn_group2_storage_t *session, const dn_request_t *request,
                           const uint8_t *data, uint16_t len);
int32_t dn_group2_configure_poll(dn_group2_storage_t *session, uint16_t expected_packet_rate_ms);
int32_t dn_group2_set_poll_sizes(dn_group2_storage_t *session,
                                 uint16_t input_size, uint16_t output_size);
int32_t dn_group2_poll(dn_group2_storage_t *session, const uint8_t *data, uint16_t len);
int32_t dn_group2_release(dn_group2_storage_t *session);
int32_t dn_group2_peek_result_len(dn_group2_storage_t *session, uint16_t *out_len);
/*
 * Returns DN_EMPTY when no result is ready; DN_OK when a result is consumed
 * into *out (and data[0..out->length] for successful replies); or DN_TOO_SMALL
 * with out->length set to the required size without consuming the result.
 */
int32_t dn_group2_take_result(dn_group2_storage_t *session, uint8_t *data,
                              uint16_t capacity, dn_group2_result_t *out);

/* UCMM Open group_select uses wire values 0 (Group 1), 1 (Group 2), or 3 (Group 3).
 * Supply source_id=0 for Group 2; the responder allocates both identifiers. */
int32_t dn_ucmm_init(dn_ucmm_storage_t *session, size_t storage_bytes,
                     uint32_t abi_version, uint8_t local, uint8_t remote,
                     uint8_t source_message_id);
int32_t dn_ucmm_init_group(dn_ucmm_storage_t *session, size_t storage_bytes,
                           uint32_t abi_version, uint8_t local, uint8_t remote,
                           uint8_t group_select, uint8_t source_id);
int32_t dn_ucmm_deinit(dn_ucmm_storage_t *session);
int32_t dn_ucmm_state(dn_ucmm_storage_t *session, uint8_t *state);
int32_t dn_ucmm_instance(dn_ucmm_storage_t *session, uint16_t *instance);
int32_t dn_ucmm_on_time(dn_ucmm_storage_t *session, uint64_t now_ms);
int32_t dn_ucmm_next_deadline(dn_ucmm_storage_t *session, uint64_t *out_ms);
int32_t dn_ucmm_on_frame(dn_ucmm_storage_t *session, const dn_can_frame_t *frame);
int32_t dn_ucmm_pending_tx(dn_ucmm_storage_t *session, dn_can_frame_t *out);
int32_t dn_ucmm_tx_result(dn_ucmm_storage_t *session, uint8_t sent);
int32_t dn_ucmm_link_lost(dn_ucmm_storage_t *session);
int32_t dn_ucmm_explicit(dn_ucmm_storage_t *session, const dn_request_t *request,
                         const uint8_t *data, uint16_t len);
int32_t dn_ucmm_close(dn_ucmm_storage_t *session);
int32_t dn_ucmm_peek_result_len(dn_ucmm_storage_t *session, uint16_t *out_len);
int32_t dn_ucmm_take_result(dn_ucmm_storage_t *session, uint8_t *data,
                            uint16_t capacity, dn_ucmm_result_t *out);

/* ---- Multi-Peer Scheduled Scanner & Group 2 Proxy ---- */
#define DN_SCANNER_PEERS 4u
#define DN_SCANNER_CHANNELS 8u
#define DN_SCANNER_EXPLICIT_BYTES 128u
#define DN_SCANNER_IO_BYTES 32u
#define DN_SCANNER_ACK_BYTES 16u
#define DN_SCANNER_TOOLS 2u
#define DN_SCANNER_STORAGE_BYTES 10240u

typedef struct {
    DN_ALIGNAS(8) uint8_t bytes[DN_SCANNER_STORAGE_BYTES];
} dn_scanner_storage_t;

enum {
    DN_IO_POLL = 2,
    DN_IO_BIT_STROBE = 4,
    DN_IO_MULTICAST_POLL = 8,
    DN_IO_COS = 16,
    DN_IO_CYCLIC = 32
};

enum {
    DN_IO_ACKNOWLEDGED = 1,
    DN_IO_PRODUCE = 2
};

enum {
    DN_PEER_OFFLINE = 0,
    DN_PEER_DISCOVERING = 1,
    DN_PEER_ALLOCATING = 2,
    DN_PEER_CONFIGURING = 3,
    DN_PEER_GROUP2_ONLINE = 4,
    DN_PEER_UCMM_ONLINE = 5,
    DN_PEER_RECOVERING = 6,
    DN_PEER_REMOVING = 7
};

enum {
    DN_IO_ACTIVE = 0,
    DN_IO_SUSPENDED = 1,
    DN_IO_INPUT_TIMEOUT = 2,
    DN_IO_RESPONSE_TIMEOUT = 3
};

#define DN_SCANNER_TOO_SMALL DN_TOO_SMALL
#define DN_SCANNER_CONFLICT DN_CONFLICT

typedef struct {
    uint32_t interval_ms, inhibit_ms, reply_timeout_ms, input_watchdog_ms;
    uint16_t input_size, output_size;
    uint8_t remote, mode, flags, multicast_group, ack_retries;
} dn_io_config_t;

typedef struct {
    uint16_t length;
    uint8_t general, additional;
} dn_scanner_result_t;

typedef struct {
    uint32_t serial_number;
    uint16_t vendor_id, device_type, product_code;
    uint8_t major_revision, minor_revision;
} dn_scanner_identity_t;

int32_t dn_scanner_set_identity(dn_scanner_storage_t *scanner,
                                const dn_scanner_identity_t *identity,
                                const uint8_t *name, uint8_t name_len);
int32_t dn_scanner_init(dn_scanner_storage_t *scanner, size_t bytes,
                        uint32_t abi, uint8_t local);
int32_t dn_scanner_start_network(dn_scanner_storage_t *scanner,
                                 uint16_t vendor_id, uint32_t serial);
int32_t dn_scanner_network_state(dn_scanner_storage_t *scanner, uint8_t *state);
int32_t dn_scanner_bus_off(dn_scanner_storage_t *scanner);
int32_t dn_scanner_reset_network(dn_scanner_storage_t *scanner);
int32_t dn_scanner_deinit(dn_scanner_storage_t *scanner);
int32_t dn_scanner_link(dn_scanner_storage_t *scanner, uint8_t online);
int32_t dn_scanner_add(dn_scanner_storage_t *scanner, uint8_t remote,
                       uint32_t retry_ms, uint16_t heartbeat_ms);
int32_t dn_scanner_remove(dn_scanner_storage_t *scanner, uint8_t remote);
int32_t dn_scanner_status(dn_scanner_storage_t *scanner, uint8_t remote, uint8_t *out);
int32_t dn_scanner_configure_io(dn_scanner_storage_t *scanner, const dn_io_config_t *config);
int32_t dn_scanner_write_output(dn_scanner_storage_t *scanner, uint8_t remote, uint8_t mode,
                                const uint8_t *data, uint16_t len);
int32_t dn_scanner_configure_ack(dn_scanner_storage_t *scanner, uint8_t remote, uint8_t mode,
                                 uint16_t produced, uint16_t consumed);
int32_t dn_scanner_write_ack(dn_scanner_storage_t *scanner, uint8_t remote, uint8_t mode,
                             const uint8_t *data, uint16_t len);
int32_t dn_scanner_read_ack(dn_scanner_storage_t *scanner, uint8_t remote, uint8_t mode,
                            uint8_t *data, uint16_t capacity, uint16_t *written);
int32_t dn_scanner_read_input(dn_scanner_storage_t *scanner, uint8_t remote, uint8_t mode,
                              uint8_t *data, uint16_t capacity, uint16_t *written);
int32_t dn_scanner_io_status(dn_scanner_storage_t *scanner, uint8_t remote,
                             uint8_t mode, uint8_t *out);
int32_t dn_scanner_last_error(dn_scanner_storage_t *scanner, uint8_t remote,
                              dn_scanner_result_t *result);
int32_t dn_scanner_explicit(dn_scanner_storage_t *scanner, uint8_t remote,
                            const dn_request_t *request, const uint8_t *data, uint16_t len);
int32_t dn_scanner_peek_response_len(dn_scanner_storage_t *scanner, uint8_t remote,
                                     uint16_t *out_len);
int32_t dn_scanner_take_response(dn_scanner_storage_t *scanner, uint8_t remote,
                                 uint8_t *data, uint16_t capacity,
                                 dn_scanner_result_t *result);
int32_t dn_scanner_on_frame(dn_scanner_storage_t *scanner, const dn_can_frame_t *frame);
int32_t dn_scanner_on_time(dn_scanner_storage_t *scanner, uint64_t now_ms);
int32_t dn_scanner_pending_tx(dn_scanner_storage_t *scanner, dn_can_frame_t *out);
int32_t dn_scanner_tx_result(dn_scanner_storage_t *scanner, uint8_t sent);
int32_t dn_scanner_pending_transmission(dn_scanner_storage_t *scanner,
                                        dn_can_frame_t *out, uint32_t *token);
int32_t dn_scanner_complete_transmission(dn_scanner_storage_t *scanner,
                                         uint32_t token, uint8_t sent);
int32_t dn_scanner_next_deadline(dn_scanner_storage_t *scanner, uint64_t *deadline);

#define dn_scanner_pending_tx_tagged dn_scanner_pending_transmission
#define dn_scanner_tx_complete dn_scanner_complete_transmission

#ifdef __cplusplus
}
#endif

#endif /* DEVICENET_HOST_H */
