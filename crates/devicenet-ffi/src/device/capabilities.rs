use super::{DnDeviceStorage, run, valid};
use crate::{DN_INVALID, DN_OK};
use devicenet_device::{PredefinedCapability, PredefinedConnection};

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
/// `choice` is a single `DN_CONNECTION_*` bit (Vol. 3 Table 3-5.2). On [`DN_OK`], writes `0`
/// (disabled by Cargo feature), `2` (unavailable for the current mode/assembly configuration), or
/// `3` (allocatable) to `*out`. Returns [`DN_INVALID`] if `choice` is unknown or `storage`/`out`
/// is null or misaligned, or [`DN_STATE`](crate::DN_STATE)/[`DN_BUSY`](crate::DN_BUSY) on
/// storage lifecycle or reentrancy errors.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract (zero-initialized before first use or initialized via `dn_*_init`).
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_predefined_capability(
    storage: *mut DnDeviceStorage,
    choice: u8,
    out: *mut u8,
) -> i32 {
    let Some(connection) = PredefinedConnection::from_choice(choice) else {
        return DN_INVALID;
    };
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        run(storage, |device| {
            let capability = if selected(connection) {
                device.predefined_capability(connection)
            } else {
                PredefinedCapability::Disabled
            };
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(capability as u8);
            DN_OK
        })
    }
}
