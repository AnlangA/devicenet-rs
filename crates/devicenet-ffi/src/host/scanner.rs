//! Multi-peer scheduled scanner and configuration-tool proxy ABI.
use super::session::DnSessionResult;
use crate::{
    DN_BUSY, DN_CONFLICT, DN_EMPTY, DN_HOST_DUPLICATE, DN_HOST_FULL, DN_HOST_UNKNOWN, DN_INVALID,
    DN_NET_AWAITING_IDENTITY, DN_NET_CHECKING, DN_NET_FAULT, DN_NET_ONLINE, DN_OK, DN_STATE,
    DN_TOO_SMALL, DnCanFrame, DnRequest, OutputBuffer, read_input_slice, valid,
};
use core::{
    cell::UnsafeCell,
    fmt,
    mem::{self, MaybeUninit},
};
use devicenet_core::{MacId, Node, ObjectPath, Request, TxOutcome};
use devicenet_host::{
    ClientError, LinkState,
    io::{IoChannelConfig, IoError, IoFault, IoKind, IoMode, IoStatus},
    scanner::{PeerConfig, PeerStatus, Scanner, ScannerError},
};

const SCANNER_EXPLICIT_CAP: usize = 128;
type Engine = Scanner<4, 8, SCANNER_EXPLICIT_CAP, 32, 2, 16>;
const CAPACITY: usize = 10240;
const LIVE: u32 = u32::from_le_bytes(*b"DNSC");

/// Opaque, 8-byte-aligned caller-owned storage for the multi-peer `Scanner` (`dn_scanner_storage_t`).
///
/// Zero-initialize before first use (`DN_STORAGE_INIT`), pass `size_of::<DnScannerStorage>()` to
/// [`dn_scanner_init`], keep at a fixed address while live, and serialize all calls until
/// [`dn_scanner_deinit`] returns [`DN_OK`].
#[repr(C, align(8))]
pub struct DnScannerStorage {
    bytes: [u8; CAPACITY],
}

impl fmt::Debug for DnScannerStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DnScannerStorage").finish_non_exhaustive()
    }
}

#[repr(C)]
struct ScannerSlot {
    marker: UnsafeCell<u32>,
    engine: MaybeUninit<Engine>,
}

const _: () = assert!(
    mem::size_of::<ScannerSlot>() <= CAPACITY
        && mem::align_of::<ScannerSlot>() <= mem::align_of::<DnScannerStorage>()
        && !mem::needs_drop::<Engine>()
);

/// Scheduled I/O channel configuration (`dn_io_config_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnIoConfig {
    /// Scheduled Poll/Cyclic production interval in milliseconds.
    pub interval_ms: u32,
    /// Minimum inhibit interval between Change-of-State productions in milliseconds.
    pub inhibit_ms: u32,
    /// Timeout waiting for a Poll, Bit-Strobe, or COS/Cyclic acknowledgement reply in milliseconds.
    pub reply_timeout_ms: u32,
    /// Consumed input watchdog timeout in milliseconds (`0` disables watchdog monitoring).
    pub input_watchdog_ms: u32,
    /// Consumed input payload size in bytes (remote device to scanner).
    pub input_size: u16,
    /// Produced output payload size in bytes (scanner to remote device).
    pub output_size: u16,
    /// Target remote peer MAC ID (`0..=63`).
    pub remote: u8,
    /// I/O mode bit (`2` Poll, `4` Bit-Strobe, `8` Multicast Poll, `16` COS, `32` Cyclic).
    pub mode: u8,
    /// Optional COS/Cyclic bitmask (`1` = acknowledged, `2` = scanner produces; unused bits must be `0`).
    pub flags: u8,
    /// Multicast Poll group MAC ID (`0..=63`); used when `mode` is Multicast Poll (`8`).
    pub multicast_group: u8,
    /// Maximum retransmission retries for acknowledged COS/Cyclic productions.
    pub ack_retries: u8,
}

fn mac(v: u8) -> Result<MacId, i32> {
    MacId::new(v).ok_or(DN_INVALID)
}

fn kind(v: u8) -> Result<IoKind, i32> {
    use devicenet_core::protocol::connection;
    match v {
        connection::ALLOC_POLL => Ok(IoKind::Poll),
        connection::ALLOC_BIT_STROBE => Ok(IoKind::BitStrobe),
        connection::ALLOC_MULTICAST_POLL => Ok(IoKind::MulticastPoll),
        connection::ALLOC_COS => Ok(IoKind::ChangeOfState),
        connection::ALLOC_CYCLIC => Ok(IoKind::Cyclic),
        _ => Err(DN_INVALID),
    }
}

const DN_IO_ACKNOWLEDGED: u8 = 1;
const DN_IO_PRODUCE: u8 = 2;
const DN_IO_FLAGS_MASK: u8 = DN_IO_ACKNOWLEDGED | DN_IO_PRODUCE;

const DN_PEER_OFFLINE: u8 = 0;
const DN_PEER_DISCOVERING: u8 = 1;
const DN_PEER_ALLOCATING: u8 = 2;
const DN_PEER_CONFIGURING: u8 = 3;
const DN_PEER_GROUP2_ONLINE: u8 = 4;
const DN_PEER_UCMM_ONLINE: u8 = 5;
const DN_PEER_RECOVERING: u8 = 6;
const DN_PEER_REMOVING: u8 = 7;

