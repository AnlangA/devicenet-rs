//! Statically provisioned multi-node `DeviceNet` scanner for an admitted CAN link.
//!
//! [`Scanner`] orchestrates optional built-in duplicate-MAC admission, automatic UCMM vs.
//! Group 2 Only peer discovery, predefined I/O scheduling, [`crate::local::LocalServer`],
//! and [`crate::Group2Proxy`] forwarding for configuration tools without heap allocation.
//!
//! # Examples
//!
//! Register a peer, bring the link online, and observe the initial UCMM Open probe:
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use devicenet_core::{MacId, Node, TxCompletion, TxOutcome};
//! use devicenet_host::LinkState;
//! use devicenet_host::scanner::{PeerConfig, PeerStatus, Scanner};
//!
//! let local = MacId::try_from(1)?;
//! let remote = MacId::try_from(4)?;
//! let mut scanner = Scanner::<2, 2, 64, 16, 1, 0>::new(local);
//! scanner.add(remote, PeerConfig::default())?;
//! scanner.set_link_state(LinkState::Online)?;
//! assert_eq!(scanner.status(remote), Some(PeerStatus::Discovering));
//!
//! let pending = scanner.pending_tx().ok_or("missing UCMM Open frame")?;
//! let (token, open) = (pending.token, *pending.frame);
//! assert_eq!(open.id().raw(), 0x781);
//! assert_eq!(open.data()[0] & 0x3f, 4);
//! assert_eq!(scanner.complete_tx(token, TxOutcome::Sent), TxCompletion::Applied);
//! # Ok(())
//! # }
//! ```

mod engine;
mod helpers;
mod peer;
mod types;

pub use engine::Scanner;
pub use types::{PeerConfig, PeerStatus, ScannerError};
