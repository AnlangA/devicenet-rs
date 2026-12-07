//! `#![no_std]` C99/C11/C++ ABI for statically allocated `DeviceNet` device, profile, and host
//! instances.
//!
//! This crate exposes a zero-heap, synchronous C ABI backed by `devicenet-core`,
//! `devicenet-device`, `cip-semiconductor-objects`, `devicenet-mfc`, `devicenet-emfc`, and
//! `devicenet-host`. Every C header under `include/` (`devicenet.h`, `devicenet_profiles.h`,
//! `devicenet_host.h`, `devicenet_cip.h`, `devicenet_semiconductor.h`, `devicenet_mfc.h`, and
//! `devicenet_emfc.h`) is auto-generated directly from this crate via `scripts/gen-headers.ps1`
//! (`cbindgen`) using fixed-width integer typedefs so ARM `-fshort-enums` targets match host
//! x86\_64 ABIs byte-for-byte.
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
//! - Hook tables are copied by value into device storage; caller `ctx` pointers and non-null
//!   function pointers must stay valid until replaced or `*_deinit`, and C callbacks must never
//!   unwind or `longjmp` across the FFI boundary.
//!
//! # Status Codes
//!
//! Every fallible FFI function returns [`DnStatus`] (`dn_status_t`, `int32_t`):
//!
//! - [`DN_OK`] (`0`): operation succeeded.
//! - Negative values (`-1..=-6`, `-16..=-18`, `-32..=-45`): FFI, host inventory, or protocol
//!   client errors.
//! - Positive values (`0x01..=0xFF`): standard CIP General Status codes (CIP Vol. 1 Appendix B)
//!   propagated from local object dispatch or device configuration calls.
//!
//! Application profile callbacks return [`DnCipStatus`] (`dn_cip_status_t`, `uint8_t`) directly:
//! `0x00` (`DN_CIP_STATUS_SUCCESS`) for success or any standard CIP General Status byte
//! (`0x01..=0xFF`).
//!
//! # Cargo Features
//!
//! - `device` (internal umbrella implied by any device/profile feature), `group2-only`, `poll`
//!   (default features: `group2-only`, `poll`), `ucmm`, `bit-strobe`, `multicast-poll`, `cos`,
//!   `cyclic`.
//! - `mfc`: Mass Flow Controller (`0x1A`) profile and hooks.
//! - `emfc`: Enhanced Mass Flow Controller (`0x27`) profile and hooks.
//! - `host`: `HostPing` inventory, standalone Group 2 / UCMM originator sessions, and multi-peer
//!   `Scanner`.
//! - [`dn_stack_version`] and [`dn_stack_version_len`] are always available regardless of feature
//!   selection.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

use core::ffi::{CStr, c_char};
#[cfg(any(feature = "device", feature = "host"))]
use core::slice;
#[cfg(any(feature = "device", feature = "host"))]
use devicenet_core::CanId;
use devicenet_core::{CanFrame, protocol::can_id};

/// C-ABI protocol enums and constants (`devicenet_{cip,semiconductor,mfc,emfc}.h`).
///
/// cbindgen:ignore
pub mod protocol_enums;

#[cfg(any(feature = "device", feature = "host"))]
mod slot;

