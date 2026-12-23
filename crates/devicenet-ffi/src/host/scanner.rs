//! Multi-peer scheduled scanner and configuration-tool proxy ABI.

use super::{DN_HOST_DUPLICATE, DN_HOST_FULL, DN_HOST_UNKNOWN, session::DnSessionResult};
use crate::{
    DN_BUSY, DN_CONFLICT, DN_EMPTY, DN_INVALID, DN_NET_AWAITING_IDENTITY, DN_NET_CHECKING,
    DN_NET_FAULT, DN_NET_ONLINE, DN_OK, DN_STATE, DN_TOO_LARGE, DN_TOO_SMALL, DnCanFrame,
    DnNetState, DnRequest, DnStatus, DnTxToken, OutputBuffer, read_input_slice, slot::FfiSlot,
    valid,
};
use core::fmt;
use devicenet_core::protocol::connection;
use devicenet_core::{Identity, MacId, NetworkState, Node, TxCompletion, TxOutcome, TxToken};
use devicenet_host::{
    ClientError, LinkState,
    io::{
        AckPolicy, AckSizes, IoChannelConfig, IoError, IoFault, IoKind, IoMode, IoStatus,
        StrobeOutput, TriggerDirection,
    },
    scanner::{PeerConfig, PeerStatus, Scanner, ScannerError},
};

/// Maximum managed remote peers per [`DnScannerStorage`] instance (`4`).
pub const DN_SCANNER_PEERS: usize = 4;
/// Maximum scheduled I/O channels per [`DnScannerStorage`] instance (`8`).
pub const DN_SCANNER_CHANNELS: usize = 8;
/// Maximum explicit message body bytes per scanner endpoint (`128`).
pub const DN_SCANNER_EXPLICIT_BYTES: usize = 128;
/// Maximum I/O image bytes per scanner channel (`32`).
pub const DN_SCANNER_IO_BYTES: usize = 32;
/// Maximum concurrent configuration-tool proxy sessions per owned Group 2 peer (`2`).
pub const DN_SCANNER_TOOLS: usize = 2;
/// Maximum COS/Cyclic acknowledgement payload bytes per channel (`16`).
pub const DN_SCANNER_ACK_BYTES: usize = 16;

type Engine = Scanner<
    DN_SCANNER_PEERS,
    DN_SCANNER_CHANNELS,
    DN_SCANNER_EXPLICIT_BYTES,
    DN_SCANNER_IO_BYTES,
    DN_SCANNER_TOOLS,
    DN_SCANNER_ACK_BYTES,
>;

/// Byte size of [`DnScannerStorage`] (`10240` bytes, 8-byte aligned).
pub const DN_SCANNER_STORAGE_BYTES: usize = 10240;
/// Backing `uint64_t` word count of [`DnScannerStorage`] (`1280`).
pub const DN_SCANNER_STORAGE_WORDS: usize = 1280;

const _: () = assert!(
    DN_SCANNER_STORAGE_WORDS * 8 == DN_SCANNER_STORAGE_BYTES,
    "DN_SCANNER_STORAGE_WORDS * 8 must equal DN_SCANNER_STORAGE_BYTES"
);

const LIVE: u32 = u32::from_le_bytes(*b"DNSC");

/// Opaque, 8-byte-aligned caller-owned storage for the multi-peer `Scanner` (`dn_scanner_storage_t`).
///
/// Zero-initialize before first use (`DN_STORAGE_INIT`), pass `sizeof(dn_scanner_storage_t)` to
/// [`dn_scanner_init`], keep at a fixed address while live, and serialize all calls until
/// [`dn_scanner_deinit`] returns [`DN_OK`].
///
/// Rust callers must use `MaybeUninit::<DnScannerStorage>::zeroed()` and pass its
/// `as_mut_ptr()`. Never call `assume_init` on this storage. Internal padding may
/// remain uninitialized after a failed initialization or deinitialization.
#[repr(C)]
pub struct DnScannerStorage {
    /// Opaque backing words. After zero-initialization, never read, modify or copy them directly.
    pub words: [u64; DN_SCANNER_STORAGE_WORDS],
}

impl fmt::Debug for DnScannerStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DnScannerStorage").finish_non_exhaustive()
    }
}

type ScannerSlot = FfiSlot<Engine, LIVE>;

const _: () = ScannerSlot::assert_fits::<DnScannerStorage>();

/// COS/Cyclic I/O flag: require explicit acknowledgements (`0x01`).
pub const DN_IO_FLAG_ACKNOWLEDGED: u8 = 1;
/// COS/Cyclic I/O flag: scanner produces Instance 2 outputs in addition to consuming inputs (`0x02`).
pub const DN_IO_FLAG_PRODUCE: u8 = 2;
const DN_IO_FLAGS_MASK: u8 = DN_IO_FLAG_ACKNOWLEDGED | DN_IO_FLAG_PRODUCE;

/// Managed peer lifecycle state code (`dn_peer_state_t`, `DN_PEER_*`).
pub type DnPeerState = u8;

/// Peer has not started discovery or link is offline (`0`).
pub const DN_PEER_OFFLINE: DnPeerState = 0;
/// Probing peer via UCMM Open to classify UCMM vs. Group 2 Only (`1`).
pub const DN_PEER_DISCOVERING: DnPeerState = 1;
/// Allocating predefined master/slave connection set (`2`).
pub const DN_PEER_ALLOCATING: DnPeerState = 2;
/// Configuring initial Connection Object attributes (EPR, inhibit, multicast ID) (`3`).
pub const DN_PEER_CONFIGURING: DnPeerState = 3;
/// Peer is online via Group 2 Only predefined connections (`4`).
pub const DN_PEER_GROUP2_ONLINE: DnPeerState = 4;
/// Peer is online via dynamic UCMM explicit connection (`5`).
pub const DN_PEER_UCMM_ONLINE: DnPeerState = 5;
/// Peer faulted and is releasing or waiting to retry (`6`).
pub const DN_PEER_RECOVERING: DnPeerState = 6;
/// Graceful peer removal is in progress (`7`).
pub const DN_PEER_REMOVING: DnPeerState = 7;

/// Scheduled I/O channel health state code (`dn_io_state_t`, `DN_IO_STATE_*`).
pub type DnIoState = u8;

/// Channel is actively scheduled and healthy (`0`).
pub const DN_IO_STATE_ACTIVE: DnIoState = 0;
/// Channel is suspended while the peer recovers or link is offline (`1`).
pub const DN_IO_STATE_SUSPENDED: DnIoState = 1;
/// Consumed input watchdog expired (`2`).
pub const DN_IO_STATE_INPUT_TIMEOUT: DnIoState = 2;
/// Poll, Bit-Strobe, or COS/Cyclic acknowledgement response timed out (`3`).
pub const DN_IO_STATE_RESPONSE_TIMEOUT: DnIoState = 3;

