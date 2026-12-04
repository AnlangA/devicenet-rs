//! Core `#![no_std]` types, framing, and CIP object abstractions for DeviceNet nodes.
//!
//! `devicenet-core` provides transport-agnostic building blocks shared by DeviceNet
//! devices, scanners, and FFI adapters without heap allocation or `unsafe` code:
//!
//! - **CAN & Node Boundary**: validated [`MacId`] addresses (`0..=63`), [`BaudRate`]
//!   selectors, 11-bit [`CanFrame`] buffers, and the synchronous [`Node`] / [`TaggedNode`]
//!   traits bridging hardware drivers and protocol state machines.
//! - **Network Admission**: [`NetworkAccess`] and [`NetworkState`] implement the
//!   DeviceNet Vol. 3 Ed. 1.16 §2-3 Duplicate MAC ID check and online address defense.
//! - **CIP Object Model**: [`ObjectPath`], [`Request`], [`CipError`], [`ExplicitError`],
//!   and the [`ObjectDictionary`] / [`CipClass`] dispatch traits, composable inline via
//!   [`StaticDictionary`], [`DeclaredDictionary`], [`ExtendedDictionary`], and
//!   [`RoutedDictionary`], plus [`Identity`] helpers in [`objects`].
//! - **Fragmentation & Dynamic Connections**: acknowledged explicit fragmentation
//!   ([`ExplicitFragmentEngine`]), unacknowledged I/O fragmentation ([`IoFragmenter`],
//!   [`IoReassembly`]), short-body / EPATH codecs ([`MessageBodyFormat`],
//!   [`ExplicitGroup`], [`decode_explicit_path`], [`encode_padded_epath`]), and the
//!   UCMM dynamic connection server ([`UcmmResponder`]).
//! - **Canonical Constants**: CIP and DeviceNet protocol enumerations and wire constants
//!   in [`protocol`].
//!
//! # Examples
//!
//! Validate a node address and baud rate, construct a CAN frame, and read an
//! [`Identity`] attribute through [`Request`]:
//!
//! ```
//! use devicenet_core::{BaudRate, CanFrame, Identity, MacId, ObjectPath, Request};
//! use devicenet_core::protocol::{attr, class_id, service};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mac = MacId::try_from(10)?;
//! let baud = BaudRate::try_from(1)?;
//! assert_eq!(mac.get(), 10);
//! assert_eq!(baud, BaudRate::Baud250k);
//!
//! let frame = CanFrame::new(0x457, &[0x00, 0x05, 0x00, 0x04, 0x03, 0x02, 0x01])?;
//! assert_eq!(frame.data().len(), 7);
//!
//! let identity = Identity {
//!     vendor_id: 0x1234,
//!     device_type: 0x1A,
//!     product_code: 0x42,
//!     major_revision: 1,
//!     minor_revision: 2,
//!     serial_number: 0x0102_0304,
//! };
//! let req = Request {
//!     service: service::GET_ATTRIBUTE_SINGLE,
//!     path: ObjectPath {
//!         class: class_id::IDENTITY,
//!         instance: 1,
//!         attribute: Some(attr::identity::VENDOR_ID),
//!     },
//!     data: &[],
//! };
//! let mut reply = [0u8; 8];
//! let len = identity.dispatch(req, &mut reply, 0, "MFC")?;
//! assert_eq!(&reply[..len], &0x1234u16.to_le_bytes());
//! # Ok(())
//! # }
//! ```

#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod can;
mod cip;
mod dictionary;
mod explicit_fragment;
mod io_fragment;
mod message_group;
mod network;
pub mod objects;
pub mod protocol;
mod ucmm;

pub use can::{
    BaudRate, CanFrame, FrameError, InvalidBaudRate, InvalidMacId, MacId, Node, ReceiveBusy,
    TaggedNode, TxOutcome,
};
pub use cip::{
    CipClass, CipError, ExplicitError, InvalidResetKind, IoDirection, ObjectDictionary, ObjectPath,
    Request, ResetKind,
};
pub use dictionary::{
    DeclaredDictionary, DuplicateClass, ExtendedDictionary, RoutedDictionary, StaticDictionary,
};
pub use explicit_fragment::ExplicitFragmentEngine;
pub use io_fragment::{IoFragmenter, IoReassembly};
pub use message_group::{
    ExplicitGroup, MessageBodyFormat, decode_explicit_path, encode_padded_epath,
};
pub use network::{NetworkAccess, NetworkState};
pub use objects::Identity;
pub use ucmm::{UCMM_INSTANCE, UcmmResponder};
