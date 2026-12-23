//! Value types and S-Gas Calibration (`0x34`) slot helpers shared across S-series objects.

use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::str::FromStr;

use devicenet_core::objects::write_value;
use devicenet_core::{CipError, ObjectPath};

use crate::numeric::{canonical_real, decode_f32, encode_f32};
use crate::protocol::{EMFC_SENSOR_INSTANCES, GasCalSubclass, MFC_SENSOR_INSTANCES, attr, limits};

use super::decode_array;

/// Device profile shortcut for MFC (`1` sensor) vs EMFC (`3` sensors).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileKind {
    /// Mass Flow Controller profile (`0x1A`, CIP Vol. 1 §6-29) with `1` sensor instance.
    Mfc,
    /// Enhanced Mass Flow Controller profile (`0x27`, CIP Vol. 1 §6-39) with `3` sensor instances.
    Emfc,
}

impl ProfileKind {
    /// CIP Identity attribute 2 for this flow controller profile.
    ///
    /// The MFC and EMFC profiles have distinct device types even when a
    /// product enables the same optional classes on both.
    #[must_use]
    pub const fn device_type(self) -> u16 {
        match self {
            Self::Mfc => 0x1a,
            Self::Emfc => 0x27,
        }
    }

    /// Default capabilities for the corresponding controller in Tables 6-29.1 and 6-39.1.
    #[must_use]
    pub const fn default_capabilities(self) -> crate::DeviceCapabilities {
        match self {
            Self::Mfc => crate::DeviceCapabilities::mfc(),
            Self::Emfc => crate::DeviceCapabilities::emfc(),
        }
    }

    /// Whether the controller may expose Process Variable over the network
    /// (CIP Vol. 1 Ed. 3.37 Tables 6-29.13 and 6-39.14).
    #[must_use]
    pub const fn supports_process_variable(self) -> bool {
        matches!(self, Self::Emfc)
    }

    /// Returns the number of S-Analog Sensor (`0x31`) instances for this profile.
    #[must_use]
    pub const fn sensors(self) -> u16 {
        match self {
            Self::Mfc => MFC_SENSOR_INSTANCES,
            Self::Emfc => EMFC_SENSOR_INSTANCES,
        }
    }
}

impl fmt::Display for ProfileKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mfc => f.write_str("MFC"),
            Self::Emfc => f.write_str("EMFC"),
        }
    }
}

/// Fixed-capacity CIP `SHORT_STRING`. Rust and C callbacks use UTF-8
/// (up to 64 bytes). On the wire each character uses one ISO-8859-1
/// octet and the leading USINT counts characters (Vol. 1 §C-2.1.2).
#[derive(Clone)]
pub struct ShortText {
    len: u8,
    bytes: [u8; Self::MAX_LEN],
}

impl ShortText {
    /// Maximum UTF-8 byte length (`64`) stored in a [`ShortText`].
    pub const MAX_LEN: usize = 64;

    /// Creates an empty [`ShortText`], matching [`Default::default`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            len: 0,
            bytes: [0; Self::MAX_LEN],
        }
    }

    /// Creates a [`ShortText`] from a string slice, rejecting strings longer than `64` bytes.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if the UTF-8 string exceeds
    /// [`Self::MAX_LEN`] bytes or cannot be represented in ISO-8859-1.
    pub fn try_new(text: &str) -> Result<Self, CipError> {
        if text.len() > Self::MAX_LEN || text.chars().any(|ch| ch > '\u{ff}') {
            return Err(CipError::InvalidAttributeValue);
        }
        let raw = text.as_bytes();
        let Ok(len) = u8::try_from(raw.len()) else {
            return Err(CipError::InvalidAttributeValue);
        };
        let mut out = Self::new();
        let Some(dst) = out.bytes.get_mut(..raw.len()) else {
            return Err(CipError::InvalidAttributeValue);
        };
        dst.copy_from_slice(raw);
        out.len = len;
        Ok(out)
    }

    /// Returns the byte length of the stored text.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Returns `true` if the stored text is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the raw byte slice.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..usize::from(self.len)).unwrap_or(&[])
    }

    /// Returns the stored UTF-8 string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or("")
    }

    pub(super) fn from_latin1(bytes: &[u8]) -> Result<Self, CipError> {
        let mut text = Self::new();
        let mut remaining = text.bytes.as_mut_slice();
        for &octet in bytes {
            let mut buf = [0; 4];
            let utf8 = char::from(octet).encode_utf8(&mut buf);
            let (dest, rest) = remaining
                .split_at_mut_checked(utf8.len())
                .ok_or(CipError::InvalidAttributeValue)?;
            dest.copy_from_slice(utf8.as_bytes());
            remaining = rest;
        }
        text.len = u8::try_from(Self::MAX_LEN - remaining.len())
            .map_err(|_length| CipError::InvalidAttributeValue)?;
        Ok(text)
    }

    /// Encodes as a CIP `SHORT_STRING` using ISO-8859-1.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ReplyDataTooLarge`] if the count and characters do not fit.
    pub fn encode(&self, output: &mut [u8]) -> Result<usize, CipError> {
        let text = self.as_str();
        let count = text.chars().count();
        let dst = output
            .get_mut(..=count)
            .ok_or(CipError::ReplyDataTooLarge)?;
        let (head, rest) = dst.split_first_mut().ok_or(CipError::ReplyDataTooLarge)?;
        *head = u8::try_from(count).map_err(|_length| CipError::InvalidAttributeValue)?;
        for (byte, ch) in rest.iter_mut().zip(text.chars()) {
            *byte = u8::try_from(ch).map_err(|_not_latin1| CipError::InvalidAttributeValue)?;
        }
        Ok(1 + count)
    }
}

