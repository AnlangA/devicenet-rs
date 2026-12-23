//! Scheduler for established predefined `DeviceNet` I/O connections (Vol. 3 Ed. 1.16 §§3-7–3-13).
//!
//! [`IoScanner`] multiplexes Poll, Bit-Strobe, Multicast Poll, Change-of-State (COS), and
//! Cyclic connections across a single CAN transmit mailbox, handling automatic multi-frame I/O
//! fragmentation, COS inhibit timers, acknowledgements, and response/input watchdogs.
//!
//! Call [`devicenet_core::Node::on_time`] after staging configuration or outputs on [`IoScanner`];
//! [`devicenet_core::Node::next_deadline`] reports when the next command, acknowledgement, or
//! watchdog expires.
//!
//! # Examples
//!
//! Schedule a Polled I/O channel and exchange one command/response pair:
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use devicenet_core::{CanFrame, MacId, Node, TxCompletion, TxOutcome};
//! use devicenet_host::io::{IoChannelConfig, IoKind, IoScanner};
//!
//! let local = MacId::try_from(1)?;
//! let remote = MacId::try_from(2)?;
//! let mut io = IoScanner::<4, 16>::new(local);
//! io.attach_established(IoChannelConfig::poll(remote, 2, 2, 50, 40))?;
//! io.write_output(remote, IoKind::Poll, &[0x12, 0x34])?;
//! io.on_time(0);
//!
//! let pending = io.pending_tx().ok_or("missing poll command")?;
//! let (token, cmd) = (pending.token, *pending.frame);
//! assert_eq!((cmd.id().raw(), cmd.data()), (0x415, &[0x12, 0x34][..]));
//! assert_eq!(io.complete_tx(token, TxOutcome::Sent), TxCompletion::Applied);
//!
//! io.on_frame(&CanFrame::from_raw(0x3c2, &[0xab, 0xcd])?)?;
//! assert_eq!(io.input(remote, IoKind::Poll), Some(&[0xab, 0xcd][..]));
//! # Ok(())
//! # }
//! ```

mod channel;
mod config;
mod routes;
mod scanner;

pub use config::{
    AckPolicy, AckSizes, IoChannelConfig, IoError, IoFault, IoKind, IoMode, IoStatus, StrobeOutput,
    TriggerDirection,
};
pub use scanner::IoScanner;
