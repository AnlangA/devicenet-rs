//! `#![no_std]` C99/C11/C++17 ABI for statically allocated `DeviceNet` devices, profiles, and hosts.
//!
//! This crate exposes a zero-heap, synchronous C ABI backed by `devicenet-core`,
//! `devicenet-device`, `cip-semiconductor-objects`, `devicenet-mfc`, `devicenet-emfc`, and
//! `devicenet-host`. All seven public C headers under `include/` are auto-generated directly from
//! this crate via `scripts/gen-headers.ps1`. Protocol fields use fixed-width integer
//! types, so `-fshort-enums` does not change their representation. Pointer size,
//! `size_t`, alignment and padding follow the target ABI. Compile the headers and
//! the library for the same target and enable matching features.
//!
//! # Calling the ABI from Rust
//!
//! Opaque handles are caller-owned bytes. Use `MaybeUninit::zeroed()` before
//! the first call, keep one stable pointer until deinitialization and never
//! interpret the handle as an initialized array of words. The slot guard
//! detects synchronous reentry. It provides no synchronization between threads
//! or interrupt handlers. Callback arguments are borrowed for one call only.
//!
//! ## Read the local Identity object (feature `device`)
//!
//! The local dispatch API is usable before network admission. Here the
//! returned two-byte value is the vendor ID in CIP little-endian order.
//!
//! ```
//! # #[cfg(feature = "device")]
//! # {
//! use core::{mem::MaybeUninit, ptr};
//! use devicenet_ffi::{
//!     DN_DEVICE_STORAGE_BYTES, DN_OK, DnDeviceConfig, DnDeviceStorage, DnRequest,
//!     dn_device_init, dn_device_dispatch, dn_device_deinit,
//! };
//!
//! let mut storage = MaybeUninit::<DnDeviceStorage>::zeroed();
//! let device = storage.as_mut_ptr();
//! let config = DnDeviceConfig {
//!     vendor_id: 0x1234, product_code: 1, serial_number: 7, major_revision: 1, minor_revision: 1,
//!     mac_id: 2, ..DnDeviceConfig::default()
//! };
//! let request = DnRequest {
//!     class_id: 1, instance_id: 1, attribute_id: 1,
//!     service: 0x0e, has_attribute: 1,
//! };
//! let mut out = [0_u8; 2];
//! let mut written = 0;
//! // SAFETY: Storage stays at a fixed address, all accesses are serialized,
//! // and request, output and byte count are disjoint. No driver TX is in flight.
//! unsafe {
//!     assert_eq!(dn_device_init(device, DN_DEVICE_STORAGE_BYTES,
//!         &raw const config, 0x0c, ptr::null()), DN_OK);
//!     assert_eq!(dn_device_dispatch(device, &raw const request, ptr::null(), 0,
//!         out.as_mut_ptr(), out.len(), &raw mut written), DN_OK);
//!     assert_eq!(written, 2);
//!     assert_eq!(u16::from_le_bytes(out), config.vendor_id);
//!     assert_eq!(dn_device_deinit(device), DN_OK);
//! }
//! # }
//! ```
//!
//! ## Complete a Node Ping transmission (feature `host`)
//!
//! Simulate a successful driver transmission for a Node Ping from MAC 7 to MAC 42.
//!
//! ```
//! # #[cfg(feature = "host")]
//! # {
//! use core::mem::MaybeUninit;
//! use devicenet_ffi::{
//!     DN_HOST_STORAGE_BYTES, DN_HOST_WAITING, DN_OK, DnCanFrame, DnHostStorage,
//!     dn_host_add, dn_host_deinit, dn_host_init, dn_host_pending_tx,
//!     dn_host_set_link_online, dn_host_status, dn_host_tx_complete,
//! };
//!
//! let mut storage = MaybeUninit::<DnHostStorage>::zeroed();
//! let host = storage.as_mut_ptr();
//! let mut frame = DnCanFrame::default();
//! let (mut token, mut state) = (0, 0);
//! // SAFETY: The zeroed storage stays put, calls are serialized, and the
//! // outputs are disjoint. The simulated driver retires its token before deinit.
//! unsafe {
//!     assert_eq!(dn_host_init(host, DN_HOST_STORAGE_BYTES, 7), DN_OK);
//!     assert_eq!(dn_host_add(host, 42), DN_OK);
//!     assert_eq!(dn_host_set_link_online(host, 1), DN_OK);
//!     assert_eq!(dn_host_pending_tx(host, &raw mut frame, &raw mut token), DN_OK);
//!     assert_eq!(dn_host_tx_complete(host, token, 1), DN_OK);
//!     assert_eq!(dn_host_status(host, 42, &raw mut state), DN_OK);
//!     assert_eq!(state, DN_HOST_WAITING);
//!     assert_eq!(dn_host_deinit(host), DN_OK);
//! }
//! # }
//! ```
//!
//! # Generated Header Set (`scripts/gen-headers.ps1`)
//!
//! - `include/devicenet.h`: core types (`dn_can_frame_t`, `dn_request_t`, `dn_status_t`,
//!   `dn_cip_status_t`, `dn_tx_token_t`, `dn_net_state_t`, `dn_indicator_status_t`,
//!   `dn_device_diagnostics_t`, `dn_baud_rate_t`, `dn_reset_type_t`, `dn_switch_config_t`,
//!   `dn_device_config_t`, `dn_device_hooks_t`, `dn_nv_key_t`), compile-time stack version query
//!   ([`dn_stack_version`] / [`dn_stack_version_len`], overridable via `DEVICENET_STACK_VERSION`),
//!   unified device lifecycle (`DN_DEVICE_STORAGE_BYTES = 4096`, `DN_DEVICE_STORAGE_WORDS = 512`,
//!   8-byte aligned), unified custom extensions (`dn_device_set_custom_classes`,
//!   `dn_device_set_custom_attributes`, `dn_device_set_assemblies`), diagnostics
//!   (`dn_device_diagnostics`, `dn_device_reset_diagnostics`), BOI/switch/status queries, and
//!   token-tagged CAN TX (`dn_device_pending_tx` / `dn_device_tx_complete`). Automatically
//!   includes `devicenet_cip.h`, plus `devicenet_profiles.h` when `DN_ENABLE_MFC` or
//!   `DN_ENABLE_EMFC` is defined, and `devicenet_host.h` when `DN_ENABLE_HOST` is defined.
//! - `include/devicenet_profiles.h`: MFC (`0x1A`) and EMFC (`0x27`) application hook tables
//!   (`dn_mfc_hooks_t`, `dn_emfc_hooks_t`, `dn_profile_caps_t`), compact 68-byte tagged union
//!   `dn_standard_value_t`, arbitrary-slot S-Gas Calibration visitor (`visit_gas_calibrations` /
//!   `dn_gas_calibration_entry_t`), and S-Analog Sensor calibration (`dn_sensor_calibration_t`,
//!   services `0x4B`/`0x4C`). Both profiles are fully isolated and may be compiled together via
//!   `-DDN_ENABLE_MFC -DDN_ENABLE_EMFC`. Automatically includes `devicenet_semiconductor.h` and
//!   `devicenet_mfc.h` / `devicenet_emfc.h`.
//! - `include/devicenet_host.h`: `HostPing` (`dn_host_*`, `DN_HOST_CAPACITY = 8`,
//!   `DN_HOST_STORAGE_BYTES = 512`), standalone Group 2 Only client (`dn_group2_*`,
//!   `DN_GROUP2_STORAGE_BYTES = 1024`), standalone UCMM client (`dn_ucmm_*`,
//!   `DN_UCMM_STORAGE_BYTES = 512`) sharing `dn_session_result_t`, and multi-peer scheduled
//!   `Scanner` + Group 2 Proxy (`dn_scanner_*`, `DN_SCANNER_STORAGE_BYTES = 10240`).
//! - Standalone protocol enum headers (derived from [`protocol_enums`]):
//!   - `include/devicenet_cip.h`: CIP Vol. 1 & `DeviceNet` Vol. 3 class IDs, instances, services,
//!     general/additional statuses, data types, allocation flags, reset types, BOI, and built-in
//!     object (`0x01..=0x05`, `0x2B`) attributes.
//!   - `include/devicenet_semiconductor.h`: CIP Vol. 1 §5A-35..§5A-39 S-series (`0x30..=0x34`)
//!     classes, services, attributes, status/exception bitmasks, actuator overrides, and unit groups.
//!   - `include/devicenet_mfc.h`: MFC (`0x1A`, CIP Vol. 1 §6-29) device type, instances, assembly
//!     IDs/sizes, and device exception bits.
//!   - `include/devicenet_emfc.h`: EMFC (`0x27`, CIP Vol. 1 §6-39) device type, 3 sensor
//!     instances, assembly IDs/sizes, exception bitmasks, and reserved-bit masks.
//!
//! # Lifecycle and Memory Contract
//!
//! 1. **Static zero-initialization, fixed address, and reentrancy guard**: Every opaque handle
//!    (`dn_device_storage_t`, `dn_host_storage_t`, `dn_group2_storage_t`, `dn_ucmm_storage_t`,
//!    `dn_scanner_storage_t`) is 8-byte aligned (`uint64_t words[...]`) and guarded by an internal
//!    state machine. Zero-initialize with `DN_STORAGE_INIT` before first use, pass
//!    `sizeof(*storage)` to `*_init`, keep the buffer at a fixed address while live, serialize all
//!    calls (including ISRs), and retire in-flight CAN TX completions before `*_deinit`. Reentrant
//!    calls from synchronous C callbacks return [`DN_BUSY`]; cross-handle pointer mismatches return
//!    [`DN_STATE`].
//! 2. **Hook tables copied by value**: `dn_device_init`, `dn_mfc_init`, `dn_emfc_init`,
//!    `dn_device_set_hooks`, `dn_device_set_custom_classes`, `dn_device_set_custom_attributes`,
//!    and `dn_device_set_assemblies` copy hook structs and descriptor arrays by value into device
//!    storage. Callers must keep `ctx` and non-null function pointers valid until replaced or
//!    `dn_device_deinit` completes, and callbacks must never unwind or `longjmp`.
//! 3. **Pre-`Online` configuration**:
//!    - `dn_device_hooks_t` may be passed at `init` or via `dn_device_set_hooks` before `Online`.
//!      `nv_load` and `nv_save` must be paired and can be bound only once (before `Online`/`Fault`
//!      and before any `0x03/1/3` access). Product name updates use `dn_device_set_product_name`
//!      (UTF-8 encoding of 1 to 32 Latin-1 characters, at most 64 bytes)
//!      without disturbing installed hooks.
//!    - `dn_device_select_predefined`, `dn_device_select_ack`, and `dn_device_set_ucmm_body_formats`
//!      are permitted only while the affected connection is closed/unallocated; predefined
//!      connection calls use `DN_DN_ALLOC_*` bitmask constants.
//! 4. **Unified C extensions (`custom-objects` feature, before `Online`)**:
//!    - **Custom CIP Classes** (`dn_device_set_custom_classes`, up to `DN_MAX_CUSTOM_CLASSES = 8`):
//!      registers distinct vendor class IDs (`0x64..=0xC7`, `0x300..=0x4FF`) on generic, MFC,
//!      or EMFC devices. They are advertised in
//!      Message Router `0x02/1/1` `Object_list` and dispatched to `dn_custom_dispatch_fn`
//!      (including inside `Multiple_Service_Packet` `0x0A` sub-requests).
//!    - **Custom CIP Attributes** (`dn_device_set_custom_attributes`, up to
//!      `DN_MAX_CUSTOM_ATTRS = 16`): registers attributes in the vendor ranges
//!      (`0x64..=0xC7`, `0x300..=0x4FF`, `0x900..=0xCFF`) on existing
//!      built-in (`0x01..=0x05`, `0x2B`) or profile (`0x30..=0x34`) classes. `instance_id == 0`
//!      matches any existing non-zero instance; overlapping wildcard/specific rules, duplicates,
//!      `class_id == 0`, non-vendor attribute IDs, invalid `access`, or missing `write_attr` for RW entries
//!      are rejected with [`DN_INVALID`]. Read-only entries (`DN_ATTR_ACCESS_RO`) automatically
//!      return CIP `0x0E` (`AttributeNotSettable`) without invoking C.
//!    - **Unified Custom / Generic Assemblies** (`dn_device_set_assemblies`, up to
//!      `DN_MAX_CUSTOM_ASSEMBLIES = 8`): registers I/O Assemblies (`0x04`) identically across
//!      generic slaves (`1..=209` or `240..=65535`) and MFC/EMFC devices (vendor range
//!      `100..=199`, automatically wired into `FlowControllerProfile`).
//! 5. **COS sampling, Reset, BOI, and diagnostics**:
//!    - `cos_sample_period_ms == 0` selects notify-only COS (`dn_device_notify_cos_dirty`);
//!      `> 0` selects periodic millisecond sampling.
//!    - `dn_device_reset` and wire `Reset (0x05)` forward `DN_CIP_RESET_POWER_CYCLE (0)` and
//!      `DN_CIP_RESET_RESTORE_OUT_OF_BOX (1)` to `on_reset` (Type `1` also calls `nv_clear_all`).
//!    - `dn_device_boi` reads the active Bus-Off Interrupt behavior directly without latching BOI
//!      access state.
//!    - When the `diagnostics` feature is enabled, `dn_device_diagnostics` reads a 40-byte
//!      saturating `uint32_t` snapshot (`dn_device_diagnostics_t`, preserved across `Reset`),
//!      independently cleared by `dn_device_reset_diagnostics`.
//!    - When `multiple-service-packet` is enabled, Message Router `0x02/1` supports
//!      `DN_CIP_SVC_MULTIPLE_SERVICE_PACKET (0x0A)` (embedded failure returns `0x1E`).
//!
//! # Status Codes
//!
//! Every fallible FFI function returns [`DnStatus`] (`dn_status_t`, `int32_t`):
//!
//! - [`DN_OK`] (`0`): operation succeeded.
//! - General FFI errors (`-6..=-1`): [`DN_EMPTY`], [`DN_INVALID`], [`DN_STATE`], [`DN_BUSY`],
//!   [`DN_TOO_SMALL`], [`DN_CONFLICT`].
//! - Host / Scanner inventory errors (`-18..=-16`): `DN_HOST_DUPLICATE`, `DN_HOST_FULL`,
//!   `DN_HOST_UNKNOWN`.
//! - Client / Session / Scanner protocol errors (`-46..=-32`): `DN_COMPETING_CONTROLLER` through
//!   `DN_WATCHDOG_CONFLICT`.
//! - Positive values (`0x01..=0xFF`): standard CIP General Status codes (CIP Vol. 1 Appendix B).
//!
//! Profile callbacks return [`DnCipStatus`] (`uint8_t`). Return `0` for success
//! or a supported CIP General Status for failure. The profile bridge maps
//! unmapped codes to `VendorSpecificError` (`0x1F`). Custom class dispatch
//! preserves raw status bytes. NV callbacks use the separate `DN_NV_*` values.
//! Check the status before inspecting output parameters. A zero-length
//! successful response is distinct from [`DN_EMPTY`].
//!
//! # Cargo Features and Link-Time Trimming
//!
//! Default Cargo features are intentionally lean (`default = ["group2-only", "poll"]`). Enable
//! only what the target firmware requires so disabled protocol engines and state are omitted at
//! compile time. In the generated C headers (`include/devicenet.h`), `DN_ENABLE_DEVICE`,
//! `DN_ENABLE_CUSTOM_OBJECTS`, and `DN_ENABLE_DIAGNOSTICS` default to `1` (opt-out via
//! `-DDN_HOST_ONLY`, `-DDN_DISABLE_CUSTOM_OBJECTS`, `-DDN_DISABLE_DIAGNOSTICS`) for companion
//! firmware compatibility, whereas `DN_ENABLE_MFC`, `DN_ENABLE_EMFC`, and `DN_ENABLE_HOST` are
//! opt-in:
//!
//! - Transport & I/O: `group2-only`, `poll`, `ucmm`, `bit-strobe`, `multicast-poll`, `cos`,
//!   `cyclic`.
//! - Extensions & services: `custom-objects` (custom classes, custom attributes, custom/generic
//!   assemblies), `multiple-service-packet` (`0x0A` batch service), `diagnostics` (40-byte
//!   saturating counters).
//! - Profiles: `mfc` (`0x1A`), `emfc` (`0x27`).
//! - Originator / Master: `host` (`HostPing`, Group 2 / UCMM clients, `Scanner`; use with
//!   `-DDN_HOST_ONLY` for host-only builds).
//! - [`dn_stack_version`] and [`dn_stack_version_len`] are always exported.
//!
//! Build static libraries with `--crate-type staticlib -- --cfg devicenet_staticlib` (for example,
//! `cargo rustc --locked -p devicenet-ffi --release --no-default-features --features
//! "group2-only,poll,emfc,custom-objects,multiple-service-packet,diagnostics" --target
//! thumbv7em-none-eabihf --crate-type staticlib -- --cfg devicenet_staticlib`). Verify header
//! parity and cross-target trimming with `pwsh -File scripts/gen-headers.ps1 -Check` and
//! `pwsh -File scripts/test-ffi.ps1 -CortexM0`.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

