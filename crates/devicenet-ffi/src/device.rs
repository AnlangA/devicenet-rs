//! Device lifecycle, hooks, and caller-owned static storage for the C11 ABI.

use crate::{
    DN_BUSY, DN_EMPTY, DN_INVALID, DN_NET_AWAITING_IDENTITY, DN_NET_CHECKING, DN_NET_FAULT,
    DN_NET_ONLINE, DN_OK, DN_STATE, DnBaudRate, DnCanFrame, DnNetState, DnRequest, DnResetType,
    DnStatus, OutputBuffer, slot::FfiSlot, valid,
};
use core::{ffi::c_void, fmt, mem, num::NonZeroU8, ptr, slice, str};
use devicenet_core::protocol::IdentityStatus;
use devicenet_core::{
    BaudRate, CipError, Identity, IoAssemblyPair, MacId, NetworkState, PredefinedConnection,
    ResetKind, UcmmBodyFormats,
};
use devicenet_device::{
    BaudSwitchMode, Device, DeviceConfig, DeviceMode, MacSwitchMode, ModuleFaults,
    PredefinedCapability, SwitchConfig, SwitchMismatches,
};

mod capabilities;
mod dictionary;
use dictionary::{FfiDictionary, ProfileDictionary};
#[cfg(feature = "custom-objects")]
mod custom;
#[cfg(feature = "emfc")]
mod emfc;
#[cfg(feature = "mfc")]
mod mfc;
mod persistent;
#[cfg(any(feature = "mfc", feature = "emfc"))]
mod profiles;
mod transmit;

pub use capabilities::dn_device_predefined_capability;
#[cfg(feature = "custom-objects")]
pub use custom::{
    DN_ATTR_ACCESS_RO, DN_ATTR_ACCESS_RW, DN_CUSTOM_ATTR_MIN_ID, DN_IO_DIR_INPUT, DN_IO_DIR_OUTPUT,
    DN_MAX_CUSTOM_ASSEMBLIES, DN_MAX_CUSTOM_ATTRS, DN_MAX_CUSTOM_CLASSES, DnAssemblyHooks,
    DnAssemblySpec, DnAttrAccess, DnCustomAttrHooks, DnCustomAttrSpec, DnCustomClassHooks,
    DnCustomDispatchFn, DnReadAssemblyFn, DnReadCustomAttrFn, DnWriteAssemblyFn,
    DnWriteCustomAttrFn, dn_device_set_assemblies, dn_device_set_custom_attributes,
    dn_device_set_custom_classes,
};
#[cfg(feature = "emfc")]
pub use emfc::{
    DN_PROFILE_CAP_EMFC_DEFAULT, DnEmfcHooks, DnEmfcIntInputs, DnEmfcRealInputs,
    DnReadEmfcIntInputsFn, DnReadEmfcRealInputsFn, dn_emfc_init,
};
#[cfg(feature = "mfc")]
pub use mfc::{
    DN_PROFILE_CAP_MFC_DEFAULT, DnMfcHooks, DnMfcIntInputs, DnMfcRealInputs, DnReadMfcIntInputsFn,
    DnReadMfcRealInputsFn, dn_mfc_init,
};
pub use persistent::{
    DN_NV_ERROR, DN_NV_NOT_FOUND, DN_NV_OK, DnNvClearAllFn, DnNvKey, DnNvLoadFn, DnNvSaveFn,
    DnNvStatus,
};
#[cfg(any(feature = "mfc", feature = "emfc"))]
pub use profiles::{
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
pub use transmit::{dn_device_pending_tx, dn_device_tx_complete};

const LIVE: u32 = 0x444e_0001;
/// Explicit messaging buffer capacity per device instance in bytes (`64`).
pub const DN_EXPLICIT_CAPACITY: usize = 64;
/// Maximum I/O assembly image capacity per device instance in bytes (`255`).
pub const DN_IO_CAPACITY: usize = 255;
/// Caller-allocated opaque storage size for one device instance in bytes (`4096`).
pub const DN_DEVICE_STORAGE_BYTES: usize = 4096;
/// Backing `uint64_t` word count of [`DnDeviceStorage`] (`512`).
pub const DN_DEVICE_STORAGE_WORDS: usize = 512;

const _: () = assert!(
    DN_DEVICE_STORAGE_WORDS * 8 == DN_DEVICE_STORAGE_BYTES,
    "DN_DEVICE_STORAGE_WORDS * 8 must equal DN_DEVICE_STORAGE_BYTES"
);
const MAX_LOCAL_DISPATCH_CAP: usize = 1024;

/// Transport personality selector (`dn_device_mode_t`, `DN_MODE_*`).
pub type DnDeviceMode = u8;
/// Default compiled transport mode (`Group2Only` if enabled, else `Ucmm`, else `Local`, `0`).
pub const DN_MODE_DEFAULT: DnDeviceMode = 0;
/// Group 2 Only Server transport mode (`1`).
pub const DN_MODE_GROUP2_ONLY: DnDeviceMode = 1;
/// UCMM-capable Server transport mode (`2`).
pub const DN_MODE_UCMM: DnDeviceMode = 2;

/// Rotary/DIP switch mode selector (`dn_switch_mode_t`, `DN_SWITCH_*`).
pub type DnSwitchMode = u8;
/// Locked to `config.mac_id` / `config.baud_rate` without NV switch synchronization (`0`).
pub const DN_SWITCH_DEFAULT: DnSwitchMode = 0;
/// Hardware switches: MAC `0..=63` / Baud `0..=2` lock & sync NV. Higher valid readings select PGM (`1`).
pub const DN_SWITCH_HARDWARE: DnSwitchMode = 1;
/// Software PGM mode: loads NV `(3,1,1)`/`(3,1,2)` or defaults; reports `*_switch_value` in `0x03/1/8..=9` (`2`).
pub const DN_SWITCH_SOFTWARE: DnSwitchMode = 2;

/// UCMM body-format bitmask: 8-bit class / 8-bit instance (`0x01`).
pub const DN_UCMM_ENABLE_8_8: u8 = 1 << 0;
/// UCMM body-format bitmask: 8-bit class / 16-bit instance (`0x02`).
pub const DN_UCMM_ENABLE_8_16: u8 = 1 << 1;
/// UCMM body-format bitmask: 16-bit class / 16-bit instance (`0x04`).
pub const DN_UCMM_ENABLE_16_16: u8 = 1 << 2;
/// UCMM body-format bitmask: 16-bit class / 8-bit instance (`0x08`).
pub const DN_UCMM_ENABLE_16_8: u8 = 1 << 3;

/// Single connection bit from the `DeviceNet` Allocation Choice byte (`dn_predefined_connection_t`, `DN_DN_ALLOC_*`).
pub type DnPredefinedConnection = u8;

/// Predefined connection capability code (`dn_predefined_capability_t`, `DN_CAP_*`).
pub type DnPredefinedCapability = u8;
/// Cargo feature disabled for this ABI build (`0`).
pub const DN_CAP_DISABLED: DnPredefinedCapability = 0;
/// Mode or Assembly configuration lacks this connection (`1`).
pub const DN_CAP_UNAVAILABLE: DnPredefinedCapability = 1;
/// Connection is supported and allocatable subject to normal protocol rules (`2`).
pub const DN_CAP_ALLOCATABLE: DnPredefinedCapability = 2;

/// Module fault bit: minor recoverable fault or live switch mismatch (`0x01`).
pub const DN_MOD_FAULT_MINOR_RECOVERABLE: u8 = 0x01;
/// Module fault bit: major recoverable fault (`0x02`).
pub const DN_MOD_FAULT_MAJOR_RECOVERABLE: u8 = 0x02;
/// Module fault bit: unrecoverable fault (`0x04`).
pub const DN_MOD_FAULT_UNRECOVERABLE: u8 = 0x04;

/// Switch mismatch bit: live MAC rotary switch differs from active MAC ID (`0x01`).
pub const DN_SWITCH_MISMATCH_MAC: u8 = 0x01;
/// Switch mismatch bit: live baud rotary switch differs from active baud rate (`0x02`).
pub const DN_SWITCH_MISMATCH_BAUD: u8 = 0x02;

const _: () = {
    assert!(
        DN_CAP_DISABLED == PredefinedCapability::Disabled as u8,
        "DN_CAP_DISABLED parity"
    );
    assert!(
        DN_CAP_UNAVAILABLE == PredefinedCapability::Unavailable as u8,
        "DN_CAP_UNAVAILABLE parity"
    );
    assert!(
        DN_CAP_ALLOCATABLE == PredefinedCapability::Allocatable as u8,
        "DN_CAP_ALLOCATABLE parity"
    );
    assert!(
        DN_MOD_FAULT_MINOR_RECOVERABLE == ModuleFaults::MINOR_RECOVERABLE.bits(),
        "DN_MOD_FAULT_MINOR_RECOVERABLE parity"
    );
    assert!(
        DN_MOD_FAULT_MAJOR_RECOVERABLE == ModuleFaults::MAJOR_RECOVERABLE.bits(),
        "DN_MOD_FAULT_MAJOR_RECOVERABLE parity"
    );
    assert!(
        DN_MOD_FAULT_UNRECOVERABLE == ModuleFaults::UNRECOVERABLE.bits(),
        "DN_MOD_FAULT_UNRECOVERABLE parity"
    );
    assert!(
        DN_SWITCH_MISMATCH_MAC == SwitchMismatches::MAC.bits(),
        "DN_SWITCH_MISMATCH_MAC parity"
    );
    assert!(
        DN_SWITCH_MISMATCH_BAUD == SwitchMismatches::BAUD.bits(),
        "DN_SWITCH_MISMATCH_BAUD parity"
    );
};

/// Opaque, 8-byte-aligned caller-owned storage for one `DeviceNet` device (`dn_device_storage_t`).
///
/// Zero-initialize before first use (`DN_STORAGE_INIT`), pass `sizeof(dn_device_storage_t)` to
/// [`dn_device_init`] (or `dn_mfc_init` / `dn_emfc_init`), keep at a fixed address while live,
/// and serialize all calls until [`dn_device_deinit`] returns [`DN_OK`].
///
/// Rust callers should use `MaybeUninit::<DnDeviceStorage>::zeroed()` and pass
/// its `as_mut_ptr()`. Do not call `assume_init`. Internal padding may be
/// uninitialized even after a failed initialization or deinitialization.
#[repr(C)]
pub struct DnDeviceStorage {
    /// Opaque backing words. After zero-initialization never read, modify or copy them directly.
    pub words: [u64; DN_DEVICE_STORAGE_WORDS],
}

impl fmt::Debug for DnDeviceStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DnDeviceStorage").finish_non_exhaustive()
    }
}

