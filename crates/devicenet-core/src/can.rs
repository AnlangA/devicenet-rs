use crate::protocol::can_id::{MAX_CAN_ID, MAX_DLC, MAX_MAC_ID};

/// A DeviceNet node address (Volume 3, Ed. 1.16, §1-4).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacId(u8);

impl MacId {
    pub const fn new(raw: u8) -> Option<Self> {
        if raw <= MAX_MAC_ID {
            Some(Self(raw))
        } else {
            None
        }
    }

    pub const fn get(self) -> u8 {
        self.0
    }
}

/// DeviceNet CAN bit rate selector (Volume 3, Ed. 1.16, §5-4.2.2).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum BaudRate {
    #[default]
    Baud125k = 0,
    Baud250k = 1,
    Baud500k = 2,
}

impl BaudRate {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Baud125k),
            1 => Some(Self::Baud250k),
            2 => Some(Self::Baud500k),
            _ => None,
        }
    }
}

impl TryFrom<u8> for BaudRate {
    type Error = ();

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_u8(value).ok_or(())
    }
}

impl From<BaudRate> for u8 {
    fn from(value: BaudRate) -> Self {
        value.as_u8()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameError {
    IdentifierOutOfRange,
    DataTooLong,
}

/// A standard eleven-bit CAN data frame (Volume 3, Ed. 1.16, §2-2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CanFrame {
    id: u16,
    len: u8,
    bytes: [u8; MAX_DLC],
}

impl CanFrame {
    pub fn new(id: u16, data: &[u8]) -> Result<Self, FrameError> {
        if id > MAX_CAN_ID {
            return Err(FrameError::IdentifierOutOfRange);
        }
        let mut bytes = [0; MAX_DLC];
        let payload = bytes.get_mut(..data.len()).ok_or(FrameError::DataTooLong)?;
        payload.copy_from_slice(data);
        Ok(Self {
            id,
            len: data.len() as u8,
            bytes,
        })
    }

    pub const fn id(&self) -> u16 {
        self.id
    }

    pub fn data(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

/// The node has not consumed the frame. The driver retains it for retry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiveBusy;

/// Synchronous boundary shared by a superloop and an event-driven adapter.
///
/// A single owner serializes all calls. Deliver the current monotonic time in
/// milliseconds before processing events at that time. Deadlines use that same
/// clock. A driver can copy a pending frame into its transmit mailbox. It feeds
/// the completion time to `on_time` and reports `tx_result(true)` when CAN
/// transmission succeeds. While awaiting completion, it must not enqueue the
/// same frame twice. A busy or failed submission can report `false` for retry.
/// See DeviceNet Vol. 3 Ed. 1.16 §2-3.3 for duplicate MAC check timing.
pub trait Node {
    /// On success the frame may be released, including frames addressed to
    /// another node. On `ReceiveBusy`, retry the same frame in receive order
    /// after the outstanding work has progressed.
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy>;
    fn on_time(&mut self, now_ms: u64);
    fn next_deadline(&self) -> Option<u64>;
    fn pending_tx(&self) -> Option<&CanFrame>;
    fn tx_result(&mut self, sent: bool);
}

/// Extension of `Node` pairing each pending CAN frame with a generation token
/// so stale completions after reset, bus-off, or prior transmission are ignored.
pub trait TaggedNode: Node {
    fn pending_transmission(&self) -> Option<(u32, &CanFrame)>;
    fn complete_transmission(&mut self, token: u32, sent: bool) -> bool;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_baud_rate_and_frame_boundaries() {
        // DeviceNet Vol. 3 Ed. 1.16 §§1-4, 2-2, and 5-4.2.2.
        assert_eq!(MacId::new(0).unwrap().get(), 0);
        assert_eq!(MacId::new(63).unwrap().get(), 63);
        assert_eq!(MacId::new(64), None);

        assert_eq!(BaudRate::default(), BaudRate::Baud125k);
        for (raw, expected) in [
            (0, BaudRate::Baud125k),
            (1, BaudRate::Baud250k),
            (2, BaudRate::Baud500k),
        ] {
            assert_eq!(BaudRate::try_from(raw), Ok(expected));
            assert_eq!(expected.as_u8(), raw);
            assert_eq!(u8::from(expected), raw);
        }
        assert_eq!(BaudRate::try_from(3), Err(()));
        assert_eq!(BaudRate::from_u8(255), None);

        assert_eq!(CanFrame::new(0, &[]).unwrap().data(), &[] as &[u8]);
        let frame = CanFrame::new(0x7ff, &[0x55; 8]).unwrap();
        assert_eq!(frame.id(), 0x7ff);
        assert_eq!(frame.data(), &[0x55; 8]);
        assert_eq!(
            CanFrame::new(0x800, &[]),
            Err(FrameError::IdentifierOutOfRange)
        );
        assert_eq!(CanFrame::new(0, &[0; 9]), Err(FrameError::DataTooLong));
    }
}
