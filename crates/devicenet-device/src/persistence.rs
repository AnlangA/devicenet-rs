//! Nonvolatile storage trait and built-in `DeviceNet` attribute keys.

use devicenet_core::protocol::{attr, class_id};
use devicenet_core::{CipError, ObjectPath};

/// Synchronous, instance-local storage for nonvolatile CIP attributes.
///
/// [`crate::Device::bind_storage`] uses a single byte for each of the following
/// keys on the `DeviceNet` object (class 3, instance 1, Vol. 3 §5-4.2).
///
/// | Attribute | Stored value |
/// | --- | --- |
/// | 1, MAC ID | Node address, 0 through 63 |
/// | 2, baud rate | [`crate::BaudRate::as_u8`], 0 through 2 |
/// | 3, bus-off interrupt | 0 to hold, 1 to restart |
///
/// Return `Ok(None)` for an unset key and `Err` for a failed read.
/// Each failed save must preserve the previous value. Multiple successful
/// saves during initialization can precede a failure on another key. A
/// writable store should implement [`Self::clear_all`] so a factory reset
/// also takes effect on the next boot. After erasing the store, a Type 1
/// reset explicitly saves the selected MAC and baud in software switch
/// mode. This distinguishes factory defaults from a first boot with
/// application-provided startup values. Physical switches are synchronized
/// separately. Individual save operations may fail after a successful erase.
///
/// # Examples
///
/// ```
/// use devicenet_core::{CipError, ObjectPath};
/// use devicenet_device::NonvolatileStore;
///
/// #[derive(Default)]
/// struct BoiStore {
///     boi: Option<u8>,
/// }
///
/// impl NonvolatileStore for BoiStore {
///     fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
///         if key == ObjectPath::attribute(0x03, 1, 3) {
///             if let Some(value) = self.boi {
///                 *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = value;
///                 return Ok(Some(1));
///             }
///         }
///         Ok(None)
///     }
///
///     fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
///         if key == ObjectPath::attribute(0x03, 1, 3) {
///             self.boi = data.first().copied();
///         }
///         Ok(())
///     }
///
///     fn clear_all(&mut self) -> Result<(), CipError> {
///         self.boi = None;
///         Ok(())
///     }
/// }
/// ```
pub trait NonvolatileStore {
    /// Loads the persisted bytes for `key` into `out`.
    ///
    /// Return `Ok(Some(n))` with the exact byte count written or `Ok(None)`
    /// if unset. A stored zero must be reported as `Ok(Some(1))` with `out[0] = 0`.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the backing store fails to read or `out` is too small.
    fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError>;

    /// Persists `data` under `key`, leaving the prior value intact on failure.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the backing store rejects or fails the write.
    fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError>;

    /// Clears persisted attributes for Identity Reset Type 1 (factory defaults).
    ///
    /// The default does nothing and returns success. Implementations that
    /// persist settings must erase or reset them here.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the backing store fails to erase persisted state.
    fn clear_all(&mut self) -> Result<(), CipError> {
        Ok(())
    }
}

impl<S: NonvolatileStore + ?Sized> NonvolatileStore for &mut S {
    fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        (**self).load(key, out)
    }

    fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
        (**self).save(key, data)
    }

    fn clear_all(&mut self) -> Result<(), CipError> {
        (**self).clear_all()
    }
}

/// The default device has no nonvolatile storage provider.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum NoStorage {}

impl NonvolatileStore for NoStorage {
    fn load(&mut self, _: ObjectPath, _: &mut [u8]) -> Result<Option<usize>, CipError> {
        match *self {}
    }

    fn save(&mut self, _: ObjectPath, _: &[u8]) -> Result<(), CipError> {
        match *self {}
    }

    fn clear_all(&mut self) -> Result<(), CipError> {
        match *self {}
    }
}

pub(crate) const DEVICENET_MAC: ObjectPath =
    ObjectPath::attribute(class_id::DEVICENET, 1, attr::devicenet::MAC_ID);

pub(crate) const DEVICENET_BAUD: ObjectPath =
    ObjectPath::attribute(class_id::DEVICENET, 1, attr::devicenet::BAUD_RATE);

pub(crate) const BUS_OFF_INTERRUPT: ObjectPath =
    ObjectPath::attribute(class_id::DEVICENET, 1, attr::devicenet::BOI);

// All three built-in storage keys are one byte. Only a successful miss
// selects a default. An unreadable value must never trigger a repair write.
pub(crate) fn load_nv_byte<S: NonvolatileStore>(
    store: &mut S,
    key: ObjectPath,
) -> Result<Option<u8>, CipError> {
    let mut byte = [0u8; 1];
    match store.load(key, &mut byte)? {
        None => Ok(None),
        Some(1) => Ok(Some(byte[0])),
        Some(_) => Err(CipError::StoreOperationFailure),
    }
}

pub(crate) fn sync_nv_byte_if_changed<S: NonvolatileStore>(
    store: &mut S,
    key: ObjectPath,
    value: u8,
) -> Result<(), CipError> {
    if load_nv_byte(store, key)? != Some(value) {
        store.save(key, &[value])?;
    }
    Ok(())
}
