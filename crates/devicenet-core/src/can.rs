//! Validated CAN identifiers, classic CAN frames, transmit tokens, and the [`Node`] trait.

use crate::protocol::can_id::{MAX_CAN_ID, MAX_DLC, MAX_MAC_ID};
use core::error::Error;
use core::fmt;

/// Error returned when converting an out-of-range byte (`> 63`) into a [`MacId`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidMacId(u8);

impl InvalidMacId {
    /// Returns the rejected raw byte value outside `0..=63`.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidMacId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MAC ID {} out of 0..=63 range", self.0)
    }
}

impl Error for InvalidMacId {}

/// Validated 6-bit `DeviceNet` node address (`0..=63`, Volume 3, Ed. 1.16, §1-4).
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
/// assert_eq!(MacId::OUT_OF_BOX.get(), 63);
/// assert!(MacId::try_from(64).is_err());
/// # Ok(())
/// # }
/// ```
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MacId(u8);

impl MacId {
    /// Lowest valid `DeviceNet` MAC ID (`0`).
    pub const MIN: Self = Self(0);
    /// Highest valid `DeviceNet` MAC ID (`63`).
    pub const MAX: Self = Self(MAX_MAC_ID);
    /// Standard `DeviceNet` out-of-box default MAC ID (`63`, Vol. 3 §5-4.2.1).
    pub const OUT_OF_BOX: Self = Self(MAX_MAC_ID);

    /// Creates a validated MAC ID in `0..=63`, returning `None` if out of range.
    #[must_use]
    pub const fn new(raw: u8) -> Option<Self> {
        if raw <= MAX_MAC_ID {
            Some(Self(raw))
        } else {
            None
        }
    }

    /// Creates a validated MAC ID in `0..=63`, returning [`InvalidMacId`] if out of range.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidMacId`] when `raw > 63`.
    pub const fn try_new(raw: u8) -> Result<Self, InvalidMacId> {
        match Self::new(raw) {
            Some(mac) => Ok(mac),
            None => Err(InvalidMacId(raw)),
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
        Self::try_new(value)
    }
}

impl From<MacId> for u8 {
    fn from(value: MacId) -> Self {
        value.get()
    }
}

/// Error returned when converting an out-of-range integer (`> 0x7FF`) into a [`CanId`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidCanId(u16);

impl InvalidCanId {
    /// Returns the rejected raw CAN identifier outside `0..=0x7FF`.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }
}

impl fmt::Display for InvalidCanId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CAN identifier 0x{:03x} out of 11-bit range", self.0)
    }
}

impl Error for InvalidCanId {}

/// Validated 11-bit standard CAN identifier (`0..=0x7FF`, Volume 3, Ed. 1.16, §2-2).
///
/// # Examples
///
/// ```
/// use devicenet_core::{CanId, InvalidCanId};
///
/// # fn main() -> Result<(), InvalidCanId> {
/// let id = CanId::try_from(0x413)?;
/// assert_eq!(id.raw(), 0x413);
/// assert_eq!(u16::from(id), 0x413);
/// assert!(CanId::try_from(0x800).is_err());
/// # Ok(())
/// # }
/// ```
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CanId(u16);

impl CanId {
    /// Maximum 11-bit standard CAN identifier (`0x7FF`).
    pub const MAX: Self = Self(MAX_CAN_ID);

    /// Creates a validated 11-bit CAN identifier in `0..=0x7FF`, returning `None` if out of range.
    #[must_use]
    pub const fn new(raw: u16) -> Option<Self> {
        if raw <= MAX_CAN_ID {
            Some(Self(raw))
        } else {
            None
        }
    }

    /// Creates a validated 11-bit CAN identifier, returning [`InvalidCanId`] if `raw > 0x7FF`.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidCanId`] when `raw > 0x7FF`.
    pub const fn try_new(raw: u16) -> Result<Self, InvalidCanId> {
        match Self::new(raw) {
            Some(id) => Ok(id),
            None => Err(InvalidCanId(raw)),
        }
    }

