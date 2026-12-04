//! `#![no_std]` C11 ABI for statically allocated DeviceNet device, profile, and host instances.
//!
//! This crate exposes a zero-heap, synchronous C99/C11/C++ ABI backed by the `devicenet-core`,
//! `devicenet-device`, `devicenet-mfc`, `devicenet-emfc`, and `devicenet-host` crates. See
//! `SDK.md`, `include/devicenet.h`, `include/devicenet_profiles.h`, and
//! `include/devicenet_host.h` for matching C declarations and build recipes.
//!
//! # Storage and Safety Model
//!
//! Every stateful C handle (`dn_device_storage_t`, `dn_host_storage_t`, `dn_group2_storage_t`,
//! `dn_ucmm_storage_t`, `dn_scanner_storage_t`) lives inside an 8-byte-aligned opaque buffer
//! allocated by the caller:
//!
//! - Zero-initialize storage before first use (`DN_STORAGE_INIT`) and pass `sizeof(*storage)` to
//!   the corresponding `*_init` function.
//! - Keep initialized storage at a fixed address for its entire lifetime and serialize all calls
//!   (including ISR access) on the same instance.
//! - Retire any in-flight CAN driver transmit completions before calling `*_deinit` or reusing
//!   storage.
//! - Callback tables are validated against their byte size and copied by value; caller `ctx`
//!   pointers must stay valid until replaced or `*_deinit`, and C callbacks must never unwind or
//!   `longjmp` across the FFI boundary.
//!
//! # Status Codes
//!
//! Functions return `i32` (`dn_status_t`):
//!
//! - [`DN_OK`] (`0`): operation succeeded.
//! - Negative values (`-1..=-6`, `-16..=-18`, `-32..=-44`): FFI, host inventory, or protocol
//!   client errors ([`DN_EMPTY`]..=[`DN_COMPETING_CONTROLLER`]).
//! - Positive values (`0x01..=0xFF`): standard CIP General Status codes (CIP Vol. 1 Appendix B)
//!   propagated from local object dispatch or connection/configuration calls.
//!
//! # Cargo Features
//!
//! - `device` (internal umbrella implied by any device/profile feature), `group2-only`, `poll`
//!   (default features: `group2-only`, `poll`), `ucmm`, `bit-strobe`, `multicast-poll`, `cos`,
//!   `cyclic`.
//! - `mfc`: Mass Flow Controller (`0x1A`) profile and vendor/calibration hooks.
//! - `emfc`: Enhanced Mass Flow Controller (`0x27`) profile and vendor/calibration hooks.
//! - `host`: `HostPing` inventory, standalone Group 2 / UCMM originator sessions, and multi-peer
//!   `Scanner`.
//! - [`dn_stack_version`] and [`dn_stack_version_len`] are always available regardless of feature
//!   selection.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

use core::ffi::{CStr, c_char};
#[cfg(any(feature = "device", feature = "host"))]
use core::slice;
use devicenet_core::{CanFrame, protocol::can_id};

#[cfg(feature = "device")]
mod device;
#[cfg(feature = "emfc")]
pub use device::dn_emfc_init;
#[cfg(feature = "mfc")]
pub use device::dn_mfc_init;
#[cfg(feature = "device")]
pub use device::{
    DnDeviceConfig, DnDeviceStorage, DnIndicatorStatus, DnProductCallbacks, DnSwitchConfig,
    dn_device_baud_rate, dn_device_bind_storage, dn_device_bus_off, dn_device_deinit,
    dn_device_dispatch, dn_device_indicator_status, dn_device_init, dn_device_mac_id,
    dn_device_network_state, dn_device_next_deadline, dn_device_notify_cos_dirty,
    dn_device_on_frame, dn_device_on_time, dn_device_pending_baud_rate, dn_device_pending_tx,
    dn_device_predefined_capability, dn_device_reset, dn_device_select_ack,
    dn_device_select_predefined, dn_device_set_cos_sample_period_ms, dn_device_set_product_info,
    dn_device_set_ucmm_body_formats, dn_device_take_retry_limit_reached, dn_device_tx_complete,
    dn_device_update_hardware_switches,
};
#[cfg(any(feature = "mfc", feature = "emfc"))]
pub use device::{
    DnSensorCalibration, DnVendorAssemblySpec, dn_device_set_sensor_calibration_callback,
    dn_device_set_vendor_assemblies,
};

