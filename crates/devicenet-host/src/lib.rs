//! Fixed-capacity, zero-heap `DeviceNet` scanner and explicit/I/O client for controller nodes.
//!
//! Provides composable, event-driven `#![no_std]` state machines implementing [`devicenet_core::Node`]
//! for a single driver-owned CAN transmit mailbox (`DeviceNet` Vol. 3 Ed. 1.16 §§2-7, 3-5..3-16):
//! - [`scanner::Scanner`]: multi-node scanner combining optional built-in duplicate-MAC
//!   admission, automatic UCMM vs. Group 2 Only discovery, predefined I/O scheduling,
//!   [`local::LocalServer`], and [`Group2Proxy`].
//! - [`HostPing`]: serialized UCMM Node Ping inventory prober.
//! - [`Group2Admission`], [`Group2Prequalified`], and [`Group2Client`]: controller
//!   prequalification (Vol. 3 §3-15.1) and predefined explicit + Poll sessions with automatic
//!   fragmentation.
//! - [`UcmmClient`], [`ExchangeRoute`], and [`ExplicitExchange`]: dynamic UCMM explicit
//!   connections and fragmented explicit transactions.
//! - [`io::IoScanner`]: scheduler for Poll, Bit-Strobe, Multicast Poll, COS, and Cyclic I/O.
//!
//! # Driving a Host Node
//!
//! Every host state machine follows the synchronous [`devicenet_core::Node`] contract:
//! 1. Feed incoming CAN frames to [`devicenet_core::Node::on_frame`].
//! 2. Advance monotonic millisecond time with [`devicenet_core::Node::on_time`] whenever
//!    [`devicenet_core::Node::next_deadline`] is reached (and before reporting bus transmit
//!    confirmations).
//! 3. Transmit [`devicenet_core::Node::pending_tx`] when present and report the mailbox result
//!    via [`devicenet_core::Node::complete_tx`] with its [`devicenet_core::TxToken`]. On
//!    bus-off or link loss, withdraw any driver-owned frame before transitioning to
//!    [`LinkState::Offline`] or calling `link_lost()`.
//!
//! # Examples
//!
//! Probe a remote node with [`HostPing`]:
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use devicenet_core::{CanFrame, MacId, Node, TxCompletion, TxOutcome};
//! use devicenet_host::{HostPing, LinkState, ScanState};
//!
//! let local = MacId::try_from(1)?;
//! let remote = MacId::try_from(4)?;
//! let mut ping = HostPing::<4>::new(local);
//! ping.add(remote)?;
//! ping.set_link_state(LinkState::Online);
//!
//! if let Some(pending) = ping.pending_tx() {
//!     let (token, frame) = (pending.token, *pending.frame);
//!     assert_eq!(frame.id().raw(), 0x781);
//!     assert_eq!(ping.complete_tx(token, TxOutcome::Sent), TxCompletion::Applied);
//! }
//! let reply = CanFrame::from_raw(0x744, &[1, 0x94, 0x20, 0x01])?;
//! ping.on_frame(&reply)?;
//! assert_eq!(ping.status(remote), Some(ScanState::UcmmResponded));
//! # Ok(())
//! # }
//! ```
//!
//! Allocate and configure a Group 2 Only session with [`Group2Client`]:
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use devicenet_core::{CanFrame, MacId, Node, TxCompletion, TxOutcome};
//! use devicenet_host::{Group2Client, Group2Outcome, Group2State, MessageBodyFormat};
//!
//! let local = MacId::try_from(1)?;
//! let remote = MacId::try_from(2)?;
//! let mut client = Group2Client::<64, 16>::allocate_prequalified(local, remote)?;
//!
//! let pending = client.pending_tx().ok_or("missing allocate frame")?;
//! let (token, alloc) = (pending.token, *pending.frame);
//! assert_eq!(alloc.id().raw(), 0x416);
//! assert_eq!(client.complete_tx(token, TxOutcome::Sent), TxCompletion::Applied);
//!
//! // Peer replies with format 0 (8/8) on Group 2 Explicit Response (0x413).
//! client.on_frame(&CanFrame::from_raw(0x413, &[1, 0xcb, 0])?)?;
//! let mut out = [0u8; 8];
//! let outcome = client.take_result(&mut out)?.ok_or("missing allocate result")?;
//! assert_eq!(
//!     outcome,
//!     Group2Outcome::Allocated {
//!         format: MessageBodyFormat::EightEight,
//!         raw_format: 0,
//!     }
//! );
//! assert_eq!(client.state(), Group2State::ConfiguringPoll);
//! # Ok(())
//! # }
//! ```

#![no_std]
#![forbid(unsafe_code)]

mod admission;
mod explicit;
mod group2;
pub mod io;
pub mod local;
mod mac_index;
mod ping;
mod proxy;
pub mod scanner;
mod session;
mod transaction;
mod ucmm_client;

pub use admission::{AdmissionError, Group2Admission, Group2Prequalified};
pub use devicenet_core::MessageBodyFormat;
pub use explicit::{ExchangeRoute, ExplicitExchange};
pub use group2::{Group2Client, Group2Outcome, PollSizes};
pub use ping::{HostPing, LinkState, ScanError, ScanState};
pub use proxy::Group2Proxy;
pub use session::{Group2State, UcmmGroupSpec, UcmmState};
pub use transaction::ClientError;
pub use ucmm_client::{UcmmClient, UcmmOutcome};

/// Scanner policy: wait one second after transmission and retry once when permitted.
pub(crate) const RESPONSE_WAIT_MS: u64 = 1_000;

