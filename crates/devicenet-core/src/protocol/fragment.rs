//! `DeviceNet` Explicit and I/O fragmentation wire constants (Vol. 3 Ed. 1.16 §2-9).

/// Fragmentation indicator bit in Explicit message header byte 0.
pub const EXPLICIT_FRAG_BIT: u8 = 0x80;
/// Transaction ID (XID) bit in Explicit message header byte 0.
pub const EXPLICIT_XID_BIT: u8 = 0x40;
/// Header mask stripping the `FRAG` bit (keeping XID + 6-bit MAC ID).
pub const EXPLICIT_HEADER_MASK: u8 = 0x7F;
/// Header mask stripping the `XID` bit (keeping `FRAG` + 6-bit MAC ID).
pub const EXPLICIT_NO_XID_MASK: u8 = 0xBF;
/// 6-bit fragment sequence counter mask.
pub const COUNT_MASK: u8 = 0x3F;

/// Advances only the six count bits, including when passed a full control byte (§2-9.1).
pub(crate) const fn next_count(control: u8) -> u8 {
    control.wrapping_add(1) & COUNT_MASK
}

/// Bit shift for 2-bit fragment kind field (`control >> 6`).
pub const KIND_SHIFT: u8 = 6;

/// Unshifted fragment kind value for the first fragment (`0`).
pub const KIND_FIRST: u8 = 0;
/// Unshifted fragment kind value for a middle fragment (`1`).
pub const KIND_MIDDLE: u8 = 1;
/// Unshifted fragment kind value for the final fragment (`2`).
pub const KIND_LAST: u8 = 2;
/// Unshifted fragment kind value for an explicit fragment acknowledgment (`3`).
pub const KIND_ACK: u8 = 3;

/// Pre-shifted control bits (`0x00`) for the first fragment.
pub const KIND_FIRST_BITS: u8 = KIND_FIRST << KIND_SHIFT;
/// Pre-shifted control bits (`0x40`) for a middle fragment.
pub const KIND_MIDDLE_BITS: u8 = KIND_MIDDLE << KIND_SHIFT;
/// Pre-shifted control bits (`0x80`) for the final fragment.
pub const KIND_LAST_BITS: u8 = KIND_LAST << KIND_SHIFT;
/// Pre-shifted control bits (`0xC0`) for an explicit fragment acknowledgment.
pub const KIND_ACK_BITS: u8 = KIND_ACK << KIND_SHIFT;

/// Single-fragment I/O header marker (`0x3F`, Vol. 3 Table 2-9.2).
pub const IO_SINGLE_HEADER: u8 = 0x3F;
/// Maximum unfragmented explicit body length in bytes (including service byte).
pub const EXPLICIT_UNFRAG_MAX: usize = 7;
pub(crate) const EXPLICIT_FRAG_CHUNK_U16: u16 = 6;
/// Explicit multi-fragment payload bytes per CAN frame.
pub const EXPLICIT_FRAG_CHUNK: usize = EXPLICIT_FRAG_CHUNK_U16 as usize;
/// I/O multi-fragment payload bytes per CAN frame.
pub const IO_FRAG_CHUNK: usize = 7;

/// Fragment ACK status: fragment accepted (`0`).
pub const ACK_OK: u8 = 0;
/// Fragment ACK status: message exceeded reassembly buffer (`1`).
pub const ACK_TOO_MUCH_DATA: u8 = 1;
