//! C11 adapter for `HostPing` (`Node Ping`), standalone sessions, and `Scanner`.
use crate::{
    DN_BUSY, DN_EMPTY, DN_HOST_DUPLICATE, DN_HOST_FULL, DN_HOST_UNKNOWN, DN_INVALID, DN_OK,
    DN_STATE, DnCanFrame, valid,
};
use core::{
    cell::UnsafeCell,
    fmt,
    mem::{MaybeUninit, align_of, needs_drop, size_of},
};
use devicenet_core::{MacId, Node, TxOutcome};
use devicenet_host::{HostPing, LinkState, ScanError, ScanState};

mod scanner;
mod session;

pub use scanner::{
    DnIoConfig, DnScannerIdentity, DnScannerResult, DnScannerStorage, dn_scanner_add,
    dn_scanner_bus_off, dn_scanner_configure_ack, dn_scanner_configure_io, dn_scanner_deinit,
    dn_scanner_explicit, dn_scanner_init, dn_scanner_io_status, dn_scanner_last_error,
    dn_scanner_link, dn_scanner_network_state, dn_scanner_next_deadline, dn_scanner_on_frame,
    dn_scanner_on_time, dn_scanner_peek_response_len, dn_scanner_pending_tx, dn_scanner_read_ack,
    dn_scanner_read_input, dn_scanner_remove, dn_scanner_reset_network, dn_scanner_set_identity,
    dn_scanner_start_network, dn_scanner_status, dn_scanner_take_response, dn_scanner_tx_complete,
    dn_scanner_write_ack, dn_scanner_write_output,
};
pub use session::{
    DnGroup2Storage, DnSessionResult, DnUcmmStorage, dn_group2_configure_poll, dn_group2_deinit,
    dn_group2_explicit, dn_group2_init, dn_group2_link_lost, dn_group2_next_deadline,
    dn_group2_on_frame, dn_group2_on_time, dn_group2_peek_result_len, dn_group2_pending_tx,
    dn_group2_poll, dn_group2_release, dn_group2_set_poll_sizes, dn_group2_state,
    dn_group2_take_result, dn_group2_tx_result, dn_ucmm_close, dn_ucmm_deinit, dn_ucmm_explicit,
    dn_ucmm_init, dn_ucmm_instance, dn_ucmm_link_lost, dn_ucmm_next_deadline, dn_ucmm_on_frame,
    dn_ucmm_on_time, dn_ucmm_peek_result_len, dn_ucmm_pending_tx, dn_ucmm_state,
    dn_ucmm_take_result, dn_ucmm_tx_result,
};

const MARKER: u32 = u32::from_le_bytes(*b"DNHS");
const CAPACITY: usize = 8;
const STORAGE_SIZE: usize = 512;

const DN_HOST_QUEUED: u8 = 0;
const DN_HOST_SENDING: u8 = 1;
const DN_HOST_WAITING: u8 = 2;
const DN_HOST_UCMM_RESPONDED: u8 = 3;
const DN_HOST_NO_RESPONSE: u8 = 4;

/// Opaque, 8-byte-aligned caller-owned storage for `HostPing` (`dn_host_storage_t`).
///
/// Zero-initialize before first use (`DN_STORAGE_INIT`), pass `size_of::<DnHostStorage>()` to
/// [`dn_host_init`], keep at a fixed address while live, and serialize all calls until
/// [`dn_host_deinit`] returns [`DN_OK`].
#[repr(C, align(8))]
pub struct DnHostStorage {
    bytes: [u8; STORAGE_SIZE],
}

impl fmt::Debug for DnHostStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DnHostStorage").finish_non_exhaustive()
    }
}

#[repr(C)]
struct Instance {
    marker: UnsafeCell<u32>,
    scanner: MaybeUninit<HostPing<CAPACITY>>,
}

const _: () = assert!(size_of::<Instance>() <= size_of::<DnHostStorage>());
const _: () = assert!(align_of::<Instance>() <= align_of::<DnHostStorage>());
const _: () = assert!(!needs_drop::<HostPing<CAPACITY>>());

fn address(storage: *mut DnHostStorage) -> Result<*mut Instance, i32> {
    if !valid(storage) {
        Err(DN_INVALID)
    } else {
        Ok(storage.cast())
    }
}

/// Runs `f` on a live `HostPing` inside `storage`.
///
/// # Safety
/// If non-null and aligned, `storage` must point to caller-owned `DnHostStorage` zero-initialized
/// before first use and accessed serially per `include/devicenet_host.h`.
unsafe fn with_scanner(
    storage: *mut DnHostStorage,
    f: impl FnOnce(&mut HostPing<CAPACITY>) -> i32,
) -> i32 {
    let instance = match address(storage) {
        Ok(instance) => instance,
        Err(code) => return code,
    };
    // SAFETY: `instance` is non-null, aligned, and points to caller-owned storage whose `marker`
    // is initialized (zeroed before first use or maintained by this module).
    let marker = UnsafeCell::raw_get(unsafe { &raw const (*instance).marker });
    // SAFETY: `marker` is initialized and never covered by any `&mut` borrow.
    if unsafe { marker.read() } != MARKER {
        return DN_STATE;
    }
    // SAFETY: `marker == MARKER` guarantees `scanner` was initialized by `dn_host_init` and not
    // yet deinitialized; projecting `(*instance).scanner` keeps `marker` unborrowed.
    let scanner = unsafe { (*instance).scanner.assume_init_mut() };
    f(scanner)
}

