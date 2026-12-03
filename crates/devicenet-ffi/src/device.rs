//! Device lifecycle and caller-owned static storage for the C11 ABI.

use super::*;
use core::{ffi::c_void, mem, ptr, str};
use devicenet_core::{
    BaudRate, CipError, ExplicitError, MacId, Node, ObjectDictionary, ObjectPath, Request,
    ResetKind,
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
pub use profiles::{DnSensorCalibration, dn_device_set_sensor_calibration_callback};
pub use transmit::{dn_device_pending_tx, dn_device_tx_complete};

const STORAGE_UNINITIALIZED: u32 = 0;
const LIVE: u32 = 0x444e_0001;
const IN_CALL: u32 = 0x444e_0002;
const DEVICE_STORAGE_BYTES: usize = 1536;
const EXP_CAP: usize = 64;
const IO_CAP: usize = 16;

const DN_MODE_DEFAULT: u8 = 0;
#[cfg(feature = "group2-only")]
const DN_MODE_GROUP2_ONLY: u8 = 1;
#[cfg(feature = "ucmm")]
const DN_MODE_UCMM: u8 = 2;

const DN_SWITCH_DEFAULT: u8 = 0;
const DN_SWITCH_HARDWARE: u8 = 1;
const DN_SWITCH_SOFTWARE: u8 = 2;

#[repr(C, align(8))]
pub struct DnDeviceStorage {
    bytes: [u8; DEVICE_STORAGE_BYTES],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DnSwitchConfig {
    pub mac_switch_mode: u8,
    pub baud_switch_mode: u8,
    pub mac_switch_value: u8,
    pub baud_switch_value: u8,
}

#[repr(C)]
pub struct DnDeviceConfig {
    pub serial_number: u32,
    pub vendor_id: u16,
    pub product_code: u16,
    pub cos_sample_period_ms: u16,
    pub major_revision: u8,
    pub minor_revision: u8,
    pub mac_id: u8,
    pub baud_rate: u8,
    pub mode: u8,
    pub switches: DnSwitchConfig,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DnProductCallbacks {
    pub context: *mut c_void,
    pub status: Option<unsafe extern "C" fn(*mut c_void) -> u16>,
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
        // Validated UTF-8 at dn_device_set_product_info.
        Some(unsafe { str::from_utf8_unchecked(&self.name[..usize::from(self.length)]) })
    }

    fn status(&self) -> u16 {
        self.callbacks
            .and_then(|cb| cb.status.map(|f| unsafe { f(cb.context) }))
            .unwrap_or(0)
    }

    fn notify_reset(&self, kind: ResetKind) {
        if let Some(cb) = self.callbacks
            && let Some(reset) = cb.reset
        {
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

    fn resolve_io_assembly_size(&self, instance: u16, producing: bool) -> Result<usize, CipError> {
        self.inner
            .objects()
            .map_or(Err(CipError::AttributeNotSettable), |app| {
                app.resolve_io_assembly_size(instance, producing)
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
    state: u32,
    boi_accessed: bool,
    device: mem::MaybeUninit<FfiDevice>,
}

const _: () = assert!(mem::size_of::<DeviceSlot>() <= mem::size_of::<DnDeviceStorage>());
const _: () = assert!(mem::align_of::<DeviceSlot>() <= mem::align_of::<DnDeviceStorage>());

unsafe fn run_slot(
    storage: *mut DnDeviceStorage,
    operation: impl FnOnce(&mut DeviceSlot) -> i32,
) -> i32 {
    if !valid(storage) {
        return DN_INVALID;
    }
    let slot = storage.cast::<DeviceSlot>();
    let tag = unsafe { &raw mut (*slot).state };
    match unsafe { tag.read() } {
        LIVE => {}
        IN_CALL => return DN_BUSY,
        _ => return DN_STATE,
    }
    unsafe { tag.write(IN_CALL) };
    let result = operation(unsafe { &mut *slot });
    unsafe { tag.write(LIVE) };
    result
}

unsafe fn run(storage: *mut DnDeviceStorage, operation: impl FnOnce(&mut FfiDevice) -> i32) -> i32 {
    unsafe { run_slot(storage, |slot| operation(slot.device.assume_init_mut())) }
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
    let config = unsafe { &*config };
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
    let (mac_switch, mac_switch_raw) = match sw.mac_switch_mode {
        DN_SWITCH_DEFAULT => (MacSwitchMode::Hardware(config.mac_id), config.mac_id),
        DN_SWITCH_HARDWARE => (
            MacSwitchMode::Hardware(sw.mac_switch_value),
            sw.mac_switch_value,
        ),
        DN_SWITCH_SOFTWARE => (MacSwitchMode::Software, sw.mac_switch_value),
        _ => return DN_INVALID,
    };
    let (baud_switch, baud_switch_raw) = match sw.baud_switch_mode {
        DN_SWITCH_DEFAULT => (BaudSwitchMode::Hardware(config.baud_rate), config.baud_rate),
        DN_SWITCH_HARDWARE => (
            BaudSwitchMode::Hardware(sw.baud_switch_value),
            sw.baud_switch_value,
        ),
        DN_SWITCH_SOFTWARE => (BaudSwitchMode::Software, sw.baud_switch_value),
        _ => return DN_INVALID,
    };
    let dev_cfg = DeviceConfig::new(mac, identity)
        .with_baud_rate(baud_rate)
        .with_mode(mode)
        .with_cos_sample_period_ms(cos_period)
        .with_switches(SwitchConfig {
            mac_switch,
            baud_switch,
            mac_switch_raw,
            baud_switch_raw,
        });
    let slot = storage.cast::<DeviceSlot>();
    let tag = unsafe { &raw mut (*slot).state };
    match unsafe { tag.read() } {
        STORAGE_UNINITIALIZED => {}
        IN_CALL => return DN_BUSY,
        _ => return DN_STATE,
    }

    unsafe { (&raw mut (*slot).boi_accessed).write(false) };
    let device = Device::init_in_place(unsafe { &mut (*slot).device }, dev_cfg, dictionary);
    #[cfg(all(any(feature = "group2-only", feature = "ucmm"), feature = "poll"))]
    if mode != DeviceMode::Local
        && let Err(status) = bind_profile_default(device)
    {
        unsafe { (*slot).device.assume_init_drop() };
        return i32::from(status.code());
    }
    let _ = device;
    unsafe { tag.write(LIVE) };
    DN_OK
}

/// # Safety
/// Pass zeroed, aligned, caller-owned storage and a valid config as specified in `devicenet.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_init(
    storage: *mut DnDeviceStorage,
    storage_bytes: usize,
    config: *const DnDeviceConfig,
    device_type: u16,
) -> i32 {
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

/// # Safety
/// Storage must follow the initialization, lifetime and serialization contract in `devicenet.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_deinit(storage: *mut DnDeviceStorage) -> i32 {
    if !valid(storage) {
        return DN_INVALID;
    }
    let slot = storage.cast::<DeviceSlot>();
    let tag = unsafe { &raw mut (*slot).state };
    match unsafe { tag.read() } {
        LIVE => {}
        IN_CALL => return DN_BUSY,
        _ => return DN_STATE,
    }
    unsafe {
        tag.write(IN_CALL);
        (*slot).device.assume_init_drop();
        (&raw mut (*slot).boi_accessed).write(false);
        tag.write(STORAGE_UNINITIALIZED);
    }
    DN_OK
}

/// # Safety
/// Supply live device storage before `Online`/`CommunicationFault`, valid UTF-8 `name` (`1..=32` bytes),
/// and either `(NULL, 0)` or valid `callbacks` with `callbacks_bytes == sizeof(*callbacks)`.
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
        Some(unsafe { callbacks.read() })
    };
    let data = unsafe { slice::from_raw_parts(name, length) };
    if str::from_utf8(data).is_err() {
        return DN_INVALID;
    }
    let mut text = [0u8; identity_status::MAX_PRODUCT_NAME_LEN];
    text[..length].copy_from_slice(data);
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

/// # Safety
/// Supply a live, serialized device handle as specified in `devicenet.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_ucmm_body_formats(
    storage: *mut DnDeviceStorage,
    mask: u8,
) -> i32 {
    unsafe {
        run(storage, |device| {
            device
                .set_ucmm_body_formats(mask)
                .map_or_else(|error| i32::from(error.code()), |()| DN_OK)
        })
    }
}

/// # Safety
/// Supply a live, serialized device handle as specified in `devicenet.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_cos_sample_period_ms(
    storage: *mut DnDeviceStorage,
    period_ms: u64,
) -> i32 {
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

/// # Safety
/// Supply a live, serialized device handle as specified in `devicenet.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_notify_cos_dirty(storage: *mut DnDeviceStorage) -> i32 {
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

/// # Safety
/// The device and writable event byte must be live and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_take_retry_limit_reached(
    storage: *mut DnDeviceStorage,
    out: *mut u8,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        run(storage, |device| {
            if !cfg!(any(feature = "cos", feature = "cyclic")) || device.mode() == DeviceMode::Local
            {
                return i32::from(CipError::ServiceNotSupported.code());
            }
            out.write(u8::from(device.take_retry_limit_reached()));
            DN_OK
        })
    }
}

/// # Safety
/// The device is live and caller access is serialized.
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

/// # Safety
/// The caller serializes access to a live device instance.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_select_ack(
    storage: *mut DnDeviceStorage,
    input_instance: u16,
    output_instance: u16,
) -> i32 {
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

/// # Safety
/// Storage and the readable input frame must be live, disjoint and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_on_frame(
    storage: *mut DnDeviceStorage,
    frame: *const DnCanFrame,
) -> i32 {
    let frame = match unsafe { DnCanFrame::read_from(frame) } {
        Ok(frame) => frame,
        Err(error) => return error,
    };
    unsafe {
        run(storage, |dev| match dev.try_on_frame(&frame) {
            Ok(()) => DN_OK,
            Err(_) => DN_BUSY,
        })
    }
}

/// # Safety
/// Storage must follow the live instance contract. Supply monotonic time in milliseconds.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_on_time(storage: *mut DnDeviceStorage, now_ms: u64) -> i32 {
    unsafe {
        run(storage, |dev| {
            dev.on_time(now_ms);
            DN_OK
        })
    }
}