/// Scheduled I/O channel configuration (`dn_io_config_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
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
    /// Predefined I/O allocation choice bit (`DN_DN_ALLOC_POLL`, `DN_DN_ALLOC_BIT_STROBE`,
    /// `DN_DN_ALLOC_MULTICAST_POLL`, `DN_DN_ALLOC_COS`, or `DN_DN_ALLOC_CYCLIC`).
    pub mode: u8,
    /// Optional COS/Cyclic bitmask (`DN_IO_FLAG_ACKNOWLEDGED | DN_IO_FLAG_PRODUCE`).
    pub flags: u8,
    /// Multicast Poll group MAC ID (`0..=63`); used when `mode == DN_DN_ALLOC_MULTICAST_POLL`.
    pub multicast_group: u8,
    /// Maximum retransmission retries for acknowledged COS/Cyclic productions.
    pub ack_retries: u8,
}

fn mac(v: u8) -> Result<MacId, DnStatus> {
    MacId::new(v).ok_or(DN_INVALID)
}

fn kind(v: u8) -> Result<IoKind, DnStatus> {
    match v {
        connection::ALLOC_POLL => Ok(IoKind::Poll),
        connection::ALLOC_BIT_STROBE => Ok(IoKind::BitStrobe),
        connection::ALLOC_MULTICAST_POLL => Ok(IoKind::MulticastPoll),
        connection::ALLOC_COS => Ok(IoKind::ChangeOfState),
        connection::ALLOC_CYCLIC => Ok(IoKind::Cyclic),
        _ => Err(DN_INVALID),
    }
}

impl DnIoConfig {
    fn decode(self) -> Result<IoChannelConfig, DnStatus> {
        if self.flags & !DN_IO_FLAGS_MASK != 0 {
            return Err(DN_INVALID);
        }
        let ack = if self.flags & DN_IO_FLAG_ACKNOWLEDGED != 0 {
            AckPolicy::Acknowledged {
                retries: self.ack_retries,
            }
        } else {
            AckPolicy::Unacknowledged
        };
        let direction = if self.flags & DN_IO_FLAG_PRODUCE != 0 {
            TriggerDirection::Bidirectional
        } else {
            TriggerDirection::InputOnly
        };
        let mode = match kind(self.mode)? {
            IoKind::Poll => IoMode::Poll,
            IoKind::BitStrobe => IoMode::BitStrobe,
            IoKind::MulticastPoll => IoMode::MulticastPoll {
                group: mac(self.multicast_group)?,
            },
            IoKind::ChangeOfState => IoMode::ChangeOfState { ack, direction },
            IoKind::Cyclic => IoMode::Cyclic { ack, direction },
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
        })
    }
}

/// Explicit response or error metadata (`dn_scanner_result_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnScannerResult {
    /// Payload bytes copied on [`DN_OK`], or required byte count on [`DN_TOO_SMALL`].
    pub length: u16,
    /// CIP General Status byte on [`DN_REMOTE_ERROR`](crate::DN_REMOTE_ERROR), or fragment ACK status on
    /// [`DN_FRAGMENT_REJECTED`](crate::DN_FRAGMENT_REJECTED).
    pub general: u8,
    /// Additional status on [`DN_REMOTE_ERROR`](crate::DN_REMOTE_ERROR) (`0xFF` if absent, Vol. 3 §2-7.3.4).
    pub additional: u8,
}

impl DnScannerResult {
    fn protocol_error(error: ClientError) -> (Self, DnStatus) {
        let session = DnSessionResult::client_error(error);
        let meta = Self {
            length: session.length,
            general: session.general,
            additional: session.additional,
        };
        (meta, session.status)
    }
}

fn status(err: ScannerError) -> DnStatus {
    match err {
        ScannerError::Full => DN_HOST_FULL,
        ScannerError::Duplicate => DN_HOST_DUPLICATE,
        ScannerError::Unknown => DN_HOST_UNKNOWN,
        ScannerError::Busy => DN_BUSY,
        ScannerError::Offline => DN_STATE,
        ScannerError::BufferTooSmall { .. } => DN_TOO_SMALL,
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
    call: impl FnOnce(&mut Engine) -> Result<(), DnStatus>,
) -> DnStatus {
    // SAFETY: Caller upholds the `DnScannerStorage` lifecycle and serialization contract.
    unsafe { ScannerSlot::with(s, |engine| call(engine).map_or_else(|e| e, |()| DN_OK)) }
}

/// Converts a C caller input buffer pointer and length into an immutable byte slice.
///
/// # Safety
/// Whenever `len > 0`, `p` must point to `len` initialized readable bytes valid for lifetime `'a`.
unsafe fn input<'a>(p: *const u8, len: u16) -> Result<&'a [u8], DnStatus> {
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
pub unsafe extern "C" fn dn_scanner_init(
    s: *mut DnScannerStorage,
    bytes: usize,
    local: u8,
) -> DnStatus {
    let Ok(local) = mac(local) else {
        return DN_INVALID;
    };
    let init = |slot: &mut core::mem::MaybeUninit<Engine>| {
        let _scanner = Scanner::init_in_place(slot, local);
        Ok(())
    };
    // SAFETY: The caller supplies zeroed, serialized storage. Scanner::init_in_place
    // writes the complete Engine into this exact slot before the closure returns Ok.
    unsafe { ScannerSlot::try_init_in_place(s, bytes, init) }
}

/// Deinitializes a live `Scanner` instance and marks its storage reusable.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` is null/misaligned, or [`DN_STATE`] if `s`
/// does not hold a live scanner.
///
/// # Safety
///
/// - If non-null and aligned, `s` must point to caller-owned [`DnScannerStorage`] whose
///   lifecycle marker is initialized (zeroed before first use or managed by this crate).
/// - Access to `s` must be externally serialized (no concurrent calls across threads/ISRs).
/// - Pending CAN driver transmit completions must be retired before deinitializing or reusing `s`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_deinit(s: *mut DnScannerStorage) -> DnStatus {
    // SAFETY: Caller upholds the `DnScannerStorage` lifecycle and serialization contract.
    unsafe { ScannerSlot::deinit(s) }
}

/// Sets whether the scanner's local CAN link is admitted online (`1`) or offline (`0`).
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `online` is not `0`/`1` or `s` is
/// null/misaligned, [`DN_BUSY`] if built-in duplicate-MAC admission via
/// [`dn_scanner_start_network`] is active, or [`DN_STATE`] if `s` is inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_link(s: *mut DnScannerStorage, online: u8) -> DnStatus {
    let state = match online {
        0 => LinkState::Offline,
        1 => LinkState::Online,
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, |e| e.set_link_state(state).map_err(status)) }
}