impl Default for ShortText {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for ShortText {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl Eq for ShortText {}

impl PartialOrd for ShortText {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ShortText {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_bytes().cmp(other.as_bytes())
    }
}

impl fmt::Debug for ShortText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ShortText").field(&self.as_str()).finish()
    }
}

impl Hash for ShortText {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl AsRef<[u8]> for ShortText {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl AsRef<str> for ShortText {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ShortText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl TryFrom<&str> for ShortText {
    type Error = CipError;

    fn try_from(text: &str) -> Result<Self, Self::Error> {
        Self::try_new(text)
    }
}

impl FromStr for ShortText {
    type Err = CipError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::try_new(s)
    }
}

/// CIP Vol. 1 §5A-35.3 `Exception_Detail_Alarm` / `Exception_Detail_Warning` payload.
///
/// Encodes as 3 counted byte blocks:
/// - MFC (`ProfileKind::Mfc`): `[2, c0, c1, 1, d0, 1, m0]` (`7` bytes)
/// - EMFC (`ProfileKind::Emfc`): `[2, c0, c1, 2, d0, d1, 1, m0]` (`8` bytes)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ExceptionDetail {
    /// Two-byte common exception bitmask (`[byte0, byte1]`, CIP Vol. 1 §5A-35.3.9 Table 5A-35.5).
    pub common: [u8; 2],
    /// Profile-specific device exception bitmask (`[byte0, byte1]`; MFC encodes `device[0]` only).
    pub device: [u8; 2],
    /// Single-byte manufacturer-specific exception bitmask.
    pub manufacturer: u8,
}

impl ExceptionDetail {
    /// Reserved bits in `common` bytes for EMFC (`Vol. 1 Table 6-39.10`): `[0] & 0xA0`, `[1] & 0x82`.
    pub const COMMON_RESERVED_MASK: [u8; 2] = [0xA0, 0x82];
    /// Reserved bits in `device` bytes for EMFC (`Vol. 1 Table 6-39.10`): `[0] & 0xC0`, `[1] & 0xC0`.
    pub const DEVICE_RESERVED_MASK: [u8; 2] = [0xC0, 0xC0];

    /// Builds an MFC exception detail record (`1` device exception byte).
    #[must_use]
    pub const fn mfc(common: [u8; 2], device: u8, manufacturer: u8) -> Self {
        Self {
            common,
            device: [device, 0],
            manufacturer,
        }
    }

    /// Builds an EMFC exception detail record (`2` device exception bytes).
    #[must_use]
    pub const fn emfc(common: [u8; 2], device: [u8; 2], manufacturer: u8) -> Self {
        Self {
            common,
            device,
            manufacturer,
        }
    }

    /// Builds an EMFC exception detail record with reserved bits cleared.
    #[must_use]
    pub const fn emfc_masked(common: [u8; 2], device: [u8; 2], manufacturer: u8) -> Self {
        Self {
            common: [
                common[0] & !Self::COMMON_RESERVED_MASK[0],
                common[1] & !Self::COMMON_RESERVED_MASK[1],
            ],
            device: [
                device[0] & !Self::DEVICE_RESERVED_MASK[0],
                device[1] & !Self::DEVICE_RESERVED_MASK[1],
            ],
            manufacturer,
        }
    }

    /// Returns `true` when all EMFC reserved exception bits in `common` and `device` are zero.
    #[must_use]
    pub const fn is_valid_emfc_bits(&self) -> bool {
        (self.common[0] & Self::COMMON_RESERVED_MASK[0]) == 0
            && (self.common[1] & Self::COMMON_RESERVED_MASK[1]) == 0
            && (self.device[0] & Self::DEVICE_RESERVED_MASK[0]) == 0
            && (self.device[1] & Self::DEVICE_RESERVED_MASK[1]) == 0
    }

    /// Encodes the exception detail structure for `profile` (`7` bytes MFC, `8` bytes EMFC).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ReplyDataTooLarge`] if `output` is shorter than the encoded record.
    pub fn encode(&self, profile: ProfileKind, output: &mut [u8]) -> Result<usize, CipError> {
        match profile {
            ProfileKind::Emfc => write_value(
                output,
                &[
                    2,
                    self.common[0],
                    self.common[1],
                    2,
                    self.device[0],
                    self.device[1],
                    1,
                    self.manufacturer,
                ],
            ),
            ProfileKind::Mfc => write_value(
                output,
                &[
                    2,
                    self.common[0],
                    self.common[1],
                    1,
                    self.device[0],
                    1,
                    self.manufacturer,
                ],
            ),
        }
    }
}

/// S-Gas Calibration (`0x34/<inst>/6`) `Full_Scale` value (`REAL` magnitude + `ENGUNIT`).
///
/// CIP Vol. 1 Ed. 3.37 §5A-39.2 Table 5A-39.2.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GasFullScale {
    /// Finite full-scale flow magnitude (`REAL`).
    pub amount: f32,
    /// CIP engineering unit code (`ENGUNIT`, e.g. `0x1401` SLM).
    pub units: u16,
}

