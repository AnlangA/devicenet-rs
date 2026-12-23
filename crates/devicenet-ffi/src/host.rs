//! C99/C11 adapter for `HostPing` (`Node Ping`), standalone sessions, and `Scanner`.

use crate::{
    DN_BUSY, DN_EMPTY, DN_INVALID, DN_OK, DN_STATE, DnCanFrame, DnStatus, DnTxToken, slot::FfiSlot,
    valid,
};
use core::fmt;
use devicenet_core::{MacId, Node, TxCompletion, TxOutcome, TxToken};
use devicenet_host::{HostPing, LinkState, ScanError, ScanState};

mod scanner;
mod session;

pub use scanner::{
    DN_IO_FLAG_ACKNOWLEDGED, DN_IO_FLAG_PRODUCE, DN_IO_STATE_ACTIVE, DN_IO_STATE_INPUT_TIMEOUT,
    DN_IO_STATE_RESPONSE_TIMEOUT, DN_IO_STATE_SUSPENDED, DN_PEER_ALLOCATING, DN_PEER_CONFIGURING,
    DN_PEER_DISCOVERING, DN_PEER_GROUP2_ONLINE, DN_PEER_OFFLINE, DN_PEER_RECOVERING,
    DN_PEER_REMOVING, DN_PEER_UCMM_ONLINE, DN_SCANNER_ACK_BYTES, DN_SCANNER_CHANNELS,
    DN_SCANNER_EXPLICIT_BYTES, DN_SCANNER_IO_BYTES, DN_SCANNER_PEERS, DN_SCANNER_STORAGE_BYTES,
    DN_SCANNER_STORAGE_WORDS, DN_SCANNER_TOOLS, DnIoConfig, DnIoState, DnPeerState,
    DnScannerIdentity, DnScannerResult, DnScannerStorage, dn_scanner_add, dn_scanner_bus_off,
    dn_scanner_configure_ack, dn_scanner_configure_io, dn_scanner_deinit, dn_scanner_epr_ms,
    dn_scanner_explicit, dn_scanner_init, dn_scanner_io_status, dn_scanner_last_error,
    dn_scanner_link, dn_scanner_network_state, dn_scanner_next_deadline, dn_scanner_on_frame,
    dn_scanner_on_time, dn_scanner_peek_response_len, dn_scanner_pending_tx, dn_scanner_read_ack,
    dn_scanner_read_input, dn_scanner_remove, dn_scanner_reset_network,
    dn_scanner_set_bit_strobe_idle, dn_scanner_set_identity, dn_scanner_start_network,
    dn_scanner_status, dn_scanner_take_reset, dn_scanner_take_response, dn_scanner_tx_complete,
    dn_scanner_write_ack, dn_scanner_write_bit_strobe, dn_scanner_write_output,
};
pub use session::{
    DN_GROUP2_ADMITTING, DN_GROUP2_ALLOCATING, DN_GROUP2_CLOSED, DN_GROUP2_CONFIGURING_POLL,
    DN_GROUP2_READY, DN_GROUP2_STORAGE_BYTES, DN_GROUP2_STORAGE_WORDS, DN_GROUP2_UNCERTAIN,
    DN_SESSION_EXPLICIT_CAP, DN_SESSION_IO_CAP, DN_UCMM_CLOSED, DN_UCMM_CLOSING, DN_UCMM_OPEN,
    DN_UCMM_OPENING, DN_UCMM_STORAGE_BYTES, DN_UCMM_STORAGE_WORDS, DN_UCMM_UNCERTAIN,
    DnGroup2State, DnGroup2Storage, DnSessionResult, DnUcmmState, DnUcmmStorage,
    dn_group2_configure_poll, dn_group2_deinit, dn_group2_explicit, dn_group2_init,
    dn_group2_link_lost, dn_group2_next_deadline, dn_group2_on_frame, dn_group2_on_time,
    dn_group2_peek_result_len, dn_group2_pending_tx, dn_group2_poll, dn_group2_release,
    dn_group2_set_poll_sizes, dn_group2_state, dn_group2_take_result, dn_group2_tx_complete,
    dn_ucmm_close, dn_ucmm_deinit, dn_ucmm_explicit, dn_ucmm_init, dn_ucmm_instance,
    dn_ucmm_link_lost, dn_ucmm_next_deadline, dn_ucmm_on_frame, dn_ucmm_on_time,
    dn_ucmm_peek_result_len, dn_ucmm_pending_tx, dn_ucmm_state, dn_ucmm_take_result,
    dn_ucmm_tx_complete,
};

