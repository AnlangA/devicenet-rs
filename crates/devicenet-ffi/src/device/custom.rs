//! Unified C11 FFI extensions for custom CIP classes, custom attributes, and custom assemblies.
//!
//! All three extension APIs share the same pre-`Online` registration contract and work identically
//! across generic ([`dn_device_init`](crate::dn_device_init)), MFC (`dn_mfc_init`), and EMFC
//! (`dn_emfc_init`) devices:
//!
//! - [`dn_device_set_custom_classes`]: registers up to [`DN_MAX_CUSTOM_CLASSES`] (`8`) custom CIP
//!   classes, automatically advertised in Message Router `0x02/1/1` (`Object_list`).
//! - [`dn_device_set_custom_attributes`]: registers up to [`DN_MAX_CUSTOM_ATTRS`] (`16`) custom
//!   attributes (`attr_id >= 100`) on existing built-in (`0x01..=0x05`, `0x2B`) or profile
//!   (`0x30..=0x34`) classes, with automatic read-only `0x0E` (`AttributeNotSettable`) enforcement.
//! - [`dn_device_set_assemblies`]: registers up to [`DN_MAX_CUSTOM_ASSEMBLIES`] (`8`) I/O
//!   Assemblies (`0x04`) — instances `1..=65535` on generic slaves, or vendor instances `100..=199`
//!   automatically wired into `FlowControllerProfile` on MFC/EMFC devices.

#[cfg(any(feature = "mfc", feature = "emfc"))]
use super::profiles::VendorAssemblyTable;
use super::{DN_IO_CAPACITY, DnDeviceStorage, ProfileDictionary, run};
use crate::{DN_INVALID, DN_OK, DN_STATE, DnCipStatus, DnRequest, DnStatus, valid};
use core::ffi::c_void;
use core::num::NonZeroU16;
use core::{ptr, slice};
use devicenet_core::objects::{dispatch_class_object, write_value};
use devicenet_core::protocol::{additional_status, attr, can_id, class_id, service};
use devicenet_core::{
    AssemblyEndpoint, CipError, ExplicitError, IoAssemblyPair, IoDirection, IoMapping,
    NetworkState, ObjectPath, PredefinedConnection, Request,
};
use devicenet_device::PredefinedCapability;

const ASSEMBLY_CLASS_REVISION: u16 = 2;

const SEMI_CLASS_MIN: u16 = 0x30;
const SEMI_CLASS_MAX: u16 = 0x34;

/// Minimum allowed CIP Attribute ID for custom attributes (`100`).
///
/// Enforcing `attr_id >= 100` prevents custom attribute registrations from shadowing standard
/// CIP attributes on built-in (`0x01..=0x05`, `0x2B`) or semiconductor (`0x30..=0x34`) classes.
pub const DN_CUSTOM_ATTR_MIN_ID: u16 = 100;

/// Assembly direction: device-produced input assembly (`0`).
pub const DN_IO_DIR_INPUT: u8 = 0;
/// Assembly direction: device-consumed output assembly (`1`).
pub const DN_IO_DIR_OUTPUT: u8 = 1;

/// Maximum number of custom or generic Assembly (`0x04`) entries per device (`8`).
pub const DN_MAX_CUSTOM_ASSEMBLIES: usize = 8;

/// Maximum number of custom CIP object classes registered per device (`8`).
pub const DN_MAX_CUSTOM_CLASSES: usize = 8;

/// Maximum number of custom CIP attribute descriptors registered per device (`16`).
pub const DN_MAX_CUSTOM_ATTRS: usize = 16;

/// Custom CIP attribute access mode (`dn_attr_access_t`, `DN_ATTR_ACCESS_*`).
pub type DnAttrAccess = u8;

/// Custom CIP attribute is read-only; `Set_Attribute_Single` (`0x10`) returns `0x0E` (`0`).
pub const DN_ATTR_ACCESS_RO: DnAttrAccess = 0;
/// Custom CIP attribute is readable and writable (`1`).
pub const DN_ATTR_ACCESS_RW: DnAttrAccess = 1;

