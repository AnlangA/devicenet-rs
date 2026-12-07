//! Predefined connection capability query FFI entry point.

use super::{DnDeviceStorage, DnPredefinedCapability, DnPredefinedConnection, run, valid};
use crate::{DN_INVALID, DN_OK, DnStatus};
use devicenet_core::PredefinedConnection;
use devicenet_device::PredefinedCapability;

// Other Rust workspace dependencies can enable more features than this C ABI exports.
pub(super) fn selected(connection: PredefinedConnection) -> bool {
    match connection {
        PredefinedConnection::Explicit => cfg!(any(feature = "group2-only", feature = "ucmm")),
        PredefinedConnection::Poll => cfg!(feature = "poll"),
        PredefinedConnection::BitStrobe => cfg!(feature = "bit-strobe"),
        PredefinedConnection::MulticastPoll => cfg!(feature = "multicast-poll"),
        PredefinedConnection::ChangeOfState => cfg!(feature = "cos"),
        PredefinedConnection::Cyclic => cfg!(feature = "cyclic"),
    }
}

/// Reports the compiled and configured capability of a predefined connection choice.
///
/// `choice` is a single `DN_DN_ALLOC_*` bit (Vol. 3 Table 3-5.2). On [`DN_OK`], writes
/// [`DN_CAP_DISABLED`](crate::DN_CAP_DISABLED) (`0`),
/// [`DN_CAP_UNAVAILABLE`](crate::DN_CAP_UNAVAILABLE) (`1`), or
/// [`DN_CAP_ALLOCATABLE`](crate::DN_CAP_ALLOCATABLE) (`2`) to `*capability`.
/// Returns [`DN_INVALID`] if `choice` is unknown or `device`/`capability` is null or misaligned,
/// or [`DN_STATE`](crate::DN_STATE)/[`DN_BUSY`](crate::DN_BUSY) on storage lifecycle or
/// reentrancy errors.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract (zero-initialized before first use or initialized via `dn_*_init`).
/// - If non-null and aligned, `capability` must point to a writable `u8` (may be uninitialized on
///   entry) disjoint from `device` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_predefined_capability(
    device: *mut DnDeviceStorage,
    choice: DnPredefinedConnection,
    capability: *mut DnPredefinedCapability,
) -> DnStatus {
    let Some(connection) = PredefinedConnection::from_choice(choice) else {
        return DN_INVALID;
    };
    if !valid(capability) {
        return DN_INVALID;
    }
    let op = |dev: &mut super::FfiDevice| {
        let cap = if selected(connection) {
            dev.predefined_capability(connection)
        } else {
            PredefinedCapability::Disabled
        };
        // SAFETY: `capability` was validated non-null and aligned and is writable and disjoint from `device`.
        unsafe { capability.write(cap as u8) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `device` contract.
    unsafe { run(device, op) }
}