const MARKER: u32 = u32::from_le_bytes(*b"DNHS");

/// Host inventory error: peer or I/O channel is already registered (`-16`).
pub const DN_HOST_DUPLICATE: DnStatus = -16;
/// Host inventory error: fixed-capacity peer or I/O channel table is full (`-17`).
pub const DN_HOST_FULL: DnStatus = -17;
/// Host inventory error: referenced peer or I/O channel is not registered (`-18`).
pub const DN_HOST_UNKNOWN: DnStatus = -18;

/// Group 2 admission error: a lower-MAC controller contested the target peer (`-32`).
pub const DN_COMPETING_CONTROLLER: DnStatus = -32;
/// Group 2 admission error: target responded to UCMM Open (use UCMM instead, `-33`).
pub const DN_GROUP2_UCMM_CAPABLE: DnStatus = -33;
/// Group 2 admission error: target rejected UCMM Open with a CIP error (`-34`).
pub const DN_GROUP2_OPEN_REJECTED: DnStatus = -34;
/// Group 2 admission error: target returned an unexpected or malformed UCMM reply (`-35`).
pub const DN_GROUP2_UNEXPECTED_RESPONSE: DnStatus = -35;
/// Group 2 admission error: temporary UCMM connection close was not confirmed (`-36`).
pub const DN_GROUP2_CLOSE_UNCONFIRMED: DnStatus = -36;
/// Session error: Poll I/O requested before configuring Poll EPR (`-37`).
pub const DN_POLL_NOT_CONFIGURED: DnStatus = -37;
/// Session error: peer negotiated an unsupported `DeviceNet` body format (`-38`).
pub const DN_UNSUPPORTED_FORMAT: DnStatus = -38;
/// Session error: a management reply was unexpectedly fragmented (`-39`).
pub const DN_FRAGMENTED_RESPONSE: DnStatus = -39;
/// Session error: peer sent a syntactically malformed response frame (`-40`).
pub const DN_MALFORMED_RESPONSE: DnStatus = -40;
/// Session error: transaction timed out without a valid response (`-41`).
pub const DN_TIMEOUT: DnStatus = -41;
/// Session error: local CAN link admission was lost while active (`-42`).
pub const DN_LINK_LOST: DnStatus = -42;
/// Session error: remote node returned a CIP Error Response (`0x94`, `-43`).
pub const DN_REMOTE_ERROR: DnStatus = -43;
/// Session error: request or response exceeded internal fixed buffer capacity (`-44`).
pub const DN_TOO_LARGE: DnStatus = -44;
/// Session error: peer rejected an explicit fragment with a non-OK ACK status (`-45`).
pub const DN_FRAGMENT_REJECTED: DnStatus = -45;
/// The negotiated COS/Cyclic EPR reaches or exceeds the input watchdog (`-46`).
/// Read the rejected period with [`dn_scanner_epr_ms`] for instance 4.
pub const DN_WATCHDOG_CONFLICT: DnStatus = -46;

/// Fixed peer capacity of [`DnHostStorage`] (`HostPing`).
pub const DN_HOST_CAPACITY: usize = 8;
/// Byte size of [`DnHostStorage`] (`512` bytes, 8-byte aligned).
pub const DN_HOST_STORAGE_BYTES: usize = 512;
/// Backing `uint64_t` word count of [`DnHostStorage`] (`64`).
pub const DN_HOST_STORAGE_WORDS: usize = 64;

const _: () = assert!(
    DN_HOST_STORAGE_WORDS * 8 == DN_HOST_STORAGE_BYTES,
    "DN_HOST_STORAGE_WORDS * 8 must equal DN_HOST_STORAGE_BYTES"
);

/// `HostPing` target probe state code (`dn_host_state_t`, `DN_HOST_*`).
pub type DnHostState = u8;

/// Target is queued awaiting the transmit mailbox (`0`).
pub const DN_HOST_QUEUED: DnHostState = 0;
/// Target Node Ping frame is staged for transmission (`1`).
pub const DN_HOST_SENDING: DnHostState = 1;
/// Target Node Ping was sent; waiting for UCMM reply (`2`).
pub const DN_HOST_WAITING: DnHostState = 2;
/// Target answered the Node Ping probe (`3`).
pub const DN_HOST_UCMM_RESPONDED: DnHostState = 3;
/// Both Node Ping attempts timed out with no UCMM reply (`4`).
pub const DN_HOST_NO_RESPONSE: DnHostState = 4;

