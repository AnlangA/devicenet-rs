//! Device lifecycle and caller-owned static storage for the `DN_ABI_VERSION = 2` C11 ABI.

use super::*;
use core::{ffi::c_void, mem, ptr, str};
use devicenet_core::{
    BaudRate, CipError, ExplicitError, MacId, Node, ObjectDictionary, ObjectPath, Request,
    ResetKind,
};
use devicenet_device::{Device, DeviceConfig, DeviceMode, Identity, NetworkState, PredefinedConnection};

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
pub use transmit::{dn_device_pending_tx_tagged, dn_device_tx_complete};

const LIVE: u32 = 0x444e_0001;
const IN_CALL: u32 = 0x444e_0002;
const DEVICE_STORAGE_BYTES: usize = 1536;
const EXP_CAP: usize = 64;
const IO_CAP: usize = 16;

#[repr(C, align(8))]
pub struct DnDeviceStorage {
    bytes: [u8; DEVICE_STORAGE_BYTES],
}

#[repr(C)]
pub struct DnDeviceConfig {
    pub abi_version: u32,
    pub serial_number: u32,
    pub vendor_id: u16,
    pub product_code: u16,
    pub cos_sample_period_ms: u16,
    pub major_revision: u8,
    pub minor_revision: u8,
    pub mac_id: u8,
    pub baud_rate: u8,
    pub mode: u8,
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
    name: [u8; 32],
    length: u8,
    callbacks: Option<DnProductCallbacks>,
}

impl ProductInfo {
    const fn empty() -> Self {
        Self {
            has_name: false,
            name: [0; 32],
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
        (base | profile_extra | self.product.status()) & 0x0f04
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
    if config.abi_version != DN_ABI_VERSION {
        return DN_ABI;
    }
    let Some(mac) = MacId::new(config.mac_id) else {
        return DN_INVALID;
    };
    let Some(baud_rate) = BaudRate::from_u8(config.baud_rate) else {
        return DN_INVALID;
    };
    let mode = match config.mode {
        #[cfg(feature = "group2-only")]
        0 => DeviceMode::Group2Only,
        #[cfg(all(not(feature = "group2-only"), feature = "ucmm"))]
        0 => DeviceMode::Ucmm,
        #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
        0 => DeviceMode::Local,
        #[cfg(feature = "group2-only")]
        1 => DeviceMode::Group2Only,
        #[cfg(feature = "ucmm")]
        2 => DeviceMode::Ucmm,
        _ => return DN_INVALID,
    };
    let slot = storage.cast::<DeviceSlot>();
    let tag = unsafe { &raw mut (*slot).state };
    match unsafe { tag.read() } {
        0 => {}
        IN_CALL => return DN_BUSY,
        _ => return DN_STATE,
    }
    let identity = Identity {
        vendor_id: config.vendor_id,
        device_type,
        product_code: config.product_code,
        major_revision: config.major_revision,
        minor_revision: config.minor_revision,
        serial_number: config.serial_number,
    };
    let cos_period = if config.cos_sample_period_ms == 0 {
        1
    } else {
        u64::from(config.cos_sample_period_ms)
    };
    let dev_cfg = DeviceConfig::new(mac, identity)
        .with_baud_rate(baud_rate)
        .with_mode(mode)
        .with_cos_sample_period_ms(cos_period);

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
        tag.write(0);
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
    if name.is_null() || !(1..=32).contains(&length) {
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
    let mut text = [0u8; 32];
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
            if !cfg!(any(feature = "cos", feature = "cyclic"))
                || device.mode() == DeviceMode::Local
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
            if !cfg!(any(feature = "cos", feature = "cyclic"))
                || device.mode() == DeviceMode::Local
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
            if !cfg!(any(feature = "cos", feature = "cyclic"))
                || device.mode() == DeviceMode::Local
            {
                return i32::from(CipError::ServiceNotSupported.code());
            }
            out.write(u8::from(device.take_retry_limit_reached()));
            DN_OK
        })
    }
}