const DN_IO_ACTIVE: u8 = 0;
const DN_IO_SUSPENDED: u8 = 1;
const DN_IO_INPUT_TIMEOUT: u8 = 2;
const DN_IO_RESPONSE_TIMEOUT: u8 = 3;

impl DnIoConfig {
    fn decode(&self) -> Result<IoChannelConfig, i32> {
        if self.flags & !DN_IO_FLAGS_MASK != 0 {
            return Err(DN_INVALID);
        }
        let acknowledged = self.flags & DN_IO_ACKNOWLEDGED != 0;
        let produce = self.flags & DN_IO_PRODUCE != 0;
        let mode = match kind(self.mode)? {
            IoKind::Poll => IoMode::Poll,
            IoKind::BitStrobe => IoMode::BitStrobe,
            IoKind::MulticastPoll => IoMode::MulticastPoll {
                group: mac(self.multicast_group)?,
            },
            IoKind::ChangeOfState => IoMode::ChangeOfState {
                acknowledged,
                produce,
            },
            IoKind::Cyclic => IoMode::Cyclic {
                acknowledged,
                produce,
            },
        };
        Ok(IoChannelConfig {
            remote: mac(self.remote)?,
            mode,
            input_size: self.input_size,
            output_size: self.output_size,
            interval_ms: self.interval_ms,
            inhibit_ms: self.inhibit_ms,
            reply_timeout_ms: self.reply_timeout_ms,
            input_watchdog_ms: self.input_watchdog_ms,
            ack_retries: self.ack_retries,
        })
    }
}

/// Explicit response or error metadata (`dn_scanner_result_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DnScannerResult {
    /// Payload bytes copied on [`DN_OK`], or required byte count on [`DN_TOO_SMALL`].
    pub length: u16,
    /// CIP General Status byte when the remote returned a CIP Error Response (`DN_REMOTE_ERROR`).
    pub general: u8,
    /// First CIP Additional Status byte on `DN_REMOTE_ERROR` (`0` if absent).
    pub additional: u8,
}

fn status(err: ScannerError) -> i32 {
    match err {
        ScannerError::Full => DN_HOST_FULL,
        ScannerError::Duplicate => DN_HOST_DUPLICATE,
        ScannerError::Unknown => DN_HOST_UNKNOWN,
        ScannerError::Busy => DN_BUSY,
        ScannerError::Offline => DN_STATE,
        ScannerError::TooSmall => DN_TOO_SMALL,
        ScannerError::Io(e) => match e {
            IoError::Full => DN_HOST_FULL,
            IoError::Conflict => DN_CONFLICT,
            IoError::Unknown => DN_HOST_UNKNOWN,
            IoError::Busy => DN_BUSY,
            IoError::InvalidSize | IoError::InvalidConfig | _ => DN_INVALID,
        },
        ScannerError::Protocol(error) => DnSessionResult::client_status(error),
        ScannerError::Invalid | _ => DN_INVALID,
    }
}

/// Runs `call` on a live `Scanner` engine inside `s`.
///
/// # Safety
/// If non-null and aligned, `s` must point to caller-owned `DnScannerStorage` zero-initialized
/// before first use and accessed serially per `include/devicenet_host.h`.
unsafe fn engine(
    s: *mut DnScannerStorage,
    call: impl FnOnce(&mut Engine) -> Result<(), i32>,
) -> i32 {
    if !valid(s) {
        return DN_INVALID;
    }
    let slot = s.cast::<ScannerSlot>();
    // SAFETY: `s` is non-null, aligned, and valid for `ScannerSlot`.
    let marker = UnsafeCell::raw_get(unsafe { &raw const (*slot).marker });
    // SAFETY: `marker` is initialized (zeroed before first use or maintained by this module).
    if unsafe { marker.read() } != LIVE {
        return DN_STATE;
    }
    // SAFETY: `marker == LIVE` guarantees `engine` was initialized in `dn_scanner_init` and not
    // yet deinitialized; projecting `(*slot).engine` leaves `marker` unborrowed.
    let engine = unsafe { (*slot).engine.assume_init_mut() };
    call(engine).map_or_else(|e| e, |()| DN_OK)
}

/// Converts a C caller input buffer pointer and length into an immutable byte slice.
///
/// # Safety
/// Whenever `len > 0`, `p` must point to `len` initialized readable bytes valid for lifetime `'a`.
unsafe fn input<'a>(p: *const u8, len: u16) -> Result<&'a [u8], i32> {
    // SAFETY: Caller upholds the `read_input_slice` readability contract.
    unsafe { read_input_slice(p, usize::from(len)) }
}