/// Opaque, 8-byte-aligned caller-owned storage for `HostPing` (`dn_host_storage_t`).
///
/// Zero-initialize before first use (`DN_STORAGE_INIT`), pass `sizeof(dn_host_storage_t)` to
/// [`dn_host_init`], keep at a fixed address while live, and serialize all calls until
/// [`dn_host_deinit`] returns [`DN_OK`].
///
/// Rust callers must use `MaybeUninit::<DnHostStorage>::zeroed()` and pass its
/// `as_mut_ptr()`. Never call `assume_init` on this storage. Internal padding may
/// remain uninitialized after a failed initialization or deinitialization.
#[repr(C)]
pub struct DnHostStorage {
    /// Opaque backing words. After zero-initialization, never read, modify or copy them directly.
    pub words: [u64; DN_HOST_STORAGE_WORDS],
}

/// Debug formatting omits the opaque payload. To observe live state from
/// Rust, retain the raw storage pointer and use [`dn_host_status`].
impl fmt::Debug for DnHostStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DnHostStorage").finish_non_exhaustive()
    }
}

type HostSlot = FfiSlot<HostPing<DN_HOST_CAPACITY>, MARKER>;

const _: () = HostSlot::assert_fits::<DnHostStorage>();

/// Runs `f` on a live `HostPing` inside `storage`.
///
/// # Safety
/// If non-null and aligned, `storage` must point to caller-owned `DnHostStorage` zero-initialized
/// before first use and accessed serially per `include/devicenet_host.h`.
unsafe fn with_scanner(
    storage: *mut DnHostStorage,
    f: impl FnOnce(&mut HostPing<DN_HOST_CAPACITY>) -> DnStatus,
) -> DnStatus {
    // SAFETY: Caller upholds the `DnHostStorage` lifecycle and serialization contract.
    unsafe { HostSlot::with(storage, f) }
}

fn scan_error(error: ScanError) -> DnStatus {
    match error {
        ScanError::ProbeInProgress => DN_BUSY,
        ScanError::Duplicate => DN_HOST_DUPLICATE,
        ScanError::Full => DN_HOST_FULL,
        ScanError::Unknown => DN_HOST_UNKNOWN,
        ScanError::LocalAddress | _ => DN_INVALID,
    }
}

/// Initializes a `HostPing` scanner inside caller-owned static storage.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned,
/// `storage_bytes < size_of::<DnHostStorage>()`, or `mac_id > 63`, or [`DN_STATE`] if `storage`
/// is already initialized.
///
/// # Safety
///
/// - If non-null and aligned, `storage` must point to caller-owned [`DnHostStorage`] of at least
///   `storage_bytes` bytes that was zero-initialized before first use (or previously released via
///   [`dn_host_deinit`]).
/// - Once initialized, `storage` must stay at a fixed address and all calls targeting it must be
///   externally serialized (including ISR access) until [`dn_host_deinit`] succeeds.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_init(
    storage: *mut DnHostStorage,
    storage_bytes: usize,
    mac_id: u8,
) -> DnStatus {
    let Some(local) = MacId::new(mac_id) else {
        return DN_INVALID;
    };
    // SAFETY: Caller upholds the `DnHostStorage` zero-initialization and serialization contract.
    unsafe { HostSlot::try_init(storage, storage_bytes, || Ok(HostPing::new(local))) }
}

/// Deinitializes a live `HostPing` instance and marks its storage reusable.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, or [`DN_STATE`]
/// if `storage` does not hold a live `HostPing` instance.
///
/// # Safety
///
/// - If non-null and aligned, `storage` must point to caller-owned [`DnHostStorage`] whose
///   lifecycle marker is initialized (zeroed before first use or managed by this crate).
/// - Access to `storage` must be externally serialized (no concurrent calls across threads/ISRs).
/// - Pending CAN driver transmit completions must be retired before deinitializing or reusing
///   `storage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_deinit(storage: *mut DnHostStorage) -> DnStatus {
    // SAFETY: Caller upholds the `DnHostStorage` lifecycle and serialization contract.
    unsafe { HostSlot::deinit(storage) }
}

