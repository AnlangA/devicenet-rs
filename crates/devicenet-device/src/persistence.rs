//! Nonvolatile storage trait and built-in `DeviceNet` attribute keys.

use devicenet_core::protocol::{attr, class_id};
use devicenet_core::{CipError, ObjectPath};

/// Synchronous, instance-local storage for nonvolatile CIP attributes.
///
/// A missing key selects its factory default; a failed save must preserve the previous value.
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
    /// Loads the persisted bytes for `key` into `out`, returning `Ok(None)` if unset.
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
