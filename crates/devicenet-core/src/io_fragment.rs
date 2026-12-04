//! DeviceNet Vol. 3 Ed. 1.16 §2-9.2, unacknowledged I/O fragmentation.
//! Use these helpers for a connection direction whose negotiated size exceeds eight.
//! The caller provides storage and a connection-specific CAN identifier.

use crate::protocol::{can_id, fragment};
use crate::{CanFrame, FrameError};

const IO_FRAG_CHUNK_U16: u16 = 7;

/// Unacknowledged I/O fragment reassembly state for one connection (Vol. 3 §2-9.2).
///
/// The caller supplies the same receive buffer (sized to
/// `consumed_connection_size`) across every frame of a series.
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
    /// was incomplete (DeviceNet Vol. 3 Ed. 1.16, Table 2-9.3). Out-of-sequence
    /// or oversized fragments reset reassembly and return `None`.
    pub fn receive<'a>(&mut self, frame: &CanFrame, buffer: &'a mut [u8]) -> Option<&'a [u8]> {
        let Some((&header, payload)) = frame.data().split_first() else {
            self.reset();
            return None;
        };
        let kind = header >> fragment::KIND_SHIFT;
        let count = header & fragment::COUNT_MASK;
        if kind == fragment::KIND_FIRST {
            self.reset();
            if count != 0 && count != fragment::IO_SINGLE_HEADER {
                return None;
            }
        } else if kind == fragment::KIND_ACK || self.next != Some(count) {
            self.reset();
            return None;
        }
        let start = usize::from(self.used);
        let Some(end) = start.checked_add(payload.len()) else {
            self.reset();
            return None;
        };
        let Some(destination) = buffer.get_mut(start..end) else {
            self.reset();
            return None;
        };
        let Ok(used) = u16::try_from(end) else {
            self.reset();
            return None;
        };
        destination.copy_from_slice(payload);
        if kind == fragment::KIND_LAST || header == fragment::IO_SINGLE_HEADER {
            self.reset();
            return Some(&buffer[..end]);
        }
        self.used = used;
        self.next = Some((count + 1) & fragment::COUNT_MASK);
        None
    }
}

/// Fragmentation cursor over one frozen I/O production snapshot (Vol. 3 §2-9.2).
///
/// The caller retains each returned [`CanFrame`] until transmitted on the bus
/// and passes the same unchanged snapshot slice to every [`Self::next_frame`]
/// call.
///
/// # Examples
///
/// ```
/// use devicenet_core::{FrameError, IoFragmenter, IoReassembly};
///
/// # fn main() -> Result<(), FrameError> {
/// let payload = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10];
/// let mut tx = IoFragmenter::new();
/// let mut rx = IoReassembly::new();
/// let mut buf = [0u8; 16];
/// let mut completed = None;
///
/// while let Some(frame) = tx.next_frame(0x3CA, &payload)? {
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
    /// Returns [`FrameError::IdentifierOutOfRange`] if `id > 0x7FF`, or
    /// [`FrameError::DataTooLong`] if `snapshot.len() > u16::MAX`.
    pub fn next_frame(&mut self, id: u16, snapshot: &[u8]) -> Result<Option<CanFrame>, FrameError> {
        if self.done {
            return Ok(None);
        }
        if id > can_id::MAX_CAN_ID {
            return Err(FrameError::IdentifierOutOfRange);
        }
        if snapshot.len() > usize::from(u16::MAX) {
            return Err(FrameError::DataTooLong);
        }
        let start = usize::from(self.offset);
        let Some(remaining) = snapshot.get(start..) else {
            return Ok(None);
        };
        let n = remaining.len().min(fragment::IO_FRAG_CHUNK);
        let n_u16 = u16::try_from(n).map_err(|_| FrameError::DataTooLong)?;
        let last = n == remaining.len();
        let count = (self.offset / IO_FRAG_CHUNK_U16).to_le_bytes()[0] & fragment::COUNT_MASK;
        let header = match (start == 0, last) {
            (true, true) => fragment::IO_SINGLE_HEADER,
            (true, false) => fragment::KIND_FIRST_BITS,
            (false, true) => fragment::KIND_LAST_BITS | count,
            (false, false) => fragment::KIND_MIDDLE_BITS | count,
        };
        let mut bytes = [0; can_id::MAX_DLC];
        bytes[0] = header;
        bytes[1..=n].copy_from_slice(&remaining[..n]);
        let frame = CanFrame::new(id, &bytes[..=n])?;
        self.offset = self.offset.saturating_add(n_u16);
        self.done = last;
        Ok(Some(frame))
    }
}