    /// Internal constructor for bit-masked protocol identifiers guaranteed to fit in 11 bits.
    #[must_use]
    pub(crate) const fn from_masked(raw: u16) -> Self {
        Self(raw & MAX_CAN_ID)
    }

    /// Returns the raw 11-bit CAN identifier (`0..=0x7FF`).
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }
}

impl fmt::Display for CanId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:03x}", self.0)
    }
}

impl fmt::LowerHex for CanId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, f)
    }
}

impl fmt::UpperHex for CanId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::UpperHex::fmt(&self.0, f)
    }
}

impl TryFrom<u16> for CanId {
    type Error = InvalidCanId;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        Self::try_new(value)
    }
}

impl From<CanId> for u16 {
    fn from(value: CanId) -> Self {
        value.raw()
    }
}

/// Error returned when converting an unrecognized byte into a [`BaudRate`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidBaudRate(u8);

impl InvalidBaudRate {
    /// Returns the rejected wire baud-rate code outside `0..=2`.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for InvalidBaudRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid baud rate code {}", self.0)
    }
}

impl Error for InvalidBaudRate {}

/// `DeviceNet` CAN bit rate selector (Volume 3, Ed. 1.16, §5-4.2.2).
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
/// assert!(BaudRate::try_from(3).is_err());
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
    /// Returns the `DeviceNet` wire value (`0` = 125k, `1` = 250k, `2` = 500k).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a `DeviceNet` wire value into a [`BaudRate`], or `None` if invalid.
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

/// Opaque generation token pairing a [`PendingTx`] frame with its completion callback.
///
/// Return the captured token to the same [`Node`] that issued it. Compare tokens
/// for equality only. The counter wraps at [`u32::MAX`] and independent nodes
/// can issue the same value.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct TxToken(u32);

impl TxToken {
    /// Wraps a raw `u32` token value (e.g., passed across an FFI boundary).
    #[must_use]
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the underlying `u32` generation token.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Advances the generation, wrapping to zero after [`u32::MAX`].
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

impl fmt::Display for TxToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl From<TxToken> for u32 {
    fn from(token: TxToken) -> Self {
        token.raw()
    }
}

/// Borrowed outgoing CAN frame paired with its [`TxToken`].
///
/// For asynchronous I/O, copy the [`CanFrame`] into the driver's mailbox and
/// store the token alongside it. See [`Node`] for the completion sequence.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PendingTx<'a> {
    /// Generation token identifying this queued frame across retries.
    pub token: TxToken,
    /// CAN frame queued for hardware transmission.
    pub frame: &'a CanFrame,
}

/// Result of reporting a transmit completion to [`Node::complete_tx`].
#[must_use]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TxCompletion {
    /// The token matched and the node applied the outcome. This includes
    /// [`TxOutcome::Retry`], which leaves the frame pending.
    Applied,
    /// The token was stale (invalidated by reset, bus-off, or prior completion) or no frame was pending.
    Stale,
}

impl TxCompletion {
    /// Returns `true` if the completion matched and was applied.
    #[must_use]
    pub const fn is_applied(self) -> bool {
        matches!(self, Self::Applied)
    }

    /// Returns `true` if the completion was ignored as stale.
    #[must_use]
    pub const fn is_stale(self) -> bool {
        matches!(self, Self::Stale)
    }
}

/// Single-frame transmit mailbox paired with a wrapping [`TxToken`] generation counter.
///
/// Useful for implementing [`Node`] in drivers and protocol state machines without
/// duplicating generation-bumping logic.
///
/// # Examples
///
/// A retry preserves the frame and token. Replacing the frame invalidates
/// the previous generation even when the replacement has identical bytes.
///
/// ```
/// use devicenet_core::{CanFrame, CanId, TxCompletion, TxOutcome, TxSlot};
///
/// let frame = CanFrame::from_array(CanId::MAX, [1, 2]);
/// let mut slot = TxSlot::new();
/// slot.queue(frame);
/// let first = slot.token();
/// assert_eq!(slot.complete(first, TxOutcome::Retry), (TxCompletion::Applied, None));
/// assert_eq!(slot.token(), first);
///
/// slot.queue(frame);
/// let second = slot.token();
/// assert_eq!(slot.complete(first, TxOutcome::Sent), (TxCompletion::Stale, None));
/// assert_eq!(slot.complete(second, TxOutcome::Sent), (TxCompletion::Applied, Some(frame)));
/// assert!(slot.pending().is_none());
/// ```
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct TxSlot {
    frame: Option<CanFrame>,
    token: TxToken,
}