/// Narrow a compile-time `u16` protocol constant to `u8`, asserting no truncation.
pub(crate) const fn u16_to_u8(value: u16) -> u8 {
    let [lo, hi] = value.to_le_bytes();
    assert!(hi == 0, "protocol constant must fit in u8");
    lo
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}

    assert_send_sync::<HostPing<4>>();
    assert_send_sync::<Group2Admission>();
    assert_send_sync::<Group2Prequalified>();
    assert_send_sync::<ExchangeRoute>();
    assert_send_sync::<ExplicitExchange<64>>();
    assert_send_sync::<Group2Client<64, 16>>();
    assert_send_sync::<UcmmClient<64>>();
    assert_send_sync::<Group2Proxy<2, 64>>();
    assert_send_sync::<local::LocalServer>();
    assert_send_sync::<io::IoScanner<4, 16, 0>>();
    assert_send_sync::<scanner::Scanner<2, 2, 64, 16, 1, 0>>();

    assert_send_sync::<ScanError>();
    assert_send_sync::<AdmissionError>();
    assert_send_sync::<ClientError>();
    assert_send_sync::<io::IoError>();
    assert_send_sync::<scanner::ScannerError>();
};

/// Slot whose empty discriminant is `0`, letting fixed arrays initialize via `memset(0)`
/// directly into caller-owned `MaybeUninit` storage without stack temporaries or `.rodata`.
#[repr(u8)]
pub(crate) enum ZeroSlot<T> {
    Empty = 0,
    Live(T),
}

impl<T> ZeroSlot<T> {
    pub(crate) const fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    pub(crate) const fn is_live(&self) -> bool {
        matches!(self, Self::Live(_))
    }

    pub(crate) const fn as_ref(&self) -> Option<&T> {
        match self {
            Self::Empty => None,
            Self::Live(value) => Some(value),
        }
    }

    pub(crate) const fn as_mut(&mut self) -> Option<&mut T> {
        match self {
            Self::Empty => None,
            Self::Live(value) => Some(value),
        }
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::Empty;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::error::Error;
    use core::fmt::{self, Write};
    use devicenet_core::ExplicitError;

    struct FixedString {
        buf: [u8; 160],
        len: usize,
    }

    impl FixedString {
        const fn new() -> Self {
            Self {
                buf: [0; 160],
                len: 0,
            }
        }

        fn as_str(&self) -> &str {
            core::str::from_utf8(&self.buf[..self.len]).unwrap()
        }
    }

    impl Write for FixedString {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            let bytes = s.as_bytes();
            let end = self.len + bytes.len();
            if end > self.buf.len() {
                return Err(fmt::Error);
            }
            self.buf[self.len..end].copy_from_slice(bytes);
            self.len = end;
            Ok(())
        }
    }

    fn render(value: impl fmt::Display) -> FixedString {
        let mut out = FixedString::new();
        write!(&mut out, "{value}").unwrap();
        out
    }

    #[test]
    fn all_host_error_types_implement_display_error_and_source() {
        const fn assert_error<T: Error + Send + Sync + 'static>() {}
        assert_error::<ScanError>();
        assert_error::<AdmissionError>();
        assert_error::<ClientError>();
        assert_error::<io::IoError>();
        assert_error::<scanner::ScannerError>();

        assert_eq!(render(ScanError::Full).as_str(), "scan list full");
        assert!(ScanError::Full.source().is_none());

        let open_err = ExplicitError::from_codes(0x02, 0x01).unwrap();
        let adm = AdmissionError::OpenRejected(open_err);
        assert!(
            render(adm).as_str().starts_with("UCMM open rejected:"),
            "unexpected AdmissionError display: {}",
            render(adm).as_str()
        );
        let adm_src = adm
            .source()
            .expect("AdmissionError::OpenRejected exposes source");
        assert_eq!(render(adm_src).as_str(), render(open_err).as_str());

        let remote_err = ExplicitError::from_codes(0x0b, 0x02).unwrap();
        let cli = ClientError::Remote(remote_err);
        assert!(
            render(cli).as_str().starts_with("remote error:"),
            "unexpected ClientError display: {}",
            render(cli).as_str()
        );
        let cli_src = cli.source().expect("ClientError::Remote exposes source");
        assert_eq!(render(cli_src).as_str(), render(remote_err).as_str());

        assert_eq!(
            render(ClientError::BufferTooSmall { required: 12 }).as_str(),
            "output buffer too small (need 12 bytes)"
        );
        assert_eq!(
            render(ClientError::FragmentRejected { status: 0x02 }).as_str(),
            "explicit fragment rejected (status 0x02)"
        );

        assert_eq!(
            render(io::IoError::InvalidSize).as_str(),
            "invalid I/O payload size"
        );
        assert!(io::IoError::InvalidSize.source().is_none());

        let proto = scanner::ScannerError::Protocol(ClientError::Timeout);
        assert_eq!(
            render(proto).as_str(),
            "protocol error: transaction timed out"
        );
        let proto_src = proto
            .source()
            .expect("ScannerError::Protocol exposes source");
        assert_eq!(render(proto_src).as_str(), "transaction timed out");

        let io_err = scanner::ScannerError::Io(io::IoError::Conflict);
        assert_eq!(
            render(io_err).as_str(),
            "I/O error: conflicting I/O channel configuration"
        );
        let io_src = io_err.source().expect("ScannerError::Io exposes source");
        assert_eq!(
            render(io_src).as_str(),
            "conflicting I/O channel configuration"
        );

        assert_eq!(
            render(scanner::ScannerError::BufferTooSmall { required: 20 }).as_str(),
            "output buffer too small (need 20 bytes)"
        );
        assert!(scanner::ScannerError::Busy.source().is_none());
    }
}
