//! C originator sessions for predefined Group 2 and dynamic UCMM connections
//! with built-in explicit and Poll fragmentation.

use crate::{
    DN_BUSY, DN_COMPETING_CONTROLLER, DN_EMPTY, DN_FRAGMENTED_RESPONSE,
    DN_GROUP2_CLOSE_UNCONFIRMED, DN_GROUP2_OPEN_REJECTED, DN_GROUP2_UCMM_CAPABLE,
    DN_GROUP2_UNEXPECTED_RESPONSE, DN_INVALID, DN_LINK_LOST, DN_MALFORMED_RESPONSE, DN_OK,
    DN_POLL_NOT_CONFIGURED, DN_REMOTE_ERROR, DN_STATE, DN_TIMEOUT, DN_TOO_LARGE, DN_TOO_SMALL,
    DN_UNSUPPORTED_FORMAT, DnCanFrame, DnRequest, OutputBuffer, read_input_slice, valid,
};
use core::{
    cell::UnsafeCell,
    fmt,
    mem::{MaybeUninit, align_of, needs_drop, size_of},
};
use devicenet_core::{ExplicitGroup, MacId, Node, ObjectPath, Request, TxOutcome};
use devicenet_host::{
    AdmissionError, ClientError, Group2Admission, Group2Client, Group2State, UcmmClient, UcmmState,
};

const SESSION_EXPLICIT_CAP: usize = 64;
const SESSION_IO_CAP: usize = 255;
const GROUP2_STORAGE_BYTES: usize = 1024;
const UCMM_STORAGE_BYTES: usize = 512;
const GROUP2_MARKER: u32 = u32::from_le_bytes(*b"DNG2");
const UCMM_MARKER: u32 = u32::from_le_bytes(*b"DNUE");

const DN_GROUP2_ADMITTING: u8 = 0;
const DN_GROUP2_ALLOCATING: u8 = 1;
const DN_GROUP2_CONFIGURING_POLL: u8 = 2;
const DN_GROUP2_READY: u8 = 3;
const DN_GROUP2_UNCERTAIN: u8 = 4;
const DN_GROUP2_CLOSED: u8 = 5;

const DN_UCMM_OPENING: u8 = 0;
const DN_UCMM_OPEN: u8 = 1;
const DN_UCMM_CLOSING: u8 = 2;
const DN_UCMM_UNCERTAIN: u8 = 3;
const DN_UCMM_CLOSED: u8 = 4;

/// Opaque, 8-byte-aligned caller-owned storage for one Group 2 session (`dn_group2_storage_t`).
///
/// Zero-initialize before first use (`DN_STORAGE_INIT`), pass `size_of::<DnGroup2Storage>()` to
/// [`dn_group2_init`], keep at a fixed address while live, and serialize all calls until
/// [`dn_group2_deinit`] returns [`DN_OK`].
#[repr(C, align(8))]
pub struct DnGroup2Storage {
    bytes: [u8; GROUP2_STORAGE_BYTES],
}

impl fmt::Debug for DnGroup2Storage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DnGroup2Storage").finish_non_exhaustive()
    }
}

/// Opaque, 8-byte-aligned caller-owned storage for one UCMM session (`dn_ucmm_storage_t`).
///
/// Zero-initialize before first use (`DN_STORAGE_INIT`), pass `size_of::<DnUcmmStorage>()` to
/// [`dn_ucmm_init`], keep at a fixed address while live, and serialize all calls until
/// [`dn_ucmm_deinit`] returns [`DN_OK`].
#[repr(C, align(8))]
pub struct DnUcmmStorage {
    bytes: [u8; UCMM_STORAGE_BYTES],
}

impl fmt::Debug for DnUcmmStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DnUcmmStorage").finish_non_exhaustive()
    }
}

/// Result metadata returned by [`dn_group2_take_result`] and [`dn_ucmm_take_result`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DnSessionResult {
    /// Operation status code ([`DN_OK`] or a negative `DN_*` protocol error).
    pub status: i32,
    /// Payload bytes written into `data` on success, or required length on [`DN_TOO_SMALL`].
    pub length: u16,
    /// Connection instance ID (`1` for Group 2 explicit, or dynamically assigned UCMM instance).
    pub connection_instance: u16,
    /// CIP reply service code (for example `0x8E`, `0xCB`, `0xCC`, or `0` for Poll).
    pub service: u8,
    /// CIP General Status byte on [`DN_GROUP2_OPEN_REJECTED`] or [`DN_REMOTE_ERROR`].
    pub general: u8,
    /// First CIP Additional Status byte on [`DN_GROUP2_OPEN_REJECTED`] or [`DN_REMOTE_ERROR`].
    pub additional: u8,
}

impl DnSessionResult {
    const fn with_status(status: i32) -> Self {
        Self {
            status,
            length: 0,
            connection_instance: 0,
            service: 0,
            general: 0,
            additional: 0,
        }
    }

    fn admission(error: AdmissionError) -> Self {
        match error {
            AdmissionError::CompetingController => Self::with_status(DN_COMPETING_CONTROLLER),
            AdmissionError::RemoteUcmm => Self::with_status(DN_GROUP2_UCMM_CAPABLE),
            AdmissionError::OpenRejected {
                general,
                additional,
            } => Self {
                general,
                additional,
                ..Self::with_status(DN_GROUP2_OPEN_REJECTED)
            },
            AdmissionError::UnexpectedResponse => Self::with_status(DN_GROUP2_UNEXPECTED_RESPONSE),
            AdmissionError::CloseUnconfirmed { instance } => Self {
                connection_instance: instance,
                ..Self::with_status(DN_GROUP2_CLOSE_UNCONFIRMED)
            },
            _ => Self::with_status(DN_INVALID),
        }
    }

    pub(super) fn client_status(error: ClientError) -> i32 {
        Self::client_error(error).status
    }

    fn client_error(error: ClientError) -> Self {
        let status = match error {
            ClientError::TooLarge => DN_TOO_LARGE,
            ClientError::Busy => DN_BUSY,
            ClientError::NotConnected => DN_STATE,
            ClientError::PollNotConfigured => DN_POLL_NOT_CONFIGURED,
            ClientError::UnsupportedFormat => DN_UNSUPPORTED_FORMAT,
            ClientError::FragmentedResponse => DN_FRAGMENTED_RESPONSE,
            ClientError::MalformedResponse => DN_MALFORMED_RESPONSE,
            ClientError::Timeout => DN_TIMEOUT,
            ClientError::LinkLost => DN_LINK_LOST,
            ClientError::Remote {
                general,
                additional,
            } => {
                return Self {
                    general,
                    additional,
                    ..Self::with_status(DN_REMOTE_ERROR)
                };
            }
            ClientError::InvalidAddress | ClientError::InvalidRequest | _ => DN_INVALID,
        };
        Self::with_status(status)
    }
}