/// Aggregated Module/Network status indicator inputs (`dn_indicator_status_t`, Vol. 3 Ed. 1.16 Ch. 9).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnIndicatorStatus {
    /// Current `DeviceNet` network-access state (`DN_NET_*`).
    pub net_state: DnNetState,
    /// `1` when online and at least one Explicit or I/O connection is established, `0` otherwise.
    pub has_established_conn: u8,
    /// `1` when online and at least one I/O connection has timed out, `0` otherwise.
    pub has_io_timed_out: u8,
    /// Bitmask of active module faults (`DN_MOD_FAULT_*`, excluding network-only `CommunicationFault`).
    pub module_faults: u8,
    /// Bitmask of live rotary switch mismatches (`DN_SWITCH_MISMATCH_*`).
    pub switch_mismatches: u8,
}

/// Lightweight saturating device diagnostic counters (`dn_device_diagnostics_t`).
///
/// Counters persist across CIP Identity Reset and bus-off events and are cleared only by
/// [`dn_device_reset_diagnostics`].
#[cfg(feature = "diagnostics")]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnDeviceDiagnostics {
    /// Total CAN frames delivered to [`dn_device_on_frame`].
    pub rx_frames: u32,
    /// Total CAN frames confirmed transmitted via [`dn_device_tx_complete`] with `sent != 0`.
    pub tx_frames: u32,
    /// Received frames rejected with [`DN_BUSY`] due to transmit backpressure.
    pub rx_busy_drops: u32,
    /// Explicit frames silently dropped because the service byte had the reply bit (`> 0x7F`) set.
    pub silent_drop_invalid_service: u32,
    /// I/O frames silently dropped due to malformed framing or unexpected payload length.
    pub silent_drop_io_malformed: u32,
    /// Non-admission frames silently dropped while the device was not `Online`.
    pub silent_drop_inactive_state: u32,
    /// Explicit fragmentation protocol or sequence errors observed.
    pub explicit_frag_errors: u32,
    /// Explicit fragment ACK/retransmit retries performed.
    pub explicit_frag_retries: u32,
    /// I/O fragmentation reassembly errors observed.
    pub io_frag_errors: u32,
    /// Total bus-off events reported via [`dn_device_bus_off`].
    pub bus_off_events: u32,
}

/// MAC ID and baud-rate switch configuration (`dn_switch_config_t`, Vol. 3 Ed. 1.16 §5-4.2).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnSwitchConfig {
    /// MAC ID switch mode (`DN_SWITCH_DEFAULT`, `DN_SWITCH_HARDWARE`, or `DN_SWITCH_SOFTWARE`).
    pub mac_switch_mode: DnSwitchMode,
    /// Baud-rate switch mode (`DN_SWITCH_DEFAULT`, `DN_SWITCH_HARDWARE`, or `DN_SWITCH_SOFTWARE`).
    pub baud_switch_mode: DnSwitchMode,
    /// MAC ID switch value (`0..=99`). Hardware mode selects PGM at `64..=99`. Default requires zero.
    pub mac_switch_value: u8,
    /// Baud switch value (`0..=9`). Hardware mode selects PGM at `3..=9`. Default requires zero.
    pub baud_switch_value: u8,
}