use core::ffi::{CStr, c_char};
#[cfg(any(feature = "device", feature = "host"))]
use core::slice;
use devicenet_core::{CanFrame, protocol::can_id};
#[cfg(any(feature = "device", feature = "host"))]
use devicenet_core::{CanId, ObjectPath, Request, protocol::service};

/// C-ABI protocol enums and constants (`devicenet_{cip,semiconductor,mfc,emfc}.h`).
///
/// cbindgen:ignore
pub mod protocol_enums;

#[cfg(any(feature = "device", feature = "host"))]
mod slot;

#[cfg(feature = "device")]
mod device;
#[cfg(feature = "custom-objects")]
pub use device::{
    DN_ATTR_ACCESS_RO, DN_ATTR_ACCESS_RW, DN_CUSTOM_ATTR_MIN_ID, DN_IO_DIR_INPUT, DN_IO_DIR_OUTPUT,
    DN_MAX_CUSTOM_ASSEMBLIES, DN_MAX_CUSTOM_ATTRS, DN_MAX_CUSTOM_CLASSES, DnAssemblyHooks,
    DnAssemblySpec, DnAttrAccess, DnCustomAttrHooks, DnCustomAttrSpec, DnCustomClassHooks,
    DnCustomDispatchFn, DnReadAssemblyFn, DnReadCustomAttrFn, DnWriteAssemblyFn,
    DnWriteCustomAttrFn, dn_device_set_assemblies, dn_device_set_custom_attributes,
    dn_device_set_custom_classes,
};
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
    DN_DEVICE_STORAGE_WORDS, DN_EXPLICIT_CAPACITY, DN_IO_CAPACITY, DN_MOD_FAULT_MAJOR_RECOVERABLE,
    DN_MOD_FAULT_MINOR_RECOVERABLE, DN_MOD_FAULT_UNRECOVERABLE, DN_MODE_DEFAULT,
    DN_MODE_GROUP2_ONLY, DN_MODE_UCMM, DN_NV_ERROR, DN_NV_NOT_FOUND, DN_NV_OK, DN_SWITCH_DEFAULT,
    DN_SWITCH_HARDWARE, DN_SWITCH_MISMATCH_BAUD, DN_SWITCH_MISMATCH_MAC, DN_SWITCH_SOFTWARE,
    DN_UCMM_ENABLE_8_8, DN_UCMM_ENABLE_8_16, DN_UCMM_ENABLE_16_8, DN_UCMM_ENABLE_16_16,
    DnDeviceConfig, DnDeviceHooks, DnDeviceMode, DnDeviceStorage, DnIdentityStatusFn,
    DnIndicatorStatus, DnNvClearAllFn, DnNvKey, DnNvLoadFn, DnNvSaveFn, DnNvStatus,
    DnPredefinedCapability, DnPredefinedConnection, DnResetFn, DnSwitchConfig, DnSwitchMode,
    dn_device_baud_rate, dn_device_boi, dn_device_bus_off, dn_device_deinit, dn_device_dispatch,
    dn_device_indicator_status, dn_device_init, dn_device_mac_id, dn_device_network_state,
    dn_device_next_deadline, dn_device_notify_cos_dirty, dn_device_on_frame, dn_device_on_time,
    dn_device_pending_baud_rate, dn_device_pending_tx, dn_device_predefined_capability,
    dn_device_reset, dn_device_select_ack, dn_device_select_predefined,
    dn_device_set_cos_sample_period_ms, dn_device_set_hooks, dn_device_set_product_name,
    dn_device_set_ucmm_body_formats, dn_device_take_retry_limit_reached, dn_device_take_timeout,
    dn_device_tx_complete, dn_device_update_hardware_switches,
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
#[cfg(feature = "diagnostics")]
pub use device::{DnDeviceDiagnostics, dn_device_diagnostics, dn_device_reset_diagnostics};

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
    DN_WATCHDOG_CONFLICT, DnGroup2State, DnGroup2Storage, DnHostState, DnHostStorage, DnIoConfig,
    DnIoState, DnPeerState, DnScannerIdentity, DnScannerResult, DnScannerStorage, DnSessionResult,
    DnUcmmState, DnUcmmStorage, dn_group2_configure_poll, dn_group2_deinit, dn_group2_explicit,
    dn_group2_init, dn_group2_link_lost, dn_group2_next_deadline, dn_group2_on_frame,
    dn_group2_on_time, dn_group2_peek_result_len, dn_group2_pending_tx, dn_group2_poll,
    dn_group2_release, dn_group2_set_poll_sizes, dn_group2_state, dn_group2_take_result,
    dn_group2_tx_complete, dn_host_add, dn_host_deinit, dn_host_init, dn_host_next_deadline,
    dn_host_on_frame, dn_host_on_time, dn_host_pending_tx, dn_host_remove, dn_host_rescan,
    dn_host_set_link_online, dn_host_status, dn_host_tx_complete, dn_scanner_add,
    dn_scanner_bus_off, dn_scanner_configure_ack, dn_scanner_configure_io, dn_scanner_deinit,
    dn_scanner_epr_ms, dn_scanner_explicit, dn_scanner_init, dn_scanner_io_status,
    dn_scanner_last_error, dn_scanner_link, dn_scanner_network_state, dn_scanner_next_deadline,
    dn_scanner_on_frame, dn_scanner_on_time, dn_scanner_peek_response_len, dn_scanner_pending_tx,
    dn_scanner_read_ack, dn_scanner_read_input, dn_scanner_remove, dn_scanner_reset_network,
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
    /// CIP request service code (`0x00..=0x7F`). The response bit must be clear.
    pub service: u8,
    /// Whether `attribute_id` is included in the CIP path (`0` = object/instance path, `1` = attribute path).
    pub has_attribute: u8,
}