#[expect(
    clippy::large_enum_variant,
    reason = "no_std fixed-size static FFI storage cannot heap-box Group2Client"
)]
enum Group2Phase {
    Admitting(Group2Admission),
    Client(Group2Client<SESSION_EXPLICIT_CAP, SESSION_IO_CAP>),
    Stopped(Option<DnSessionResult>),
}

struct Group2Inner {
    local: MacId,
    remote: MacId,
    now_ms: u64,
    phase: Group2Phase,
}

#[repr(C)]
struct Group2Slot {
    marker: UnsafeCell<u32>,
    inner: MaybeUninit<Group2Inner>,
}

struct UcmmInner {
    now_ms: u64,
    client: UcmmClient<SESSION_EXPLICIT_CAP>,
}

#[repr(C)]
struct UcmmSlot {
    marker: UnsafeCell<u32>,
    inner: MaybeUninit<UcmmInner>,
}

const _: () = assert!(size_of::<Group2Slot>() <= GROUP2_STORAGE_BYTES);
const _: () = assert!(align_of::<Group2Slot>() <= align_of::<DnGroup2Storage>());
const _: () = assert!(!needs_drop::<Group2Phase>());
const _: () = assert!(!needs_drop::<Group2Inner>());
const _: () = assert!(size_of::<UcmmSlot>() <= UCMM_STORAGE_BYTES);
const _: () = assert!(align_of::<UcmmSlot>() <= align_of::<DnUcmmStorage>());
const _: () = assert!(!needs_drop::<UcmmClient<SESSION_EXPLICIT_CAP>>());
const _: () = assert!(!needs_drop::<UcmmInner>());

impl Group2Inner {
    fn advance(&mut self) {
        if let Group2Phase::Admitting(node) = &mut self.phase
            && let Some(result) = node.take_result()
        {
            self.phase = match result {
                Ok(()) => match Group2Client::allocate_prequalified(self.local, self.remote) {
                    Ok(mut client) => {
                        client.on_time(self.now_ms);
                        Group2Phase::Client(client)
                    }
                    Err(error) => Group2Phase::Stopped(Some(DnSessionResult::client_error(error))),
                },
                Err(error) => Group2Phase::Stopped(Some(DnSessionResult::admission(error))),
            };
        }
    }

    fn node(&mut self) -> Option<&mut dyn Node> {
        match &mut self.phase {
            Group2Phase::Admitting(node) => Some(node),
            Group2Phase::Client(node) => Some(node),
            Group2Phase::Stopped(_) => None,
        }
    }

    fn begin(
        &mut self,
        f: impl FnOnce(
            &mut Group2Client<SESSION_EXPLICIT_CAP, SESSION_IO_CAP>,
        ) -> Result<(), ClientError>,
    ) -> i32 {
        self.advance();
        match &mut self.phase {
            Group2Phase::Client(client) => {
                f(client).map_or_else(DnSessionResult::client_status, |()| DN_OK)
            }
            _ => DN_STATE,
        }
    }
}

/// Runs `f` on a live Group 2 session inside `storage`.
///
/// # Safety
/// If non-null and aligned, `storage` must point to caller-owned `DnGroup2Storage` zero-initialized
/// before first use and accessed serially per `include/devicenet_host.h`.
unsafe fn with_group2(
    storage: *mut DnGroup2Storage,
    f: impl FnOnce(&mut Group2Inner) -> i32,
) -> i32 {
    if !valid(storage) {
        return DN_INVALID;
    }
    let ptr = storage.cast::<Group2Slot>();
    // SAFETY: `storage` is non-null, aligned, and valid for `Group2Slot`.
    let marker = UnsafeCell::raw_get(unsafe { &raw const (*ptr).marker });
    // SAFETY: `marker` is initialized (zeroed before first use or maintained by this module).
    if unsafe { marker.read() } != GROUP2_MARKER {
        return DN_STATE;
    }
    // SAFETY: `marker == GROUP2_MARKER` guarantees `inner` was initialized in `dn_group2_init`
    // and not yet deinitialized; projecting `(*ptr).inner` leaves `marker` unborrowed.
    let inner = unsafe { (*ptr).inner.assume_init_mut() };
    f(inner)
}

/// Runs `f` on a live UCMM session inside `storage`.
///
/// # Safety
/// If non-null and aligned, `storage` must point to caller-owned `DnUcmmStorage` zero-initialized
/// before first use and accessed serially per `include/devicenet_host.h`.
unsafe fn with_ucmm(storage: *mut DnUcmmStorage, f: impl FnOnce(&mut UcmmInner) -> i32) -> i32 {
    if !valid(storage) {
        return DN_INVALID;
    }
    let ptr = storage.cast::<UcmmSlot>();
    // SAFETY: `storage` is non-null, aligned, and valid for `UcmmSlot`.
    let marker = UnsafeCell::raw_get(unsafe { &raw const (*ptr).marker });
    // SAFETY: `marker` is initialized (zeroed before first use or maintained by this module).
    if unsafe { marker.read() } != UCMM_MARKER {
        return DN_STATE;
    }
    // SAFETY: `marker == UCMM_MARKER` guarantees `inner` was initialized in `dn_ucmm_init`
    // and not yet deinitialized; projecting `(*ptr).inner` leaves `marker` unborrowed.
    let inner = unsafe { (*ptr).inner.assume_init_mut() };
    f(inner)
}

/// Validates and parses a C explicit request descriptor and payload buffer.
///
/// # Safety
/// If non-null and aligned, `req` must point to an initialized `DnRequest`; whenever `len > 0`,
/// `data` must point to `len` initialized readable bytes valid for lifetime `'a`.
unsafe fn parse_request<'a>(
    req: *const DnRequest,
    data: *const u8,
    len: u16,
) -> Result<Request<'a>, i32> {
    if !valid(req) {
        return Err(DN_INVALID);
    }
    // SAFETY: `req` was validated non-null and aligned and points to an initialized `DnRequest`.
    let r = unsafe { req.read() };
    let attribute = match r.has_attribute {
        0 => None,
        1 => Some(r.attribute_id),
        _ => return Err(DN_INVALID),
    };
    // SAFETY: Caller guarantees `data` is valid for `len` readable bytes for `'a` when `len > 0`.
    let payload = unsafe { read_input_slice(data, usize::from(len))? };
    if usize::from(len) > SESSION_EXPLICIT_CAP {
        return Err(DN_TOO_LARGE);
    }
    Ok(Request {
        service: r.service,
        path: ObjectPath {
            class: r.class_id,
            instance: r.instance_id,
            attribute,
        },
        data: payload,
    })
}