impl Default for TxSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl TxSlot {
    /// Creates an empty transmit slot with initial token `0`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            frame: None,
            token: TxToken::from_raw(0),
        }
    }

    /// Returns `true` when a frame is currently queued in this slot.
    #[must_use]
    pub const fn is_occupied(&self) -> bool {
        self.frame.is_some()
    }

    /// Returns the current generation token.
    #[must_use]
    pub const fn token(&self) -> TxToken {
        self.token
    }

    /// Returns the queued [`CanFrame`], if any.
    #[must_use]
    pub const fn frame(&self) -> Option<&CanFrame> {
        self.frame.as_ref()
    }

    /// Returns the queued frame paired with its [`TxToken`], if any.
    #[must_use]
    pub const fn pending(&self) -> Option<PendingTx<'_>> {
        match self.frame.as_ref() {
            Some(frame) => Some(PendingTx {
                token: self.token,
                frame,
            }),
            None => None,
        }
    }

    /// Places `frame` into the slot and unconditionally advances the generation token.
    ///
    /// Always advancing the token prevents any token observed while the slot was empty
    /// (via [`Self::token`] or [`crate::NetworkAccess::tx_token`]) or while holding a
    /// displaced frame from confirming the newly queued frame.
    pub fn queue(&mut self, frame: CanFrame) {
        self.frame = Some(frame);
        self.token = self.token.next();
    }

    /// Clears any queued frame and advances the generation token even when empty.
    pub fn clear(&mut self) {
        self.frame = None;
        self.token = self.token.next();
    }

    /// Completes the pending transmission when `token` matches the active generation.
    ///
    /// A matching [`TxOutcome::Sent`] removes and returns the frame, advancing the
    /// generation. [`TxOutcome::Retry`] retains both the frame and the token.
    /// An empty slot or mismatched token returns `(TxCompletion::Stale, None)`
    /// without changing the slot.
    pub fn complete(
        &mut self,
        token: TxToken,
        outcome: TxOutcome,
    ) -> (TxCompletion, Option<CanFrame>) {
        if self.frame.is_none() || token != self.token {
            return (TxCompletion::Stale, None);
        }
        let sent = if outcome == TxOutcome::Sent {
            self.token = self.token.next();
            self.frame.take()
        } else {
            None
        };
        (TxCompletion::Applied, sent)
    }
}

/// Error returned when constructing a [`CanFrame`] with invalid parameters.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FrameError {
    /// The CAN identifier exceeds the 11-bit standard range (`0..=0x7FF`).
    InvalidId {
        /// Rejected raw CAN identifier.
        id: u16,
    },
    /// The payload exceeds the 8-byte classic CAN maximum length.
    DataTooLong {
        /// Rejected payload byte length.
        len: usize,
    },
}

impl From<InvalidCanId> for FrameError {
    fn from(err: InvalidCanId) -> Self {
        Self::InvalidId { id: err.raw() }
    }
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "CAN identifier 0x{id:03x} out of 11-bit range"),
            Self::DataTooLong { len } => {
                write!(f, "CAN frame payload length {len} exceeds 8 bytes")
            }
        }
    }
}

impl Error for FrameError {}