/// Sets whether the local CAN link is admitted online (`1`) or offline (`0`).
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `online` is not `0`/`1` or `storage` is
/// null/misaligned, or [`DN_STATE`] if `storage` is not live.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_set_link_online(
    storage: *mut DnHostStorage,
    online: u8,
) -> DnStatus {
    let state = match online {
        0 => LinkState::Offline,
        1 => LinkState::Online,
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_scanner(storage, |scanner| {
            scanner.set_link_state(state);
            DN_OK
        })
    }
}

/// Applies a validated MAC ID operation to a live `HostPing` instance.
///
/// # Safety
/// Same storage contract as [`with_scanner`].
unsafe fn change_entry(
    storage: *mut DnHostStorage,
    mac_id: u8,
    change: impl FnOnce(&mut HostPing<DN_HOST_CAPACITY>, MacId) -> Result<(), ScanError>,
) -> DnStatus {
    let Some(mac_id) = MacId::new(mac_id) else {
        return DN_INVALID;
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_scanner(storage, |scanner| {
            change(scanner, mac_id).map_or_else(scan_error, |()| DN_OK)
        })
    }
}

/// Adds a remote MAC ID to the Node Ping scan list.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `mac_id > 63`, equals the local MAC ID, or
/// `storage` is null/misaligned, [`DN_STATE`] if `storage` is inactive, [`DN_HOST_DUPLICATE`] if
/// already present, or [`DN_HOST_FULL`] if the 8-peer table is full.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_add(storage: *mut DnHostStorage, mac_id: u8) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { change_entry(storage, mac_id, HostPing::add) }
}

/// Removes an idle remote MAC ID from the Node Ping scan list.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `mac_id > 63` or `storage` is null/misaligned,
/// [`DN_STATE`] if `storage` is inactive, [`DN_HOST_UNKNOWN`] if `mac_id` is not registered, or
/// [`DN_BUSY`] if a probe for `mac_id` is currently in progress.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_remove(storage: *mut DnHostStorage, mac_id: u8) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { change_entry(storage, mac_id, HostPing::remove) }
}

/// Requeues an idle remote MAC ID for another Node Ping probe.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `mac_id > 63` or `storage` is null/misaligned,
/// [`DN_STATE`] if `storage` is inactive, [`DN_HOST_UNKNOWN`] if `mac_id` is not registered, or
/// [`DN_BUSY`] if a probe for `mac_id` is currently in progress.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_rescan(storage: *mut DnHostStorage, mac_id: u8) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { change_entry(storage, mac_id, HostPing::rescan) }
}

/// Queries the current scan state ([`DnHostState`], `DN_HOST_*`) for `mac_id`.
///
/// Writes `0` (Queued) through `4` (`NoResponse`) to `*out` on [`DN_OK`]. Returns [`DN_INVALID`]
/// if `mac_id > 63` or `storage`/`out` is null/misaligned, [`DN_STATE`] if `storage` is inactive,
/// or [`DN_HOST_UNKNOWN`] if `mac_id` is not registered.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnHostState`] (may be uninitialized
///   on entry) disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_status(
    storage: *mut DnHostStorage,
    mac_id: u8,
    out: *mut DnHostState,
) -> DnStatus {
    let Some(mac_id) = MacId::new(mac_id) else {
        return DN_INVALID;
    };
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |scanner: &mut HostPing<DN_HOST_CAPACITY>| {
        let Some(state) = scanner.status(mac_id) else {
            return DN_HOST_UNKNOWN;
        };
        let code = match state {
            ScanState::Queued => DN_HOST_QUEUED,
            ScanState::Sending => DN_HOST_SENDING,
            ScanState::Waiting => DN_HOST_WAITING,
            ScanState::UcmmResponded => DN_HOST_UCMM_RESPONDED,
            ScanState::NoResponse => DN_HOST_NO_RESPONSE,
            _ => return DN_INVALID,
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out.write(code) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_scanner(storage, op) }
}

/// Advances Node Ping timers to the monotonic millisecond timestamp `now_ms`.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, or [`DN_STATE`]
/// if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_on_time(storage: *mut DnHostStorage, now_ms: u64) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_scanner(storage, |scanner| {
            scanner.on_time(now_ms);
            DN_OK
        })
    }
}