impl GasFullScale {
    /// Constructs a [`GasFullScale`] with explicit `amount` and CIP `ENGUNIT` code,
    /// normalizing `-0.0` to `+0.0`.
    #[must_use]
    pub const fn new(amount: f32, units: u16) -> Self {
        Self {
            amount: canonical_real(amount),
            units,
        }
    }

    /// Constructs a [`GasFullScale`] using default flow units (`0x1401`, SLM),
    /// normalizing `-0.0` to `+0.0`.
    #[must_use]
    pub const fn slm(amount: f32) -> Self {
        Self::new(amount, limits::SLM)
    }

    /// Constructs a full scale in standard cubic centimeters per minute
    /// (`0x1400`, SCCM, CIP Vol. 1 §D-2.7) without rescaling `amount`.
    #[must_use]
    pub const fn sccm(amount: f32) -> Self {
        Self::new(amount, limits::SCCM)
    }

    /// Validates and constructs a [`GasFullScale`] with finite `amount` (normalizing `-0.0`
    /// to `+0.0`) and CIP `ENGUNIT` code.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `amount` is `NaN` or infinite.
    pub const fn try_new(amount: f32, units: u16) -> Result<Self, CipError> {
        if !amount.is_finite() {
            return Err(CipError::InvalidAttributeValue);
        }
        Ok(Self::new(amount, units))
    }

    /// Validates and constructs a [`GasFullScale`] using default flow units (`0x1401`, SLM),
    /// rejecting `NaN` and infinite values and normalizing `-0.0` to `+0.0`.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `amount` is `NaN` or infinite.
    pub const fn try_slm(amount: f32) -> Result<Self, CipError> {
        Self::try_new(amount, limits::SLM)
    }

    /// Constructs a validated full scale in standard cubic centimeters per minute (`0x1400`, SCCM),
    /// rejecting `NaN` and infinite values and normalizing `-0.0` to `+0.0`.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `amount` is `NaN` or infinite.
    pub const fn try_sccm(amount: f32) -> Result<Self, CipError> {
        Self::try_new(amount, limits::SCCM)
    }

    /// Encodes as 6 little-endian bytes (`[amount: f32 LE, units: u16 LE]`),
    /// normalizing `-0.0` to `+0.0`.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidAttributeValue`] if `self.amount` is non-finite.
    /// - Returns [`CipError::ReplyDataTooLarge`] if `output` is shorter than 6 bytes.
    pub fn encode(&self, output: &mut [u8]) -> Result<usize, CipError> {
        if !self.amount.is_finite() {
            return Err(CipError::InvalidAttributeValue);
        }
        let [a0, a1, a2, a3] = canonical_real(self.amount).to_le_bytes();
        let [u0, u1] = self.units.to_le_bytes();
        write_value(output, &[a0, a1, a2, a3, u0, u1])
    }

    pub(crate) fn decode(data: &[u8]) -> Result<Self, CipError> {
        let [a0, a1, a2, a3, u0, u1] = decode_array::<{ limits::GAS_FULL_SCALE_BYTES }>(data)?;
        let amount = decode_f32(&[a0, a1, a2, a3])?;
        let units = u16::from_le_bytes([u0, u1]);
        Ok(Self { amount, units })
    }
}

/// Fixed-capacity raw byte payload (up to `64` bytes) for [`StandardValue::Bytes`].
///
/// Guarantees `len <= MAX_LEN` by construction so slice access never panics.
#[derive(Clone)]
pub struct StandardBytes {
    len: u8,
    data: [u8; Self::MAX_LEN],
}

impl StandardBytes {
    /// Maximum byte payload capacity carried by [`StandardBytes`].
    pub const MAX_LEN: usize = 64;

    /// Creates an empty [`StandardBytes`], matching [`Default::default`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            len: 0,
            data: [0; Self::MAX_LEN],
        }
    }

    /// Creates a bounded [`StandardBytes`] from `slice`.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::TooMuchData`] if `slice.len() > Self::MAX_LEN`.
    pub fn try_new(slice: &[u8]) -> Result<Self, CipError> {
        let Ok(len) = u8::try_from(slice.len()) else {
            return Err(CipError::TooMuchData);
        };
        let mut data = [0u8; Self::MAX_LEN];
        let Some(dst) = data.get_mut(..slice.len()) else {
            return Err(CipError::TooMuchData);
        };
        dst.copy_from_slice(slice);
        Ok(Self { len, data })
    }

    /// Returns the number of stored bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Returns `true` if no bytes are stored.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the stored byte slice.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        self.data.get(..usize::from(self.len)).unwrap_or(&[])
    }
}

impl Default for StandardBytes {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for StandardBytes {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for StandardBytes {}

impl PartialOrd for StandardBytes {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for StandardBytes {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_slice().cmp(other.as_slice())
    }
}

impl fmt::Debug for StandardBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("StandardBytes")
            .field(&self.as_slice())
            .finish()
    }
}

impl Hash for StandardBytes {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state);
    }
}

impl AsRef<[u8]> for StandardBytes {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl TryFrom<&[u8]> for StandardBytes {
    type Error = CipError;

