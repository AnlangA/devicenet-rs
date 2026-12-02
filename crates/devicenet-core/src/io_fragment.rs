//! DeviceNet Vol. 3 Ed. 1.16 §2-9.2, unacknowledged I/O fragmentation.
//! Use these helpers for a connection direction whose negotiated size exceeds eight.
//! The caller provides storage and a connection-specific CAN identifier.

use crate::CanFrame;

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
        let kind = header >> 6;
        let count = header & 0x3f;
        if kind == 0 {
            self.reset();
            if count != 0 && count != 0x3f {
                return None;
            }
        } else if kind == 3 || self.next != Some(count) {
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
        if kind == 2 || header == 0x3f {
            self.reset();
            return Some(&buffer[..end]);
        }
        self.used = used;
        self.next = Some((count + 1) & 0x3f);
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
        let n = remaining.len().min(7);
        let last = n == remaining.len();
        let count = ((start / 7) & 0x3f) as u8;
        let header = match (start == 0, last) {
            (true, true) => 0x3f,
            (true, false) => 0,
            (false, true) => 0x80 | count,
            (false, false) => 0x40 | count,
        };
        let mut bytes = [0; 8];
        bytes[0] = header;
        bytes[1..=n].copy_from_slice(&remaining[..n]);
        let frame = CanFrame::new(id, &bytes[..=n]).ok()?;
        self.offset += n as u16;
        self.done = last;
        Some(frame)
    }
}
