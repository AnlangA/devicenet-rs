//! Core `#![no_std]` types, framing, and CIP object abstractions for `DeviceNet` nodes.
//!
//! `devicenet-core` provides transport-agnostic building blocks shared by `DeviceNet`
//! devices, scanners, and FFI adapters without heap allocation or `unsafe` code:
//!
//! - **CAN & Node Boundary**: validated [`MacId`] addresses (`0..=63`), 11-bit [`CanId`]
//!   identifiers (`0..=0x7FF`), [`BaudRate`] selectors, classic [`CanFrame`] buffers,
//!   transmit tokens ([`TxToken`], [`PendingTx`], [`TxCompletion`], [`TxSlot`]), and the
//!   unified synchronous [`Node`] trait bridging hardware drivers and protocol state machines.
//! - **Network Admission**: [`NetworkAccess`], [`NetworkState`], and [`DuplicateFrame`]
//!   implement the `DeviceNet` Vol. 3 Ed. 1.16 §2-3 Duplicate MAC ID check and online
//!   address defense.
//! - **CIP Object Model**: [`ObjectPath`] (packed and padded EPATH), [`Request`],
//!   [`CipError`], [`ExplicitError`], shared I/O assembly mapping contracts
//!   ([`AssemblyEndpoint`], [`IoAssemblyPair`], [`IoMapping`], [`IoAssemblyMap`],
//!   [`PredefinedConnection`]), [`ClassServer`] and [`AttributeServer`] with shared
//!   state via [`class_set!`] and [`ClassDictionary`]. Classes with independent
//!   state use [`CipClass`] and [`StaticDictionary`]. Both compose via [`DeclaredDictionary`],
//!   [`ExtendedDictionary`], and [`RoutedDictionary`], plus [`Identity`] and CIP
//!   Connection/Class object helpers in [`objects`].
//! - **Fragmentation & Dynamic Connections**: acknowledged explicit fragmentation
//!   ([`ExplicitFragmentEngine`], [`ExplicitRoute`], [`FragmentRx`]), unacknowledged
//!   I/O fragmentation ([`IoFragmenter`], [`IoReassembly`], [`IoFragmentError`]),
//!   short-body codecs ([`MessageBodyFormat`], [`ExplicitGroup`]), and the UCMM dynamic
//!   connection server ([`UcmmResponder`], [`UcmmBodyFormats`], [`ConnectedRoute`]).
//! - **Canonical Constants & Bitflags**: CIP and `DeviceNet` protocol enumerations,
//!   bitflags ([`protocol::IdentityStatus`], [`protocol::AllocationChoice`]), and wire
//!   constants in [`protocol`].
//!
//! # Examples
//!
//! Validate a node address, baud rate, and CAN identifier, construct a CAN frame, and read
//! an [`Identity`] attribute through [`Request`]:
//!
//! ```
//! use devicenet_core::{BaudRate, CanFrame, CanId, Identity, MacId, Request};
//! use devicenet_core::protocol::{IdentityStatus, attr, class_id};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mac = MacId::try_from(10)?;
//! let baud = BaudRate::try_from(1)?;
//! assert_eq!(mac.get(), 10);
//! assert_eq!(baud, BaudRate::Baud250k);
//!
//! let id = CanId::try_from(0x457)?;
//! let frame = CanFrame::new(id, &[0x00, 0x05, 0x00, 0x04, 0x03, 0x02, 0x01])?;
//! assert_eq!(frame.len(), 7);
//!
//! let identity = Identity {
//!     vendor_id: 0x1234,
//!     device_type: 0x1A,
//!     product_code: 0x42,
//!     major_revision: 1,
//!     minor_revision: 2,
//!     serial_number: 0x0102_0304,
//! };
//! let req = Request::get_attribute(class_id::IDENTITY, 1, attr::identity::VENDOR_ID);
//! let mut reply = [0u8; 8];
//! let len = identity.dispatch(req, &mut reply, IdentityStatus::EMPTY, "MFC")?;
//! assert_eq!(&reply[..len], &0x1234u16.to_le_bytes());
//! # Ok(())
//! # }
//! ```

#![no_std]
#![forbid(unsafe_code)]

mod can;
mod cip;
pub mod classes;
mod dictionary;
mod explicit_fragment;
mod io;
mod io_fragment;
mod message_group;
mod network;
pub mod objects;
pub mod protocol;
mod ucmm;

pub use can::{
    BaudRate, CanFrame, CanId, FrameError, InvalidBaudRate, InvalidCanId, InvalidMacId, MacId,
    Node, PendingTx, ReceiveBusy, TxCompletion, TxOutcome, TxSlot, TxToken,
};
pub use cip::{
    CipClass, CipError, ExplicitError, InvalidResetKind, ObjectDictionary, ObjectPath, Request,
    ResetKind, UnmappedCipStatus,
};
pub use classes::{
    AttributeServer, ClassDescriptor, ClassDictionary, ClassServer, ClassSet, InstanceStats,
};
#[doc(hidden)]
pub use dictionary::ClassList;
pub use dictionary::{
    DeclaredDictionary, DuplicateClass, ExtendedDictionary, RoutedDictionary, StaticDictionary,
};
pub use explicit_fragment::{
    ExplicitFragmentEngine, ExplicitRoute, FragmentRx, FragmentTimerEvent,
};
pub use io::{
    AssemblyEndpoint, InvalidPredefinedConnection, IoAssemblyMap, IoAssemblyPair, IoDirection,
    IoMapping, PredefinedConnection,
};
pub use io_fragment::{IoFragmentError, IoFragmentRx, IoFragmenter, IoReassembly};
pub use message_group::{
    ExplicitGroup, InvalidExplicitGroup, InvalidMessageBodyFormat, MessageBodyFormat,
};
pub use network::{DuplicateFrame, NetworkAccess, NetworkState};
#[doc(inline)]
pub use objects::Identity;
pub use ucmm::{
    ChildConnections, ConnectedRoute, InvalidUcmmBodyFormats, UCMM_INSTANCE, UcmmBodyFormats,
    UcmmResponder,
};

#[cfg(test)]
pub(crate) mod test_support {
    use core::fmt::{self, Write};

    struct BufWriter<'a> {
        buf: &'a mut [u8],
        pos: usize,
    }

    impl Write for BufWriter<'_> {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            let bytes = s.as_bytes();
            let end = self.pos.checked_add(bytes.len()).ok_or(fmt::Error)?;
            let dest = self.buf.get_mut(self.pos..end).ok_or(fmt::Error)?;
            dest.copy_from_slice(bytes);
            self.pos = end;
            Ok(())
        }
    }

    pub(crate) fn fmt_to_buf<'a>(buf: &'a mut [u8], args: fmt::Arguments<'_>) -> &'a str {
        let mut writer = BufWriter { buf, pos: 0 };
        writer.write_fmt(args).expect("test formatting buffer fits");
        let len = writer.pos;
        core::str::from_utf8(&buf[..len]).expect("valid UTF-8")
    }
}