    fn try_from(slice: &[u8]) -> Result<Self, Self::Error> {
        Self::try_new(slice)
    }
}

/// Typed CIP attribute value exchanged with [`crate::SemiconductorDevice::read_standard`] and
/// [`crate::SemiconductorDevice::write_standard`].
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum StandardValue {
    /// CIP `BOOL` (`1` byte: `0x00` = `false`, `0x01` = `true`).
    Bool(bool),
    /// CIP `USINT` / `BYTE` (unsigned 8-bit integer, `1` byte).
    Usint(u8),
    /// CIP `UINT` / `ENGUNIT` (unsigned 16-bit little-endian integer, `2` bytes).
    Uint(u16),
    /// CIP `UDINT` (unsigned 32-bit little-endian integer, `4` bytes).
    Udint(u32),
    /// CIP `INT` (signed 16-bit little-endian integer, `2` bytes).
    Int(i16),
    /// CIP `DINT` (signed 32-bit little-endian integer, `4` bytes).
    Dint(i32),
    /// CIP `REAL` (finite IEEE-754 single-precision little-endian float, `4` bytes).
    Real(f32),
    /// CIP `SHORT_STRING` (one length octet followed by ISO-8859-1 characters).
    ShortString(ShortText),
    /// S-Device Supervisor `Exception_Detail_Alarm` / `Exception_Detail_Warning` (`7` or `8` bytes).
    ExceptionDetail(ExceptionDetail),
    /// S-Gas Calibration `Full_Scale` (`6` bytes: `REAL` magnitude + `ENGUNIT` code).
    GasFullScale(GasFullScale),
    /// Pre-encoded raw CIP byte sequence (up to [`StandardBytes::MAX_LEN`] bytes).
    Bytes(StandardBytes),
}

impl StandardValue {
    /// Maximum byte payload capacity carried by [`StandardValue::Bytes`].
    pub const MAX_BYTES: usize = StandardBytes::MAX_LEN;

    /// Constructs a raw `Bytes` payload (up to `64` bytes).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::TooMuchData`] if `slice.len() > Self::MAX_BYTES`.
    pub fn bytes(slice: &[u8]) -> Result<Self, CipError> {
        Ok(Self::Bytes(StandardBytes::try_new(slice)?))
    }

    /// Returns the bounded byte slice when `self` is [`StandardValue::Bytes`].
    #[must_use]
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(bytes) => Some(bytes.as_slice()),
            _ => None,
        }
    }

    /// Encodes the value in CIP little-endian wire format.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::ReplyDataTooLarge`] if `output` is too small.
    /// - Returns [`CipError::InvalidAttributeValue`] if a `REAL` or [`GasFullScale`] amount is non-finite.
    pub fn encode(&self, profile: ProfileKind, output: &mut [u8]) -> Result<usize, CipError> {
        match self {
            Self::Bool(v) => write_value(output, &[u8::from(*v)]),
            Self::Usint(v) => write_value(output, &[*v]),
            Self::Uint(v) => write_value(output, &v.to_le_bytes()),
            Self::Udint(v) => write_value(output, &v.to_le_bytes()),
            Self::Int(v) => write_value(output, &v.to_le_bytes()),
            Self::Dint(v) => write_value(output, &v.to_le_bytes()),
            Self::Real(v) => encode_f32(*v, output),
            Self::ShortString(text) => text.encode(output),
            Self::ExceptionDetail(detail) => detail.encode(profile, output),
            Self::GasFullScale(fs) => fs.encode(output),
            Self::Bytes(bytes) => write_value(output, bytes.as_slice()),
        }
    }
}

/// Summary entry enumerated for S-Gas Calibration (`0x34/0`) `Get_All_Instances` (`0x4B`).
///
/// CIP Vol. 1 Ed. 3.37 §5A-39.5 Table 5A-39.5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GasCalibrationEntry {
    /// 1-based S-Gas Calibration (`0x34`) instance ID.
    pub instance: u16,
    /// Attribute `3` (`Gas_Standard_Number`, `UINT`): SEMI E52 standard gas code.
    pub gas_standard_number: u16,
    /// Attribute `4` (`Valid_Sensor_Instance`, `UINT`): S-Analog Sensor (`0x31`) instance bound to this slot.
    pub valid_sensor_instance: u16,
}

impl GasCalibrationEntry {
    pub(super) fn append(
        self,
        entries: &mut [u8],
        count: u16,
        max_id: &mut u16,
    ) -> Result<(), CipError> {
        let offset = usize::from(count)
            .checked_mul(limits::GAS_LIST_ENTRY_BYTES)
            .ok_or(CipError::ReplyDataTooLarge)?;
        let (prefix, tail) = entries
            .split_at_mut_checked(offset)
            .ok_or(CipError::ReplyDataTooLarge)?;
        // Ordered sparse tables need one pass. Reuse the encoded prefix
        // to check out-of-order IDs without allocating a separate bitmap.
        if self.instance == 0
            || (self.instance <= *max_id
                && prefix
                    .as_chunks::<{ limits::GAS_LIST_ENTRY_BYTES }>()
                    .0
                    .iter()
                    .any(|row| row.first_chunk::<2>() == Some(&self.instance.to_le_bytes())))
        {
            return Err(CipError::InvalidAttributeValue);
        }
        *tail
            .first_chunk_mut::<{ limits::GAS_LIST_ENTRY_BYTES }>()
            .ok_or(CipError::ReplyDataTooLarge)? = self.to_le_bytes();
        *max_id = (*max_id).max(self.instance);
        Ok(())
    }

    pub(super) const fn to_le_bytes(self) -> [u8; limits::GAS_LIST_ENTRY_BYTES] {
        let [i0, i1] = self.instance.to_le_bytes();
        let [g0, g1] = self.gas_standard_number.to_le_bytes();
        let [s0, s1] = self.valid_sensor_instance.to_le_bytes();
        [i0, i1, g0, g1, s0, s1]
    }
}