#[cfg(feature = "host")]
mod host;
#[cfg(feature = "host")]
pub use host::{
    DnGroup2Storage, DnHostStorage, DnIoConfig, DnScannerIdentity, DnScannerResult,
    DnScannerStorage, DnSessionResult, DnUcmmStorage, dn_group2_configure_poll, dn_group2_deinit,
    dn_group2_explicit, dn_group2_init, dn_group2_link_lost, dn_group2_next_deadline,
    dn_group2_on_frame, dn_group2_on_time, dn_group2_peek_result_len, dn_group2_pending_tx,
    dn_group2_poll, dn_group2_release, dn_group2_set_poll_sizes, dn_group2_state,
    dn_group2_take_result, dn_group2_tx_result, dn_host_add, dn_host_deinit, dn_host_init,
    dn_host_next_deadline, dn_host_on_frame, dn_host_on_time, dn_host_pending_tx, dn_host_remove,
    dn_host_rescan, dn_host_set_link_online, dn_host_status, dn_host_tx_result, dn_scanner_add,
    dn_scanner_bus_off, dn_scanner_configure_ack, dn_scanner_configure_io, dn_scanner_deinit,
    dn_scanner_explicit, dn_scanner_init, dn_scanner_io_status, dn_scanner_last_error,
    dn_scanner_link, dn_scanner_network_state, dn_scanner_next_deadline, dn_scanner_on_frame,
    dn_scanner_on_time, dn_scanner_peek_response_len, dn_scanner_pending_tx, dn_scanner_read_ack,
    dn_scanner_read_input, dn_scanner_remove, dn_scanner_reset_network, dn_scanner_set_identity,
    dn_scanner_start_network, dn_scanner_status, dn_scanner_take_response, dn_scanner_tx_complete,
    dn_scanner_write_ack, dn_scanner_write_output, dn_ucmm_close, dn_ucmm_deinit, dn_ucmm_explicit,
    dn_ucmm_init, dn_ucmm_instance, dn_ucmm_link_lost, dn_ucmm_next_deadline, dn_ucmm_on_frame,
    dn_ucmm_on_time, dn_ucmm_peek_result_len, dn_ucmm_pending_tx, dn_ucmm_state,
    dn_ucmm_take_result, dn_ucmm_tx_result,
};

// Only the final archive for a C program supplies a panic handler. A Rust
// firmware linking the rlib supplies its own at the final link boundary.
#[cfg(all(devicenet_staticlib, target_arch = "arm"))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: `udf #0` traps immediately on ARM Cortex-M targets instead of spinning forever.
    unsafe {
        core::arch::asm!("udf #0", options(noreturn, nomem, nostack));
    }
}

#[cfg(all(devicenet_staticlib, not(target_arch = "arm")))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe extern "C" {
        fn abort() -> !;
    }
    // SAFETY: Standard C `abort()` terminates immediately without unwinding through FFI.
    unsafe {
        abort();
    }
}

const STACK_VERSION_BYTES: &[u8] = concat!(env!("DEVICENET_STACK_VERSION"), "\0").as_bytes();
const STACK_VERSION_CSTR: &CStr = match CStr::from_bytes_with_nul(STACK_VERSION_BYTES) {
    Ok(cstr) => cstr,
    Err(_) => panic!("DEVICENET_STACK_VERSION must not contain interior NUL bytes"),
};