/// # Safety
/// Storage must follow the live instance contract in `devicenet.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_bus_off(storage: *mut DnDeviceStorage) -> i32 {
    unsafe {
        run(storage, |dev| {
            dev.bus_off();
            DN_OK
        })
    }
}

/// # Safety
/// Storage must follow the live instance contract in `devicenet.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_reset(storage: *mut DnDeviceStorage, reset_type: u8) -> i32 {
    if ResetKind::from_u8(reset_type).is_none() {
        return DN_INVALID;
    }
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

/// # Safety
/// Output and live storage must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_network_state(
    storage: *mut DnDeviceStorage,
    out: *mut u8,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        run(storage, |dev| {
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

/// # Safety
/// Storage must follow the live instance contract in `devicenet.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_update_hardware_switches(
    storage: *mut DnDeviceStorage,
    mac_switch: u8,
    baud_switch: u8,
) -> i32 {
    unsafe {
        run(storage, |dev| {
            dev.update_hardware_switches(mac_switch, baud_switch);
            DN_OK
        })
    }
}

/// # Safety
/// Output and live storage must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_mac_id(storage: *mut DnDeviceStorage, out: *mut u8) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        run(storage, |dev| {
            out.write(dev.mac().get());
            DN_OK
        })
    }
}

/// # Safety
/// Output and live storage must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_baud_rate(storage: *mut DnDeviceStorage, out: *mut u8) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        run(storage, |dev| {
            out.write(dev.baud_rate().as_u8());
            DN_OK
        })
    }
}

