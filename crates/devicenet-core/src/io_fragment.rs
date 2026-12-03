//! DeviceNet Vol. 3 Ed. 1.16 §2-9.2, unacknowledged I/O fragmentation.
//! Use these helpers for a connection direction whose negotiated size exceeds eight.
//! The caller provides storage and a connection-specific CAN identifier.

use crate::CanFrame;
use crate::protocol::{can_id, fragment};

/// Reassembly state for one connection. The receive buffer must be the same
/// buffer (limited to consumed_connection_size) throughout a transfer.
#[derive(Default)]
pub struct IoReassembly {
    used: u16,
    next: Option<u8>,
}

impl IoReassembly {
    /// Inactive reassembly state suitable for statically allocated workspaces.
    pub const fn new() -> Self {
        Self {
            used: 0,
            next: None,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Returns data only upon a complete series. A new first fragment starts
    /// a fresh series, even if the previous one was incomplete (table 2-9.3).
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
        let end = start + payload.len();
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

/// Cursor over one frozen production. The caller retains each returned CAN
/// frame until confirmed on the bus and supplies the same snapshot for all frames.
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
    pub const fn new() -> Self {
        Self {
            offset: 0,
            done: false,
        }
    }

    /// Produces up to seven data bytes per frame (table 2-9.2). The single-
    /// fragment marker is used even for an empty production on this connection.
    pub fn next_frame(&mut self, id: u16, snapshot: &[u8]) -> Option<CanFrame> {
        if self.done || snapshot.len() > usize::from(u16::MAX) {
            return None;
        }
        let start = usize::from(self.offset);
        let remaining = snapshot.get(start..)?;
        let n = remaining.len().min(fragment::IO_FRAG_CHUNK);
        let last = n == remaining.len();
        let count = ((start / fragment::IO_FRAG_CHUNK) & usize::from(fragment::COUNT_MASK)) as u8;
        let header = match (start == 0, last) {
            (true, true) => fragment::IO_SINGLE_HEADER,
            (true, false) => fragment::KIND_FIRST_BITS,
            (false, true) => fragment::KIND_LAST_BITS | count,
            (false, false) => fragment::KIND_MIDDLE_BITS | count,
        };
        let mut bytes = [0; can_id::MAX_DLC];
        bytes[0] = header;
        bytes[1..=n].copy_from_slice(&remaining[..n]);
        let frame = CanFrame::new(id, &bytes[..=n]).ok()?;
        self.offset += n as u16;
        self.done = last;
        Some(frame)
    }
}
