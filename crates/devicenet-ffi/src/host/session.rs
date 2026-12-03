//! C originator sessions for predefined Group 2 and dynamic UCMM connections
//! with built-in explicit and Poll fragmentation.

use crate::{
    DN_BUSY, DN_COMPETING_CONTROLLER, DN_EMPTY, DN_FRAGMENTED_RESPONSE,
    DN_GROUP2_CLOSE_UNCONFIRMED, DN_GROUP2_OPEN_REJECTED, DN_GROUP2_UCMM_CAPABLE,
    DN_GROUP2_UNEXPECTED_RESPONSE, DN_INVALID, DN_LINK_LOST, DN_MALFORMED_RESPONSE, DN_OK,
    DN_POLL_NOT_CONFIGURED, DN_REMOTE_ERROR, DN_STATE, DN_TIMEOUT, DN_TOO_LARGE, DN_TOO_SMALL,
    DN_UNSUPPORTED_FORMAT, DnCanFrame, DnRequest, read_input_slice, valid, write_output_slice,
};
use core::mem::{MaybeUninit, align_of, size_of};
use devicenet_core::{ExplicitGroup, MacId, Node, ObjectPath, Request};
use devicenet_host::{
    AdmissionError, ClientError, Group2Admission, Group2Client, Group2State, UcmmClient, UcmmState,
};

const SESSION_EXPLICIT_CAP: usize = 64;
const SESSION_IO_CAP: usize = 16;
const GROUP2_STORAGE_BYTES: usize = 512;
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

#[repr(C, align(8))]
pub struct DnGroup2Storage {
    bytes: [u8; GROUP2_STORAGE_BYTES],
}

#[repr(C, align(8))]
pub struct DnUcmmStorage {
    bytes: [u8; UCMM_STORAGE_BYTES],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DnSessionResult {
    pub status: i32,
    pub length: u16,
    pub connection_instance: u16,
    pub service: u8,
    pub general: u8,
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
        }
    }

    pub(super) fn client_status(error: ClientError) -> i32 {
        Self::client_error(error).status
    }

    fn client_error(error: ClientError) -> Self {
        let status = match error {
            ClientError::InvalidAddress | ClientError::InvalidRequest => DN_INVALID,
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
        };
        Self::with_status(status)
    }
}

#[allow(clippy::large_enum_variant)]
enum Group2Phase {
    Admitting(Group2Admission),
    Client(Group2Client<SESSION_EXPLICIT_CAP, SESSION_IO_CAP>),
    Stopped(Option<DnSessionResult>),
}

#[repr(C)]
struct Group2Slot {
    marker: u32,
    local: MacId,
    remote: MacId,
    now_ms: u64,
    phase: MaybeUninit<Group2Phase>,
}

#[repr(C)]
struct UcmmSlot {
    marker: u32,
    now_ms: u64,
    client: MaybeUninit<UcmmClient<SESSION_EXPLICIT_CAP>>,
}

const _: () = assert!(size_of::<Group2Slot>() <= GROUP2_STORAGE_BYTES);
const _: () = assert!(align_of::<Group2Slot>() <= align_of::<DnGroup2Storage>());
const _: () = assert!(size_of::<UcmmSlot>() <= UCMM_STORAGE_BYTES);
const _: () = assert!(align_of::<UcmmSlot>() <= align_of::<DnUcmmStorage>());

impl Group2Slot {
    fn phase(&self) -> &Group2Phase {
        unsafe { self.phase.assume_init_ref() }
    }

    fn phase_mut(&mut self) -> &mut Group2Phase {
        unsafe { self.phase.assume_init_mut() }
    }

    fn advance(&mut self) {
        if let Group2Phase::Admitting(node) = self.phase_mut()
            && let Some(result) = node.take_result()
        {
            let next = match result {
                Ok(()) => match Group2Client::allocate_prequalified(self.local, self.remote) {
                    Ok(mut client) => {
                        client.on_time(self.now_ms);
                        Group2Phase::Client(client)
                    }
                    Err(error) => Group2Phase::Stopped(Some(DnSessionResult::client_error(error))),
                },
                Err(error) => Group2Phase::Stopped(Some(DnSessionResult::admission(error))),
            };
            *self.phase_mut() = next;
        }
    }

