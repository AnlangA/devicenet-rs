//! Optional non-volatile attribute persistence hooks for the C11 device ABI.

use core::ffi::c_void;
use core::ptr;
use devicenet_core::{CipError, ObjectPath};
use devicenet_device::NonvolatileStore;

/// Return status of C non-volatile storage callbacks (`dn_nv_status_t`).
pub type DnNvStatus = i32;

/// Non-volatile callback status indicating success (`0`).
pub const DN_NV_OK: DnNvStatus = 0;
/// Non-volatile callback status indicating that the requested key is not stored (`1`).
pub const DN_NV_NOT_FOUND: DnNvStatus = 1;
/// Non-volatile callback status indicating a storage I/O failure (`2`).
pub const DN_NV_ERROR: DnNvStatus = 2;

/// Non-volatile CIP attribute key (`dn_nv_key_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnNvKey {
    /// Target CIP Object Class ID (for example `0x03` `DeviceNet`).
    pub class_id: u16,
    /// Target CIP Instance ID (for example `1`).
    pub instance_id: u16,
    /// Target CIP Attribute ID (for example `1` MAC ID, `2` Baud Rate, `3` BOI).
    pub attribute_id: u16,
}

/// Callback that loads a persisted attribute into `dest[..capacity]` and sets `*written`.
///
/// Return [`DN_NV_NOT_FOUND`] for an absent key or [`DN_NV_ERROR`] for a failed
/// read. On [`DN_NV_OK`], initialize the first `*written` bytes and keep the
/// count within `capacity`. Both pointers expire when the callback returns.
pub type DnNvLoadFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        key: DnNvKey,
        dest: *mut u8,
        capacity: usize,
        written: *mut usize,
    ) -> DnNvStatus,
>;

/// Callback that persists `data[..len]` under the given CIP attribute key.
///
/// Return [`DN_NV_OK`] only after committing the value. The input is borrowed
/// for this call and may be null for zero length.
pub type DnNvSaveFn = Option<
    unsafe extern "C" fn(ctx: *mut c_void, key: DnNvKey, data: *const u8, len: usize) -> DnNvStatus,
>;

/// Optional callback that erases all persisted attributes on Type 1 Reset (`RestoreOutOfBox`).
pub type DnNvClearAllFn = Option<unsafe extern "C" fn(ctx: *mut c_void) -> DnNvStatus>;

pub(crate) type RawNvLoadFn = unsafe extern "C" fn(
    ctx: *mut c_void,
    key: DnNvKey,
    dest: *mut u8,
    capacity: usize,
    written: *mut usize,
) -> DnNvStatus;
pub(crate) type RawNvSaveFn =
    unsafe extern "C" fn(ctx: *mut c_void, key: DnNvKey, data: *const u8, len: usize) -> DnNvStatus;

/// Callback table is copied by value into the device slot; `ctx` stays caller-owned.
pub(crate) struct CStorage {
    pub(crate) ctx: *mut c_void,
    pub(crate) load: RawNvLoadFn,
    pub(crate) save: RawNvSaveFn,
    pub(crate) clear_all: DnNvClearAllFn,
}

fn nv_key(path: ObjectPath) -> Result<DnNvKey, CipError> {
    Ok(DnNvKey {
        class_id: path.class,
        instance_id: path.instance,
        attribute_id: path.attribute.ok_or(CipError::AttributeNotSupported)?,
    })
}

impl NonvolatileStore for CStorage {
    fn load(&mut self, path: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        let mut written = 0usize;
        let key = nv_key(path)?;
        let out_ptr = if out.is_empty() {
            ptr::null_mut()
        } else {
            out.as_mut_ptr()
        };
        // SAFETY: `load` and `self.ctx` remain valid until `dn_device_deinit`; `out_ptr` (or `NULL`
        // when `out.is_empty()`) and `written` are valid, disjoint locations for the call.
        let status = unsafe { (self.load)(self.ctx, key, out_ptr, out.len(), &raw mut written) };
        match status {
            DN_NV_OK if written <= out.len() => Ok(Some(written)),
            DN_NV_NOT_FOUND => Ok(None),
            _ => Err(CipError::StoreOperationFailure),
        }
    }

    fn save(&mut self, path: ObjectPath, data: &[u8]) -> Result<(), CipError> {
        let key = nv_key(path)?;
        let data_ptr = if data.is_empty() {
            ptr::null()
        } else {
            data.as_ptr()
        };
        // SAFETY: `save` and `self.ctx` remain valid until `dn_device_deinit`; `data_ptr` points
        // to `data.len()` initialized readable bytes (or `NULL` when empty) for the call.
        let status = unsafe { (self.save)(self.ctx, key, data_ptr, data.len()) };
        if status == DN_NV_OK {
            Ok(())
        } else {
            Err(CipError::StoreOperationFailure)
        }
    }

    fn clear_all(&mut self) -> Result<(), CipError> {
        if let Some(clear_all) = self.clear_all {
            // SAFETY: `clear_all` and `self.ctx` remain valid until `dn_device_deinit`.
            let status = unsafe { clear_all(self.ctx) };
            if status == DN_NV_OK {
                Ok(())
            } else {
                Err(CipError::StoreOperationFailure)
            }
        } else {
            Ok(())
        }
    }
}