/// C ABI descriptor for one custom or generic Assembly (`dn_assembly_spec_t`).
///
/// Generic devices initialized via [`dn_device_init`](crate::dn_device_init) accept any non-zero
/// `instance_id` (`1..=65535`); MFC and EMFC profiles restrict `instance_id` to vendor instances
/// `100..=199`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnAssemblySpec {
    /// CIP Assembly (`0x04`) instance ID (`1..=65535` generic; `100..=199` MFC/EMFC).
    pub instance_id: u16,
    /// Assembly direction (`DN_IO_DIR_INPUT = 0` produced by device, `DN_IO_DIR_OUTPUT = 1` consumed by device).
    pub direction: u8,
    /// Exact payload length in bytes (`1..=DN_IO_CAPACITY`).
    pub byte_len: u8,
}

/// Callback reading an Assembly (`0x04`) wire image (`dn_read_assembly_fn`).
pub type DnReadAssemblyFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        instance_id: u16,
        out: *mut u8,
        capacity: usize,
        written: *mut usize,
    ) -> DnCipStatus,
>;

/// Callback writing a consumed Output Assembly (`0x04`) wire image (`dn_write_assembly_fn`).
pub type DnWriteAssemblyFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        instance_id: u16,
        data: *const u8,
        len: usize,
    ) -> DnCipStatus,
>;

/// Unified I/O Assembly (`0x04`) table and read/write callbacks (`dn_assembly_hooks_t`).
///
/// Passed to [`dn_device_set_assemblies`] on generic, MFC, or EMFC devices before `Online` and
/// before binding affected I/O assemblies. Descriptors are copied by value into device storage.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnAssemblyHooks {
    /// Opaque caller-owned context pointer forwarded unchanged to `read_assembly` and `write_assembly`.
    pub ctx: *mut c_void,
    /// Pointer to `assembly_count` unique Assembly descriptors (copied by value).
    pub assemblies: *const DnAssemblySpec,
    /// Number of entries in `assemblies` (`0..=DN_MAX_CUSTOM_ASSEMBLIES`).
    pub assembly_count: usize,
    /// Callback reading Assembly wire images (required when `assembly_count > 0`).
    pub read_assembly: DnReadAssemblyFn,
    /// Callback writing Output Assembly wire images (required when any descriptor is an output).
    pub write_assembly: DnWriteAssemblyFn,
}

impl Default for DnAssemblyHooks {
    fn default() -> Self {
        Self {
            ctx: ptr::null_mut(),
            assemblies: ptr::null(),
            assembly_count: 0,
            read_assembly: None,
            write_assembly: None,
        }
    }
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

/// Custom CIP class extension hooks (`dn_custom_class_hooks_t`).
///
/// Registered before `Online` via [`dn_device_set_custom_classes`] on generic, MFC, or EMFC
/// devices. Declared `class_ids` are copied by value into device storage and automatically
/// advertised in Message Router (`0x02/1/1`) `Object_list`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnCustomClassHooks {
    /// Opaque caller-owned context pointer forwarded unchanged to `dispatch`.
    pub ctx: *mut c_void,
    /// Callback handling explicit requests for declared custom classes (required when `class_count > 0`).
    pub dispatch: DnCustomDispatchFn,
    /// Pointer to `class_count` unique custom CIP Class IDs (copied by value).
    pub class_ids: *const u16,
    /// Number of entries in `class_ids` (`0..=DN_MAX_CUSTOM_CLASSES`).
    pub class_count: usize,
}

impl Default for DnCustomClassHooks {
    fn default() -> Self {
        Self {
            ctx: ptr::null_mut(),
            dispatch: None,
            class_ids: ptr::null(),
            class_count: 0,
        }
    }
}

/// C ABI descriptor for one custom CIP attribute on an existing class (`dn_custom_attr_spec_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnCustomAttrSpec {
    /// Target CIP Object Class ID (must be non-zero).
    pub class_id: u16,
    /// Target CIP Instance ID (`0` matches any existing non-zero instance; `>= 1` matches that exact instance).
    pub instance_id: u16,
    /// Target CIP Attribute ID (must be `>= DN_CUSTOM_ATTR_MIN_ID`, i.e. `>= 100`).
    pub attr_id: u16,
    /// Attribute access mode (`DN_ATTR_ACCESS_RO = 0` or `DN_ATTR_ACCESS_RW = 1`).
    pub access: DnAttrAccess,
}