/// Queries the next monotonic millisecond deadline at which [`dn_host_on_time`] should run.
///
/// Writes the deadline to `*out` on [`DN_OK`], or returns [`DN_EMPTY`] when no timer is pending,
/// [`DN_INVALID`] if `storage`/`out` is null/misaligned, or [`DN_STATE`] if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u64` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_next_deadline(
    storage: *mut DnHostStorage,
    out: *mut u64,
) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |scanner: &mut HostPing<DN_HOST_CAPACITY>| {
        let Some(deadline) = scanner.next_deadline() else {
            return DN_EMPTY;
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out.write(deadline) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_scanner(storage, op) }
}

/// Delivers one received classic CAN frame to the `HostPing` scanner.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` or `frame` is null/misaligned or
/// `frame` has an invalid ID (`> 0x7FF`) or length (`> 8`), [`DN_STATE`] if `storage` is inactive,
/// or [`DN_BUSY`] if the frame could not be accepted yet.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
/// - If non-null and aligned, `frame` must point to a readable [`DnCanFrame`] disjoint from
///   `storage` whose `id`, `len`, and `data[..len.min(8)]` fields are initialized for the
///   duration of the call (unused tail bytes need not be initialized).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_on_frame(
    storage: *mut DnHostStorage,
    frame: *const DnCanFrame,
) -> DnStatus {
    // SAFETY: Caller guarantees `frame` is readable for `id`, `len`, and `data[..len]` if non-null.
    let frame = match unsafe { DnCanFrame::read_from(frame) } {
        Ok(frame) => frame,
        Err(code) => return code,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_scanner(storage, |scanner| {
            scanner.on_frame(&frame).map_or(DN_BUSY, |()| DN_OK)
        })
    }
}

/// Peeks the next pending outbound CAN frame and transmission completion token from `HostPing`.
///
/// On [`DN_OK`], writes the frame into `*out` and, when `token` is non-null, writes its matching
/// completion token into `*token`. Returns [`DN_EMPTY`] when no outbound frame is pending,
/// [`DN_INVALID`] if `storage`/`out` is null/misaligned or `token` is non-null and misaligned, or
/// [`DN_STATE`] if `storage` is inactive.
///
/// A null `token` is for inspection only. Before submitting a frame to the CAN
/// driver, obtain both the frame and its token in the same call. Report the
/// driver's outcome with [`dn_host_tx_complete`] and that exact token.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnCanFrame`] (may be uninitialized
///   on entry).
/// - If non-null and aligned, `token` must point to a writable [`DnTxToken`] (may be uninitialized
///   on entry).
/// - `storage`, `out`, and (when non-null) `token` must be pairwise disjoint for the duration of
///   the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_pending_tx(
    storage: *mut DnHostStorage,
    out: *mut DnCanFrame,
    token: *mut DnTxToken,
) -> DnStatus {
    if !valid(out) || (!token.is_null() && !valid(token)) {
        return DN_INVALID;
    }
    let op = |scanner: &mut HostPing<DN_HOST_CAPACITY>| {
        let Some(pending) = scanner.pending_tx() else {
            return DN_EMPTY;
        };
        let frame = DnCanFrame::from(pending.frame);
        let tok = pending.token.raw();
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out.write(frame) };
        if !token.is_null() {
            // SAFETY: `token` is non-null, aligned, writable, and disjoint from `storage` and `out`.
            unsafe { token.write(tok) };
        }
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_scanner(storage, op) }
}

/// Reports completion or cancellation of the pending `HostPing` transmission identified by `token`.
///
/// Pass `sent = 1` when transmitted or `sent = 0` when cancelled for retry. Returns [`DN_OK`] on
/// success, [`DN_INVALID`] if `sent` is not `0`/`1` or `storage` is null/misaligned, or
/// [`DN_STATE`] if `storage` is inactive or `token` does not match the currently pending frame.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_tx_complete(
    storage: *mut DnHostStorage,
    token: DnTxToken,
    sent: u8,
) -> DnStatus {
    let outcome = match sent {
        0 => TxOutcome::Retry,
        1 => TxOutcome::Sent,
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_scanner(storage, |scanner| {
            match scanner.complete_tx(TxToken::from_raw(token), outcome) {
                TxCompletion::Applied => DN_OK,
                TxCompletion::Stale => DN_STATE,
            }
        })
    }
}
