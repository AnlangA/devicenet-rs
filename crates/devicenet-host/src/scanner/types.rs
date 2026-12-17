//! Public configuration, status, and error types for [`super::Scanner`].

use crate::ClientError;
use crate::io::IoError;
use core::fmt;

/// Default delay before probing an offline/failed peer again (ms).
const DEFAULT_RETRY_MS: u32 = 1_000;
/// Default explicit connection EPR and idle health-check interval (ms).
const DEFAULT_HEARTBEAT_MS: u16 = 1_000;

/// Per-peer timing policy for [`super::Scanner`].
///
/// Both fields default to 1,000 ms. [`super::Scanner::add`] validates both
/// intervals before reserving a peer slot.
///
/// # Examples
///
/// ```
/// use devicenet_core::MacId;
/// use devicenet_host::scanner::{PeerConfig, Scanner, ScannerError};
///
/// let mut scanner = Scanner::<1, 0>::new(MacId::try_from(1).unwrap());
/// let peer = MacId::try_from(2).unwrap();
/// assert_eq!(scanner.add(peer, PeerConfig::new(0, 500)), Err(ScannerError::Invalid));
/// assert!(scanner.is_empty());
/// scanner.add(peer, PeerConfig::new(250, 500)).unwrap();
/// ```
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct PeerConfig {
    /// Delay before probing a failed node again in milliseconds.
    pub retry_ms: u32,
    /// Explicit connection EPR and interval between health reads when idle in milliseconds.
    pub heartbeat_ms: u16,
}

impl PeerConfig {
    /// Creates a peer timing policy with explicit retry and heartbeat intervals in milliseconds.
    #[must_use]
    pub const fn new(retry_ms: u32, heartbeat_ms: u16) -> Self {
        Self {
            retry_ms,
            heartbeat_ms,
        }
    }
}

impl Default for PeerConfig {
    fn default() -> Self {
        Self::new(DEFAULT_RETRY_MS, DEFAULT_HEARTBEAT_MS)
    }
}

/// Discovery and connection lifecycle state of a peer managed by [`super::Scanner`].
///
/// The scanner can recover one peer while others stay online. Query
/// [`super::Scanner::last_error`] for the last fault and [`super::Scanner::io_status`]
/// for individual channel readiness.
#[must_use]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum PeerStatus {
    /// Peer has not yet begun discovery (or link is offline).
    Offline,
    /// Probing the peer with UCMM Open to determine UCMM vs. Group 2 Only support.
    Discovering,
    /// Allocating the peer's predefined master/slave connection set.
    Allocating,
    /// Writing initial Connection Object EPR, inhibit, and multicast attributes.
    Configuring,
    /// Peer is online via Group 2 Only predefined connections and proxy.
    OnlineGroup2,
    /// Peer is online via a dynamic UCMM explicit connection.
    OnlineUcmm,
    /// Peer faulted and is releasing resources or waiting for its retry timer.
    Recovering,
    /// Peer removal was requested; releasing and closing connections before reclaiming its slot.
    Removing,
}

/// Errors returned by [`super::Scanner`] management, I/O, and explicit operations.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum ScannerError {
    /// Peer or I/O channel table has reached its fixed capacity.
    Full,
    /// Peer MAC ID or conflicting I/O channel is already registered.
    Duplicate,
    /// Referenced peer or I/O channel is not registered.
    Unknown,
    /// Supplied address, timing parameter, or request violates scanner constraints.
    Invalid,
    /// Peer or scanner is busy with an active transaction, managed network, or live state.
    Busy,
    /// Target peer is not currently online.
    Offline,
    /// Caller's output buffer is smaller than the pending explicit response payload.
    BufferTooSmall {
        /// Exact payload byte count required to consume the pending response.
        required: u16,
    },
    /// Underlying explicit protocol or transport error.
    Protocol(ClientError),
    /// Underlying predefined I/O scheduler error.
    Io(IoError),
}

impl fmt::Display for ScannerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Full => f.write_str("scanner table full"),
            Self::Duplicate => f.write_str("duplicate scanner entry"),
            Self::Unknown => f.write_str("unknown scanner entry"),
            Self::Invalid => f.write_str("invalid scanner argument"),
            Self::Busy => f.write_str("scanner busy"),
            Self::Offline => f.write_str("peer offline"),
            Self::BufferTooSmall { required } => {
                write!(f, "output buffer too small (need {required} bytes)")
            }
            Self::Protocol(err) => write!(f, "protocol error: {err}"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
        }
    }
}

impl core::error::Error for ScannerError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Protocol(err) => Some(err),
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<ClientError> for ScannerError {
    fn from(e: ClientError) -> Self {
        Self::Protocol(e)
    }
}

impl From<IoError> for ScannerError {
    fn from(e: IoError) -> Self {
        Self::Io(e)
    }
}