/// # Safety
/// Storage must follow the live instance, serialization and lifetime contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_select_poll(
    storage: *mut DnDeviceStorage,
    input_instance: u16,
    output_instance: u16,
) -> i32 {
    unsafe {
        run(storage, |device| {
            if !cfg!(feature = "poll") {
                return i32::from(CipError::ServiceNotSupported.code());
            }
            device
                .select_poll(input_instance, output_instance)
                .map_or_else(|error| i32::from(error.code()), |()| DN_OK)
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
pub unsafe extern "C" fn dn_device_reset(storage: *mut DnDeviceStorage) -> i32 {
    unsafe {
        run(storage, |dev| {
            dev.reset();
            DN_OK
        })
    }
}

/// # Safety
/// Storage must follow the live instance contract in `devicenet.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_reset_with(
    storage: *mut DnDeviceStorage,
    reset_type: u8,
) -> i32 {
    if ResetKind::from_u8(reset_type).is_none() {
        return DN_INVALID;
    }
    unsafe {
        run(storage, |dev| {
            let req = Request {
                service: 0x05,
                path: ObjectPath {
                    class: 0x01,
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
                NetworkState::AwaitingIdentity => 0,
                NetworkState::Checking => 1,
                NetworkState::Online => 2,
                NetworkState::CommunicationFault => 3,
            });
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
/// The writable frame and live storage must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_pending_tx(
    storage: *mut DnDeviceStorage,
    out: *mut DnCanFrame,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        run(storage, |dev| {
            let Some(frame) = dev.pending_tx() else {
                return DN_EMPTY;
            };
            out.write(frame.into());
            DN_OK
        })
    }
}

/// # Safety
/// Storage must follow the live instance contract. Confirm only the current pending frame.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_tx_result(storage: *mut DnDeviceStorage, sent: u8) -> i32 {
    if sent > 1 {
        return DN_INVALID;
    }
    unsafe {
        run(storage, |dev| {
            if dev.pending_tx().is_none() {
                return DN_EMPTY;
            }
            dev.tx_result(sent == 1);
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
            if req.class_id == 0x03 && req.instance_id == 1 && attribute == Some(3) {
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
            if key.class_id == 3 && key.instance_id == 1 && key.attribute_id == 3 && cap >= 1 {
                if let Some(v) = nv.boi {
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
            abi_version: DN_ABI_VERSION,
            serial_number: 0x1234_5678,
            vendor_id: 0x0042,
            product_code: 0x0099,
            cos_sample_period_ms: 0,
            major_revision: 1,
            minor_revision: 2,
            mac_id: 5,
            baud_rate: 1,
            mode: 0,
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
            assert_eq!(
                dn_device_bind_storage(&mut storage, &nv_cb, 4),
                DN_INVALID
            );
            assert_eq!(
                dn_device_bind_storage(&mut storage, &nv_cb, mem::size_of::<persistent::DnNvCallbacks>()),
                DN_OK
            );
            // Cannot bind storage twice.
            assert_eq!(
                dn_device_bind_storage(&mut storage, &nv_cb, mem::size_of::<persistent::DnNvCallbacks>()),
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
            assert_eq!(dn_device_tx_result(&mut storage, 1), DN_OK);
            assert_eq!(dn_device_on_time(&mut storage, 1_000), DN_OK);
            assert_eq!(dn_device_tx_result(&mut storage, 1), DN_OK);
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
            assert_eq!(dn_device_reset_with(&mut storage, 2), DN_INVALID);
            assert_eq!(dn_device_reset_with(&mut storage, 1), DN_OK);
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

        unsafe extern "C" fn read_mfc_int(
            ctx: *mut c_void,
            out: *mut mfc::DnMfcIntInputs,
        ) -> u8 {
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
                    base: emfc::DnEmfcFlowIntInputs {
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
            abi_version: DN_ABI_VERSION,
            serial_number: 1,
            vendor_id: 1,
            product_code: 1,
            cos_sample_period_ms: 0,
            major_revision: 1,
            minor_revision: 0,
            mac_id: 2,
            baud_rate: 0,
            mode: 0,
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
                dn_device_set_product_info(&mut mfc_dev, mfc_name.as_ptr(), mfc_name.len(), ptr::null(), 0),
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

            assert_eq!(dn_device_reset_with(&mut mfc_dev, 0), DN_OK);
            assert_eq!(mfc_ctx.last_reset, Some(0));
            assert_eq!(emfc_ctx.resets, 0);

            assert_eq!(dn_device_reset_with(&mut emfc_dev, 1), DN_OK);
            assert_eq!(emfc_ctx.last_reset, Some(1));

            assert_eq!(dn_device_deinit(&mut mfc_dev), DN_OK);
            assert_eq!(dn_device_deinit(&mut emfc_dev), DN_OK);
        }
    }
}