#[cfg(any(feature = "device", feature = "host"))]
impl DnRequest {
    /// Decodes the common C request descriptor before touching any live handle.
    ///
    /// # Safety
    /// If non-null and aligned, `req` must be readable and initialized. When
    /// `len > 0`, `data` must be readable and unmodified for lifetime `'a`.
    unsafe fn read_from<'a>(
        req: *const Self,
        data: *const u8,
        len: usize,
    ) -> Result<Request<'a>, DnStatus> {
        if !valid(req) {
            return Err(DN_INVALID);
        }
        // SAFETY: The caller supplies an initialized, aligned descriptor.
        let req = unsafe { req.read() };
        // Vol. 3 Table 2-7.3. Never route a response as a local vendor request.
        if req.service & service::REPLY_BIT != 0 {
            return Err(DN_INVALID);
        }
        let attribute = match req.has_attribute {
            0 => None,
            1 => Some(req.attribute_id),
            _ => return Err(DN_INVALID),
        };
        // SAFETY: The payload is readable for 'a under the caller's contract.
        let data = unsafe { read_input_slice(data, len)? };
        Ok(Request::new(
            req.service,
            ObjectPath {
                class: req.class_id,
                instance: req.instance_id,
                attribute,
            },
            data,
        ))
    }
}

// Each ISO-8859-1 character uses at most two bytes in the C caller's UTF-8 input.
#[cfg(any(feature = "device", feature = "host"))]
const MAX_NAME_UTF8_BYTES: usize =
    2 * devicenet_core::protocol::identity_status::MAX_PRODUCT_NAME_LEN;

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

    #[cfg(feature = "host")]
    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    /// Copies `src` into the caller's output buffer without forming `&mut [u8]` over uninit bytes.
    ///
    /// # Safety
    /// Whenever `src.len() > 0` and `src.len() <= self.len`, `self.ptr` must point to at least
    /// `src.len()` writable bytes disjoint from `src`.
    #[cfg(feature = "host")]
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

    /// Initializes only the pending result's exact payload before direct copying.
    /// An empty slice lets the client report its own short-buffer error without
    /// modifying the destination or consuming the result.
    ///
    /// # Safety
    /// Same writable and exclusive access requirements as [`Self::zero_prefix_as_mut_slice`].
    #[cfg(feature = "host")]
    unsafe fn response_prefix<'a>(self, required: Option<usize>) -> &'a mut [u8] {
        let len = required.filter(|&n| n <= self.len).unwrap_or(0);
        // SAFETY: The initialized prefix fits within the exclusive caller buffer.
        unsafe { self.zero_prefix_as_mut_slice(len) }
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
