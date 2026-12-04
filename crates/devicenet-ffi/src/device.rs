//! Device lifecycle and caller-owned static storage for the C11 ABI.

use crate::{
    DN_BUSY, DN_EMPTY, DN_INVALID, DN_NET_AWAITING_IDENTITY, DN_NET_CHECKING, DN_NET_FAULT,
    DN_NET_ONLINE, DN_OK, DN_STATE, DnCanFrame, DnRequest, OutputBuffer, read_input_slice, valid,
};
use core::{cell::UnsafeCell, ffi::c_void, fmt, mem, ptr, slice, str};
use devicenet_core::{
    BaudRate, CipError, ExplicitError, IoDirection, MacId, Node, ObjectDictionary, ObjectPath,
    Request, ResetKind,
    protocol::{attr, class_id, identity_status, service},
};
use devicenet_device::{
    BaudSwitchMode, Device, DeviceConfig, DeviceMode, Identity, MacSwitchMode, NetworkState,
    PredefinedConnection, SwitchConfig,
};

mod capabilities;
#[cfg(feature = "emfc")]
mod emfc;
#[cfg(feature = "mfc")]
mod mfc;
mod persistent;
#[cfg(any(feature = "mfc", feature = "emfc"))]
mod profiles;
mod transmit;

pub use capabilities::dn_device_predefined_capability;
#[cfg(feature = "emfc")]
pub use emfc::dn_emfc_init;
#[cfg(feature = "mfc")]
pub use mfc::dn_mfc_init;
pub use persistent::dn_device_bind_storage;
#[cfg(any(feature = "mfc", feature = "emfc"))]
pub use profiles::{
    DnSensorCalibration, DnVendorAssemblySpec, dn_device_set_sensor_calibration_callback,
    dn_device_set_vendor_assemblies,
};
pub use transmit::{dn_device_pending_tx, dn_device_tx_complete};

const STORAGE_UNINITIALIZED: u32 = 0;
const LIVE: u32 = 0x444e_0001;
const IN_CALL: u32 = 0x444e_0002;
const DEVICE_STORAGE_BYTES: usize = 4096;
const EXP_CAP: usize = 64;
const IO_CAP: usize = 255;
const DISPATCH_STAGE_CAP: usize = 256;

const DN_MODE_DEFAULT: u8 = 0;
#[cfg(feature = "group2-only")]
const DN_MODE_GROUP2_ONLY: u8 = 1;
#[cfg(feature = "ucmm")]
const DN_MODE_UCMM: u8 = 2;

const DN_SWITCH_DEFAULT: u8 = 0;
const DN_SWITCH_HARDWARE: u8 = 1;
const DN_SWITCH_SOFTWARE: u8 = 2;

/// Opaque, 8-byte-aligned caller-owned storage for one DeviceNet device (`dn_device_storage_t`).
///
/// Zero-initialize before first use (`DN_STORAGE_INIT`), pass `size_of::<DnDeviceStorage>()` to
/// [`dn_device_init`] (or `dn_mfc_init` / `dn_emfc_init`), keep at a fixed address while live,
/// and serialize all calls until [`dn_device_deinit`] returns [`DN_OK`].
#[repr(C, align(8))]
pub struct DnDeviceStorage {
    bytes: [u8; DEVICE_STORAGE_BYTES],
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
    /// Current DeviceNet network-access state (`0` = AwaitingIdentity, `1` = Checking, `2` = Online, `3` = CommunicationFault).
    pub net_state: u8,
    /// `true` when at least one explicit or I/O connection is currently established.
    pub has_established_conn: bool,
    /// `true` when one or more established I/O connections have timed out.
    pub has_io_timed_out: bool,
    /// `true` when a minor recoverable module fault (Identity Status bit 8) is active.
    pub mod_minor_recoverable: bool,
    /// `true` when a major recoverable module fault (Identity Status bit 10) is active.
    pub mod_major_recoverable: bool,
    /// `true` when a minor or major unrecoverable module fault (Identity Status bits 9 or 11) is active.
    pub mod_unrecoverable: bool,
    /// `true` when the live hardware MAC ID switch differs from the active MAC ID.
    pub mac_switch_mismatch: bool,
    /// `true` when the live hardware baud-rate switch differs from the active baud rate.
    pub baud_switch_mismatch: bool,
}

/// MAC ID and baud-rate switch configuration (`dn_switch_config_t`, Vol. 3 Ed. 1.16 §5-4.2).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DnSwitchConfig {
    /// MAC ID switch mode (`0` = default locked, `1` = hardware switch, `2` = software PGM).
    pub mac_switch_mode: u8,
    /// Baud-rate switch mode (`0` = default locked, `1` = hardware switch, `2` = software PGM).
    pub baud_switch_mode: u8,
    /// Raw MAC ID switch value (`0..=63` hardware lock, `>= 64` PGM; must be `0` when mode is `0`).
    pub mac_switch_value: u8,
    /// Raw baud-rate switch value (`0..=2` hardware lock, `>= 3` PGM; must be `0` when mode is `0`).
    pub baud_switch_value: u8,
}

/// Static configuration passed to [`dn_device_init`], `dn_mfc_init`, or `dn_emfc_init`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnDeviceConfig {
    /// CIP Identity Serial Number (`0x01/1/6`).
    pub serial_number: u32,
    /// ODVA CIP Vendor ID (`0x01/1/1`).
    pub vendor_id: u16,
    /// Vendor-assigned CIP Product Code (`0x01/1/3`).
    pub product_code: u16,
    /// Initial Change-of-State sampling period in milliseconds (`0` selects the `1` ms default).
    pub cos_sample_period_ms: u16,
    /// CIP Identity Major Revision (`0x01/1/4` byte 0).
    pub major_revision: u8,
    /// CIP Identity Minor Revision (`0x01/1/4` byte 1).
    pub minor_revision: u8,
    /// Initial DeviceNet MAC ID (`0..=63`).
    pub mac_id: u8,
    /// Initial DeviceNet baud rate (`0` = 125 kbps, `1` = 250 kbps, `2` = 500 kbps).
    pub baud_rate: u8,
    /// Connection mode (`0` = default compiled mode, `1` = Group 2 Only, `2` = UCMM).
    pub mode: u8,
    /// Hardware/software MAC ID and baud-rate switch configuration.
    pub switches: DnSwitchConfig,
}

/// Optional Identity status and reset callbacks (`dn_product_callbacks_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnProductCallbacks {
    /// Opaque caller-owned context pointer forwarded unchanged to `status` and `reset`.
    pub context: *mut c_void,
    /// Optional callback returning application Identity Status bits (masked to bits 2 and 8..=11).
    pub status: Option<unsafe extern "C" fn(*mut c_void) -> u16>,
    /// Optional callback invoked on CIP Identity Reset (`0` = power cycle, `1` = restore defaults).
    pub reset: Option<unsafe extern "C" fn(*mut c_void, u8)>,
}

struct ProductInfo {
    has_name: bool,
    name: [u8; identity_status::MAX_PRODUCT_NAME_LEN],
    length: u8,
    callbacks: Option<DnProductCallbacks>,
}

impl ProductInfo {
    const fn empty() -> Self {
        Self {
            has_name: false,
            name: [0; identity_status::MAX_PRODUCT_NAME_LEN],
            length: 0,
            callbacks: None,
        }
    }

    fn name(&self) -> Option<&str> {
        if !self.has_name {
            return None;
        }
        str::from_utf8(&self.name[..usize::from(self.length)]).ok()
    }

    fn status(&self) -> u16 {
        self.callbacks
            .and_then(|cb| {
                cb.status.map(|f| {
                    // SAFETY: Callback pointer and `context` remain valid until `dn_device_deinit`
                    // and do not unwind or `longjmp` through Rust per `devicenet.h`.
                    unsafe { f(cb.context) }
                })
            })
            .unwrap_or(0)
    }

    fn notify_reset(&self, kind: ResetKind) {
        if let Some(cb) = self.callbacks
            && let Some(reset) = cb.reset
        {
            // SAFETY: Callback pointer and `context` remain valid until `dn_device_deinit`
            // and do not unwind or `longjmp` through Rust per `devicenet.h`.
            unsafe { reset(cb.context, kind.as_u8()) };
        }
    }
}

pub(crate) enum ProfileDictionary {
    Generic,
    #[cfg(feature = "mfc")]
    Mfc(devicenet_mfc::Mfc<mfc::MfcBackend>),
    #[cfg(feature = "emfc")]
    Emfc(devicenet_emfc::Emfc<emfc::EmfcBackend>),
}

impl ProfileDictionary {
    fn objects(&self) -> Option<&dyn ObjectDictionary> {
        match self {
            Self::Generic => None,
            #[cfg(feature = "mfc")]
            Self::Mfc(profile) => Some(profile),
            #[cfg(feature = "emfc")]
            Self::Emfc(profile) => Some(profile),
        }
    }

    fn objects_mut(&mut self) -> Option<&mut dyn ObjectDictionary> {
        match self {
            Self::Generic => None,
            #[cfg(feature = "mfc")]
            Self::Mfc(profile) => Some(profile),
            #[cfg(feature = "emfc")]
            Self::Emfc(profile) => Some(profile),
        }
    }
}

pub(crate) struct FfiDictionary {
    product: ProductInfo,
    inner: ProfileDictionary,
}

impl FfiDictionary {
    pub(crate) const fn new(inner: ProfileDictionary) -> Self {
        Self {
            product: ProductInfo::empty(),
            inner,
        }
    }
}

impl ObjectDictionary for FfiDictionary {
    fn supports_io_path_config(&self) -> bool {
        self.inner
            .objects()
            .is_some_and(ObjectDictionary::supports_io_path_config)
    }

    fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        self.inner
            .objects()
            .map_or(Err(CipError::AttributeNotSettable), |app| {
                app.resolve_io_assembly_size(instance, direction)
            })
    }

    fn validate_io_assemblies(
        &self,
        input: Option<u16>,
        output: Option<u16>,
    ) -> Result<(), CipError> {
        self.inner
            .objects()
            .map_or(Ok(()), |app| app.validate_io_assemblies(input, output))
    }

    fn io_data_received(&mut self) {
        if let Some(app) = self.inner.objects_mut() {
            app.io_data_received();
        }
    }

    fn io_connection_opened(&mut self, input: Option<u16>, output: Option<u16>) {
        if let Some(app) = self.inner.objects_mut() {
            app.io_connection_opened(input, output);
        }
    }

    fn io_connection_closed(&mut self, input: Option<u16>, output: Option<u16>) {
        if let Some(app) = self.inner.objects_mut() {
            app.io_connection_closed(input, output);
        }
    }

    fn product_name(&self) -> &str {
        if let Some(name) = self.product.name() {
            name
        } else {
            self.inner
                .objects()
                .map_or("DeviceNet Device", |app| app.product_name())
        }
    }

    fn identity_status(&self) -> u16 {
        let base = self.inner.objects().map_or(0, |app| app.identity_status());
        let profile_extra = match &self.inner {
            ProfileDictionary::Generic => 0,
            #[cfg(feature = "mfc")]
            ProfileDictionary::Mfc(p) => p.app().extra_identity_status(),
            #[cfg(feature = "emfc")]
            ProfileDictionary::Emfc(p) => p.app().extra_identity_status(),
        };
        (base | profile_extra | self.product.status()) & identity_status::APPLICATION_MASK
    }

    fn reset_application(&mut self, kind: ResetKind) {
        if let Some(app) = self.inner.objects_mut() {
            app.reset_application(kind);
        }
        self.product.notify_reset(kind);
    }

    fn class_ids(&self, out: &mut [u16]) -> usize {
        self.inner.objects().map_or(0, |app| app.class_ids(out))
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        self.inner
            .objects()
            .is_some_and(|app| app.claims_extension(path, service))
    }

    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
        self.inner
            .objects_mut()
            .ok_or(CipError::PathDestinationUnknown)?
            .dispatch(request, output)
    }

    fn dispatch_explicit(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.inner
            .objects_mut()
            .ok_or(ExplicitError::Standard(CipError::PathDestinationUnknown))?
            .dispatch_explicit(request, output)
    }
}