/// Initializes a multi-peer `Scanner` in place inside caller-owned static storage.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` is null/misaligned,
/// `bytes < size_of::<DnScannerStorage>()`, or `local > 63`, or [`DN_STATE`] if `s` is already
/// initialized.
///
/// # Safety
///
/// - If non-null and aligned, `s` must point to caller-owned [`DnScannerStorage`] of at least
///   `bytes` bytes that was zero-initialized before first use (or previously released via
///   [`dn_scanner_deinit`]).
/// - Once initialized, `s` must stay at a fixed address and all calls targeting it must be
///   externally serialized (including ISR access) until [`dn_scanner_deinit`] succeeds.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_init(s: *mut DnScannerStorage, bytes: usize, local: u8) -> i32 {
    if !valid(s) || bytes < mem::size_of::<DnScannerStorage>() {
        return DN_INVALID;
    }
    let Ok(local) = mac(local) else {
        return DN_INVALID;
    };
    let slot = s.cast::<ScannerSlot>();
    // SAFETY: `s` is non-null, aligned, and sized for `ScannerSlot`.
    let marker = UnsafeCell::raw_get(unsafe { &raw const (*slot).marker });
    // SAFETY: Caller zero-initialized `s` before first use.
    if unsafe { marker.read() } != 0 {
        return DN_STATE;
    }
    // SAFETY: `marker == 0` and access is serialized; `engine` is disjoint from `marker`.
    Scanner::init_in_place(unsafe { &mut (*slot).engine }, local);
    // SAFETY: `engine` is now initialized and its borrow has ended.
    unsafe { marker.write(LIVE) };
    DN_OK
}

/// Deinitializes a live `Scanner` instance and marks its storage reusable.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` is null/misaligned, or [`DN_STATE`] if `s`
/// does not hold a live scanner.
///
/// # Safety
///
/// - If non-null and aligned, `s` must point to caller-owned [`DnScannerStorage`] whose lifecycle
///   marker is initialized (zeroed before first use or managed by this crate).
/// - Access to `s` must be externally serialized (no concurrent calls across threads/ISRs).
/// - Pending CAN driver transmit completions must be retired before deinitializing or reusing `s`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_deinit(s: *mut DnScannerStorage) -> i32 {
    if !valid(s) {
        return DN_INVALID;
    }
    let slot = s.cast::<ScannerSlot>();
    // SAFETY: `s` is non-null, aligned, and valid for `ScannerSlot`.
    let marker = UnsafeCell::raw_get(unsafe { &raw const (*slot).marker });
    // SAFETY: `marker` is initialized and never borrowed by `&mut`.
    if unsafe { marker.read() } != LIVE {
        return DN_STATE;
    }
    // SAFETY: `marker == LIVE` guarantees `engine` is initialized; drop disjointly from `marker`.
    unsafe {
        (*slot).engine.assume_init_drop();
        marker.write(0);
    }
    DN_OK
}

/// Sets whether the scanner's local CAN link is admitted online (`1`) or offline (`0`).
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `online` is not `0`/`1` or `s` is
/// null/misaligned, or [`DN_STATE`] if `s` is inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_link(s: *mut DnScannerStorage, online: u8) -> i32 {
    let state = match online {
        0 => LinkState::Offline,
        1 => LinkState::Online,
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            e.set_link_state(state);
            Ok(())
        })
    }
}

/// Adds a remote peer to the scanner's managed scan list.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `remote > 63`, equals local MAC, or `s` is
/// null/misaligned, [`DN_STATE`] if `s` is inactive, [`DN_HOST_DUPLICATE`] if `remote` is already
/// present, or [`DN_HOST_FULL`] if the 4-peer scan list is full.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_add(
    s: *mut DnScannerStorage,
    remote: u8,
    retry_ms: u32,
    heartbeat_ms: u16,
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            e.add(
                mac(remote)?,
                PeerConfig {
                    retry_ms,
                    heartbeat_ms,
                },
            )
            .map_err(status)
        })
    }
}

/// Schedules graceful removal of `remote` from the scanner's scan list.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `remote > 63` or `s` is null/misaligned,
/// [`DN_STATE`] if `s` is inactive, or [`DN_HOST_UNKNOWN`] if `remote` is not registered.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_remove(s: *mut DnScannerStorage, remote: u8) -> i32 {
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, |e| e.remove(mac(remote)?).map_err(status)) }
}

/// Queries the lifecycle status (`DN_PEER_*`) of managed peer `remote`.
///
/// Writes `0` (Offline) through `7` (Removing) to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if
/// `remote > 63` or `s`/`out` is null/misaligned, [`DN_STATE`] if `s` is inactive, or
/// [`DN_HOST_UNKNOWN`] if `remote` is not registered.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `s` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_status(
    s: *mut DnScannerStorage,
    remote: u8,
    out: *mut u8,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `s` and writable, disjoint `out` contract.
    unsafe {
        engine(s, |e| {
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
            out.write(match e.status(mac(remote)?).ok_or(DN_HOST_UNKNOWN)? {
                PeerStatus::Offline => DN_PEER_OFFLINE,
                PeerStatus::Discovering => DN_PEER_DISCOVERING,
                PeerStatus::Allocating => DN_PEER_ALLOCATING,
                PeerStatus::Configuring => DN_PEER_CONFIGURING,
                PeerStatus::OnlineGroup2 => DN_PEER_GROUP2_ONLINE,
                PeerStatus::OnlineUcmm => DN_PEER_UCMM_ONLINE,
                PeerStatus::Recovering => DN_PEER_RECOVERING,
                PeerStatus::Removing => DN_PEER_REMOVING,
            });
            Ok(())
        })
    }
}