/// Static configuration passed to [`dn_device_init`], `dn_mfc_init`, or `dn_emfc_init`.
///
/// Provide valid Identity instance 1 attributes before initialization. Product code
/// and serial number must be nonzero, major revision must be in `1..=127`, and
/// minor revision in `1..=255` (CIP Vol. 1 §§5A-2.3.1.1–6).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnDeviceConfig {
    /// CIP Identity Serial Number (`0x01/1/6`).
    pub serial_number: u32,
    /// ODVA CIP Vendor ID (`0x01/1/1`).
    pub vendor_id: u16,
    /// Vendor-assigned CIP Product Code (`0x01/1/3`).
    pub product_code: u16,
    /// Initial Change-of-State sampling period in milliseconds (`0` = notify-only, `> 0` = periodic ms).
    pub cos_sample_period_ms: u16,
    /// CIP Identity Major Revision (`0x01/1/4` byte 0).
    pub major_revision: u8,
    /// CIP Identity Minor Revision (`0x01/1/4` byte 1).
    pub minor_revision: u8,
    /// Initial `DeviceNet` MAC ID (`0..=63`).
    pub mac_id: u8,
    /// Initial `DeviceNet` baud rate (`DN_BAUD_125K..DN_BAUD_500K`).
    pub baud_rate: DnBaudRate,
    /// Connection mode (`DN_MODE_DEFAULT..DN_MODE_UCMM`).
    pub mode: DnDeviceMode,
    /// Hardware/software MAC ID and baud-rate switch configuration.
    pub switches: DnSwitchConfig,
}

/// Callback returning extra application CIP Identity Status bits (masked to `0x0F04`).
pub type DnIdentityStatusFn = Option<unsafe extern "C" fn(ctx: *mut c_void) -> u16>;

/// Callback invoked on CIP Identity Reset (`DN_CIP_RESET_POWER_CYCLE` / `DN_CIP_RESET_RESTORE_OUT_OF_BOX`).
pub type DnResetFn = Option<unsafe extern "C" fn(ctx: *mut c_void, reset_type: DnResetType)>;

/// Optional device-level persistence, Identity status, and reset hooks (`dn_device_hooks_t`).
///
/// NV callbacks are bound as a pair. The initial load can run synchronously
/// during initialization or [`dn_device_set_hooks`]. Replacing Identity hooks
/// does not replace a bound NV context. Keep both contexts valid independently.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnDeviceHooks {
    /// Opaque caller-owned context pointer forwarded unchanged to every hook in this table.
    pub ctx: *mut c_void,
    /// Optional non-volatile attribute load callback (must pair with `nv_save`).
    pub nv_load: DnNvLoadFn,
    /// Optional non-volatile attribute save callback (must pair with `nv_load`).
    pub nv_save: DnNvSaveFn,
    /// Optional callback erasing persisted attributes on Type 1 Reset (requires `nv_load`/`nv_save`).
    pub nv_clear_all: DnNvClearAllFn,
    /// Optional callback returning application CIP Identity Status bits (masked to bits 2 and 8..=11).
    pub identity_status: DnIdentityStatusFn,
    /// Optional callback invoked on CIP Identity Reset (`DN_CIP_RESET_*`).
    pub on_reset: DnResetFn,
}

impl Default for DnDeviceHooks {
    fn default() -> Self {
        Self {
            ctx: ptr::null_mut(),
            nv_load: None,
            nv_save: None,
            nv_clear_all: None,
            identity_status: None,
            on_reset: None,
        }
    }
}

#[derive(Clone, Copy)]
struct ProductHooks {
    ctx: *mut c_void,
    identity_status: DnIdentityStatusFn,
    on_reset: DnResetFn,
}

impl ProductHooks {
    const fn empty() -> Self {
        Self {
            ctx: ptr::null_mut(),
            identity_status: None,
            on_reset: None,
        }
    }
}

struct ProductInfo {
    name: [u8; crate::MAX_NAME_UTF8_BYTES],
    length: Option<NonZeroU8>,
    hooks: ProductHooks,
}

impl ProductInfo {
    const fn empty() -> Self {
        Self {
            name: [0; crate::MAX_NAME_UTF8_BYTES],
            length: None,
            hooks: ProductHooks::empty(),
        }
    }

    fn name(&self) -> Option<&str> {
        let slice = self.name.get(..usize::from(self.length?.get()))?;
        str::from_utf8(slice).ok()
    }

    fn status(&self) -> IdentityStatus {
        let bits = self.hooks.identity_status.map_or(0, |f| {
            // SAFETY: Callback pointer and `ctx` remain valid until replaced or `dn_device_deinit`
            // and do not unwind or `longjmp` through Rust per `devicenet.h`.
            unsafe { f(self.hooks.ctx) }
        });
        IdentityStatus::from_bits(bits)
    }

    fn notify_reset(&self, kind: ResetKind) {
        if let Some(reset) = self.hooks.on_reset {
            // SAFETY: Callback pointer and `ctx` remain valid until replaced or `dn_device_deinit`
            // and do not unwind or `longjmp` through Rust per `devicenet.h`.
            unsafe { reset(self.hooks.ctx, kind.as_u8()) };
        }
    }
}

#[derive(Default)]
struct ParsedDeviceHooks {
    nv: Option<persistent::CStorage>,
    product: Option<ProductHooks>,
}

impl TryFrom<DnDeviceHooks> for ParsedDeviceHooks {
    type Error = DnStatus;

    fn try_from(hooks: DnDeviceHooks) -> Result<Self, Self::Error> {
        let nv = match (hooks.nv_load, hooks.nv_save, hooks.nv_clear_all) {
            (None, None, None) => None,
            (Some(load), Some(save), clear_all) => Some(persistent::CStorage {
                ctx: hooks.ctx,
                load,
                save,
                clear_all,
            }),
            _ => return Err(DN_INVALID),
        };
        let product = if hooks.identity_status.is_some() || hooks.on_reset.is_some() {
            Some(ProductHooks {
                ctx: hooks.ctx,
                identity_status: hooks.identity_status,
                on_reset: hooks.on_reset,
            })
        } else {
            None
        };
        Ok(Self { nv, product })
    }
}

type FfiDevice = Device<FfiDictionary, persistent::CStorage, DN_EXPLICIT_CAPACITY, DN_IO_CAPACITY>;
type DeviceSlot = FfiSlot<FfiDevice, LIVE>;

const _: () = DeviceSlot::assert_fits::<DnDeviceStorage>();

/// Runs `operation` on a live [`FfiDevice`] inside `storage`.
///
/// # Safety
/// If non-null and aligned, `storage` must point to caller-owned `DnDeviceStorage` that was
/// zero-initialized before first use and is accessed serially per `devicenet.h`.
pub(crate) unsafe fn run(
    storage: *mut DnDeviceStorage,
    operation: impl FnOnce(&mut FfiDevice) -> DnStatus,
) -> DnStatus {
    // SAFETY: Caller upholds the `DnDeviceStorage` lifecycle and serialization contract.
    unsafe { DeviceSlot::with(storage, operation) }
}

const fn assembly_pair_from_raw(input: u16, output: u16) -> IoAssemblyPair {
    IoAssemblyPair::new(
        if input == 0 { None } else { Some(input) },
        if output == 0 { None } else { Some(output) },
    )
}