impl devicenet_device::PollAssemblyMap for FfiDictionary {
    fn poll_config(
        &self,
        _input: u16,
        _output: u16,
    ) -> Result<devicenet_device::PollConfig, CipError> {
        match &self.inner {
            ProfileDictionary::Generic => Err(CipError::ServiceNotSupported),
            #[cfg(feature = "mfc")]
            ProfileDictionary::Mfc(profile) => profile.poll_config(_input, _output),
            #[cfg(feature = "emfc")]
            ProfileDictionary::Emfc(profile) => profile.poll_config(_input, _output),
        }
    }

    fn predefined_config(
        &self,
        _kind: PredefinedConnection,
        _input: u16,
        _output: u16,
    ) -> Result<devicenet_device::PollConfig, CipError> {
        match &self.inner {
            ProfileDictionary::Generic => Err(CipError::ServiceNotSupported),
            #[cfg(feature = "mfc")]
            ProfileDictionary::Mfc(profile) => profile.predefined_config(_kind, _input, _output),
            #[cfg(feature = "emfc")]
            ProfileDictionary::Emfc(profile) => profile.predefined_config(_kind, _input, _output),
        }
    }
}

type FfiDevice = Device<FfiDictionary, persistent::CStorage, EXP_CAP, IO_CAP>;

#[repr(C)]
pub(crate) struct DeviceSlot {
    // Kept behind `UnsafeCell` and never included in `&mut` borrows so reentrant C callbacks
    // can soundly read `state` and observe `IN_CALL` without Stacked/Tree Borrows aliasing UB.
    state: UnsafeCell<u32>,
    boi_accessed: bool,
    device: mem::MaybeUninit<FfiDevice>,
}

pub(crate) struct DeviceRef<'a> {
    pub(crate) boi_accessed: &'a mut bool,
    pub(crate) device: &'a mut FfiDevice,
}

struct CallGuard {
    state: *mut u32,
}

impl Drop for CallGuard {
    fn drop(&mut self) {
        // SAFETY: `self.state` points to the `UnsafeCell<u32>` tag of a live, pinned `DeviceSlot`,
        // disjoint from the `DeviceRef` borrows that have already ended before this guard drops.
        unsafe { self.state.write(LIVE) };
    }
}

const _: () = assert!(mem::size_of::<DeviceSlot>() <= mem::size_of::<DnDeviceStorage>());
const _: () = assert!(mem::align_of::<DeviceSlot>() <= mem::align_of::<DnDeviceStorage>());
const _: () = assert!(!mem::needs_drop::<FfiDevice>());

/// Enters a live device slot exclusively, blocking reentrant calls with `DN_BUSY`.
///
/// # Safety
/// If non-null and aligned, `storage` must point to caller-owned `DnDeviceStorage` that was
/// zero-initialized before first use and is accessed serially per `devicenet.h`.
pub(crate) unsafe fn run_slot(
    storage: *mut DnDeviceStorage,
    operation: impl FnOnce(DeviceRef<'_>) -> i32,
) -> i32 {
    if !valid(storage) {
        return DN_INVALID;
    }
    let slot = storage.cast::<DeviceSlot>();
    // SAFETY: `storage` is non-null, aligned, and points to a `DnDeviceStorage` large and aligned
    // enough for `DeviceSlot`; projecting `&raw const (*slot).state` forms no reference.
    let tag = UnsafeCell::raw_get(unsafe { &raw const (*slot).state });
    // SAFETY: The storage contract guarantees `state` is initialized (zeroed or set by this crate)
    // and never borrowed by any `&mut` reference during an active call.
    match unsafe { tag.read() } {
        LIVE => {}
        IN_CALL => return DN_BUSY,
        _ => return DN_STATE,
    }
    // SAFETY: Serialized access guarantees exclusive write access to `state` here.
    unsafe { tag.write(IN_CALL) };
    let _guard = CallGuard { state: tag };
    // SAFETY: `tag` was `LIVE`, so `boi_accessed` and `device` were initialized by `initialize`
    // and not yet deinitialized. Projecting each field through raw pointer `slot` leaves `state`
    // unborrowed so any reentrant C callback can soundly read `state` and observe `IN_CALL`.
    let boi_accessed = unsafe { &mut (*slot).boi_accessed };
    // SAFETY: Same as above; `device` is initialized while `state` transitioned from `LIVE`.
    let device = unsafe { (*slot).device.assume_init_mut() };
    operation(DeviceRef {
        boi_accessed,
        device,
    })
}

/// Runs `operation` on a live [`FfiDevice`] inside `storage`.
///
/// # Safety
/// Same storage contract as [`run_slot`].
pub(crate) unsafe fn run(
    storage: *mut DnDeviceStorage,
    operation: impl FnOnce(&mut FfiDevice) -> i32,
) -> i32 {
    // SAFETY: Caller upholds the `run_slot` storage contract.
    unsafe { run_slot(storage, |slot| operation(slot.device)) }
}

#[cfg(all(any(feature = "group2-only", feature = "ucmm"), feature = "poll"))]
fn bind_profile_default(device: &mut FfiDevice) -> Result<(), CipError> {
    match &device.dictionary().inner {
        #[cfg(feature = "mfc")]
        ProfileDictionary::Mfc(_) => device.select_poll(
            devicenet_mfc::DEFAULT_POLL.input_instance,
            devicenet_mfc::DEFAULT_POLL.output_instance,
        ),
        #[cfg(feature = "emfc")]
        ProfileDictionary::Emfc(_) => device.select_poll(
            devicenet_emfc::DEFAULT_POLL.input_instance,
            devicenet_emfc::DEFAULT_POLL.output_instance,
        ),
        ProfileDictionary::Generic => Ok(()),
    }
}

/// Validates configuration and initializes a `DeviceSlot` in place inside caller storage.
///
/// # Safety
/// `storage` must point to zero-initialized, aligned, caller-owned `DnDeviceStorage` of at least
/// `storage_bytes` bytes; `config` must point to a valid `DnDeviceConfig` disjoint from `storage`.
pub(crate) unsafe fn initialize(
    storage: *mut DnDeviceStorage,
    storage_bytes: usize,
    config: *const DnDeviceConfig,
    device_type: u16,
    dictionary: FfiDictionary,
) -> i32 {
    if !valid(storage) || storage_bytes < mem::size_of::<DnDeviceStorage>() || !valid(config) {
        return DN_INVALID;
    }
    // SAFETY: `config` was validated non-null and aligned and points to an initialized `DnDeviceConfig`.
    let config = unsafe { config.read() };
    let sw = config.switches;
    if sw.mac_switch_mode > DN_SWITCH_SOFTWARE
        || sw.baud_switch_mode > DN_SWITCH_SOFTWARE
        || (sw.mac_switch_mode == DN_SWITCH_DEFAULT && sw.mac_switch_value != 0)
        || (sw.baud_switch_mode == DN_SWITCH_DEFAULT && sw.baud_switch_value != 0)
    {
        return DN_INVALID;
    }
    let Some(mac) = MacId::new(config.mac_id) else {
        return DN_INVALID;
    };
    let Some(baud_rate) = BaudRate::from_u8(config.baud_rate) else {
        return DN_INVALID;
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
        _ => return DN_INVALID,
    };
    let cos_period = if config.cos_sample_period_ms == 0 {
        1
    } else {
        u64::from(config.cos_sample_period_ms)
    };
    let identity = Identity {
        vendor_id: config.vendor_id,
        device_type,
        product_code: config.product_code,
        major_revision: config.major_revision,
        minor_revision: config.minor_revision,
        serial_number: config.serial_number,
    };
    let mut dev_cfg = DeviceConfig::new(mac, identity)
        .with_baud_rate(baud_rate)
        .with_mode(mode)
        .with_cos_sample_period_ms(cos_period);
    if sw.mac_switch_mode != DN_SWITCH_DEFAULT || sw.baud_switch_mode != DN_SWITCH_DEFAULT {
        let mac_switch = match sw.mac_switch_mode {
            DN_SWITCH_DEFAULT => MacSwitchMode::Hardware(config.mac_id),
            DN_SWITCH_HARDWARE => MacSwitchMode::Hardware(sw.mac_switch_value),
            DN_SWITCH_SOFTWARE => MacSwitchMode::Software {
                switch_value: sw.mac_switch_value,
            },
            _ => return DN_INVALID,
        };
        let baud_switch = match sw.baud_switch_mode {
            DN_SWITCH_DEFAULT => BaudSwitchMode::Hardware(config.baud_rate),
            DN_SWITCH_HARDWARE => BaudSwitchMode::Hardware(sw.baud_switch_value),
            DN_SWITCH_SOFTWARE => BaudSwitchMode::Software {
                switch_value: sw.baud_switch_value,
            },
            _ => return DN_INVALID,
        };
        dev_cfg = dev_cfg.with_switches(SwitchConfig::new(mac_switch, baud_switch));
    }
    let slot = storage.cast::<DeviceSlot>();
    // SAFETY: `storage` is valid and aligned for `DeviceSlot`; projecting `&raw const` forms no reference.
    let tag = UnsafeCell::raw_get(unsafe { &raw const (*slot).state });
    // SAFETY: `state` is initialized (zeroed before first use or maintained by this crate).
    match unsafe { tag.read() } {
        STORAGE_UNINITIALIZED => {}
        IN_CALL => return DN_BUSY,
        _ => return DN_STATE,
    }

    // SAFETY: `state` was `STORAGE_UNINITIALIZED` and access is serialized; mark `IN_CALL` during init.
    unsafe { tag.write(IN_CALL) };
    // SAFETY: `boi_accessed` lies inside valid, aligned, exclusively-owned `DeviceSlot`.
    unsafe { (&raw mut (*slot).boi_accessed).write(false) };
    // SAFETY: `device` is disjoint from `state` and `boi_accessed` within caller-owned storage.
    let device_slot = unsafe { &mut (*slot).device };
    let device = Device::init_in_place(device_slot, dev_cfg, dictionary);
    #[cfg(all(any(feature = "group2-only", feature = "ucmm"), feature = "poll"))]
    if mode != DeviceMode::Local
        && let Err(status) = bind_profile_default(device)
    {
        let _ = device;
        // SAFETY: `Device::init_in_place` just initialized `device_slot`.
        unsafe { device_slot.assume_init_drop() };
        // SAFETY: `device_slot` borrow has ended; restore uninitialized tag on init failure.
        unsafe { tag.write(STORAGE_UNINITIALIZED) };
        return i32::from(status.code());
    }
    let _ = device;
    // SAFETY: `device` and `boi_accessed` are fully initialized and their borrows have ended.
    unsafe { tag.write(LIVE) };
    DN_OK
}

/// Initializes a generic DeviceNet device in place inside caller-owned static storage.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` or `config` is null/misaligned,
/// `storage_bytes` is smaller than `size_of::<DnDeviceStorage>()`, or any configuration field is
/// out of range or disabled by Cargo features, [`DN_BUSY`] on reentrant invocation, or
/// [`DN_STATE`] if `storage` is already initialized.
///
/// # Safety
///
/// - If non-null and aligned, `storage` must point to caller-owned [`DnDeviceStorage`] of at
///   least `storage_bytes` bytes that was zero-initialized before first use (or previously
///   released by [`dn_device_deinit`]).
/// - If non-null and aligned, `config` must point to an initialized [`DnDeviceConfig`] disjoint
///   from `storage` for the duration of the call.
/// - Once initialized, `storage` must stay at a fixed address and all calls targeting it must be
///   externally serialized (including ISR access) until [`dn_device_deinit`] succeeds.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_init(
    storage: *mut DnDeviceStorage,
    storage_bytes: usize,
    config: *const DnDeviceConfig,
    device_type: u16,
) -> i32 {
    // SAFETY: Caller upholds the `dn_device_init` storage and config contract.
    unsafe {
        initialize(
            storage,
            storage_bytes,
            config,
            device_type,
            FfiDictionary::new(ProfileDictionary::Generic),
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
pub unsafe extern "C" fn dn_device_deinit(storage: *mut DnDeviceStorage) -> i32 {
    if !valid(storage) {
        return DN_INVALID;
    }
    let slot = storage.cast::<DeviceSlot>();
    // SAFETY: `storage` is non-null, aligned, and valid for `DeviceSlot`.
    let tag = UnsafeCell::raw_get(unsafe { &raw const (*slot).state });
    // SAFETY: `state` is initialized and never borrowed by any `&mut` reference.
    match unsafe { tag.read() } {
        LIVE => {}
        IN_CALL => return DN_BUSY,
        _ => return DN_STATE,
    }
    // SAFETY: `state` was `LIVE` and access is serialized; `device` was initialized by `initialize`
    // and is projected disjointly from `state` so drop/cleanup cannot alias `state`.
    unsafe {
        tag.write(IN_CALL);
        (*slot).device.assume_init_drop();
        (&raw mut (*slot).boi_accessed).write(false);
        tag.write(STORAGE_UNINITIALIZED);
    }
    DN_OK
}

/// Configures the CIP Identity product name and optional status/reset callbacks before `Online`.
///
/// Pass `callbacks = NULL` and `callbacks_bytes = 0` to update only the product name. Returns
/// [`DN_OK`] on success, [`DN_INVALID`] if any pointer is null/misaligned, `length` is outside
/// `1..=32`, `name` is not valid UTF-8, or `callbacks_bytes` does not match, [`DN_STATE`] if
/// `storage` is not live or has already reached `Online`/`CommunicationFault`, or [`DN_BUSY`] on
/// reentrant invocation.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract (zero-initialized before first use or initialized via `dn_*_init`).
/// - When `name` is non-null and `length` is in `1..=32`, `name` must point to `length`
///   initialized, readable bytes disjoint from `storage` for the duration of the call.
/// - When `callbacks` is non-null, aligned, and `callbacks_bytes == size_of::<DnProductCallbacks>()`,
///   `callbacks` must point to an initialized [`DnProductCallbacks`] disjoint from `storage`
///   (copied by value).
/// - Any non-null callback pointers in `*callbacks` and their `context` pointer must remain valid
///   until replaced or [`dn_device_deinit`] completes; callbacks run synchronously, must not
///   unwind or `longjmp` across FFI, and any reentrant call on `storage` returns [`DN_BUSY`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_product_info(
    storage: *mut DnDeviceStorage,
    name: *const u8,
    length: usize,
    callbacks: *const DnProductCallbacks,
    callbacks_bytes: usize,
) -> i32 {
    if name.is_null() || !(1..=identity_status::MAX_PRODUCT_NAME_LEN).contains(&length) {
        return DN_INVALID;
    }
    let cb = if callbacks.is_null() {
        if callbacks_bytes != 0 {
            return DN_INVALID;
        }
        None
    } else {
        if !valid(callbacks) || callbacks_bytes != mem::size_of::<DnProductCallbacks>() {
            return DN_INVALID;
        }
        // SAFETY: `callbacks` is non-null, aligned, and points to a valid `DnProductCallbacks`.
        Some(unsafe { callbacks.read() })
    };
    // SAFETY: `name` is non-null, `length` is in `1..=32`, and caller guarantees `length` readable bytes.
    let data = unsafe { slice::from_raw_parts(name, length) };
    if str::from_utf8(data).is_err() {
        return DN_INVALID;
    }
    let mut text = [0u8; identity_status::MAX_PRODUCT_NAME_LEN];
    text[..length].copy_from_slice(data);
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |device| {
            if matches!(
                device.state(),
                NetworkState::Online | NetworkState::CommunicationFault
            ) {
                return DN_STATE;
            }
            let product = &mut device.dictionary_mut().product;
            product.has_name = true;
            product.name = text;
            product.length = length as u8;
            product.callbacks = cb;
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
/// - If non-null and aligned, `storage` must point to caller-owned [`DnDeviceStorage`] whose
///   lifecycle state tag is initialized (zeroed before first use or managed by this crate).
/// - `storage` must remain at a fixed address with externally serialized access (no concurrent
///   calls from other threads or ISRs).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_ucmm_body_formats(
    storage: *mut DnDeviceStorage,
    mask: u8,
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |device| {
            device
                .set_ucmm_body_formats(mask)
                .map_or_else(|error| i32::from(error.code()), |()| DN_OK)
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
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract (zero-initialized before first use or initialized via `dn_*_init`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_cos_sample_period_ms(
    storage: *mut DnDeviceStorage,
    period_ms: u64,
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |device| {
            if !cfg!(any(feature = "cos", feature = "cyclic")) || device.mode() == DeviceMode::Local
            {
                return i32::from(CipError::ServiceNotSupported.code());
            }
            device.set_cos_sample_period_ms(period_ms);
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
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract (zero-initialized before first use or initialized via `dn_*_init`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_notify_cos_dirty(storage: *mut DnDeviceStorage) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |device| {
            if !cfg!(any(feature = "cos", feature = "cyclic")) || device.mode() == DeviceMode::Local
            {
                return i32::from(CipError::ServiceNotSupported.code());
            }
            device.notify_cos_dirty();
            DN_OK
        })
    }
}

/// Reads and clears the latched COS/Cyclic acknowledgement retry-limit-reached flag.
///
/// Writes `0` or `1` to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if `storage` or `out` is
/// null/misaligned, [`DN_STATE`]/[`DN_BUSY`] on storage lifecycle/reentrancy errors, or CIP
/// status `0x08` (`ServiceNotSupported`) when COS/Cyclic is disabled or the device is local-only.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_take_retry_limit_reached(
    storage: *mut DnDeviceStorage,
    out: *mut u8,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        run(storage, |device| {
            if !cfg!(any(feature = "cos", feature = "cyclic")) || device.mode() == DeviceMode::Local
            {
                return i32::from(CipError::ServiceNotSupported.code());
            }
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(u8::from(device.take_retry_limit_reached()));
            DN_OK
        })
    }
}

/// Binds input and output Assembly instances to a predefined connection choice.
///
/// `choice` is a single `DN_CONNECTION_*` bit (Vol. 3 Table 3-5.2). Returns [`DN_OK`] on success,
/// [`DN_INVALID`] if `choice` is unknown or `storage` is null/misaligned, [`DN_STATE`]/[`DN_BUSY`]
/// on storage errors, or a positive CIP General Status code (`0x01..=0xFF`) if the connection's
/// Cargo feature is disabled, the connection is open, or the Assembly pair is invalid.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_select_predefined(
    storage: *mut DnDeviceStorage,
    choice: u8,
    input: u16,
    output: u16,
) -> i32 {
    let Some(kind) = PredefinedConnection::from_choice(choice) else {
        return DN_INVALID;
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |device| {
            if !capabilities::selected(kind) {
                return i32::from(CipError::ServiceNotSupported.code());
            }
            device
                .select_predefined(kind, input, output)
                .map_or_else(|e| i32::from(e.code()), |()| DN_OK)
        })
    }
}

/// Selects the Assembly instances carried with COS/Cyclic acknowledgement data.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`]/[`DN_STATE`]/[`DN_BUSY`] on storage errors, or a
/// positive CIP General Status code (`0x01..=0xFF`) if COS/Cyclic is disabled, the connection is
/// active, or the Assembly instances are rejected.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_select_ack(
    storage: *mut DnDeviceStorage,
    input_instance: u16,
    output_instance: u16,
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |device| {
            if !cfg!(any(feature = "cos", feature = "cyclic")) {
                return i32::from(CipError::ServiceNotSupported.code());
            }
            device
                .select_ack(input_instance, output_instance)
                .map_or_else(|error| i32::from(error.code()), |()| DN_OK)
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
/// - Registered C application, product, and non-volatile callbacks may execute synchronously
///   during frame processing; they must not unwind or `longjmp` across FFI, and any reentrant
///   call back into `storage` returns [`DN_BUSY`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_on_frame(
    storage: *mut DnDeviceStorage,
    frame: *const DnCanFrame,
) -> i32 {
    // SAFETY: Caller guarantees `frame` is readable for `id`, `len`, and `data[..len]` if non-null.
    let frame = match unsafe { DnCanFrame::read_from(frame) } {
        Ok(frame) => frame,
        Err(error) => return error,
    };
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |dev| match dev.try_on_frame(&frame) {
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
pub unsafe extern "C" fn dn_device_on_time(storage: *mut DnDeviceStorage, now_ms: u64) -> i32 {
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
pub unsafe extern "C" fn dn_device_bus_off(storage: *mut DnDeviceStorage) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |dev| {
            dev.bus_off();
            DN_OK
        })
    }
}

/// Executes a local CIP Identity Reset (`0` = power cycle, `1` = restore out-of-box defaults).
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] if `reset_type` is not `0` or `1` or `storage` is
/// null/misaligned, [`DN_STATE`]/[`DN_BUSY`] on storage/reentrancy errors, or a positive CIP
/// General Status code (`0x01..=0xFF`, e.g. `0x19` Store Operation Failure if NV clear fails).
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - Registered product, application, and non-volatile `clear_all` callbacks execute synchronously
///   and must not unwind or `longjmp` across FFI; reentrant calls on `storage` return [`DN_BUSY`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_reset(storage: *mut DnDeviceStorage, reset_type: u8) -> i32 {
    if ResetKind::from_u8(reset_type).is_none() {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |dev| {
            let req = Request {
                service: service::RESET,
                path: ObjectPath {
                    class: class_id::IDENTITY,
                    instance: 1,
                    attribute: None,
                },
                data: &[reset_type],
            };
            match dev.dispatch(req, &mut []) {
                Ok(_) => DN_OK,
                Err(status) => i32::from(status.code()),
            }
        })
    }
}