/// Configures a scheduled I/O channel (`Poll`, `Bit-Strobe`, `Multicast Poll`, `COS`, or `Cyclic`).
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s`/`cfg` is null/misaligned or any config
/// field is out of range, [`DN_STATE`] if `s` is inactive, [`DN_HOST_UNKNOWN`] if `cfg.remote` is
/// not managed, [`DN_HOST_FULL`] if the 8-channel table is full, [`DN_CONFLICT`] on conflicting
/// channel configuration, or [`DN_BUSY`] if the channel cannot be reconfigured right now.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `cfg` must point to an initialized [`DnIoConfig`] disjoint from `s`
///   for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_configure_io(
    s: *mut DnScannerStorage,
    cfg: *const DnIoConfig,
) -> i32 {
    if !valid(cfg) {
        return DN_INVALID;
    }
    // SAFETY: `cfg` was validated non-null and aligned and points to an initialized `DnIoConfig`.
    let cfg = unsafe { cfg.read() };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, |e| e.configure_io(cfg.decode()?).map_err(status)) }
}

/// Queries the status (`DN_IO_*`) of an I/O channel for `remote` and `mode`.
///
/// Writes `0` (Active), `1` (Suspended), `2` (InputTimeout), or `3` (ResponseTimeout) to `*out`
/// on [`DN_OK`]. Returns [`DN_INVALID`] if `s`/`out` is null/misaligned or `remote`/`mode` is
/// invalid, [`DN_STATE`] if `s` is inactive, or [`DN_HOST_UNKNOWN`] if no matching channel exists.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `s` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_io_status(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    out: *mut u8,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `s` and writable, disjoint `out` contract.
    unsafe {
        engine(s, |e| {
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
            out.write(
                match e
                    .io_status(mac(remote)?, kind(mode)?)
                    .ok_or(DN_HOST_UNKNOWN)?
                {
                    IoStatus::Active => DN_IO_ACTIVE,
                    IoStatus::Suspended => DN_IO_SUSPENDED,
                    IoStatus::TimedOut(IoFault::InputTimeout) => DN_IO_INPUT_TIMEOUT,
                    IoStatus::TimedOut(IoFault::ResponseTimeout) => DN_IO_RESPONSE_TIMEOUT,
                },
            );
            Ok(())
        })
    }
}

/// Updates the produced I/O output image for `remote` and `mode`.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` is null/misaligned, `remote`/`mode` is
/// invalid, `data` is null with `len > 0`, or `len` does not match the configured output size,
/// [`DN_STATE`] if `s` is inactive, [`DN_HOST_UNKNOWN`] if no matching channel exists, or
/// [`DN_BUSY`] if the channel cannot accept an update right now.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - When `len > 0`, `data` must point to `len` initialized, readable bytes disjoint from `s` for
///   the duration of the call (`data` may be null only when `len == 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_write_output(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    data: *const u8,
    len: u16,
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `s` and readable `data[..len]` contract.
    unsafe {
        engine(s, |e| {
            e.write_output(mac(remote)?, kind(mode)?, input(data, len)?)
                .map_err(status)
        })
    }
}

/// Copies the latest consumed I/O input image for `remote` and `mode` into `data`.
///
/// On [`DN_OK`], copies the input image into `data[..*written]` and sets `*written`. Returns
/// [`DN_EMPTY`] if no input image is available, [`DN_TOO_SMALL`] if `len` is smaller than the
/// input image, [`DN_INVALID`] if `s`/`written` is null/misaligned, `remote`/`mode` is invalid,
/// or `data` is null with `len > 0`, or [`DN_STATE`] if `s` is inactive (without modifying
/// `*written` or `data`).
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `written` must point to a writable `u16` (may be uninitialized on
///   entry).
/// - When `len > 0`, `data` must point to `len` writable bytes (`data` may be null only when
///   `len == 0`; bytes may be uninitialized on entry, and only `data[..*written]` is guaranteed
///   initialized on [`DN_OK`]).
/// - `s`, `data`, and `written` must be pairwise disjoint for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_read_input(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    data: *mut u8,
    len: u16,
    written: *mut u16,
) -> i32 {
    if !valid(written) {
        return DN_INVALID;
    }
    let out_buf = match OutputBuffer::new(data, usize::from(len)) {
        Ok(buf) => buf,
        Err(err) => return err,
    };
    // SAFETY: Caller upholds the live, serialized `s` and writable, disjoint `written`/`data` contract.
    unsafe {
        engine(s, |e| {
            // SAFETY: `written` was validated non-null and aligned and is writable and disjoint from `s`.
            written.write(0);
            let bytes = e.input(mac(remote)?, kind(mode)?).ok_or(DN_EMPTY)?;
            // SAFETY: `out_buf` is valid for `len` writable bytes and disjoint from `s`.
            let copied = out_buf.write_from(bytes)?;
            // SAFETY: `written` is valid, aligned, writable, and disjoint from `s`.
            written.write(copied as u16);
            Ok(())
        })
    }
}