#[cfg(all(any(feature = "group2-only", feature = "ucmm"), feature = "poll"))]
#[cfg_attr(
    not(any(feature = "mfc", feature = "emfc")),
    expect(
        clippy::unnecessary_wraps,
        reason = "returns Result for MFC/EMFC default poll binding when profile features are enabled"
    )
)]
fn bind_profile_default(device: &mut FfiDevice) -> Result<(), CipError> {
    match &device.dictionary().inner {
        #[cfg(feature = "mfc")]
        ProfileDictionary::Mfc(_) => device.select_poll(devicenet_mfc::DEFAULT_POLL_PAIR),
        #[cfg(feature = "emfc")]
        ProfileDictionary::Emfc(_) => device.select_poll(devicenet_emfc::DEFAULT_POLL_PAIR),
        ProfileDictionary::Generic(_) => Ok(()),
    }
}

const fn encode_net_state(state: NetworkState) -> DnNetState {
    match state {
        NetworkState::AwaitingIdentity => DN_NET_AWAITING_IDENTITY,
        NetworkState::Checking => DN_NET_CHECKING,
        NetworkState::Online => DN_NET_ONLINE,
        NetworkState::CommunicationFault => DN_NET_FAULT,
    }
}

fn parse_device_config(config: DnDeviceConfig, device_type: u16) -> Result<DeviceConfig, DnStatus> {
    let sw = config.switches;
    if !SwitchConfig::valid_readings(sw.mac_switch_value, sw.baud_switch_value)
        || (sw.mac_switch_mode == DN_SWITCH_DEFAULT && sw.mac_switch_value != 0)
        || (sw.baud_switch_mode == DN_SWITCH_DEFAULT && sw.baud_switch_value != 0)
    {
        return Err(DN_INVALID);
    }
    let Some(mac) = MacId::new(config.mac_id) else {
        return Err(DN_INVALID);
    };
    let Some(baud_rate) = BaudRate::from_u8(config.baud_rate) else {
        return Err(DN_INVALID);
    };
    let mode = match config.mode {
        #[cfg(feature = "group2-only")]
        DN_MODE_DEFAULT => DeviceMode::Group2Only,
        #[cfg(all(not(feature = "group2-only"), feature = "ucmm"))]
        DN_MODE_DEFAULT => DeviceMode::Ucmm,
        #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
        DN_MODE_DEFAULT => DeviceMode::Local,
        #[cfg(feature = "group2-only")]
        DN_MODE_GROUP2_ONLY => DeviceMode::Group2Only,
        #[cfg(feature = "ucmm")]
        DN_MODE_UCMM => DeviceMode::Ucmm,
        _ => return Err(DN_INVALID),
    };
    let identity = Identity {
        vendor_id: config.vendor_id,
        device_type,
        product_code: config.product_code,
        major_revision: config.major_revision,
        minor_revision: config.minor_revision,
        serial_number: config.serial_number,
    };
    identity.validate().map_err(|_invalid| DN_INVALID)?;
    let dev_cfg = DeviceConfig::new(mac, identity)
        .with_baud_rate(baud_rate)
        .with_mode(mode)
        .with_cos_sample_period_ms(u64::from(config.cos_sample_period_ms));
    let mac_switch = match sw.mac_switch_mode {
        DN_SWITCH_DEFAULT => MacSwitchMode::Fixed(mac),
        DN_SWITCH_HARDWARE => MacSwitchMode::from_rotary_switch(sw.mac_switch_value),
        DN_SWITCH_SOFTWARE => MacSwitchMode::Software {
            switch_value: sw.mac_switch_value,
        },
        _ => return Err(DN_INVALID),
    };
    let baud_switch = match sw.baud_switch_mode {
        DN_SWITCH_DEFAULT => BaudSwitchMode::Fixed(baud_rate),
        DN_SWITCH_HARDWARE => BaudSwitchMode::from_rotary_switch(sw.baud_switch_value),
        DN_SWITCH_SOFTWARE => BaudSwitchMode::Software {
            switch_value: sw.baud_switch_value,
        },
        _ => return Err(DN_INVALID),
    };
    Ok(dev_cfg.with_switches(SwitchConfig::new(mac_switch, baud_switch)))
}

fn storage_error(error: CipError) -> DnStatus {
    match error {
        CipError::ObjectStateConflict => DN_STATE,
        other => i32::from(other.as_u8()),
    }
}

/// Validates configuration and initializes a `DeviceSlot` in place inside caller storage.
///
/// # Safety
/// `storage` must point to zero-initialized, aligned, caller-owned `DnDeviceStorage` of at least
/// `storage_bytes` bytes; `config` (and optional `hooks`) must point to valid initialized structs
/// disjoint from `storage`.
pub(crate) unsafe fn initialize(
    storage: *mut DnDeviceStorage,
    storage_bytes: usize,
    config: *const DnDeviceConfig,
    device_type: u16,
    hooks: *const DnDeviceHooks,
    make_profile: impl FnOnce() -> ProfileDictionary,
) -> DnStatus {
    if !valid(storage) || storage_bytes < mem::size_of::<DnDeviceStorage>() || !valid(config) {
        return DN_INVALID;
    }
    let parsed_hooks = if hooks.is_null() {
        ParsedDeviceHooks::default()
    } else if !valid(hooks) {
        return DN_INVALID;
    } else {
        // SAFETY: `hooks` was validated non-null and aligned and points to initialized `DnDeviceHooks`.
        let raw = unsafe { hooks.read() };
        match ParsedDeviceHooks::try_from(raw) {
            Ok(parsed) => parsed,
            Err(status) => return status,
        }
    };
    // SAFETY: `config` was validated non-null and aligned and points to an initialized `DnDeviceConfig`.
    let config = unsafe { config.read() };
    let dev_cfg = match parse_device_config(config, device_type) {
        Ok(parsed) => parsed,
        Err(status) => return status,
    };
    let init = |slot: &mut mem::MaybeUninit<FfiDevice>| -> Result<(), DnStatus> {
        let mut dictionary = FfiDictionary::new(make_profile());
        if let Some(product_hooks) = parsed_hooks.product {
            dictionary.product.hooks = product_hooks;
        }
        let device = Device::init_in_place(slot, dev_cfg, dictionary);
        #[cfg(all(any(feature = "group2-only", feature = "ucmm"), feature = "poll"))]
        if device.mode() != DeviceMode::Local {
            bind_profile_default(device).map_err(|status| i32::from(status.as_u8()))?;
        }
        if let Some(nv_store) = parsed_hooks.nv {
            device.bind_storage(nv_store).map_err(storage_error)?;
        }
        Ok(())
    };
    // SAFETY: The caller supplies serialized, zero-initialized storage. The slot
    // becomes live only on success. On failure no resources need to be dropped:
    // DeviceSlot::assert_fits checks !needs_drop::<FfiDevice>() at compile time.
    unsafe { DeviceSlot::try_init_in_place(storage, storage_bytes, init) }
}