/// Zero-heap S-Gas Calibration (`0x34`) instance record for multi-instance devices.
///
/// Store entries with distinct, nonzero IDs. IDs can be sparse. The same
/// records can back [`visit_gas_slots`], [`read_gas_slot_attribute`] and
/// [`write_gas_slot_attribute`].
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), devicenet_core::CipError> {
/// use cip_semiconductor_objects::{GasCalibrationSlot, encode_gas_calibration_list};
///
/// let slots = [GasCalibrationSlot::new(2, 13, 1), GasCalibrationSlot::new(9, 4, 1)];
/// let mut bytes = [0; 14];
/// let n = encode_gas_calibration_list(&slots, &mut bytes)?;
/// assert_eq!(n, 14);
/// assert_eq!(bytes, [2, 0, 2, 0, 13, 0, 1, 0, 9, 0, 4, 0, 1, 0]);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct GasCalibrationSlot {
    /// 1-based S-Gas Calibration (`0x34`) instance ID.
    pub instance: u16,
    /// Attribute `3` (`Gas_Standard_Number`, `UINT`): SEMI E52 standard gas code.
    pub gas_standard_number: u16,
    /// Attribute `4` (`Valid_Sensor_Instance`, `UINT`): S-Analog Sensor (`0x31`) instance bound to this slot.
    pub valid_sensor_instance: u16,
    /// Attribute `5` (`Gas_Symbol`, `SHORT_STRING`): chemical formula or gas symbol (e.g. `"N2"`).
    pub gas_symbol: ShortText,
    /// Optional Attribute `6` (`Full_Scale`, `REAL` + `ENGUNIT`).
    pub full_scale: Option<GasFullScale>,
    /// Optional Attribute `7` (`Additional_Scaler`, `REAL`): user-writable gas scaling factor.
    pub additional_scaler: Option<f32>,
    /// Optional Attribute `8` (`Calibration_Date`, `UINT`): read-only factory calibration date code.
    pub calibration_date: Option<u16>,
    /// Optional Attribute `9` (`Calibration_Gas_Number`, `UINT`): read-only surrogate calibration gas ID.
    pub calibration_gas_number: Option<u16>,
    /// Optional Attribute `10` (`Gas_Correction_Factor`, `REAL`): read-only relative gas conversion factor.
    pub gas_correction_factor: Option<f32>,
    /// Optional Attribute `95` (`Calibration_Pressure`, `REAL`): reference pressure (`StdTp` subclass).
    pub calibration_pressure: Option<f32>,
    /// Optional Attribute `96` (`Calibration_Temperature`, `REAL`): reference temperature (`StdTp` subclass).
    pub calibration_temperature: Option<f32>,
}

impl GasCalibrationSlot {
    /// Creates a baseline calibration slot with mandatory attributes `3` and `4`.
    #[must_use]
    pub const fn new(instance: u16, gas_standard_number: u16, valid_sensor_instance: u16) -> Self {
        Self {
            instance,
            gas_standard_number,
            valid_sensor_instance,
            gas_symbol: ShortText::new(),
            full_scale: None,
            additional_scaler: None,
            calibration_date: None,
            calibration_gas_number: None,
            gas_correction_factor: None,
            calibration_pressure: None,
            calibration_temperature: None,
        }
    }

    /// Attaches a gas symbol (`Attr 5`).
    #[must_use]
    pub const fn with_symbol(mut self, gas_symbol: ShortText) -> Self {
        self.gas_symbol = gas_symbol;
        self
    }

    /// Attaches a full-scale magnitude and engineering unit (`Attr 6`).
    #[must_use]
    pub const fn with_full_scale(mut self, full_scale: GasFullScale) -> Self {
        self.full_scale = Some(full_scale);
        self
    }

    /// Extracts the compact [`GasCalibrationEntry`] summary used by `Get_All_Instances` (`0x4B`).
    #[must_use]
    pub const fn entry(&self) -> GasCalibrationEntry {
        GasCalibrationEntry {
            instance: self.instance,
            gas_standard_number: self.gas_standard_number,
            valid_sensor_instance: self.valid_sensor_instance,
        }
    }
}

/// Visits every [`GasCalibrationSlot`] in `slots` for [`crate::SemiconductorDevice::visit_gas_calibrations`].
///
/// # Errors
///
/// Currently infallible; returns `Ok(true)` so implementations can forward directly from
/// [`crate::SemiconductorDevice::visit_gas_calibrations`].
pub fn visit_gas_slots(
    slots: &[GasCalibrationSlot],
    visit: &mut dyn FnMut(GasCalibrationEntry),
) -> Result<bool, CipError> {
    for slot in slots {
        visit(slot.entry());
    }
    Ok(true)
}