/// Queues a connected explicit request to managed peer `remote`.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s`/`request` is null/misaligned,
/// `remote > 63`, `request.has_attribute` is not `0`/`1`, or `data` is null with `len > 0`,
/// [`DN_STATE`] if `s` is inactive or `remote` is offline, [`DN_HOST_UNKNOWN`] if `remote` is not
/// managed, [`DN_BUSY`] if an explicit transaction is already in flight for `remote`, or a
/// `DN_*` client error (such as [`DN_TOO_LARGE`](crate::DN_TOO_LARGE)).
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `request` must point to an initialized [`DnRequest`] disjoint from
///   `s` for the duration of the call.
/// - When `len > 0`, `data` must point to `len` initialized, readable bytes disjoint from `s` for
///   the duration of the call (`data` may be null only when `len == 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_explicit(
    s: *mut DnScannerStorage,
    remote: u8,
    request: *const DnRequest,
    data: *const u8,
    len: u16,
) -> i32 {
    if !valid(request) {
        return DN_INVALID;
    }
    // SAFETY: `request` was validated non-null and aligned and points to an initialized `DnRequest`.
    let r = unsafe { request.read() };
    // SAFETY: Caller upholds the live, serialized `s` and readable `data[..len]` contract.
    unsafe {
        engine(s, |e| {
            let attribute = match r.has_attribute {
                0 => None,
                1 => Some(r.attribute_id),
                _ => return Err(DN_INVALID),
            };
            let req = Request {
                service: r.service,
                path: ObjectPath {
                    class: r.class_id,
                    instance: r.instance_id,
                    attribute,
                },
                data: input(data, len)?,
            };
            e.explicit(mac(remote)?, req).map_err(status)
        })
    }
}

/// Peeks the payload byte length of a completed explicit response for `remote`.
///
/// Writes the byte length to `*out_len` on [`DN_OK`], or returns [`DN_EMPTY`] if no successful
/// explicit payload is ready, [`DN_HOST_UNKNOWN`] if `remote` is not managed, [`DN_INVALID`] if
/// `s`/`out_len` is null/misaligned or `remote > 63`, or [`DN_STATE`] if `s` is inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `out_len` must point to a writable `u16` (may be uninitialized on
///   entry) disjoint from `s` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_peek_response_len(
    s: *mut DnScannerStorage,
    remote: u8,
    out_len: *mut u16,
) -> i32 {
    if !valid(out_len) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `s` and writable, disjoint `out_len` contract.
    unsafe {
        engine(s, |e| {
            let remote = mac(remote)?;
            if e.status(remote).is_none() {
                return Err(DN_HOST_UNKNOWN);
            }
            let len = e.peek_response_len(remote).ok_or(DN_EMPTY)?;
            // SAFETY: `out_len` was validated non-null and aligned and is writable and disjoint from `s`.
            out_len.write(len as u16);
            Ok(())
        })
    }
}

/// Consumes a completed explicit response for `remote` into `data` and `out`.
///
/// Returns [`DN_OK`] on success with `data[..out.length]` populated, [`DN_EMPTY`] if no response
/// is ready, [`DN_TOO_SMALL`] with `out.length` set to the required size without consuming the
/// response, [`DN_INVALID`] if `s`/`out` is null/misaligned, `remote > 63`, or `data` is null
/// with `len > 0`, [`DN_STATE`] if `s` is inactive (without modifying `*out` or `data`),
/// [`DN_HOST_UNKNOWN`] if `remote` is not managed, or a negative `DN_*` protocol error (populating
/// `out.general` and `out.additional` on [`DN_REMOTE_ERROR`](crate::DN_REMOTE_ERROR)).
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnScannerResult`] (may be
///   uninitialized on entry).
/// - When `len > 0`, `data` must point to `len` writable bytes (`data` may be null only when
///   `len == 0`; bytes may be uninitialized on entry, and only `data[..out.length]` is guaranteed
///   initialized on [`DN_OK`]).
/// - `s`, `data`, and `out` must be pairwise disjoint for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_take_response(
    s: *mut DnScannerStorage,
    remote: u8,
    data: *mut u8,
    len: u16,
    out: *mut DnScannerResult,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    let out_buf = match OutputBuffer::new(data, usize::from(len)) {
        Ok(buf) => buf,
        Err(err) => return err,
    };
    // SAFETY: Caller upholds the live, serialized `s` and writable, disjoint `out`/`data` contract.
    unsafe {
        engine(s, |e| {
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
            out.write(DnScannerResult::default());
            let remote = mac(remote)?;
            let mut stage = [0u8; SCANNER_EXPLICIT_CAP];
            let cap = out_buf.len().min(stage.len());
            match e.take_response(remote, &mut stage[..cap]) {
                Ok(Some(n)) => {
                    // SAFETY: `n <= cap <= out_buf.len()` and `out_buf` is disjoint from `stage`.
                    let _ = out_buf.write_from(&stage[..n]);
                    // SAFETY: `out` is valid, aligned, writable, and disjoint from `s`.
                    out.write(DnScannerResult {
                        length: n as u16,
                        ..DnScannerResult::default()
                    });
                    Ok(())
                }
                Ok(None) => Err(DN_EMPTY),
                Err(ScannerError::TooSmall) => {
                    // SAFETY: `out` is valid, aligned, writable, and disjoint from `s`.
                    out.write(DnScannerResult {
                        length: e.peek_response_len(remote).unwrap_or(0) as u16,
                        ..DnScannerResult::default()
                    });
                    Err(DN_TOO_SMALL)
                }
                Err(error) => {
                    if let ScannerError::Protocol(ClientError::Remote {
                        general,
                        additional,
                    }) = error
                    {
                        // SAFETY: `out` is valid, aligned, writable, and disjoint from `s`.
                        out.write(DnScannerResult {
                            length: 0,
                            general,
                            additional,
                        });
                    }
                    Err(status(error))
                }
            }
        })
    }
}

/// Delivers one received classic CAN frame to the scanner.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` or `frame` is null/misaligned or `frame`
/// has an invalid ID (`> 0x7FF`) or length (`> 8`), [`DN_STATE`] if `s` is inactive, or
/// [`DN_BUSY`] if the scanner could not accept the frame right now.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `frame` must point to a readable [`DnCanFrame`] disjoint from `s`
///   whose `id`, `len`, and `data[..len.min(8)]` fields are initialized for the duration of the
///   call (unused tail bytes need not be initialized).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_on_frame(
    s: *mut DnScannerStorage,
    frame: *const DnCanFrame,
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `s` and readable `frame` contract.
    unsafe {
        engine(s, |e| {
            let frame = DnCanFrame::read_from(frame)?;
            e.on_frame(&frame).map_err(|_| DN_BUSY)
        })
    }
}