    fn node(&mut self) -> Option<&mut dyn Node> {
        match self.phase_mut() {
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
        match self.phase_mut() {
            Group2Phase::Client(client) => {
                f(client).map_or_else(DnSessionResult::client_status, |()| DN_OK)
            }
            _ => DN_STATE,
        }
    }
}

unsafe fn with_group2(
    storage: *mut DnGroup2Storage,
    f: impl FnOnce(&mut Group2Slot) -> i32,
) -> i32 {
    if !valid(storage) {
        return DN_INVALID;
    }
    let ptr = storage.cast::<Group2Slot>();
    if unsafe { (&raw const (*ptr).marker).read() } != GROUP2_MARKER {
        return DN_STATE;
    }
    f(unsafe { &mut *ptr })
}

unsafe fn with_ucmm(storage: *mut DnUcmmStorage, f: impl FnOnce(&mut UcmmSlot) -> i32) -> i32 {
    if !valid(storage) {
        return DN_INVALID;
    }
    let ptr = storage.cast::<UcmmSlot>();
    if unsafe { (&raw const (*ptr).marker).read() } != UCMM_MARKER {
        return DN_STATE;
    }
    f(unsafe { &mut *ptr })
}

unsafe fn parse_request<'a>(
    req: *const DnRequest,
    data: *const u8,
    len: u16,
) -> Result<Request<'a>, i32> {
    if !valid(req) {
        return Err(DN_INVALID);
    }
    let r = unsafe { &*req };
    let attribute = match r.has_attribute {
        0 => None,
        1 => Some(r.attribute_id),
        _ => return Err(DN_INVALID),
    };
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

