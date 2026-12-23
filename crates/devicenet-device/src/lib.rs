//! Synchronous, zero-heap `DeviceNet` server implementing CIP core objects and transports.
//!
//! Applications supply an [`ObjectDictionary`], a monotonic millisecond clock via
//! [`Device::on_time`] / [`Node::on_time`], and an optional [`NonvolatileStore`]. Built-in CIP
//! objects cover Identity (`0x01`), Message Router (`0x02`), `DeviceNet` (`0x03`), Connection
//! (`0x05`), and Acknowledge Handler (`0x2B`, see [`DeviceMode::has_ack_handler`]) per
//! `DeviceNet` Vol. 3 Ed. 1.16 §§2–6.
//!
//! Each built-in implements [`devicenet_core::ClassServer`] over a request-scoped context.
//! Their [`devicenet_core::ClassSet`] routes local and wire requests, including embedded
//! services, and supplies the built-in IDs in the Message Router `Object_list`.
//! Applications can extend an existing instance via [`ObjectDictionary::claims_extension`]
//! for [vendor operations](devicenet_core::classes::is_vendor_operation) (CIP Vol. 1
//! Ed. 3.37 §4-10.2.1). Standard services never fall through on error.
//!
//! Compile-time Cargo features select available transports and predefined I/O modes, while
//! [`DeviceMode`] picks the per-instance network personality. Predefined explicit
//! connections use `8/8` addresses; dynamic UCMM connections negotiate any of the four
//! `DeviceNet` short message-body formats via [`UcmmBodyFormats`] (Vol. 3 Table 2-7.4).
//!
//! # Features
//!
//! | Feature | Default | Capability |
//! | --- | --- | --- |
//! | `group2-only` | Yes | Group 2 Only Server transport & Predefined Master/Slave Connection Set |
//! | `poll` | Yes | Predefined Polled I/O connection (Instance `2`) |
//! | `ucmm` | No | Unconnected Message Manager (`UCMM`) dynamic explicit connection (Instance `6`) |
//! | `bit-strobe` | No | Predefined Bit-Strobe I/O connection (Instance `3`) |
//! | `multicast-poll` | No | Predefined Multicast Poll I/O connection (Instance `5`) |
//! | `cos` | No | Predefined Change-of-State I/O producer (Instance `4`) & Ack Handler (`0x2B`) |
//! | `cyclic` | No | Predefined Cyclic I/O producer (Instance `4`) & Ack Handler (`0x2B`) |
//! | `diagnostics` | No | Saturating CAN/framing diagnostic counters (`DeviceDiagnostics`) |
//! | `multiple-service-packet` | No | Message Router (`0x02/1`) `Multiple_Service_Packet` (`0x0A`) service |
//!
//! # Driver Contract
//!
//! - [`Device::on_frame`] may return [`ReceiveBusy`] before an application write.
//!   Keep the received frame, finish the outstanding send and retry delivery.
//!   Certain control frames such as fragment acknowledgments can still be accepted.
//! - [`Device::pending_tx`] pairs a CAN frame with an opaque [`TxToken`].
//!   Pass that token to [`Device::complete_tx`] when the driver reports an outcome.
//!   Report [`TxOutcome::Sent`] only after transmission. A stale token cannot
//!   complete a later frame. Sequence values wrap and are local to the device.
//! - **Loopback filtering**: CAN drivers must filter out local self-reception/loopback frames
//!   before calling [`Device::on_frame`].
//!
//! # Configuration order
//!
//! 1. Choose a [`DeviceMode`] in [`DeviceConfig`], then pass an application
//!    dictionary to [`Device::new`] or [`Device::init_in_place`].
//! 2. If used, [bind storage](Device::bind_storage) before exposing the
//!    Bus-Off Interrupt attribute or sending the first duplicate MAC probe.
//! 3. [Configure](Device::configure_predefined) or [select](Device::select_predefined)
//!    Assembly mappings before a controller allocates the connection set.
//!    [`Device::predefined_capability`] reports whether a mapping is ready.
//! 4. Advance [`Device::on_time`] in the same time domain as
//!    [`DeviceConfig::boot_time_ms`]. Use [`Device::next_deadline`] for scheduling.
//!
//! # Examples
//!
//! Local object-dictionary dispatch works even with `--no-default-features`:
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use devicenet_core::StaticDictionary;
//! use devicenet_device::{Device, DeviceConfig, Identity, MacId, Request};
//!
//! let identity = Identity {
//!     vendor_id: 0x1234,
//!     device_type: 0x1A,
//!     product_code: 1,
//!     major_revision: 1,
//!     minor_revision: 1,
//!     serial_number: 0x0001_0002,
//! };
//! let config = DeviceConfig::new(MacId::try_from(2)?, identity);
//! let mut device: Device<_> = Device::new(config, StaticDictionary::new());
//!
//! let req = Request::get_attribute(0x01, 1, 1);
//! let mut out = [0u8; 8];
//! let len = device.dispatch(req, &mut out)?;
//! assert_eq!(&out[..len], &0x1234u16.to_le_bytes());
//! # Ok(())
//! # }
//! ```
//!
//! Driving Duplicate MAC ID admission through [`Device`] (requires `group2-only`):
//!
//! ```
//! # #[cfg(feature = "group2-only")]
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use devicenet_core::StaticDictionary;
//! use devicenet_device::{
//!     Device, DeviceConfig, Identity, MacId, NetworkState, TxCompletion, TxOutcome,
//! };
//!
//! let identity = Identity {
//!     vendor_id: 0x1234,
//!     device_type: 0x1A,
//!     product_code: 1,
//!     major_revision: 1,
//!     minor_revision: 1,
//!     serial_number: 0x0001_0002,
//! };
//! let mut device: Device<_> = Device::new(
//!     DeviceConfig::group2_only(MacId::try_from(5)?, identity),
//!     StaticDictionary::new(),
//! );
//! assert_eq!(device.state(), NetworkState::Checking);
//!
//! // First Duplicate MAC probe (t = 0 ms), then second probe (t = 1000 ms).
//! let tx1 = device.pending_tx().ok_or("missing first probe")?;
//! assert_eq!(tx1.frame.id().raw(), 0x42F);
//! assert_eq!(device.complete_tx(tx1.token, TxOutcome::Sent), TxCompletion::Applied);
//!
//! device.on_time(1_000);
//! let tx2 = device.pending_tx().ok_or("missing second probe")?;
//! assert_eq!(device.complete_tx(tx2.token, TxOutcome::Sent), TxCompletion::Applied);
//!
//! device.on_time(2_000);
//! assert_eq!(device.state(), NetworkState::Online);
//! # Ok(())
//! # }
//! # #[cfg(not(feature = "group2-only"))]
//! # fn main() {}
//! ```