/// Advances scanner timers to the monotonic millisecond timestamp `now`.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` is null/misaligned, or [`DN_STATE`] if `s`
/// is inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_on_time(s: *mut DnScannerStorage, now: u64) -> i32 {
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            e.on_time(now);
            Ok(())
        })
    }
}

/// Queries the next monotonic millisecond deadline at which [`dn_scanner_on_time`] should run.
///
/// Writes the deadline to `*out` on [`DN_OK`], or returns [`DN_EMPTY`] when no timer is pending,
/// [`DN_INVALID`] if `s`/`out` is null/misaligned, or [`DN_STATE`] if `s` is inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u64` (may be uninitialized on entry)
///   disjoint from `s` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_next_deadline(s: *mut DnScannerStorage, out: *mut u64) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `s` and writable, disjoint `out` contract.
    unsafe {
        engine(s, |e| {
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
            out.write(e.next_deadline().ok_or(DN_EMPTY)?);
            Ok(())
        })
    }
}

/// Queries the last protocol error recorded for managed peer `remote`.
///
/// Returns [`DN_EMPTY`] when no error is recorded for `remote`, [`DN_HOST_UNKNOWN`] if `remote`
/// is not managed, [`DN_INVALID`] if `s`/`out` is null/misaligned or `remote > 63`, [`DN_STATE`]
/// if `s` is inactive (without touching `*out`), or the negative `DN_*` protocol error code
/// (populating `out.general` and `out.additional` on [`DN_REMOTE_ERROR`](crate::DN_REMOTE_ERROR)).
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnScannerResult`] (may be
///   uninitialized on entry) disjoint from `s` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_last_error(
    s: *mut DnScannerStorage,
    remote: u8,
    out: *mut DnScannerResult,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `s` and writable, disjoint `out` contract.
    unsafe {
        engine(s, |e| {
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
            out.write(DnScannerResult::default());
            let remote = mac(remote)?;
            if e.status(remote).is_none() {
                return Err(DN_HOST_UNKNOWN);
            }
            let error = e.last_error(remote).ok_or(DN_EMPTY)?;
            if let ClientError::Remote {
                general,
                additional,
            } = error
            {
                // SAFETY: `out` is valid, aligned, writable, and disjoint from `s`.
                out.write(DnScannerResult {
                    length: 0,
                    general,
                    additional,
                });
            }
            Err(status(ScannerError::Protocol(error)))
        })
    }
}

/// Starts the scanner's built-in Duplicate MAC ID network-access state machine.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` is null/misaligned, or [`DN_STATE`] if `s`
/// is inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_start_network(
    s: *mut DnScannerStorage,
    vendor: u16,
    serial: u32,
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            e.start_network(vendor, serial);
            Ok(())
        })
    }
}

/// Queries the scanner's network-access state (`DN_NET_*`).
///
/// Writes `0` (`AwaitingIdentity`), `1` (`Checking`), `2` (`Online`), or `3`
/// (`CommunicationFault`) to `*out` on [`DN_OK`]. Returns [`DN_EMPTY`] if the built-in network
/// state machine has not been started via [`dn_scanner_start_network`], [`DN_INVALID`] if
/// `s`/`out` is null/misaligned, or [`DN_STATE`] if `s` is inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `s` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_network_state(s: *mut DnScannerStorage, out: *mut u8) -> i32 {
    use devicenet_core::NetworkState;
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `s` and writable, disjoint `out` contract.
    unsafe {
        engine(s, |e| {
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
            out.write(match e.network_state().ok_or(DN_EMPTY)? {
                NetworkState::AwaitingIdentity => DN_NET_AWAITING_IDENTITY,
                NetworkState::Checking => DN_NET_CHECKING,
                NetworkState::Online => DN_NET_ONLINE,
                NetworkState::CommunicationFault => DN_NET_FAULT,
            });
            Ok(())
        })
    }
}

/// Notifies the scanner that its local CAN controller entered bus-off.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` is null/misaligned, or [`DN_STATE`] if `s`
/// is inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_bus_off(s: *mut DnScannerStorage) -> i32 {
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            e.bus_off();
            Ok(())
        })
    }
}

/// Resets the scanner's network-access state machine and retires in-flight transmissions.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` is null/misaligned, or [`DN_STATE`] if `s`
/// is inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_reset_network(s: *mut DnScannerStorage) -> i32 {
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            e.reset_network();
            Ok(())
        })
    }
}

/// Configures produced and consumed acknowledgement payload sizes for COS/Cyclic I/O.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` is null/misaligned, `remote`/`mode` is
/// invalid, or sizes exceed capacity, [`DN_STATE`] if `s` is inactive, [`DN_HOST_UNKNOWN`] if no
/// matching channel exists, or [`DN_CONFLICT`]/[`DN_BUSY`] on channel conflict.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_configure_ack(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    produced: u16,
    consumed: u16,
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            e.configure_ack_sizes(mac(remote)?, kind(mode)?, produced, consumed)
                .map_err(status)
        })
    }
}