/// # Safety
/// Zero-initialized aligned storage and serialized access per `include/devicenet_host.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_init(
    storage: *mut DnGroup2Storage,
    storage_bytes: usize,
    local: u8,
    remote: u8,
) -> i32 {
    if !valid(storage) || storage_bytes < GROUP2_STORAGE_BYTES {
        return DN_INVALID;
    }
    let (Some(local), Some(remote)) = (MacId::new(local), MacId::new(remote)) else {
        return DN_INVALID;
    };
    let slot = storage.cast::<Group2Slot>();
    if unsafe { (&raw const (*slot).marker).read() } != 0 {
        return DN_STATE;
    }
    let admission = match Group2Admission::new(local, remote) {
        Ok(node) => node,
        Err(error) => return DnSessionResult::client_status(error),
    };
    unsafe {
        (&raw mut (*slot).local).write(local);
        (&raw mut (*slot).remote).write(remote);
        (&raw mut (*slot).now_ms).write(0);
        (&raw mut (*slot).phase).write(MaybeUninit::new(Group2Phase::Admitting(admission)));
        (&raw mut (*slot).marker).write(GROUP2_MARKER);
    }
    DN_OK
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_deinit(storage: *mut DnGroup2Storage) -> i32 {
    if !valid(storage) {
        return DN_INVALID;
    }
    let slot = storage.cast::<Group2Slot>();
    if unsafe { (&raw const (*slot).marker).read() } != GROUP2_MARKER {
        return DN_STATE;
    }
    unsafe {
        (*slot).phase.assume_init_drop();
        (&raw mut (*slot).marker).write(0);
    }
    DN_OK
}

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_state(storage: *mut DnGroup2Storage, out: *mut u8) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        with_group2(storage, |s| {
            s.advance();
            let state = match s.phase() {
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
            out.write(state);
            DN_OK
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_on_time(storage: *mut DnGroup2Storage, now_ms: u64) -> i32 {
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

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_next_deadline(
    storage: *mut DnGroup2Storage,
    out: *mut u64,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        with_group2(storage, |s| {
            s.advance();
            let Some(deadline) = s.node().and_then(|node| node.next_deadline()) else {
                return DN_EMPTY;
            };
            out.write(deadline);
            DN_OK
        })
    }
}

/// # Safety
/// Storage and `frame` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_on_frame(
    storage: *mut DnGroup2Storage,
    frame: *const DnCanFrame,
) -> i32 {
    let frame = match unsafe { DnCanFrame::read_from(frame) } {
        Ok(frame) => frame,
        Err(error) => return error,
    };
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

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_pending_tx(
    storage: *mut DnGroup2Storage,
    out: *mut DnCanFrame,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        with_group2(storage, |s| {
            s.advance();
            let Some(frame) = s.node().and_then(|node| node.pending_tx()) else {
                return DN_EMPTY;
            };
            out.write(DnCanFrame::from(frame));
            DN_OK
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_tx_result(storage: *mut DnGroup2Storage, sent: u8) -> i32 {
    if sent > 1 {
        return DN_INVALID;
    }
    unsafe {
        with_group2(storage, |s| {
            s.advance();
            let Some(node) = s.node() else {
                return DN_STATE;
            };
            if node.pending_tx().is_none() {
                return DN_STATE;
            }
            node.tx_result(sent != 0);
            s.advance();
            DN_OK
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_link_lost(storage: *mut DnGroup2Storage) -> i32 {
    unsafe {
        with_group2(storage, |s| {
            if let Group2Phase::Admitting(node) = s.phase_mut() {
                node.tx_result(false);
            }
            s.advance();
            match s.phase_mut() {
                Group2Phase::Admitting(node) => {
                    let result = match node.pending_close_instance() {
                        Some(instance) => {
                            DnSessionResult::admission(AdmissionError::CloseUnconfirmed {
                                instance,
                            })
                        }
                        None => DnSessionResult::with_status(DN_LINK_LOST),
                    };
                    *s.phase_mut() = Group2Phase::Stopped(Some(result));
                }
                Group2Phase::Client(node) => node.link_lost(),
                Group2Phase::Stopped(_) => {}
            }
            DN_OK
        })
    }
}

/// # Safety
/// Storage and request pointers must be valid and disjoint; `data` may be NULL if `len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_explicit(
    storage: *mut DnGroup2Storage,
    request: *const DnRequest,
    data: *const u8,
    len: u16,
) -> i32 {
    let req = match unsafe { parse_request(request, data, len) } {
        Ok(req) => req,
        Err(err) => return err,
    };
    unsafe { with_group2(storage, |s| s.begin(|node| node.explicit(req))) }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_configure_poll(
    storage: *mut DnGroup2Storage,
    epr_ms: u16,
) -> i32 {
    unsafe { with_group2(storage, |s| s.begin(|node| node.configure_poll(epr_ms))) }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_set_poll_sizes(
    storage: *mut DnGroup2Storage,
    input_size: u16,
    output_size: u16,
) -> i32 {
    unsafe {
        with_group2(storage, |s| {
            s.begin(|node| node.set_poll_sizes(input_size, output_size))
        })
    }
}

/// # Safety
/// Storage must be live and serialized; `data` may be NULL if `len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_poll(
    storage: *mut DnGroup2Storage,
    data: *const u8,
    len: u16,
) -> i32 {
    let payload = match unsafe { read_input_slice(data, usize::from(len)) } {
        Ok(slice) => slice,
        Err(err) => return err,
    };
    if payload.len() > SESSION_IO_CAP {
        return DN_TOO_LARGE;
    }
    unsafe { with_group2(storage, |s| s.begin(|node| node.poll(payload))) }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_release(storage: *mut DnGroup2Storage) -> i32 {
    unsafe { with_group2(storage, |s| s.begin(Group2Client::release)) }
}

/// # Safety
/// Storage and `out_len` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_group2_peek_result_len(
    storage: *mut DnGroup2Storage,
    out_len: *mut u16,
) -> i32 {
    if !valid(out_len) {
        return DN_INVALID;
    }
    unsafe {
        with_group2(storage, |s| {
            s.advance();
            let Group2Phase::Client(client) = s.phase() else {
                return DN_EMPTY;
            };
            let Some(len) = client.peek_result_len() else {
                return DN_EMPTY;
            };
            out_len.write(len as u16);
            DN_OK
        })
    }
}

/// # Safety
/// Storage and `out` must be valid and disjoint; `data` may be NULL if `capacity == 0`.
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
    let dest = match unsafe { write_output_slice(data, usize::from(capacity)) } {
        Ok(slice) => slice,
        Err(err) => return err,
    };
    unsafe {
        with_group2(storage, |s| {
            s.advance();
            match s.phase_mut() {
                Group2Phase::Admitting(_) => DN_EMPTY,
                Group2Phase::Stopped(res) => {
                    let Some(r) = res.take() else {
                        return DN_EMPTY;
                    };
                    out.write(r);
                    DN_OK
                }
                Group2Phase::Client(client) => {
                    if !client.has_result() {
                        return DN_EMPTY;
                    }
                    if let Some(needed) = client.peek_result_len()
                        && dest.len() < needed
                    {
                        out.write(DnSessionResult {
                            status: DN_TOO_SMALL,
                            length: needed as u16,
                            ..DnSessionResult::default()
                        });
                        return DN_TOO_SMALL;
                    }
                    match client.take_result(dest) {
                        Ok(Some(resp)) => {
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
                            out.write(DnSessionResult::client_error(err));
                            DN_OK
                        }
                    }
                }
            }
        })
    }
}

/// # Safety
/// Zero-initialized aligned storage and serialized access per `include/devicenet_host.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_init(
    storage: *mut DnUcmmStorage,
    storage_bytes: usize,
    local: u8,
    remote: u8,
    group_select: u8,
    source_id: u8,
) -> i32 {
    if !valid(storage) || storage_bytes < UCMM_STORAGE_BYTES {
        return DN_INVALID;
    }
    let Some(group) = ExplicitGroup::from_select(group_select) else {
        return DN_INVALID;
    };
    let (Some(local), Some(remote)) = (MacId::new(local), MacId::new(remote)) else {
        return DN_INVALID;
    };
    let slot = storage.cast::<UcmmSlot>();
    if unsafe { (&raw const (*slot).marker).read() } != 0 {
        return DN_STATE;
    }
    let client = match UcmmClient::open_in_group(local, remote, group, source_id) {
        Ok(node) => node,
        Err(error) => return DnSessionResult::client_status(error),
    };
    unsafe {
        (&raw mut (*slot).now_ms).write(0);
        (&raw mut (*slot).client).write(MaybeUninit::new(client));
        (&raw mut (*slot).marker).write(UCMM_MARKER);
    }
    DN_OK
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_deinit(storage: *mut DnUcmmStorage) -> i32 {
    if !valid(storage) {
        return DN_INVALID;
    }
    let slot = storage.cast::<UcmmSlot>();
    if unsafe { (&raw const (*slot).marker).read() } != UCMM_MARKER {
        return DN_STATE;
    }
    unsafe {
        (*slot).client.assume_init_drop();
        (&raw mut (*slot).marker).write(0);
    }
    DN_OK
}

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_state(storage: *mut DnUcmmStorage, out: *mut u8) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        with_ucmm(storage, |s| {
            let client = s.client.assume_init_ref();
            out.write(match client.state() {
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

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_instance(storage: *mut DnUcmmStorage, out: *mut u16) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        with_ucmm(storage, |s| {
            let Some(instance) = s.client.assume_init_ref().instance() else {
                return DN_EMPTY;
            };
            out.write(instance);
            DN_OK
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_on_time(storage: *mut DnUcmmStorage, now_ms: u64) -> i32 {
    unsafe {
        with_ucmm(storage, |s| {
            s.now_ms = s.now_ms.max(now_ms);
            s.client.assume_init_mut().on_time(now_ms);
            DN_OK
        })
    }
}

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_next_deadline(storage: *mut DnUcmmStorage, out: *mut u64) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        with_ucmm(storage, |s| {
            let Some(deadline) = s.client.assume_init_ref().next_deadline() else {
                return DN_EMPTY;
            };
            out.write(deadline);
            DN_OK
        })
    }
}

/// # Safety
/// Storage and `frame` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_on_frame(
    storage: *mut DnUcmmStorage,
    frame: *const DnCanFrame,
) -> i32 {
    let frame = match unsafe { DnCanFrame::read_from(frame) } {
        Ok(frame) => frame,
        Err(error) => return error,
    };
    unsafe {
        with_ucmm(storage, |s| {
            if s.client.assume_init_mut().on_frame(&frame).is_err() {
                return DN_BUSY;
            }
            DN_OK
        })
    }
}

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_pending_tx(
    storage: *mut DnUcmmStorage,
    out: *mut DnCanFrame,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        with_ucmm(storage, |s| {
            let Some(frame) = s.client.assume_init_ref().pending_tx() else {
                return DN_EMPTY;
            };
            out.write(DnCanFrame::from(frame));
            DN_OK
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_tx_result(storage: *mut DnUcmmStorage, sent: u8) -> i32 {
    if sent > 1 {
        return DN_INVALID;
    }
    unsafe {
        with_ucmm(storage, |s| {
            let client = s.client.assume_init_mut();
            if client.pending_tx().is_none() {
                return DN_STATE;
            }
            client.tx_result(sent != 0);
            DN_OK
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_link_lost(storage: *mut DnUcmmStorage) -> i32 {
    unsafe {
        with_ucmm(storage, |s| {
            s.client.assume_init_mut().link_lost();
            DN_OK
        })
    }
}

/// # Safety
/// Storage and request pointers must be valid and disjoint; `data` may be NULL if `len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_explicit(
    storage: *mut DnUcmmStorage,
    request: *const DnRequest,
    data: *const u8,
    len: u16,
) -> i32 {
    let req = match unsafe { parse_request(request, data, len) } {
        Ok(req) => req,
        Err(err) => return err,
    };
    unsafe {
        with_ucmm(storage, |s| {
            s.client
                .assume_init_mut()
                .explicit(req)
                .map_or_else(DnSessionResult::client_status, |()| DN_OK)
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_close(storage: *mut DnUcmmStorage) -> i32 {
    unsafe {
        with_ucmm(storage, |s| {
            s.client
                .assume_init_mut()
                .close()
                .map_or_else(DnSessionResult::client_status, |()| DN_OK)
        })
    }
}

/// # Safety
/// Storage and `out_len` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_ucmm_peek_result_len(
    storage: *mut DnUcmmStorage,
    out_len: *mut u16,
) -> i32 {
    if !valid(out_len) {
        return DN_INVALID;
    }
    unsafe {
        with_ucmm(storage, |s| {
            let Some(len) = s.client.assume_init_ref().peek_result_len() else {
                return DN_EMPTY;
            };
            out_len.write(len as u16);
            DN_OK
        })
    }
}

/// # Safety
/// Storage and `out` must be valid and disjoint; `data` may be NULL if `capacity == 0`.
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
    let dest = match unsafe { write_output_slice(data, usize::from(capacity)) } {
        Ok(slice) => slice,
        Err(err) => return err,
    };
    unsafe {
        with_ucmm(storage, |s| {
            let client = s.client.assume_init_mut();
            if !client.has_result() {
                return DN_EMPTY;
            }
            if let Some(needed) = client.peek_result_len()
                && dest.len() < needed
            {
                out.write(DnSessionResult {
                    status: DN_TOO_SMALL,
                    length: needed as u16,
                    ..DnSessionResult::default()
                });
                return DN_TOO_SMALL;
            }
            match client.take_result(dest) {
                Ok(Some(resp)) => {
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
}
