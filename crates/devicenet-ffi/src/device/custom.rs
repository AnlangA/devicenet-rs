//! Custom CIP object dispatch hooks and generic slave I/O Assembly (`0x04`) tables for C11 FFI.

use super::{DN_IO_CAPACITY, DnDeviceStorage, run};
use crate::{DN_INVALID, DN_OK, DN_STATE, DnCipStatus, DnRequest, DnStatus, valid};
use core::ffi::c_void;
use core::num::NonZeroU16;
use core::{ptr, slice};
use devicenet_core::objects::{dispatch_class_object, write_value};
use devicenet_core::protocol::{additional_status, attr, can_id, class_id, service};
use devicenet_core::{
    AssemblyEndpoint, CipError, ExplicitError, IoAssemblyPair, IoDirection, IoMapping,
    NetworkState, PredefinedConnection, Request,
};
use devicenet_device::PredefinedCapability;

const ASSEMBLY_CLASS_REVISION: u16 = 2;

const SEMI_CLASS_MIN: u16 = 0x30;
const SEMI_CLASS_MAX: u16 = 0x34;

/// Assembly direction: device-produced input assembly (`0`).
pub const DN_IO_DIR_INPUT: u8 = 0;
/// Assembly direction: device-consumed output assembly (`1`).
pub const DN_IO_DIR_OUTPUT: u8 = 1;

/// Maximum number of vendor or generic Assembly (`0x04`) entries per device (`8`).
pub const DN_MAX_VENDOR_ASSEMBLIES: usize = 8;

/// Maximum number of custom CIP object classes registered per device (`8`).
pub const DN_MAX_CUSTOM_CLASSES: usize = 8;

/// C ABI descriptor for one vendor or generic Assembly (`dn_vendor_assembly_spec_t`).
///
/// MFC/EMFC profiles restrict `instance_id` to vendor instances `100..=199`; generic devices
/// initialized via [`dn_device_init`](crate::dn_device_init) accept any non-zero `instance_id`
/// (`1..=65535`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnVendorAssemblySpec {
    /// CIP Assembly (`0x04`) instance ID (`100..=199` for MFC/EMFC; `1..=65535` for generic).
    pub instance_id: u16,
    /// Assembly direction (`DN_IO_DIR_INPUT = 0` produced by device, `DN_IO_DIR_OUTPUT = 1` consumed by device).
    pub direction: u8,
    /// Exact payload length in bytes (`1..=DN_IO_CAPACITY`).
    pub byte_len: u8,
}

/// Callback reading an Assembly (`0x04`) wire image (`dn_read_vendor_assembly_fn`).
pub type DnReadVendorAssemblyFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        instance_id: u16,
        out: *mut u8,
        capacity: usize,
        written: *mut usize,
    ) -> DnCipStatus,
>;

/// Callback writing a consumed Output Assembly (`0x04`) wire image (`dn_write_vendor_assembly_fn`).
pub type DnWriteVendorAssemblyFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        instance_id: u16,
        data: *const u8,
        len: usize,
    ) -> DnCipStatus,
>;

/// Generic slave I/O Assembly (`0x04`) table and read/write callbacks (`dn_assembly_hooks_t`).
///
/// Passed to [`dn_device_set_assemblies`] on generic devices initialized via
/// [`dn_device_init`](crate::dn_device_init) before selecting predefined I/O connections or
/// entering `Online`. Descriptors are copied by value into device storage.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnAssemblyHooks {
    /// Opaque caller-owned context pointer forwarded unchanged to `read_assembly` and `write_assembly`.
    pub ctx: *mut c_void,
    /// Pointer to `assembly_count` unique Assembly descriptors (copied by value).
    pub assemblies: *const DnVendorAssemblySpec,
    /// Number of entries in `assemblies` (`0..=DN_MAX_VENDOR_ASSEMBLIES`).
    pub assembly_count: usize,
    /// Callback reading Assembly wire images (required when `assembly_count > 0`).
    pub read_assembly: DnReadVendorAssemblyFn,
    /// Callback writing Output Assembly wire images (required when any descriptor is an output).
    pub write_assembly: DnWriteVendorAssemblyFn,
}