/// Returns a pointer to the static NUL-terminated ASCII protocol stack version string.
///
/// The returned pointer is never `NULL`, remains valid for the lifetime of the program, and has
/// byte length [`dn_stack_version_len`] excluding the trailing NUL terminator.
#[must_use]
#[unsafe(no_mangle)]
pub extern "C" fn dn_stack_version() -> *const c_char {
    STACK_VERSION_CSTR.as_ptr()
}

/// Returns the byte length of [`dn_stack_version`], excluding the trailing NUL terminator.
#[must_use]
#[unsafe(no_mangle)]
pub extern "C" fn dn_stack_version_len() -> usize {
    STACK_VERSION_CSTR.count_bytes()
}

/// Operation completed successfully (`0`).
pub const DN_OK: i32 = 0;
/// No pending CAN frame, timer deadline, input image, or result is available (`-1`).
pub const DN_EMPTY: i32 = -1;
/// Invalid argument, null or misaligned pointer, bad size, or out-of-range value (`-2`).
pub const DN_INVALID: i32 = -2;
/// Storage lifecycle, network state, or API precondition was not satisfied (`-3`).
pub const DN_STATE: i32 = -3;
/// Instance is busy or a reentrant callback call was rejected; retry later (`-4`).
pub const DN_BUSY: i32 = -4;
/// Caller output buffer is too small; any pending result remains unconsumed (`-5`).
pub const DN_TOO_SMALL: i32 = -5;
/// Resource, connection, or I/O channel configuration conflict (`-6`).
pub const DN_CONFLICT: i32 = -6;

/// Remote MAC ID is already registered in the host scan list (`-16`).
pub const DN_HOST_DUPLICATE: i32 = -16;
/// Host peer table or I/O channel table has reached static capacity (`-17`).
pub const DN_HOST_FULL: i32 = -17;
/// Remote MAC ID or I/O channel is not registered in the host (`-18`).
pub const DN_HOST_UNKNOWN: i32 = -18;

/// Group 2 Only admission detected a UCMM-capable remote device (`-32`).
pub const DN_GROUP2_UCMM_CAPABLE: i32 = -32;
/// Remote device rejected the Group 2 admission UCMM Open probe (`-33`).
pub const DN_GROUP2_OPEN_REJECTED: i32 = -33;
/// Remote device sent an unexpected response during Group 2 admission (`-34`).
pub const DN_GROUP2_UNEXPECTED_RESPONSE: i32 = -34;
/// Group 2 admission failed to receive confirmation for its UCMM Close (`-35`).
pub const DN_GROUP2_CLOSE_UNCONFIRMED: i32 = -35;
/// Protocol request or admission operation timed out waiting for a reply (`-36`).
pub const DN_TIMEOUT: i32 = -36;
/// Remote device selected an unsupported explicit message body format (`-37`).
pub const DN_UNSUPPORTED_FORMAT: i32 = -37;
/// Response exceeded the supported fragmentation or reassembly limit (`-38`).
pub const DN_FRAGMENTED_RESPONSE: i32 = -38;
/// Received protocol reply was truncated or structurally invalid (`-39`).
pub const DN_MALFORMED_RESPONSE: i32 = -39;
/// Remote device returned a CIP Error Response (`0x94`); inspect general/additional status (`-40`).
pub const DN_REMOTE_ERROR: i32 = -40;
/// Poll I/O transaction attempted before Poll sizes or EPR were configured (`-41`).
pub const DN_POLL_NOT_CONFIGURED: i32 = -41;
/// Active session failed because local CAN link admission was lost (`-42`).
pub const DN_LINK_LOST: i32 = -42;
/// Request or I/O payload exceeds the session's static buffer capacity (`-43`).
pub const DN_TOO_LARGE: i32 = -43;
/// Another controller on the bus contested Group 2 admission (`-44`).
pub const DN_COMPETING_CONTROLLER: i32 = -44;