/// Initializes a standalone Group 2 Only originator session inside caller-owned storage.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned,
/// `storage_bytes < size_of::<DnGroup2Storage>()`, `local`/`remote > 63`, or `local == remote`,
/// or [`DN_STATE`] if `storage` is already initialized.
///
/// # Safety
///
/// - If non-null and aligned, `storage` must point to caller-owned [`DnGroup2Storage`] of at
///   least `storage_bytes` bytes that was zero-initialized before first use (or previously
///   released via [`dn_group2_deinit`]).
/// - Once initialized, `storage` must stay at a fixed address and all calls targeting it must be
///   externally serialized (including ISR access) until [`dn_group2_deinit`] succeeds.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_init(
    storage: *mut DnGroup2Storage,
    storage_bytes: usize,
    local: u8,
    remote: u8,
) -> i32 {
    if !valid(storage) || storage_bytes < size_of::<DnGroup2Storage>() {
        return DN_INVALID;
    }
    let (Some(local), Some(remote)) = (MacId::new(local), MacId::new(remote)) else {
        return DN_INVALID;
    };
    let slot = storage.cast::<Group2Slot>();
    // SAFETY: `storage` is non-null, aligned, and sized for `Group2Slot`.
    let marker = UnsafeCell::raw_get(unsafe { &raw const (*slot).marker });
    // SAFETY: Caller zero-initialized `storage` before first use.
    if unsafe { marker.read() } != 0 {
        return DN_STATE;
    }
    let admission = match Group2Admission::new(local, remote) {
        Ok(node) => node,
        Err(error) => return DnSessionResult::client_status(error),
    };
    // SAFETY: `marker == 0` and access is serialized; initialize `inner` before publishing `marker`.
    unsafe {
        (&raw mut (*slot).inner).write(MaybeUninit::new(Group2Inner {
            local,
            remote,
            now_ms: 0,
            phase: Group2Phase::Admitting(admission),
        }));
        marker.write(GROUP2_MARKER);
    }
    DN_OK
}

/// Deinitializes a live Group 2 session and marks its storage reusable.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, or [`DN_STATE`]
/// if `storage` does not hold a live Group 2 session.
///
/// # Safety
///
/// - If non-null and aligned, `storage` must point to caller-owned [`DnGroup2Storage`] whose
///   lifecycle marker is initialized (zeroed before first use or managed by this crate).
/// - Access to `storage` must be externally serialized (no concurrent calls across threads/ISRs).
/// - Pending CAN driver transmit completions must be retired before deinitializing or reusing
///   `storage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_deinit(storage: *mut DnGroup2Storage) -> i32 {
    if !valid(storage) {
        return DN_INVALID;
    }
    let slot = storage.cast::<Group2Slot>();
    // SAFETY: `storage` is non-null, aligned, and valid for `Group2Slot`.
    let marker = UnsafeCell::raw_get(unsafe { &raw const (*slot).marker });
    // SAFETY: `marker` is initialized and never borrowed by `&mut`.
    if unsafe { marker.read() } != GROUP2_MARKER {
        return DN_STATE;
    }
    // SAFETY: `marker == GROUP2_MARKER` guarantees `inner` is initialized; drop disjointly from `marker`.
    unsafe {
        (*slot).inner.assume_init_drop();
        marker.write(0);
    }
    DN_OK
}

/// Queries the current Group 2 session state (`DN_GROUP2_*`).
///
/// Writes `0` (Admitting) through `5` (Closed) to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if
/// `storage`/`out` is null/misaligned, or [`DN_STATE`] if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_state(storage: *mut DnGroup2Storage, out: *mut u8) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        with_group2(storage, |s| {
            s.advance();
            let state = match &s.phase {
                Group2Phase::Admitting(_) => DN_GROUP2_ADMITTING,
                Group2Phase::Client(node) => match node.state() {
                    Group2State::Allocating => DN_GROUP2_ALLOCATING,
                    Group2State::ConfiguringPoll => DN_GROUP2_CONFIGURING_POLL,
                    Group2State::Ready => DN_GROUP2_READY,
                    Group2State::Uncertain => DN_GROUP2_UNCERTAIN,
                    Group2State::Closed => DN_GROUP2_CLOSED,
                },
                Group2Phase::Stopped(_) => DN_GROUP2_CLOSED,
            };
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(state);
            DN_OK
        })
    }
}

/// Advances Group 2 session timers to the monotonic millisecond timestamp `now_ms`.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, or [`DN_STATE`]
/// if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_on_time(storage: *mut DnGroup2Storage, now_ms: u64) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_group2(storage, |s| {
            s.now_ms = s.now_ms.max(now_ms);
            if let Some(node) = s.node() {
                node.on_time(now_ms);
            }
            s.advance();
            DN_OK
        })
    }
}

/// Queries the next monotonic millisecond deadline at which [`dn_group2_on_time`] should run.
///
/// Writes the deadline to `*out` on [`DN_OK`], or returns [`DN_EMPTY`] when no timer is pending,
/// [`DN_INVALID`] if `storage`/`out` is null/misaligned, or [`DN_STATE`] if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u64` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_next_deadline(
    storage: *mut DnGroup2Storage,
    out: *mut u64,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        with_group2(storage, |s| {
            s.advance();
            let Some(deadline) = s.node().and_then(|node| node.next_deadline()) else {
                return DN_EMPTY;
            };
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(deadline);
            DN_OK
        })
    }
}

/// Delivers one received classic CAN frame to the Group 2 session.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` or `frame` is null/misaligned or
/// `frame` has an invalid ID (`> 0x7FF`) or length (`> 8`), [`DN_STATE`] if `storage` is inactive,
/// or [`DN_BUSY`] if the frame could not be accepted right now.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
/// - If non-null and aligned, `frame` must point to a readable [`DnCanFrame`] disjoint from
///   `storage` whose `id`, `len`, and `data[..len.min(8)]` fields are initialized for the
///   duration of the call (unused tail bytes need not be initialized).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_on_frame(
    storage: *mut DnGroup2Storage,
    frame: *const DnCanFrame,
) -> i32 {
    // SAFETY: Caller guarantees `frame` is readable for `id`, `len`, and `data[..len]` if non-null.
    let frame = match unsafe { DnCanFrame::read_from(frame) } {
        Ok(frame) => frame,
        Err(error) => return error,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_group2(storage, |s| {
            if let Some(node) = s.node()
                && node.on_frame(&frame).is_err()
            {
                return DN_BUSY;
            }
            s.advance();
            DN_OK
        })
    }
}