/// Initializes a generic `DeviceNet` device in place inside caller-owned static storage.
///
/// `hooks` is optional (`NULL` omits NV storage and Identity status/reset callbacks).
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if any required pointer is null/misaligned,
/// `storage_bytes` is smaller than `size_of::<DnDeviceStorage>()`, or any configuration/hook
/// field is invalid, [`DN_BUSY`] on reentrant invocation, [`DN_STATE`] if `storage` is already
/// initialized, or a positive CIP General Status code (`0x01..=0xFF`) if initial NV load fails.
///
/// # Safety
///
/// - If non-null and aligned, `storage` must point to caller-owned [`DnDeviceStorage`] of at
///   least `storage_bytes` bytes that was zero-initialized before first use (or previously
///   released by [`dn_device_deinit`]).
/// - If non-null and aligned, `config` (and optional `hooks`) must point to initialized structs
///   disjoint from `storage` for the duration of the call.
/// - Keep callbacks and their contexts valid until replaced or [`dn_device_deinit`] completes.
///   NV storage cannot be replaced while live. Callbacks run synchronously, must not
///   retain borrowed buffers, and must not unwind or `longjmp`.
/// - Once initialized, `storage` must stay at a fixed address and all calls targeting it must be
///   externally serialized (including ISR access) until [`dn_device_deinit`] succeeds.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_init(
    storage: *mut DnDeviceStorage,
    storage_bytes: usize,
    config: *const DnDeviceConfig,
    device_type: u16,
    hooks: *const DnDeviceHooks,
) -> DnStatus {
    // SAFETY: Caller upholds the `dn_device_init` storage, config, and optional hooks contract.
    unsafe {
        initialize(
            storage,
            storage_bytes,
            config,
            device_type,
            hooks,
            ProfileDictionary::generic,
        )
    }
}

/// Deinitializes a live device instance and marks its storage reusable.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null or misaligned, [`DN_BUSY`]
/// if invoked reentrantly from a callback running inside `storage`, or [`DN_STATE`] if `storage`
/// does not hold a live device.
///
/// # Safety
///
/// - If non-null and aligned, `storage` must point to caller-owned [`DnDeviceStorage`] whose
///   lifecycle state tag is initialized (zeroed before first use or managed by this crate).
/// - Access to `storage` must be externally serialized (no concurrent calls from other threads or
///   ISRs).
/// - Any pending CAN driver transmit completions for this instance must be retired before
///   deinitializing or reusing `storage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_deinit(storage: *mut DnDeviceStorage) -> DnStatus {
    // SAFETY: Caller upholds the `DnDeviceStorage` lifecycle and serialization contract.
    unsafe { DeviceSlot::deinit(storage) }
}

/// Installs or updates device-level NV storage and/or Identity status/reset hooks before `Online`.
///
/// - When `hooks->nv_load` and `hooks->nv_save` are non-null, binds NV storage once (must occur
///   before `Online`/`CommunicationFault` and before any `0x03/1/3` BOI access; returns
///   [`DN_STATE`] otherwise, or a positive CIP status if initial load fails). If `identity_status`
///   and `on_reset` are both null during an NV bind call, any previously installed Identity hooks
///   are preserved.
/// - When `hooks->nv_load` and `hooks->nv_save` are both null, replaces the Identity
///   `identity_status` and `on_reset` hooks without modifying bound NV storage.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `hooks` must point to an initialized [`DnDeviceHooks`] disjoint
///   from `device` for the duration of the call.
/// - All non-null callback pointers and `ctx` in `*hooks` must remain valid until replaced or
///   [`dn_device_deinit`] completes; callbacks run synchronously and must not unwind or `longjmp`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_hooks(
    device: *mut DnDeviceStorage,
    hooks: *const DnDeviceHooks,
) -> DnStatus {
    if !valid(hooks) {
        return DN_INVALID;
    }
    // SAFETY: `hooks` was validated non-null and aligned and points to an initialized `DnDeviceHooks`.
    let raw = unsafe { hooks.read() };
    let parsed = match ParsedDeviceHooks::try_from(raw) {
        Ok(parsed) => parsed,
        Err(status) => return status,
    };
    // SAFETY: Caller upholds the live, serialized `device` contract.
    unsafe {
        run(device, |dev| {
            if matches!(
                dev.state(),
                NetworkState::Online | NetworkState::CommunicationFault
            ) {
                return DN_STATE;
            }
            if let Some(nv_store) = parsed.nv {
                if let Err(err) = dev.bind_storage(nv_store) {
                    return storage_error(err);
                }
                if let Some(product_hooks) = parsed.product {
                    dev.dictionary_mut().product.hooks = product_hooks;
                }
            } else {
                dev.dictionary_mut().product.hooks =
                    parsed.product.unwrap_or_else(ProductHooks::empty);
            }
            DN_OK
        })
    }
}

/// Configures the CIP Identity product name (`0x01/1/7`) before `Online`.
///
/// The caller passes 1 to 32 ISO-8859-1 characters encoded as UTF-8, with
/// `length` measured in UTF-8 bytes. The CIP `SHORT_STRING` uses one byte per
/// character (CIP Vol. 1 §§5A-2.3.1.7 and C-2.1.2).
///
/// Updates ONLY the product name and never modifies installed device hooks. Returns [`DN_OK`] on
/// success, [`DN_INVALID`] if `device` or `name` is null/misaligned, `length` is outside `1..=64`,
/// or the name fails encoding or character-count validation, [`DN_STATE`] if `device` is inactive or already
/// `Online`/`CommunicationFault`, or [`DN_BUSY`] on reentrant invocation.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - When `name` is non-null and `length` is in `1..=64`, `name` must point to `length`
///   initialized, readable bytes disjoint from `device` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_product_name(
    device: *mut DnDeviceStorage,
    name: *const u8,
    length: usize,
) -> DnStatus {
    if name.is_null() || !(1..=crate::MAX_NAME_UTF8_BYTES).contains(&length) {
        return DN_INVALID;
    }
    let Some(name_len) = u8::try_from(length).ok().and_then(NonZeroU8::new) else {
        return DN_INVALID;
    };
    // SAFETY: `name` is non-null, `length` is in `1..=64`, and caller guarantees `length` readable bytes.
    let data = unsafe { slice::from_raw_parts(name, length) };
    let Ok(text) = str::from_utf8(data) else {
        return DN_INVALID;
    };
    if Identity::product_name_len(text).is_err() {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `device` contract.
    unsafe {
        run(device, |dev| {
            if matches!(
                dev.state(),
                NetworkState::Online | NetworkState::CommunicationFault
            ) {
                return DN_STATE;
            }
            let product = &mut dev.dictionary_mut().product;
            let Some(dst) = product.name.get_mut(..length) else {
                return DN_INVALID;
            };
            dst.copy_from_slice(data);
            product.length = Some(name_len);
            DN_OK
        })
    }
}

/// Selects the allowed UCMM short message body formats while no dynamic UCMM connection is open.
///
/// `mask` is a bitwise OR of `DN_UCMM_ENABLE_*` format bits (Vol. 3 Ed. 1.16 Table 2-7.4).
/// Returns [`DN_OK`] on success, [`DN_INVALID`]/[`DN_STATE`]/[`DN_BUSY`] on storage errors, or a
/// positive CIP General Status code (`0x01..=0xFF`) if UCMM is unsupported, `mask` is invalid, or
/// a dynamic UCMM connection is currently open.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_ucmm_body_formats(
    device: *mut DnDeviceStorage,
    mask: u8,
) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `device` contract.
    unsafe {
        run(device, |dev| {
            if dev.ucmm_body_formats().is_none() {
                return i32::from(CipError::ServiceNotSupported.as_u8());
            }
            let Some(formats) = UcmmBodyFormats::from_bits(mask) else {
                return i32::from(CipError::InvalidParameter.as_u8());
            };
            dev.set_ucmm_body_formats(formats)
                .map_or_else(|error| i32::from(error.as_u8()), |()| DN_OK)
        })
    }
}