#![no_std]
#![forbid(unsafe_code)]

mod builtin_objects;
mod capabilities;
mod config;
#[cfg(all(
    any(feature = "group2-only", feature = "ucmm"),
    any(feature = "cos", feature = "cyclic")
))]
mod cos_cyclic;
mod device;
#[cfg(feature = "diagnostics")]
mod diagnostics;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
mod explicit;
mod lifecycle;
#[cfg(feature = "multiple-service-packet")]
mod msp;
mod persistence;
#[cfg(all(
    any(feature = "group2-only", feature = "ucmm"),
    any(
        feature = "poll",
        feature = "multicast-poll",
        feature = "cos",
        feature = "cyclic"
    )
))]
mod poll;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
mod predefined;
#[cfg(all(any(feature = "group2-only", feature = "ucmm"), feature = "bit-strobe"))]
mod predefined_commands;
mod switches;
#[cfg(test)]
mod tests;
mod transport;

pub use capabilities::PredefinedCapability;
pub use config::{
    BaudSwitchMode, DeviceConfig, DeviceMode, IndicatorStatus, MacSwitchMode, ModuleFaults,
    SwitchConfig, SwitchMismatches,
};
pub use device::Device;
pub use devicenet_core;
pub use devicenet_core::{
    AssemblyEndpoint, BaudRate, CanFrame, CanId, CipError, ExplicitError, Identity,
    InvalidPredefinedConnection, IoAssemblyMap, IoAssemblyPair, IoDirection, IoMapping, MacId,
    NetworkState, Node, ObjectDictionary, ObjectPath, PendingTx, PredefinedConnection, ReceiveBusy,
    Request, ResetKind, TxCompletion, TxOutcome, TxToken, UcmmBodyFormats,
};
#[cfg(feature = "diagnostics")]
pub use diagnostics::DeviceDiagnostics;
pub use persistence::{NoStorage, NonvolatileStore};

pub(crate) const fn assert_exp_cap<const EXP_CAP: usize>() {
    assert!(
        EXP_CAP >= 7 && EXP_CAP <= u16::MAX as usize,
        "EXP_CAP must be between 7 and 65535 bytes"
    );
}

pub(crate) const fn assert_io_cap<const IO_CAP: usize>() {
    assert!(
        IO_CAP >= 16 && IO_CAP <= 255,
        "IO_CAP must be between 16 and 255 bytes"
    );
}

pub(crate) const fn exp_cap_u16<const EXP_CAP: usize>() -> u16 {
    const {
        assert_exp_cap::<EXP_CAP>();
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "assert_exp_cap guarantees EXP_CAP <= u16::MAX"
    )]
    {
        EXP_CAP as u16
    }
}