/// Queries the current DeviceNet network-access state (`DN_NET_*`).
///
/// Writes `0` (`AwaitingIdentity`), `1` (`Checking`), `2` (`Online`), or `3`
/// (`CommunicationFault`) to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if `storage` or `out` is
/// null/misaligned, or [`DN_STATE`]/[`DN_BUSY`] on storage/reentrancy errors.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_network_state(
    storage: *mut DnDeviceStorage,
    out: *mut u8,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        run(storage, |dev| {
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(match dev.state() {
                NetworkState::AwaitingIdentity => DN_NET_AWAITING_IDENTITY,
                NetworkState::Checking => DN_NET_CHECKING,
                NetworkState::Online => DN_NET_ONLINE,
                NetworkState::CommunicationFault => DN_NET_FAULT,
            });
            DN_OK
        })
    }
}

/// Queries aggregated Module/Network status indicator inputs (Vol. 3 Ed. 1.16 Ch. 9).
///
/// Writes the snapshot into `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if `storage` or `out` is
/// null/misaligned, or [`DN_STATE`]/[`DN_BUSY`] on storage/reentrancy errors.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable [`DnIndicatorStatus`] (may be
///   uninitialized on entry) disjoint from `storage` for the duration of the call.
/// - Registered Identity status callbacks execute synchronously and must not unwind or `longjmp`
///   across FFI; reentrant calls on `storage` return [`DN_BUSY`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_indicator_status(
    storage: *mut DnDeviceStorage,
    out: *mut DnIndicatorStatus,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        run(storage, |dev| {
            let st = dev.indicator_status();
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(DnIndicatorStatus {
                net_state: match st.net_state {
                    NetworkState::AwaitingIdentity => DN_NET_AWAITING_IDENTITY,
                    NetworkState::Checking => DN_NET_CHECKING,
                    NetworkState::Online => DN_NET_ONLINE,
                    NetworkState::CommunicationFault => DN_NET_FAULT,
                },
                has_established_conn: st.has_established_conn,
                has_io_timed_out: st.has_io_timed_out,
                mod_minor_recoverable: st.mod_minor_recoverable,
                mod_major_recoverable: st.mod_major_recoverable,
                mod_unrecoverable: st.mod_unrecoverable,
                mac_switch_mismatch: st.mac_switch_mismatch,
                baud_switch_mismatch: st.baud_switch_mismatch,
            });
            DN_OK
        })
    }
}

/// Updates live hardware MAC ID and baud-rate rotary/DIP switch readings.
///
/// Returns [`DN_OK`] on success, or [`DN_INVALID`]/[`DN_STATE`]/[`DN_BUSY`] on storage or
/// reentrancy errors.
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
) -> i32 {
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run(storage, |dev| {
            dev.update_hardware_switches(mac_switch, baud_switch);
            DN_OK
        })
    }
}