/// Callback reading a registered custom CIP attribute (`dn_read_custom_attr_fn`).
///
/// On success, write the encoded attribute bytes into `out_data[..out_cap]`, store the written
/// byte length (`<= out_cap`) in `*out_len`, and return `DN_CIP_STATUS_SUCCESS` (`0`).
pub type DnReadCustomAttrFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        class_id: u16,
        instance_id: u16,
        attr_id: u16,
        out_data: *mut u8,
        out_cap: usize,
        out_len: *mut usize,
    ) -> DnCipStatus,
>;

/// Callback writing a registered read-write custom CIP attribute (`dn_write_custom_attr_fn`).
///
/// Receives `data[..len]` (`data` is `NULL` when `len == 0`) and returns `DN_CIP_STATUS_SUCCESS`
/// (`0`) on success or any standard CIP General Status code (`0x01..=0xFF`) on error.
pub type DnWriteCustomAttrFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        class_id: u16,
        instance_id: u16,
        attr_id: u16,
        data: *const u8,
        len: usize,
    ) -> DnCipStatus,
>;

/// Custom CIP attribute table and callbacks (`dn_custom_attr_hooks_t`).
///
/// Registered before `Online` via [`dn_device_set_custom_attributes`] on generic, MFC, or EMFC
/// devices. Descriptors are copied by value into device storage.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnCustomAttrHooks {
    /// Opaque caller-owned context pointer forwarded unchanged to `read_attr` and `write_attr`.
    pub ctx: *mut c_void,
    /// Pointer to `attr_count` unique, non-overlapping custom attribute descriptors (copied by value).
    pub attrs: *const DnCustomAttrSpec,
    /// Number of entries in `attrs` (`0..=DN_MAX_CUSTOM_ATTRS`).
    pub attr_count: usize,
    /// Callback reading custom attributes (required when `attr_count > 0`).
    pub read_attr: DnReadCustomAttrFn,
    /// Callback writing custom attributes (required when any descriptor uses `DN_ATTR_ACCESS_RW`).
    pub write_attr: DnWriteCustomAttrFn,
}