#[cfg(feature = "device")]
mod device;
#[cfg(any(feature = "mfc", feature = "emfc"))]
pub use device::{
    DN_CAL_TARGET_INT, DN_CAL_TARGET_NONE, DN_CAL_TARGET_REAL, DN_OUTPUT_OVERRIDE,
    DN_OUTPUT_SETPOINT, DN_OUTPUT_VALVE, DN_PROFILE_CAP_ACTUATOR,
    DN_PROFILE_CAP_EXTENDED_EXCEPTION, DN_PROFILE_CAP_GAS_CALIBRATION, DN_PROFILE_CAP_REAL,
    DN_STANDARD_BOOL, DN_STANDARD_BYTES, DN_STANDARD_DINT, DN_STANDARD_EXCEPTION_DETAIL,
    DN_STANDARD_GAS_FULL_SCALE, DN_STANDARD_INT, DN_STANDARD_REAL, DN_STANDARD_TEXT,
    DN_STANDARD_UDINT, DN_STANDARD_UINT, DN_STANDARD_UNSET, DN_STANDARD_USINT, DnApplyIntOutputsFn,
    DnApplyRealOutputsFn, DnCalibrateSensorFn, DnExceptionDetail, DnFlowIntInputs,
    DnFlowRealInputs, DnGasCalibrationEntry, DnGasCalibrationVisitFn, DnGasFullScale,
    DnIntOutputUpdate, DnProfileCaps, DnReadStandardFn, DnRealOutputUpdate, DnSensorCalibration,
    DnStandardKey, DnStandardPayload, DnStandardValue, DnSupervisorCommandFn,
    DnSupervisorIoStateFn, DnSupervisorStateFn, DnVisitGasCalibrationsFn, DnWriteStandardFn,
};
#[cfg(feature = "device")]
pub use device::{
    DN_CAP_ALLOCATABLE, DN_CAP_DISABLED, DN_CAP_UNAVAILABLE, DN_DEVICE_STORAGE_BYTES,
    DN_DEVICE_STORAGE_WORDS, DN_EXPLICIT_CAPACITY, DN_IO_CAPACITY, DN_IO_DIR_INPUT,
    DN_IO_DIR_OUTPUT, DN_MAX_CUSTOM_CLASSES, DN_MAX_VENDOR_ASSEMBLIES,
    DN_MOD_FAULT_MAJOR_RECOVERABLE, DN_MOD_FAULT_MINOR_RECOVERABLE, DN_MOD_FAULT_UNRECOVERABLE,
    DN_MODE_DEFAULT, DN_MODE_GROUP2_ONLY, DN_MODE_UCMM, DN_NV_ERROR, DN_NV_NOT_FOUND, DN_NV_OK,
    DN_SWITCH_DEFAULT, DN_SWITCH_HARDWARE, DN_SWITCH_MISMATCH_BAUD, DN_SWITCH_MISMATCH_MAC,
    DN_SWITCH_SOFTWARE, DN_UCMM_ENABLE_8_8, DN_UCMM_ENABLE_8_16, DN_UCMM_ENABLE_16_8,
    DN_UCMM_ENABLE_16_16, DnAssemblyHooks, DnCustomDispatchFn, DnCustomObjectHooks, DnDeviceConfig,
    DnDeviceDiagnostics, DnDeviceHooks, DnDeviceMode, DnDeviceStorage, DnIdentityStatusFn,
    DnIndicatorStatus, DnNvClearAllFn, DnNvKey, DnNvLoadFn, DnNvSaveFn, DnNvStatus,
    DnPredefinedCapability, DnPredefinedConnection, DnReadVendorAssemblyFn, DnResetFn,
    DnSwitchConfig, DnSwitchMode, DnVendorAssemblySpec, DnWriteVendorAssemblyFn,
    dn_device_baud_rate, dn_device_boi, dn_device_bus_off, dn_device_deinit, dn_device_diagnostics,
    dn_device_dispatch, dn_device_indicator_status, dn_device_init, dn_device_mac_id,
    dn_device_network_state, dn_device_next_deadline, dn_device_notify_cos_dirty,
    dn_device_on_frame, dn_device_on_time, dn_device_pending_baud_rate, dn_device_pending_tx,
    dn_device_predefined_capability, dn_device_reset, dn_device_reset_diagnostics,
    dn_device_select_ack, dn_device_select_predefined, dn_device_set_assemblies,
    dn_device_set_cos_sample_period_ms, dn_device_set_custom_objects, dn_device_set_hooks,
    dn_device_set_product_name, dn_device_set_ucmm_body_formats,
    dn_device_take_retry_limit_reached, dn_device_tx_complete, dn_device_update_hardware_switches,
};
#[cfg(feature = "emfc")]
pub use device::{
    DN_PROFILE_CAP_EMFC_DEFAULT, DnEmfcHooks, DnEmfcIntInputs, DnEmfcRealInputs,
    DnReadEmfcIntInputsFn, DnReadEmfcRealInputsFn, dn_emfc_init,
};
#[cfg(feature = "mfc")]
pub use device::{
    DN_PROFILE_CAP_MFC_DEFAULT, DnMfcHooks, DnMfcIntInputs, DnMfcRealInputs, DnReadMfcIntInputsFn,
    DnReadMfcRealInputsFn, dn_mfc_init,
};

