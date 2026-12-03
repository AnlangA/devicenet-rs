use super::{DnDeviceStorage, run, valid};
use crate::{DN_EMPTY, DN_INVALID, DN_OK, DN_STATE, DnCanFrame};

/// # Safety
/// Output pointers must be valid, writable and disjoint from each other and live storage.
/// `token` may be NULL if the caller does not track transmission completion tokens.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_pending_tx(
    storage: *mut DnDeviceStorage,
    out: *mut DnCanFrame,
    token: *mut u32,
) -> i32 {
    if !valid(out) || (!token.is_null() && !valid(token)) {
        return DN_INVALID;
    }
    unsafe {
        run(storage, |device| {
            let Some((id, frame)) = device.pending_transmission() else {
                return DN_EMPTY;
            };
            out.write(frame.into());
            if !token.is_null() {
                token.write(id);
            }
            DN_OK
        })
    }
}

/// # Safety
/// Use the token from a pending frame of this same live instance.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_tx_complete(
    storage: *mut DnDeviceStorage,
    token: u32,
    sent: u8,
) -> i32 {
    if sent > 1 {
        return DN_INVALID;
    }
    unsafe {
        run(storage, |device| {
            if device.complete_transmission(token, sent == 1) {
                DN_OK
            } else {
                DN_STATE
            }
        })
    }
}