/// Callback dispatching explicit CIP requests targeting registered custom classes
/// (`dn_custom_dispatch_fn`).
///
/// Receives the decoded request path/service (`req`), optional request payload
/// (`in_data[..in_len]`; `in_data` is `NULL` when `in_len == 0`), and a writable reply buffer
/// (`out_data[..out_cap]`; `out_data` is `NULL` when `out_cap == 0`).
///
/// - On success, write the reply byte length (`<= out_cap`) to `*out_len` and return
///   `DN_CIP_STATUS_SUCCESS` (`0`).
/// - On error, return any non-zero CIP General Status code (`0x01..=0xFF`). To attach a
///   `DeviceNet` additional status byte, write it to `*out_additional` and set
///   `*out_has_additional = 1`.
pub type DnCustomDispatchFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        req: *const DnRequest,
        in_data: *const u8,
        in_len: usize,
        out_data: *mut u8,
        out_cap: usize,
        out_len: *mut usize,
        out_additional: *mut u8,
        out_has_additional: *mut u8,
    ) -> DnCipStatus,
>;

/// Optional custom CIP object / vendor class extension hooks (`dn_custom_object_hooks_t`).
///
/// Registered before `Online` via [`dn_device_set_custom_objects`] on generic, MFC, or EMFC
/// devices. Declared `class_ids` are copied by value into device storage and automatically
/// advertised in Message Router (`0x02/1/1`) `Object_list`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnCustomObjectHooks {
    /// Opaque caller-owned context pointer forwarded unchanged to `dispatch`.
    pub ctx: *mut c_void,
    /// Callback handling explicit requests for declared custom classes (required when `class_count > 0`).
    pub dispatch: DnCustomDispatchFn,
    /// Pointer to `class_count` unique custom CIP Class IDs (copied by value).
    pub class_ids: *const u16,
    /// Number of entries in `class_ids` (`0..=DN_MAX_CUSTOM_CLASSES`).
    pub class_count: usize,
}

#[derive(Clone, Copy)]
struct GenericAssemblyEntry {
    endpoint: AssemblyEndpoint,
    direction: IoDirection,
}

impl GenericAssemblyEntry {
    const PLACEHOLDER: Self = Self {
        endpoint: AssemblyEndpoint::from_non_zero(NonZeroU16::MIN, NonZeroU16::MIN),
        direction: IoDirection::Produced,
    };

    const fn instance(self) -> u16 {
        self.endpoint.instance()
    }

    const fn byte_len_u16(self) -> u16 {
        self.endpoint.size()
    }

    const fn byte_len_usize(self) -> usize {
        self.endpoint.size() as usize
    }

    const fn is_output(self) -> bool {
        matches!(self.direction, IoDirection::Consumed)
    }

    const fn endpoint(self) -> AssemblyEndpoint {
        self.endpoint
    }
}

#[derive(Clone, Copy)]
pub(crate) struct GenericAssemblies {
    ctx: *mut c_void,
    specs: [GenericAssemblyEntry; DN_MAX_VENDOR_ASSEMBLIES],
    len: u8,
    read_cb: DnReadVendorAssemblyFn,
    write_cb: DnWriteVendorAssemblyFn,
    locked: bool,
}