#[cfg(any(feature = "device", feature = "host"))]
pub(crate) const DN_NET_AWAITING_IDENTITY: u8 = 0;
#[cfg(any(feature = "device", feature = "host"))]
pub(crate) const DN_NET_CHECKING: u8 = 1;
#[cfg(any(feature = "device", feature = "host"))]
pub(crate) const DN_NET_ONLINE: u8 = 2;
#[cfg(any(feature = "device", feature = "host"))]
pub(crate) const DN_NET_FAULT: u8 = 3;

/// C11 explicit CIP service request descriptor (`dn_request_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnRequest {
    /// Target CIP Object Class ID (for example `0x01` Identity, `0x03` DeviceNet, `0x04` Assembly).
    pub class_id: u16,
    /// Target CIP Instance ID (`0` addresses class-level attributes and services).
    pub instance_id: u16,
    /// Target CIP Attribute ID; ignored when `has_attribute` is `0`.
    pub attribute_id: u16,
    /// CIP Service Code (for example `0x0E` Get_Attribute_Single, `0x10` Set_Attribute_Single).
    pub service: u8,
    /// Whether `attribute_id` is included in the CIP path (`0` = object/instance path, `1` = attribute path).
    pub has_attribute: u8,
}

/// C11 classic 11-bit CAN frame (`dn_can_frame_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnCanFrame {
    /// Standard 11-bit DeviceNet CAN identifier (`0x000..=0x7FF`).
    pub id: u16,
    /// Number of valid payload bytes in `data` (`0..=8`).
    pub len: u8,
    /// Classic CAN payload bytes; receivers need only initialize `data[..len]`.
    pub data: [u8; can_id::MAX_DLC],
}

