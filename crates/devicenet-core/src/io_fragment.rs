//! `DeviceNet` Vol. 3 Ed. 1.16 §2-9.2, unacknowledged I/O fragmentation.
//!
//! Use these helpers for a connection direction whose negotiated size exceeds eight.
//! The caller provides storage and a connection-specific [`CanId`].

use crate::protocol::{can_id, fragment};
use crate::{CanFrame, CanId};
use core::error::Error;
use core::fmt;

const IO_FRAG_CHUNK_U16: u16 = 7;

/// Error returned when fragmenting an I/O production snapshot (Vol. 3 Ed. 1.16 §2-9.2).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IoFragmentError {
    /// Snapshot length exceeds the `u16::MAX` maximum supported by [`IoFragmenter`].
    SnapshotTooLong {
        /// Rejected snapshot byte length.
        len: usize,
    },
}

impl fmt::Display for IoFragmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SnapshotTooLong { len } => {
                write!(f, "I/O snapshot length {len} exceeds 65535 bytes")
            }
        }
    }
}

impl Error for IoFragmentError {}

/// Outcome of feeding one unacknowledged I/O fragment frame into [`IoReassembly`]
/// (`DeviceNet` Vol. 3 Ed. 1.16 §2-9.2).
#[must_use]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IoFragmentRx<'a> {
    /// Final or single fragment completed reassembly; carries the full I/O image.
    Complete(&'a [u8]),
    /// Valid non-final fragment accepted; awaiting subsequent fragments.
    Progress,
    /// Frame was empty, malformed, out of sequence, or exceeded buffer capacity; reassembly reset.
    Error,
}

/// Unacknowledged I/O fragment reassembly state for one connection (Vol. 3 §2-9.2).
///
/// Use this receiver for a fragmented connection direction (negotiated size
/// greater than eight bytes). Filter incoming frames by the connection's
/// CAN ID first. The receiver only inspects the payload and tracks an offset
/// and a fragment count.
///
/// Supply the same receive buffer, sized to `consumed_connection_size`, across
/// the series. Keep it intact until [`IoFragmentRx::Complete`] or a reset.
/// Only the returned slice belongs to the completed image. The remaining
/// bytes may still contain data from an earlier series.
///
/// # Examples
///
/// An empty production on a fragmented connection has a single control
/// byte. An empty CAN frame on that connection has no control byte.
///
/// ```
/// use devicenet_core::{CanFrame, CanId, IoFragmentRx, IoReassembly};
///
/// let id = CanId::try_new(0x20a).unwrap();
/// let mut rx = IoReassembly::new();
/// let mut storage = [0; 12];
/// let missing = CanFrame::from_array(id, []);
/// let empty = CanFrame::from_array(id, [0x3f]);
/// assert_eq!(rx.receive_checked(&missing, &mut storage), IoFragmentRx::Error);
/// assert_eq!(rx.receive_checked(&empty, &mut storage), IoFragmentRx::Complete(&[]));
/// ```
#[derive(Debug, Default)]
pub struct IoReassembly {
    used: u16,
    next: Option<u8>,
}

impl IoReassembly {
    /// Inactive reassembly state suitable for statically allocated workspaces.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            used: 0,
            next: None,
        }
    }

    /// Discards any partially reassembled I/O image.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Feeds one I/O fragment frame into `buffer`, returning the complete image on the last fragment.
    ///
    /// A new first fragment starts a fresh series even if the previous series
    /// was incomplete (`DeviceNet` Vol. 3 Ed. 1.16, Table 2-9.3). Out-of-sequence
    /// or oversized fragments reset reassembly and return `None`.
    /// Valid partial images also return `None`. Use [`Self::receive_checked`]
    /// when the caller needs to distinguish these outcomes.
    #[must_use]
    pub fn receive<'a>(&mut self, frame: &CanFrame, buffer: &'a mut [u8]) -> Option<&'a [u8]> {
        match self.receive_checked(frame, buffer) {
            IoFragmentRx::Complete(data) => Some(data),
            IoFragmentRx::Progress | IoFragmentRx::Error => None,
        }
    }

    /// Feeds one I/O fragment frame into `buffer`, distinguishing valid multi-frame progress
    /// from malformed, out-of-sequence, or overflowing fragments (`DeviceNet` Vol. 3 §2-9.2).
    ///
    /// [`IoFragmentRx::Complete`] borrows the caller's buffer. Validate the
    /// resulting length against the selected Assembly before applying outputs.
    /// Both completion and error reset the receiver for the next series.
    pub fn receive_checked<'a>(
        &mut self,
        frame: &CanFrame,
        buffer: &'a mut [u8],
    ) -> IoFragmentRx<'a> {
        let Some((&header, payload)) = frame.data().split_first() else {
            self.reset();
            return IoFragmentRx::Error;
        };
        if header != fragment::IO_SINGLE_HEADER && payload.is_empty() {
            self.reset();
            return IoFragmentRx::Error;
        }
        let kind = header >> fragment::KIND_SHIFT;
        let count = header & fragment::COUNT_MASK;
        if kind == fragment::KIND_FIRST {
            self.reset();
            if count != 0 && count != fragment::IO_SINGLE_HEADER {
                return IoFragmentRx::Error;
            }
        } else if kind == fragment::KIND_ACK || self.next != Some(count) {
            self.reset();
            return IoFragmentRx::Error;
        }
        let start = usize::from(self.used);
        let Some(end) = start.checked_add(payload.len()) else {
            self.reset();
            return IoFragmentRx::Error;
        };
        let Some(destination) = buffer.get_mut(start..end) else {
            self.reset();
            return IoFragmentRx::Error;
        };
        let Ok(used) = u16::try_from(end) else {
            self.reset();
            return IoFragmentRx::Error;
        };
        destination.copy_from_slice(payload);
        if kind == fragment::KIND_LAST || header == fragment::IO_SINGLE_HEADER {
            self.reset();
            return match buffer.get(..end) {
                Some(data) => IoFragmentRx::Complete(data),
                None => IoFragmentRx::Error,
            };
        }
        self.used = used;
        self.next = Some((count + 1) & fragment::COUNT_MASK);
        IoFragmentRx::Progress
    }
}