fn scan_error(error: ScanError) -> i32 {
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
) -> i32 {
    if storage_bytes < size_of::<DnHostStorage>() {
        return DN_INVALID;
    }
    let Some(local) = MacId::new(mac_id) else {
        return DN_INVALID;
    };
    let instance = match address(storage) {
        Ok(instance) => instance,
        Err(code) => return code,
    };
    // SAFETY: `instance` is non-null, aligned, and sized for `Instance`.
    let marker = UnsafeCell::raw_get(unsafe { &raw const (*instance).marker });
    // SAFETY: Caller zero-initialized `storage` before first use; `marker` is readable.
    if unsafe { marker.read() } != 0 {
        return DN_STATE;
    }
    // SAFETY: `marker == 0` and access is serialized; `scanner` and `marker` lie within `storage`.
    unsafe {
        (&raw mut (*instance).scanner).write(MaybeUninit::new(HostPing::new(local)));
        marker.write(MARKER);
    };
    DN_OK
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
pub unsafe extern "C" fn dn_host_deinit(storage: *mut DnHostStorage) -> i32 {
    let instance = match address(storage) {
        Ok(instance) => instance,
        Err(code) => return code,
    };
    // SAFETY: `instance` is non-null, aligned, and valid for `Instance`.
    let marker = UnsafeCell::raw_get(unsafe { &raw const (*instance).marker });
    // SAFETY: `marker` is initialized and never borrowed by `&mut`.
    if unsafe { marker.read() } != MARKER {
        return DN_STATE;
    }
    // SAFETY: `marker == MARKER` guarantees `scanner` is initialized; drop disjointly from `marker`.
    unsafe {
        (*instance).scanner.assume_init_drop();
        marker.write(0);
    }
    DN_OK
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
pub unsafe extern "C" fn dn_host_set_link_online(storage: *mut DnHostStorage, online: u8) -> i32 {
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
    change: impl FnOnce(&mut HostPing<CAPACITY>, MacId) -> Result<(), ScanError>,
) -> i32 {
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
pub unsafe extern "C" fn dn_host_add(storage: *mut DnHostStorage, mac_id: u8) -> i32 {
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
pub unsafe extern "C" fn dn_host_remove(storage: *mut DnHostStorage, mac_id: u8) -> i32 {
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
pub unsafe extern "C" fn dn_host_rescan(storage: *mut DnHostStorage, mac_id: u8) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { change_entry(storage, mac_id, HostPing::rescan) }
}

/// Queries the current scan state (`DN_HOST_*`) for `mac_id`.
///
/// On [`DN_OK`], writes `0` (Queued), `1` (Sending), `2` (Waiting), `3` (UCMM responded), or `4`
/// (No response) to `*out`. Returns [`DN_INVALID`] if `mac_id > 63` or `storage`/`out` is
/// null/misaligned, [`DN_STATE`] if `storage` is inactive, or [`DN_HOST_UNKNOWN`] if `mac_id` is
/// not registered.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_status(
    storage: *mut DnHostStorage,
    mac_id: u8,
    out: *mut u8,
) -> i32 {
    let Some(mac_id) = MacId::new(mac_id) else {
        return DN_INVALID;
    };
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        with_scanner(storage, |scanner| {
            let Some(state) = scanner.status(mac_id) else {
                return DN_HOST_UNKNOWN;
            };
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(match state {
                ScanState::Queued => DN_HOST_QUEUED,
                ScanState::Sending => DN_HOST_SENDING,
                ScanState::Waiting => DN_HOST_WAITING,
                ScanState::UcmmResponded => DN_HOST_UCMM_RESPONDED,
                ScanState::NoResponse => DN_HOST_NO_RESPONSE,
            });
            DN_OK
        })
    }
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
pub unsafe extern "C" fn dn_host_on_time(storage: *mut DnHostStorage, now_ms: u64) -> i32 {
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
pub unsafe extern "C" fn dn_host_next_deadline(storage: *mut DnHostStorage, out: *mut u64) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        with_scanner(storage, |scanner| {
            let Some(deadline) = scanner.next_deadline() else {
                return DN_EMPTY;
            };
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(deadline);
            DN_OK
        })
    }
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
) -> i32 {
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

/// Peeks the next pending outbound CAN frame from `HostPing`.
///
/// Writes the frame into `*out` on [`DN_OK`], or returns [`DN_EMPTY`] when no outbound frame is
/// pending, [`DN_INVALID`] if `storage`/`out` is null/misaligned, or [`DN_STATE`] if `storage` is
/// inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnCanFrame`] (may be uninitialized
///   on entry) disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_pending_tx(
    storage: *mut DnHostStorage,
    out: *mut DnCanFrame,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        with_scanner(storage, |scanner| {
            let Some(frame) = scanner.pending_tx() else {
                return DN_EMPTY;
            };
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(DnCanFrame::from(frame));
            DN_OK
        })
    }
}

/// Reports whether the pending outbound CAN frame was transmitted (`1`) or cancelled (`0`).
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `sent` is not `0`/`1` or `storage` is
/// null/misaligned, or [`DN_STATE`] if `storage` is inactive or no outbound frame is pending.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnHostStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_tx_result(storage: *mut DnHostStorage, sent: u8) -> i32 {
    let outcome = match sent {
        0 => TxOutcome::Retry,
        1 => TxOutcome::Sent,
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_scanner(storage, |scanner| {
            if scanner.pending_tx().is_none() {
                return DN_STATE;
            }
            scanner.tx_result(outcome);
            DN_OK
        })
    }
}
