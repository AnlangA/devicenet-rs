//! C11 ABI for statically allocated DeviceNet instances.
//! See `include/devicenet.h`, `include/devicenet_profiles.h`, and `include/devicenet_host.h`.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(any(feature = "device", feature = "host"))]
use core::slice;
use devicenet_core::{CanFrame, protocol::can_id};

#[cfg(feature = "device")]
mod device;
#[cfg(feature = "device")]
pub use device::*;
#[cfg(feature = "host")]
mod host;
#[cfg(feature = "host")]
pub use host::*;

// Only the final archive for a C program supplies a panic handler. A Rust
// firmware linking the rlib supplies its own at the final link boundary.
#[cfg(devicenet_staticlib)]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

pub const DN_OK: i32 = 0;
pub const DN_EMPTY: i32 = -1;
pub const DN_INVALID: i32 = -2;
pub const DN_STATE: i32 = -3;
pub const DN_BUSY: i32 = -4;
pub const DN_TOO_SMALL: i32 = -5;
pub const DN_CONFLICT: i32 = -6;

pub const DN_HOST_DUPLICATE: i32 = -16;
pub const DN_HOST_FULL: i32 = -17;
pub const DN_HOST_UNKNOWN: i32 = -18;

pub const DN_GROUP2_UCMM_CAPABLE: i32 = -32;
pub const DN_GROUP2_OPEN_REJECTED: i32 = -33;
pub const DN_GROUP2_UNEXPECTED_RESPONSE: i32 = -34;
pub const DN_GROUP2_CLOSE_UNCONFIRMED: i32 = -35;
pub const DN_TIMEOUT: i32 = -36;
pub const DN_UNSUPPORTED_FORMAT: i32 = -37;
pub const DN_FRAGMENTED_RESPONSE: i32 = -38;
pub const DN_MALFORMED_RESPONSE: i32 = -39;
pub const DN_REMOTE_ERROR: i32 = -40;
pub const DN_POLL_NOT_CONFIGURED: i32 = -41;
pub const DN_LINK_LOST: i32 = -42;
pub const DN_TOO_LARGE: i32 = -43;
pub const DN_COMPETING_CONTROLLER: i32 = -44;

#[cfg(any(feature = "device", feature = "host"))]
pub(crate) const DN_NET_AWAITING_IDENTITY: u8 = 0;
#[cfg(any(feature = "device", feature = "host"))]
pub(crate) const DN_NET_CHECKING: u8 = 1;
#[cfg(any(feature = "device", feature = "host"))]
pub(crate) const DN_NET_ONLINE: u8 = 2;
#[cfg(any(feature = "device", feature = "host"))]
pub(crate) const DN_NET_FAULT: u8 = 3;

#[repr(C)]
pub struct DnRequest {
    pub class_id: u16,
    pub instance_id: u16,
    pub attribute_id: u16,
    pub service: u8,
    pub has_attribute: u8,
}

#[repr(C)]
pub struct DnCanFrame {
    pub id: u16,
    pub len: u8,
    pub data: [u8; can_id::MAX_DLC],
}

impl DnCanFrame {
    #[cfg(any(feature = "device", feature = "host"))]
    unsafe fn read_from(frame: *const Self) -> Result<CanFrame, i32> {
        if !valid(frame) {
            return Err(DN_INVALID);
        }
        // CAN adapters need only initialize data[0..len]. Avoid forming a
        // reference to the entire FFI frame when unused bytes are uninitialized.
        let len = usize::from(unsafe { (&raw const (*frame).len).read() });
        if len > can_id::MAX_DLC {
            return Err(DN_INVALID);
        }
        let id = unsafe { (&raw const (*frame).id).read() };
        let data = unsafe { slice::from_raw_parts((&raw const (*frame).data).cast::<u8>(), len) };
        CanFrame::new(id, data).map_err(|_| DN_INVALID)
    }
}

impl From<&CanFrame> for DnCanFrame {
    fn from(frame: &CanFrame) -> Self {
        let mut data = [0; can_id::MAX_DLC];
        data[..frame.data().len()].copy_from_slice(frame.data());
        Self {
            id: frame.id(),
            len: frame.data().len() as u8,
            data,
        }
    }
}

#[cfg(any(feature = "device", feature = "host"))]
pub(crate) fn valid<T>(p: *const T) -> bool {
    !p.is_null() && p.is_aligned()
}

#[cfg(any(feature = "device", feature = "host"))]
pub(crate) unsafe fn read_input_slice<'a>(p: *const u8, len: usize) -> Result<&'a [u8], i32> {
    if len == 0 {
        Ok(&[])
    } else if p.is_null() || len > isize::MAX as usize {
        Err(DN_INVALID)
    } else {
        Ok(unsafe { slice::from_raw_parts(p, len) })
    }
}

#[cfg(any(feature = "device", feature = "host"))]
pub(crate) unsafe fn write_output_slice<'a>(p: *mut u8, len: usize) -> Result<&'a mut [u8], i32> {
    if len == 0 {
        Ok(&mut [])
    } else if p.is_null() || len > isize::MAX as usize {
        Err(DN_INVALID)
    } else {
        Ok(unsafe { slice::from_raw_parts_mut(p, len) })
    }
}

#[cfg(all(test, any(feature = "host", feature = "device")))]
mod tests {
    use super::*;
    use core::mem::MaybeUninit;

    #[test]
    fn rx_accepts_only_the_bytes_written_by_the_can_driver() {
        let mut frame = MaybeUninit::<DnCanFrame>::uninit();
        let pointer = frame.as_mut_ptr();
        unsafe {
            (&raw mut (*pointer).id).write(0x413);
            (&raw mut (*pointer).len).write(1);
            (&raw mut (*pointer).data).cast::<u8>().write(0x55);
            assert_eq!(DnCanFrame::read_from(pointer).unwrap().data(), &[0x55]);
            (&raw mut (*pointer).len).write(9);
            assert_eq!(DnCanFrame::read_from(pointer), Err(DN_INVALID));
        }
    }
}