/// Configures the Change-of-State sampling period in milliseconds (`0` = notify-only).
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`]/[`DN_STATE`]/[`DN_BUSY`] on storage errors, or
/// CIP status `0x08` (`ServiceNotSupported`) when neither `cos` nor `cyclic` is enabled or the
/// device runs in local-only mode.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_cos_sample_period_ms(
    device: *mut DnDeviceStorage,
    period_ms: u64,
) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `device` contract.
    unsafe {
        run(device, |dev| {
            if !cfg!(any(feature = "cos", feature = "cyclic")) || dev.mode() == DeviceMode::Local {
                return i32::from(CipError::ServiceNotSupported.as_u8());
            }
            dev.set_cos_sample_period_ms(period_ms);
            DN_OK
        })
    }
}

/// Marks Change-of-State input data dirty so the device checks for a new transmission.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`]/[`DN_STATE`]/[`DN_BUSY`] on storage errors, or
/// CIP status `0x08` (`ServiceNotSupported`) when COS/Cyclic is disabled or the device is in
/// local-only mode.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_notify_cos_dirty(device: *mut DnDeviceStorage) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `device` contract.
    unsafe {
        run(device, |dev| {
            if !cfg!(any(feature = "cos", feature = "cyclic")) || dev.mode() == DeviceMode::Local {
                return i32::from(CipError::ServiceNotSupported.as_u8());
            }
            dev.notify_cos_dirty();
            DN_OK
        })
    }
}