/// Queries the active DeviceNet MAC ID (`0..=63`).
///
/// Writes the active MAC ID to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if `storage` or `out`
/// is null/misaligned, or [`DN_STATE`]/[`DN_BUSY`] on storage/reentrancy errors.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_mac_id(storage: *mut DnDeviceStorage, out: *mut u8) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        run(storage, |dev| {
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(dev.mac().get());
            DN_OK
        })
    }
}

/// Queries the active DeviceNet baud rate (`0` = 125 kbps, `1` = 250 kbps, `2` = 500 kbps).
///
/// Writes the active baud rate code to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if `storage`
/// or `out` is null/misaligned, or [`DN_STATE`]/[`DN_BUSY`] on storage/reentrancy errors.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_baud_rate(storage: *mut DnDeviceStorage, out: *mut u8) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        run(storage, |dev| {
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(dev.baud_rate().as_u8());
            DN_OK
        })
    }
}

/// Queries the pending DeviceNet baud rate that will take effect after reset (`0..=2`).
///
/// Writes the pending baud rate code to `*out` on [`DN_OK`]. Returns [`DN_INVALID`] if `storage`
/// or `out` is null/misaligned, or [`DN_STATE`]/[`DN_BUSY`] on storage/reentrancy errors.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u8` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_pending_baud_rate(
    storage: *mut DnDeviceStorage,
    out: *mut u8,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        run(storage, |dev| {
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(dev.pending_baud_rate().as_u8());
            DN_OK
        })
    }
}