/// Standard 11-bit classic CAN data frame carrying up to 8 payload bytes (Volume 3, Ed. 1.16, §2-2).
///
/// # Examples
///
/// ```
/// use devicenet_core::{CanFrame, CanId, FrameError};
///
/// # fn main() -> Result<(), FrameError> {
/// let id = CanId::try_from(0x413)?;
/// let frame = CanFrame::new(id, &[0x01, 0x8E, 0x34, 0x12])?;
/// assert_eq!(frame.id(), id);
/// assert_eq!(frame.len(), 4);
/// assert_eq!(frame.data(), &[0x01, 0x8E, 0x34, 0x12]);
/// assert_eq!(
///     CanFrame::from_raw(0x800, &[]),
///     Err(FrameError::InvalidId { id: 0x800 })
/// );
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CanFrame {
    id: CanId,
    len: u8,
    bytes: [u8; MAX_DLC],
}

impl CanFrame {
    /// Constructs a classic CAN frame from a validated [`CanId`] and up to 8 payload bytes.
    ///
    /// # Errors
    ///
    /// Returns [`FrameError::DataTooLong`] if `data.len() > 8`.
    pub const fn new(id: CanId, data: &[u8]) -> Result<Self, FrameError> {
        if data.len() > MAX_DLC {
            return Err(FrameError::DataTooLong { len: data.len() });
        }
        Ok(Self::from_payload(id, data))
    }

    /// Constructs a classic CAN frame from a raw 11-bit CAN identifier and up to 8 payload bytes.
    ///
    /// # Errors
    ///
    /// Returns [`FrameError::InvalidId`] if `id > 0x7FF`, or
    /// [`FrameError::DataTooLong`] if `data.len() > 8`.
    pub const fn from_raw(id: u16, data: &[u8]) -> Result<Self, FrameError> {
        let Some(id) = CanId::new(id) else {
            return Err(FrameError::InvalidId { id });
        };
        Self::new(id, data)
    }

    /// Infallibly constructs a classic CAN frame from a validated [`CanId`] and a fixed-size array (`N <= 8`).
    ///
    /// A length above eight fails during constant evaluation. For a length
    /// known only at runtime, use [`Self::new`].
    ///
    /// ```compile_fail,E0080
    /// use devicenet_core::{CanFrame, CanId};
    /// const FRAME: CanFrame = CanFrame::from_array(CanId::MAX, [0; 9]);
    /// ```
    #[must_use]
    pub const fn from_array<const N: usize>(id: CanId, data: [u8; N]) -> Self {
        const {
            assert!(N <= MAX_DLC, "CAN frame payload array exceeds 8 bytes");
        }
        Self::from_payload(id, &data)
    }

