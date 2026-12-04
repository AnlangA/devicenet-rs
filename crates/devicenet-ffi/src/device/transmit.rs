use super::{DnDeviceStorage, run, valid};
use crate::{DN_EMPTY, DN_INVALID, DN_OK, DN_STATE, DnCanFrame};
use devicenet_core::TxOutcome;

/// Peeks the next pending outbound CAN frame and its transmission completion token.
///
/// On [`DN_OK`], writes the pending frame to `*out` and, when `token` is non-null, writes its
/// matching completion token to `*token`. Returns [`DN_EMPTY`] when no outbound frame is pending,
/// [`DN_INVALID`] if `storage` or `out` is null/misaligned or `token` is non-null and misaligned,
/// or [`DN_STATE`]/[`DN_BUSY`](crate::DN_BUSY) on storage lifecycle or reentrancy errors.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnCanFrame`] (may be uninitialized
///   on entry).
/// - If non-null and aligned, `token` must point to a writable `u32` (may be uninitialized on
///   entry); pass null if completion tokens are not tracked.
/// - `storage`, `out`, and (when non-null) `token` must be pairwise disjoint for the duration of
///   the call.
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
/// Pass `sent = 1` when the CAN controller transmitted the frame, or `sent = 0` when transmission
/// was cancelled and should be retried. Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage`
/// is null/misaligned or `sent` is not `0`/`1`, [`DN_STATE`] if `storage` is inactive or `token`
/// does not match the currently pending frame, or [`DN_BUSY`](crate::DN_BUSY) on reentrant calls.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - Any registered C callbacks triggered synchronously on completion must not unwind or
///   `longjmp` across FFI; reentrant calls on `storage` return [`DN_BUSY`](crate::DN_BUSY).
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