/// Adds a remote peer to the scanner's managed scan list.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `remote > 63`, equals local MAC, timers are
/// zero, or `s` is null/misaligned, [`DN_STATE`] if `s` is inactive, [`DN_HOST_DUPLICATE`] if
/// `remote` is already present, or [`DN_HOST_FULL`] if the 4-peer scan list is full.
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
) -> DnStatus {
    let Ok(remote) = mac(remote) else {
        return DN_INVALID;
    };
    if retry_ms == 0 || heartbeat_ms == 0 {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            e.add(
                remote,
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
/// [`DN_STATE`] if `s` is inactive, [`DN_HOST_UNKNOWN`] if `remote` is not registered, or
/// [`DN_CONFLICT`] if other peers still depend on a multicast anchor at `remote`.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_remove(s: *mut DnScannerStorage, remote: u8) -> DnStatus {
    let Ok(remote) = mac(remote) else {
        return DN_INVALID;
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, |e| e.remove(remote).map_err(status)) }
}

/// Queries the lifecycle status ([`DnPeerState`], `DN_PEER_*`) of managed peer `remote`.
///
/// Writes `0` (Offline) through `7` (Removing) to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if
/// `remote > 63` or `s`/`out` is null/misaligned, [`DN_STATE`] if `s` is inactive, or
/// [`DN_HOST_UNKNOWN`] if `remote` is not registered.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnPeerState`] (may be uninitialized
///   on entry) disjoint from `s` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_status(
    s: *mut DnScannerStorage,
    remote: u8,
    out: *mut DnPeerState,
) -> DnStatus {
    let Ok(remote) = mac(remote) else {
        return DN_INVALID;
    };
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |e: &mut Engine| {
        let code = match e.status(remote).ok_or(DN_HOST_UNKNOWN)? {
            PeerStatus::Offline => DN_PEER_OFFLINE,
            PeerStatus::Discovering => DN_PEER_DISCOVERING,
            PeerStatus::Allocating => DN_PEER_ALLOCATING,
            PeerStatus::Configuring => DN_PEER_CONFIGURING,
            PeerStatus::OnlineGroup2 => DN_PEER_GROUP2_ONLINE,
            PeerStatus::OnlineUcmm => DN_PEER_UCMM_ONLINE,
            PeerStatus::Recovering => DN_PEER_RECOVERING,
            PeerStatus::Removing => DN_PEER_REMOVING,
            _ => return Err(DN_INVALID),
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
        unsafe { out.write(code) };
        Ok(())
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, op) }
}

/// Configures a scheduled I/O channel (`Poll`, `Bit-Strobe`, `Multicast Poll`, `COS`, or `Cyclic`).
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s`/`cfg` is null/misaligned or any config
/// field is out of range, [`DN_STATE`] if `s` is inactive, [`DN_HOST_UNKNOWN`] if `cfg.remote` is
/// not managed, [`DN_HOST_FULL`] if the 8-channel table is full, [`DN_CONFLICT`]/[`DN_HOST_DUPLICATE`]
/// on conflicting channel configuration, or [`DN_BUSY`] if the peer is already allocating or online.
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
) -> DnStatus {
    if !valid(cfg) {
        return DN_INVALID;
    }
    // SAFETY: `cfg` was validated non-null and aligned and points to an initialized `DnIoConfig`.
    let decoded = match unsafe { cfg.read() }.decode() {
        Ok(decoded) => decoded,
        Err(err) => return err,
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, |e| e.configure_io(decoded).map_err(status)) }
}

/// Queries the status ([`DnIoState`], `DN_IO_STATE_*`) of an I/O channel for `remote` and `mode`.
///
/// Writes `0` (Active), `1` (Suspended), `2` (`InputTimeout`), or `3` (`ResponseTimeout`) to `*out`
/// on [`DN_OK`]. Returns [`DN_INVALID`] if `s`/`out` is null/misaligned or `remote`/`mode` is
/// invalid, [`DN_STATE`] if `s` is inactive, or [`DN_HOST_UNKNOWN`] if no matching channel exists.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnIoState`] (may be uninitialized
///   on entry) disjoint from `s` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_io_status(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    out: *mut DnIoState,
) -> DnStatus {
    let (Ok(remote), Ok(io_kind)) = (mac(remote), kind(mode)) else {
        return DN_INVALID;
    };
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |e: &mut Engine| {
        let code = match e.io_status(remote, io_kind).ok_or(DN_HOST_UNKNOWN)? {
            IoStatus::Active => DN_IO_STATE_ACTIVE,
            IoStatus::Suspended => DN_IO_STATE_SUSPENDED,
            IoStatus::TimedOut(IoFault::InputTimeout) => DN_IO_STATE_INPUT_TIMEOUT,
            IoStatus::TimedOut(IoFault::ResponseTimeout) => DN_IO_STATE_RESPONSE_TIMEOUT,
            _ => return Err(DN_INVALID),
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
        unsafe { out.write(code) };
        Ok(())
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, op) }
}

/// Updates the produced I/O output image for `remote` and `mode`.
///
/// For Bit-Strobe members, use [`dn_scanner_write_bit_strobe`] and
/// [`dn_scanner_set_bit_strobe_idle`].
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
) -> DnStatus {
    let (Ok(remote), Ok(io_kind)) = (mac(remote), kind(mode)) else {
        return DN_INVALID;
    };
    // SAFETY: Caller guarantees `data` is readable for `len` bytes when `len > 0`.
    let payload = match unsafe { input(data, len) } {
        Ok(slice) => slice,
        Err(err) => return err,
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            e.write_output(remote, io_kind, payload).map_err(status)
        })
    }
}

/// Stages one Bit-Strobe member's single-bit output (`0` = inactive, `1` = active).
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` is null/misaligned, `remote > 63`, or
/// `active` is not `0`/`1`, [`DN_STATE`] if `s` is inactive, or [`DN_HOST_UNKNOWN`] if `remote`
/// has no established Bit-Strobe channel.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_write_bit_strobe(
    s: *mut DnScannerStorage,
    remote: u8,
    active: u8,
) -> DnStatus {
    let Ok(remote) = mac(remote) else {
        return DN_INVALID;
    };
    let state = match active {
        0 => StrobeOutput::Inactive,
        1 => StrobeOutput::Active,
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, |e| e.write_bit_strobe(remote, state).map_err(status)) }
}

/// Places the shared Bit-Strobe command group into zero-length idle mode (Vol. 3 §3-10.2).
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s` is null/misaligned, or [`DN_STATE`] if `s`
/// is inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_set_bit_strobe_idle(s: *mut DnScannerStorage) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            e.set_bit_strobe_idle();
            Ok(())
        })
    }
}

