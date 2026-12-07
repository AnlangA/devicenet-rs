//! Canonical CIP and `DeviceNet` protocol constants, status domains, and typed wire values.
//!
//! References:
//! - CIP Vol. 1 Ed. 3.37 (Common Objects, Services, Status Codes, EPATH Encoding)
//! - `DeviceNet` Vol. 3 Ed. 1.16 (CAN IDs, Predefined Connection Set, Fragmentation)

pub mod can_id;
mod cip;
mod conn;
pub mod fragment;

pub use cip::{
    CipDataType, CipGeneralStatus, DEVICENET_MAC_ID_MAX, DEVICENET_MAC_ID_OUT_OF_BOX,
    IdentityExtStatus, IdentityStatus, InvalidCipDataType, InvalidCipGeneralStatus,
    InvalidIdentityExtStatus, attr, class_id, epath, general_status, identity_status, service,
};
pub use conn::{
    AllocationChoice, ConnectionState, InvalidAllocationChoice, InvalidConnectionState,
    InvalidWatchdogTimeoutAction, WatchdogTimeoutAction, additional_status, alloc_status,
    conn_status, connection, ucmm_status,
};