/// Takes the latest watchdog expiration for Connection instance `1..=6` (CIP Vol. 1 §3-4.6.2).
///
/// On [`DN_OK`] writes the action byte (0 Timed Out, 1 Auto Delete, 2 Auto Reset,
/// 3 Deferred Delete) and clears only that instance's latch. Repeated expirations
/// replace the previous action, even if the connection is subsequently deleted.
/// Device reset clears all latches. [`DN_EMPTY`] means no event is pending.
/// Invalid instance or pointer returns [`DN_INVALID`]. Errors leave `out` untouched.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`] contract.
/// - If non-null, `out` must point to a writable byte disjoint from `device`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_take_timeout(
    device: *mut DnDeviceStorage,
    instance: u16,
    out: *mut u8,
) -> DnStatus {
    if !valid(out) || !(1..=devicenet_core::UCMM_INSTANCE).contains(&instance) {
        return DN_INVALID;
    }
    let op = |dev: &mut FfiDevice| {
        let Some(action) = dev
            .dictionary_mut()
            .timeouts
            .get_mut(usize::from(instance - 1))
            .and_then(Option::take)
        else {
            return DN_EMPTY;
        };
        // SAFETY: The caller supplies a writable byte disjoint from the device.
        unsafe { out.write(action.as_u8()) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized device contract.
    unsafe { run(device, op) }
}

/// Reads and clears the latched COS/Cyclic acknowledgement retry-limit-reached flag.
///
/// Writes `0` or `1` to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if `device` or `out` is
/// null/misaligned, [`DN_STATE`]/[`DN_BUSY`] on storage lifecycle/reentrancy errors, or CIP
/// status `0x08` (`ServiceNotSupported`) when COS/Cyclic is disabled or the device is local-only.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `device` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_take_retry_limit_reached(
    device: *mut DnDeviceStorage,
    out: *mut u8,
) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |dev: &mut FfiDevice| {
        if !cfg!(any(feature = "cos", feature = "cyclic")) || dev.mode() == DeviceMode::Local {
            return i32::from(CipError::ServiceNotSupported.as_u8());
        }
        let reached = u8::from(dev.take_retry_limit_reached());
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `device`.
        unsafe { out.write(reached) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `device` contract.
    unsafe { run(device, op) }
}

/// Binds input and output Assembly instances to a predefined connection choice.
///
/// `allocation_choice` is a single `DN_DN_ALLOC_*` bit (Vol. 3 Table 3-5.2). Pass `0` for an
/// unused direction (`None`). Returns [`DN_OK`] on success, [`DN_INVALID`] if `allocation_choice`
/// is unknown or `device` is null/misaligned, [`DN_STATE`]/[`DN_BUSY`] on storage errors, or a
/// positive CIP General Status code (`0x01..=0xFF`) if the connection's Cargo feature is disabled,
/// the connection is open, or the Assembly pair is invalid.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_select_predefined(
    device: *mut DnDeviceStorage,
    allocation_choice: DnPredefinedConnection,
    input_assembly: u16,
    output_assembly: u16,
) -> DnStatus {
    let Some(kind) = PredefinedConnection::from_choice(allocation_choice) else {
        return DN_INVALID;
    };
    let pair = assembly_pair_from_raw(input_assembly, output_assembly);
    // SAFETY: Caller upholds the live, serialized `device` contract.
    unsafe {
        run(device, |dev| {
            if !capabilities::selected(kind) {
                return i32::from(CipError::ServiceNotSupported.as_u8());
            }
            match dev.select_predefined(kind, pair) {
                Ok(()) => {
                    #[cfg(feature = "custom-objects")]
                    if kind != PredefinedConnection::Explicit && !pair.is_empty() {
                        dev.dictionary_mut().inner.assemblies_mut().lock_for(pair);
                    }
                    DN_OK
                }
                Err(e) => i32::from(e.as_u8()),
            }
        })
    }
}

/// Selects the Assembly instances carried with COS/Cyclic acknowledgement data (`0` = none).
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`]/[`DN_STATE`]/[`DN_BUSY`] on storage errors, or a
/// positive CIP General Status code (`0x01..=0xFF`) if COS/Cyclic is disabled, the connection is
/// active, or the Assembly instances are rejected.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_select_ack(
    device: *mut DnDeviceStorage,
    input_assembly: u16,
    output_assembly: u16,
) -> DnStatus {
    let pair = assembly_pair_from_raw(input_assembly, output_assembly);
    // SAFETY: Caller upholds the live, serialized `device` contract.
    unsafe {
        run(device, |dev| {
            if !cfg!(any(feature = "cos", feature = "cyclic")) {
                return i32::from(CipError::ServiceNotSupported.as_u8());
            }
            match dev.select_ack(pair) {
                Ok(()) => {
                    #[cfg(feature = "custom-objects")]
                    if !pair.is_empty() {
                        dev.dictionary_mut().inner.assemblies_mut().lock_for(pair);
                    }
                    DN_OK
                }
                Err(error) => i32::from(error.as_u8()),
            }
        })
    }
}

/// Delivers one received classic CAN frame to the device state machine.
///
/// Returns [`DN_OK`] if the frame was accepted, [`DN_INVALID`] if `storage` or `frame` is
/// null/misaligned or the CAN ID (`> 0x7FF`) / length (`> 8`) is invalid, [`DN_STATE`] if
/// `storage` is not live, or [`DN_BUSY`] if the device could not buffer the frame (or was called
/// reentrantly) and the caller should retry.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `frame` must point to a readable [`DnCanFrame`] disjoint from
///   `storage` whose `id`, `len`, and `data[..len.min(8)]` fields are initialized for the
///   duration of the call (unused tail bytes `data[len..]` may remain uninitialized).
/// - Registered C callbacks may execute synchronously during frame processing; they must not
///   unwind or `longjmp` across FFI, and any reentrant call back into `storage` returns [`DN_BUSY`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_on_frame(
    storage: *mut DnDeviceStorage,
    frame: *const DnCanFrame,
) -> DnStatus {
    // SAFETY: Caller guarantees `frame` is readable for `id`, `len`, and `data[..len]` if non-null.
    let frame = match unsafe { DnCanFrame::read_from(frame) } {
        Ok(frame) => frame,
        Err(error) => return error,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |dev| match dev.on_frame(&frame) {
            Ok(()) => DN_OK,
            Err(_) => DN_BUSY,
        })
    }
}

/// Advances device timers to the caller-supplied monotonic millisecond timestamp.
///
/// Returns [`DN_OK`] on success, or [`DN_INVALID`]/[`DN_STATE`]/[`DN_BUSY`] on storage or
/// reentrancy errors.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - Registered C callbacks (such as process-input readers for COS/Cyclic sampling) may execute
///   synchronously; they must not unwind or `longjmp` across FFI, and any reentrant call on
///   `storage` returns [`DN_BUSY`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_on_time(storage: *mut DnDeviceStorage, now_ms: u64) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |dev| {
            dev.on_time(now_ms);
            DN_OK
        })
    }
}

/// Notifies the device that the local CAN controller entered bus-off.
///
/// Returns [`DN_OK`] on success, or [`DN_INVALID`]/[`DN_STATE`]/[`DN_BUSY`] on storage or
/// reentrancy errors.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - Registered C callbacks invoked synchronously on bus-off/connection close must not unwind or
///   `longjmp` across FFI; reentrant calls on `storage` return [`DN_BUSY`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_bus_off(storage: *mut DnDeviceStorage) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |dev| {
            dev.bus_off();
            DN_OK
        })
    }
}

/// Executes a local CIP Identity Reset (`DN_CIP_RESET_POWER_CYCLE = 0` or
/// `DN_CIP_RESET_RESTORE_OUT_OF_BOX = 1`).
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `reset_type` is not `0` or `1` or `storage` is
/// null/misaligned, [`DN_STATE`]/[`DN_BUSY`] on storage/reentrancy errors, or a positive CIP
/// General Status code (`0x01..=0xFF`, e.g. `0x19` Store Operation Failure if NV clear fails).
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - Registered product, application, and non-volatile `nv_clear_all` callbacks execute
///   synchronously and must not unwind or `longjmp` across FFI; reentrant calls return [`DN_BUSY`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_reset(
    storage: *mut DnDeviceStorage,
    reset_type: DnResetType,
) -> DnStatus {
    let Some(kind) = ResetKind::from_u8(reset_type) else {
        return DN_INVALID;
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |dev| match dev.reset_with(kind) {
            Ok(()) => DN_OK,
            Err(err) => i32::from(err.as_u8()),
        })
    }
}

/// Queries the current `DeviceNet` network-access state (`DN_NET_*`).
///
/// Writes [`DN_NET_AWAITING_IDENTITY`], [`DN_NET_CHECKING`], [`DN_NET_ONLINE`], or
/// [`DN_NET_FAULT`] to `*state` on [`DN_OK`].
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `state` must point to a writable [`DnNetState`] disjoint from
///   `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_network_state(
    storage: *mut DnDeviceStorage,
    state: *mut DnNetState,
) -> DnStatus {
    if !valid(state) {
        return DN_INVALID;
    }
    let op = |dev: &mut FfiDevice| {
        let code = encode_net_state(dev.state());
        // SAFETY: `state` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { state.write(code) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { run(storage, op) }
}

/// Queries aggregated Module/Network status indicator inputs (Vol. 3 Ed. 1.16 Ch. 9).
///
/// Writes the snapshot into `*out` on [`DN_OK`].
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnIndicatorStatus`] disjoint from
///   `storage` for the duration of the call.
/// - Registered Identity status callbacks execute synchronously and must not unwind or `longjmp`
///   across FFI; reentrant calls on `storage` return [`DN_BUSY`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_indicator_status(
    storage: *mut DnDeviceStorage,
    out: *mut DnIndicatorStatus,
) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |dev: &mut FfiDevice| {
        let st = dev.indicator_status();
        let snapshot = DnIndicatorStatus {
            net_state: encode_net_state(st.net_state),
            has_established_conn: u8::from(st.has_established_conn),
            has_io_timed_out: u8::from(st.has_io_timed_out),
            module_faults: st.module_faults.bits(),
            switch_mismatches: st.switch_mismatches.bits(),
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out.write(snapshot) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { run(storage, op) }
}

/// Updates live hardware MAC ID and baud-rate rotary/DIP switch readings.
/// A `DN_SWITCH_DEFAULT` axis remains fixed and ignores valid samples, including
/// when the other axis is configured for hardware or software control.
///
/// Returns [`DN_INVALID`] without updating either switch for a MAC ID reading
/// outside `0..=99` or a baud reading outside `0..=9` (Vol. 3 Table 5-4.3).
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_update_hardware_switches(
    storage: *mut DnDeviceStorage,
    mac_switch: u8,
    baud_switch: u8,
) -> DnStatus {
    if !SwitchConfig::valid_readings(mac_switch, baud_switch) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |dev| {
            dev.update_hardware_switches(mac_switch, baud_switch);
            DN_OK
        })
    }
}

/// Queries the active `DeviceNet` MAC ID (`0..=63`).
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `mac_id` must point to a writable `u8` disjoint from `storage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_mac_id(
    storage: *mut DnDeviceStorage,
    mac_id: *mut u8,
) -> DnStatus {
    if !valid(mac_id) {
        return DN_INVALID;
    }
    let op = |dev: &mut FfiDevice| {
        let mac = dev.mac().get();
        // SAFETY: `mac_id` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { mac_id.write(mac) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { run(storage, op) }
}

/// Queries the active `DeviceNet` baud rate (`DN_BAUD_125K..DN_BAUD_500K`).
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `baud_rate` must point to a writable [`DnBaudRate`] disjoint from `storage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_baud_rate(
    storage: *mut DnDeviceStorage,
    baud_rate: *mut DnBaudRate,
) -> DnStatus {
    if !valid(baud_rate) {
        return DN_INVALID;
    }
    let op = |dev: &mut FfiDevice| {
        let rate = dev.baud_rate().as_u8();
        // SAFETY: `baud_rate` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { baud_rate.write(rate) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { run(storage, op) }
}

/// Queries the pending `DeviceNet` baud rate that will take effect after reset (`DN_BAUD_125K..DN_BAUD_500K`).
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `baud_rate` must point to a writable [`DnBaudRate`] disjoint from `storage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_pending_baud_rate(
    storage: *mut DnDeviceStorage,
    baud_rate: *mut DnBaudRate,
) -> DnStatus {
    if !valid(baud_rate) {
        return DN_INVALID;
    }
    let op = |dev: &mut FfiDevice| {
        let rate = dev.pending_baud_rate().as_u8();
        // SAFETY: `baud_rate` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { baud_rate.write(rate) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { run(storage, op) }
}

/// Queries the active Bus-Off Interrupt (`0x03/1/3`, BOI) behavior (`0` = hold, `1` = reset & resume).
///
/// Does not latch BOI access state or touch NV storage; returns the active BOI setting directly
/// so firmware can mirror CAN controller auto-recovery without synthesizing a `dn_device_dispatch`
/// call.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `boi` must point to a writable `u8` disjoint from `storage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_boi(storage: *mut DnDeviceStorage, boi: *mut u8) -> DnStatus {
    if !valid(boi) {
        return DN_INVALID;
    }
    let op = |dev: &mut FfiDevice| {
        let val = u8::from(dev.restart_on_bus_off());
        // SAFETY: `boi` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { boi.write(val) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { run(storage, op) }
}

/// Reads a snapshot of the device's lightweight saturating diagnostic counters.
///
/// Writes all counters to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if `storage` or `out` is
/// null/misaligned, or [`DN_STATE`]/[`DN_BUSY`] on inactive/reentrant storage.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnDeviceDiagnostics`] (may be
///   uninitialized on entry) disjoint from `storage` for the duration of the call.
#[cfg(feature = "diagnostics")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_diagnostics(
    storage: *mut DnDeviceStorage,
    out: *mut DnDeviceDiagnostics,
) -> DnStatus {
    if !valid(out) {
        return DN_INVALID;
    }
    let op = |dev: &mut FfiDevice| {
        let diag = dev.diagnostics();
        let snapshot = DnDeviceDiagnostics {
            rx_frames: diag.rx_frames,
            tx_frames: diag.tx_frames,
            rx_busy_drops: diag.rx_busy_drops,
            silent_drop_invalid_service: diag.silent_drop_invalid_service,
            silent_drop_io_malformed: diag.silent_drop_io_malformed,
            silent_drop_inactive_state: diag.silent_drop_inactive_state,
            explicit_frag_errors: diag.explicit_frag_errors,
            explicit_frag_retries: diag.explicit_frag_retries,
            io_frag_errors: diag.io_frag_errors,
            bus_off_events: diag.bus_off_events,
        };
        // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { out.write(snapshot) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { run(storage, op) }
}

/// Resets all device diagnostic counters to zero without affecting protocol state or `0x03/1/4`.
///
/// Returns [`DN_OK`] on success, or [`DN_INVALID`]/[`DN_STATE`]/[`DN_BUSY`] on storage or
/// reentrancy errors.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
#[cfg(feature = "diagnostics")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_reset_diagnostics(storage: *mut DnDeviceStorage) -> DnStatus {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |dev| {
            dev.reset_diagnostics();
            DN_OK
        })
    }
}

