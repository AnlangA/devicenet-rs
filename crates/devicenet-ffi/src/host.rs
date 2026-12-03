//! C11 adapter for `HostPing` (`Node Ping`), standalone sessions, and `Scanner`.
use crate::{
    DN_BUSY, DN_EMPTY, DN_HOST_DUPLICATE, DN_HOST_FULL, DN_HOST_UNKNOWN, DN_INVALID, DN_OK,
    DN_STATE, DnCanFrame, valid,
};
use core::mem::{MaybeUninit, align_of, size_of};
use devicenet_core::{MacId, Node};
use devicenet_host::{HostPing, ScanError, ScanState};

mod scanner;
mod session;

pub use scanner::*;
pub use session::*;

const MARKER: u32 = u32::from_le_bytes(*b"DNHS");
const CAPACITY: usize = 8;
const STORAGE_SIZE: usize = 512;

const DN_HOST_QUEUED: u8 = 0;
const DN_HOST_SENDING: u8 = 1;
const DN_HOST_WAITING: u8 = 2;
const DN_HOST_UCMM_RESPONDED: u8 = 3;
const DN_HOST_NO_RESPONSE: u8 = 4;

#[repr(C, align(8))]
pub struct DnHostStorage {
    bytes: [u8; STORAGE_SIZE],
}

#[repr(C)]
struct Instance {
    marker: u32,
    scanner: MaybeUninit<HostPing<CAPACITY>>,
}

const _: () = assert!(size_of::<Instance>() <= size_of::<DnHostStorage>());
const _: () = assert!(align_of::<Instance>() <= align_of::<DnHostStorage>());

fn address(storage: *mut DnHostStorage) -> Result<*mut Instance, i32> {
    if !valid(storage) {
        Err(DN_INVALID)
    } else {
        Ok(storage.cast())
    }
}

unsafe fn with_scanner(
    storage: *mut DnHostStorage,
    f: impl FnOnce(&mut HostPing<CAPACITY>) -> i32,
) -> i32 {
    let instance = match address(storage) {
        Ok(instance) => instance,
        Err(code) => return code,
    };
    if unsafe { (&raw const (*instance).marker).read() } != MARKER {
        return DN_STATE;
    }
    f(unsafe { (*instance).scanner.assume_init_mut() })
}

fn scan_error(error: ScanError) -> i32 {
    match error {
        ScanError::LocalAddress => DN_INVALID,
        ScanError::ProbeInProgress => DN_BUSY,
        ScanError::Duplicate => DN_HOST_DUPLICATE,
        ScanError::Full => DN_HOST_FULL,
        ScanError::Unknown => DN_HOST_UNKNOWN,
    }
}

/// # Safety
/// Zero-initialized aligned storage and serialized access per `include/devicenet_host.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_init(
    storage: *mut DnHostStorage,
    storage_bytes: usize,
    mac_id: u8,
) -> i32 {
    if storage_bytes < STORAGE_SIZE {
        return DN_INVALID;
    }
    let Some(local) = MacId::new(mac_id) else {
        return DN_INVALID;
    };
    let instance = match address(storage) {
        Ok(instance) => instance,
        Err(code) => return code,
    };
    if unsafe { (&raw const (*instance).marker).read() } != 0 {
        return DN_STATE;
    }
    unsafe {
        (&raw mut (*instance).scanner).write(MaybeUninit::new(HostPing::new(local)));
        (&raw mut (*instance).marker).write(MARKER);
    };
    DN_OK
}

/// # Safety
/// Storage must be live and serialized per `include/devicenet_host.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_deinit(storage: *mut DnHostStorage) -> i32 {
    let instance = match address(storage) {
        Ok(instance) => instance,
        Err(code) => return code,
    };
    if unsafe { (&raw const (*instance).marker).read() } != MARKER {
        return DN_STATE;
    }
    unsafe {
        (*instance).scanner.assume_init_drop();
        (&raw mut (*instance).marker).write(0);
    }
    DN_OK
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_set_link_online(storage: *mut DnHostStorage, online: u8) -> i32 {
    if online > 1 {
        return DN_INVALID;
    }
    unsafe {
        with_scanner(storage, |scanner| {
            scanner.set_link_online(online != 0);
            DN_OK
        })
    }
}

unsafe fn change_entry(
    storage: *mut DnHostStorage,
    mac_id: u8,
    change: impl FnOnce(&mut HostPing<CAPACITY>, MacId) -> Result<(), ScanError>,
) -> i32 {
    let Some(mac_id) = MacId::new(mac_id) else {
        return DN_INVALID;
    };
    unsafe {
        with_scanner(storage, |scanner| {
            change(scanner, mac_id).map_or_else(scan_error, |()| DN_OK)
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_add(storage: *mut DnHostStorage, mac_id: u8) -> i32 {
    unsafe { change_entry(storage, mac_id, HostPing::add) }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_remove(storage: *mut DnHostStorage, mac_id: u8) -> i32 {
    unsafe { change_entry(storage, mac_id, HostPing::remove) }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_rescan(storage: *mut DnHostStorage, mac_id: u8) -> i32 {
    unsafe { change_entry(storage, mac_id, HostPing::rescan) }
}

/// # Safety
/// Storage and `out` must be valid and disjoint.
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
    unsafe {
        with_scanner(storage, |scanner| {
            let Some(state) = scanner.status(mac_id) else {
                return DN_HOST_UNKNOWN;
            };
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

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_on_time(storage: *mut DnHostStorage, now_ms: u64) -> i32 {
    unsafe {
        with_scanner(storage, |scanner| {
            scanner.on_time(now_ms);
            DN_OK
        })
    }
}

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_next_deadline(storage: *mut DnHostStorage, out: *mut u64) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        with_scanner(storage, |scanner| {
            let Some(deadline) = scanner.next_deadline() else {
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
pub unsafe extern "C" fn dn_host_on_frame(
    storage: *mut DnHostStorage,
    frame: *const DnCanFrame,
) -> i32 {
    let frame = match unsafe { DnCanFrame::read_from(frame) } {
        Ok(frame) => frame,
        Err(code) => return code,
    };
    unsafe {
        with_scanner(storage, |scanner| {
            scanner.on_frame(&frame).map_or(DN_BUSY, |()| DN_OK)
        })
    }
}

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_host_pending_tx(
    storage: *mut DnHostStorage,
    out: *mut DnCanFrame,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        with_scanner(storage, |scanner| {
            let Some(frame) = scanner.pending_tx() else {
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
pub unsafe extern "C" fn dn_host_tx_result(storage: *mut DnHostStorage, sent: u8) -> i32 {
    if sent > 1 {
        return DN_INVALID;
    }
    unsafe {
        with_scanner(storage, |scanner| {
            if scanner.pending_tx().is_none() {
                return DN_STATE;
            }
            scanner.tx_result(sent != 0);
            DN_OK
        })
    }
}
