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
    pub class_id: u16,
    pub instance_id: u16,
    pub attribute_id: u16,
}

type Load = unsafe extern "C" fn(*mut c_void, DnNvKey, *mut u8, usize, *mut usize) -> i32;
type Save = unsafe extern "C" fn(*mut c_void, DnNvKey, *const u8, usize) -> i32;
type ClearAll = unsafe extern "C" fn(*mut c_void) -> i32;

/// Application non-volatile storage callback table (`dn_nv_callbacks_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DnNvCallbacks {
    pub ctx: *mut c_void,
    pub load: Option<Load>,
    pub save: Option<Save>,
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

pub const DN_NV_OK: i32 = 0;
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
/// # Safety
/// Storage must be initialized and in `AwaitingIdentity` or `Checking` before any
/// `0x03/1/3` access. `callbacks` is copied by value after validating `callbacks_bytes == sizeof(*callbacks)`.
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
