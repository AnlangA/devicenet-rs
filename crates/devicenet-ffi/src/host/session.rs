//! C originator sessions for predefined Group 2 and dynamic UCMM connections
//! with built-in explicit and Poll fragmentation.

use super::{
    DN_COMPETING_CONTROLLER, DN_FRAGMENT_REJECTED, DN_FRAGMENTED_RESPONSE,
    DN_GROUP2_CLOSE_UNCONFIRMED, DN_GROUP2_OPEN_REJECTED, DN_GROUP2_UCMM_CAPABLE,
    DN_GROUP2_UNEXPECTED_RESPONSE, DN_LINK_LOST, DN_MALFORMED_RESPONSE, DN_POLL_NOT_CONFIGURED,
    DN_REMOTE_ERROR, DN_TIMEOUT, DN_TOO_LARGE, DN_UNSUPPORTED_FORMAT,
};
use crate::{
    DN_BUSY, DN_EMPTY, DN_INVALID, DN_OK, DN_STATE, DN_TOO_SMALL, DnCanFrame, DnRequest, DnStatus,
    DnTxToken, OutputBuffer, read_input_slice, slot::FfiSlot, valid,
};
use core::fmt;
use core::mem::{ManuallyDrop, MaybeUninit};
use devicenet_core::protocol::{connection, service};
use devicenet_core::{
    ExplicitGroup, MacId, Node, ObjectPath, Request, TxCompletion, TxOutcome, TxToken,
};
use devicenet_host::{
    AdmissionError, ClientError, Group2Admission, Group2Client, Group2Outcome, Group2State,
    PollSizes, UcmmClient, UcmmGroupSpec, UcmmOutcome, UcmmState,
};

/// Maximum explicit message body capacity in standalone Group 2 / UCMM sessions (`64` bytes).
pub const DN_SESSION_EXPLICIT_CAP: usize = 64;
/// Maximum Poll I/O payload capacity in standalone Group 2 sessions (`255` bytes).
pub const DN_SESSION_IO_CAP: usize = 255;
const SESSION_RESULT_STAGE_CAP: usize = if DN_SESSION_IO_CAP > DN_SESSION_EXPLICIT_CAP {
    DN_SESSION_IO_CAP
} else {
    DN_SESSION_EXPLICIT_CAP
};

/// Byte size of [`DnGroup2Storage`] (`1024` bytes, 8-byte aligned).
pub const DN_GROUP2_STORAGE_BYTES: usize = 1024;
/// Backing `uint64_t` word count of [`DnGroup2Storage`] (`128`).
pub const DN_GROUP2_STORAGE_WORDS: usize = 128;
/// Byte size of [`DnUcmmStorage`] (`512` bytes, 8-byte aligned).
pub const DN_UCMM_STORAGE_BYTES: usize = 512;
/// Backing `uint64_t` word count of [`DnUcmmStorage`] (`64`).
pub const DN_UCMM_STORAGE_WORDS: usize = 64;

const _: () = assert!(
    DN_GROUP2_STORAGE_WORDS * 8 == DN_GROUP2_STORAGE_BYTES
        && DN_UCMM_STORAGE_WORDS * 8 == DN_UCMM_STORAGE_BYTES,
    "session storage word counts must match byte sizes"
);

const GROUP2_MARKER: u32 = u32::from_le_bytes(*b"DNG2");
const UCMM_MARKER: u32 = u32::from_le_bytes(*b"DNUE");

// Top 2 bits of `Group2Client` tokens use tags 0..=2; reserve tag 3 for `Group2Admission`
// so stale prequalification tokens can never collide with post-allocation tokens.
const ADMISSION_TOKEN_SHIFT: u32 = 30;
const ADMISSION_TOKEN_TAG: u32 = 3;
const ADMISSION_TOKEN_MASK: u32 = 0x3FFF_FFFF;

/// Standalone Group 2 session lifecycle state (`dn_group2_state_t`, `DN_GROUP2_*`).
pub type DnGroup2State = u8;

/// Vol. 3 §3-15.1 UCMM prequalification handshake is in progress (`0`).
pub const DN_GROUP2_ADMITTING: DnGroup2State = 0;
/// Group 2 Master/Slave allocation request is in flight (`1`).
pub const DN_GROUP2_ALLOCATING: DnGroup2State = 1;
/// Explicit connection is allocated; Poll EPR must be configured before polling (`2`).
pub const DN_GROUP2_CONFIGURING_POLL: DnGroup2State = 2;
/// Explicit and Poll connections are ready (`3`).
pub const DN_GROUP2_READY: DnGroup2State = 3;
/// Operation outcome or ownership is uncertain; release or requalify (`4`).
pub const DN_GROUP2_UNCERTAIN: DnGroup2State = 4;
/// Session is closed or link admission was lost (`5`).
pub const DN_GROUP2_CLOSED: DnGroup2State = 5;

/// Standalone dynamic UCMM session lifecycle state (`dn_ucmm_state_t`, `DN_UCMM_*`).
pub type DnUcmmState = u8;

/// UCMM Open handshake is in flight (`0`).
pub const DN_UCMM_OPENING: DnUcmmState = 0;
/// Dynamic explicit connection is open (`1`).
pub const DN_UCMM_OPEN: DnUcmmState = 1;
/// UCMM Close request is in flight (`2`).
pub const DN_UCMM_CLOSING: DnUcmmState = 2;
/// Outcome is uncertain; if `dn_ucmm_instance` is present, caller may still close (`3`).
pub const DN_UCMM_UNCERTAIN: DnUcmmState = 3;
/// Dynamic connection is closed or link admission was lost (`4`).
pub const DN_UCMM_CLOSED: DnUcmmState = 4;

/// Opaque, 8-byte-aligned caller-owned storage for one Group 2 session (`dn_group2_storage_t`).
///
/// Zero-initialize before first use (`DN_STORAGE_INIT`), pass `sizeof(dn_group2_storage_t)` to
/// [`dn_group2_init`], keep at a fixed address while live, and serialize all calls until
/// [`dn_group2_deinit`] returns [`DN_OK`].
///
/// Rust callers must use `MaybeUninit::<DnGroup2Storage>::zeroed()` and pass its
/// `as_mut_ptr()`. Never call `assume_init` on this storage. Internal padding may
/// remain uninitialized after a failed initialization or deinitialization.
#[repr(C)]
pub struct DnGroup2Storage {
    /// Opaque backing words. After zero-initialization, never read, modify or copy them directly.
    pub words: [u64; DN_GROUP2_STORAGE_WORDS],
}

impl fmt::Debug for DnGroup2Storage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DnGroup2Storage").finish_non_exhaustive()
    }
}

/// Opaque, 8-byte-aligned caller-owned storage for one UCMM session (`dn_ucmm_storage_t`).
///
/// Zero-initialize before first use (`DN_STORAGE_INIT`), pass `sizeof(dn_ucmm_storage_t)` to
/// [`dn_ucmm_init`], keep at a fixed address while live, and serialize all calls until
/// [`dn_ucmm_deinit`] returns [`DN_OK`].
///
/// Rust callers must use `MaybeUninit::<DnUcmmStorage>::zeroed()` and pass its
/// `as_mut_ptr()`. Never call `assume_init` on this storage. Internal padding may
/// remain uninitialized after a failed initialization or deinitialization.
#[repr(C)]
pub struct DnUcmmStorage {
    /// Opaque backing words. After zero-initialization, never read, modify or copy them directly.
    pub words: [u64; DN_UCMM_STORAGE_WORDS],
}

impl fmt::Debug for DnUcmmStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DnUcmmStorage").finish_non_exhaustive()
    }
}