/// Encodes `0x34/0/0x4B` (`Get_All_Instances`) as `[count: u16 LE] + N * [inst: u16, gas_std: u16, valid_sensor: u16]`.
///
/// # Errors
///
/// - Returns [`CipError::TooMuchData`] if `slots.len()` exceeds `u16::MAX`.
/// - Returns [`CipError::InvalidAttributeValue`] for zero or duplicate instance IDs.
/// - Returns [`CipError::ReplyDataTooLarge`] if `output` cannot hold `2 + slots.len() * 6` bytes.
pub fn encode_gas_calibration_list(
    slots: &[GasCalibrationSlot],
    output: &mut [u8],
) -> Result<usize, CipError> {
    let Ok(count) = u16::try_from(slots.len()) else {
        return Err(CipError::TooMuchData);
    };
    let payload_bytes = slots
        .len()
        .checked_mul(limits::GAS_LIST_ENTRY_BYTES)
        .ok_or(CipError::ReplyDataTooLarge)?;
    let total = 2usize
        .checked_add(payload_bytes)
        .ok_or(CipError::ReplyDataTooLarge)?;
    let dst = output.get_mut(..total).ok_or(CipError::ReplyDataTooLarge)?;
    let (head, entries) = dst
        .split_at_mut_checked(2)
        .ok_or(CipError::ReplyDataTooLarge)?;
    let mut max_id = 0;
    for (index, slot) in (0..count).zip(slots) {
        slot.entry().append(entries, index, &mut max_id)?;
    }
    head.copy_from_slice(&count.to_le_bytes());
    Ok(total)
}