impl Default for DnCustomAttrHooks {
    fn default() -> Self {
        Self {
            ctx: ptr::null_mut(),
            attrs: ptr::null(),
            attr_count: 0,
            read_attr: None,
            write_attr: None,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct AssemblyEntry {
    endpoint: AssemblyEndpoint,
    direction: IoDirection,
}

impl AssemblyEntry {
    const PLACEHOLDER: Self = Self {
        endpoint: AssemblyEndpoint::from_non_zero(NonZeroU16::MIN, NonZeroU16::MIN),
        direction: IoDirection::Produced,
    };

    pub(crate) const fn instance(self) -> u16 {
        self.endpoint.instance()
    }

    #[cfg(any(feature = "mfc", feature = "emfc"))]
    pub(crate) const fn direction(self) -> IoDirection {
        self.direction
    }

    pub(crate) const fn byte_len_u16(self) -> u16 {
        self.endpoint.size()
    }

    pub(crate) const fn byte_len_usize(self) -> usize {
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
    specs: [AssemblyEntry; DN_MAX_CUSTOM_ASSEMBLIES],
    len: u8,
    read_cb: DnReadAssemblyFn,
    write_cb: DnWriteAssemblyFn,
    locked: bool,
}

impl GenericAssemblies {
    pub(crate) const fn empty() -> Self {
        Self {
            ctx: ptr::null_mut(),
            specs: [AssemblyEntry::PLACEHOLDER; DN_MAX_CUSTOM_ASSEMBLIES],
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

    #[cfg(any(feature = "mfc", feature = "emfc"))]
    pub(crate) fn ctx(&self) -> *mut c_void {
        self.ctx
    }

    #[cfg(any(feature = "mfc", feature = "emfc"))]
    pub(crate) fn read_cb(&self) -> DnReadAssemblyFn {
        self.read_cb
    }

    #[cfg(any(feature = "mfc", feature = "emfc"))]
    pub(crate) fn write_cb(&self) -> DnWriteAssemblyFn {
        self.write_cb
    }

    pub(crate) fn as_slice(&self) -> &[AssemblyEntry] {
        self.specs.get(..usize::from(self.len)).unwrap_or(&[])
    }

    fn find(&self, instance: u16) -> Option<AssemblyEntry> {
        self.as_slice()
            .iter()
            .copied()
            .find(|entry| entry.instance() == instance)
    }

    /// Validates and copies caller-provided Assembly descriptors by value.
    ///
    /// # Safety
    /// When `hooks.assembly_count > 0` and `hooks.assemblies` is non-null and aligned,
    /// `hooks.assemblies` must point to `hooks.assembly_count` initialized `DnAssemblySpec` items
    /// readable for the duration of this call.
    pub(crate) unsafe fn from_raw(hooks: DnAssemblyHooks) -> Result<Self, DnStatus> {
        if hooks.assembly_count > DN_MAX_CUSTOM_ASSEMBLIES {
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
            *slot = AssemblyEntry {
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
            .map(AssemblyEntry::byte_len_usize)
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

    fn read_image(&self, entry: AssemblyEntry, output: &mut [u8]) -> Result<usize, ExplicitError> {
        let expected = entry.byte_len_usize();
        let buf = output
            .get_mut(..expected)
            .ok_or(CipError::ReplyDataTooLarge)?;
        let read = self.read_cb.ok_or(CipError::ObjectDoesNotExist)?;
        let mut written = 0usize;
        let buf_ptr = if buf.is_empty() {
            ptr::null_mut()
        } else {
            buf.as_mut_ptr()
        };
        // SAFETY: Callback pointer and `self.ctx` remain valid until replaced or `dn_device_deinit`;
        // `buf_ptr` matches `buf` (or `NULL` when empty) and `&raw mut written` is a local `usize`.
        let status = unsafe {
            read(
                self.ctx,
                entry.instance(),
                buf_ptr,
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

    fn write_image(&self, entry: AssemblyEntry, data: &[u8]) -> Result<(), ExplicitError> {
        let expected = entry.byte_len_usize();
        if data.len() < expected {
            return Err(CipError::NotEnoughData.into());
        }
        if data.len() > expected {
            return Err(CipError::TooMuchData.into());
        }
        let write = self.write_cb.ok_or(CipError::ObjectDoesNotExist)?;
        let data_ptr = if data.is_empty() {
            ptr::null()
        } else {
            data.as_ptr()
        };
        // SAFETY: Callback pointer and `self.ctx` remain valid until replaced or `dn_device_deinit`;
        // `data_ptr` points to `data.len()` initialized bytes (or `NULL` when empty).
        let status = unsafe { write(self.ctx, entry.instance(), data_ptr, data.len()) };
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
pub(crate) struct CustomClasses {
    ctx: *mut c_void,
    dispatch: DnCustomDispatchFn,
    classes: [u16; DN_MAX_CUSTOM_CLASSES],
    len: u8,
}

impl CustomClasses {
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
    unsafe fn from_raw(hooks: DnCustomClassHooks) -> Result<Self, DnStatus> {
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

#[derive(Clone, Copy, Eq, PartialEq)]
enum AttrAccess {
    ReadOnly,
    ReadWrite,
}

#[derive(Clone, Copy)]
pub(crate) struct CustomAttrEntry {
    class_id: u16,
    instance_id: u16,
    attr_id: u16,
    access: AttrAccess,
}

impl CustomAttrEntry {
    const PLACEHOLDER: Self = Self {
        class_id: 0,
        instance_id: 0,
        attr_id: DN_CUSTOM_ATTR_MIN_ID,
        access: AttrAccess::ReadOnly,
    };

    pub(crate) const fn is_wildcard(self) -> bool {
        self.instance_id == 0
    }

    const fn conflicts_with(self, other: Self) -> bool {
        self.class_id == other.class_id
            && self.attr_id == other.attr_id
            && (self.instance_id == other.instance_id
                || self.instance_id == 0
                || other.instance_id == 0)
    }

    const fn matches(self, path: ObjectPath, attr_id: u16) -> bool {
        self.class_id == path.class
            && self.attr_id == attr_id
            && (self.instance_id == 0 || self.instance_id == path.instance)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CustomAttributes {
    ctx: *mut c_void,
    read_attr: DnReadCustomAttrFn,
    write_attr: DnWriteCustomAttrFn,
    specs: [CustomAttrEntry; DN_MAX_CUSTOM_ATTRS],
    len: u8,
}

impl CustomAttributes {
    pub(crate) const fn empty() -> Self {
        Self {
            ctx: ptr::null_mut(),
            read_attr: None,
            write_attr: None,
            specs: [CustomAttrEntry::PLACEHOLDER; DN_MAX_CUSTOM_ATTRS],
            len: 0,
        }
    }

    fn as_slice(&self) -> &[CustomAttrEntry] {
        self.specs.get(..usize::from(self.len)).unwrap_or(&[])
    }

    pub(crate) fn find_for_request(
        &self,
        path: ObjectPath,
        req_service: u8,
    ) -> Option<CustomAttrEntry> {
        if path.instance == 0
            || !matches!(
                req_service,
                service::GET_ATTRIBUTE_SINGLE | service::SET_ATTRIBUTE_SINGLE
            )
        {
            return None;
        }
        let attr_id = path.attribute?;
        if attr_id < DN_CUSTOM_ATTR_MIN_ID {
            return None;
        }
        self.as_slice()
            .iter()
            .copied()
            .find(|entry| entry.matches(path, attr_id))
    }

    /// Validates and copies caller-provided custom CIP attribute descriptors by value.
    ///
    /// # Safety
    /// When `hooks.attr_count > 0` and `hooks.attrs` is non-null and aligned, `hooks.attrs` must
    /// point to `hooks.attr_count` initialized `DnCustomAttrSpec` elements readable for the
    /// duration of this call.
    unsafe fn from_raw(hooks: DnCustomAttrHooks) -> Result<Self, DnStatus> {
        if hooks.attr_count > DN_MAX_CUSTOM_ATTRS {
            return Err(DN_INVALID);
        }
        if hooks.attr_count == 0 {
            if hooks.read_attr.is_some() || hooks.write_attr.is_some() {
                return Err(DN_INVALID);
            }
            return Ok(Self::empty());
        }
        if !valid(hooks.attrs) || hooks.read_attr.is_none() {
            return Err(DN_INVALID);
        }
        // SAFETY: Caller guarantees `hooks.attrs` points to `hooks.attr_count` valid entries.
        let raw_slice = unsafe { slice::from_raw_parts(hooks.attrs, hooks.attr_count) };
        let mut table = Self::empty();
        let mut has_rw = false;
        for (idx, item) in raw_slice.iter().enumerate() {
            if item.class_id == 0 || item.attr_id < DN_CUSTOM_ATTR_MIN_ID {
                return Err(DN_INVALID);
            }
            let access = match item.access {
                DN_ATTR_ACCESS_RO => AttrAccess::ReadOnly,
                DN_ATTR_ACCESS_RW => {
                    has_rw = true;
                    AttrAccess::ReadWrite
                }
                _ => return Err(DN_INVALID),
            };
            let entry = CustomAttrEntry {
                class_id: item.class_id,
                instance_id: item.instance_id,
                attr_id: item.attr_id,
                access,
            };
            let prev = table.specs.get(..idx).ok_or(DN_INVALID)?;
            if prev.iter().any(|existing| existing.conflicts_with(entry)) {
                return Err(DN_INVALID);
            }
            let slot = table.specs.get_mut(idx).ok_or(DN_INVALID)?;
            *slot = entry;
        }
        if has_rw && hooks.write_attr.is_none() {
            return Err(DN_INVALID);
        }
        table.ctx = hooks.ctx;
        table.read_attr = hooks.read_attr;
        table.write_attr = hooks.write_attr;
        table.len = u8::try_from(hooks.attr_count).map_err(|_err| DN_INVALID)?;
        Ok(table)
    }

    pub(crate) fn dispatch(
        &self,
        entry: CustomAttrEntry,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let attr_id = request
            .path
            .attribute
            .ok_or(CipError::PathDestinationUnknown)?;
        match request.service {
            service::GET_ATTRIBUTE_SINGLE => {
                if !request.data.is_empty() {
                    return Err(CipError::TooMuchData.into());
                }
                let read = self.read_attr.ok_or(CipError::AttributeNotSupported)?;
                let out_ptr = if output.is_empty() {
                    ptr::null_mut()
                } else {
                    output.as_mut_ptr()
                };
                let mut out_len = 0usize;
                // SAFETY: Callback pointer and `self.ctx` remain valid until replaced or
                // `dn_device_deinit`; `out_ptr` matches `output` and `&raw mut out_len` is local.
                let status = unsafe {
                    read(
                        self.ctx,
                        request.path.class,
                        request.path.instance,
                        attr_id,
                        out_ptr,
                        output.len(),
                        &raw mut out_len,
                    )
                };
                status_to_explicit(status)?;
                if out_len > output.len() {
                    return Err(CipError::ReplyDataTooLarge.into());
                }
                Ok(out_len)
            }
            service::SET_ATTRIBUTE_SINGLE => {
                if entry.access == AttrAccess::ReadOnly {
                    return Err(CipError::AttributeNotSettable.into());
                }
                let write = self.write_attr.ok_or(CipError::AttributeNotSettable)?;
                let in_ptr = if request.data.is_empty() {
                    ptr::null()
                } else {
                    request.data.as_ptr()
                };
                // SAFETY: Callback pointer and `self.ctx` remain valid until replaced or
                // `dn_device_deinit`; `in_ptr` matches `request.data`.
                let status = unsafe {
                    write(
                        self.ctx,
                        request.path.class,
                        request.path.instance,
                        attr_id,
                        in_ptr,
                        request.data.len(),
                    )
                };
                status_to_explicit(status)?;
                Ok(0)
            }
            _ => Err(CipError::ServiceNotSupported.into()),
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

/// Registers or clears custom CIP class extension hooks before `Online`.
///
/// Works identically on generic devices ([`dn_device_init`](crate::dn_device_init)), MFC
/// (`dn_mfc_init`), and EMFC (`dn_emfc_init`). Declared `class_ids` (up to
/// [`DN_MAX_CUSTOM_CLASSES`]) are copied by value into device storage and automatically
/// advertised in Message Router (`0x02/1/1`) `Object_list`. Passing `{0}` (`class_count == 0`,
/// `dispatch == NULL`) clears previously registered custom classes.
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
/// - If non-null and aligned, `hooks` must point to an initialized [`DnCustomClassHooks`] disjoint
///   from `device` for the duration of the call.
/// - When `hooks->class_count > 0`, `hooks->class_ids` must point to `hooks->class_count`
///   initialized `u16` values readable for the duration of the call.
/// - Any non-null `dispatch` callback pointer and `ctx` must remain valid until replaced or
///   [`dn_device_deinit`](crate::dn_device_deinit) completes; callbacks run synchronously and must
///   not unwind or `longjmp` across FFI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_custom_classes(
    device: *mut DnDeviceStorage,
    hooks: *const DnCustomClassHooks,
) -> DnStatus {
    if !valid(hooks) {
        return DN_INVALID;
    }
    // SAFETY: `hooks` was validated non-null and aligned and points to initialized `DnCustomClassHooks`.
    let raw = unsafe { hooks.read() };
    // SAFETY: Caller guarantees `raw.class_ids` points to `raw.class_count` readable `u16` entries.
    let parsed = match unsafe { CustomClasses::from_raw(raw) } {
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
            dict.custom_classes = parsed;
            DN_OK
        })
    }
}

/// Registers or clears custom CIP attributes on existing classes before `Online`.
///
/// Works identically on generic devices ([`dn_device_init`](crate::dn_device_init)), MFC
/// (`dn_mfc_init`), and EMFC (`dn_emfc_init`), targeting both built-in classes (`0x01..=0x05`,
/// `0x2B`) and semiconductor profile classes (`0x30..=0x34`). Up to [`DN_MAX_CUSTOM_ATTRS`]
/// descriptors are copied by value into device storage. Passing `{0}` (`attr_count == 0`,
/// `read_attr == NULL`, `write_attr == NULL`) clears previously registered custom attributes.
///
/// Validation rejects `class_id == 0`, `attr_id < DN_CUSTOM_ATTR_MIN_ID` (`100`), duplicate
/// `(class_id, instance_id, attr_id)` or overlapping wildcard (`instance_id == 0`) / specific
/// rules, invalid `access` values, missing `read_attr`, or missing `write_attr` when any entry
/// has [`DN_ATTR_ACCESS_RW`]. Read-only entries automatically reject `Set_Attribute_Single`
/// (`0x10`) with CIP status `0x0E` (`AttributeNotSettable`) before calling C.
///
/// Returns [`DN_OK`] on success, [`DN_INVALID`] on invalid arguments/descriptors, [`DN_STATE`] if
/// `device` is inactive or already `Online`/`CommunicationFault`, or [`DN_BUSY`](crate::DN_BUSY)
/// on reentrant invocation.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `hooks` must point to an initialized [`DnCustomAttrHooks`] disjoint
///   from `device` for the duration of the call.
/// - When `hooks->attr_count > 0`, `hooks->attrs` must point to `hooks->attr_count` initialized
///   [`DnCustomAttrSpec`] items readable for the duration of the call.
/// - Any non-null callback pointers and `ctx` must remain valid until replaced or
///   [`dn_device_deinit`](crate::dn_device_deinit) completes; callbacks run synchronously and must
///   not unwind or `longjmp` across FFI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_set_custom_attributes(
    device: *mut DnDeviceStorage,
    hooks: *const DnCustomAttrHooks,
) -> DnStatus {
    if !valid(hooks) {
        return DN_INVALID;
    }
    // SAFETY: `hooks` was validated non-null and aligned and points to initialized `DnCustomAttrHooks`.
    let raw = unsafe { hooks.read() };
    // SAFETY: Caller guarantees `raw.attrs` points to `raw.attr_count` readable descriptors.
    let parsed = match unsafe { CustomAttributes::from_raw(raw) } {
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
            dev.dictionary_mut().custom_attrs = parsed;
            DN_OK
        })
    }
}

/// Registers or clears custom / generic I/O Assemblies (`0x04`) before `Online`.
///
/// Provides one unified assembly registration API across all three device kinds:
///
/// - **Generic devices** ([`dn_device_init`](crate::dn_device_init)): accepts any unique non-zero
///   `instance_id` (`1..=65535`), advertises `0x04` in Message Router `0x02/1/1`, enables explicit
///   `0x04` access and dynamic path configuration, and unlocks predefined I/O binding. Must be
///   called before binding any predefined I/O or ACK assembly.
/// - **MFC / EMFC devices** (`dn_mfc_init`, `dn_emfc_init`): validates every `instance_id` into
///   the ODVA vendor assembly range `100..=199` (returning [`DN_INVALID`] otherwise) and wires the
///   table directly into `FlowControllerProfile` alongside standard profile assemblies. Must be
///   called before binding any vendor assembly (`100..=199`) to a predefined I/O or ACK connection.
///
/// Passing `{0}` (`assembly_count == 0`, `read_assembly == NULL`, `write_assembly == NULL`) clears
/// previously registered custom/generic assemblies. Returns [`DN_OK`] on success, [`DN_INVALID`]
/// on invalid arguments/descriptors, [`DN_STATE`] if `device` is inactive, already
/// `Online`/`CommunicationFault`, or already locked by a bound assembly, or
/// [`DN_BUSY`](crate::DN_BUSY) on reentrant invocation.
///
/// # Safety
///
/// - `device` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract.
/// - If non-null and aligned, `hooks` must point to an initialized [`DnAssemblyHooks`] disjoint
///   from `device` for the duration of the call.
/// - When `hooks->assembly_count > 0`, `hooks->assemblies` must point to `hooks->assembly_count`
///   initialized [`DnAssemblySpec`] elements readable for the duration of the call.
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
            match &mut dev.dictionary_mut().inner {
                ProfileDictionary::Generic(assemblies) => {
                    if any_io_configured || assemblies.is_locked() {
                        return DN_STATE;
                    }
                    *assemblies = parsed;
                    DN_OK
                }
                #[cfg(feature = "mfc")]
                ProfileDictionary::Mfc(profile) => {
                    let vendor = &mut profile.app_mut().common.vendor_assemblies;
                    if vendor.is_locked() {
                        return DN_STATE;
                    }
                    match VendorAssemblyTable::try_from_generic(&parsed) {
                        Ok(table) => {
                            *vendor = table;
                            DN_OK
                        }
                        Err(status) => status,
                    }
                }
                #[cfg(feature = "emfc")]
                ProfileDictionary::Emfc(profile) => {
                    let vendor = &mut profile.app_mut().common.vendor_assemblies;
                    if vendor.is_locked() {
                        return DN_STATE;
                    }
                    match VendorAssemblyTable::try_from_generic(&parsed) {
                        Ok(table) => {
                            *vendor = table;
                            DN_OK
                        }
                        Err(status) => status,
                    }
                }
            }
        })
    }
}