/// Peeks the next pending outbound CAN frame from the Group 2 session.
///
/// Writes the frame into `*out` on [`DN_OK`], or returns [`DN_EMPTY`] when no outbound frame is
/// pending, [`DN_INVALID`] if `storage`/`out` is null/misaligned, or [`DN_STATE`] if `storage` is
/// inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnCanFrame`] (may be uninitialized
///   on entry) disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_pending_tx(
    storage: *mut DnGroup2Storage,
    out: *mut DnCanFrame,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        with_group2(storage, |s| {
            s.advance();
            let Some(frame) = s.node().and_then(|node| node.pending_tx()) else {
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
/// null/misaligned, or [`DN_STATE`] if `storage` is inactive, stopped, or has no frame pending.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_tx_result(storage: *mut DnGroup2Storage, sent: u8) -> i32 {
    let outcome = match sent {
        0 => TxOutcome::Retry,
        1 => TxOutcome::Sent,
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_group2(storage, |s| {
            s.advance();
            let Some(node) = s.node() else {
                return DN_STATE;
            };
            if node.pending_tx().is_none() {
                return DN_STATE;
            }
            node.tx_result(outcome);
            s.advance();
            DN_OK
        })
    }
}

/// Notifies the Group 2 session that local CAN link admission was lost.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, or [`DN_STATE`]
/// if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_link_lost(storage: *mut DnGroup2Storage) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_group2(storage, |s| {
            if let Group2Phase::Admitting(node) = &mut s.phase {
                node.tx_result(TxOutcome::Retry);
            }
            s.advance();
            match &mut s.phase {
                Group2Phase::Admitting(node) => {
                    let result = match node.pending_close_instance() {
                        Some(instance) => {
                            DnSessionResult::admission(AdmissionError::CloseUnconfirmed {
                                instance,
                            })
                        }
                        None => DnSessionResult::with_status(DN_LINK_LOST),
                    };
                    s.phase = Group2Phase::Stopped(Some(result));
                }
                Group2Phase::Client(node) => node.link_lost(),
                Group2Phase::Stopped(_) => {}
            }
            DN_OK
        })
    }
}

/// Starts a connected explicit request over the Group 2 predefined explicit connection.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage`/`request` is null/misaligned,
/// `request.has_attribute` is not `0`/`1`, or `data` is null with `len > 0`, [`DN_TOO_LARGE`] if
/// the encoded request exceeds the 64-byte session buffer, [`DN_STATE`] if `storage` is inactive
/// or not connected, or [`DN_BUSY`] if another transaction is in flight.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
/// - If non-null and aligned, `request` must point to an initialized [`DnRequest`] disjoint from
///   `storage` for the duration of the call.
/// - When `len > 0`, `data` must point to `len` initialized, readable bytes disjoint from
///   `storage` for the duration of the call (`data` may be null only when `len == 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_explicit(
    storage: *mut DnGroup2Storage,
    request: *const DnRequest,
    data: *const u8,
    len: u16,
) -> i32 {
    // SAFETY: Caller guarantees `request` and `data[..len]` are readable for the duration of the call.
    let req = match unsafe { parse_request(request, data, len) } {
        Ok(req) => req,
        Err(err) => return err,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_group2(storage, |s| s.begin(|node| node.explicit(req))) }
}

/// Configures the Poll connection Expected Packet Rate (`0x05/2/9`) on the remote device.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, [`DN_STATE`] if
/// `storage` is inactive or not connected, or [`DN_BUSY`] if another transaction is in flight.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_configure_poll(
    storage: *mut DnGroup2Storage,
    epr_ms: u16,
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_group2(storage, |s| s.begin(|node| node.configure_poll(epr_ms))) }
}

/// Sets negotiated Poll produced/consumed sizes so fragmented Poll frames are packed accurately.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, [`DN_TOO_LARGE`]
/// if sizes exceed the 255-byte I/O capacity, or [`DN_STATE`]/[`DN_BUSY`] if not ready.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_set_poll_sizes(
    storage: *mut DnGroup2Storage,
    input_size: u16,
    output_size: u16,
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_group2(storage, |s| {
            s.begin(|node| node.set_poll_sizes(input_size, output_size))
        })
    }
}

/// Starts one Poll command/response transaction with output payload `data[..len]`.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned or `data` is null
/// with `len > 0`, [`DN_TOO_LARGE`] if `len > 255`, [`DN_POLL_NOT_CONFIGURED`] if Poll has not
/// been configured yet, [`DN_STATE`] if inactive or not connected, or [`DN_BUSY`] if another
/// transaction is in flight.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
/// - When `len > 0`, `data` must point to `len` initialized, readable bytes disjoint from
///   `storage` for the duration of the call (`data` may be null only when `len == 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_poll(
    storage: *mut DnGroup2Storage,
    data: *const u8,
    len: u16,
) -> i32 {
    // SAFETY: Caller guarantees `data` is readable for `len` bytes when `len > 0`.
    let payload = match unsafe { read_input_slice(data, usize::from(len)) } {
        Ok(slice) => slice,
        Err(err) => return err,
    };
    if payload.len() > SESSION_IO_CAP {
        return DN_TOO_LARGE;
    }
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_group2(storage, |s| s.begin(|node| node.poll(payload))) }
}

/// Releases the Group 2 Master/Slave predefined connection set on the remote device.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, [`DN_STATE`] if
/// inactive or not connected, or [`DN_BUSY`] if another transaction is in flight.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_release(storage: *mut DnGroup2Storage) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_group2(storage, |s| s.begin(Group2Client::release)) }
}