/// # Safety
/// Output and live storage must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_pending_baud_rate(
    storage: *mut DnDeviceStorage,
    out: *mut u8,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        run(storage, |dev| {
            out.write(dev.pending_baud_rate().as_u8());
            DN_OK
        })
    }
}

/// # Safety
/// The writable deadline and live storage must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_next_deadline(
    storage: *mut DnDeviceStorage,
    out: *mut u64,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        run(storage, |dev| {
            let Some(deadline) = dev.next_deadline() else {
                return DN_EMPTY;
            };
            out.write(deadline);
            DN_OK
        })
    }
}

/// # Safety
/// All pointers must satisfy `devicenet.h`'s lifetime, alignment and disjointness requirements.
/// Input and output may be null for zero length; written must always be writable.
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
    if !valid(written) {
        return DN_INVALID;
    }
    unsafe { written.write(0) };
    if !valid(req) {
        return DN_INVALID;
    }
    let data = match unsafe { read_input_slice(input, input_len) } {
        Ok(slice) => slice,
        Err(err) => return err,
    };
    let out_buf = match unsafe { write_output_slice(output, output_capacity) } {
        Ok(slice) => slice,
        Err(err) => return err,
    };
    unsafe {
        run_slot(storage, |slot| {
            let req = &*req;
            let attribute = match req.has_attribute {
                0 => None,
                1 => Some(req.attribute_id),
                _ => return DN_INVALID,
            };
            if req.class_id == class_id::DEVICENET
                && req.instance_id == 1
                && attribute == Some(attr::devicenet::BOI)
            {
                slot.boi_accessed = true;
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
            let dev = slot.device.assume_init_mut();
            match dev.dispatch(request, out_buf) {
                Ok(len) => {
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
            let nv = unsafe { &mut *(ctx.cast::<NvCtx>()) };
            if cap < 1 {
                return 2;
            }
            if key.class_id == 3
                && key.instance_id == 1
                && key.attribute_id == 3
                && let Some(v) = nv.boi
            {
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
            let nv = unsafe { &mut *(ctx.cast::<NvCtx>()) };
            if key.class_id == 3 && key.instance_id == 1 && key.attribute_id == 3 && len == 1 {
                nv.boi = Some(unsafe { data.read() });
                return 0;
            }
            2
        }
        unsafe extern "C" fn nv_clear(ctx: *mut c_void) -> i32 {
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
            let app = unsafe { &*(ctx.cast::<AppCtx>()) };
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
            let app = unsafe { &*(ctx.cast::<AppCtx>()) };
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
            let app = unsafe { &mut *(ctx.cast::<AppCtx>()) };
            let upd = unsafe { &*upd };
            if upd.fields & 1 != 0 {
                app.setpoint = upd.setpoint;
            }
            0
        }
        unsafe extern "C" fn on_reset(ctx: *mut c_void, kind: u8) {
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
            let nv = unsafe { &*(ctx.cast::<SwitchNv>()) };
            if key.class_id == 3 && key.instance_id == 1 && cap >= 1 {
                let slot = match key.attribute_id {
                    1 => nv.mac,
                    2 => nv.baud,
                    3 => nv.boi,
                    _ => return 2,
                };
                if let Some(v) = slot {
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
            let nv = unsafe { &mut *(ctx.cast::<SwitchNv>()) };
            if key.class_id == 3 && key.instance_id == 1 && len == 1 {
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

        // 2. Hardware out-of-range switch faults immediately.
        let fault_hw = DnSwitchConfig {
            mac_switch_mode: 1,
            baud_switch_mode: 1,
            mac_switch_value: 64,
            baud_switch_value: 1,
        };
        let fault_hw_cfg = DnDeviceConfig {
            switches: fault_hw,
            ..base_cfg
        };
        unsafe {
            assert_eq!(
                dn_device_init(&mut storage, DEVICE_STORAGE_BYTES, &fault_hw_cfg, 0x27),
                DN_OK
            );
            let mut net_state = 0xff;
            assert_eq!(dn_device_network_state(&mut storage, &mut net_state), DN_OK);
            assert_eq!(net_state, 3);
            assert_eq!(dn_device_deinit(&mut storage), DN_OK);
        }

        // 3. Hardware switches + runtime update_hardware_switches + 0x03/1/4 reset-to-0.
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

            // Out-of-range runtime switch reading is accepted and latches mismatch + 0x0200.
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
            assert_eq!(u16::from_le_bytes([buf[0], buf[1]]) & 0x0200, 0x0200);

            // 0x03/1/4 SET resets bus_off_counter to 0 regardless of non-zero payload.
            assert_eq!(dn_device_bus_off(&mut storage), DN_OK);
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
            unsafe { out.write(profiles::DnStandardValue::from(val)) };
            0
        }

        unsafe extern "C" fn sup_state(ctx: *mut c_void, out: *mut u8) -> u8 {
            let plant = unsafe { &*(ctx.cast::<CalPlant>()) };
            unsafe { out.write(plant.sup_state) };
            0
        }

        unsafe extern "C" fn sup_cmd(ctx: *mut c_void, _op: u8, _id: u8, next: u8) -> u8 {
            let plant = unsafe { &mut *(ctx.cast::<CalPlant>()) };
            plant.sup_state = next;
            0
        }

        unsafe extern "C" fn on_cal(
            ctx: *mut c_void,
            cmd: *const profiles::DnSensorCalibration,
        ) -> u8 {
            let plant = unsafe { &mut *(ctx.cast::<CalPlant>()) };
            plant.cal_calls += 1;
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
}