/// Fragmentation cursor over one frozen I/O production snapshot (Vol. 3 §2-9.2).
///
/// The caller retains each returned [`CanFrame`] until transmitted on the bus
/// and passes the same unchanged snapshot slice to every [`Self::next_frame`]
/// call. Advancing the cursor consumes a fragment. If the transmit mailbox is
/// busy, retry the saved frame before asking for another. Start each new
/// production with a fresh cursor.
///
/// # Examples
///
/// ```
/// use devicenet_core::{CanId, IoFragmenter, IoReassembly};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let id = CanId::try_from(0x3CA)?;
/// let payload = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10];
/// let mut tx = IoFragmenter::new();
/// let mut rx = IoReassembly::new();
/// let mut buf = [0u8; 16];
/// let mut completed = None;
///
/// while let Some(frame) = tx.next_frame(id, &payload)? {
///     completed = rx.receive(&frame, &mut buf);
/// }
/// assert_eq!(completed, Some(&payload[..]));
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct IoFragmenter {
    offset: u16,
    done: bool,
}

impl Default for IoFragmenter {
    fn default() -> Self {
        Self::new()
    }
}

impl IoFragmenter {
    /// Creates a new fragmentation cursor positioned at byte offset `0`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            offset: 0,
            done: false,
        }
    }

    /// Emits the next I/O fragment carrying up to seven bytes of `snapshot` (Table 2-9.2).
    ///
    /// Emits the single-fragment marker (`0x3F`) even for an empty production on
    /// a fragmented connection, and returns `Ok(None)` once all fragments have
    /// been produced.
    ///
    /// # Errors
    ///
    /// Returns [`IoFragmentError::SnapshotTooLong`] if `snapshot.len() > u16::MAX`.
    pub fn next_frame(
        &mut self,
        id: CanId,
        snapshot: &[u8],
    ) -> Result<Option<CanFrame>, IoFragmentError> {
        if self.done {
            return Ok(None);
        }
        if snapshot.len() > usize::from(u16::MAX) {
            return Err(IoFragmentError::SnapshotTooLong {
                len: snapshot.len(),
            });
        }
        let start = usize::from(self.offset);
        let Some(remaining) = snapshot.get(start..) else {
            self.done = true;
            return Ok(None);
        };
        let n = remaining.len().min(fragment::IO_FRAG_CHUNK);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "n <= IO_FRAG_CHUNK (7), which always fits in u16"
        )]
        let n_u16 = n as u16;
        let last = n == remaining.len();
        let count = (self.offset / IO_FRAG_CHUNK_U16).to_le_bytes()[0] & fragment::COUNT_MASK;
        let header = match (start == 0, last) {
            (true, true) => fragment::IO_SINGLE_HEADER,
            (true, false) => fragment::KIND_FIRST_BITS,
            (false, true) => fragment::KIND_LAST_BITS | count,
            (false, false) => fragment::KIND_MIDDLE_BITS | count,
        };
        let mut bytes = [0u8; can_id::MAX_DLC];
        let [first, tail @ ..] = &mut bytes;
        *first = header;
        if let (Some(dst), Some(src)) = (tail.get_mut(..n), remaining.get(..n)) {
            dst.copy_from_slice(src);
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "n <= IO_FRAG_CHUNK (7), so n + 1 <= 8 fits in u8"
        )]
        let dlc = (n + 1) as u8;
        let frame = CanFrame::from_buf(id, bytes, dlc);
        self.offset = self.offset.saturating_add(n_u16);
        self.done = last;
        Ok(Some(frame))
    }
}
