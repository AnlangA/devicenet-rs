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
    pub interval_ms: u32,
    pub inhibit_ms: u32,
    pub reply_timeout_ms: u32,
    pub input_watchdog_ms: u32,
    pub input_size: u16,
    pub output_size: u16,
    pub remote: u8,
    pub mode: u8,
    pub flags: u8,
    pub multicast_group: u8,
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
    pub length: u16,
    pub general: u8,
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
/// # Safety
/// Zero-initialized aligned storage and serialized access per `include/devicenet_host.h`.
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
/// # Safety
/// Storage must be live and serialized.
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
/// # Safety
/// Storage must be live and serialized.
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
/// # Safety
/// Storage must be live and serialized.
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
/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_remove(s: *mut DnScannerStorage, remote: u8) -> i32 {
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, |e| e.remove(mac(remote)?).map_err(status)) }
}

/// Queries the lifecycle status (`DN_PEER_*`) of managed peer `remote`.
///
/// # Safety
/// Storage and `out` must be valid and disjoint.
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
/// # Safety
/// Storage and `cfg` must be valid and disjoint.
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
/// # Safety
/// Storage and `out` must be valid and disjoint.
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
/// # Safety
/// Storage must be live; `data` may be NULL if `len == 0`.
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
/// # Safety
/// Storage and `written` must be valid and disjoint; `data` may be NULL if `len == 0`.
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
/// # Safety
/// Storage and `request` must be valid and disjoint; `data` may be NULL if `len == 0`.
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
/// # Safety
/// Storage and `out_len` must be valid and disjoint.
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
/// # Safety
/// Storage and `out` must be valid and disjoint; `data` may be NULL if `len == 0`.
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
/// # Safety
/// Storage and `frame` must be valid and disjoint.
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
/// # Safety
/// Storage must be live and serialized.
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

/// Queries the next monotonic millisecond deadline at which `dn_scanner_on_time` should run.
///
/// # Safety
/// Storage and `out` must be valid and disjoint.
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
/// # Safety
/// Storage and `out` must be valid and disjoint.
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
/// # Safety
/// Storage must be live and serialized.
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
/// # Safety
/// Storage and `out` must be valid and disjoint.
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
/// # Safety
/// Storage must be live and serialized.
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
/// # Safety
/// Storage must be live and serialized.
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
/// # Safety
/// Storage must be live and serialized.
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
/// # Safety
/// Storage must be live; `data` may be NULL if `len == 0`.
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
/// # Safety
/// Storage and `written` must be valid and disjoint; `data` may be NULL if `len == 0`.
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
/// # Safety
/// Storage and `out` must be valid and disjoint; `token` may be NULL if the caller does not
/// track transmission completion tokens.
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
/// # Safety
/// Storage must be live and serialized.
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
    pub serial_number: u32,
    pub vendor_id: u16,
    pub device_type: u16,
    pub product_code: u16,
    pub major_revision: u8,
    pub minor_revision: u8,
}

/// Configures the scanner's local CIP Identity attributes for configuration-tool access.
///
/// # Safety
/// Storage and `identity` must be valid and disjoint; `name` may be NULL if `name_len == 0`.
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
