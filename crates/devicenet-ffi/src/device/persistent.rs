//! Optional ABI for application-owned persistent CIP attributes.
use super::{DeviceRef, DnDeviceStorage, run_slot, valid};
use crate::{DN_INVALID, DN_OK, DN_STATE};
use core::{ffi::c_void, mem};
use devicenet_core::{CipError, ObjectPath};
use devicenet_device::NonvolatileStore;

/// Non-volatile CIP attribute key (`dn_nv_key_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnNvKey {
    /// Target CIP Object Class ID (for example `0x03` DeviceNet).
    pub class_id: u16,
    /// Target CIP Instance ID (for example `1`).
    pub instance_id: u16,
    /// Target CIP Attribute ID (for example `1` MAC ID, `2` Baud Rate, `3` BOI).
    pub attribute_id: u16,
}

type Load = unsafe extern "C" fn(*mut c_void, DnNvKey, *mut u8, usize, *mut usize) -> i32;
type Save = unsafe extern "C" fn(*mut c_void, DnNvKey, *const u8, usize) -> i32;
type ClearAll = unsafe extern "C" fn(*mut c_void) -> i32;

/// Application non-volatile storage callback table (`dn_nv_callbacks_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnNvCallbacks {
    /// Opaque caller-owned context pointer forwarded unchanged to every callback.
    pub ctx: *mut c_void,
    /// Required callback that loads an attribute value into `dest[..capacity]` and sets `*written`.
    pub load: Option<Load>,
    /// Required callback that persists `data[..len]` under the given attribute key.
    pub save: Option<Save>,
    /// Optional callback that erases all persisted attributes on Type 1 Reset (`RestoreDefaults`).
    pub clear_all: Option<ClearAll>,
}

/// Callback table is copied by value into the device slot; `ctx` stays caller-owned.
pub(crate) struct CStorage(DnNvCallbacks);

fn key(path: ObjectPath) -> Result<DnNvKey, CipError> {
    Ok(DnNvKey {
        class_id: path.class,
        instance_id: path.instance,
        attribute_id: path.attribute.ok_or(CipError::AttributeNotSupported)?,
    })
}

/// Non-volatile callback status indicating success (`0`).
pub const DN_NV_OK: i32 = 0;
/// Non-volatile callback status indicating that the requested key is not stored (`1`).
pub const DN_NV_NOT_FOUND: i32 = 1;

impl NonvolatileStore for CStorage {
    fn load(&mut self, path: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        let load = self.0.load.ok_or(CipError::StoreOperationFailure)?;
        let mut written = 0;
        // SAFETY: `load` and `self.0.ctx` remain valid until `dn_device_deinit`; `out` and
        // `written` are valid, disjoint, initialized Rust locations for the duration of the call.
        match unsafe {
            load(
                self.0.ctx,
                key(path)?,
                out.as_mut_ptr(),
                out.len(),
                &mut written,
            )
        } {
            DN_NV_OK if written <= out.len() => Ok(Some(written)),
            DN_NV_NOT_FOUND => Ok(None),
            _ => Err(CipError::StoreOperationFailure),
        }
    }

    fn save(&mut self, path: ObjectPath, data: &[u8]) -> Result<(), CipError> {
        let save = self.0.save.ok_or(CipError::StoreOperationFailure)?;
        // SAFETY: `save` and `self.0.ctx` remain valid until `dn_device_deinit`; `data` points
        // to `data.len()` initialized readable bytes for the duration of the call.
        match unsafe { save(self.0.ctx, key(path)?, data.as_ptr(), data.len()) } {
            DN_NV_OK => Ok(()),
            _ => Err(CipError::StoreOperationFailure),
        }
    }

    fn clear_all(&mut self) -> Result<(), CipError> {
        if let Some(clear_all) = self.0.clear_all {
            // SAFETY: `clear_all` and `self.0.ctx` remain valid until `dn_device_deinit`.
            match unsafe { clear_all(self.0.ctx) } {
                DN_NV_OK => Ok(()),
                _ => Err(CipError::StoreOperationFailure),
            }
        } else {
            Ok(())
        }
    }
}

/// Binds application-owned non-volatile storage callbacks to a device before it goes online.
///
/// Must be called at most once while the device is in `AwaitingIdentity` or `Checking` and before
/// any `0x03/1/3` (BOI) access. Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` or
/// `callbacks` is null/misaligned, `callbacks_bytes != size_of::<DnNvCallbacks>()`, or `load`/
/// `save` is null, [`DN_STATE`] if `storage` is inactive, storage was already bound, BOI was
/// already accessed, or the device already left `Checking`, [`DN_BUSY`](crate::DN_BUSY) on
/// reentrant invocation, or a positive CIP General Status code (`0x01..=0xFF`) if initial loading
/// fails.
///
/// # Safety
///
/// - `storage` must satisfy the live, fixed-address, externally serialized [`DnDeviceStorage`]
///   contract (zero-initialized before first use or initialized via `dn_*_init`).
/// - If non-null, aligned, and `callbacks_bytes == size_of::<DnNvCallbacks>()`, `callbacks` must
///   point to an initialized `DnNvCallbacks` disjoint from `storage` for the duration of the call
///   (the table is copied by value into device storage).
/// - All non-null function pointers (`load`, `save`, optional `clear_all`) and `ctx` must remain
///   valid until [`dn_device_deinit`](crate::dn_device_deinit) completes.
/// - Callbacks execute synchronously (including `load` during this call), must not unwind or
///   `longjmp` across FFI, must not write past the supplied `capacity` or set `*written > capacity`,
///   and any reentrant call on `storage` returns [`DN_BUSY`](crate::DN_BUSY).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_device_bind_storage(
    storage: *mut DnDeviceStorage,
    callbacks: *const DnNvCallbacks,
    callbacks_bytes: usize,
) -> i32 {
    if !valid(callbacks) || callbacks_bytes != mem::size_of::<DnNvCallbacks>() {
        return DN_INVALID;
    }
    // SAFETY: `callbacks` was validated non-null, aligned, and sized for `DnNvCallbacks`.
    let table = unsafe { callbacks.read() };
    if table.load.is_none() || table.save.is_none() {
        return DN_INVALID;
    }
    // SAFETY: Caller upholds the live, serialized `storage` contract.
    unsafe {
        run_slot(storage, |slot: DeviceRef<'_>| {
            if *slot.boi_accessed {
                return DN_STATE;
            }
            match slot.device.bind_storage(CStorage(table)) {
                Ok(()) => DN_OK,
                Err(CipError::ObjectStateConflict) => DN_STATE,
                Err(err) => i32::from(err.code()),
            }
        })
    }
}
