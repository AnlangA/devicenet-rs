use super::{DnDeviceStorage, run, valid};
use crate::{DN_EMPTY, DN_INVALID, DN_OK, DN_STATE, DnCanFrame};
use devicenet_core::TxOutcome;

/// Peeks the next pending outbound CAN frame and its transmission completion token.
///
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
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint output contract.
    unsafe {
        run(storage, |device| {
            let Some((id, frame)) = device.pending_transmission() else {
                return DN_EMPTY;
            };
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(frame.into());
            if !token.is_null() {
                // SAFETY: `token` is non-null, aligned, writable, and disjoint from `storage` and `out`.
                token.write(id);
            }
            DN_OK
        })
    }
}

/// Reports completion or cancellation of the pending transmission identified by `token`.
///
/// # Safety
/// Use the token from a pending frame of this same live instance.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_tx_complete(
    storage: *mut DnDeviceStorage,
    token: u32,
    sent: u8,
) -> i32 {
    let outcome = match sent {
        0 => TxOutcome::Retry,
        1 => TxOutcome::Sent,
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |device| {
            if device.complete_transmission(token, outcome) {
                DN_OK
            } else {
                DN_STATE
            }
        })
    }
}