impl GenericAssemblies {
    pub(crate) const fn empty() -> Self {
        Self {
            ctx: ptr::null_mut(),
            specs: [GenericAssemblyEntry::PLACEHOLDER; DN_MAX_VENDOR_ASSEMBLIES],
            len: 0,
            read_cb: None,
            write_cb: None,
            locked: false,
        }
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(crate) const fn is_locked(&self) -> bool {
        self.locked
    }

    pub(crate) fn lock(&mut self) {
        self.locked = true;
    }

    fn as_slice(&self) -> &[GenericAssemblyEntry] {
        self.specs.get(..usize::from(self.len)).unwrap_or(&[])
    }

    fn find(&self, instance: u16) -> Option<GenericAssemblyEntry> {
        self.as_slice()
            .iter()
            .copied()
            .find(|entry| entry.instance() == instance)
    }

    /// Validates and copies caller-provided generic Assembly descriptors by value.
    ///
    /// # Safety
    /// When `hooks.assembly_count > 0` and `hooks.assemblies` is non-null and aligned,
    /// `hooks.assemblies` must point to `hooks.assembly_count` initialized
    /// `DnVendorAssemblySpec` items readable for the duration of this call.
    unsafe fn from_raw(hooks: DnAssemblyHooks) -> Result<Self, DnStatus> {
        if hooks.assembly_count > DN_MAX_VENDOR_ASSEMBLIES {
            return Err(DN_INVALID);
        }
        if hooks.assembly_count == 0 {
            if hooks.read_assembly.is_some() || hooks.write_assembly.is_some() {
                return Err(DN_INVALID);
            }
            return Ok(Self::empty());
        }
        if !valid(hooks.assemblies) || hooks.read_assembly.is_none() {
            return Err(DN_INVALID);
        }
        // SAFETY: Caller guarantees `hooks.assemblies` points to `hooks.assembly_count` valid entries.
        let raw_slice = unsafe { slice::from_raw_parts(hooks.assemblies, hooks.assembly_count) };
        let mut table = Self::empty();
        let mut has_output = false;
        for (idx, item) in raw_slice.iter().enumerate() {
            let Some(endpoint) = AssemblyEndpoint::new(item.instance_id, u16::from(item.byte_len))
            else {
                return Err(DN_INVALID);
            };
            if usize::from(endpoint.size()) > DN_IO_CAPACITY {
                return Err(DN_INVALID);
            }
            let direction = match item.direction {
                DN_IO_DIR_INPUT => IoDirection::Produced,
                DN_IO_DIR_OUTPUT => {
                    has_output = true;
                    IoDirection::Consumed
                }
                _ => return Err(DN_INVALID),
            };
            let prev = table.specs.get(..idx).ok_or(DN_INVALID)?;
            if prev
                .iter()
                .any(|existing| existing.instance() == endpoint.instance())
            {
                return Err(DN_INVALID);
            }
            let slot = table.specs.get_mut(idx).ok_or(DN_INVALID)?;
            *slot = GenericAssemblyEntry {
                endpoint,
                direction,
            };
        }
        if has_output && hooks.write_assembly.is_none() {
            return Err(DN_INVALID);
        }
        table.ctx = hooks.ctx;
        table.len = u8::try_from(hooks.assembly_count).map_err(|_err| DN_INVALID)?;
        table.read_cb = hooks.read_assembly;
        table.write_cb = hooks.write_assembly;
        Ok(table)
    }

    pub(crate) fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        if self.is_empty() {
            return Err(CipError::AttributeNotSettable);
        }
        self.find(instance)
            .filter(|entry| entry.direction == direction)
            .map(GenericAssemblyEntry::byte_len_usize)
            .ok_or(CipError::InvalidAttributeValue)
    }