/// Result metadata returned by [`dn_group2_take_result`] and [`dn_ucmm_take_result`]
/// (`dn_session_result_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnSessionResult {
    /// Operation status code ([`DN_OK`] or a negative `DN_*` protocol error).
    pub status: DnStatus,
    /// Payload bytes written into `data` on success, or required byte count on [`DN_TOO_SMALL`].
    pub length: u16,
    /// Connection instance ID (`1` for Group 2 explicit, `2` for Poll, or dynamic UCMM instance).
    pub connection_instance: u16,
    /// CIP reply service code (for example `0x8E`, `0xCB`, `0xCC`, or `0` for Poll).
    pub service: u8,
    /// CIP General Status byte on [`DN_GROUP2_OPEN_REJECTED`]/[`DN_REMOTE_ERROR`], or fragment ACK
    /// status byte on [`DN_FRAGMENT_REJECTED`].
    pub general: u8,
    /// First CIP Additional Status byte on [`DN_GROUP2_OPEN_REJECTED`] or [`DN_REMOTE_ERROR`].
    pub additional: u8,
    /// Raw negotiated explicit body format wire byte on Allocate / UCMM Open replies (`0` otherwise).
    pub body_format: u8,
}

impl DnSessionResult {
    const fn with_status(status: DnStatus) -> Self {
        Self {
            status,
            length: 0,
            connection_instance: 0,
            service: 0,
            general: 0,
            additional: 0,
            body_format: 0,
        }
    }

    fn admission(error: AdmissionError) -> Self {
        match error {
            AdmissionError::CompetingController => Self::with_status(DN_COMPETING_CONTROLLER),
            AdmissionError::RemoteUcmm => Self::with_status(DN_GROUP2_UCMM_CAPABLE),
            AdmissionError::OpenRejected(err) => {
                let (general, additional) = err.codes();
                Self {
                    general,
                    additional,
                    ..Self::with_status(DN_GROUP2_OPEN_REJECTED)
                }
            }
            AdmissionError::UnexpectedResponse => Self::with_status(DN_GROUP2_UNEXPECTED_RESPONSE),
            AdmissionError::CloseUnconfirmed { instance } => Self {
                connection_instance: instance,
                ..Self::with_status(DN_GROUP2_CLOSE_UNCONFIRMED)
            },
            _ => Self::with_status(DN_INVALID),
        }
    }

    pub(super) fn client_status(error: ClientError) -> DnStatus {
        Self::client_error(error).status
    }

