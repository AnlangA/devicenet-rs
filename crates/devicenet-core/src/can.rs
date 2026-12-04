use crate::protocol::can_id::{MAX_CAN_ID, MAX_DLC, MAX_MAC_ID};
use core::error::Error;
use core::fmt;

/// Error returned when converting an out-of-range byte (`> 63`) into a [`MacId`].
///
/// Contains the rejected raw byte value.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidMacId(
    /// Rejected raw byte value outside `0..=63`.
    pub u8,
);

impl fmt::Display for InvalidMacId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MAC ID {} out of 0..=63 range", self.0)
    }
}

impl Error for InvalidMacId {}

/// Validated 6-bit DeviceNet node address (`0..=63`, Volume 3, Ed. 1.16, §1-4).
///
/// # Examples
///
/// ```
/// use devicenet_core::{InvalidMacId, MacId};
///
/// # fn main() -> Result<(), InvalidMacId> {
/// let mac = MacId::try_from(12)?;
/// assert_eq!(mac.get(), 12);
/// assert_eq!(u8::from(mac), 12);
/// assert_eq!(MacId::try_from(64), Err(InvalidMacId(64)));
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacId(u8);

impl MacId {
    /// Creates a validated MAC ID in `0..=63`, returning `None` if out of range.
    #[must_use]
    pub const fn new(raw: u8) -> Option<Self> {
        if raw <= MAX_MAC_ID {
            Some(Self(raw))
        } else {
            None
        }
    }

    /// Returns the raw 6-bit MAC ID value (`0..=63`).
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl fmt::Display for MacId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl TryFrom<u8> for MacId {
    type Error = InvalidMacId;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::new(value).ok_or(InvalidMacId(value))
    }
}

impl From<MacId> for u8 {
    fn from(value: MacId) -> Self {
        value.get()
    }
}

/// Error returned when converting an unrecognized byte into a [`BaudRate`].
///
/// Contains the rejected wire baud-rate code.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidBaudRate(
    /// Rejected wire code outside `0..=2`.
    pub u8,
);

impl fmt::Display for InvalidBaudRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid baud rate code {}", self.0)
    }
}

impl Error for InvalidBaudRate {}

/// DeviceNet CAN bit rate selector (Volume 3, Ed. 1.16, §5-4.2.2).
///
/// # Examples
///
/// ```
/// use devicenet_core::{BaudRate, InvalidBaudRate};
///
/// # fn main() -> Result<(), InvalidBaudRate> {
/// let rate = BaudRate::try_from(2)?;
/// assert_eq!(rate, BaudRate::Baud500k);
/// assert_eq!(rate.as_u8(), 2);
/// assert_eq!(BaudRate::try_from(3), Err(InvalidBaudRate(3)));
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(u8)]
pub enum BaudRate {
    /// 125 kbps (wire value `0`).
    #[default]
    Baud125k = 0,
    /// 250 kbps (wire value `1`).
    Baud250k = 1,
    /// 500 kbps (wire value `2`).
    Baud500k = 2,
}

impl BaudRate {
    /// Returns the DeviceNet wire value (`0` = 125k, `1` = 250k, `2` = 500k).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a DeviceNet wire value into a [`BaudRate`], or `None` if invalid.
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Baud125k),
            1 => Some(Self::Baud250k),
            2 => Some(Self::Baud500k),
            _ => None,
        }
    }
}

impl fmt::Display for BaudRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Baud125k => f.write_str("125 kbps"),
            Self::Baud250k => f.write_str("250 kbps"),
            Self::Baud500k => f.write_str("500 kbps"),
        }
    }
}

impl TryFrom<u8> for BaudRate {
    type Error = InvalidBaudRate;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_u8(value).ok_or(InvalidBaudRate(value))
    }
}

impl From<BaudRate> for u8 {
    fn from(value: BaudRate) -> Self {
        value.as_u8()
    }
}