#[cfg(feature = "host")]
mod host;
#[cfg(feature = "host")]
pub use host::{
    DN_COMPETING_CONTROLLER, DN_FRAGMENT_REJECTED, DN_FRAGMENTED_RESPONSE, DN_GROUP2_ADMITTING,
    DN_GROUP2_ALLOCATING, DN_GROUP2_CLOSE_UNCONFIRMED, DN_GROUP2_CLOSED,
    DN_GROUP2_CONFIGURING_POLL, DN_GROUP2_OPEN_REJECTED, DN_GROUP2_READY, DN_GROUP2_STORAGE_BYTES,
    DN_GROUP2_STORAGE_WORDS, DN_GROUP2_UCMM_CAPABLE, DN_GROUP2_UNCERTAIN,
    DN_GROUP2_UNEXPECTED_RESPONSE, DN_HOST_CAPACITY, DN_HOST_DUPLICATE, DN_HOST_FULL,
    DN_HOST_NO_RESPONSE, DN_HOST_QUEUED, DN_HOST_SENDING, DN_HOST_STORAGE_BYTES,
    DN_HOST_STORAGE_WORDS, DN_HOST_UCMM_RESPONDED, DN_HOST_UNKNOWN, DN_HOST_WAITING,
    DN_IO_FLAG_ACKNOWLEDGED, DN_IO_FLAG_PRODUCE, DN_IO_STATE_ACTIVE, DN_IO_STATE_INPUT_TIMEOUT,
    DN_IO_STATE_RESPONSE_TIMEOUT, DN_IO_STATE_SUSPENDED, DN_LINK_LOST, DN_MALFORMED_RESPONSE,
    DN_PEER_ALLOCATING, DN_PEER_CONFIGURING, DN_PEER_DISCOVERING, DN_PEER_GROUP2_ONLINE,
    DN_PEER_OFFLINE, DN_PEER_RECOVERING, DN_PEER_REMOVING, DN_PEER_UCMM_ONLINE,
    DN_POLL_NOT_CONFIGURED, DN_REMOTE_ERROR, DN_SCANNER_ACK_BYTES, DN_SCANNER_CHANNELS,
    DN_SCANNER_EXPLICIT_BYTES, DN_SCANNER_IO_BYTES, DN_SCANNER_PEERS, DN_SCANNER_STORAGE_BYTES,
    DN_SCANNER_STORAGE_WORDS, DN_SCANNER_TOOLS, DN_SESSION_EXPLICIT_CAP, DN_SESSION_IO_CAP,
    DN_TIMEOUT, DN_TOO_LARGE, DN_UCMM_CLOSED, DN_UCMM_CLOSING, DN_UCMM_OPEN, DN_UCMM_OPENING,
    DN_UCMM_STORAGE_BYTES, DN_UCMM_STORAGE_WORDS, DN_UCMM_UNCERTAIN, DN_UNSUPPORTED_FORMAT,
    DnGroup2State, DnGroup2Storage, DnHostState, DnHostStorage, DnIoConfig, DnIoState, DnPeerState,
    DnScannerIdentity, DnScannerResult, DnScannerStorage, DnSessionResult, DnUcmmState,
    DnUcmmStorage, dn_group2_configure_poll, dn_group2_deinit, dn_group2_explicit, dn_group2_init,
    dn_group2_link_lost, dn_group2_next_deadline, dn_group2_on_frame, dn_group2_on_time,
    dn_group2_peek_result_len, dn_group2_pending_tx, dn_group2_poll, dn_group2_release,
    dn_group2_set_poll_sizes, dn_group2_state, dn_group2_take_result, dn_group2_tx_complete,
    dn_host_add, dn_host_deinit, dn_host_init, dn_host_next_deadline, dn_host_on_frame,
    dn_host_on_time, dn_host_pending_tx, dn_host_remove, dn_host_rescan, dn_host_set_link_online,
    dn_host_status, dn_host_tx_complete, dn_scanner_add, dn_scanner_bus_off,
    dn_scanner_configure_ack, dn_scanner_configure_io, dn_scanner_deinit, dn_scanner_explicit,
    dn_scanner_init, dn_scanner_io_status, dn_scanner_last_error, dn_scanner_link,
    dn_scanner_network_state, dn_scanner_next_deadline, dn_scanner_on_frame, dn_scanner_on_time,
    dn_scanner_peek_response_len, dn_scanner_pending_tx, dn_scanner_read_ack,
    dn_scanner_read_input, dn_scanner_remove, dn_scanner_reset_network,
    dn_scanner_set_bit_strobe_idle, dn_scanner_set_identity, dn_scanner_start_network,
    dn_scanner_status, dn_scanner_take_reset, dn_scanner_take_response, dn_scanner_tx_complete,
    dn_scanner_write_ack, dn_scanner_write_bit_strobe, dn_scanner_write_output, dn_ucmm_close,
    dn_ucmm_deinit, dn_ucmm_explicit, dn_ucmm_init, dn_ucmm_instance, dn_ucmm_link_lost,
    dn_ucmm_next_deadline, dn_ucmm_on_frame, dn_ucmm_on_time, dn_ucmm_peek_result_len,
    dn_ucmm_pending_tx, dn_ucmm_state, dn_ucmm_take_result, dn_ucmm_tx_complete,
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

/// Signed 32-bit FFI status code (`dn_status_t`).
///
/// `0` = [`DN_OK`], negative = FFI/host/protocol error, positive (`0x01..=0xFF`) = CIP General Status.
pub type DnStatus = i32;

/// `DeviceNet` network-access state code (`dn_net_state_t`, `DN_NET_*`).
pub type DnNetState = u8;

/// `DeviceNet` CAN bit-rate code (`dn_baud_rate_t`, `DN_BAUD_*`).
pub type DnBaudRate = u8;

/// CIP Identity Reset service type (`dn_reset_type_t`, `DN_CIP_RESET_*`).
pub type DnResetType = u8;

/// CIP General Status code (`dn_cip_status_t`, `DN_CIP_STATUS_*`; `0x00` = success).
pub type DnCipStatus = u8;

/// Monotonic CAN transmit generation token (`dn_tx_token_t`).
pub type DnTxToken = u32;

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
pub const DN_OK: DnStatus = 0;
/// No pending CAN frame, timer deadline, input image, or result is available (`-1`).
pub const DN_EMPTY: DnStatus = -1;
/// Invalid argument, null or misaligned pointer, bad size, or out-of-range value (`-2`).
pub const DN_INVALID: DnStatus = -2;
/// Storage lifecycle, network state, or API precondition was not satisfied (`-3`).
pub const DN_STATE: DnStatus = -3;
/// Instance is busy or a reentrant callback call was rejected; retry later (`-4`).
pub const DN_BUSY: DnStatus = -4;
/// Caller output buffer is too small; any pending result remains unconsumed (`-5`).
pub const DN_TOO_SMALL: DnStatus = -5;
/// Resource, connection, or I/O channel configuration conflict (`-6`).
pub const DN_CONFLICT: DnStatus = -6;

/// Network-access state: awaiting identity before duplicate-MAC detection (`0`).
pub const DN_NET_AWAITING_IDENTITY: DnNetState = 0;
/// Network-access state: duplicate-MAC detection in progress (`1`).
pub const DN_NET_CHECKING: DnNetState = 1;
/// Network-access state: admitted online (`2`).
pub const DN_NET_ONLINE: DnNetState = 2;
/// Network-access state: communication fault (duplicate MAC or bus-off hold, `3`).
pub const DN_NET_FAULT: DnNetState = 3;

/// CAN bus bit rate: `125 kbit/s` (`0`).
pub const DN_BAUD_125K: DnBaudRate = 0;
/// CAN bus bit rate: `250 kbit/s` (`1`).
pub const DN_BAUD_250K: DnBaudRate = 1;
/// CAN bus bit rate: `500 kbit/s` (`2`).
pub const DN_BAUD_500K: DnBaudRate = 2;

/// C11 explicit CIP service request descriptor (`dn_request_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnRequest {
    /// Target CIP Object Class ID (for example `0x01` Identity, `0x03` `DeviceNet`, `0x04` Assembly).
    pub class_id: u16,
    /// Target CIP Instance ID (`0` addresses class-level attributes and services).
    pub instance_id: u16,
    /// Target CIP Attribute ID; ignored when `has_attribute` is `0`.
    pub attribute_id: u16,
    /// CIP Service Code (for example `0x0E` `Get_Attribute_Single`, `0x10` `Set_Attribute_Single`).
    pub service: u8,
    /// Whether `attribute_id` is included in the CIP path (`0` = object/instance path, `1` = attribute path).
    pub has_attribute: u8,
}