    // Both public constructors validate the length before copying. Zero the
    // unused suffix so Eq and Hash agree for frames built by either path.
    const fn from_payload(id: CanId, data: &[u8]) -> Self {
        let mut bytes = [0u8; MAX_DLC];
        let (payload, _) = bytes.split_at_mut(data.len());
        payload.copy_from_slice(data);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the validated payload length is at most MAX_DLC (8)"
        )]
        let len = data.len() as u8;
        Self { id, len, bytes }
    }

    /// Internal infallible constructor from an already-filled 8-byte buffer and `len <= 8`.
    #[must_use]
    pub(crate) const fn from_buf(id: CanId, mut bytes: [u8; MAX_DLC], len: u8) -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "MAX_DLC (8) always fits in u8"
        )]
        let max = MAX_DLC as u8;
        let len = if len <= max { len } else { max };
        let mut i = len as usize;
        while i < MAX_DLC {
            #[expect(
                clippy::indexing_slicing,
                reason = "i starts at len <= MAX_DLC and loop bounds i < MAX_DLC"
            )]
            {
                bytes[i] = 0;
            }
            i += 1;
        }
        Self { id, len, bytes }
    }

    /// Returns the validated 11-bit standard [`CanId`].
    #[must_use]
    pub const fn id(&self) -> CanId {
        self.id
    }

    /// Returns the payload byte length (`0..=8`).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Returns `true` when the frame carries zero payload bytes.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the frame payload bytes (`0..=8` bytes).
    #[must_use]
    pub fn data(&self) -> &[u8] {
        self.bytes.get(..usize::from(self.len)).unwrap_or(&[])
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
/// deadlines returned by [`Self::next_deadline`] use that same clock.
///
/// Drivers copy a pending frame from [`Self::pending_tx`] into their transmit
/// mailbox, retain its [`TxToken`], feed the completion timestamp to
/// [`Self::on_time`], and report the result to [`Self::complete_tx`]. Stale
/// completions after a reset, bus-off, or prior completion return
/// [`TxCompletion::Stale`] and are ignored. See `DeviceNet` Vol. 3 Ed. 1.16
/// §2-3.3 for duplicate MAC check timing.
///
/// # Examples
///
/// An interrupt-driven adapter can copy the frame and token before releasing
/// its borrow of the node. A reset can invalidate that token while the
/// controller still has an outstanding completion.
///
/// ```
/// use devicenet_core::{CanFrame, MacId, NetworkAccess, Node, TxCompletion, TxOutcome, TxToken};
///
/// fn submit(node: &impl Node) -> Option<(TxToken, CanFrame)> {
///     let pending = node.pending_tx()?;
///     Some((pending.token, *pending.frame))
/// }
///
/// let mut node = NetworkAccess::new(MacId::MIN, Some((5, 123)));
/// let (token, _frame) = submit(&node).expect("first probe");
/// node.reset();
/// node.on_time(20);
/// assert_eq!(node.complete_tx(token, TxOutcome::Sent), TxCompletion::Stale);
/// let (current, _) = submit(&node).expect("replacement probe");
/// node.on_time(25);
/// assert_eq!(node.complete_tx(current, TxOutcome::Sent), TxCompletion::Applied);
/// assert_eq!(node.next_deadline(), Some(1_025));
/// ```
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
    #[must_use]
    fn next_deadline(&self) -> Option<u64>;

    /// Returns the active transmission token and pending CAN frame, if any.
    ///
    /// Polling leaves the frame queued. Avoid submitting it again while the
    /// hardware still owns a copy awaiting completion.
    #[must_use]
    fn pending_tx(&self) -> Option<PendingTx<'_>>;

    /// Completes a pending transmission only if `token` matches the current generation.
    ///
    /// Supply the completion timestamp to [`Self::on_time`] first. Report
    /// [`TxOutcome::Sent`] only after transmission on CAN is confirmed.
    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion;

    /// Convenience accessor returning only the next CAN frame queued for transmission.
    #[must_use]
    fn pending_frame(&self) -> Option<&CanFrame> {
        self.pending_tx().map(|tx| tx.frame)
    }

    /// Convenience wrapper completing the currently pending transmission without token verification.
    ///
    /// Prefer [`Self::complete_tx`] with the token returned by [`Self::pending_tx`] in drivers
    /// where asynchronous hardware completions can race with resets or bus-off recovery.
    fn tx_result(&mut self, outcome: TxOutcome) {
        if let Some(tx) = self.pending_tx() {
            let completion = self.complete_tx(tx.token, outcome);
            debug_assert!(
                completion.is_applied(),
                "token from pending_tx must be accepted by complete_tx"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fmt_to_buf;

    const _: () = {
        const fn assert_error_bounds<T: Error + Send + Sync + 'static>() {}
        assert_error_bounds::<InvalidMacId>();
        assert_error_bounds::<InvalidCanId>();
        assert_error_bounds::<InvalidBaudRate>();
        assert_error_bounds::<FrameError>();
        assert_error_bounds::<ReceiveBusy>();
    };

    #[test]
    fn address_can_id_baud_rate_and_frame_boundaries() {
        // DeviceNet Vol. 3 Ed. 1.16 §§1-4, 2-2, and 5-4.2.2.
        assert_eq!(MacId::MIN.get(), 0);
        assert_eq!(MacId::MAX.get(), 63);
        assert_eq!(MacId::OUT_OF_BOX.get(), 63);
        assert_eq!(MacId::new(0).unwrap().get(), 0);
        assert_eq!(MacId::new(63).unwrap().get(), 63);
        assert_eq!(MacId::new(64), None);
        assert_eq!(MacId::try_from(63).map(u8::from), Ok(63));
        assert_eq!(MacId::try_from(64), Err(InvalidMacId(64)));
        assert_eq!(InvalidMacId(64).raw(), 64);

        assert_eq!(CanId::new(0).unwrap().raw(), 0);
        assert_eq!(CanId::MAX.raw(), 0x7FF);
        assert_eq!(CanId::new(0x800), None);
        assert_eq!(CanId::try_from(0x800), Err(InvalidCanId(0x800)));
        assert_eq!(InvalidCanId(0x800).raw(), 0x800);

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

        let empty = CanFrame::from_raw(0, &[]).unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        assert_eq!(empty.data(), &[] as &[u8]);

        let frame = CanFrame::from_array(CanId::MAX, [0x55; 8]);
        assert_eq!(frame.id(), CanId::MAX);
        assert_eq!(frame.len(), 8);
        assert!(!frame.is_empty());
        assert_eq!(frame.data(), &[0x55; 8]);
        assert_eq!(
            CanFrame::from_raw(0x800, &[]),
            Err(FrameError::InvalidId { id: 0x800 })
        );
        assert_eq!(
            CanFrame::from_raw(0, &[0; 9]),
            Err(FrameError::DataTooLong { len: 9 })
        );

        let dirty = CanFrame::from_buf(
            CanId::new(0x413).unwrap(),
            [0x11, 0x22, 0x33, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE],
            3,
        );
        let clean = CanFrame::new(CanId::new(0x413).unwrap(), &[0x11, 0x22, 0x33]).unwrap();
        assert_eq!(dirty, clean);
        assert_eq!(dirty.data(), &[0x11, 0x22, 0x33]);
    }

    #[test]
    fn tx_slot_tracks_generations_and_rejects_stale_tokens() {
        let mut slot = TxSlot::new();
        assert!(!slot.is_occupied());
        let empty_token = slot.token();
        assert_eq!(
            slot.complete(empty_token, TxOutcome::Sent),
            (TxCompletion::Stale, None)
        );
        let f1 = CanFrame::from_array(CanId::new(0x413).unwrap(), [1, 2]);
        let f2 = CanFrame::from_array(CanId::new(0x413).unwrap(), [3, 4]);
        slot.queue(f1);
        let t1 = slot.pending().unwrap().token;
        assert_ne!(
            t1, empty_token,
            "queueing into an empty slot must advance the generation token"
        );
        assert_eq!(
            slot.complete(empty_token, TxOutcome::Sent),
            (TxCompletion::Stale, None),
            "token observed while empty must not confirm a subsequently queued frame"
        );
        assert_eq!(
            slot.complete(t1.next(), TxOutcome::Sent),
            (TxCompletion::Stale, None)
        );
        assert_eq!(
            slot.complete(t1, TxOutcome::Retry),
            (TxCompletion::Applied, None)
        );
        assert_eq!(slot.frame(), Some(&f1));
        slot.queue(f2);
        let t2 = slot.pending().unwrap().token;
        assert_ne!(t1, t2);
        assert_eq!(
            slot.complete(t1, TxOutcome::Sent),
            (TxCompletion::Stale, None)
        );
        assert_eq!(
            slot.complete(t2, TxOutcome::Sent),
            (TxCompletion::Applied, Some(f2))
        );
        assert!(!slot.is_occupied());
    }

    #[test]
    fn can_errors_implement_display_and_error() {
        let mut buf = [0u8; 64];
        for (err, expected) in [
            (
                FrameError::InvalidId { id: 0x800 },
                "CAN identifier 0x800 out of 11-bit range",
            ),
            (
                FrameError::DataTooLong { len: 9 },
                "CAN frame payload length 9 exceeds 8 bytes",
            ),
        ] {
            assert!(err.source().is_none());
            assert_eq!(fmt_to_buf(&mut buf, format_args!("{err}")), expected);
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
            fmt_to_buf(&mut buf, format_args!("{}", InvalidCanId(0x900))),
            "CAN identifier 0x900 out of 11-bit range"
        );
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{}", InvalidBaudRate(9))),
            "invalid baud rate code 9"
        );
    }
}