/// Peeks the payload byte length of a completed Group 2 response without consuming it.
///
/// Writes the payload length to `*out_len` on [`DN_OK`], or returns [`DN_EMPTY`] when no payload
/// result is ready, [`DN_INVALID`] if `storage`/`out_len` is null/misaligned, or [`DN_STATE`] if
/// `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
/// - If non-null and aligned, `out_len` must point to a writable `u16` (may be uninitialized on
///   entry) disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_peek_result_len(
    storage: *mut DnGroup2Storage,
    out_len: *mut u16,
) -> i32 {
    if !valid(out_len) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out_len` contract.
    unsafe {
        with_group2(storage, |s| {
            s.advance();
            let Group2Phase::Client(client) = &s.phase else {
                return DN_EMPTY;
            };
            let Some(len) = client.peek_result_len() else {
                return DN_EMPTY;
            };
            // SAFETY: `out_len` was validated non-null and aligned and is writable and disjoint from `storage`.
            out_len.write(len as u16);
            DN_OK
        })
    }
}

/// Consumes a completed Group 2 session result into `data` and `out`.
///
/// Returns [`DN_OK`] when a result (success or protocol error, reported in `out.status`) is
/// consumed, [`DN_EMPTY`] when no result is ready, [`DN_TOO_SMALL`] with `out.status == DN_TOO_SMALL`
/// and `out.length` set to the required byte count without consuming the pending result,
/// [`DN_INVALID`] if `storage`/`out` is null/misaligned or `data` is null with `capacity > 0`, or
/// [`DN_STATE`] if `storage` is inactive (without modifying `*out` or `data`).
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnSessionResult`] (may be
///   uninitialized on entry).
/// - When `capacity > 0`, `data` must point to `capacity` writable bytes (`data` may be null only
///   when `capacity == 0`; bytes may be uninitialized on entry, and only `data[..out.length]` is
///   guaranteed initialized when `out.status == DN_OK`).
/// - `storage`, `data`, and `out` must be pairwise disjoint for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_take_result(
    storage: *mut DnGroup2Storage,
    data: *mut u8,
    capacity: u16,
    out: *mut DnSessionResult,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    let out_buf = match OutputBuffer::new(data, usize::from(capacity)) {
        Ok(buf) => buf,
        Err(err) => return err,
    };
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out`/`data` contract.
    unsafe {
        with_group2(storage, |s| {
            s.advance();
            match &mut s.phase {
                Group2Phase::Admitting(_) => DN_EMPTY,
                Group2Phase::Stopped(res) => {
                    let Some(r) = res.take() else {
                        return DN_EMPTY;
                    };
                    // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
                    out.write(r);
                    DN_OK
                }
                Group2Phase::Client(client) => {
                    if !client.has_result() {
                        return DN_EMPTY;
                    }
                    if let Some(needed) = client.peek_result_len()
                        && out_buf.len() < needed
                    {
                        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
                        out.write(DnSessionResult {
                            status: DN_TOO_SMALL,
                            length: needed as u16,
                            ..DnSessionResult::default()
                        });
                        return DN_TOO_SMALL;
                    }
                    let mut stage = [0u8; SESSION_EXPLICIT_CAP];
                    let cap = out_buf.len().min(stage.len());
                    match client.take_result(&mut stage[..cap]) {
                        Ok(Some(resp)) => {
                            // SAFETY: `resp.len <= cap <= out_buf.len()` and `out_buf` is disjoint from `stage`.
                            let _ = out_buf.write_from(&stage[..resp.len]);
                            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
                            out.write(DnSessionResult {
                                status: DN_OK,
                                length: resp.len as u16,
                                connection_instance: resp.instance,
                                service: resp.service,
                                general: 0,
                                additional: 0,
                            });
                            DN_OK
                        }
                        Ok(None) => DN_EMPTY,
                        Err(err) => {
                            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
                            out.write(DnSessionResult::client_error(err));
                            DN_OK
                        }
                    }
                }
            }
        })
    }
}

/// Initializes a standalone dynamic UCMM originator session inside caller-owned storage.
///
/// `group_select` uses wire values `0` (Group 1), `1` (Group 2, with `source_id = 0`), or `3`
/// (Group 3). Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned,
/// `storage_bytes < size_of::<DnUcmmStorage>()`, `group_select` / `source_id` / MAC IDs are
/// invalid, or `local == remote`, or [`DN_STATE`] if `storage` is already initialized.
///
/// # Safety
///
/// - If non-null and aligned, `storage` must point to caller-owned [`DnUcmmStorage`] of at least
///   `storage_bytes` bytes that was zero-initialized before first use (or previously released via
///   [`dn_ucmm_deinit`]).
/// - Once initialized, `storage` must stay at a fixed address and all calls targeting it must be
///   externally serialized (including ISR access) until [`dn_ucmm_deinit`] succeeds.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_init(
    storage: *mut DnUcmmStorage,
    storage_bytes: usize,
    local: u8,
    remote: u8,
    group_select: u8,
    source_id: u8,
) -> i32 {
    if !valid(storage) || storage_bytes < size_of::<DnUcmmStorage>() {
        return DN_INVALID;
    }
    let Some(group) = ExplicitGroup::from_select(group_select) else {
        return DN_INVALID;
    };
    let (Some(local), Some(remote)) = (MacId::new(local), MacId::new(remote)) else {
        return DN_INVALID;
    };
    let slot = storage.cast::<UcmmSlot>();
    // SAFETY: `storage` is non-null, aligned, and sized for `UcmmSlot`.
    let marker = UnsafeCell::raw_get(unsafe { &raw const (*slot).marker });
    // SAFETY: Caller zero-initialized `storage` before first use.
    if unsafe { marker.read() } != 0 {
        return DN_STATE;
    }
    let client = match UcmmClient::open_in_group(local, remote, group, source_id) {
        Ok(node) => node,
        Err(error) => return DnSessionResult::client_status(error),
    };
    // SAFETY: `marker == 0` and access is serialized; initialize `inner` before publishing `marker`.
    unsafe {
        (&raw mut (*slot).inner).write(MaybeUninit::new(UcmmInner { now_ms: 0, client }));
        marker.write(UCMM_MARKER);
    }
    DN_OK
}

/// Deinitializes a live UCMM session and marks its storage reusable.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, or [`DN_STATE`]
/// if `storage` does not hold a live UCMM session.
///
/// # Safety
///
/// - If non-null and aligned, `storage` must point to caller-owned [`DnUcmmStorage`] whose
///   lifecycle marker is initialized (zeroed before first use or managed by this crate).
/// - Access to `storage` must be externally serialized (no concurrent calls across threads/ISRs).
/// - Pending CAN driver transmit completions must be retired before deinitializing or reusing
///   `storage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_deinit(storage: *mut DnUcmmStorage) -> i32 {
    if !valid(storage) {
        return DN_INVALID;
    }
    let slot = storage.cast::<UcmmSlot>();
    // SAFETY: `storage` is non-null, aligned, and valid for `UcmmSlot`.
    let marker = UnsafeCell::raw_get(unsafe { &raw const (*slot).marker });
    // SAFETY: `marker` is initialized and never borrowed by `&mut`.
    if unsafe { marker.read() } != UCMM_MARKER {
        return DN_STATE;
    }
    // SAFETY: `marker == UCMM_MARKER` guarantees `inner` is initialized; drop disjointly from `marker`.
    unsafe {
        (*slot).inner.assume_init_drop();
        marker.write(0);
    }
    DN_OK
}

/// Queries the current UCMM session state (`DN_UCMM_*`).
///
/// Writes `0` (Opening) through `4` (Closed) to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if
/// `storage`/`out` is null/misaligned, or [`DN_STATE`] if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_state(storage: *mut DnUcmmStorage, out: *mut u8) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        with_ucmm(storage, |s| {
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(match s.client.state() {
                UcmmState::Opening => DN_UCMM_OPENING,
                UcmmState::Open => DN_UCMM_OPEN,
                UcmmState::Closing => DN_UCMM_CLOSING,
                UcmmState::Uncertain => DN_UCMM_UNCERTAIN,
                UcmmState::Closed => DN_UCMM_CLOSED,
            });
            DN_OK
        })
    }
}

/// Queries the dynamically assigned remote Connection instance ID, if open.
///
/// Writes the remote instance ID to `*out` on [`DN_OK`], or returns [`DN_EMPTY`] when no dynamic
/// instance is currently assigned, [`DN_INVALID`] if `storage`/`out` is null/misaligned, or
/// [`DN_STATE`] if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u16` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_instance(storage: *mut DnUcmmStorage, out: *mut u16) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        with_ucmm(storage, |s| {
            let Some(instance) = s.client.instance() else {
                return DN_EMPTY;
            };
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(instance);
            DN_OK
        })
    }
}