/// Maximum classic CAN 2.0A payload length in bytes (`8`).
pub const DN_CAN_MAX_DLC: usize = 8;

const _: () = assert!(
    DN_CAN_MAX_DLC == can_id::MAX_DLC,
    "DN_CAN_MAX_DLC must match can_id::MAX_DLC"
);

/// C11 classic 11-bit CAN frame (`dn_can_frame_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnCanFrame {
    /// Standard 11-bit `DeviceNet` CAN identifier (`0x000..=0x7FF`).
    pub id: u16,
    /// Number of valid payload bytes in `data` (`0..=8`).
    pub len: u8,
    /// Classic CAN payload bytes; receivers need only initialize `data[..len]`.
    pub data: [u8; DN_CAN_MAX_DLC],
}

impl DnCanFrame {
    /// Reads a classic CAN frame from a caller-provided pointer without touching unused tail bytes.
    ///
    /// # Safety
    /// If non-null and aligned, `frame` must point to a readable `DnCanFrame` whose `id`, `len`,
    /// and `data[..len.min(8)]` fields are initialized for the duration of this call.
    #[cfg(any(feature = "device", feature = "host"))]
    unsafe fn read_from(frame: *const Self) -> Result<CanFrame, DnStatus> {
        if !valid(frame) {
            return Err(DN_INVALID);
        }
        // CAN adapters need only initialize data[0..len]. Avoid forming a
        // reference to the entire FFI frame when unused bytes are uninitialized.
        // SAFETY: `frame` is non-null and aligned; raw projection forms no reference.
        let len_ptr = unsafe { &raw const (*frame).len };
        // SAFETY: `len_ptr` points to initialized `len` by caller contract.
        let len = usize::from(unsafe { len_ptr.read() });
        if len > can_id::MAX_DLC {
            return Err(DN_INVALID);
        }
        // SAFETY: `frame` is non-null and aligned; raw projection forms no reference.
        let id_ptr = unsafe { &raw const (*frame).id };
        // SAFETY: `id_ptr` points to initialized `id` by caller contract.
        let raw_id = unsafe { id_ptr.read() };
        let Some(id) = CanId::new(raw_id) else {
            return Err(DN_INVALID);
        };
        // SAFETY: `frame` is non-null and aligned; raw projection forms no reference.
        let data_ptr = unsafe { &raw const (*frame).data }.cast::<u8>();
        // SAFETY: `len <= MAX_DLC` and `data[..len]` is initialized within the valid `DnCanFrame`.
        let data = unsafe { slice::from_raw_parts(data_ptr, len) };
        CanFrame::new(id, data).map_err(|_err| DN_INVALID)
    }
}