/// Queries the next monotonic millisecond deadline at which [`dn_device_on_time`] should run.
///
/// Writes the deadline to `*deadline_ms` on [`DN_OK`], or returns [`DN_EMPTY`] if no timer is armed.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `deadline_ms` must point to a writable `u64` disjoint from `storage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_next_deadline(
    storage: *mut DnDeviceStorage,
    deadline_ms: *mut u64,
) -> DnStatus {
    if !valid(deadline_ms) {
        return DN_INVALID;
    }
    let op = |dev: &mut FfiDevice| {
        let Some(deadline) = dev.next_deadline() else {
            return DN_EMPTY;
        };
        // SAFETY: `deadline_ms` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { deadline_ms.write(deadline) };
        DN_OK
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { run(storage, op) }
}

/// Dispatches a local CIP explicit request against the device's object dictionary.
///
/// Returns [`DN_OK`] on success with `*written` set to the number of bytes written into
/// `output[..*written]` (capped at `1024` bytes per local dispatch call; responses exceeding
/// `output_capacity.min(1024)` fail with CIP status `0x11`, `ReplyDataTooLarge`). Returns
/// [`DN_INVALID`] if `storage`, `req`, or `written` is null/misaligned, `req.service` is
/// a response (`0x80..=0xFF`), `req.has_attribute` is
/// not `0`/`1`, or a non-zero buffer has a null pointer or length exceeding `isize::MAX`;
/// [`DN_STATE`]/[`DN_BUSY`] without modifying `*written` or `output` if `storage` is inactive or
/// busy; or a positive CIP General Status code (`0x01..=0xFF`, setting `*written = 0`, while
/// `output` contents are unspecified).
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `req` must point to an initialized [`DnRequest`] and `written` must
///   point to a writable `usize` for the duration of the call.
/// - When `input_len > 0`, `input` must point to `input_len` initialized, readable bytes (`input`
///   may be null only when `input_len == 0`).
/// - When `output_capacity > 0`, `output` must point to `output_capacity` writable bytes (`output`
///   may be null only when `output_capacity == 0`; bytes may be uninitialized on entry, up to
///   `output_capacity.min(1024)` bytes may be zero-initialized/used as scratch during dispatch,
///   and only `output[..*written]` is guaranteed meaningful on [`DN_OK`]).
/// - All writable locations (`storage`, `output[..output_capacity]`, `written`) must be pairwise
///   disjoint, must not alias `req` or `input[..input_len]`, and must not alias any caller memory
///   read or written by registered C callbacks during synchronous dispatch.
/// - Registered C callbacks may execute synchronously during dispatch and must not unwind or
///   `longjmp` across FFI; reentrant calls on `storage` return [`DN_BUSY`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_dispatch(
    storage: *mut DnDeviceStorage,
    req: *const DnRequest,
    input: *const u8,
    input_len: usize,
    output: *mut u8,
    output_capacity: usize,
    written: *mut usize,
) -> DnStatus {
    if !valid(written) {
        return DN_INVALID;
    }
    // SAFETY: The descriptor and payload are readable and disjoint from writable locations.
    let request = match unsafe { DnRequest::read_from(req, input, input_len) } {
        Ok(request) => request,
        Err(err) => return err,
    };
    let out_buf = match OutputBuffer::new(output, output_capacity) {
        Ok(buf) => buf,
        Err(err) => return err,
    };
    let op = |dev: &mut FfiDevice| {
        // SAFETY: `written` was validated non-null and aligned and is writable and disjoint from `storage`.
        unsafe { written.write(0) };
        // SAFETY: `out_buf` is valid for `out_buf.len()` writable bytes and disjoint from
        // `storage`, `req`, `input`, and `written`; `zero_prefix_as_mut_slice` initializes at most
        // `MAX_LOCAL_DISPATCH_CAP` (1024) bytes directly in caller memory without stack staging.
        let slice = unsafe { out_buf.zero_prefix_as_mut_slice(MAX_LOCAL_DISPATCH_CAP) };
        match dev.dispatch(request, slice) {
            Ok(len) => {
                // SAFETY: `written` was validated non-null and aligned and is writable and disjoint from `storage`.
                unsafe { written.write(len) };
                DN_OK
            }
            Err(status) => i32::from(status.general_status()),
        }
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe { run(storage, op) }
}

#[cfg(test)]
mod tests;