/// Copies the latest consumed I/O input image for `remote` and `mode` into `data`.
///
/// On [`DN_OK`], copies the input image into `data[..*written]` and sets `*written`. On
/// [`DN_TOO_SMALL`], writes the required byte length into `*written` without modifying `data`.
/// Returns [`DN_EMPTY`] if no input image is available, [`DN_INVALID`] if `s`/`written` is
/// null/misaligned, `remote`/`mode` is invalid, or `data` is null with `len > 0`, or
/// [`DN_STATE`] if `s` is inactive (without modifying `*written` or `data`).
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
) -> DnStatus {
    let (Ok(remote), Ok(io_kind)) = (mac(remote), kind(mode)) else {
        return DN_INVALID;
    };
    if !valid(written) {
        return DN_INVALID;
    }
    let out_buf = match OutputBuffer::new(data, usize::from(len)) {
        Ok(buf) => buf,
        Err(err) => return err,
    };
    let op = |e: &mut Engine| {
        let bytes = e.input(remote, io_kind).ok_or(DN_EMPTY)?;
        let required = u16::try_from(bytes.len()).map_err(|_err| DN_TOO_LARGE)?;
        if bytes.len() > out_buf.len() {
            // SAFETY: `written` was validated non-null and aligned and is writable and disjoint from `s`.
            unsafe { written.write(required) };
            return Err(DN_TOO_SMALL);
        }
        // SAFETY: `bytes.len() <= out_buf.len()` and `out_buf` is disjoint from `s`.
        let _ = unsafe { out_buf.write_from(bytes) }?;
        // SAFETY: `written` is valid, aligned, writable, and disjoint from `s`.
        unsafe { written.write(required) };
        Ok(())
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, op) }
}

/// Queues a connected explicit request to managed peer `remote`.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `s`/`request` is null/misaligned,
/// `remote > 63`, `request.service > 0x7F`, `request.has_attribute` is not `0`/`1`,
/// or `data` is null with `len > 0`,
/// [`DN_STATE`] if `s` is inactive or `remote` is offline, [`DN_HOST_UNKNOWN`] if `remote` is not
/// managed, [`DN_BUSY`] if an explicit transaction is already in flight for `remote`, or a
/// `DN_*` client error (such as [`DN_TOO_LARGE`]).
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
) -> DnStatus {
    let Ok(remote) = mac(remote) else {
        return DN_INVALID;
    };
    // SAFETY: The descriptor and payload are readable and disjoint from the scanner.
    let req = match unsafe { DnRequest::read_from(request, data, usize::from(len)) } {
        Ok(req) => req,
        Err(err) => return err,
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, |e| e.explicit(remote, req).map_err(status)) }
}

/// Peeks the payload byte length of a completed explicit response for `remote`.
///
/// Writes the byte length to `*out_len` on [`DN_OK`], or returns [`DN_EMPTY`] if no successful
/// explicit payload is ready, [`DN_HOST_UNKNOWN`] if `remote` is not managed, [`DN_INVALID`] if
/// `s`/`out_len` is null/misaligned or `remote > 63`, or [`DN_STATE`] if `s` is inactive.
///
/// A completed error can also return [`DN_EMPTY`] here. Poll [`dn_scanner_take_response`]
/// even in that case to consume the error before starting another request to this peer.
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
) -> DnStatus {
    let Ok(remote) = mac(remote) else {
        return DN_INVALID;
    };
    if !valid(out_len) {
        return DN_INVALID;
    }
    let op = |e: &mut Engine| {
        if e.status(remote).is_none() {
            return Err(DN_HOST_UNKNOWN);
        }
        let len = e.peek_response_len(remote).ok_or(DN_EMPTY)?;
        let len = u16::try_from(len).map_err(|_err| DN_TOO_LARGE)?;
        // SAFETY: `out_len` was validated non-null and aligned and is writable and disjoint from `s`.
        unsafe { out_len.write(len) };
        Ok(())
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, op) }
}

/// Consumes a completed explicit response for `remote` into `data` and `out`.
///
/// Returns [`DN_OK`] on success with `data[..out->length]` populated, [`DN_EMPTY`] if no response
/// is ready, [`DN_TOO_SMALL`] with `out->length` set to the required size without consuming the
/// response, [`DN_INVALID`] if `s`/`out` is null/misaligned, `remote > 63`, or `data` is null
/// with `len > 0`, [`DN_STATE`] if `s` is inactive (without modifying `*out` or `data`),
/// [`DN_HOST_UNKNOWN`] if `remote` is not managed, or a negative `DN_*` protocol error (populating
/// `out->general`/`out->additional` on [`DN_REMOTE_ERROR`](crate::DN_REMOTE_ERROR) or `out->general` on
/// [`DN_FRAGMENT_REJECTED`](crate::DN_FRAGMENT_REJECTED)).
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
) -> DnStatus {
    let Ok(remote) = mac(remote) else {
        return DN_INVALID;
    };
    if !valid(out) {
        return DN_INVALID;
    }
    let out_buf = match OutputBuffer::new(data, usize::from(len)) {
        Ok(buf) => buf,
        Err(err) => return err,
    };
    let op = |e: &mut Engine| {
        // SAFETY: The caller supplies writable storage disjoint from the scanner and metadata.
        let dst = unsafe { out_buf.response_prefix(e.peek_response_len(remote)) };
        let (meta, result) = match e.take_response(remote, dst) {
            Ok(None) => return Err(DN_EMPTY),
            Err(ScannerError::Unknown) => return Err(DN_HOST_UNKNOWN),
            Ok(Some(n)) => (
                DnScannerResult {
                    length: u16::try_from(n).map_err(|_err| DN_TOO_LARGE)?,
                    ..DnScannerResult::default()
                },
                Ok(()),
            ),
            Err(ScannerError::BufferTooSmall { required }) => (
                DnScannerResult {
                    length: required,
                    ..DnScannerResult::default()
                },
                Err(DN_TOO_SMALL),
            ),
            Err(ScannerError::Protocol(error)) => {
                let (meta, code) = DnScannerResult::protocol_error(error);
                (meta, Err(code))
            }
            Err(error) => (DnScannerResult::default(), Err(status(error))),
        };
        // SAFETY: `out` is validated, writable, and disjoint from `s` and the payload.
        unsafe { out.write(meta) };
        result
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, op) }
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
) -> DnStatus {
    // SAFETY: Caller guarantees `frame` is readable for `id`, `len`, and `data[..len]` if non-null.
    let frame = match unsafe { DnCanFrame::read_from(frame) } {
        Ok(frame) => frame,
        Err(err) => return err,
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, |e| e.on_frame(&frame).map_err(|_busy| DN_BUSY)) }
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
pub unsafe extern "C" fn dn_scanner_on_time(s: *mut DnScannerStorage, now: u64) -> DnStatus {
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
pub unsafe extern "C" fn dn_scanner_next_deadline(
    s: *mut DnScannerStorage,
    out: *mut u64,
) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |e: &mut Engine| {
        let deadline = e.next_deadline().ok_or(DN_EMPTY)?;
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
        unsafe { out.write(deadline) };
        Ok(())
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, op) }
}

