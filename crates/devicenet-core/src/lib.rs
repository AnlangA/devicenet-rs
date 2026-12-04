#![no_std]
#![forbid(unsafe_code)]

//! Shared types for event-driven DeviceNet nodes and their CIP object dictionaries.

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
