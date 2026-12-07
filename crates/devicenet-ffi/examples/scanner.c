/* Drive one scanner probe without I/O or an allocator. Replace the two CAN
 * frame handoffs with driver submission/completion and reception on hardware. */
#include "devicenet_host.h"

static dn_host_storage_t host = DN_STORAGE_INIT;

int main(void) {
    dn_can_frame_t tx;
    dn_can_frame_t reply = {0x742, 4, {1, 0x94, 0x20, 1}};
    dn_tx_token_t token = 0;
    uint64_t deadline;
    uint8_t state;

    if (dn_host_init(&host, sizeof(host), 1) != DN_OK ||
        dn_host_add(&host, 2) != DN_OK ||
        dn_host_add(&host, 2) != DN_HOST_DUPLICATE)
        return 1;

    /* The link adapter reports that local address 1 is admitted on the bus. */
    if (dn_host_pending_tx(&host, &tx, &token) != DN_EMPTY ||
        dn_host_set_link_online(&host, 1) != DN_OK ||
        dn_host_pending_tx(&host, &tx, &token) != DN_OK)
        return 2;
    if (tx.id != 0x781 || tx.len != 4 || tx.data[0] != 2 ||
        tx.data[1] != 0x4b || tx.data[2] != 0 || tx.data[3] != 0xf0)
        return 3;
    if (dn_host_on_time(&host, 100) != DN_OK ||
        dn_host_tx_complete(&host, token, 1) != DN_OK ||
        dn_host_next_deadline(&host, &deadline) != DN_OK || deadline <= 100)
        return 4;
    if (dn_host_on_frame(&host, &reply) != DN_OK ||
        dn_host_status(&host, 2, &state) != DN_OK || state != DN_HOST_UCMM_RESPONDED)
        return 5;

    if (dn_host_remove(&host, 2) != DN_OK || dn_host_deinit(&host) != DN_OK)
        return 6;
    return 0;
}
