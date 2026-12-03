use devicenet_core::protocol::{attr, class_id};
use devicenet_core::{CipError, ObjectPath};

/// Synchronous, instance-local storage for nonvolatile CIP attributes. A missing
/// key selects its factory default. A failed save must preserve the old value.
pub trait NonvolatileStore {
    fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError>;
    fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError>;
    /// Clears persisted attributes for Identity Reset Type 1 (factory defaults).
    fn clear_all(&mut self) -> Result<(), CipError> {
        Ok(())
    }
}

/// The default device has no nonvolatile storage provider.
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

pub(crate) const DEVICENET_MAC: ObjectPath = ObjectPath {
    class: class_id::DEVICENET,
    instance: 1,
    attribute: Some(attr::devicenet::MAC_ID),
};

pub(crate) const DEVICENET_BAUD: ObjectPath = ObjectPath {
    class: class_id::DEVICENET,
    instance: 1,
    attribute: Some(attr::devicenet::BAUD_RATE),
};

pub(crate) const BUS_OFF_INTERRUPT: ObjectPath = ObjectPath {
    class: class_id::DEVICENET,
    instance: 1,
    attribute: Some(attr::devicenet::BOI),
};