/// Outcome of a CAN transmit attempt reported back to a [`Node`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TxOutcome {
    /// The frame was transmitted onto the CAN bus.
    Sent,
    /// The transmit mailbox was busy or failed; retain the frame for retry.
    Retry,
}

/// Error returned when constructing a [`CanFrame`] with invalid parameters.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FrameError {
    /// The CAN identifier exceeds the 11-bit standard range (`0..=0x7FF`).
    IdentifierOutOfRange,
    /// The payload exceeds the 8-byte classic CAN maximum length.
    DataTooLong,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IdentifierOutOfRange => f.write_str("CAN identifier out of 11-bit range"),
            Self::DataTooLong => f.write_str("CAN frame payload exceeds 8 bytes"),
        }
    }
}

impl Error for FrameError {}

/// Standard 11-bit classic CAN data frame carrying up to 8 payload bytes (Volume 3, Ed. 1.16, §2-2).
///
/// # Examples
///
/// ```
/// use devicenet_core::{CanFrame, FrameError};
///
/// # fn main() -> Result<(), FrameError> {
/// let frame = CanFrame::new(0x413, &[0x01, 0x8E, 0x34, 0x12])?;
/// assert_eq!(frame.id(), 0x413);
/// assert_eq!(frame.data(), &[0x01, 0x8E, 0x34, 0x12]);
/// assert_eq!(CanFrame::new(0x800, &[]), Err(FrameError::IdentifierOutOfRange));
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CanFrame {
    id: u16,
    len: u8,
    bytes: [u8; MAX_DLC],
}

impl CanFrame {
    /// Constructs a standard 11-bit CAN frame with up to 8 payload bytes.
    ///
    /// # Errors
    ///
    /// Returns [`FrameError::IdentifierOutOfRange`] if `id > 0x7FF`, or
    /// [`FrameError::DataTooLong`] if `data.len() > 8`.
    pub fn new(id: u16, data: &[u8]) -> Result<Self, FrameError> {
        if id > MAX_CAN_ID {
            return Err(FrameError::IdentifierOutOfRange);
        }
        let len = u8::try_from(data.len()).map_err(|_| FrameError::DataTooLong)?;
        let mut bytes = [0; MAX_DLC];
        let payload = bytes.get_mut(..data.len()).ok_or(FrameError::DataTooLong)?;
        payload.copy_from_slice(data);
        Ok(Self { id, len, bytes })
    }

    /// Returns the 11-bit standard CAN identifier.
    #[must_use]
    pub const fn id(&self) -> u16 {
        self.id
    }

    /// Returns the frame payload bytes (`0..=8` bytes).
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

/// Backpressure error indicating the node cannot consume an incoming frame yet.
///
/// The driver retains the frame and retries it in receive order after pending
/// work progresses.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ReceiveBusy;

impl fmt::Display for ReceiveBusy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("node receive path busy; retry frame later")
    }
}

impl Error for ReceiveBusy {}

/// Synchronous boundary shared by a superloop and an event-driven CAN adapter.
///
/// A single owner serializes all calls. Deliver the current monotonic time in
/// milliseconds via [`Self::on_time`] before processing events at that time;
/// deadlines returned by [`Self::next_deadline`] use that same clock. A driver
/// can copy a pending frame from [`Self::pending_tx`] into its transmit mailbox,
/// feed the completion timestamp to [`Self::on_time`], and report
/// [`TxOutcome::Sent`] to [`Self::tx_result`] when CAN transmission succeeds.
/// While awaiting completion, it must not enqueue the same frame twice; a busy
/// or failed submission reports [`TxOutcome::Retry`]. See DeviceNet Vol. 3
/// Ed. 1.16 §2-3.3 for duplicate MAC check timing.
pub trait Node {
    /// Processes an incoming CAN frame.
    ///
    /// On success the frame may be released, including frames addressed to
    /// another node.
    ///
    /// # Errors
    ///
    /// Returns [`ReceiveBusy`] when the node cannot accept the frame yet; the
    /// caller should retry the same frame in receive order after outstanding
    /// work progresses.
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy>;
    /// Advances the node's monotonic clock to `now_ms` milliseconds.
    fn on_time(&mut self, now_ms: u64);
    /// Returns the next monotonic millisecond deadline at which [`Self::on_time`] should run.
    fn next_deadline(&self) -> Option<u64>;
    /// Returns the next CAN frame queued for transmission, if any.
    fn pending_tx(&self) -> Option<&CanFrame>;
    /// Reports the transmit outcome for the frame returned by [`Self::pending_tx`].
    fn tx_result(&mut self, outcome: TxOutcome);
}