/// Queries the next monotonic millisecond deadline at which [`dn_device_on_time`] should run.
///
/// Writes the deadline to `*out` on [`DN_OK`], or returns [`DN_EMPTY`] if no timer is armed,
/// [`DN_INVALID`] if `storage` or `out` is null/misaligned, or [`DN_STATE`]/[`DN_BUSY`] on
/// storage/reentrancy errors.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `out` must point to a writable `u64` (may be uninitialized on entry)
///   disjoint from `storage` for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_next_deadline(
    storage: *mut DnDeviceStorage,
    out: *mut u64,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` and writable, disjoint `out` contract.
    unsafe {
        run(storage, |dev| {
            let Some(deadline) = dev.next_deadline() else {
                return DN_EMPTY;
            };
            // SAFETY: `out` was validated non-null and aligned and is writable and disjoint from `storage`.
            out.write(deadline);
            DN_OK
        })
    }
}

/// Dispatches a local CIP explicit request against the device's object dictionary.
///
/// Returns [`DN_OK`] on success with `*written` set to the number of bytes written into
/// `output[..*written]`. Returns [`DN_INVALID`] if `storage`, `req`, or `written` is
/// null/misaligned, `req.has_attribute` is not `0`/`1`, or a non-zero buffer has a null pointer
/// or length exceeding `isize::MAX`; [`DN_STATE`]/[`DN_BUSY`] without modifying `*written` or
/// `output` if `storage` is inactive or busy; or a positive CIP General Status code
/// (`0x01..=0xFF`, setting `*written = 0`).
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
///   may be null only when `output_capacity == 0`; bytes may be uninitialized on entry, and only
///   `output[..*written]` is guaranteed initialized on [`DN_OK`]).
/// - All writable locations (`storage`, `output`, `written`) must be pairwise disjoint and must
///   not alias `req` or `input`.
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
) -> i32 {
    if !valid(written) || !valid(req) {
        return DN_INVALID;
    }
    // SAFETY: Caller guarantees `input` is valid for `input_len` readable bytes when `input_len > 0`.
    let data = match unsafe { read_input_slice(input, input_len) } {
        Ok(slice) => slice,
        Err(err) => return err,
    };
    let out_buf = match OutputBuffer::new(output, output_capacity) {
        Ok(buf) => buf,
        Err(err) => return err,
    };
    // SAFETY: `req` was validated non-null and aligned and points to an initialized `DnRequest`.
    let req = unsafe { req.read() };
    let attribute = match req.has_attribute {
        0 => None,
        1 => Some(req.attribute_id),
        _ => return DN_INVALID,
    };
    // SAFETY: Caller upholds the live, serialized `storage` and disjoint output pointer contracts.
    unsafe {
        run_slot(storage, |slot| {
            // SAFETY: `written` was validated non-null and aligned and is writable and disjoint from `storage`.
            written.write(0);
            if req.class_id == class_id::DEVICENET
                && req.instance_id == 1
                && attribute == Some(attr::devicenet::BOI)
            {
                *slot.boi_accessed = true;
            }
            let request = Request {
                service: req.service,
                path: ObjectPath {
                    class: req.class_id,
                    instance: req.instance_id,
                    attribute,
                },
                data,
            };
            let mut stage = [0u8; DISPATCH_STAGE_CAP];
            let result = if out_buf.len() <= stage.len() {
                slot.device
                    .dispatch(request, &mut stage[..out_buf.len()])
                    .inspect(|&len| {
                        // SAFETY: `len <= out_buf.len()` and `out_buf` is valid and disjoint from `stage`.
                        let _ = out_buf.write_from(&stage[..len]);
                    })
            } else {
                // SAFETY: `out_buf` is valid for `out_buf.len()` writable bytes and disjoint from
                // `storage` and `data`; `zero_and_as_mut_slice` initializes all bytes first.
                let slice = out_buf.zero_and_as_mut_slice();
                slot.device.dispatch(request, slice)
            };
            match result {
                Ok(len) => {
                    // SAFETY: `written` was validated non-null and aligned and is writable and disjoint from `storage`.
                    ptr::write(written, len);
                    DN_OK
                }
                Err(status) => i32::from(status.code()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_slot_sizes_fit_declared_c_storage_bounds() {
        assert!(mem::size_of::<DeviceSlot>() <= DEVICE_STORAGE_BYTES);
        assert!(mem::align_of::<DeviceSlot>() <= 8);
    }

    #[test]
    fn device_lifecycle_product_info_nv_clear_and_reset_kind() {
        use core::ffi::c_void;

        #[derive(Default)]
        struct NvCtx {
            boi: Option<u8>,
            clears: u32,
        }
        unsafe extern "C" fn nv_load(
            ctx: *mut c_void,
            key: persistent::DnNvKey,
            dest: *mut u8,
            cap: usize,
            written: *mut usize,
        ) -> i32 {
            // SAFETY: Test binds `ctx` to stack-owned `NvCtx` for the lifetime of the device.
            let nv = unsafe { &mut *(ctx.cast::<NvCtx>()) };
            if cap < 1 {
                return 2;
            }
            if key.class_id == 3
                && key.instance_id == 1
                && key.attribute_id == 3
                && let Some(v) = nv.boi
            {
                // SAFETY: `dest` has capacity >= 1 and `written` is valid and writable by FFI contract.
                unsafe {
                    dest.write(v);
                    written.write(1);
                }
                return 0;
            }
            1
        }
        unsafe extern "C" fn nv_save(
            ctx: *mut c_void,
            key: persistent::DnNvKey,
            data: *const u8,
            len: usize,
        ) -> i32 {
            // SAFETY: Test binds `ctx` to stack-owned `NvCtx` for the lifetime of the device.
            let nv = unsafe { &mut *(ctx.cast::<NvCtx>()) };
            if key.class_id == 3 && key.instance_id == 1 && key.attribute_id == 3 && len == 1 {
                // SAFETY: `len == 1` guarantees `data` points to 1 initialized byte.
                nv.boi = Some(unsafe { data.read() });
                return 0;
            }
            2
        }
        unsafe extern "C" fn nv_clear(ctx: *mut c_void) -> i32 {
            // SAFETY: Test binds `ctx` to stack-owned `NvCtx` for the lifetime of the device.
            let nv = unsafe { &mut *(ctx.cast::<NvCtx>()) };
            nv.boi = None;
            nv.clears += 1;
            0
        }

        #[derive(Default)]
        struct ProdCtx {
            last_reset: Option<u8>,
            resets: u32,
        }
        unsafe extern "C" fn prod_status(_ctx: *mut c_void) -> u16 {
            0x0104
        }
        unsafe extern "C" fn prod_reset(ctx: *mut c_void, kind: u8) {
            // SAFETY: Test binds `ctx` to stack-owned `ProdCtx` for the lifetime of the device.
            let p = unsafe { &mut *(ctx.cast::<ProdCtx>()) };
            p.last_reset = Some(kind);
            p.resets += 1;
        }

        let mut storage = DnDeviceStorage {
            bytes: [0; DEVICE_STORAGE_BYTES],
        };
        let cfg = DnDeviceConfig {
            serial_number: 0x1234_5678,
            vendor_id: 0x0042,
            product_code: 0x0099,
            cos_sample_period_ms: 0,
            major_revision: 1,
            minor_revision: 2,
            mac_id: 5,
            baud_rate: 1,
            mode: 0,
            switches: DnSwitchConfig::default(),
        };
        let mut nv_ctx = NvCtx {
            boi: Some(1),
            clears: 0,
        };
        let nv_cb = persistent::DnNvCallbacks {
            ctx: (&raw mut nv_ctx).cast(),
            load: Some(nv_load),
            save: Some(nv_save),
            clear_all: Some(nv_clear),
        };
        let mut prod_ctx = ProdCtx::default();
        let prod_cb = DnProductCallbacks {
            context: (&raw mut prod_ctx).cast(),
            status: Some(prod_status),
            reset: Some(prod_reset),
        };

        // SAFETY: All storage, config, callback, and buffer pointers are stack-owned and disjoint.
        unsafe {
            assert_eq!(
                dn_device_init(&mut storage, DEVICE_STORAGE_BYTES, &cfg, 0x1a),
                DN_OK
            );
            // Wrong callback size rejected.
            assert_eq!(dn_device_bind_storage(&mut storage, &nv_cb, 4), DN_INVALID);
            assert_eq!(
                dn_device_bind_storage(
                    &mut storage,
                    &nv_cb,
                    mem::size_of::<persistent::DnNvCallbacks>()
                ),
                DN_OK
            );
            // Cannot bind storage twice.
            assert_eq!(
                dn_device_bind_storage(
                    &mut storage,
                    &nv_cb,
                    mem::size_of::<persistent::DnNvCallbacks>()
                ),
                DN_STATE
            );
            let name = b"Generic-DUT";
            assert_eq!(
                dn_device_set_product_info(
                    &mut storage,
                    name.as_ptr(),
                    name.len(),
                    &prod_cb,
                    mem::size_of::<DnProductCallbacks>(),
                ),
                DN_OK
            );

            // Check Identity Status (0x01/1/5) includes product callback bits (0x0104).
            let mut buf = [0u8; 32];
            let mut written = 0usize;
            let req_status = DnRequest {
                class_id: 1,
                instance_id: 1,
                attribute_id: 5,
                service: 0x0e,
                has_attribute: 1,
            };
            assert_eq!(
                dn_device_dispatch(
                    &mut storage,
                    &req_status,
                    ptr::null(),
                    0,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(written, 2);
            assert_eq!(u16::from_le_bytes([buf[0], buf[1]]) & 0x0104, 0x0104);

            // Check Identity Name (0x01/1/7)
            let req_name = DnRequest {
                class_id: 1,
                instance_id: 1,
                attribute_id: 7,
                service: 0x0e,
                has_attribute: 1,
            };
            assert_eq!(
                dn_device_dispatch(
                    &mut storage,
                    &req_name,
                    ptr::null(),
                    0,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(buf[0], name.len() as u8);
            assert_eq!(&buf[1..1 + name.len()], name);

            // Bring device Online -> set_product_info must fail with DN_STATE.
            let (mut frame, mut token) = (
                DnCanFrame {
                    id: 0,
                    len: 0,
                    data: [0; 8],
                },
                0u32,
            );
            assert_eq!(
                dn_device_pending_tx(&mut storage, &mut frame, &mut token),
                DN_OK
            );
            assert_eq!(dn_device_tx_complete(&mut storage, token, 1), DN_OK);
            assert_eq!(dn_device_on_time(&mut storage, 1_000), DN_OK);
            assert_eq!(
                dn_device_pending_tx(&mut storage, &mut frame, &mut token),
                DN_OK
            );
            assert_eq!(dn_device_tx_complete(&mut storage, token, 1), DN_OK);
            assert_eq!(dn_device_on_time(&mut storage, 2_000), DN_OK);
            let mut net_state = 0u8;
            assert_eq!(dn_device_network_state(&mut storage, &mut net_state), DN_OK);
            assert_eq!(net_state, 2);
            assert_eq!(
                dn_device_set_product_info(
                    &mut storage,
                    name.as_ptr(),
                    name.len(),
                    &prod_cb,
                    mem::size_of::<DnProductCallbacks>(),
                ),
                DN_STATE
            );

            // Reset Type 1 (RestoreDefaults) clears NV and passes reset_type=1 to product callback.
            assert_eq!(dn_device_reset(&mut storage, 2), DN_INVALID);
            assert_eq!(dn_device_reset(&mut storage, 1), DN_OK);
            assert_eq!(nv_ctx.clears, 1);
            assert_eq!(nv_ctx.boi, None);
            assert_eq!(prod_ctx.resets, 1);
            assert_eq!(prod_ctx.last_reset, Some(1));

            assert_eq!(dn_device_deinit(&mut storage), DN_OK);
        }
    }

    #[cfg(all(feature = "mfc", feature = "emfc"))]
    #[test]
    fn mfc_and_emfc_coexist_with_isolated_contexts_and_reset_kind() {
        use core::ffi::c_void;

        #[derive(Default)]
        struct AppCtx {
            flow: i16,
            setpoint: i16,
            resets: u32,
            last_reset: Option<u8>,
        }

        unsafe extern "C" fn read_mfc_int(ctx: *mut c_void, out: *mut mfc::DnMfcIntInputs) -> u8 {
            // SAFETY: Test binds `ctx` to stack-owned `AppCtx`.
            let app = unsafe { &*(ctx.cast::<AppCtx>()) };
            // SAFETY: `out` is a valid local struct pointer supplied by `MfcBackend`.
            unsafe {
                out.write(mfc::DnMfcIntInputs {
                    status: 1,
                    override_mode: 0,
                    flow: app.flow,
                    setpoint: app.setpoint,
                    valve: 0,
                });
            }
            0
        }
        unsafe extern "C" fn read_emfc_int(
            ctx: *mut c_void,
            out: *mut emfc::DnEmfcIntInputs,
        ) -> u8 {
            // SAFETY: Test binds `ctx` to stack-owned `AppCtx`.
            let app = unsafe { &*(ctx.cast::<AppCtx>()) };
            // SAFETY: `out` is a valid local struct pointer supplied by `EmfcBackend`.
            unsafe {
                out.write(emfc::DnEmfcIntInputs {
                    base: profiles::DnFlowIntInputs {
                        status: 2,
                        override_mode: 0,
                        flow: app.flow,
                        setpoint: app.setpoint,
                        valve: 0,
                    },
                    pressure: 700,
                    temperature: 300,
                });
            }
            0
        }
        unsafe extern "C" fn apply_int(
            ctx: *mut c_void,
            upd: *const profiles::DnIntOutputUpdate,
        ) -> u8 {
            // SAFETY: Test binds `ctx` to stack-owned `AppCtx` and `upd` is a valid callback arg.
            let app = unsafe { &mut *(ctx.cast::<AppCtx>()) };
            // SAFETY: `upd` is a valid initialized struct pointer supplied by `CommonCallbacks`.
            let upd = unsafe { &*upd };
            if upd.fields & 1 != 0 {
                app.setpoint = upd.setpoint;
            }
            0
        }
        unsafe extern "C" fn on_reset(ctx: *mut c_void, kind: u8) {
            // SAFETY: Test binds `ctx` to stack-owned `AppCtx`.
            let app = unsafe { &mut *(ctx.cast::<AppCtx>()) };
            app.resets += 1;
            app.last_reset = Some(kind);
        }

        let mut mfc_dev = DnDeviceStorage {
            bytes: [0; DEVICE_STORAGE_BYTES],
        };
        let mut emfc_dev = DnDeviceStorage {
            bytes: [0; DEVICE_STORAGE_BYTES],
        };
        let mut mfc_ctx = AppCtx {
            flow: 111,
            setpoint: 10,
            ..AppCtx::default()
        };
        let mut emfc_ctx = AppCtx {
            flow: 222,
            setpoint: 20,
            ..AppCtx::default()
        };

        let mfc_cb = mfc::DnMfcCallbacks {
            ctx: (&raw mut mfc_ctx).cast(),
            read_int_inputs: Some(read_mfc_int),
            apply_int_outputs: Some(apply_int),
            read_real_inputs: None,
            apply_real_outputs: None,
            read_standard: None,
            write_standard: None,
            supervisor_state: None,
            supervisor_command: None,
            supervisor_io_state: None,
            identity_status: None,
            reset_application: Some(on_reset),
            supports_actuator: 1,
            supports_gas_calibration: 0,
        };
        let emfc_cb = emfc::DnEmfcCallbacks {
            ctx: (&raw mut emfc_ctx).cast(),
            read_int_inputs: Some(read_emfc_int),
            apply_int_outputs: Some(apply_int),
            read_real_inputs: None,
            apply_real_outputs: None,
            read_standard: None,
            write_standard: None,
            supervisor_state: None,
            supervisor_command: None,
            supervisor_io_state: None,
            identity_status: None,
            reset_application: Some(on_reset),
            supports_actuator: 1,
            supports_gas_calibration: 1,
        };
        let mfc_cfg = DnDeviceConfig {
            serial_number: 1,
            vendor_id: 1,
            product_code: 1,
            cos_sample_period_ms: 0,
            major_revision: 1,
            minor_revision: 0,
            mac_id: 2,
            baud_rate: 0,
            mode: 0,
            switches: DnSwitchConfig::default(),
        };
        let emfc_cfg = DnDeviceConfig {
            mac_id: 3,
            serial_number: 2,
            ..mfc_cfg
        };

        // SAFETY: All storage, config, callback, and buffer pointers are stack-owned and disjoint.
        unsafe {
            assert_eq!(
                dn_mfc_init(
                    &mut mfc_dev,
                    DEVICE_STORAGE_BYTES,
                    &mfc_cfg,
                    &mfc_cb,
                    mem::size_of::<mfc::DnMfcCallbacks>(),
                ),
                DN_OK
            );
            assert_eq!(
                dn_emfc_init(
                    &mut emfc_dev,
                    DEVICE_STORAGE_BYTES,
                    &emfc_cfg,
                    &emfc_cb,
                    mem::size_of::<emfc::DnEmfcCallbacks>(),
                ),
                DN_OK
            );

            // set_product_info works on MFC/EMFC too!
            let mfc_name = b"My-MFC";
            assert_eq!(
                dn_device_set_product_info(
                    &mut mfc_dev,
                    mfc_name.as_ptr(),
                    mfc_name.len(),
                    ptr::null(),
                    0
                ),
                DN_OK
            );

            let mut out = [0u8; 16];
            let mut written = 0usize;
            let req_a2 = DnRequest {
                class_id: 4,
                instance_id: 2,
                attribute_id: 3,
                service: 0x0e,
                has_attribute: 1,
            };
            assert_eq!(
                dn_device_dispatch(
                    &mut mfc_dev,
                    &req_a2,
                    ptr::null(),
                    0,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(written, 3);
            assert_eq!(i16::from_le_bytes([out[1], out[2]]), 111);

            let req_a21 = DnRequest {
                class_id: 4,
                instance_id: 21,
                attribute_id: 3,
                service: 0x0e,
                has_attribute: 1,
            };
            assert_eq!(
                dn_device_dispatch(
                    &mut emfc_dev,
                    &req_a21,
                    ptr::null(),
                    0,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(written, 7);
            assert_eq!(i16::from_le_bytes([out[1], out[2]]), 222);
            assert_eq!(i16::from_le_bytes([out[3], out[4]]), 700);
            assert_eq!(i16::from_le_bytes([out[5], out[6]]), 300);

            assert_eq!(dn_device_reset(&mut mfc_dev, 0), DN_OK);
            assert_eq!(mfc_ctx.last_reset, Some(0));
            assert_eq!(emfc_ctx.resets, 0);

            assert_eq!(dn_device_reset(&mut emfc_dev, 1), DN_OK);
            assert_eq!(emfc_ctx.last_reset, Some(1));

            assert_eq!(dn_device_deinit(&mut mfc_dev), DN_OK);
            assert_eq!(dn_device_deinit(&mut emfc_dev), DN_OK);
        }
    }

    #[test]
    fn switch_modes_update_hardware_switches_pending_baud_and_bus_off_counter() {
        use core::ffi::c_void;

        #[derive(Default)]
        struct SwitchNv {
            boi: Option<u8>,
            mac: Option<u8>,
            baud: Option<u8>,
            clears: u32,
        }

        unsafe extern "C" fn nv_load(
            ctx: *mut c_void,
            key: persistent::DnNvKey,
            dest: *mut u8,
            cap: usize,
            written: *mut usize,
        ) -> i32 {
            // SAFETY: Test binds `ctx` to stack-owned `SwitchNv`.
            let nv = unsafe { &*(ctx.cast::<SwitchNv>()) };
            if key.class_id == 3 && key.instance_id == 1 && cap >= 1 {
                let slot = match key.attribute_id {
                    1 => nv.mac,
                    2 => nv.baud,
                    3 => nv.boi,
                    _ => return 2,
                };
                if let Some(v) = slot {
                    // SAFETY: `cap >= 1` and `dest`/`written` are valid writable pointers.
                    unsafe {
                        dest.write(v);
                        written.write(1);
                    }
                    return 0;
                }
                return 1;
            }
            2
        }

        unsafe extern "C" fn nv_save(
            ctx: *mut c_void,
            key: persistent::DnNvKey,
            data: *const u8,
            len: usize,
        ) -> i32 {
            // SAFETY: Test binds `ctx` to stack-owned `SwitchNv`.
            let nv = unsafe { &mut *(ctx.cast::<SwitchNv>()) };
            if key.class_id == 3 && key.instance_id == 1 && len == 1 {
                // SAFETY: `len == 1` guarantees `data` points to 1 readable byte.
                let v = unsafe { data.read() };
                match key.attribute_id {
                    1 => nv.mac = Some(v),
                    2 => nv.baud = Some(v),
                    3 => nv.boi = Some(v),
                    _ => return 2,
                }
                return 0;
            }
            2
        }

        unsafe extern "C" fn nv_clear(ctx: *mut c_void) -> i32 {
            // SAFETY: Test binds `ctx` to stack-owned `SwitchNv`.
            let nv = unsafe { &mut *(ctx.cast::<SwitchNv>()) };
            nv.boi = None;
            nv.mac = None;
            nv.baud = None;
            nv.clears += 1;
            0
        }

        let base_cfg = DnDeviceConfig {
            serial_number: 0x1010_2020,
            vendor_id: 0x1234,
            product_code: 0x0027,
            cos_sample_period_ms: 0,
            major_revision: 1,
            minor_revision: 0,
            mac_id: 10,
            baud_rate: 0,
            mode: 0,
            switches: DnSwitchConfig::default(),
        };

        let mut storage = DnDeviceStorage {
            bytes: [0; DEVICE_STORAGE_BYTES],
        };

        // 1. Validation rejections on switch config.
        let bad_default = DnSwitchConfig {
            mac_switch_mode: 0,
            baud_switch_mode: 0,
            mac_switch_value: 5,
            baud_switch_value: 0,
        };
        let bad_mode = DnSwitchConfig {
            mac_switch_mode: 3,
            baud_switch_mode: 0,
            mac_switch_value: 0,
            baud_switch_value: 0,
        };
        let bad_default_cfg = DnDeviceConfig {
            switches: bad_default,
            ..base_cfg
        };
        let bad_mode_cfg = DnDeviceConfig {
            switches: bad_mode,
            ..base_cfg
        };
        // SAFETY: Stack-owned storage and config pointers; null config tested for `DN_INVALID`.
        unsafe {
            assert_eq!(
                dn_device_init(&mut storage, DEVICE_STORAGE_BYTES, ptr::null(), 0x27),
                DN_INVALID
            );
            assert_eq!(
                dn_device_init(&mut storage, DEVICE_STORAGE_BYTES - 1, &base_cfg, 0x27),
                DN_INVALID
            );
            assert_eq!(
                dn_device_init(&mut storage, DEVICE_STORAGE_BYTES, &bad_default_cfg, 0x27),
                DN_INVALID
            );
            assert_eq!(
                dn_device_init(&mut storage, DEVICE_STORAGE_BYTES, &bad_mode_cfg, 0x27),
                DN_INVALID
            );
        }

        // 2. Hardware switch >= 64 (MAC) or >= 3 (Baud) normalizes cleanly into Software (PGM) mode.
        let pgm_hw = DnSwitchConfig {
            mac_switch_mode: 1,
            baud_switch_mode: 1,
            mac_switch_value: 64,
            baud_switch_value: 3,
        };
        let pgm_hw_cfg = DnDeviceConfig {
            switches: pgm_hw,
            ..base_cfg
        };
        // SAFETY: Stack-owned storage and config pointers are valid and disjoint.
        unsafe {
            assert_eq!(
                dn_device_init(&mut storage, DEVICE_STORAGE_BYTES, &pgm_hw_cfg, 0x27),
                DN_OK
            );
            let mut net_state = 0xff;
            let mut ind = DnIndicatorStatus::default();
            assert_eq!(dn_device_network_state(&mut storage, &mut net_state), DN_OK);
            assert_eq!(net_state, DN_NET_CHECKING);
            assert_eq!(
                dn_device_indicator_status(&mut storage, ptr::null_mut()),
                DN_INVALID
            );
            assert_eq!(dn_device_indicator_status(&mut storage, &mut ind), DN_OK);
            assert_eq!(ind.net_state, DN_NET_CHECKING);
            assert!(!ind.has_established_conn);
            assert!(!ind.has_io_timed_out);
            assert!(!ind.mod_minor_recoverable);
            assert!(!ind.mod_major_recoverable);
            assert!(!ind.mod_unrecoverable);
            assert!(!ind.mac_switch_mismatch);
            assert!(!ind.baud_switch_mismatch);
            assert_eq!(dn_device_deinit(&mut storage), DN_OK);
        }

        // 3. Hardware switches + runtime update_hardware_switches + dial-back + Baud->PGM no-op + 0x03/1/4 reset-to-0.
        let hw_cfg = DnSwitchConfig {
            mac_switch_mode: 1,
            baud_switch_mode: 1,
            mac_switch_value: 12,
            baud_switch_value: 1,
        };
        let hw_dev_cfg = DnDeviceConfig {
            switches: hw_cfg,
            ..base_cfg
        };
        // SAFETY: Stack-owned storage, config, and output pointers are valid and disjoint.
        unsafe {
            assert_eq!(
                dn_device_init(&mut storage, DEVICE_STORAGE_BYTES, &hw_dev_cfg, 0x27),
                DN_OK
            );
            let (mut mac, mut baud, mut pending) = (0u8, 0u8, 0u8);
            assert_eq!(dn_device_mac_id(&mut storage, &mut mac), DN_OK);
            assert_eq!(dn_device_baud_rate(&mut storage, &mut baud), DN_OK);
            assert_eq!(
                dn_device_pending_baud_rate(&mut storage, &mut pending),
                DN_OK
            );
            assert_eq!((mac, baud, pending), (12, 1, 1));

            // Runtime Baud->PGM (3) does not raise baud_changed or mismatch; Attr 9 updates live.
            assert_eq!(
                dn_device_update_hardware_switches(&mut storage, 12, 3),
                DN_OK
            );
            let mut ind = DnIndicatorStatus::default();
            assert_eq!(dn_device_indicator_status(&mut storage, &mut ind), DN_OK);
            assert!(!ind.baud_switch_mismatch && !ind.mod_minor_recoverable);

            // Runtime MAC=70 (PGM, no live MAC mismatch) & Baud=2 (valid != 1 -> live baud mismatch + Bit 8 0x0100).
            assert_eq!(
                dn_device_update_hardware_switches(&mut storage, 70, 2),
                DN_OK
            );
            let mut buf = [0u8; 8];
            let mut written = 0usize;
            for (attr, expected) in [(6u16, 1u8), (7, 1), (8, 70), (9, 2)] {
                let req = DnRequest {
                    class_id: 3,
                    instance_id: 1,
                    attribute_id: attr,
                    service: 0x0e,
                    has_attribute: 1,
                };
                assert_eq!(
                    dn_device_dispatch(
                        &mut storage,
                        &req,
                        ptr::null(),
                        0,
                        buf.as_mut_ptr(),
                        buf.len(),
                        &mut written,
                    ),
                    DN_OK
                );
                assert_eq!(written, 1);
                assert_eq!(buf[0], expected);
            }
            let req_id_status = DnRequest {
                class_id: 1,
                instance_id: 1,
                attribute_id: 5,
                service: 0x0e,
                has_attribute: 1,
            };
            assert_eq!(
                dn_device_dispatch(
                    &mut storage,
                    &req_id_status,
                    ptr::null(),
                    0,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut written,
                ),
                DN_OK
            );
            let id_word = u16::from_le_bytes([buf[0], buf[1]]);
            assert_eq!(id_word & 0x0100, 0x0100);
            assert_eq!(id_word & 0x0200, 0);
            assert_eq!(id_word & 0xF00A, 0);
            assert_eq!(dn_device_indicator_status(&mut storage, &mut ind), DN_OK);
            assert!(!ind.mac_switch_mismatch);
            assert!(ind.baud_switch_mismatch);
            assert!(ind.mod_minor_recoverable);

            // Dial back to (12, 1) immediately clears Bit 8 and mismatch flags.
            assert_eq!(
                dn_device_update_hardware_switches(&mut storage, 12, 1),
                DN_OK
            );
            assert_eq!(dn_device_indicator_status(&mut storage, &mut ind), DN_OK);
            assert!(!ind.mac_switch_mismatch && !ind.baud_switch_mismatch);
            assert!(!ind.mod_minor_recoverable);

            // 0x03/1/4 SET resets bus_off_counter to 0 regardless of non-zero payload;
            // Bus-Off (CommunicationFault) must NOT set mod_major_recoverable!
            assert_eq!(dn_device_bus_off(&mut storage), DN_OK);
            assert_eq!(dn_device_indicator_status(&mut storage, &mut ind), DN_OK);
            assert_eq!(ind.net_state, DN_NET_FAULT);
            assert!(!ind.mod_major_recoverable);
            assert!(!ind.has_established_conn && !ind.has_io_timed_out);
            let req_bo_get = DnRequest {
                class_id: 3,
                instance_id: 1,
                attribute_id: 4,
                service: 0x0e,
                has_attribute: 1,
            };
            assert_eq!(
                dn_device_dispatch(
                    &mut storage,
                    &req_bo_get,
                    ptr::null(),
                    0,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(buf[0], 1);
            let req_bo_set = DnRequest {
                service: 0x10,
                ..req_bo_get
            };
            let reset_arg = [9u8];
            assert_eq!(
                dn_device_dispatch(
                    &mut storage,
                    &req_bo_set,
                    reset_arg.as_ptr(),
                    1,
                    ptr::null_mut(),
                    0,
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(
                dn_device_dispatch(
                    &mut storage,
                    &req_bo_get,
                    ptr::null(),
                    0,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(buf[0], 0);
            assert_eq!(dn_device_deinit(&mut storage), DN_OK);
        }

        // 4. Software (PGM) mode loads NV (3,1,1)/(3,1,2) and updates pending_baud_rate until reset.
        let sw_cfg = DnSwitchConfig {
            mac_switch_mode: 2,
            baud_switch_mode: 2,
            mac_switch_value: 64,
            baud_switch_value: 3,
        };
        let mut nv_ctx = SwitchNv {
            boi: None,
            mac: Some(15),
            baud: Some(1),
            clears: 0,
        };
        let nv_cb = persistent::DnNvCallbacks {
            ctx: (&raw mut nv_ctx).cast(),
            load: Some(nv_load),
            save: Some(nv_save),
            clear_all: Some(nv_clear),
        };
        let sw_dev_cfg = DnDeviceConfig {
            switches: sw_cfg,
            ..base_cfg
        };
        // SAFETY: Stack-owned storage, config, callback, and output pointers are valid and disjoint.
        unsafe {
            assert_eq!(
                dn_device_init(&mut storage, DEVICE_STORAGE_BYTES, &sw_dev_cfg, 0x27),
                DN_OK
            );
            assert_eq!(
                dn_device_bind_storage(
                    &mut storage,
                    &nv_cb,
                    mem::size_of::<persistent::DnNvCallbacks>()
                ),
                DN_OK
            );
            let (mut mac, mut baud, mut pending) = (0u8, 0u8, 0u8);
            assert_eq!(dn_device_mac_id(&mut storage, &mut mac), DN_OK);
            assert_eq!(dn_device_baud_rate(&mut storage, &mut baud), DN_OK);
            assert_eq!(
                dn_device_pending_baud_rate(&mut storage, &mut pending),
                DN_OK
            );
            assert_eq!((mac, baud, pending), (15, 1, 1));

            let req_set_baud = DnRequest {
                class_id: 3,
                instance_id: 1,
                attribute_id: 2,
                service: 0x10,
                has_attribute: 1,
            };
            let new_baud = [2u8];
            let mut written = 0usize;
            assert_eq!(
                dn_device_dispatch(
                    &mut storage,
                    &req_set_baud,
                    new_baud.as_ptr(),
                    1,
                    ptr::null_mut(),
                    0,
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(nv_ctx.baud, Some(2));
            assert_eq!(dn_device_baud_rate(&mut storage, &mut baud), DN_OK);
            assert_eq!(
                dn_device_pending_baud_rate(&mut storage, &mut pending),
                DN_OK
            );
            assert_eq!((baud, pending), (1, 2));

            assert_eq!(dn_device_reset(&mut storage, 0), DN_OK);
            assert_eq!(dn_device_baud_rate(&mut storage, &mut baud), DN_OK);
            assert_eq!(baud, 2);

            assert_eq!(dn_device_reset(&mut storage, 1), DN_OK);
            assert_eq!(nv_ctx.clears, 1);
            assert_eq!(dn_device_mac_id(&mut storage, &mut mac), DN_OK);
            assert_eq!(dn_device_baud_rate(&mut storage, &mut baud), DN_OK);
            assert_eq!((mac, baud), (10, 0));
            assert_eq!(dn_device_deinit(&mut storage), DN_OK);
        }
    }

    #[cfg(all(feature = "mfc", feature = "emfc"))]
    #[test]
    fn sensor_calibration_gas_slots_and_supervisor_services_via_ffi() {
        use cip_semiconductor_objects::{
            GasCalibrationSlot, ShortText, gas_calibration_list_value,
        };
        use core::ffi::c_void;

        struct CalPlant {
            sup_state: u8,
            cal_calls: u32,
            last_cal: Option<profiles::DnSensorCalibration>,
            gas_slots: [GasCalibrationSlot; 6],
        }

        impl Default for CalPlant {
            fn default() -> Self {
                Self {
                    sup_state: 2,
                    cal_calls: 0,
                    last_cal: None,
                    gas_slots: [
                        GasCalibrationSlot::new(1, 13, 1)
                            .with_symbol(ShortText::new("N2").unwrap()),
                        GasCalibrationSlot::new(2, 4, 1).with_symbol(ShortText::new("Ar").unwrap()),
                        GasCalibrationSlot::new(3, 1, 2).with_symbol(ShortText::new("He").unwrap()),
                        GasCalibrationSlot::new(4, 7, 2).with_symbol(ShortText::new("O2").unwrap()),
                        GasCalibrationSlot::new(5, 19, 3)
                            .with_symbol(ShortText::new("H2").unwrap()),
                        GasCalibrationSlot::new(6, 29, 3)
                            .with_symbol(ShortText::new("CO2").unwrap()),
                    ],
                }
            }
        }

        unsafe extern "C" fn read_emfc_int(
            _ctx: *mut c_void,
            out: *mut emfc::DnEmfcIntInputs,
        ) -> u8 {
            // SAFETY: `out` is a valid local struct pointer supplied by `EmfcBackend`.
            unsafe {
                out.write(emfc::DnEmfcIntInputs {
                    base: profiles::DnFlowIntInputs {
                        status: 1,
                        override_mode: 0,
                        flow: 100,
                        setpoint: 100,
                        valve: 50,
                    },
                    pressure: 200,
                    temperature: 25,
                });
            }
            0
        }

        unsafe extern "C" fn apply_int(
            _ctx: *mut c_void,
            _upd: *const profiles::DnIntOutputUpdate,
        ) -> u8 {
            0
        }

        unsafe extern "C" fn read_std(
            ctx: *mut c_void,
            key: profiles::DnStandardKey,
            out: *mut profiles::DnStandardValue,
        ) -> u8 {
            // SAFETY: Test binds `ctx` to stack-owned `CalPlant`.
            let plant = unsafe { &*(ctx.cast::<CalPlant>()) };
            let val = match (key.class_id, key.instance_id, key.attribute_id) {
                (0x30, 1, 13) => profiles::StandardValue::ExceptionDetail(
                    profiles::ExceptionDetail::emfc([0x01, 0x00], [0x02, 0x04], 0x55),
                ),
                (0x30, 1, 14) => profiles::StandardValue::ExceptionDetail(
                    profiles::ExceptionDetail::emfc([0x00, 0x08], [0x01, 0x00], 0x11),
                ),
                (0x34, 0, 0x4b) => gas_calibration_list_value(&plant.gas_slots).unwrap(),
                (0x34, inst, attr) if inst >= 1 => {
                    let path = ObjectPath {
                        class: 0x34,
                        instance: inst,
                        attribute: Some(attr),
                    };
                    match cip_semiconductor_objects::read_gas_slot_attribute(&plant.gas_slots, path)
                    {
                        Ok(v) => v,
                        Err(e) => return 0x80 | e.code(),
                    }
                }
                _ => return 0x80 | CipError::AttributeNotSupported.code(),
            };
            // SAFETY: `out` is a valid local struct pointer supplied by `CommonCallbacks`.
            unsafe { out.write(profiles::DnStandardValue::from(val)) };
            0
        }

        unsafe extern "C" fn sup_state(ctx: *mut c_void, out: *mut u8) -> u8 {
            // SAFETY: Test binds `ctx` to stack-owned `CalPlant`.
            let plant = unsafe { &*(ctx.cast::<CalPlant>()) };
            // SAFETY: `out` is a valid local byte pointer supplied by `CommonCallbacks`.
            unsafe { out.write(plant.sup_state) };
            0
        }

        unsafe extern "C" fn sup_cmd(ctx: *mut c_void, _op: u8, _id: u8, next: u8) -> u8 {
            // SAFETY: Test binds `ctx` to stack-owned `CalPlant`.
            let plant = unsafe { &mut *(ctx.cast::<CalPlant>()) };
            plant.sup_state = next;
            0
        }

        unsafe extern "C" fn on_cal(
            ctx: *mut c_void,
            cmd: *const profiles::DnSensorCalibration,
        ) -> u8 {
            // SAFETY: Test binds `ctx` to stack-owned `CalPlant`.
            let plant = unsafe { &mut *(ctx.cast::<CalPlant>()) };
            plant.cal_calls += 1;
            // SAFETY: `cmd` is a valid initialized struct pointer supplied by `CommonCallbacks`.
            plant.last_cal = Some(unsafe { cmd.read() });
            0
        }

        let mut generic = DnDeviceStorage {
            bytes: [0; DEVICE_STORAGE_BYTES],
        };
        let mut emfc = DnDeviceStorage {
            bytes: [0; DEVICE_STORAGE_BYTES],
        };
        let sw = DnSwitchConfig {
            mac_switch_mode: 1,
            baud_switch_mode: 1,
            mac_switch_value: 6,
            baud_switch_value: 2,
        };
        let cfg = DnDeviceConfig {
            serial_number: 77,
            vendor_id: 0x1234,
            product_code: 39,
            cos_sample_period_ms: 0,
            major_revision: 1,
            minor_revision: 0,
            mac_id: 5,
            baud_rate: 0,
            mode: 0,
            switches: DnSwitchConfig::default(),
        };
        let emfc_cfg = DnDeviceConfig {
            switches: sw,
            ..cfg
        };
        let mut plant = CalPlant::default();
        let cb = emfc::DnEmfcCallbacks {
            ctx: (&raw mut plant).cast(),
            read_int_inputs: Some(read_emfc_int),
            apply_int_outputs: Some(apply_int),
            read_real_inputs: None,
            apply_real_outputs: None,
            read_standard: Some(read_std),
            write_standard: None,
            supervisor_state: Some(sup_state),
            supervisor_command: Some(sup_cmd),
            supervisor_io_state: None,
            identity_status: None,
            reset_application: None,
            supports_actuator: 1,
            supports_gas_calibration: 1,
        };

        // SAFETY: Stack-owned storage, config, callback, and buffer pointers are valid and disjoint.
        unsafe {
            // Generic device rejects calibration callback with DN_STATE.
            assert_eq!(
                dn_device_init(&mut generic, DEVICE_STORAGE_BYTES, &cfg, 0),
                DN_OK
            );
            assert_eq!(
                dn_device_set_sensor_calibration_callback(
                    &mut generic,
                    Some(on_cal),
                    (&raw mut plant).cast(),
                ),
                DN_STATE
            );
            assert_eq!(dn_device_deinit(&mut generic), DN_OK);

            // EMFC with switches + calibration hook.
            assert_eq!(
                dn_emfc_init(
                    &mut emfc,
                    DEVICE_STORAGE_BYTES,
                    &emfc_cfg,
                    &cb,
                    mem::size_of::<emfc::DnEmfcCallbacks>(),
                ),
                DN_OK
            );
            let (mut mac, mut baud) = (0u8, 0u8);
            assert_eq!(dn_device_mac_id(&mut emfc, &mut mac), DN_OK);
            assert_eq!(dn_device_baud_rate(&mut emfc, &mut baud), DN_OK);
            assert_eq!((mac, baud), (6, 2));

            assert_eq!(
                dn_device_set_sensor_calibration_callback(
                    &mut emfc,
                    Some(on_cal),
                    (&raw mut plant).cast(),
                ),
                DN_OK
            );

            let mut out = [0u8; 64];
            let mut written = 0usize;

            // 0x31/2 Zero_Adjust empty target & 0x31/1 Gain_Adjust INT target.
            let zero_req = DnRequest {
                class_id: 0x31,
                instance_id: 2,
                attribute_id: 0,
                service: 0x4b,
                has_attribute: 0,
            };
            assert_eq!(
                dn_device_dispatch(
                    &mut emfc,
                    &zero_req,
                    ptr::null(),
                    0,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written,
                ),
                DN_OK
            );
            let cal = plant.last_cal.unwrap();
            assert_eq!((cal.instance_id, cal.command, cal.target_kind), (2, 0, 0));

            let gain_req = DnRequest {
                class_id: 0x31,
                instance_id: 1,
                attribute_id: 0,
                service: 0x4c,
                has_attribute: 0,
            };
            let target = 1234i16.to_le_bytes();
            assert_eq!(
                dn_device_dispatch(
                    &mut emfc,
                    &gain_req,
                    target.as_ptr(),
                    target.len(),
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written,
                ),
                DN_OK
            );
            let cal = plant.last_cal.unwrap();
            assert_eq!(
                (cal.instance_id, cal.command, cal.target_kind, cal.int_val),
                (1, 1, 1, 1234)
            );

            // Clearing calibration callback reverts to silent Ok(()).
            assert_eq!(
                dn_device_set_sensor_calibration_callback(&mut emfc, None, ptr::null_mut()),
                DN_OK
            );
            let prev_calls = plant.cal_calls;
            assert_eq!(
                dn_device_dispatch(
                    &mut emfc,
                    &zero_req,
                    ptr::null(),
                    0,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(plant.cal_calls, prev_calls);

            // 0x34 with 6 slots (>32B = 38B).
            let gas_list_req = DnRequest {
                class_id: 0x34,
                instance_id: 0,
                attribute_id: 0,
                service: 0x4b,
                has_attribute: 0,
            };
            assert_eq!(
                dn_device_dispatch(
                    &mut emfc,
                    &gas_list_req,
                    ptr::null(),
                    0,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(written, 38);
            assert_eq!(u16::from_le_bytes([out[0], out[1]]), 6);

            let gas_max_req = DnRequest {
                class_id: 0x34,
                instance_id: 0,
                attribute_id: 2,
                service: 0x0e,
                has_attribute: 1,
            };
            assert_eq!(
                dn_device_dispatch(
                    &mut emfc,
                    &gas_max_req,
                    ptr::null(),
                    0,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(u16::from_le_bytes([out[0], out[1]]), 6);

            // 0x30/1/13..=14 8-byte EMFC ExceptionDetail.
            let alarm_req = DnRequest {
                class_id: 0x30,
                instance_id: 1,
                attribute_id: 13,
                service: 0x0e,
                has_attribute: 1,
            };
            assert_eq!(
                dn_device_dispatch(
                    &mut emfc,
                    &alarm_req,
                    ptr::null(),
                    0,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(written, 8);
            assert_eq!(&out[..8], &[2, 0x01, 0x00, 2, 0x02, 0x04, 1, 0x55]);

            // 0x30 services: Start(0x06), Stop(0x07), Abort(0x4B), Recover(0x4C), 0x4F->0x08.
            for (svc, expected_rc, expected_state) in [
                (0x06u8, DN_OK, 4u8),
                (0x4b, DN_OK, 5),
                (0x4c, DN_OK, 2),
                (0x06, DN_OK, 4),
                (0x07, DN_OK, 2),
                (0x4f, 0x08, 2),
            ] {
                let req = DnRequest {
                    class_id: 0x30,
                    instance_id: 1,
                    attribute_id: 0,
                    service: svc,
                    has_attribute: 0,
                };
                assert_eq!(
                    dn_device_dispatch(
                        &mut emfc,
                        &req,
                        ptr::null(),
                        0,
                        out.as_mut_ptr(),
                        out.len(),
                        &mut written,
                    ),
                    expected_rc
                );
                assert_eq!(plant.sup_state, expected_state);
            }

            assert_eq!(dn_device_deinit(&mut emfc), DN_OK);
        }
    }

    #[test]
    fn reentrant_callbacks_return_busy_without_aliasing_state_or_touching_outputs() {
        struct ReentryCtx {
            storage: *mut DnDeviceStorage,
            state_rc: i32,
            time_rc: i32,
            deinit_rc: i32,
            dispatch_rc: i32,
            sentinel_written: usize,
        }

        unsafe extern "C" fn status_with_reentry(ctx: *mut c_void) -> u16 {
            // SAFETY: Test binds `ctx` to stack-owned `ReentryCtx` for the duration of the test.
            let c = unsafe { &mut *(ctx.cast::<ReentryCtx>()) };
            let mut net_state = 0xaa;
            let req = DnRequest {
                class_id: 1,
                instance_id: 1,
                attribute_id: 1,
                service: 0x0e,
                has_attribute: 1,
            };
            let mut uninit_out = mem::MaybeUninit::<[u8; 16]>::uninit();
            // SAFETY: Reentrant calls on active `storage` must soundly observe `IN_CALL` and
            // return `DN_BUSY` without creating overlapping `&mut` borrows or touching outputs.
            unsafe {
                c.state_rc = dn_device_network_state(c.storage, &mut net_state);
                c.time_rc = dn_device_on_time(c.storage, 42);
                c.deinit_rc = dn_device_deinit(c.storage);
                c.dispatch_rc = dn_device_dispatch(
                    c.storage,
                    &req,
                    ptr::null(),
                    0,
                    uninit_out.as_mut_ptr().cast(),
                    16,
                    &mut c.sentinel_written,
                );
            }
            assert_eq!(net_state, 0xaa);
            0x0100
        }

        let mut storage = DnDeviceStorage {
            bytes: [0; DEVICE_STORAGE_BYTES],
        };
        let cfg = DnDeviceConfig {
            serial_number: 1,
            vendor_id: 2,
            product_code: 3,
            cos_sample_period_ms: 0,
            major_revision: 1,
            minor_revision: 0,
            mac_id: 4,
            baud_rate: 0,
            mode: 0,
            switches: DnSwitchConfig::default(),
        };
        let mut ctx = ReentryCtx {
            storage: &raw mut storage,
            state_rc: 0,
            time_rc: 0,
            deinit_rc: 0,
            dispatch_rc: 0,
            sentinel_written: 0xbeef,
        };
        let prod_cb = DnProductCallbacks {
            context: (&raw mut ctx).cast(),
            status: Some(status_with_reentry),
            reset: None,
        };
        let name = b"Reentry-DUT";
        let req_status = DnRequest {
            class_id: 1,
            instance_id: 1,
            attribute_id: 5,
            service: 0x0e,
            has_attribute: 1,
        };
        let mut out = mem::MaybeUninit::<[u8; 8]>::uninit();
        let mut written = 0usize;
        // SAFETY: Stack-owned storage, config, callback, and uninit output pointers are valid and disjoint.
        unsafe {
            assert_eq!(
                dn_device_init(&mut storage, DEVICE_STORAGE_BYTES, &cfg, 0x1a),
                DN_OK
            );
            assert_eq!(
                dn_device_set_product_info(
                    &mut storage,
                    name.as_ptr(),
                    name.len(),
                    &prod_cb,
                    mem::size_of::<DnProductCallbacks>(),
                ),
                DN_OK
            );
            assert_eq!(
                dn_device_dispatch(
                    &mut storage,
                    &req_status,
                    ptr::null(),
                    0,
                    out.as_mut_ptr().cast(),
                    8,
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(written, 2);
            let status_bytes = [
                out.as_ptr().cast::<u8>().read(),
                out.as_ptr().cast::<u8>().add(1).read(),
            ];
            assert_eq!(u16::from_le_bytes(status_bytes) & 0x0100, 0x0100);
            assert_eq!(dn_device_deinit(&mut storage), DN_OK);
        }
        assert_eq!(ctx.state_rc, DN_BUSY);
        assert_eq!(ctx.time_rc, DN_BUSY);
        assert_eq!(ctx.deinit_rc, DN_BUSY);
        assert_eq!(ctx.dispatch_rc, DN_BUSY);
        assert_eq!(ctx.sentinel_written, 0xbeef);
    }

    #[test]
    fn uninitialized_dispatch_output_buffers_handle_small_large_and_inactive_storage() {
        let mut storage = DnDeviceStorage {
            bytes: [0; DEVICE_STORAGE_BYTES],
        };
        let req_vendor = DnRequest {
            class_id: 1,
            instance_id: 1,
            attribute_id: 1,
            service: 0x0e,
            has_attribute: 1,
        };
        let mut small_uninit = mem::MaybeUninit::<[u8; 16]>::uninit();
        let mut large_uninit = mem::MaybeUninit::<[u8; 256]>::uninit();
        let mut written = 0xdeadusize;
        // SAFETY: Uninitialized storage must return `DN_STATE` without writing `written`.
        unsafe {
            assert_eq!(
                dn_device_dispatch(
                    &mut storage,
                    &req_vendor,
                    ptr::null(),
                    0,
                    small_uninit.as_mut_ptr().cast(),
                    16,
                    &mut written,
                ),
                DN_STATE
            );
        }
        assert_eq!(written, 0xdeadusize);

        let cfg = DnDeviceConfig {
            serial_number: 1,
            vendor_id: 0x1234,
            product_code: 3,
            cos_sample_period_ms: 0,
            major_revision: 1,
            minor_revision: 0,
            mac_id: 4,
            baud_rate: 0,
            mode: 0,
            switches: DnSwitchConfig::default(),
        };
        // SAFETY: Stack-owned storage, config, and uninit output buffers are valid and disjoint.
        unsafe {
            assert_eq!(
                dn_device_init(&mut storage, DEVICE_STORAGE_BYTES, &cfg, 0x1a),
                DN_OK
            );
            assert_eq!(
                dn_device_dispatch(
                    &mut storage,
                    &req_vendor,
                    ptr::null(),
                    0,
                    small_uninit.as_mut_ptr().cast(),
                    16,
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(written, 2);
            let small_ptr = small_uninit.as_ptr().cast::<u8>();
            assert_eq!(
                u16::from_le_bytes([small_ptr.read(), small_ptr.add(1).read()]),
                0x1234
            );

            assert_eq!(
                dn_device_dispatch(
                    &mut storage,
                    &req_vendor,
                    ptr::null(),
                    0,
                    large_uninit.as_mut_ptr().cast(),
                    256,
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(written, 2);
            let large_ptr = large_uninit.as_ptr().cast::<u8>();
            assert_eq!(
                u16::from_le_bytes([large_ptr.read(), large_ptr.add(1).read()]),
                0x1234
            );
            assert_eq!(dn_device_deinit(&mut storage), DN_OK);
        }
    }

    #[cfg(feature = "emfc")]
    #[test]
    fn vendor_assemblies_ffi_and_dp6000_version_suffix() {
        use super::emfc::{DnEmfcCallbacks, DnEmfcIntInputs, DnEmfcRealInputs};
        use super::profiles::{DnIntOutputUpdate, DnRealOutputUpdate};
        use crate::{dn_emfc_init, dn_stack_version, dn_stack_version_len};

        struct State {
            mode: u8,
            sp: f32,
            last_read_inst: u16,
        }

        unsafe extern "C" fn read_int(_ctx: *mut c_void, _out: *mut DnEmfcIntInputs) -> u8 {
            0
        }
        unsafe extern "C" fn apply_int(_ctx: *mut c_void, _upd: *const DnIntOutputUpdate) -> u8 {
            0
        }
        unsafe extern "C" fn read_real(_ctx: *mut c_void, _out: *mut DnEmfcRealInputs) -> u8 {
            0
        }
        unsafe extern "C" fn apply_real(_ctx: *mut c_void, _upd: *const DnRealOutputUpdate) -> u8 {
            0
        }
        unsafe extern "C" fn read_vendor(
            ctx: *mut c_void,
            inst: u16,
            out: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> u8 {
            // SAFETY: Test binds `ctx` to stack-owned `State` for the lifetime of the device.
            let st = unsafe { &mut *ctx.cast::<State>() };
            st.last_read_inst = inst;
            let need = match inst {
                0x64 => 32,
                0x65 => 5,
                0x66 => 20,
                _ => return 1,
            };
            if cap < need {
                return 1;
            }
            // SAFETY: `out` points to `cap >= need` writable bytes supplied by `CommonCallbacks`.
            let buf = unsafe { slice::from_raw_parts_mut(out, need) };
            match inst {
                0x64 => {
                    for (i, ch) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        ch.copy_from_slice(&(1.0f32 + i as f32).to_le_bytes());
                    }
                }
                0x65 => {
                    buf[0] = st.mode;
                    buf[1..5].copy_from_slice(&st.sp.to_le_bytes());
                }
                0x66 => {
                    for (i, ch) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        ch.copy_from_slice(&(10.0f32 + i as f32).to_le_bytes());
                    }
                }
                _ => unreachable!(),
            }
            // SAFETY: `out_len` is a valid local `usize` pointer supplied by `CommonCallbacks`.
            unsafe { *out_len = need };
            0
        }
        unsafe extern "C" fn write_vendor(
            ctx: *mut c_void,
            inst: u16,
            data: *const u8,
            len: usize,
        ) -> u8 {
            if inst != 0x65 || len != 5 {
                return 2;
            }
            // SAFETY: `len == 5` guarantees `data` points to 5 initialized readable bytes.
            let bytes = unsafe { slice::from_raw_parts(data, 5) };
            let sp = f32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
            if !sp.is_finite() {
                return 2;
            }
            // SAFETY: Test binds `ctx` to stack-owned `State` for the lifetime of the device.
            let st = unsafe { &mut *ctx.cast::<State>() };
            st.mode = bytes[0];
            st.sp = sp;
            0
        }

        // Verify -DP-6000-test suffix is baked into dn_stack_version().
        let ver_ptr = dn_stack_version();
        // SAFETY: `dn_stack_version()` returns a static NUL-terminated string of `dn_stack_version_len()` bytes.
        let ver_bytes =
            unsafe { slice::from_raw_parts(ver_ptr.cast::<u8>(), dn_stack_version_len()) };
        let ver_str = core::str::from_utf8(ver_bytes).unwrap();
        assert!(ver_str.contains("0.1.0-DP-6000-test"), "ver={ver_str}");

        let mut st = State {
            mode: 0,
            sp: 0.0,
            last_read_inst: 0,
        };
        let mut storage = DnDeviceStorage {
            bytes: [0; DEVICE_STORAGE_BYTES],
        };
        let cbs = DnEmfcCallbacks {
            ctx: (&raw mut st).cast(),
            read_int_inputs: Some(read_int),
            apply_int_outputs: Some(apply_int),
            read_real_inputs: Some(read_real),
            apply_real_outputs: Some(apply_real),
            read_standard: None,
            write_standard: None,
            supervisor_state: None,
            supervisor_command: None,
            supervisor_io_state: None,
            identity_status: None,
            reset_application: None,
            supports_actuator: 1,
            supports_gas_calibration: 1,
        };
        let cfg = DnDeviceConfig {
            serial_number: 7,
            vendor_id: 0x0715,
            product_code: 115,
            cos_sample_period_ms: 0,
            major_revision: 1,
            minor_revision: 1,
            mac_id: 2,
            baud_rate: 2,
            mode: DN_MODE_GROUP2_ONLY,
            switches: DnSwitchConfig::default(),
        };
        let specs = [
            DnVendorAssemblySpec {
                instance: 0x64,
                is_output: 0,
                byte_len: 32,
            },
            DnVendorAssemblySpec {
                instance: 0x65,
                is_output: 1,
                byte_len: 5,
            },
            DnVendorAssemblySpec {
                instance: 0x66,
                is_output: 0,
                byte_len: 20,
            },
        ];

        // SAFETY: All storage, config, callback, spec, and output pointers are stack-owned and disjoint.
        unsafe {
            assert_eq!(
                dn_emfc_init(
                    &mut storage,
                    DEVICE_STORAGE_BYTES,
                    &cfg,
                    &cbs,
                    mem::size_of::<DnEmfcCallbacks>(),
                ),
                DN_OK
            );
            // Reject out-of-range instance (<100) and duplicate instances.
            let bad_spec = DnVendorAssemblySpec {
                instance: 99,
                is_output: 0,
                byte_len: 4,
            };
            assert_eq!(
                dn_device_set_vendor_assemblies(
                    &mut storage,
                    &bad_spec,
                    1,
                    Some(read_vendor),
                    None,
                    (&raw mut st).cast(),
                ),
                DN_INVALID
            );
            assert_eq!(
                dn_device_set_vendor_assemblies(
                    &mut storage,
                    specs.as_ptr(),
                    specs.len(),
                    Some(read_vendor),
                    Some(write_vendor),
                    (&raw mut st).cast(),
                ),
                DN_OK
            );

            let mut out = [0u8; 64];
            let mut written = 0usize;
            let req = DnRequest {
                service: service::GET_ATTRIBUTE_SINGLE,
                class_id: class_id::ASSEMBLY,
                instance_id: 0x64,
                attribute_id: attr::assembly::DATA,
                has_attribute: 1,
            };
            assert_eq!(
                dn_device_dispatch(
                    &mut storage,
                    &req,
                    ptr::null(),
                    0,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written,
                ),
                DN_OK
            );
            assert_eq!(written, 32);
            assert_eq!(f32::from_le_bytes([out[0], out[1], out[2], out[3]]), 1.0);
            assert_eq!(
                f32::from_le_bytes([out[28], out[29], out[30], out[31]]),
                8.0
            );

            assert_eq!(
                dn_device_select_predefined(&mut storage, 0x02, 0x64, 0x65),
                DN_OK
            );
            assert_eq!(
                dn_device_set_vendor_assemblies(
                    &mut storage,
                    ptr::null(),
                    0,
                    None,
                    None,
                    ptr::null_mut()
                ),
                DN_OK
            );
            assert_eq!(dn_device_deinit(&mut storage), DN_OK);
        }
    }
}
