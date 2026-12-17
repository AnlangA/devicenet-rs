//! Token-tagged CAN transmit peek and completion FFI entry points for devices.

use super::{DnDeviceStorage, run, valid};
use crate::{DN_EMPTY, DN_INVALID, DN_OK, DN_STATE, DnCanFrame, DnStatus, DnTxToken};
use devicenet_core::{TxCompletion, TxOutcome, TxToken};

/// Peeks the next pending outbound CAN frame and its transmission completion token.
///
/// On [`DN_OK`], writes the pending frame to `*frame` and, when `token` is non-null, writes its
/// matching completion token to `*token`. Returns [`DN_EMPTY`] when no outbound frame is pending,
/// [`DN_INVALID`] if `device` or `frame` is null/misaligned or `token` is non-null and misaligned,
/// or [`DN_STATE`]/[`DN_BUSY`](crate::DN_BUSY) on storage lifecycle or reentrancy errors.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `frame` must point to a writable [`DnCanFrame`] (may be uninitialized
///   on entry).
/// - If non-null and aligned, `token` must point to a writable [`DnTxToken`] (may be uninitialized
///   on entry). A null token is for inspection only. Obtain the token before
///   submitting the frame and report its outcome with [`dn_device_tx_complete`].
/// - `device`, `frame`, and (when non-null) `token` must be pairwise disjoint for the duration of
///   the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_pending_tx(
    device: *mut DnDeviceStorage,
    frame: *mut DnCanFrame,
    token: *mut DnTxToken,
) -> DnStatus {
    if !valid(frame) || (!token.is_null() && !valid(token)) {
        return DN_INVALID;
    }
    let op = |dev: &mut super::FfiDevice| {
        let Some(pending) = dev.pending_tx() else {
            return DN_EMPTY;
        };
        // SAFETY: `frame` was validated non-null and aligned and is writable and disjoint from `device`.
        unsafe { frame.write(pending.frame.into()) };
        if !token.is_null() {
            // SAFETY: `token` is non-null, aligned, writable, and disjoint from `device` and `frame`.
            unsafe { token.write(pending.token.raw()) };
        }
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `device` contract.
    unsafe { run(device, op) }
}

/// Reports completion or cancellation of the pending transmission identified by `token`.
///
/// Pass `sent = 1` when the CAN controller transmitted the frame, or `sent = 0` when transmission
/// was cancelled and should be retried. Returns [`DN_OK`] on success, [`DN_INVALID`] if `device`
/// is null/misaligned or `sent` is not `0`/`1`, [`DN_STATE`] if `device` is inactive or `token`
/// does not match the currently pending frame, or [`DN_BUSY`](crate::DN_BUSY) on reentrant calls.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - Any registered C callbacks triggered synchronously on completion must not unwind or
///   `longjmp` across FFI; reentrant calls on `device` return [`DN_BUSY`](crate::DN_BUSY).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_tx_complete(
    device: *mut DnDeviceStorage,
    token: DnTxToken,
    sent: u8,
) -> DnStatus {
    let outcome = match sent {
        0 => TxOutcome::Retry,
        1 => TxOutcome::Sent,
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `device` contract.
    unsafe {
        run(device, |dev| {
            match dev.complete_tx(TxToken::from_raw(token), outcome) {
                TxCompletion::Applied => DN_OK,
                TxCompletion::Stale => DN_STATE,
            }
        })
    }
}