    fn client_error(error: ClientError) -> Self {
        match error {
            ClientError::TooLarge => Self::with_status(DN_TOO_LARGE),
            ClientError::BufferTooSmall { required } => Self {
                length: required,
                ..Self::with_status(DN_TOO_SMALL)
            },
            ClientError::Busy => Self::with_status(DN_BUSY),
            ClientError::NotConnected => Self::with_status(DN_STATE),
            ClientError::PollNotConfigured => Self::with_status(DN_POLL_NOT_CONFIGURED),
            ClientError::UnsupportedFormat => Self::with_status(DN_UNSUPPORTED_FORMAT),
            ClientError::FragmentedResponse => Self::with_status(DN_FRAGMENTED_RESPONSE),
            ClientError::FragmentRejected { status } => Self {
                general: status,
                ..Self::with_status(DN_FRAGMENT_REJECTED)
            },
            ClientError::MalformedResponse => Self::with_status(DN_MALFORMED_RESPONSE),
            ClientError::Timeout => Self::with_status(DN_TIMEOUT),
            ClientError::LinkLost => Self::with_status(DN_LINK_LOST),
            ClientError::Remote(err) => {
                let (general, additional) = err.codes();
                Self {
                    general,
                    additional,
                    ..Self::with_status(DN_REMOTE_ERROR)
                }
            }
            ClientError::InvalidAddress | ClientError::InvalidRequest | _ => {
                Self::with_status(DN_INVALID)
            }
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Group2Tag {
    Admitting,
    Client,
    Stopped,
}

#[repr(C)]
union Group2Payload {
    admitting: ManuallyDrop<MaybeUninit<Group2Admission>>,
    client: ManuallyDrop<MaybeUninit<Group2Client<DN_SESSION_EXPLICIT_CAP, DN_SESSION_IO_CAP>>>,
    stopped: MaybeUninit<Option<DnSessionResult>>,
}

const _: () = assert!(
    !core::mem::needs_drop::<Group2Admission>(),
    "Group2Payload ManuallyDrop assumes Group2Admission has no Drop glue"
);
const _: () = assert!(
    !core::mem::needs_drop::<Group2Client<DN_SESSION_EXPLICIT_CAP, DN_SESSION_IO_CAP>>(),
    "Group2Payload ManuallyDrop assumes Group2Client has no Drop glue"
);

enum Group2PhaseRef<'a> {
    Admitting(&'a Group2Admission),
    Client(&'a Group2Client<DN_SESSION_EXPLICIT_CAP, DN_SESSION_IO_CAP>),
    Stopped,
}

enum Group2PhaseMut<'a> {
    Admitting(&'a mut Group2Admission),
    Client(&'a mut Group2Client<DN_SESSION_EXPLICIT_CAP, DN_SESSION_IO_CAP>),
    Stopped(&'a mut Option<DnSessionResult>),
}

struct Group2Inner {
    now_ms: u64,
    tag: Group2Tag,
    payload: Group2Payload,
}

type Group2Slot = FfiSlot<Group2Inner, GROUP2_MARKER>;

struct UcmmInner {
    now_ms: u64,
    client: UcmmClient<DN_SESSION_EXPLICIT_CAP>,
}

type UcmmSlot = FfiSlot<UcmmInner, UCMM_MARKER>;

const _: () = Group2Slot::assert_fits::<DnGroup2Storage>();
const _: () = UcmmSlot::assert_fits::<DnUcmmStorage>();

const fn tag_admission_token(token: TxToken) -> DnTxToken {
    (ADMISSION_TOKEN_TAG << ADMISSION_TOKEN_SHIFT) | (token.raw() & ADMISSION_TOKEN_MASK)
}

impl Group2Inner {
    fn phase(&self) -> Group2PhaseRef<'_> {
        match self.tag {
            Group2Tag::Admitting => {
                // SAFETY: `self.tag == Group2Tag::Admitting` guarantees `payload.admitting` is initialized.
                let slot = unsafe { &self.payload.admitting };
                // SAFETY: `payload.admitting` was initialized before setting `Group2Tag::Admitting`.
                Group2PhaseRef::Admitting(unsafe { slot.assume_init_ref() })
            }
            Group2Tag::Client => {
                // SAFETY: `self.tag == Group2Tag::Client` guarantees `payload.client` is initialized.
                let slot = unsafe { &self.payload.client };
                // SAFETY: `payload.client` was initialized before setting `Group2Tag::Client`.
                Group2PhaseRef::Client(unsafe { slot.assume_init_ref() })
            }
            Group2Tag::Stopped => Group2PhaseRef::Stopped,
        }
    }

    fn phase_mut(&mut self) -> Group2PhaseMut<'_> {
        match self.tag {
            Group2Tag::Admitting => {
                // SAFETY: `self.tag == Group2Tag::Admitting` guarantees `payload.admitting` is initialized.
                let slot = unsafe { &mut self.payload.admitting };
                // SAFETY: `payload.admitting` was initialized before setting `Group2Tag::Admitting`.
                Group2PhaseMut::Admitting(unsafe { slot.assume_init_mut() })
            }
            Group2Tag::Client => {
                // SAFETY: `self.tag == Group2Tag::Client` guarantees `payload.client` is initialized.
                let slot = unsafe { &mut self.payload.client };
                // SAFETY: `payload.client` was initialized before setting `Group2Tag::Client`.
                Group2PhaseMut::Client(unsafe { slot.assume_init_mut() })
            }
            Group2Tag::Stopped => {
                // SAFETY: `self.tag == Group2Tag::Stopped` guarantees `payload.stopped` is initialized.
                let slot = unsafe { &mut self.payload.stopped };
                // SAFETY: `payload.stopped` was initialized before setting `Group2Tag::Stopped`.
                Group2PhaseMut::Stopped(unsafe { slot.assume_init_mut() })
            }
        }
    }

    fn stop_with(&mut self, result: DnSessionResult) {
        // SAFETY: All `Group2Payload` variants have no drop glue (`!needs_drop`); writing
        // `payload.stopped` and immediately updating `self.tag = Group2Tag::Stopped` preserves the invariant.
        let slot = unsafe { &mut self.payload.stopped };
        slot.write(Some(result));
        self.tag = Group2Tag::Stopped;
    }

    fn advance(&mut self) {
        let result = if let Group2PhaseMut::Admitting(node) = self.phase_mut() {
            node.take_result()
        } else {
            return;
        };
        let Some(result) = result else {
            return;
        };
        match result {
            Ok(proof) => {
                // SAFETY: `Group2Admission` and `Group2Client` have no drop glue (`!needs_drop`);
                // obtaining `&mut MaybeUninit<Group2Client>` before `allocate_in_place` avoids
                // staging `Group2Client` in a `Group2Phase` enum temporary.
                let slot = unsafe { &mut *self.payload.client };
                let client = Group2Client::allocate_in_place(slot, proof);
                client.on_time(self.now_ms);
                self.tag = Group2Tag::Client;
            }
            Err(error) => self.stop_with(DnSessionResult::admission(error)),
        }
    }

    fn node(&mut self) -> Option<&mut dyn Node> {
        match self.phase_mut() {
            Group2PhaseMut::Admitting(node) => Some(node),
            Group2PhaseMut::Client(node) => Some(node),
            Group2PhaseMut::Stopped(_) => None,
        }
    }

    fn begin(
        &mut self,
        f: impl FnOnce(
            &mut Group2Client<DN_SESSION_EXPLICIT_CAP, DN_SESSION_IO_CAP>,
        ) -> Result<(), ClientError>,
    ) -> DnStatus {
        self.advance();
        match self.phase_mut() {
            Group2PhaseMut::Client(client) => {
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
    f: impl FnOnce(&mut Group2Inner) -> DnStatus,
) -> DnStatus {
    // SAFETY: Caller upholds the `DnGroup2Storage` lifecycle and serialization contract.
    unsafe { Group2Slot::with(storage, f) }
}

/// Runs `f` on a live UCMM session inside `storage`.
///
/// # Safety
/// If non-null and aligned, `storage` must point to caller-owned `DnUcmmStorage` zero-initialized
/// before first use and accessed serially per `include/devicenet_host.h`.
unsafe fn with_ucmm(
    storage: *mut DnUcmmStorage,
    f: impl FnOnce(&mut UcmmInner) -> DnStatus,
) -> DnStatus {
    // SAFETY: Caller upholds the `DnUcmmStorage` lifecycle and serialization contract.
    unsafe { UcmmSlot::with(storage, f) }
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
) -> Result<Request<'a>, DnStatus> {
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
    if usize::from(len) > DN_SESSION_EXPLICIT_CAP {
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

fn decode_ucmm_group(group_select: u8, source_id: u8) -> Result<UcmmGroupSpec, DnStatus> {
    let Some(group) = ExplicitGroup::from_select(group_select) else {
        return Err(DN_INVALID);
    };
    if source_id > group.max_id() {
        return Err(DN_INVALID);
    }
    Ok(match group {
        ExplicitGroup::One => UcmmGroupSpec::Group1 { source_id },
        ExplicitGroup::Two => UcmmGroupSpec::Group2,
        ExplicitGroup::Three => UcmmGroupSpec::Group3 { source_id },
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
) -> DnStatus {
    let (Some(local), Some(remote)) = (MacId::new(local), MacId::new(remote)) else {
        return DN_INVALID;
    };
    if local == remote {
        return DN_INVALID;
    }
    let init = |slot: &mut MaybeUninit<Group2Inner>| -> Result<(), DnStatus> {
        let admission =
            Group2Admission::new(local, remote).map_err(DnSessionResult::client_status)?;
        let ptr = slot.as_mut_ptr();
        // SAFETY: `ptr` points to aligned caller-owned `MaybeUninit<Group2Inner>`.
        let now_ptr = unsafe { &raw mut (*ptr).now_ms };
        // SAFETY: `now_ptr` points to uninitialized `now_ms` inside `slot`.
        unsafe { now_ptr.write(0) };
        // SAFETY: `ptr` points to aligned caller-owned `MaybeUninit<Group2Inner>`.
        let tag_ptr = unsafe { &raw mut (*ptr).tag };
        // SAFETY: `tag_ptr` points to uninitialized `tag` inside `slot`.
        unsafe { tag_ptr.write(Group2Tag::Admitting) };
        // SAFETY: `ptr` points to aligned caller-owned `MaybeUninit<Group2Inner>`.
        let payload_ptr = unsafe { &raw mut (*ptr).payload };
        let admitting_ptr = payload_ptr.cast::<ManuallyDrop<MaybeUninit<Group2Admission>>>();
        // SAFETY: `admitting_ptr` points to uninitialized `admitting` inside `slot`.
        unsafe { admitting_ptr.write(ManuallyDrop::new(MaybeUninit::new(admission))) };
        Ok(())
    };
    // SAFETY: Caller upholds the `DnGroup2Storage` zero-initialization and serialization contract.
    unsafe { Group2Slot::try_init_in_place(storage, storage_bytes, init) }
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
pub unsafe extern "C" fn dn_group2_deinit(storage: *mut DnGroup2Storage) -> DnStatus {
    // SAFETY: Caller upholds the `DnGroup2Storage` lifecycle and serialization contract.
    unsafe { Group2Slot::deinit(storage) }
}

/// Queries the current Group 2 session state ([`DnGroup2State`], `DN_GROUP2_*`).
///
/// Writes `0` (Admitting) through `5` (Closed) to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if
/// `storage`/`out` is null/misaligned, or [`DN_STATE`] if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnGroup2State`] (may be
///   uninitialized on entry) disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_state(
    storage: *mut DnGroup2Storage,
    out: *mut DnGroup2State,
) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |s: &mut Group2Inner| {
        s.advance();
        let state = match s.phase() {
            Group2PhaseRef::Admitting(_) => DN_GROUP2_ADMITTING,
            Group2PhaseRef::Client(node) => match node.state() {
                Group2State::Allocating => DN_GROUP2_ALLOCATING,
                Group2State::ConfiguringPoll => DN_GROUP2_CONFIGURING_POLL,
                Group2State::Ready => DN_GROUP2_READY,
                Group2State::Uncertain => DN_GROUP2_UNCERTAIN,
                Group2State::Closed => DN_GROUP2_CLOSED,
                _ => return DN_INVALID,
            },
            Group2PhaseRef::Stopped => DN_GROUP2_CLOSED,
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out.write(state) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_group2(storage, op) }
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
pub unsafe extern "C" fn dn_group2_on_time(storage: *mut DnGroup2Storage, now_ms: u64) -> DnStatus {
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
) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |s: &mut Group2Inner| {
        s.advance();
        let Some(deadline) = s.node().and_then(|node| node.next_deadline()) else {
            return DN_EMPTY;
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out.write(deadline) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_group2(storage, op) }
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
) -> DnStatus {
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

/// Peeks the next pending outbound CAN frame and completion token from the Group 2 session.
///
/// Writes the frame into `*out` and, when `token` is non-null, writes its matching completion
/// token into `*token` on [`DN_OK`]. Returns [`DN_EMPTY`] when no outbound frame is pending,
/// [`DN_INVALID`] if `storage`/`out` is null/misaligned or `token` is non-null and misaligned, or
/// [`DN_STATE`] if `storage` is inactive.
///
/// A null `token` is for inspection only. Before submitting a frame to the CAN
/// driver, obtain both the frame and its token in the same call. Report the
/// driver's outcome with [`dn_group2_tx_complete`] and that exact token.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnCanFrame`] (may be uninitialized
///   on entry).
/// - If non-null and aligned, `token` must point to a writable [`DnTxToken`] (may be uninitialized
///   on entry).
/// - `storage`, `out`, and (when non-null) `token` must be pairwise disjoint for the duration of
///   the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_pending_tx(
    storage: *mut DnGroup2Storage,
    out: *mut DnCanFrame,
    token: *mut DnTxToken,
) -> DnStatus {
    if !valid(out) || (!token.is_null() && !valid(token)) {
        return DN_INVALID;
    }
    let op = |s: &mut Group2Inner| {
        s.advance();
        let (raw_frame, raw_token) = match s.phase() {
            Group2PhaseRef::Admitting(node) => {
                let Some(pending) = node.pending_tx() else {
                    return DN_EMPTY;
                };
                (
                    DnCanFrame::from(pending.frame),
                    tag_admission_token(pending.token),
                )
            }
            Group2PhaseRef::Client(node) => {
                let Some(pending) = node.pending_tx() else {
                    return DN_EMPTY;
                };
                (DnCanFrame::from(pending.frame), pending.token.raw())
            }
            Group2PhaseRef::Stopped => return DN_EMPTY,
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out.write(raw_frame) };
        if !token.is_null() {
            // SAFETY: `token` is non-null, aligned, writable, and disjoint from `storage` and `out`.
            unsafe { token.write(raw_token) };
        }
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_group2(storage, op) }
}

/// Reports completion or cancellation of the pending Group 2 transmission identified by `token`.
///
/// Pass `sent = 1` when transmitted or `sent = 0` when cancelled for retry. Returns [`DN_OK`] on
/// success, [`DN_INVALID`] if `sent` is not `0`/`1` or `storage` is null/misaligned, or
/// [`DN_STATE`] if `storage` is inactive, stopped, or `token` does not match the pending frame.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnGroup2Storage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_tx_complete(
    storage: *mut DnGroup2Storage,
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
        with_group2(storage, |s| {
            s.advance();
            let is_admission = (token >> ADMISSION_TOKEN_SHIFT) == ADMISSION_TOKEN_TAG;
            let completion = match s.phase_mut() {
                Group2PhaseMut::Admitting(node) if is_admission => {
                    node.complete_tx(TxToken::from_raw(token & ADMISSION_TOKEN_MASK), outcome)
                }
                Group2PhaseMut::Client(node) if !is_admission => {
                    node.complete_tx(TxToken::from_raw(token), outcome)
                }
                Group2PhaseMut::Admitting(_)
                | Group2PhaseMut::Client(_)
                | Group2PhaseMut::Stopped(_) => TxCompletion::Stale,
            };
            s.advance();
            match completion {
                TxCompletion::Applied => DN_OK,
                TxCompletion::Stale => DN_STATE,
            }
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
pub unsafe extern "C" fn dn_group2_link_lost(storage: *mut DnGroup2Storage) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_group2(storage, |s| {
            if let Group2PhaseMut::Admitting(node) = s.phase_mut()
                && let Some(token) = node.pending_tx().map(|tx| tx.token)
            {
                let _completion = node.complete_tx(token, TxOutcome::Retry);
            }
            s.advance();
            match s.phase_mut() {
                Group2PhaseMut::Admitting(node) => {
                    let result = match node.pending_close_instance() {
                        Some(instance) => {
                            DnSessionResult::admission(AdmissionError::CloseUnconfirmed {
                                instance,
                            })
                        }
                        None => DnSessionResult::with_status(DN_LINK_LOST),
                    };
                    s.stop_with(result);
                }
                Group2PhaseMut::Client(node) => node.link_lost(),
                Group2PhaseMut::Stopped(_) => {}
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
) -> DnStatus {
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
) -> DnStatus {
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
) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        with_group2(storage, |s| {
            s.begin(|node| {
                node.set_poll_sizes(PollSizes {
                    input: input_size,
                    output: output_size,
                })
            })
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
) -> DnStatus {
    // SAFETY: Caller guarantees `data` is readable for `len` bytes when `len > 0`.
    let payload = match unsafe { read_input_slice(data, usize::from(len)) } {
        Ok(slice) => slice,
        Err(err) => return err,
    };
    if payload.len() > DN_SESSION_IO_CAP {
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
pub unsafe extern "C" fn dn_group2_release(storage: *mut DnGroup2Storage) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_group2(storage, |s| s.begin(Group2Client::release)) }
}

/// Peeks the payload byte length of a completed Group 2 response without consuming it.
///
/// Writes the payload length to `*out_len` on [`DN_OK`], or returns [`DN_EMPTY`] when no payload
/// result is ready, [`DN_INVALID`] if `storage`/`out_len` is null/misaligned, or [`DN_STATE`] if
/// `storage` is inactive.
///
/// [`DN_EMPTY`] can also mean an admission error, a connection management result,
/// or a failed transaction is pending. Call [`dn_group2_take_result`] even when
/// there is no payload length to consume these results and inspect `out->status`.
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
) -> DnStatus {
    if !valid(out_len) {
        return DN_INVALID;
    }
    let op = |s: &mut Group2Inner| {
        s.advance();
        let Group2PhaseRef::Client(client) = s.phase() else {
            return DN_EMPTY;
        };
        let Some(len) = client.peek_result_len() else {
            return DN_EMPTY;
        };
        let Ok(len) = u16::try_from(len) else {
            return DN_TOO_LARGE;
        };
        // SAFETY: `out_len` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out_len.write(len) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_group2(storage, op) }
}

/// Consumes one completed result from an active `Group2Client` into `out_buf` and `*out`.
///
/// # Safety
/// `out` must be non-null, aligned, writable, and disjoint from `client` and `out_buf`; `out_buf`
/// must be writable for `out_buf.len()` bytes and disjoint from `client` and `out`.
unsafe fn take_group2_client_result(
    client: &mut Group2Client<DN_SESSION_EXPLICIT_CAP, DN_SESSION_IO_CAP>,
    out_buf: OutputBuffer,
    out: *mut DnSessionResult,
) -> DnStatus {
    let mut stage = [0u8; SESSION_RESULT_STAGE_CAP];
    let cap = out_buf.len().min(stage.len());
    let Some(stage_slice) = stage.get_mut(..cap) else {
        return DN_INVALID;
    };
    match client.take_result(stage_slice) {
        Ok(None) => DN_EMPTY,
        Ok(Some(outcome)) => {
            let res = match outcome {
                Group2Outcome::Allocated { raw_format, .. } => DnSessionResult {
                    status: DN_OK,
                    length: 0,
                    connection_instance: connection::INSTANCE_EXPLICIT,
                    service: service::UCMM_OPEN_REPLY,
                    general: 0,
                    additional: 0,
                    body_format: raw_format,
                },
                Group2Outcome::Released => DnSessionResult {
                    status: DN_OK,
                    length: 0,
                    connection_instance: connection::INSTANCE_EXPLICIT,
                    service: service::UCMM_CLOSE_REPLY,
                    general: 0,
                    additional: 0,
                    body_format: 0,
                },
                Group2Outcome::Explicit { service, len } => {
                    let Some(src) = stage.get(..len) else {
                        return DN_TOO_LARGE;
                    };
                    // SAFETY: `len <= cap <= out_buf.len()` and `out_buf` is disjoint from `stage`.
                    if unsafe { out_buf.write_from(src) }.is_err() {
                        return DN_TOO_SMALL;
                    }
                    DnSessionResult {
                        status: DN_OK,
                        length: u16::try_from(len).unwrap_or(u16::MAX),
                        connection_instance: connection::INSTANCE_EXPLICIT,
                        service,
                        general: 0,
                        additional: 0,
                        body_format: 0,
                    }
                }
                Group2Outcome::Poll { len } => {
                    let Some(src) = stage.get(..len) else {
                        return DN_TOO_LARGE;
                    };
                    // SAFETY: `len <= cap <= out_buf.len()` and `out_buf` is disjoint from `stage`.
                    if unsafe { out_buf.write_from(src) }.is_err() {
                        return DN_TOO_SMALL;
                    }
                    DnSessionResult {
                        status: DN_OK,
                        length: u16::try_from(len).unwrap_or(u16::MAX),
                        connection_instance: connection::INSTANCE_POLL,
                        service: 0,
                        general: 0,
                        additional: 0,
                        body_format: 0,
                    }
                }
                _ => DnSessionResult::with_status(DN_MALFORMED_RESPONSE),
            };
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
            unsafe { out.write(res) };
            DN_OK
        }
        Err(ClientError::BufferTooSmall { required }) => {
            let res = DnSessionResult {
                status: DN_TOO_SMALL,
                length: required,
                ..DnSessionResult::default()
            };
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
            unsafe { out.write(res) };
            DN_TOO_SMALL
        }
        Err(err) => {
            let res = DnSessionResult::client_error(err);
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
            unsafe { out.write(res) };
            DN_OK
        }
    }
}

/// Consumes a completed Group 2 session result into `data` and `out`.
///
/// Management completions (`Allocate`, `Release`) report `out->length == 0` (with
/// `out->body_format` set on `Allocate`) and succeed even when `data == NULL` and `capacity == 0`.
/// Returns [`DN_OK`] when a result (success or protocol error, reported in `out->status`) is
/// consumed, [`DN_EMPTY`] when no result is ready, [`DN_TOO_SMALL`] with `out->status == DN_TOO_SMALL`
/// and `out->length` set to the required byte count without consuming the pending result,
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
) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let out_buf = match OutputBuffer::new(data, usize::from(capacity)) {
        Ok(buf) => buf,
        Err(err) => return err,
    };
    let op = |s: &mut Group2Inner| {
        s.advance();
        match s.phase_mut() {
            Group2PhaseMut::Admitting(_) => DN_EMPTY,
            Group2PhaseMut::Stopped(res) => {
                let Some(r) = res.take() else {
                    return DN_EMPTY;
                };
                // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
                unsafe { out.write(r) };
                DN_OK
            }
            Group2PhaseMut::Client(client) => {
                // SAFETY: `out` and `out_buf` are validated writable and disjoint from `storage`.
                unsafe { take_group2_client_result(client, out_buf, out) }
            }
        }
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_group2(storage, op) }
}

/// Initializes a standalone dynamic UCMM originator session inside caller-owned storage.
///
/// `group_select` uses wire values `0` (Group 1, `source_id` in `0..=15`), `1` (Group 2,
/// `source_id == 0`), or `3` (Group 3, `source_id` in `0..=4`). Returns [`DN_OK`] on success,
/// [`DN_INVALID`] if `storage` is null/misaligned, `storage_bytes < size_of::<DnUcmmStorage>()`,
/// `group_select` / `source_id` / MAC IDs are invalid, or `local == remote`, or [`DN_STATE`] if
/// `storage` is already initialized.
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
) -> DnStatus {
    let group = match decode_ucmm_group(group_select, source_id) {
        Ok(group) => group,
        Err(err) => return err,
    };
    let (Some(local), Some(remote)) = (MacId::new(local), MacId::new(remote)) else {
        return DN_INVALID;
    };
    if local == remote {
        return DN_INVALID;
    }
    let init = |slot: &mut MaybeUninit<UcmmInner>| -> Result<(), DnStatus> {
        let ptr = slot.as_mut_ptr();
        // SAFETY: `ptr` points to aligned caller-owned `MaybeUninit<UcmmInner>`.
        let now_ptr = unsafe { &raw mut (*ptr).now_ms };
        // SAFETY: `now_ptr` points to uninitialized `now_ms` inside `slot`.
        unsafe { now_ptr.write(0) };
        // SAFETY: `ptr` points to aligned caller-owned `MaybeUninit<UcmmInner>`.
        let client_ptr = unsafe { &raw mut (*ptr).client };
        match UcmmClient::open(local, remote, group) {
            Ok(client) => {
                // SAFETY: `client_ptr` points to uninitialized `client` inside `slot`.
                unsafe { client_ptr.write(client) };
                Ok(())
            }
            Err(err) => Err(DnSessionResult::client_status(err)),
        }
    };
    // SAFETY: Caller upholds the `DnUcmmStorage` zero-initialization and serialization contract.
    unsafe { UcmmSlot::try_init_in_place(storage, storage_bytes, init) }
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
pub unsafe extern "C" fn dn_ucmm_deinit(storage: *mut DnUcmmStorage) -> DnStatus {
    // SAFETY: Caller upholds the `DnUcmmStorage` lifecycle and serialization contract.
    unsafe { UcmmSlot::deinit(storage) }
}

/// Queries the current UCMM session state ([`DnUcmmState`], `DN_UCMM_*`).
///
/// Writes `0` (Opening) through `4` (Closed) to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if
/// `storage`/`out` is null/misaligned, or [`DN_STATE`] if `storage` is inactive.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnUcmmState`] (may be uninitialized
///   on entry) disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_state(
    storage: *mut DnUcmmStorage,
    out: *mut DnUcmmState,
) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |s: &mut UcmmInner| {
        let state = match s.client.state() {
            UcmmState::Opening => DN_UCMM_OPENING,
            UcmmState::Open => DN_UCMM_OPEN,
            UcmmState::Closing => DN_UCMM_CLOSING,
            UcmmState::Uncertain => DN_UCMM_UNCERTAIN,
            UcmmState::Closed => DN_UCMM_CLOSED,
            _ => return DN_INVALID,
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out.write(state) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_ucmm(storage, op) }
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
pub unsafe extern "C" fn dn_ucmm_instance(storage: *mut DnUcmmStorage, out: *mut u16) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |s: &mut UcmmInner| {
        let Some(instance) = s.client.instance() else {
            return DN_EMPTY;
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out.write(instance) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_ucmm(storage, op) }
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
pub unsafe extern "C" fn dn_ucmm_on_time(storage: *mut DnUcmmStorage, now_ms: u64) -> DnStatus {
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
pub unsafe extern "C" fn dn_ucmm_next_deadline(
    storage: *mut DnUcmmStorage,
    out: *mut u64,
) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |s: &mut UcmmInner| {
        let Some(deadline) = s.client.next_deadline() else {
            return DN_EMPTY;
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out.write(deadline) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_ucmm(storage, op) }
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
) -> DnStatus {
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

/// Peeks the next pending outbound CAN frame and completion token from the UCMM session.
///
/// Writes the frame into `*out` and, when `token` is non-null, writes its matching completion
/// token into `*token` on [`DN_OK`]. Returns [`DN_EMPTY`] when no outbound frame is pending,
/// [`DN_INVALID`] if `storage`/`out` is null/misaligned or `token` is non-null and misaligned, or
/// [`DN_STATE`] if `storage` is inactive.
///
/// A null `token` is for inspection only. Before submitting a frame to the CAN
/// driver, obtain both the frame and its token in the same call. Report the
/// driver's outcome with [`dn_ucmm_tx_complete`] and that exact token.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnCanFrame`] (may be uninitialized
///   on entry).
/// - If non-null and aligned, `token` must point to a writable [`DnTxToken`] (may be uninitialized
///   on entry).
/// - `storage`, `out`, and (when non-null) `token` must be pairwise disjoint for the duration of
///   the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_pending_tx(
    storage: *mut DnUcmmStorage,
    out: *mut DnCanFrame,
    token: *mut DnTxToken,
) -> DnStatus {
    if !valid(out) || (!token.is_null() && !valid(token)) {
        return DN_INVALID;
    }
    let op = |s: &mut UcmmInner| {
        let Some(pending) = s.client.pending_tx() else {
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
    unsafe { with_ucmm(storage, op) }
}

/// Reports completion or cancellation of the pending UCMM transmission identified by `token`.
///
/// Pass `sent = 1` when transmitted or `sent = 0` when cancelled for retry. Returns [`DN_OK`] on
/// success, [`DN_INVALID`] if `sent` is not `0`/`1` or `storage` is null/misaligned, or
/// [`DN_STATE`] if `storage` is inactive or `token` does not match the currently pending frame.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnUcmmStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_tx_complete(
    storage: *mut DnUcmmStorage,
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
        with_ucmm(storage, |s| {
            match s.client.complete_tx(TxToken::from_raw(token), outcome) {
                TxCompletion::Applied => DN_OK,
                TxCompletion::Stale => DN_STATE,
            }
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
pub unsafe extern "C" fn dn_ucmm_link_lost(storage: *mut DnUcmmStorage) -> DnStatus {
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
) -> DnStatus {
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
pub unsafe extern "C" fn dn_ucmm_close(storage: *mut DnUcmmStorage) -> DnStatus {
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
/// An Open or Close completion and a failed transaction can also return [`DN_EMPTY`]
/// here. Call [`dn_ucmm_take_result`] even when there is no payload length to
/// consume these results and inspect `out->status`.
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
) -> DnStatus {
    if !valid(out_len) {
        return DN_INVALID;
    }
    let op = |s: &mut UcmmInner| {
        let Some(len) = s.client.peek_result_len() else {
            return DN_EMPTY;
        };
        let Ok(len) = u16::try_from(len) else {
            return DN_TOO_LARGE;
        };
        // SAFETY: `out_len` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out_len.write(len) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_ucmm(storage, op) }
}

/// Consumes a completed UCMM session result into `data` and `out`.
///
/// Management completions (`Open`, `Close`) report `out->length == 0` (with `out->body_format`
/// and `out->connection_instance` populated on `Open`) and succeed even when `data == NULL` and
/// `capacity == 0`. Returns [`DN_OK`] when a result (success or protocol error, reported in
/// `out->status`) is consumed, [`DN_EMPTY`] when no result is ready, [`DN_TOO_SMALL`] with
/// `out->status == DN_TOO_SMALL` and `out->length` set to the required byte count without
/// consuming the pending result, [`DN_INVALID`] if `storage`/`out` is null/misaligned or `data`
/// is null with `capacity > 0`, or [`DN_STATE`] if `storage` is inactive (without modifying
/// `*out` or `data`).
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
) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let out_buf = match OutputBuffer::new(data, usize::from(capacity)) {
        Ok(buf) => buf,
        Err(err) => return err,
    };
    let op = |s: &mut UcmmInner| {
        let client = &mut s.client;
        let mut stage = [0u8; DN_SESSION_EXPLICIT_CAP];
        let cap = out_buf.len().min(stage.len());
        let Some(stage_slice) = stage.get_mut(..cap) else {
            return DN_INVALID;
        };
        match client.take_result(stage_slice) {
            Ok(None) => DN_EMPTY,
            Ok(Some(outcome)) => {
                let res = match outcome {
                    UcmmOutcome::Opened { instance, raw, .. } => DnSessionResult {
                        status: DN_OK,
                        length: 0,
                        connection_instance: instance,
                        service: service::UCMM_OPEN_REPLY,
                        general: 0,
                        additional: 0,
                        body_format: raw[0],
                    },
                    UcmmOutcome::Closed { instance } => DnSessionResult {
                        status: DN_OK,
                        length: 0,
                        connection_instance: instance,
                        service: service::UCMM_CLOSE_REPLY,
                        general: 0,
                        additional: 0,
                        body_format: 0,
                    },
                    UcmmOutcome::Explicit {
                        service,
                        len,
                        instance,
                    } => {
                        let Some(src) = stage.get(..len) else {
                            return DN_TOO_LARGE;
                        };
                        // SAFETY: `len <= cap <= out_buf.len()` and `out_buf` is disjoint from `stage`.
                        if unsafe { out_buf.write_from(src) }.is_err() {
                            return DN_TOO_SMALL;
                        }
                        DnSessionResult {
                            status: DN_OK,
                            length: u16::try_from(len).unwrap_or(u16::MAX),
                            connection_instance: instance,
                            service,
                            general: 0,
                            additional: 0,
                            body_format: 0,
                        }
                    }
                    _ => DnSessionResult::with_status(DN_MALFORMED_RESPONSE),
                };
                // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
                unsafe { out.write(res) };
                DN_OK
            }
            Err(ClientError::BufferTooSmall { required }) => {
                let res = DnSessionResult {
                    status: DN_TOO_SMALL,
                    length: required,
                    ..DnSessionResult::default()
                };
                // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
                unsafe { out.write(res) };
                DN_TOO_SMALL
            }
            Err(err) => {
                let mut res = DnSessionResult::client_error(err);
                res.connection_instance = client.instance().unwrap_or(0);
                // SAFETY: `out` was validated non-null and aligned and is writable and disjoint.
                unsafe { out.write(res) };
                DN_OK
            }
        }
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { with_ucmm(storage, op) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::MaybeUninit;

    const fn empty_group2() -> DnGroup2Storage {
        DnGroup2Storage {
            words: [0; DN_GROUP2_STORAGE_BYTES / 8],
        }
    }

    const fn empty_ucmm() -> DnUcmmStorage {
        DnUcmmStorage {
            words: [0; DN_UCMM_STORAGE_BYTES / 8],
        }
    }

    unsafe fn complete_group2_tx(g2: *mut DnGroup2Storage) -> (DnCanFrame, DnTxToken) {
        let mut frame = DnCanFrame::default();
        let mut token = 0u32;
        // SAFETY: Caller supplies a live, stack-owned `DnGroup2Storage`.
        let status = unsafe { dn_group2_pending_tx(g2, &raw mut frame, &raw mut token) };
        assert_eq!(status, DN_OK, "expected pending Group 2 TX frame");
        // SAFETY: Caller supplies a live, stack-owned `DnGroup2Storage`.
        let done = unsafe { dn_group2_tx_complete(g2, token, 1) };
        assert_eq!(done, DN_OK, "Group 2 TX completion must succeed");
        (frame, token)
    }

    unsafe fn complete_ucmm_tx(ucmm: *mut DnUcmmStorage) -> (DnCanFrame, DnTxToken) {
        let mut frame = DnCanFrame::default();
        let mut token = 0u32;
        // SAFETY: Caller supplies a live, stack-owned `DnUcmmStorage`.
        let status = unsafe { dn_ucmm_pending_tx(ucmm, &raw mut frame, &raw mut token) };
        assert_eq!(status, DN_OK, "expected pending UCMM TX frame");
        // SAFETY: Caller supplies a live, stack-owned `DnUcmmStorage`.
        let done = unsafe { dn_ucmm_tx_complete(ucmm, token, 1) };
        assert_eq!(done, DN_OK, "UCMM TX completion must succeed");
        (frame, token)
    }

    fn verify_ucmm_close_after_uncertain(s: *mut DnUcmmStorage) {
        let mut instance = 0u16;
        let mut result = DnSessionResult::default();
        // SAFETY: `s` is live and `instance` is stack-owned.
        let rc = unsafe { dn_ucmm_instance(s, &raw mut instance) };
        assert_eq!((rc, instance), (DN_OK, 0x1234), "preserved instance");
        // SAFETY: `s` is live.
        let rc = unsafe { dn_ucmm_close(s) };
        assert_eq!(rc, DN_OK, "closing uncertain UCMM connection");
        // SAFETY: `s` is live.
        let (close_frame, _) = unsafe { complete_ucmm_tx(s) };
        assert_eq!(
            close_frame.data.get(1..4),
            Some(&[0x4c, 0x34, 0x12][..]),
            "Close frame must carry little-endian instance"
        );
        let close_rsp = DnCanFrame {
            id: 0x742,
            len: 2,
            data: [(close_frame.data[0] & 0x40) | 1, 0xcc, 0, 0, 0, 0, 0, 0],
        };
        // SAFETY: `s` is live and `close_rsp` is stack-owned.
        let rc = unsafe { dn_ucmm_on_frame(s, &raw const close_rsp) };
        assert_eq!(rc, DN_OK, "Close reply accepted");
        // SAFETY: `s` is live and `result` is stack-owned.
        let rc = unsafe { dn_ucmm_take_result(s, core::ptr::null_mut(), 0, &raw mut result) };
        assert_eq!(rc, DN_OK, "Close outcome requires zero payload bytes");
        assert_eq!(
            (result.status, result.connection_instance),
            (DN_OK, 0x1234),
            "Close outcome reports closed instance"
        );
        // SAFETY: `s` is live and `instance` is stack-owned.
        let rc = unsafe { dn_ucmm_instance(s, &raw mut instance) };
        assert_eq!(rc, DN_EMPTY, "instance clears after Close");
    }

    #[test]
    fn ucmm_failed_negotiation_keeps_instance_for_close_and_checks_session_kind() {
        let mut storage = empty_ucmm();
        let s = &raw mut storage;
        let as_g2 = s.cast::<DnGroup2Storage>();
        let opened = DnCanFrame {
            id: 0x742,
            len: 6,
            data: [1, 0xcb, 0xf, 0, 0x34, 0x12, 0, 0],
        };
        let mut tx = DnCanFrame::default();
        let mut token = 0u32;
        let mut result = DnSessionResult::default();
        let mut instance = 0u16;
        let mut buf = [0u8; 64];
        let buf_len = u16::try_from(buf.len()).expect("64 fits in u16");

        // SAFETY: `s` is zero-initialized and stack-owned.
        let rc = unsafe { dn_ucmm_init(s, DN_UCMM_STORAGE_BYTES, 1, 2, 3, 5) };
        assert_eq!(rc, DN_INVALID, "Group 3 source_id > 4 rejected");
        // SAFETY: `s` is zero-initialized and stack-owned.
        let rc = unsafe { dn_ucmm_init(s, DN_UCMM_STORAGE_BYTES, 1, 2, 3, 1) };
        assert_eq!(rc, DN_OK, "valid Group 3 UCMM init");
        // SAFETY: Checking cross-handle tag rejection on live UCMM storage.
        let rc = unsafe { dn_group2_deinit(as_g2) };
        assert_eq!(rc, DN_STATE, "wrong handle marker -> DN_STATE");
        // SAFETY: Checking cross-handle tag rejection on live UCMM storage.
        let rc = unsafe { dn_group2_pending_tx(as_g2, &raw mut tx, &raw mut token) };
        assert_eq!(rc, DN_STATE, "wrong handle marker -> pending_tx fails");
        // SAFETY: `s` is live and `instance` is stack-owned.
        let rc = unsafe { dn_ucmm_instance(s, &raw mut instance) };
        assert_eq!(rc, DN_EMPTY, "instance unassigned before Open reply");
        // SAFETY: `s` is live.
        let (_, open_tok) = unsafe { complete_ucmm_tx(s) };
        // SAFETY: `s` is live.
        let rc = unsafe { dn_ucmm_tx_complete(s, open_tok, 1) };
        assert_eq!(rc, DN_STATE, "replaying completed UCMM token -> DN_STATE");
        // SAFETY: `s` is live and `opened` is stack-owned.
        let rc = unsafe { dn_ucmm_on_frame(s, &raw const opened) };
        assert_eq!(rc, DN_OK, "delivering Open reply");
        // SAFETY: `s`, `buf`, and `result` are stack-owned and disjoint.
        let rc = unsafe { dn_ucmm_take_result(s, buf.as_mut_ptr(), buf_len, &raw mut result) };
        assert_eq!(rc, DN_OK, "taking Open error result");
        assert_eq!(
            (result.status, result.connection_instance),
            (DN_UNSUPPORTED_FORMAT, 0x1234),
            "unsupported format nibble preserves instance for Close recovery"
        );
        verify_ucmm_close_after_uncertain(s);
        // SAFETY: `s` is live.
        let rc = unsafe { dn_ucmm_deinit(s) };
        assert_eq!(rc, DN_OK, "UCMM deinit");
    }

    #[test]
    fn link_loss_retains_ucmm_instance_from_a_late_open_reply() {
        let mut storage = empty_group2();
        let s = &raw mut storage;
        let opened = DnCanFrame {
            id: 0x742,
            len: 6,
            data: [1, 0xcb, 2, 0, 0x34, 0x12, 0, 0],
        };
        let mut result = DnSessionResult::default();
        let mut buf = [0u8; 64];
        let buf_len = u16::try_from(buf.len()).expect("64 fits in u16");

        // SAFETY: `s` is zero-initialized and stack-owned.
        let rc = unsafe { dn_group2_init(s, DN_GROUP2_STORAGE_BYTES, 1, 2) };
        assert_eq!(rc, DN_OK, "Group 2 init");
        // SAFETY: `s` is live.
        let _ = unsafe { complete_group2_tx(s) };
        // SAFETY: `s` is live.
        let rc = unsafe { dn_group2_on_time(s, 1_000) };
        assert_eq!(rc, DN_OK, "advancing time");
        // SAFETY: `s` and `opened` are stack-owned and disjoint.
        let rc = unsafe { dn_group2_on_frame(s, &raw const opened) };
        assert_eq!(rc, DN_OK, "late Open reply");
        // SAFETY: `s` is live.
        let rc = unsafe { dn_group2_link_lost(s) };
        assert_eq!(rc, DN_OK, "link_lost");
        // SAFETY: Testing null result pointer validation.
        let rc =
            unsafe { dn_group2_take_result(s, buf.as_mut_ptr(), buf_len, core::ptr::null_mut()) };
        assert_eq!(rc, DN_INVALID, "null result pointer -> DN_INVALID");
        // SAFETY: `s`, `buf`, and `result` are stack-owned and disjoint.
        let rc = unsafe { dn_group2_take_result(s, buf.as_mut_ptr(), buf_len, &raw mut result) };
        assert_eq!(rc, DN_OK, "consuming link-loss admission outcome");
        // SAFETY: `s` is live.
        let rc = unsafe { dn_group2_deinit(s) };
        assert_eq!(rc, DN_OK, "Group 2 deinit");
        assert_eq!(
            (result.status, result.connection_instance),
            (DN_GROUP2_CLOSE_UNCONFIRMED, 0x1234),
            "link loss during temporary UCMM Close preserves remote instance"
        );
    }

    unsafe fn admit_group2(g2: *mut DnGroup2Storage) -> DnTxToken {
        let alloc_rsp = DnCanFrame {
            id: 0x413,
            len: 3,
            data: [1, 0xcb, 0, 0, 0, 0, 0, 0],
        };
        // SAFETY: Caller supplies a zero-initialized, stack-owned `DnGroup2Storage`.
        let status = unsafe { dn_group2_init(g2, DN_GROUP2_STORAGE_BYTES, 1, 2) };
        assert_eq!(status, DN_OK, "Group 2 init must succeed");
        // SAFETY: `g2` is live and stack-owned.
        let (_, admit_tok) = unsafe { complete_group2_tx(g2) };
        // SAFETY: `g2` is live and stack-owned.
        let t1 = unsafe { dn_group2_on_time(g2, 1_000) };
        assert_eq!(t1, DN_OK, "first timeout step must succeed");
        // SAFETY: `g2` is live and stack-owned.
        let _ = unsafe { complete_group2_tx(g2) };
        // SAFETY: `g2` is live and stack-owned.
        let t2 = unsafe { dn_group2_on_time(g2, 2_000) };
        assert_eq!(t2, DN_OK, "second timeout step must succeed");
        // Stale admission token must be rejected after transition to Client phase.
        // SAFETY: `g2` is live and stack-owned.
        let stale = unsafe { dn_group2_tx_complete(g2, admit_tok, 1) };
        assert_eq!(
            stale, DN_STATE,
            "stale admission token must not complete post-admission Allocate frame"
        );
        // SAFETY: `g2` is live and stack-owned.
        let _ = unsafe { complete_group2_tx(g2) };
        // SAFETY: `g2` is live and stack-owned.
        let rx = unsafe { dn_group2_on_frame(g2, &raw const alloc_rsp) };
        assert_eq!(rx, DN_OK, "Allocate reply must be accepted");
        admit_tok
    }

    fn drive_fragmented_explicit(g2: *mut DnGroup2Storage) {
        let req = DnRequest {
            class_id: 4,
            instance_id: 9,
            attribute_id: 3,
            service: 0x10,
            has_attribute: 1,
        };
        let payload = [1u8, 2, 3, 4, 5, 6];
        let payload_len = u16::try_from(payload.len()).expect("6 fits in u16");
        // SAFETY: `g2` is live and `req`/`payload` are stack-owned.
        let rc = unsafe { dn_group2_explicit(g2, &raw const req, payload.as_ptr(), payload_len) };
        assert_eq!(rc, DN_OK, "starting fragmented explicit write must succeed");
        // SAFETY: `g2` is live.
        let (tx0, _) = unsafe { complete_group2_tx(g2) };
        let hdr = tx0.data[0] & 0x7f;
        let ack0 = DnCanFrame {
            id: 0x413,
            len: 3,
            data: [hdr | 0x80, 0xc0, 0, 0, 0, 0, 0, 0],
        };
        // SAFETY: `g2` is live and `ack0` is stack-owned.
        let rc = unsafe { dn_group2_on_frame(g2, &raw const ack0) };
        assert_eq!(rc, DN_OK, "ACK 0 must be accepted");
        // SAFETY: `g2` is live.
        let _ = unsafe { complete_group2_tx(g2) };
        let ack1 = DnCanFrame {
            id: 0x413,
            len: 3,
            data: [hdr | 0x80, 0xc1, 0, 0, 0, 0, 0, 0],
        };
        // SAFETY: `g2` is live and `ack1` is stack-owned.
        let rc = unsafe { dn_group2_on_frame(g2, &raw const ack1) };
        assert_eq!(rc, DN_OK, "ACK 1 must be accepted");

        let r0 = DnCanFrame {
            id: 0x413,
            len: 8,
            data: [hdr | 0x80, 0x00, 0x90, 9, 8, 7, 6, 5],
        };
        // SAFETY: `g2` is live and `r0` is stack-owned.
        let rc = unsafe { dn_group2_on_frame(g2, &raw const r0) };
        assert_eq!(rc, DN_OK, "response fragment 0 must be accepted");
        // SAFETY: `g2` is live.
        let _ = unsafe { complete_group2_tx(g2) };
        let r1 = DnCanFrame {
            id: 0x413,
            len: 5,
            data: [hdr | 0x80, 0x81, 4, 3, 2, 0, 0, 0],
        };
        // SAFETY: `g2` is live and `r1` is stack-owned.
        let rc = unsafe { dn_group2_on_frame(g2, &raw const r1) };
        assert_eq!(rc, DN_OK, "response fragment 1 must be accepted");
        // SAFETY: `g2` is live.
        let _ = unsafe { complete_group2_tx(g2) };
    }

    #[test]
    fn group2_and_ucmm_fragmented_explicit_and_non_destructive_too_small() {
        let mut g2 = empty_group2();
        let g2_ptr = &raw mut g2;
        let mut out = DnSessionResult::default();
        let mut buf = [0u8; 64];

        // SAFETY: `g2_ptr` points to zero-initialized stack-owned storage.
        let _ = unsafe { admit_group2(g2_ptr) };
        // SAFETY: `g2_ptr` is live and `out` is stack-owned.
        let rc = unsafe { dn_group2_take_result(g2_ptr, core::ptr::null_mut(), 0, &raw mut out) };
        assert_eq!(
            rc, DN_OK,
            "Allocated outcome reports body_format in metadata with zero payload bytes"
        );
        assert_eq!(out.status, DN_OK, "Allocate outcome must succeed");
        assert_eq!(out.service, 0xcb, "Allocate reply service must be 0xCB");
        assert_eq!(out.length, 0, "Allocate outcome writes no payload bytes");
        assert_eq!(out.body_format, 0, "negotiated format byte must be 0");

        drive_fragmented_explicit(g2_ptr);

        let mut peek = 0u16;
        // SAFETY: `g2_ptr` is live and `peek` is stack-owned.
        let rc = unsafe { dn_group2_peek_result_len(g2_ptr, &raw mut peek) };
        assert_eq!(rc, DN_OK, "peeking completed response length must succeed");
        assert_eq!(peek, 8, "response payload must be 8 bytes");

        // SAFETY: `g2_ptr` is live and `buf`/`out` are stack-owned and disjoint.
        let rc = unsafe { dn_group2_take_result(g2_ptr, buf.as_mut_ptr(), 4, &raw mut out) };
        assert_eq!(
            rc, DN_TOO_SMALL,
            "short buffer must return DN_TOO_SMALL without consuming response"
        );
        assert_eq!(out.length, 8, "out.length must report required 8 bytes");

        // SAFETY: `g2_ptr` is live and `buf`/`out` are stack-owned and disjoint.
        let rc = unsafe { dn_group2_take_result(g2_ptr, buf.as_mut_ptr(), 8, &raw mut out) };
        assert_eq!(rc, DN_OK, "retry with 8-byte buffer must succeed");
        assert_eq!(out.service, 0x90, "reply service must be 0x90");
        assert_eq!(out.length, 8, "copied length must be 8");
        assert_eq!(
            buf.get(..8),
            Some(&[9, 8, 7, 6, 5, 4, 3, 2][..]),
            "reassembled payload must match"
        );
        // SAFETY: `g2_ptr` is live.
        let rc = unsafe { dn_group2_deinit(g2_ptr) };
        assert_eq!(rc, DN_OK, "Group 2 deinit must succeed");
    }

    #[test]
    fn take_result_handles_uninitialized_output_buffers_and_inactive_storage() {
        let mut g2 = empty_group2();
        let mut ucmm = empty_ucmm();
        let g2_ptr = &raw mut g2;
        let ucmm_ptr = &raw mut ucmm;
        let mut uninit_buf = MaybeUninit::<[u8; 64]>::uninit();
        let mut res = DnSessionResult {
            status: 99,
            length: 77,
            ..DnSessionResult::default()
        };

        // SAFETY: Inactive storage must return `DN_STATE` without writing `res` or `uninit_buf`.
        let rc_g2 = unsafe {
            dn_group2_take_result(g2_ptr, uninit_buf.as_mut_ptr().cast(), 64, &raw mut res)
        };
        assert_eq!(rc_g2, DN_STATE, "inactive Group 2 storage -> DN_STATE");

        // SAFETY: Inactive storage must return `DN_STATE` without writing `res` or `uninit_buf`.
        let rc_ucmm = unsafe {
            dn_ucmm_take_result(ucmm_ptr, uninit_buf.as_mut_ptr().cast(), 64, &raw mut res)
        };
        assert_eq!(rc_ucmm, DN_STATE, "inactive UCMM storage -> DN_STATE");
        assert_eq!(
            (res.status, res.length),
            (99, 77),
            "inactive take_result must not modify output struct"
        );

        let alloc_rsp = DnCanFrame {
            id: 0x413,
            len: 3,
            data: [1, 0xcb, 0x02, 0, 0, 0, 0, 0],
        };
        // SAFETY: `g2_ptr` is zero-initialized and stack-owned.
        let rc = unsafe { dn_group2_init(g2_ptr, DN_GROUP2_STORAGE_BYTES, 1, 2) };
        assert_eq!(rc, DN_OK, "Group 2 init must succeed");
        // SAFETY: `g2_ptr` is live.
        let _ = unsafe { complete_group2_tx(g2_ptr) };
        // SAFETY: `g2_ptr` is live.
        let rc = unsafe { dn_group2_on_time(g2_ptr, 1_000) };
        assert_eq!(rc, DN_OK, "step 1");
        // SAFETY: `g2_ptr` is live.
        let _ = unsafe { complete_group2_tx(g2_ptr) };
        // SAFETY: `g2_ptr` is live.
        let rc = unsafe { dn_group2_on_time(g2_ptr, 2_000) };
        assert_eq!(rc, DN_OK, "step 2");
        // SAFETY: `g2_ptr` is live.
        let _ = unsafe { complete_group2_tx(g2_ptr) };
        // SAFETY: `g2_ptr` is live and `alloc_rsp` is stack-owned.
        let rc = unsafe { dn_group2_on_frame(g2_ptr, &raw const alloc_rsp) };
        assert_eq!(rc, DN_OK, "delivering Allocate reply must succeed");
        // SAFETY: `g2_ptr` is live and disjoint from `uninit_buf` and `res`.
        let rc = unsafe {
            dn_group2_take_result(g2_ptr, uninit_buf.as_mut_ptr().cast(), 64, &raw mut res)
        };
        assert_eq!(rc, DN_OK, "take_result with uninitialized buffer");
        assert_eq!(res.status, DN_OK, "Allocate status must be DN_OK");
        assert_eq!(res.length, 0, "Allocate writes zero payload bytes");
        assert_eq!(res.body_format, 0x02, "body_format must capture wire byte");
        // SAFETY: `g2_ptr` is live.
        let rc = unsafe { dn_group2_deinit(g2_ptr) };
        assert_eq!(rc, DN_OK, "Group 2 deinit");
    }
}