/// Advances UCMM session timers to the monotonic millisecond timestamp `now_ms`.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, or [`DN_STATE`]
/// if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_on_time(storage: *mut DnUcmmStorage, now_ms: u64) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_ucmm(storage, |s| {
            s.now_ms = s.now_ms.max(now_ms);
            s.client.on_time(now_ms);
            DN_OK
        })
    }
}

/// Queries the next monotonic millisecond deadline at which [`dn_ucmm_on_time`] should run.
///
/// Writes the deadline to `*out` on [`DN_OK`], or returns [`DN_EMPTY`] when no timer is pending,
/// [`DN_INVALID`] if `storage`/`out` is null/misaligned, or [`DN_STATE`] if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u64` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_next_deadline(storage: *mut DnUcmmStorage, out: *mut u64) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        with_ucmm(storage, |s| {
            let Some(deadline) = s.client.next_deadline() else {
                return DN_EMPTY;
            };
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(deadline);
            DN_OK
        })
    }
}

/// Delivers one received classic CAN frame to the UCMM session.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` or `frame` is null/misaligned or
/// `frame` has an invalid ID (`> 0x7FF`) or length (`> 8`), [`DN_STATE`] if `storage` is inactive,
/// or [`DN_BUSY`] if the frame could not be accepted right now.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
/// - If non-null and aligned, `frame` must point to a readable [`DnCanFrame`] disjoint from
///   `storage` whose `id`, `len`, and `data[..len.min(8)]` fields are initialized for the
///   duration of the call (unused tail bytes need not be initialized).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_on_frame(
    storage: *mut DnUcmmStorage,
    frame: *const DnCanFrame,
) -> i32 {
    // SAFETY: Caller guarantees `frame` is readable for `id`, `len`, and `data[..len]` if non-null.
    let frame = match unsafe { DnCanFrame::read_from(frame) } {
        Ok(frame) => frame,
        Err(error) => return error,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_ucmm(storage, |s| {
            if s.client.on_frame(&frame).is_err() {
                return DN_BUSY;
            }
            DN_OK
        })
    }
}

/// Peeks the next pending outbound CAN frame from the UCMM session.
///
/// Writes the frame into `*out` on [`DN_OK`], or returns [`DN_EMPTY`] when no outbound frame is
/// pending, [`DN_INVALID`] if `storage`/`out` is null/misaligned, or [`DN_STATE`] if `storage` is
/// inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnCanFrame`] (may be uninitialized
///   on entry) disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_pending_tx(
    storage: *mut DnUcmmStorage,
    out: *mut DnCanFrame,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        with_ucmm(storage, |s| {
            let Some(frame) = s.client.pending_tx() else {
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
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_tx_result(storage: *mut DnUcmmStorage, sent: u8) -> i32 {
    let outcome = match sent {
        0 => TxOutcome::Retry,
        1 => TxOutcome::Sent,
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_ucmm(storage, |s| {
            if s.client.pending_tx().is_none() {
                return DN_STATE;
            }
            s.client.tx_result(outcome);
            DN_OK
        })
    }
}

/// Notifies the UCMM session that local CAN link admission was lost.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, or [`DN_STATE`]
/// if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_link_lost(storage: *mut DnUcmmStorage) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_ucmm(storage, |s| {
            s.client.link_lost();
            DN_OK
        })
    }
}

/// Starts a connected explicit request over the open dynamic UCMM connection.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage`/`request` is null/misaligned,
/// `request.has_attribute` is not `0`/`1`, or `data` is null with `len > 0`, [`DN_TOO_LARGE`] if
/// the encoded request exceeds the 64-byte session buffer, [`DN_STATE`] if `storage` is inactive
/// or not open, or [`DN_BUSY`] if another transaction is in flight.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
/// - If non-null and aligned, `request` must point to an initialized [`DnRequest`] disjoint from
///   `storage` for the duration of the call.
/// - When `len > 0`, `data` must point to `len` initialized, readable bytes disjoint from
///   `storage` for the duration of the call (`data` may be null only when `len == 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_explicit(
    storage: *mut DnUcmmStorage,
    request: *const DnRequest,
    data: *const u8,
    len: u16,
) -> i32 {
    // SAFETY: Caller guarantees `request` and `data[..len]` are readable for the duration of the call.
    let req = match unsafe { parse_request(request, data, len) } {
        Ok(req) => req,
        Err(err) => return err,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_ucmm(storage, |s| {
            s.client
                .explicit(req)
                .map_or_else(DnSessionResult::client_status, |()| DN_OK)
        })
    }
}

/// Sends a UCMM Close request to release the dynamic explicit connection.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned, [`DN_STATE`] if
/// `storage` is inactive or not closeable, or [`DN_BUSY`] if another transaction is in flight.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_close(storage: *mut DnUcmmStorage) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_ucmm(storage, |s| {
            s.client
                .close()
                .map_or_else(DnSessionResult::client_status, |()| DN_OK)
        })
    }
}