/// Updates the produced acknowledgement payload sent with COS/Cyclic acknowledgements.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` is null/misaligned, `remote`/`mode` is
/// invalid, `data` is null with `len > 0`, or `len` does not match the configured ack size,
/// [`DN_STATE`] if `s` is inactive, [`DN_HOST_UNKNOWN`] if no matching channel exists, or
/// [`DN_BUSY`] if the channel cannot accept an update right now.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - When `len > 0`, `data` must point to `len` initialized, readable bytes disjoint from `s` for
///   the duration of the call (`data` may be null only when `len == 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_write_ack(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    data: *const u8,
    len: u16,
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `s` and readable `data[..len]` contract.
    unsafe {
        engine(s, |e| {
            e.write_ack(mac(remote)?, kind(mode)?, input(data, len)?)
                .map_err(status)
        })
    }
}

/// Copies the latest received acknowledgement payload for `remote` and `mode` into `data`.
///
/// On [`DN_OK`], copies the acknowledgement payload into `data[..*written]` and sets `*written`.
/// Returns [`DN_EMPTY`] if no acknowledgement payload has arrived, [`DN_TOO_SMALL`] if `len` is
/// too small, [`DN_INVALID`] if `s`/`written` is null/misaligned, `remote`/`mode` is invalid, or
/// `data` is null with `len > 0`, or [`DN_STATE`] if `s` is inactive (without modifying `*written`
/// or `data`).
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `written` must point to a writable `u16` (may be uninitialized on
///   entry).
/// - When `len > 0`, `data` must point to `len` writable bytes (`data` may be null only when
///   `len == 0`; bytes may be uninitialized on entry, and only `data[..*written]` is guaranteed
///   initialized on [`DN_OK`]).
/// - `s`, `data`, and `written` must be pairwise disjoint for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_read_ack(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    data: *mut u8,
    len: u16,
    written: *mut u16,
) -> i32 {
    if !valid(written) {
        return DN_INVALID;
    }
    let out_buf = match OutputBuffer::new(data, usize::from(len)) {
        Ok(buf) => buf,
        Err(err) => return err,
    };
    // SAFETY: Caller upholds the live, serialized `s` and writable, disjoint `written`/`data` contract.
    unsafe {
        engine(s, |e| {
            // SAFETY: `written` was validated non-null and aligned and is writable and disjoint from `s`.
            written.write(0);
            let bytes = e.ack_input(mac(remote)?, kind(mode)?).ok_or(DN_EMPTY)?;
            // SAFETY: `out_buf` is valid for `len` writable bytes and disjoint from `s`.
            let copied = out_buf.write_from(bytes)?;
            // SAFETY: `written` is valid, aligned, writable, and disjoint from `s`.
            written.write(copied as u16);
            Ok(())
        })
    }
}

/// Peeks the next pending outbound CAN frame and transmission completion token.
///
/// On [`DN_OK`], writes the frame to `*out` and, when `token` is non-null, writes its completion
/// token to `*token`. Returns [`DN_EMPTY`] when no outbound frame is pending, [`DN_INVALID`] if
/// `s`/`out` is null/misaligned or `token` is non-null and misaligned, or [`DN_STATE`] if `s` is
/// inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnCanFrame`] (may be uninitialized
///   on entry).
/// - If non-null and aligned, `token` must point to a writable `u32` (may be uninitialized on
///   entry); pass null if completion tokens are not tracked.
/// - `s`, `out`, and (when non-null) `token` must be pairwise disjoint for the duration of the
///   call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_pending_tx(
    s: *mut DnScannerStorage,
    out: *mut DnCanFrame,
    token: *mut u32,
) -> i32 {
    if !valid(out) || (!token.is_null() && !valid(token)) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `s` and writable, disjoint output contract.
    unsafe {
        engine(s, |e| {
            let (id, frame) = e.pending_transmission().ok_or(DN_EMPTY)?;
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
            out.write(frame.into());
            if !token.is_null() {
                // SAFETY: `token` is non-null, aligned, writable, and disjoint from `s` and `out`.
                token.write(id);
            }
            Ok(())
        })
    }
}

/// Reports completion or cancellation of the pending scanner transmission identified by `token`.
///
/// Pass `sent = 1` when transmitted or `sent = 0` when cancelled for retry. Returns [`DN_OK`] on
/// success, [`DN_INVALID`] if `sent` is not `0`/`1` or `s` is null/misaligned, or [`DN_STATE`] if
/// `s` is inactive or `token` does not match the currently pending frame.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_tx_complete(
    s: *mut DnScannerStorage,
    token: u32,
    sent: u8,
) -> i32 {
    let outcome = match sent {
        0 => TxOutcome::Retry,
        1 => TxOutcome::Sent,
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            if e.complete_transmission(token, outcome) {
                Ok(())
            } else {
                Err(DN_STATE)
            }
        })
    }
}