/// Reads an S-Gas Calibration (`0x34`) instance attribute from a slice of [`GasCalibrationSlot`].
///
/// # Errors
///
/// - Returns [`CipError::ObjectDoesNotExist`] if `path.instance` is not present in `slots`.
/// - Returns [`CipError::AttributeNotSupported`] if the attribute is optional and unset, or unknown.
/// - Returns [`CipError::InvalidAttributeValue`] if `full_scale.amount` is non-finite.
pub fn read_gas_slot_attribute(
    slots: &[GasCalibrationSlot],
    path: ObjectPath,
) -> Result<StandardValue, CipError> {
    let slot = slots
        .iter()
        .find(|slot| slot.instance == path.instance)
        .ok_or(CipError::ObjectDoesNotExist)?;
    match path.attribute {
        Some(attr::gas_calibration::GAS_STD_NUMBER) => {
            Ok(StandardValue::Uint(slot.gas_standard_number))
        }
        Some(attr::gas_calibration::VALID_SENSOR_INSTANCE) => {
            Ok(StandardValue::Uint(slot.valid_sensor_instance))
        }
        Some(attr::gas_calibration::GAS_SYMBOL) => {
            Ok(StandardValue::ShortString(slot.gas_symbol.clone()))
        }
        Some(attr::gas_calibration::FULL_SCALE) => {
            let fs = slot.full_scale.ok_or(CipError::AttributeNotSupported)?;
            Ok(StandardValue::GasFullScale(GasFullScale::try_new(
                fs.amount, fs.units,
            )?))
        }
        Some(attr::gas_calibration::ADDITIONAL_SCALER) => {
            let v = slot
                .additional_scaler
                .ok_or(CipError::AttributeNotSupported)?;
            if !v.is_finite() {
                return Err(CipError::InvalidAttributeValue);
            }
            Ok(StandardValue::Real(canonical_real(v)))
        }
        Some(attr::gas_calibration::CALIBRATION_DATE) => slot
            .calibration_date
            .map(StandardValue::Uint)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::CALIBRATION_GAS_NUMBER) => slot
            .calibration_gas_number
            .map(StandardValue::Uint)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::GAS_CORRECTION_FACTOR) => {
            let v = slot
                .gas_correction_factor
                .ok_or(CipError::AttributeNotSupported)?;
            if !v.is_finite() {
                return Err(CipError::InvalidAttributeValue);
            }
            Ok(StandardValue::Real(canonical_real(v)))
        }
        Some(attr::gas_calibration::CALIBRATION_PRESSURE) => {
            let v = slot
                .calibration_pressure
                .ok_or(CipError::AttributeNotSupported)?;
            if !v.is_finite() {
                return Err(CipError::InvalidAttributeValue);
            }
            Ok(StandardValue::Real(canonical_real(v)))
        }
        Some(attr::gas_calibration::CALIBRATION_TEMPERATURE) => {
            let v = slot
                .calibration_temperature
                .ok_or(CipError::AttributeNotSupported)?;
            if !v.is_finite() {
                return Err(CipError::InvalidAttributeValue);
            }
            Ok(StandardValue::Real(canonical_real(v)))
        }
        Some(attr::gas_calibration::SUBCLASS) => {
            Ok(StandardValue::Uint(GasCalSubclass::StdTp.as_u16()))
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Writes a settable S-Gas Calibration (`0x34`) instance attribute into `slots`.
///
/// # Errors
///
/// - Returns [`CipError::ObjectDoesNotExist`] if `path.instance` is not present in `slots`.
/// - Returns [`CipError::AttributeNotSettable`] for read-only attributes.
/// - Returns [`CipError::InvalidAttributeValue`] for mismatched types or non-finite floats.
/// - Returns [`CipError::AttributeNotSupported`] for unknown or absent optional attributes.
pub fn write_gas_slot_attribute(
    slots: &mut [GasCalibrationSlot],
    path: ObjectPath,
    value: StandardValue,
) -> Result<(), CipError> {
    let slot = slots
        .iter_mut()
        .find(|slot| slot.instance == path.instance)
        .ok_or(CipError::ObjectDoesNotExist)?;
    match (path.attribute, value) {
        (
            Some(
                attr::gas_calibration::GAS_STD_NUMBER
                | attr::gas_calibration::VALID_SENSOR_INSTANCE
                | attr::gas_calibration::SUBCLASS,
            ),
            _,
        ) => Err(CipError::AttributeNotSettable),
        (
            Some(
                attr @ (attr::gas_calibration::CALIBRATION_DATE
                | attr::gas_calibration::CALIBRATION_GAS_NUMBER
                | attr::gas_calibration::GAS_CORRECTION_FACTOR
                | attr::gas_calibration::CALIBRATION_PRESSURE
                | attr::gas_calibration::CALIBRATION_TEMPERATURE),
            ),
            _,
        ) => {
            let present = match attr {
                attr::gas_calibration::CALIBRATION_DATE => slot.calibration_date.is_some(),
                attr::gas_calibration::CALIBRATION_GAS_NUMBER => {
                    slot.calibration_gas_number.is_some()
                }
                attr::gas_calibration::GAS_CORRECTION_FACTOR => {
                    slot.gas_correction_factor.is_some()
                }
                attr::gas_calibration::CALIBRATION_PRESSURE => slot.calibration_pressure.is_some(),
                attr::gas_calibration::CALIBRATION_TEMPERATURE => {
                    slot.calibration_temperature.is_some()
                }
                _ => false,
            };
            if present {
                Err(CipError::AttributeNotSettable)
            } else {
                Err(CipError::AttributeNotSupported)
            }
        }
        (Some(attr::gas_calibration::GAS_SYMBOL), StandardValue::ShortString(text)) => {
            slot.gas_symbol = text;
            Ok(())
        }
        (Some(attr::gas_calibration::FULL_SCALE), StandardValue::GasFullScale(fs)) => {
            slot.full_scale = Some(GasFullScale::try_new(fs.amount, fs.units)?);
            Ok(())
        }
        (Some(attr::gas_calibration::ADDITIONAL_SCALER), StandardValue::Real(scaler)) => {
            if !scaler.is_finite() {
                return Err(CipError::InvalidAttributeValue);
            }
            slot.additional_scaler = Some(canonical_real(scaler));
            Ok(())
        }
        (
            Some(
                attr::gas_calibration::GAS_SYMBOL
                | attr::gas_calibration::FULL_SCALE
                | attr::gas_calibration::ADDITIONAL_SCALER,
            ),
            _,
        ) => Err(CipError::InvalidAttributeValue),
        _ => Err(CipError::AttributeNotSupported),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_gas_slot_attribute_distinguishes_absent_optional_ro_from_present_ro() {
        let mut slots = [GasCalibrationSlot::new(1, 13, 1)];
        slots[0].calibration_date = Some(2026);
        for absent_attr in [9u16, 10, 95, 96] {
            assert_eq!(
                write_gas_slot_attribute(
                    &mut slots,
                    ObjectPath::attribute(0x34, 1, absent_attr),
                    StandardValue::Uint(1),
                ),
                Err(CipError::AttributeNotSupported)
            );
        }
        assert_eq!(
            write_gas_slot_attribute(
                &mut slots,
                ObjectPath::attribute(0x34, 1, 8),
                StandardValue::Uint(2027),
            ),
            Err(CipError::AttributeNotSettable)
        );

        let fs = GasFullScale::new(500.0, 0x1401);
        write_gas_slot_attribute(
            &mut slots,
            ObjectPath::attribute(0x34, 1, 6),
            StandardValue::GasFullScale(fs),
        )
        .unwrap();
        assert_eq!(
            read_gas_slot_attribute(&slots, ObjectPath::attribute(0x34, 1, 6)),
            Ok(StandardValue::GasFullScale(fs))
        );
        assert_eq!(
            write_gas_slot_attribute(
                &mut slots,
                ObjectPath::attribute(0x34, 1, 6),
                StandardValue::GasFullScale(GasFullScale::sccm(f32::NAN)),
            ),
            Err(CipError::InvalidAttributeValue)
        );
    }

    #[test]
    fn standard_bytes_enforces_capacity_and_equality() {
        assert_eq!(
            StandardBytes::try_new(&[0u8; StandardBytes::MAX_LEN + 1]),
            Err(CipError::TooMuchData)
        );
        assert_eq!(
            StandardValue::bytes(&[0u8; StandardValue::MAX_BYTES + 1]),
            Err(CipError::TooMuchData)
        );
        let b1 = StandardBytes::try_new(&[1, 2, 3]).unwrap();
        let b2 = StandardBytes::try_from(&[1u8, 2, 3][..]).unwrap();
        let b3 = StandardBytes::try_new(&[1, 2, 4]).unwrap();
        assert_eq!(b1, b2);
        assert!(b1 < b3, "lexicographical ordering");
        assert_eq!(b1.len(), 3);
        assert!(!b1.is_empty(), "non-empty bytes");
        assert_eq!(b1.as_slice(), &[1, 2, 3]);
        assert!(StandardBytes::new().is_empty(), "default bytes empty");

        let val = StandardValue::Bytes(b1);
        assert_eq!(val.as_bytes(), Some(&[1u8, 2, 3][..]));
        let mut out = [0u8; 8];
        assert_eq!(val.encode(ProfileKind::Emfc, &mut out), Ok(3));
        assert_eq!(&out[..3], &[1, 2, 3]);

        let mut out = [0xAA; 8];
        assert_eq!(
            StandardValue::Real(f32::NAN).encode(ProfileKind::Emfc, &mut out),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(out, [0xAA; 8]);
    }

    #[test]
    fn short_text_ordering_and_accessors() {
        let empty = ShortText::new();
        assert!(empty.is_empty(), "new ShortText is empty");
        assert_eq!(empty.len(), 0);
        assert_eq!(empty.as_str(), "");

        let a = ShortText::try_from("ab").unwrap();
        let z = "z".parse::<ShortText>().unwrap();
        assert!(!a.is_empty(), "ab is non-empty");
        assert_eq!(a.len(), 2);
        assert_eq!(a.as_str(), "ab");
        assert_eq!(<ShortText as AsRef<[u8]>>::as_ref(&a), b"ab");
        assert_eq!(<ShortText as AsRef<str>>::as_ref(&a), "ab");
        assert!(a < z, "ab sorts before z lexicographically");
    }

    #[test]
    fn short_text_hash_matches_str_and_debug_is_concise() {
        struct RecordingHasher {
            buf: [u8; 128],
            len: usize,
        }

        impl RecordingHasher {
            const fn new() -> Self {
                Self {
                    buf: [0; 128],
                    len: 0,
                }
            }

            fn bytes(&self) -> &[u8] {
                &self.buf[..self.len]
            }
        }

        impl Hasher for RecordingHasher {
            fn finish(&self) -> u64 {
                0
            }

            fn write(&mut self, bytes: &[u8]) {
                let end = self.len + bytes.len();
                self.buf[self.len..end].copy_from_slice(bytes);
                self.len = end;
            }
        }

        struct StackFmt {
            buf: [u8; 128],
            len: usize,
        }

        impl StackFmt {
            const fn new() -> Self {
                Self {
                    buf: [0; 128],
                    len: 0,
                }
            }

            fn as_str(&self) -> &str {
                core::str::from_utf8(&self.buf[..self.len]).unwrap()
            }
        }

        impl fmt::Write for StackFmt {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                let bytes = s.as_bytes();
                let end = self.len + bytes.len();
                let Some(dst) = self.buf.get_mut(self.len..end) else {
                    return Err(fmt::Error);
                };
                dst.copy_from_slice(bytes);
                self.len = end;
                Ok(())
            }
        }

        for sample in ["", "N2", "EMFC-100"] {
            let text = ShortText::try_new(sample).unwrap();
            let mut text_hasher = RecordingHasher::new();
            let mut str_hasher = RecordingHasher::new();
            text.hash(&mut text_hasher);
            sample.hash(&mut str_hasher);
            assert_eq!(
                text_hasher.bytes(),
                str_hasher.bytes(),
                "ShortText hash bytes must match str::hash for {sample:?}"
            );
        }

        let text = ShortText::try_new("N2").unwrap();
        let mut text_out = StackFmt::new();
        fmt::write(&mut text_out, format_args!("{text:?}")).unwrap();
        assert_eq!(text_out.as_str(), "ShortText(\"N2\")");

        let bytes = StandardBytes::try_new(&[1, 2, 3]).unwrap();
        let mut bytes_out = StackFmt::new();
        fmt::write(&mut bytes_out, format_args!("{bytes:?}")).unwrap();
        assert_eq!(bytes_out.as_str(), "StandardBytes([1, 2, 3])");
    }

    #[test]
    fn gas_full_scale_try_constructors_reject_non_finite_and_normalize_negative_zero() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(
                GasFullScale::try_new(bad, 0x1401),
                Err(CipError::InvalidAttributeValue)
            );
            assert_eq!(
                GasFullScale::try_sccm(bad),
                Err(CipError::InvalidAttributeValue)
            );
            let mut out = [0xAA; 6];
            assert_eq!(
                GasFullScale {
                    amount: bad,
                    units: 0x1401
                }
                .encode(&mut out),
                Err(CipError::InvalidAttributeValue)
            );
            assert_eq!(out, [0xAA; 6]);
            let mut raw = [0u8; 6];
            raw[..4].copy_from_slice(&bad.to_le_bytes());
            raw[4..6].copy_from_slice(&0x1401u16.to_le_bytes());
            assert_eq!(
                GasFullScale::decode(&raw),
                Err(CipError::InvalidAttributeValue)
            );
        }

        let fs = GasFullScale::try_new(-0.0, 0x1401).unwrap();
        assert_eq!(fs.amount.to_bits(), 0.0f32.to_bits());
        let fs_zero_units = GasFullScale::try_new(0.0, 0).unwrap();
        assert_eq!(
            (fs_zero_units.amount.to_bits(), fs_zero_units.units),
            (0, 0)
        );
        let fs_slm = GasFullScale::try_slm(-0.0).unwrap();
        assert_eq!(fs_slm.amount.to_bits(), 0.0f32.to_bits());
        assert_eq!(fs_slm.units, limits::GAS_FULL_SCALE_DEFAULT_UNITS);
        let fs_sccm = GasFullScale::try_sccm(-0.0).unwrap();
        assert_eq!(fs_sccm.amount.to_bits(), 0.0f32.to_bits());
        assert_eq!(fs_sccm.units, 0x1400);

        let fs_raw = GasFullScale {
            amount: -0.0,
            units: 0x1401,
        };
        let mut out = [0u8; 6];
        assert_eq!(fs_raw.encode(&mut out), Ok(6));
        assert_eq!(&out[..4], &0.0f32.to_le_bytes());

        let mut neg_wire = [0u8; 6];
        neg_wire[..4].copy_from_slice(&(-0.0f32).to_le_bytes());
        neg_wire[4..6].copy_from_slice(&0x1401u16.to_le_bytes());
        let decoded = GasFullScale::decode(&neg_wire).unwrap();
        assert_eq!(decoded.amount.to_bits(), 0.0f32.to_bits());
    }
}