/// Peeks the payload byte length of a completed UCMM response without consuming it.
///
/// Writes the payload length to `*out_len` on [`DN_OK`], or returns [`DN_EMPTY`] when no payload
/// result is ready, [`DN_INVALID`] if `storage`/`out_len` is null/misaligned, or [`DN_STATE`] if
/// `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
/// - If non-null and aligned, `out_len` must point to a writable `u16` (may be uninitialized on
///   entry) disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_peek_result_len(
    storage: *mut DnUcmmStorage,
    out_len: *mut u16,
) -> i32 {
    if !valid(out_len) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out_len` contract.
    unsafe {
        with_ucmm(storage, |s| {
            let Some(len) = s.client.peek_result_len() else {
                return DN_EMPTY;
            };
            // SAFETY: `out_len` was validated non-null and aligned and is writable and disjoint from `storage`.
            out_len.write(len as u16);
            DN_OK
        })
    }
}

/// Consumes a completed UCMM session result into `data` and `out`.
///
/// Returns [`DN_OK`] when a result (success or protocol error, reported in `out.status`) is
/// consumed, [`DN_EMPTY`] when no result is ready, [`DN_TOO_SMALL`] with `out.status == DN_TOO_SMALL`
/// and `out.length` set to the required byte count without consuming the pending result,
/// [`DN_INVALID`] if `storage`/`out` is null/misaligned or `data` is null with `capacity > 0`, or
/// [`DN_STATE`] if `storage` is inactive (without modifying `*out` or `data`).
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnSessionResult`] (may be
///   uninitialized on entry).
/// - When `capacity > 0`, `data` must point to `capacity` writable bytes (`data` may be null only
///   when `capacity == 0`; bytes may be uninitialized on entry, and only `data[..out.length]` is
///   guaranteed initialized when `out.status == DN_OK`).
/// - `storage`, `data`, and `out` must be pairwise disjoint for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_take_result(
    storage: *mut DnUcmmStorage,
    data: *mut u8,
    capacity: u16,
    out: *mut DnSessionResult,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    let out_buf = match OutputBuffer::new(data, usize::from(capacity)) {
        Ok(buf) => buf,
        Err(err) => return err,
    };
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out`/`data` contract.
    unsafe {
        with_ucmm(storage, |s| {
            let client = &mut s.client;
            if !client.has_result() {
                return DN_EMPTY;
            }
            if let Some(needed) = client.peek_result_len()
                && out_buf.len() < needed
            {
                // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
                out.write(DnSessionResult {
                    status: DN_TOO_SMALL,
                    length: needed as u16,
                    ..DnSessionResult::default()
                });
                return DN_TOO_SMALL;
            }
            let mut stage = [0u8; SESSION_EXPLICIT_CAP];
            let cap = out_buf.len().min(stage.len());
            match client.take_result(&mut stage[..cap]) {
                Ok(Some(resp)) => {
                    // SAFETY: `resp.len <= cap <= out_buf.len()` and `out_buf` is disjoint from `stage`.
                    let _ = out_buf.write_from(&stage[..resp.len]);
                    // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
                    out.write(DnSessionResult {
                        status: DN_OK,
                        length: resp.len as u16,
                        connection_instance: resp.instance,
                        service: resp.service,
                        general: 0,
                        additional: 0,
                    });
                    DN_OK
                }
                Ok(None) => DN_EMPTY,
                Err(err) => {
                    let mut res = DnSessionResult::client_error(err);
                    res.connection_instance = client.instance().unwrap_or(0);
                    // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
                    out.write(res);
                    DN_OK
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ucmm_failed_negotiation_keeps_instance_for_close_and_checks_session_kind() {
        let mut storage = DnUcmmStorage {
            bytes: [0; UCMM_STORAGE_BYTES],
        };
        let opened = DnCanFrame {
            id: 0x742,
            len: 6,
            data: [1, 0xcb, 0xf, 0, 0x34, 0x12, 0, 0],
        };
        let mut tx = DnCanFrame {
            id: 0,
            len: 0,
            data: [0; 8],
        };
        let mut result = DnSessionResult::default();
        let mut instance = 0;
        let mut buf = [0u8; 64];
        // SAFETY: All storage and output pointers are stack-owned, aligned, and disjoint.
        unsafe {
            assert_eq!(
                dn_ucmm_init(&mut storage, UCMM_STORAGE_BYTES, 1, 2, 3, 5),
                DN_INVALID
            );
            assert_eq!(
                dn_ucmm_init(&mut storage, UCMM_STORAGE_BYTES, 1, 2, 3, 1),
                DN_OK
            );
            assert_eq!(
                dn_group2_deinit((&raw mut storage).cast::<DnGroup2Storage>()),
                DN_STATE
            );
            assert_eq!(
                dn_group2_pending_tx((&raw mut storage).cast::<DnGroup2Storage>(), &mut tx),
                DN_STATE
            );
            assert_eq!(dn_ucmm_instance(&mut storage, &mut instance), DN_EMPTY);
            assert_eq!(dn_ucmm_tx_result(&mut storage, 1), DN_OK);
            assert_eq!(dn_ucmm_on_frame(&mut storage, &opened), DN_OK);
            assert_eq!(
                dn_ucmm_take_result(
                    &mut storage,
                    buf.as_mut_ptr(),
                    buf.len() as u16,
                    &mut result
                ),
                DN_OK
            );
            assert_eq!(result.status, DN_UNSUPPORTED_FORMAT);
            assert_eq!(result.connection_instance, 0x1234);
            assert_eq!(dn_ucmm_instance(&mut storage, &mut instance), DN_OK);
            assert_eq!(instance, 0x1234);
            assert_eq!(dn_ucmm_close(&mut storage), DN_OK);
            assert_eq!(dn_ucmm_pending_tx(&mut storage, &mut tx), DN_OK);
            assert_eq!(&tx.data[1..4], &[0x4c, 0x34, 0x12]);
            assert_eq!(dn_ucmm_tx_result(&mut storage, 1), DN_OK);
            tx.id = 0x742;
            tx.len = 2;
            tx.data[0] = (tx.data[0] & 0x40) | 1;
            tx.data[1] = 0xcc;
            assert_eq!(dn_ucmm_on_frame(&mut storage, &tx), DN_OK);
            assert_eq!(
                dn_ucmm_take_result(
                    &mut storage,
                    buf.as_mut_ptr(),
                    buf.len() as u16,
                    &mut result
                ),
                DN_OK
            );
            assert_eq!(result.status, DN_OK);
            assert_eq!(result.connection_instance, 0x1234);
            assert_eq!(dn_ucmm_instance(&mut storage, &mut instance), DN_EMPTY);
            assert_eq!(dn_ucmm_deinit(&mut storage), DN_OK);
        }
    }

    #[test]
    fn link_loss_retains_ucmm_instance_from_a_late_open_reply() {
        let mut storage = DnGroup2Storage {
            bytes: [0; GROUP2_STORAGE_BYTES],
        };
        let opened = DnCanFrame {
            id: 0x742,
            len: 6,
            data: [1, 0xcb, 2, 0, 0x34, 0x12, 0, 0],
        };
        let mut result = DnSessionResult::default();
        let mut buf = [0u8; 64];
        // SAFETY: All storage and output pointers are stack-owned, aligned, and disjoint.
        unsafe {
            assert_eq!(
                dn_group2_init(&mut storage, GROUP2_STORAGE_BYTES, 1, 2),
                DN_OK
            );
            assert_eq!(dn_group2_tx_result(&mut storage, 1), DN_OK);
            assert_eq!(dn_group2_on_time(&mut storage, 1_000), DN_OK);
            assert_eq!(dn_group2_on_frame(&mut storage, &opened), DN_OK);
            assert_eq!(dn_group2_link_lost(&mut storage), DN_OK);
            assert_eq!(
                dn_group2_take_result(
                    &mut storage,
                    buf.as_mut_ptr(),
                    buf.len() as u16,
                    core::ptr::null_mut()
                ),
                DN_INVALID
            );
            assert_eq!(
                dn_group2_take_result(
                    &mut storage,
                    buf.as_mut_ptr(),
                    buf.len() as u16,
                    &mut result
                ),
                DN_OK
            );
            assert_eq!(dn_group2_deinit(&mut storage), DN_OK);
        }
        assert_eq!(result.status, DN_GROUP2_CLOSE_UNCONFIRMED);
        assert_eq!(result.connection_instance, 0x1234);
    }

    #[test]
    fn group2_and_ucmm_fragmented_explicit_and_non_destructive_too_small() {
        let mut g2 = DnGroup2Storage {
            bytes: [0; GROUP2_STORAGE_BYTES],
        };
        let mut out = DnSessionResult::default();
        let mut buf = [0u8; 64];
        let mut tx = DnCanFrame {
            id: 0,
            len: 0,
            data: [0; 8],
        };
        // SAFETY: All storage and output pointers are stack-owned, aligned, and disjoint.
        unsafe {
            assert_eq!(dn_group2_init(&mut g2, GROUP2_STORAGE_BYTES, 1, 2), DN_OK);
            assert_eq!(dn_group2_tx_result(&mut g2, 1), DN_OK);
            assert_eq!(dn_group2_on_time(&mut g2, 1_000), DN_OK);
            assert_eq!(dn_group2_tx_result(&mut g2, 1), DN_OK);
            assert_eq!(dn_group2_on_time(&mut g2, 2_000), DN_OK);
            // Allocate
            assert_eq!(dn_group2_tx_result(&mut g2, 1), DN_OK);
            let alloc_rsp = DnCanFrame {
                id: 0x413,
                len: 3,
                data: [1, 0xcb, 0, 0, 0, 0, 0, 0],
            };
            assert_eq!(dn_group2_on_frame(&mut g2, &alloc_rsp), DN_OK);
            assert_eq!(
                dn_group2_take_result(&mut g2, buf.as_mut_ptr(), 0, &mut out),
                DN_TOO_SMALL
            );
            assert_eq!(out.length, 1);
            assert_eq!(
                dn_group2_take_result(&mut g2, buf.as_mut_ptr(), 1, &mut out),
                DN_OK
            );
            assert_eq!(out.status, DN_OK);
            assert_eq!(out.length, 1);
            assert_eq!(buf[0], 0);

            // Fragmented explicit write (10 bytes total)
            let req = DnRequest {
                class_id: 4,
                instance_id: 9,
                attribute_id: 3,
                service: 0x10,
                has_attribute: 1,
            };
            let payload = [1u8, 2, 3, 4, 5, 6];
            assert_eq!(
                dn_group2_explicit(&mut g2, &req, payload.as_ptr(), payload.len() as u16),
                DN_OK
            );
            assert_eq!(dn_group2_pending_tx(&mut g2, &mut tx), DN_OK);
            let hdr = tx.data[0] & 0x7f;
            assert_eq!(dn_group2_tx_result(&mut g2, 1), DN_OK);
            let ack0 = DnCanFrame {
                id: 0x413,
                len: 3,
                data: [hdr | 0x80, 0xc0, 0, 0, 0, 0, 0, 0],
            };
            assert_eq!(dn_group2_on_frame(&mut g2, &ack0), DN_OK);
            assert_eq!(dn_group2_pending_tx(&mut g2, &mut tx), DN_OK);
            assert_eq!(dn_group2_tx_result(&mut g2, 1), DN_OK);
            let ack1 = DnCanFrame {
                id: 0x413,
                len: 3,
                data: [hdr | 0x80, 0xc1, 0, 0, 0, 0, 0, 0],
            };
            assert_eq!(dn_group2_on_frame(&mut g2, &ack1), DN_OK);

            // Fragmented explicit response (8 payload bytes)
            let r0 = DnCanFrame {
                id: 0x413,
                len: 8,
                data: [hdr | 0x80, 0x00, 0x90, 9, 8, 7, 6, 5],
            };
            assert_eq!(dn_group2_on_frame(&mut g2, &r0), DN_OK);
            assert_eq!(dn_group2_tx_result(&mut g2, 1), DN_OK);
            let r1 = DnCanFrame {
                id: 0x413,
                len: 5,
                data: [hdr | 0x80, 0x81, 4, 3, 2, 0, 0, 0],
            };
            assert_eq!(dn_group2_on_frame(&mut g2, &r1), DN_OK);
            assert_eq!(dn_group2_tx_result(&mut g2, 1), DN_OK);

            let mut peek = 0u16;
            assert_eq!(dn_group2_peek_result_len(&mut g2, &mut peek), DN_OK);
            assert_eq!(peek, 8);
            assert_eq!(
                dn_group2_take_result(&mut g2, buf.as_mut_ptr(), 4, &mut out),
                DN_TOO_SMALL
            );
            assert_eq!(out.length, 8);
            assert_eq!(
                dn_group2_take_result(&mut g2, buf.as_mut_ptr(), 8, &mut out),
                DN_OK
            );
            assert_eq!(out.service, 0x90);
            assert_eq!(out.length, 8);
            assert_eq!(&buf[..8], &[9, 8, 7, 6, 5, 4, 3, 2]);
            assert_eq!(dn_group2_deinit(&mut g2), DN_OK);
        }
    }

    #[test]
    fn take_result_handles_uninitialized_output_buffers_and_inactive_storage() {
        let mut g2 = DnGroup2Storage {
            bytes: [0; GROUP2_STORAGE_BYTES],
        };
        let mut ucmm = DnUcmmStorage {
            bytes: [0; UCMM_STORAGE_BYTES],
        };
        let mut uninit_buf = MaybeUninit::<[u8; 64]>::uninit();
        let mut res = DnSessionResult {
            status: 99,
            length: 77,
            ..DnSessionResult::default()
        };
        // SAFETY: Inactive storage must return `DN_STATE` without writing `res` or `uninit_buf`.
        unsafe {
            assert_eq!(
                dn_group2_take_result(&mut g2, uninit_buf.as_mut_ptr().cast(), 64, &mut res),
                DN_STATE
            );
            assert_eq!(
                dn_ucmm_take_result(&mut ucmm, uninit_buf.as_mut_ptr().cast(), 64, &mut res),
                DN_STATE
            );
        }
        assert_eq!((res.status, res.length), (99, 77));

        let alloc_rsp = DnCanFrame {
            id: 0x413,
            len: 3,
            data: [1, 0xcb, 0x02, 0, 0, 0, 0, 0],
        };
        // SAFETY: Stack-owned storage and uninitialized output buffer are valid and disjoint.
        unsafe {
            assert_eq!(dn_group2_init(&mut g2, GROUP2_STORAGE_BYTES, 1, 2), DN_OK);
            assert_eq!(dn_group2_tx_result(&mut g2, 1), DN_OK);
            assert_eq!(dn_group2_on_time(&mut g2, 1_000), DN_OK);
            assert_eq!(dn_group2_tx_result(&mut g2, 1), DN_OK);
            assert_eq!(dn_group2_on_time(&mut g2, 2_000), DN_OK);
            assert_eq!(dn_group2_tx_result(&mut g2, 1), DN_OK);
            assert_eq!(dn_group2_on_frame(&mut g2, &alloc_rsp), DN_OK);
            assert_eq!(
                dn_group2_take_result(&mut g2, uninit_buf.as_mut_ptr().cast(), 64, &mut res),
                DN_OK
            );
            assert_eq!((res.status, res.length), (DN_OK, 1));
            assert_eq!(uninit_buf.as_ptr().cast::<u8>().read(), 0x02);
            assert_eq!(dn_group2_deinit(&mut g2), DN_OK);
        }
    }
}