impl DnCanFrame {
    /// Reads a classic CAN frame from a caller-provided pointer without touching unused tail bytes.
    ///
    /// # Safety
    /// If non-null and aligned, `frame` must point to a readable `DnCanFrame` whose `id`, `len`,
    /// and `data[..len.min(8)]` fields are initialized for the duration of this call.
    #[cfg(any(feature = "device", feature = "host"))]
    unsafe fn read_from(frame: *const Self) -> Result<CanFrame, i32> {
        if !valid(frame) {
            return Err(DN_INVALID);
        }
        // CAN adapters need only initialize data[0..len]. Avoid forming a
        // reference to the entire FFI frame when unused bytes are uninitialized.
        // SAFETY: `frame` is non-null, aligned, and points to initialized `len` by caller contract.
        let len = usize::from(unsafe { (&raw const (*frame).len).read() });
        if len > can_id::MAX_DLC {
            return Err(DN_INVALID);
        }
        // SAFETY: `frame` is non-null, aligned, and points to initialized `id` by caller contract.
        let id = unsafe { (&raw const (*frame).id).read() };
        // SAFETY: `len <= MAX_DLC` and `data[..len]` is initialized within the valid `DnCanFrame`.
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

/// Converts a C caller input buffer pointer and length into an immutable byte slice.
///
/// # Safety
/// Whenever `len > 0`, `p` must point to `len` initialized, readable bytes that remain valid
/// and unmutated for lifetime `'a`.
#[cfg(any(feature = "device", feature = "host"))]
pub(crate) unsafe fn read_input_slice<'a>(p: *const u8, len: usize) -> Result<&'a [u8], i32> {
    if len == 0 {
        Ok(&[])
    } else if p.is_null() || len > isize::MAX as usize {
        Err(DN_INVALID)
    } else {
        // SAFETY: `p` is non-null, aligned for `u8`, `len <= isize::MAX`, and points to `len`
        // initialized readable bytes for `'a` by caller contract.
        Ok(unsafe { slice::from_raw_parts(p, len) })
    }
}

/// Validated, possibly-uninitialized caller output byte buffer (`len == 0` permits null).
#[cfg(any(feature = "device", feature = "host"))]
#[derive(Clone, Copy)]
pub(crate) struct OutputBuffer {
    ptr: *mut u8,
    len: usize,
}

#[cfg(any(feature = "device", feature = "host"))]
impl OutputBuffer {
    /// Validates a C caller output buffer without reading or writing any bytes.
    pub(crate) fn new(ptr: *mut u8, len: usize) -> Result<Self, i32> {
        if len == 0 {
            Ok(Self {
                ptr: core::ptr::null_mut(),
                len: 0,
            })
        } else if ptr.is_null() || len > isize::MAX as usize {
            Err(DN_INVALID)
        } else {
            Ok(Self { ptr, len })
        }
    }

    pub(crate) const fn len(self) -> usize {
        self.len
    }

    /// Copies `src` into the caller's output buffer without forming `&mut [u8]` over uninit bytes.
    ///
    /// # Safety
    /// Whenever `src.len() > 0` and `src.len() <= self.len`, `self.ptr` must point to at least
    /// `src.len()` writable bytes disjoint from `src`.
    pub(crate) unsafe fn write_from(self, src: &[u8]) -> Result<usize, i32> {
        if src.len() > self.len {
            return Err(DN_TOO_SMALL);
        }
        if !src.is_empty() {
            // SAFETY: `0 < src.len() <= self.len` guarantees `self.ptr` is non-null; caller
            // guarantees `self.ptr` is valid for `src.len()` writable bytes disjoint from `src`.
            unsafe {
                core::ptr::copy_nonoverlapping(src.as_ptr(), self.ptr, src.len());
            }
        }
        Ok(src.len())
    }

    /// Zero-initializes the caller buffer and returns it as an initialized mutable byte slice.
    ///
    /// # Safety
    /// Whenever `self.len > 0`, `self.ptr` must point to `self.len` writable bytes that remain
    /// valid and unaliased for lifetime `'a`.
    #[cfg(feature = "device")]
    pub(crate) unsafe fn zero_and_as_mut_slice<'a>(self) -> &'a mut [u8] {
        if self.len == 0 {
            &mut []
        } else {
            // SAFETY: `self.len > 0` guarantees `self.ptr` is non-null and `self.len <= isize::MAX`;
            // caller guarantees `self.ptr` is valid for `self.len` writable bytes for `'a`.
            // Zero-filling initializes every byte before forming `&mut [u8]`.
            unsafe {
                core::ptr::write_bytes(self.ptr, 0, self.len);
                slice::from_raw_parts_mut(self.ptr, self.len)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_version_is_valid_non_empty_ascii_with_matching_length() {
        let ptr = dn_stack_version();
        assert!(!ptr.is_null());
        let len = dn_stack_version_len();
        assert!(len > 0);
        // SAFETY: `dn_stack_version()` returns a static NUL-terminated C string.
        let cstr = unsafe { CStr::from_ptr(ptr) };
        assert_eq!(cstr.count_bytes(), len);
        let text = cstr
            .to_str()
            .expect("DEVICENET_STACK_VERSION is valid UTF-8/ASCII");
        assert!(
            text.bytes().all(|b| b.is_ascii_graphic() || b == b' '),
            "unexpected non-printable character in `{text}`"
        );
        assert!(
            text.contains(env!("CARGO_PKG_VERSION")),
            "version `{text}` should contain crate version"
        );
    }

    #[cfg(any(feature = "host", feature = "device"))]
    #[test]
    fn rx_accepts_only_the_bytes_written_by_the_can_driver() {
        use core::mem::MaybeUninit;

        let mut frame = MaybeUninit::<DnCanFrame>::uninit();
        let pointer = frame.as_mut_ptr();
        // SAFETY: `pointer` points to stack-owned `MaybeUninit<DnCanFrame>` where we initialize
        // `id`, `len`, and `data[0..len]` before calling `DnCanFrame::read_from`.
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