impl From<&CanFrame> for DnCanFrame {
    fn from(frame: &CanFrame) -> Self {
        const {
            assert!(
                can_id::MAX_DLC <= u8::MAX as usize,
                "CAN MAX_DLC must fit in u8"
            );
        }
        let mut data = [0u8; can_id::MAX_DLC];
        let payload = frame.data();
        if let Some(dst) = data.get_mut(..payload.len()) {
            dst.copy_from_slice(payload);
        }
        Self {
            id: frame.id().raw(),
            len: u8::try_from(payload.len()).unwrap_or(0),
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
pub(crate) unsafe fn read_input_slice<'a>(p: *const u8, len: usize) -> Result<&'a [u8], DnStatus> {
    if len == 0 {
        Ok(&[])
    } else if p.is_null() || isize::try_from(len).is_err() {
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
    pub(crate) fn new(ptr: *mut u8, len: usize) -> Result<Self, DnStatus> {
        if len == 0 {
            Ok(Self {
                ptr: core::ptr::null_mut(),
                len: 0,
            })
        } else if ptr.is_null() || isize::try_from(len).is_err() {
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
    pub(crate) unsafe fn write_from(self, src: &[u8]) -> Result<usize, DnStatus> {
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

    /// Zero-initializes up to `max_bytes` of the caller buffer and returns that initialized prefix.
    ///
    /// # Safety
    /// Whenever `self.len > 0`, `self.ptr` must point to `self.len` writable bytes that remain
    /// valid and unaliased for lifetime `'a`.
    #[cfg(feature = "device")]
    pub(crate) unsafe fn zero_prefix_as_mut_slice<'a>(self, max_bytes: usize) -> &'a mut [u8] {
        let len = self.len.min(max_bytes);
        if len == 0 {
            &mut []
        } else {
            // SAFETY: `len <= self.len <= isize::MAX` and `self.ptr` is non-null, writable, and
            // unaliased for `'a` by caller contract.
            unsafe {
                core::ptr::write_bytes(self.ptr, 0, len);
            }
            // SAFETY: The first `len` bytes were just zero-initialized and remain valid for `'a`.
            unsafe { slice::from_raw_parts_mut(self.ptr, len) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_version_is_valid_non_empty_ascii_with_matching_length() {
        let ptr = dn_stack_version();
        assert!(!ptr.is_null(), "version pointer must not be null");
        let len = dn_stack_version_len();
        assert!(len > 0, "version string must be non-empty");
        // SAFETY: `dn_stack_version()` returns a static NUL-terminated C string.
        let cstr = unsafe { CStr::from_ptr(ptr) };
        assert_eq!(cstr.count_bytes(), len, "version length must match CStr");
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
        let ptr = frame.as_mut_ptr();
        // SAFETY: `ptr` points to a valid stack-owned `MaybeUninit<DnCanFrame>`.
        let id_ptr = unsafe { &raw mut (*ptr).id };
        // SAFETY: `ptr` points to a valid stack-owned `MaybeUninit<DnCanFrame>`.
        let len_ptr = unsafe { &raw mut (*ptr).len };
        // SAFETY: `ptr` points to a valid stack-owned `MaybeUninit<DnCanFrame>`.
        let data0_ptr = unsafe { &raw mut (*ptr).data }.cast::<u8>();

        // SAFETY: `id_ptr` points to the `id` field inside stack-owned `MaybeUninit<DnCanFrame>`.
        unsafe { id_ptr.write(0x413) };
        // SAFETY: `len_ptr` points to the `len` field inside stack-owned `MaybeUninit<DnCanFrame>`.
        unsafe { len_ptr.write(1) };
        // SAFETY: `data0_ptr` points to `data[0]` inside stack-owned `MaybeUninit<DnCanFrame>`.
        unsafe { data0_ptr.write(0x55) };
        // SAFETY: `id`, `len`, and `data[0..1]` are initialized; tail bytes stay uninitialized.
        let valid = unsafe { DnCanFrame::read_from(ptr) };
        assert_eq!(
            valid.expect("valid 1-byte frame must decode").data(),
            &[0x55],
            "decoded 1-byte payload must match"
        );

        // SAFETY: `len_ptr` is valid for writes.
        unsafe { len_ptr.write(9) };
        // SAFETY: `id` and `len` are initialized; `read_from` rejects DLC > 8 before reading `data`.
        let bad_dlc = unsafe { DnCanFrame::read_from(ptr) };
        assert_eq!(bad_dlc, Err(DN_INVALID), "DLC > 8 must return DN_INVALID");

        // SAFETY: `len_ptr` is valid for writes.
        unsafe { len_ptr.write(1) };
        // SAFETY: `id_ptr` is valid for writes.
        unsafe { id_ptr.write(0x800) };
        // SAFETY: `id`, `len`, and `data[0..1]` are initialized.
        let bad_id = unsafe { DnCanFrame::read_from(ptr) };
        assert_eq!(
            bad_id,
            Err(DN_INVALID),
            "CAN ID > 0x7FF must return DN_INVALID"
        );
    }
}