/// Local CIP Identity metadata for the scanner's local responder (`dn_scanner_identity_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnScannerIdentity {
    /// Scanner CIP Identity Serial Number (`0x01/1/6`).
    pub serial_number: u32,
    /// ODVA CIP Vendor ID (`0x01/1/1`).
    pub vendor_id: u16,
    /// CIP Device Type (`0x01/1/2`).
    pub device_type: u16,
    /// Vendor-assigned CIP Product Code (`0x01/1/3`).
    pub product_code: u16,
    /// CIP Identity Major Revision (`0x01/1/4` byte 0).
    pub major_revision: u8,
    /// CIP Identity Minor Revision (`0x01/1/4` byte 1).
    pub minor_revision: u8,
}

/// Configures the scanner's local CIP Identity attributes for configuration-tool access.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s`/`identity` is null/misaligned,
/// `name_len > 32`, `name` is null with `name_len > 0`, or `name[..name_len]` is not valid UTF-8,
/// or [`DN_STATE`] if `s` is inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `identity` must point to an initialized [`DnScannerIdentity`]
///   disjoint from `s` for the duration of the call.
/// - When `name_len > 0`, `name` must point to `name_len` initialized, readable bytes disjoint
///   from `s` for the duration of the call (`name` may be null only when `name_len == 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_set_identity(
    s: *mut DnScannerStorage,
    identity: *const DnScannerIdentity,
    name: *const u8,
    name_len: u8,
) -> i32 {
    use devicenet_core::protocol::identity_status;
    use devicenet_host::local::LocalIdentity;
    if !valid(identity) || usize::from(name_len) > identity_status::MAX_PRODUCT_NAME_LEN {
        return DN_INVALID;
    }
    // SAFETY: `identity` was validated non-null and aligned and points to an initialized `DnScannerIdentity`.
    let c = unsafe { identity.read() };
    // SAFETY: Caller upholds the live, serialized `s` and readable `name[..name_len]` contract.
    unsafe {
        engine(s, |scanner| {
            let identity = LocalIdentity {
                serial_number: c.serial_number,
                vendor_id: c.vendor_id,
                device_type: c.device_type,
                product_code: c.product_code,
                major_revision: c.major_revision,
                minor_revision: c.minor_revision,
            };
            let name =
                core::str::from_utf8(input(name, u16::from(name_len))?).map_err(|_| DN_INVALID)?;
            scanner.configure_local(identity, name).map_err(status)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanner_slot_fits_10k_and_tagged_tx_and_peek_len_work() {
        assert!(mem::size_of::<ScannerSlot>() <= CAPACITY);
        assert!(mem::align_of::<ScannerSlot>() <= mem::align_of::<DnScannerStorage>());

        let mut storage = DnScannerStorage {
            bytes: [0; CAPACITY],
        };
        let mut frame = DnCanFrame {
            id: 0,
            len: 0,
            data: [0; 8],
        };
        let mut token = 0u32;
        let mut len = 0u16;
        // SAFETY: All storage and output pointers are stack-owned, aligned, and disjoint.
        unsafe {
            assert_eq!(dn_scanner_init(&mut storage, CAPACITY, 1), DN_OK);
            assert_eq!(
                dn_scanner_start_network(&mut storage, 0x1234, 0x5678_9abc),
                DN_OK
            );
            assert_eq!(
                dn_scanner_pending_tx(&mut storage, &mut frame, &mut token),
                DN_OK
            );
            assert_eq!(dn_scanner_add(&mut storage, 2, 100, 500), DN_OK);
            assert_eq!(
                dn_scanner_peek_response_len(&mut storage, 2, &mut len),
                DN_EMPTY
            );
            assert_eq!(
                dn_scanner_peek_response_len(&mut storage, 3, &mut len),
                DN_HOST_UNKNOWN
            );
            // Reset network retires old token
            assert_eq!(dn_scanner_reset_network(&mut storage), DN_OK);
            assert_eq!(dn_scanner_tx_complete(&mut storage, token, 1), DN_STATE);
            assert_eq!(dn_scanner_deinit(&mut storage), DN_OK);
        }
    }

    #[test]
    fn scanner_output_apis_reject_inactive_storage_without_touching_outputs() {
        let mut storage = DnScannerStorage {
            bytes: [0; CAPACITY],
        };
        let mut uninit_buf = MaybeUninit::<[u8; 64]>::uninit();
        let mut written = 0x55aa_u16;
        let mut res = DnScannerResult {
            length: 42,
            general: 7,
            additional: 9,
        };
        // SAFETY: Inactive storage must return `DN_STATE` without writing `written`, `res`, or `uninit_buf`.
        unsafe {
            assert_eq!(
                dn_scanner_read_input(
                    &mut storage,
                    2,
                    2,
                    uninit_buf.as_mut_ptr().cast(),
                    64,
                    &mut written,
                ),
                DN_STATE
            );
            assert_eq!(
                dn_scanner_read_ack(
                    &mut storage,
                    2,
                    16,
                    uninit_buf.as_mut_ptr().cast(),
                    64,
                    &mut written,
                ),
                DN_STATE
            );
            assert_eq!(
                dn_scanner_take_response(
                    &mut storage,
                    2,
                    uninit_buf.as_mut_ptr().cast(),
                    64,
                    &mut res,
                ),
                DN_STATE
            );
            assert_eq!(dn_scanner_last_error(&mut storage, 2, &mut res), DN_STATE);
        }
        assert_eq!(written, 0x55aa);
        assert_eq!((res.length, res.general, res.additional), (42, 7, 9));
    }
}