/// Queries the actual Expected Packet Rate reported by a peer (CIP Vol. 1 §3-4.5.9).
///
/// On [`DN_OK`], `*out` contains the negotiated period for the online connection.
/// For instance 4 only, if the last error was [`DN_WATCHDOG_CONFLICT`](crate::DN_WATCHDOG_CONFLICT),
/// writes the rejected period and returns that error. A disabled COS heartbeat
/// reports zero. [`DN_EMPTY`] indicates no available period. Other errors leave
/// `out` untouched. Instance zero, invalid MAC IDs and invalid pointers return
/// [`DN_INVALID`]. An unregistered peer returns [`DN_HOST_UNKNOWN`].
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`] contract.
/// - If non-null and aligned, `out` must point to a writable `u16` disjoint from `s`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_epr_ms(
    s: *mut DnScannerStorage,
    remote: u8,
    instance: u16,
    out: *mut u16,
) -> DnStatus {
    let Ok(remote) = mac(remote) else {
        return DN_INVALID;
    };
    if !valid(out) || instance == 0 {
        return DN_INVALID;
    }
    let op = |e: &mut Engine| {
        let (period, result) = if let Some(period) = e.negotiated_epr_ms(remote, instance) {
            (period, Ok(()))
        } else if instance == connection::INSTANCE_COS_CYCLIC
            && let Some(ClientError::WatchdogConflict { epr_ms }) = e.last_error(remote)
        {
            (epr_ms, Err(crate::DN_WATCHDOG_CONFLICT))
        } else {
            return Err(if e.status(remote).is_some() {
                DN_EMPTY
            } else {
                DN_HOST_UNKNOWN
            });
        };
        // SAFETY: The caller guarantees an aligned, writable and disjoint result.
        unsafe { out.write(period) };
        result
    };
    // SAFETY: Caller upholds the live, serialized scanner contract.
    unsafe { engine(s, op) }
}

/// Queries the last protocol error recorded for managed peer `remote`.
///
/// Returns [`DN_EMPTY`] when no error is recorded for `remote`, [`DN_HOST_UNKNOWN`] if `remote`
/// is not managed, [`DN_INVALID`] if `s`/`out` is null/misaligned or `remote > 63`, [`DN_STATE`]
/// if `s` is inactive (without touching `*out`), or the negative `DN_*` protocol error code
/// (populating `out->general`/`out->additional` on [`DN_REMOTE_ERROR`](crate::DN_REMOTE_ERROR) or `out->general` on
/// [`DN_FRAGMENT_REJECTED`](crate::DN_FRAGMENT_REJECTED)).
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
) -> DnStatus {
    let Ok(remote) = mac(remote) else {
        return DN_INVALID;
    };
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |e: &mut Engine| {
        if e.status(remote).is_none() {
            return Err(DN_HOST_UNKNOWN);
        }
        let error = e.last_error(remote).ok_or(DN_EMPTY)?;
        let (meta, code) = DnScannerResult::protocol_error(error);
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
        unsafe { out.write(meta) };
        Err(code)
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, op) }
}

/// Starts the scanner's built-in Duplicate MAC ID network-access state machine.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] for a reserved vendor ID, a zero serial
/// number or a null/misaligned `s`, or [`DN_STATE`] if `s`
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
) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, |e| e.try_start_network(vendor, serial).map_err(status)) }
}

/// Queries the scanner's network-access state ([`DnNetState`], `DN_NET_*`).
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
/// - If non-null and aligned, `out` must point to a writable [`DnNetState`] (may be uninitialized
///   on entry) disjoint from `s` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_network_state(
    s: *mut DnScannerStorage,
    out: *mut DnNetState,
) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |e: &mut Engine| {
        let code = match e.network_state().ok_or(DN_EMPTY)? {
            NetworkState::AwaitingIdentity => DN_NET_AWAITING_IDENTITY,
            NetworkState::Checking => DN_NET_CHECKING,
            NetworkState::Online => DN_NET_ONLINE,
            NetworkState::CommunicationFault => DN_NET_FAULT,
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
        unsafe { out.write(code) };
        Ok(())
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, op) }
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
pub unsafe extern "C" fn dn_scanner_bus_off(s: *mut DnScannerStorage) -> DnStatus {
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
pub unsafe extern "C" fn dn_scanner_reset_network(s: *mut DnScannerStorage) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            e.reset_network();
            Ok(())
        })
    }
}

/// Consumes a latched CIP Identity Reset (`0x05`) request received by the scanner's local server.
///
/// Writes `1` to `*out_requested` if a reset reply left the bus since the previous call, or `0`
/// otherwise. Returns [`DN_OK`] on success, [`DN_INVALID`] if `s`/`out_requested` is
/// null/misaligned, or [`DN_STATE`] if `s` is inactive.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `out_requested` must point to a writable `u8` (may be uninitialized
///   on entry) disjoint from `s` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_take_reset(
    s: *mut DnScannerStorage,
    out_requested: *mut u8,
) -> DnStatus {
    if !valid(out_requested) {
        return DN_INVALID;
    }
    let op = |e: &mut Engine| {
        let requested = u8::from(e.take_reset());
        // SAFETY: `out_requested` was validated non-null and aligned and is writable and disjoint from `s`.
        unsafe { out_requested.write(requested) };
        Ok(())
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, op) }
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
) -> DnStatus {
    let (Ok(remote), Ok(io_kind)) = (mac(remote), kind(mode)) else {
        return DN_INVALID;
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            e.configure_ack_sizes(remote, io_kind, AckSizes { produced, consumed })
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
) -> DnStatus {
    let (Ok(remote), Ok(io_kind)) = (mac(remote), kind(mode)) else {
        return DN_INVALID;
    };
    // SAFETY: Caller guarantees `data` is readable for `len` bytes when `len > 0`.
    let payload = match unsafe { input(data, len) } {
        Ok(slice) => slice,
        Err(err) => return err,
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, |e| e.write_ack(remote, io_kind, payload).map_err(status)) }
}

/// Copies the latest received acknowledgement payload for `remote` and `mode` into `data`.
///
/// On [`DN_OK`], copies the acknowledgement payload into `data[..*written]` and sets `*written`.
/// On [`DN_TOO_SMALL`], writes the required byte length into `*written` without modifying `data`.
/// Returns [`DN_EMPTY`] if no acknowledgement payload has arrived, [`DN_INVALID`] if `s`/`written`
/// is null/misaligned, `remote`/`mode` is invalid, or `data` is null with `len > 0`, or
/// [`DN_STATE`] if `s` is inactive (without modifying `*written` or `data`).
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
) -> DnStatus {
    let (Ok(remote), Ok(io_kind)) = (mac(remote), kind(mode)) else {
        return DN_INVALID;
    };
    if !valid(written) {
        return DN_INVALID;
    }
    let out_buf = match OutputBuffer::new(data, usize::from(len)) {
        Ok(buf) => buf,
        Err(err) => return err,
    };
    let op = |e: &mut Engine| {
        let bytes = e.ack_input(remote, io_kind).ok_or(DN_EMPTY)?;
        let required = u16::try_from(bytes.len()).map_err(|_err| DN_TOO_LARGE)?;
        if bytes.len() > out_buf.len() {
            // SAFETY: `written` was validated non-null and aligned and is writable and disjoint from `s`.
            unsafe { written.write(required) };
            return Err(DN_TOO_SMALL);
        }
        // SAFETY: `bytes.len() <= out_buf.len()` and `out_buf` is disjoint from `s`.
        let _ = unsafe { out_buf.write_from(bytes) }?;
        // SAFETY: `written` is valid, aligned, writable, and disjoint from `s`.
        unsafe { written.write(required) };
        Ok(())
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, op) }
}

/// Peeks the next pending outbound CAN frame and transmission completion token.
///
/// On [`DN_OK`], writes the frame to `*out` and, when `token` is non-null, writes its completion
/// token to `*token`. Returns [`DN_EMPTY`] when no outbound frame is pending, [`DN_INVALID`] if
/// `s`/`out` is null/misaligned or `token` is non-null and misaligned, or [`DN_STATE`] if `s` is
/// inactive.
///
/// A null `token` is for inspection only. Before submitting a frame to the CAN
/// driver, obtain both the frame and its token in the same call. Report the
/// driver's outcome with [`dn_scanner_tx_complete`] and that exact token.
///
/// # Safety
///
/// - `s` must satisfy the live, fixed-address, externally serialized [`DnScannerStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnCanFrame`] (may be uninitialized
///   on entry).
/// - If non-null and aligned, `token` must point to a writable [`DnTxToken`] (may be uninitialized
///   on entry).
/// - `s`, `out`, and (when non-null) `token` must be pairwise disjoint for the duration of the
///   call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_pending_tx(
    s: *mut DnScannerStorage,
    out: *mut DnCanFrame,
    token: *mut DnTxToken,
) -> DnStatus {
    if !valid(out) || (!token.is_null() && !valid(token)) {
        return DN_INVALID;
    }
    let op = |e: &mut Engine| {
        let pending = e.pending_tx().ok_or(DN_EMPTY)?;
        let frame = DnCanFrame::from(pending.frame);
        let tok = pending.token.raw();
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `s`.
        unsafe { out.write(frame) };
        if !token.is_null() {
            // SAFETY: `token` is non-null, aligned, writable, and disjoint from `s` and `out`.
            unsafe { token.write(tok) };
        }
        Ok(())
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe { engine(s, op) }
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
    token: DnTxToken,
    sent: u8,
) -> DnStatus {
    let outcome = match sent {
        0 => TxOutcome::Retry,
        1 => TxOutcome::Sent,
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |e| {
            match e.complete_tx(TxToken::from_raw(token), outcome) {
                TxCompletion::Applied => Ok(()),
                TxCompletion::Stale => Err(DN_STATE),
            }
        })
    }
}

/// Local CIP Identity metadata for the scanner's local responder (`dn_scanner_identity_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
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
/// `name` is null with `name_len > 0`, the UTF-8 input exceeds 64 bytes,
/// is invalid UTF-8, cannot be represented in 32 ISO-8859-1 octets, or
/// the supplied Identity violates CIP Vol. 1 §§5A-2.3.1.1–6 or conflicts
/// with an active managed network, or [`DN_STATE`] if `s`
/// is inactive.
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
) -> DnStatus {
    if !valid(identity) || usize::from(name_len) > crate::MAX_NAME_UTF8_BYTES {
        return DN_INVALID;
    }
    // SAFETY: Caller guarantees `name` is readable for `name_len` bytes when `name_len > 0`.
    let raw_name = match unsafe { input(name, u16::from(name_len)) } {
        Ok(slice) => slice,
        Err(err) => return err,
    };
    let Ok(name_str) = core::str::from_utf8(raw_name) else {
        return DN_INVALID;
    };
    // SAFETY: `identity` was validated non-null and aligned and points to an initialized `DnScannerIdentity`.
    let c = unsafe { identity.read() };
    let local_identity = Identity {
        serial_number: c.serial_number,
        vendor_id: c.vendor_id,
        device_type: c.device_type,
        product_code: c.product_code,
        major_revision: c.major_revision,
        minor_revision: c.minor_revision,
    };
    // SAFETY: Caller upholds the live, serialized `s` contract.
    unsafe {
        engine(s, |scanner| {
            scanner
                .configure_local(local_identity, name_str)
                .map_err(status)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{self, MaybeUninit};

    const fn empty_scanner() -> DnScannerStorage {
        DnScannerStorage {
            words: [0; DN_SCANNER_STORAGE_BYTES / 8],
        }
    }

    #[test]
    fn scanner_error_metadata_preserves_wire_codes() {
        use devicenet_core::ExplicitError;

        for (general, additional) in [(0x14, 0xFF), (0x09, 0x02), (0xD0, 0x00)] {
            let remote = ExplicitError::from_codes(general, additional).expect("nonzero status");
            let (meta, status) = DnScannerResult::protocol_error(ClientError::Remote(remote));
            assert_eq!(status, crate::DN_REMOTE_ERROR, "remote error status");
            assert_eq!(
                (meta.length, meta.general, meta.additional),
                (0, general, additional),
                "a missing additional code and a vendor's zero must remain distinct"
            );
        }
        let (meta, status) =
            DnScannerResult::protocol_error(ClientError::FragmentRejected { status: 0x42 });
        assert_eq!(status, crate::DN_FRAGMENT_REJECTED, "fragment status");
        assert_eq!(
            (meta.length, meta.general, meta.additional),
            (0, 0x42, 0),
            "fragment ACK status occupies the general byte"
        );
    }

    #[test]
    fn scanner_slot_fits_10k_and_tagged_tx_and_peek_len_work() {
        assert!(
            mem::size_of::<ScannerSlot>() <= DN_SCANNER_STORAGE_BYTES,
            "ScannerSlot must fit in DN_SCANNER_STORAGE_BYTES"
        );
        assert!(
            mem::align_of::<ScannerSlot>() <= mem::align_of::<DnScannerStorage>(),
            "DnScannerStorage alignment must cover ScannerSlot"
        );

        let mut storage = empty_scanner();
        let s = &raw mut storage;
        let mut frame = DnCanFrame::default();
        let mut token = 0u32;
        let mut len = 0u16;

        // SAFETY: `s` is zero-initialized and stack-owned.
        let rc = unsafe { dn_scanner_init(s, DN_SCANNER_STORAGE_BYTES, 1) };
        assert_eq!(rc, DN_OK, "scanner init must succeed");
        // SAFETY: `s` is live.
        let rc = unsafe { dn_scanner_start_network(s, 0x1234, 0x5678_9abc) };
        assert_eq!(rc, DN_OK, "start_network must succeed");
        // SAFETY: `s` is live.
        let rc = unsafe { dn_scanner_link(s, 1) };
        assert_eq!(
            rc, DN_BUSY,
            "manual dn_scanner_link must return DN_BUSY while managed network is active"
        );
        // SAFETY: `s`, `frame`, and `token` are stack-owned and disjoint.
        let rc = unsafe { dn_scanner_pending_tx(s, &raw mut frame, &raw mut token) };
        assert_eq!(rc, DN_OK, "duplicate-MAC check frame must be pending");
        // SAFETY: `s` is live.
        let rc = unsafe { dn_scanner_add(s, 2, 100, 500) };
        assert_eq!(rc, DN_OK, "adding peer 2 must succeed");
        // SAFETY: `s` and `len` are stack-owned and disjoint.
        let rc = unsafe { dn_scanner_peek_response_len(s, 2, &raw mut len) };
        assert_eq!(rc, DN_EMPTY, "peer 2 has no response yet");
        // SAFETY: `s` and `len` are stack-owned and disjoint.
        let rc = unsafe { dn_scanner_peek_response_len(s, 3, &raw mut len) };
        assert_eq!(
            rc, DN_HOST_UNKNOWN,
            "unregistered peer 3 must return DN_HOST_UNKNOWN"
        );
        // SAFETY: `s` is live.
        let rc = unsafe { dn_scanner_reset_network(s) };
        assert_eq!(rc, DN_OK, "reset_network must succeed");
        // SAFETY: `s` is live.
        let rc = unsafe { dn_scanner_tx_complete(s, token, 1) };
        assert_eq!(
            rc, DN_STATE,
            "stale token after reset_network must return DN_STATE"
        );
        // SAFETY: `s` is live.
        let rc = unsafe { dn_scanner_deinit(s) };
        assert_eq!(rc, DN_OK, "scanner deinit must succeed");
    }

    #[test]
    fn scanner_validates_arguments_before_slot_state_and_preserves_outputs() {
        let mut storage = empty_scanner();
        let s = &raw mut storage;
        let mut uninit_buf = MaybeUninit::<[u8; 64]>::uninit();
        let buf_ptr = uninit_buf.as_mut_ptr().cast::<u8>();
        let mut written = 0x55aa_u16;
        let mut res = DnScannerResult {
            length: 42,
            general: 7,
            additional: 9,
        };
        let bad_utf8 = [0xff_u8, 0xfe];
        let ident = DnScannerIdentity::default();

        // SAFETY: Invalid MAC must be rejected before checking slot state.
        let rc = unsafe { dn_scanner_add(s, 99, 100, 500) };
        assert_eq!(rc, DN_INVALID, "invalid MAC -> DN_INVALID");
        // SAFETY: Invalid MAC must return DN_INVALID without writing outputs.
        let rc = unsafe {
            dn_scanner_read_input(s, 99, connection::ALLOC_POLL, buf_ptr, 64, &raw mut written)
        };
        assert_eq!(rc, DN_INVALID, "invalid remote MAC -> DN_INVALID");
        // SAFETY: Invalid UTF-8 product name must return DN_INVALID before DN_STATE.
        let rc = unsafe { dn_scanner_set_identity(s, &raw const ident, bad_utf8.as_ptr(), 2) };
        assert_eq!(rc, DN_INVALID, "invalid UTF-8 -> DN_INVALID");
        // SAFETY: Inactive storage must return DN_STATE without writing outputs.
        let rc = unsafe {
            dn_scanner_read_input(s, 2, connection::ALLOC_POLL, buf_ptr, 64, &raw mut written)
        };
        assert_eq!(rc, DN_STATE, "inactive read_input -> DN_STATE");
        // SAFETY: Inactive storage must return DN_STATE without writing outputs.
        let rc = unsafe {
            dn_scanner_read_ack(s, 2, connection::ALLOC_COS, buf_ptr, 64, &raw mut written)
        };
        assert_eq!(rc, DN_STATE, "inactive read_ack -> DN_STATE");
        // SAFETY: Inactive storage must return DN_STATE without writing outputs.
        let rc = unsafe { dn_scanner_take_response(s, 2, buf_ptr, 64, &raw mut res) };
        assert_eq!(rc, DN_STATE, "inactive take_response -> DN_STATE");
        // SAFETY: Inactive storage must return DN_STATE without writing outputs.
        let rc = unsafe { dn_scanner_last_error(s, 2, &raw mut res) };
        assert_eq!(rc, DN_STATE, "inactive last_error -> DN_STATE");

        assert_eq!(
            written, 0x55aa,
            "failed read_input/ack must not touch written"
        );
        assert_eq!(
            (res.length, res.general, res.additional),
            (42, 7, 9),
            "failed take_response/last_error must not touch res"
        );
    }

    fn complete_scanner_tx(s: *mut DnScannerStorage) {
        let mut frame = DnCanFrame::default();
        let mut token = 0u32;
        // SAFETY: `s`, `frame`, and `token` are stack-owned and disjoint.
        let rc = unsafe { dn_scanner_pending_tx(s, &raw mut frame, &raw mut token) };
        assert_eq!(rc, DN_OK, "pending scanner TX must exist");
        // SAFETY: `s` is live.
        let rc = unsafe { dn_scanner_tx_complete(s, token, 1) };
        assert_eq!(rc, DN_OK, "completing scanner TX must succeed");
    }

    #[test]
    fn scanner_take_reset_reports_manual_identity_reset() {
        let mut storage = empty_scanner();
        let s = &raw mut storage;
        let ident = DnScannerIdentity {
            serial_number: 42,
            vendor_id: 0x1234,
            device_type: 12,
            product_code: 1,
            major_revision: 1,
            minor_revision: 1,
        };
        let name = b"Scanner";
        let open = DnCanFrame {
            id: 0x78a,
            len: 4,
            data: [1, 0x4b, 0, 0x30, 0, 0, 0, 0],
        };
        let reset = DnCanFrame {
            id: 0x60a,
            len: 5,
            data: [1, 0x05, 1, 1, 0, 0, 0, 0],
        };
        let mut requested = 99u8;

        // SAFETY: `s` is zero-initialized and stack-owned.
        let rc = unsafe { dn_scanner_init(s, DN_SCANNER_STORAGE_BYTES, 1) };
        assert_eq!(rc, DN_OK, "scanner init");
        // SAFETY: `s`, `ident`, and `name` are stack-owned and disjoint.
        let rc = unsafe {
            dn_scanner_set_identity(
                s,
                &raw const ident,
                name.as_ptr(),
                u8::try_from(name.len()).expect("7 fits in u8"),
            )
        };
        assert_eq!(rc, DN_OK, "set_identity");
        // SAFETY: `s` is live.
        let rc = unsafe { dn_scanner_link(s, 1) };
        assert_eq!(rc, DN_OK, "link online");
        // SAFETY: `s` and `open` are stack-owned and disjoint.
        let rc = unsafe { dn_scanner_on_frame(s, &raw const open) };
        assert_eq!(rc, DN_OK, "tool UCMM Open");
        complete_scanner_tx(s);
        // SAFETY: `s` and `reset` are stack-owned and disjoint.
        let rc = unsafe { dn_scanner_on_frame(s, &raw const reset) };
        assert_eq!(rc, DN_OK, "CIP Identity Reset");
        // SAFETY: `s` and `requested` are stack-owned and disjoint.
        let rc = unsafe { dn_scanner_take_reset(s, &raw mut requested) };
        assert_eq!(rc, DN_OK, "take_reset before reply sent");
        assert_eq!(requested, 0, "reset must not fire before reply leaves bus");
        complete_scanner_tx(s);
        // SAFETY: `s` and `requested` are stack-owned and disjoint.
        let rc = unsafe { dn_scanner_take_reset(s, &raw mut requested) };
        assert_eq!(rc, DN_OK, "take_reset after reply sent");
        assert_eq!(requested, 1, "manual scanner must latch CIP Identity Reset");
        // SAFETY: `s` and `requested` are stack-owned and disjoint.
        let rc = unsafe { dn_scanner_take_reset(s, &raw mut requested) };
        assert_eq!(rc, DN_OK, "second take_reset");
        assert_eq!(requested, 0, "take_reset must clear the latched flag");
        // SAFETY: `s` is live.
        let rc = unsafe { dn_scanner_deinit(s) };
        assert_eq!(rc, DN_OK, "scanner deinit");
    }

    #[test]
    fn c_scanner_reports_negotiated_period_and_watchdog_conflict_separately() {
        for (watchdog, expected) in [(20, crate::DN_WATCHDOG_CONFLICT), (100, DN_OK)] {
            let mut storage = empty_scanner();
            let s = &raw mut storage;
            // SAFETY: The scanner slot is aligned and zero-initialized.
            let rc = unsafe { dn_scanner_init(s, DN_SCANNER_STORAGE_BYTES, 1) };
            assert_eq!(rc, DN_OK);
            let epr = |instance| {
                let mut out = 0xffff;
                // SAFETY: out is stack-owned and disjoint from the scanner.
                let rc = unsafe { dn_scanner_epr_ms(s, 2, instance, &raw mut out) };
                (rc, out)
            };
            assert_eq!(epr(0), (DN_INVALID, 0xffff));
            assert_eq!(epr(4), (DN_HOST_UNKNOWN, 0xffff));
            // SAFETY: s points to the live, exclusively accessed scanner.
            let rc = unsafe { dn_scanner_add(s, 2, 100, 1000) };
            assert_eq!(rc, DN_OK);
            assert_eq!(epr(4), (DN_EMPTY, 0xffff));
            let cfg = DnIoConfig {
                remote: 2,
                mode: connection::ALLOC_CYCLIC,
                input_size: 1,
                interval_ms: 5,
                input_watchdog_ms: watchdog,
                ..Default::default()
            };
            // SAFETY: cfg and s are initialized and disjoint.
            let rc = unsafe { dn_scanner_configure_io(s, &raw const cfg) };
            assert_eq!(rc, DN_OK);
            // SAFETY: s is live, in manual link mode.
            let rc = unsafe { dn_scanner_link(s, 1) };
            assert_eq!(rc, DN_OK);
            for (id, payload) in [
                (0x742, &[1, 0xCB, 0, 4, 6, 0][..]),
                (0x702, &[0x41, 0xCB, 0]),
                (0x702, &[1, 0x90, 0xE8, 3]),
                (0x702, &[0x41, 0x90, 25, 0]),
            ] {
                complete_scanner_tx(s);
                let mut frame = DnCanFrame {
                    id,
                    len: u8::try_from(payload.len()).unwrap(),
                    ..Default::default()
                };
                frame.data[..payload.len()].copy_from_slice(payload);
                // SAFETY: The input frame and s are distinct and initialized.
                let rc = unsafe { dn_scanner_on_frame(s, &raw const frame) };
                assert_eq!(rc, DN_OK);
            }
            assert_eq!(epr(4), (expected, 25));
            let mut result = DnScannerResult::default();
            // SAFETY: result is initialized and disjoint from s.
            let rc = unsafe { dn_scanner_last_error(s, 2, &raw mut result) };
            assert_eq!(
                rc,
                if expected == DN_OK {
                    DN_EMPTY
                } else {
                    expected
                }
            );
            assert_eq!(
                (result.length, result.general, result.additional),
                (0, 0, 0)
            );
            // SAFETY: No frames have been passed to a driver.
            let rc = unsafe { dn_scanner_deinit(s) };
            assert_eq!(rc, DN_OK);
        }
    }

    #[test]
    fn scanner_identity_validates_numeric_fields_and_latin1_count() {
        let mut storage = empty_scanner();
        let s = &raw mut storage;
        // SAFETY: s is aligned and zero-initialized.
        let rc = unsafe { dn_scanner_init(s, DN_SCANNER_STORAGE_BYTES, 1) };
        assert_eq!(rc, DN_OK);
        for (vendor, serial) in [(0, 1), (1, 0), (0xffff, 1)] {
            // SAFETY: s is live with no concurrent driver calls.
            let rc = unsafe { dn_scanner_start_network(s, vendor, serial) };
            assert_eq!(rc, DN_INVALID);
        }
        let mut state = 0xff;
        // SAFETY: s and state are separate stack objects.
        let rc = unsafe { dn_scanner_network_state(s, &raw mut state) };
        assert_eq!((rc, state), (DN_EMPTY, 0xff));
        let valid = DnScannerIdentity {
            vendor_id: 7,
            product_code: 11,
            serial_number: 1,
            device_type: 12,
            major_revision: 1,
            minor_revision: 1,
        };
        let set = |identity: DnScannerIdentity, name: &[u8]| {
            let n = u8::try_from(name.len()).expect("small test string");
            // SAFETY: s, identity and the input slice are valid and disjoint.
            unsafe { dn_scanner_set_identity(s, &raw const identity, name.as_ptr(), n) }
        };
        assert_eq!(
            set(
                DnScannerIdentity {
                    minor_revision: 0,
                    ..valid
                },
                b"Name"
            ),
            DN_INVALID
        );
        assert_eq!(set(valid, &[b'A'; 33]), DN_INVALID);
        assert_eq!(set(valid, &[0xE2, 0x82, 0xAC]), DN_INVALID);
        let name = core::array::from_fn::<_, 64, _>(|i| if i % 2 == 0 { 0xC3 } else { 0xA9 });
        assert_eq!(set(valid, &name), DN_OK);
        // SAFETY: s is live with no calls in flight.
        let rc = unsafe { dn_scanner_deinit(s) };
        assert_eq!(rc, DN_OK);
    }
}