    pub(crate) fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        if self.is_empty() {
            return Err(CipError::ServiceNotSupported);
        }
        let produced = match pair.produced {
            None => None,
            Some(id) => Some(
                self.find(id)
                    .filter(|entry| entry.direction == IoDirection::Produced)
                    .ok_or(CipError::InvalidAttributeValue)?
                    .endpoint(),
            ),
        };
        let consumed = match pair.consumed {
            None => None,
            Some(id) => Some(
                self.find(id)
                    .filter(|entry| entry.direction == IoDirection::Consumed)
                    .ok_or(CipError::InvalidAttributeValue)?
                    .endpoint(),
            ),
        };
        Ok(IoMapping::new(produced, consumed))
    }

    pub(crate) fn predefined_mapping(
        &self,
        kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        if self.is_empty() {
            return Err(CipError::ServiceNotSupported);
        }
        match kind {
            PredefinedConnection::Explicit => {
                if !pair.is_empty() {
                    return Err(CipError::InvalidParameter);
                }
                Ok(IoMapping::EMPTY)
            }
            PredefinedConnection::BitStrobe => {
                let mapping = self.poll_mapping(pair)?;
                if mapping
                    .produced
                    .is_some_and(|ep| usize::from(ep.size()) > can_id::MAX_DLC)
                    || mapping.consumed.is_some_and(|ep| ep.size() > 1)
                {
                    return Err(CipError::InvalidParameter);
                }
                Ok(mapping)
            }
            PredefinedConnection::Poll
            | PredefinedConnection::MulticastPoll
            | PredefinedConnection::ChangeOfState
            | PredefinedConnection::Cyclic => self.poll_mapping(pair),
        }
    }

    fn stats(&self) -> (u16, u16) {
        let mut max_id = 0u16;
        for entry in self.as_slice() {
            max_id = max_id.max(entry.instance());
        }
        (max_id, u16::from(self.len))
    }

    fn read_image(
        &self,
        entry: GenericAssemblyEntry,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let expected = entry.byte_len_usize();
        let buf = output
            .get_mut(..expected)
            .ok_or(CipError::ReplyDataTooLarge)?;
        let read = self.read_cb.ok_or(CipError::ObjectDoesNotExist)?;
        let mut written = 0usize;
        // SAFETY: Callback pointer and `self.ctx` remain valid until replaced or `dn_device_deinit`;
        // `buf` is a valid mutable slice and `&raw mut written` is a local `usize`.
        let status = unsafe {
            read(
                self.ctx,
                entry.instance(),
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut written,
            )
        };
        status_to_explicit(status)?;
        if written > buf.len() {
            return Err(CipError::ReplyDataTooLarge.into());
        }
        if written != expected {
            return Err(CipError::ResourceUnavailable.into());
        }
        Ok(written)
    }

    fn write_image(&self, entry: GenericAssemblyEntry, data: &[u8]) -> Result<(), ExplicitError> {
        let expected = entry.byte_len_usize();
        if data.len() < expected {
            return Err(CipError::NotEnoughData.into());
        }
        if data.len() > expected {
            return Err(CipError::TooMuchData.into());
        }
        let write = self.write_cb.ok_or(CipError::ObjectDoesNotExist)?;
        // SAFETY: Callback pointer and `self.ctx` remain valid until replaced or `dn_device_deinit`;
        // `data` is a valid initialized byte slice of length `expected >= 1`.
        let status = unsafe { write(self.ctx, entry.instance(), data.as_ptr(), data.len()) };
        status_to_explicit(status)
    }

    pub(crate) fn dispatch_assembly(
        &self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        if self.is_empty() || request.path.class != class_id::ASSEMBLY {
            return Err(CipError::PathDestinationUnknown.into());
        }
        if request.path.instance == 0 {
            let (max_inst, num_inst) = self.stats();
            return Ok(dispatch_class_object(
                ASSEMBLY_CLASS_REVISION,
                max_inst,
                num_inst,
                request,
                output,
            )?);
        }
        let Some(entry) = self.find(request.path.instance) else {
            return Err(CipError::ObjectDoesNotExist.into());
        };
        // CIP Vol. 1 Ed. 3.37 §5A-5.4 / CIP PCTS §4.0: Input Assemblies only support GET (0x0E);
        // Output Assemblies support GET (0x0E) and SET (0x10).
        if request.service != service::GET_ATTRIBUTE_SINGLE
            && !(entry.is_output() && request.service == service::SET_ATTRIBUTE_SINGLE)
        {
            return Err(CipError::ServiceNotSupported.into());
        }
        let attr_id = request
            .path
            .attribute
            .ok_or(CipError::PathDestinationUnknown)?;
        match request.service {
            service::GET_ATTRIBUTE_SINGLE => {
                if !request.data.is_empty() {
                    return Err(CipError::TooMuchData.into());
                }
                match attr_id {
                    attr::assembly::DATA => self.read_image(entry, output),
                    attr::assembly::SIZE => {
                        Ok(write_value(output, &entry.byte_len_u16().to_le_bytes())?)
                    }
                    _ => Err(CipError::AttributeNotSupported.into()),
                }
            }
            service::SET_ATTRIBUTE_SINGLE => match attr_id {
                attr::assembly::DATA => {
                    self.write_image(entry, request.data)?;
                    Ok(0)
                }
                attr::assembly::SIZE => Err(CipError::AttributeNotSettable.into()),
                _ => Err(CipError::AttributeNotSupported.into()),
            },
            _ => Err(CipError::ServiceNotSupported.into()),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CustomObjects {
    ctx: *mut c_void,
    dispatch: DnCustomDispatchFn,
    classes: [u16; DN_MAX_CUSTOM_CLASSES],
    len: u8,
}

impl CustomObjects {
    pub(crate) const fn empty() -> Self {
        Self {
            ctx: ptr::null_mut(),
            dispatch: None,
            classes: [0; DN_MAX_CUSTOM_CLASSES],
            len: 0,
        }
    }

    fn as_slice(&self) -> &[u16] {
        self.classes.get(..usize::from(self.len)).unwrap_or(&[])
    }

    pub(crate) fn contains_class(&self, class: u16) -> bool {
        self.as_slice().contains(&class)
    }

    pub(crate) fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        for &cls in self.as_slice() {
            visit(cls);
        }
    }

    fn has_semiconductor_class(&self) -> bool {
        self.as_slice()
            .iter()
            .any(|&cls| (SEMI_CLASS_MIN..=SEMI_CLASS_MAX).contains(&cls))
    }

    /// Validates and copies caller-provided custom CIP class IDs by value.
    ///
    /// # Safety
    /// When `hooks.class_count > 0` and `hooks.class_ids` is non-null and aligned,
    /// `hooks.class_ids` must point to `hooks.class_count` initialized `u16` values readable for
    /// the duration of this call.
    unsafe fn from_raw(hooks: DnCustomObjectHooks) -> Result<Self, DnStatus> {
        if hooks.class_count > DN_MAX_CUSTOM_CLASSES {
            return Err(DN_INVALID);
        }
        if hooks.class_count == 0 {
            if hooks.dispatch.is_some() {
                return Err(DN_INVALID);
            }
            return Ok(Self::empty());
        }
        if !valid(hooks.class_ids) || hooks.dispatch.is_none() {
            return Err(DN_INVALID);
        }
        // SAFETY: Caller guarantees `hooks.class_ids` points to `hooks.class_count` valid `u16`s.
        let raw_slice = unsafe { slice::from_raw_parts(hooks.class_ids, hooks.class_count) };
        let mut table = Self::empty();
        for (idx, &cls) in raw_slice.iter().enumerate() {
            if cls == 0 || is_builtin_class(cls) {
                return Err(DN_INVALID);
            }
            let prev = table.classes.get(..idx).ok_or(DN_INVALID)?;
            if prev.contains(&cls) {
                return Err(DN_INVALID);
            }
            let slot = table.classes.get_mut(idx).ok_or(DN_INVALID)?;
            *slot = cls;
        }
        table.ctx = hooks.ctx;
        table.dispatch = hooks.dispatch;
        table.len = u8::try_from(hooks.class_count).map_err(|_err| DN_INVALID)?;
        Ok(table)
    }

    pub(crate) fn dispatch(
        &self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let Some(cb) = self.dispatch else {
            return Err(CipError::PathDestinationUnknown.into());
        };
        let raw_req = DnRequest {
            class_id: request.path.class,
            instance_id: request.path.instance,
            attribute_id: request.path.attribute.unwrap_or(0),
            service: request.service,
            has_attribute: u8::from(request.path.attribute.is_some()),
        };
        let in_ptr = if request.data.is_empty() {
            ptr::null()
        } else {
            request.data.as_ptr()
        };
        let out_ptr = if output.is_empty() {
            ptr::null_mut()
        } else {
            output.as_mut_ptr()
        };
        let mut out_len = 0usize;
        let mut out_additional = additional_status::NONE;
        let mut out_has_additional = 0u8;
        // SAFETY: Callback pointer and `self.ctx` remain valid until replaced or `dn_device_deinit`;
        // `raw_req`, `out_len`, `out_additional`, and `out_has_additional` are valid initialized
        // stack locals, and `in_ptr`/`out_ptr` match borrowed request/output slices.
        let status = unsafe {
            cb(
                self.ctx,
                &raw const raw_req,
                in_ptr,
                request.data.len(),
                out_ptr,
                output.len(),
                &raw mut out_len,
                &raw mut out_additional,
                &raw mut out_has_additional,
            )
        };
        if status == 0 {
            if out_len > output.len() {
                return Err(CipError::ReplyDataTooLarge.into());
            }
            Ok(out_len)
        } else {
            let additional = if out_has_additional != 0 {
                out_additional
            } else {
                additional_status::NONE
            };
            Err(ExplicitError::from_codes(status, additional)
                .unwrap_or_else(|| CipError::VendorSpecificError.into()))
        }
    }
}

const fn is_builtin_class(cls: u16) -> bool {
    matches!(
        cls,
        class_id::IDENTITY
            | class_id::MESSAGE_ROUTER
            | class_id::DEVICENET
            | class_id::ASSEMBLY
            | class_id::CONNECTION
            | class_id::ACK_HANDLER
    )
}

const fn status_to_explicit(code: DnCipStatus) -> Result<(), ExplicitError> {
    if code == 0 {
        Ok(())
    } else {
        match ExplicitError::from_codes(code, additional_status::NONE) {
            Some(err) => Err(err),
            None => Err(ExplicitError::from_cip(CipError::VendorSpecificError)),
        }
    }
}

/// Registers or clears custom CIP object / vendor class extension hooks before `Online`.
///
/// Works on generic devices ([`dn_device_init`](crate::dn_device_init)), MFC (`dn_mfc_init`), and
/// EMFC (`dn_emfc_init`). Declared `class_ids` (up to [`DN_MAX_CUSTOM_CLASSES`]) are copied by
/// value into device storage and automatically advertised in Message Router (`0x02/1/1`)
/// `Object_list`. Passing `{0}` (`class_count == 0`, `dispatch == NULL`) clears previously
/// registered custom classes.
///
/// Built-in CIP classes (`0x01..=0x05`, `0x2B`) and class ID `0` are always rejected with
/// [`DN_INVALID`]; on MFC/EMFC devices, semiconductor profile classes (`0x30..=0x34`) are also
/// rejected with [`DN_INVALID`]. Returns [`DN_STATE`] if `device` is inactive or already
/// `Online`/`CommunicationFault`, or [`DN_BUSY`](crate::DN_BUSY) on reentrant invocation.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `hooks` must point to an initialized [`DnCustomObjectHooks`]
///   disjoint from `device` for the duration of the call.
/// - When `hooks->class_count > 0`, `hooks->class_ids` must point to `hooks->class_count`
///   initialized `u16` values readable for the duration of the call.
/// - Any non-null `dispatch` callback pointer and `ctx` must remain valid until replaced or
///   [`dn_device_deinit`](crate::dn_device_deinit) completes; callbacks run synchronously and must
///   not unwind or `longjmp` across FFI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_custom_objects(
    device: *mut DnDeviceStorage,
    hooks: *const DnCustomObjectHooks,
) -> DnStatus {
    if !valid(hooks) {
        return DN_INVALID;
    }
    // SAFETY: `hooks` was validated non-null and aligned and points to initialized `DnCustomObjectHooks`.
    let raw = unsafe { hooks.read() };
    // SAFETY: Caller guarantees `raw.class_ids` points to `raw.class_count` readable `u16` entries.
    let parsed = match unsafe { CustomObjects::from_raw(raw) } {
        Ok(table) => table,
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
            let dict = dev.dictionary_mut();
            if dict.inner.is_profile() && parsed.has_semiconductor_class() {
                return DN_INVALID;
            }
            dict.custom = parsed;
            DN_OK
        })
    }
}

