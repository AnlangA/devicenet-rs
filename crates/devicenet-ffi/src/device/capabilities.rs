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
/// # Safety
/// Supply live device storage and a writable, disjoint capability byte.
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
