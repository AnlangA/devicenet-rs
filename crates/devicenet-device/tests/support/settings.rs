//! Test backend with only the three `DeviceNet` keys and no bulk erase.
use devicenet_core::{CipError, ObjectPath};
use devicenet_device::NonvolatileStore;

#[derive(Default)]
pub(super) struct Store {
    pub(super) values: [Option<u8>; 3],
    pub(super) writes: usize,
}

impl Store {
    fn slot(&mut self, key: ObjectPath) -> Result<&mut Option<u8>, CipError> {
        let index = key
            .attribute
            .and_then(|id| id.checked_sub(1))
            .ok_or(CipError::AttributeNotSupported)?;
        self.values
            .get_mut(usize::from(index))
            .ok_or(CipError::AttributeNotSupported)
    }
}

impl NonvolatileStore for Store {
    fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
        if let Some(v) = *self.slot(key)? {
            *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = v;
            Ok(Some(1))
        } else {
            Ok(None)
        }
    }
    fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
        *self.slot(key)? = Some(*data.first().ok_or(CipError::NotEnoughData)?);
        self.writes += 1;
        Ok(())
    }
}