/// Registers or clears the I/O Assembly (`0x04`) table on a generic C slave before `Online`.
///
/// Applies only to generic devices initialized with [`dn_device_init`](crate::dn_device_init);
/// calling this on an MFC or EMFC device returns [`DN_STATE`]. Must be called before `Online` and
/// before binding any predefined I/O or ACK assembly via
/// [`dn_device_select_predefined`](crate::dn_device_select_predefined) /
/// [`dn_device_select_ack`](crate::dn_device_select_ack). Once registered, Assembly (`0x04`) is
/// advertised in Message Router (`0x02/1/1`), explicit `0x04` reads/writes and dynamic Poll
/// connection path configuration (`0x05/2/14`, `0x05/2/16`) are enabled, and predefined Poll,
/// Bit-Strobe, Multicast Poll, COS, and Cyclic connections can select any registered input/output
/// assembly pair.
///
/// Passing `{0}` (`assembly_count == 0`, `read_assembly == NULL`, `write_assembly == NULL`) clears
/// previously registered generic assemblies. Returns [`DN_OK`] on success, [`DN_INVALID`] on
/// invalid arguments/descriptors, [`DN_STATE`] if `device` is inactive, not generic, already
/// `Online`/`CommunicationFault`, or already has a bound I/O assembly, or [`DN_BUSY`](crate::DN_BUSY) on reentrant
/// invocation.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `hooks` must point to an initialized [`DnAssemblyHooks`] disjoint
///   from `device` for the duration of the call.
/// - When `hooks->assembly_count > 0`, `hooks->assemblies` must point to `hooks->assembly_count`
///   initialized [`DnVendorAssemblySpec`] elements readable for the duration of the call.
/// - Any non-null callback pointers and `ctx` must remain valid until replaced or
///   [`dn_device_deinit`](crate::dn_device_deinit) completes; callbacks run synchronously and must
///   not unwind or `longjmp` across FFI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_assemblies(
    device: *mut DnDeviceStorage,
    hooks: *const DnAssemblyHooks,
) -> DnStatus {
    if !valid(hooks) {
        return DN_INVALID;
    }
    // SAFETY: `hooks` was validated non-null and aligned and points to initialized `DnAssemblyHooks`.
    let raw = unsafe { hooks.read() };
    // SAFETY: Caller guarantees `raw.assemblies` points to `raw.assembly_count` readable descriptors.
    let parsed = match unsafe { GenericAssemblies::from_raw(raw) } {
        Ok(table) => table,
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
            let any_io_configured = [
                PredefinedConnection::Poll,
                PredefinedConnection::BitStrobe,
                PredefinedConnection::MulticastPoll,
                PredefinedConnection::ChangeOfState,
                PredefinedConnection::Cyclic,
            ]
            .into_iter()
            .any(|conn| dev.predefined_capability(conn) == PredefinedCapability::Allocatable);
            if any_io_configured {
                return DN_STATE;
            }
            let Some(assemblies) = dev.dictionary_mut().inner.generic_assemblies_mut() else {
                return DN_STATE;
            };
            if assemblies.is_locked() {
                return DN_STATE;
            }
            *assemblies = parsed;
            DN_OK
        })
    }
}