/// Extension of [`Node`] pairing each pending CAN frame with a generation token.
///
/// Drivers pass the token returned by [`Self::pending_transmission`] back to
/// [`Self::complete_transmission`] so stale completions after a reset, bus-off,
/// or prior transmission are ignored.
pub trait TaggedNode: Node {
    /// Returns the active transmission token and pending CAN frame, if any.
    fn pending_transmission(&self) -> Option<(u32, &CanFrame)>;
    /// Completes a pending transmission only if `token` matches the current generation.
    ///
    /// Returns `true` when `token` matched an active pending transmission and
    /// `outcome` was applied, or `false` when the completion was stale or no
    /// transmission was pending.
    fn complete_transmission(&mut self, token: u32, outcome: TxOutcome) -> bool;
}

#[cfg(test)]
mod tests {
    use super::*;

    const _: () = {
        const fn assert_error_bounds<T: Error + Send + Sync + 'static>() {}
        assert_error_bounds::<InvalidMacId>();
        assert_error_bounds::<InvalidBaudRate>();
        assert_error_bounds::<FrameError>();
        assert_error_bounds::<ReceiveBusy>();
    };

    #[test]
    fn address_baud_rate_and_frame_boundaries() {
        // DeviceNet Vol. 3 Ed. 1.16 §§1-4, 2-2, and 5-4.2.2.
        assert_eq!(MacId::new(0).unwrap().get(), 0);
        assert_eq!(MacId::new(63).unwrap().get(), 63);
        assert_eq!(MacId::new(64), None);
        assert_eq!(MacId::try_from(63).map(u8::from), Ok(63));
        assert_eq!(MacId::try_from(64), Err(InvalidMacId(64)));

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
        assert_eq!(BaudRate::try_from(3), Err(InvalidBaudRate(3)));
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

    #[test]
    fn can_errors_implement_display_and_error() {
        let mut buf = [0u8; 64];
        for (err, expected) in [
            (
                FrameError::IdentifierOutOfRange,
                "CAN identifier out of 11-bit range",
            ),
            (FrameError::DataTooLong, "CAN frame payload exceeds 8 bytes"),
        ] {
            assert!(err.source().is_none());
            let written = fmt_to_buf(&mut buf, format_args!("{err}"));
            assert_eq!(written, expected);
        }
        assert!(ReceiveBusy.source().is_none());
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{ReceiveBusy}")),
            "node receive path busy; retry frame later"
        );
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{}", InvalidMacId(64))),
            "MAC ID 64 out of 0..=63 range"
        );
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{}", InvalidBaudRate(9))),
            "invalid baud rate code 9"
        );
    }

    fn fmt_to_buf<'a>(buf: &'a mut [u8], args: fmt::Arguments<'_>) -> &'a str {
        struct Writer<'a> {
            buf: &'a mut [u8],
            len: usize,
        }
        impl fmt::Write for Writer<'_> {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                let bytes = s.as_bytes();
                let end = self.len.checked_add(bytes.len()).ok_or(fmt::Error)?;
                let dst = self.buf.get_mut(self.len..end).ok_or(fmt::Error)?;
                dst.copy_from_slice(bytes);
                self.len = end;
                Ok(())
            }
        }
        let mut writer = Writer { buf, len: 0 };
        fmt::write(&mut writer, args).unwrap();
        let len = writer.len;
        core::str::from_utf8(&buf[..len]).unwrap()
    }
}
