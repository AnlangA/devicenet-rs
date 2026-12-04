//! CIP Semiconductor S-Series (`0x30..=0x34`) standard object routing, codecs, and helpers.
//!
//! Implements Class `0` attributes, S-Device Supervisor (`0x30`) state transitions and
//! exception detail encoding, S-Analog Sensor (`0x31`) calibration and gas-slot validation,
//! S-Analog Actuator (`0x32`) / Controller (`0x33`) guards, and S-Gas Calibration (`0x34`)
//! multi-instance helpers per CIP Vol. 1 Ed. 3.37 §5A-35..§5A-39.

use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::str::FromStr;

use devicenet_core::protocol::{attr as core_attr, service};
use devicenet_core::{CipError, ObjectPath, Request};

use crate::numeric::{DataType, decode_f32, decode_i16, encode_f32};
use crate::protocol::{
    EMFC_SENSOR_INSTANCES, MFC_SENSOR_INSTANCES, attr, class_id, limits, s_service,
};
use crate::{
    DeviceCapabilities, SemiconductorDevice, SensorCalibrationCommand, SensorCalibrationValue,
    unsupported_instance,
};

const CLASS_SUPERVISOR: u16 = class_id::SUPERVISOR;
const CLASS_SENSOR: u16 = class_id::SENSOR;
const CLASS_ACTUATOR: u16 = class_id::ACTUATOR;
const CLASS_CONTROLLER: u16 = class_id::CONTROLLER;
const CLASS_GAS_CALIBRATION: u16 = class_id::GAS_CALIBRATION;

const SERVICE_GET_ATTRIBUTE_SINGLE: u8 = service::GET_ATTRIBUTE_SINGLE;
const SERVICE_SET_ATTRIBUTE_SINGLE: u8 = service::SET_ATTRIBUTE_SINGLE;
const SERVICE_GAS_LIST: u8 = s_service::GAS_CAL_GET_ALL_INSTANCES;

const ATTR_CLASS_REVISION: u16 = core_attr::CLASS_REVISION;
const ATTR_MAX_INSTANCE: u16 = core_attr::CLASS_MAX_INSTANCE;
const ATTR_NUM_INSTANCES: u16 = core_attr::CLASS_NUM_INSTANCES;

const SUPERVISOR_CLASS_REVISION: u16 = attr::SUPERVISOR_CLASS_REVISION;
const DEFAULT_CLASS_REVISION: u16 = attr::DEFAULT_CLASS_REVISION;
const SINGLE_INSTANCE_COUNT: u16 = 1;

const ATTR_SUPERVISOR_DEVICE_STATUS: u16 = attr::supervisor::DEVICE_STATUS;
const ATTR_SUPERVISOR_EXCEPTION_STATUS: u16 = attr::supervisor::EXCEPTION_STATUS;
const ATTR_SUPERVISOR_EXCEPTION_DETAIL_ALARM: u16 = attr::supervisor::EXCEPTION_DETAIL_ALARM;
const ATTR_SUPERVISOR_EXCEPTION_DETAIL_WARNING: u16 = attr::supervisor::EXCEPTION_DETAIL_WARNING;
const ATTR_SUPERVISOR_ALARM_ENABLE: u16 = attr::supervisor::ALARM_ENABLE;
const ATTR_SUPERVISOR_WARNING_ENABLE: u16 = attr::supervisor::WARNING_ENABLE;

/// Device profile shortcut for MFC (`1` sensor) vs EMFC (`3` sensors).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileKind {
    /// Mass Flow Controller profile (`0x1A`, CIP Vol. 1 §6-29) with `1` sensor instance.
    Mfc,
    /// Enhanced Mass Flow Controller profile (`0x27`, CIP Vol. 1 §6-39) with `3` sensor instances.
    Emfc,
}

impl ProfileKind {
    /// Returns the number of S-Analog Sensor (`0x31`) instances for this profile.
    #[must_use]
    pub const fn sensors(self) -> u16 {
        match self {
            Self::Mfc => MFC_SENSOR_INSTANCES,
            Self::Emfc => EMFC_SENSOR_INSTANCES,
        }
    }
}

/// Fixed-capacity CIP `SHORT_STRING` payload (`1`-byte length + up to `64` UTF-8 bytes).
#[derive(Debug, Clone)]
pub struct ShortText {
    len: u8,
    bytes: [u8; Self::MAX_LEN],
}

impl ShortText {
    /// Maximum UTF-8 byte length (`64`) stored in a [`ShortText`].
    ///
    /// cbindgen:ignore
    pub const MAX_LEN: usize = 64;

    /// Empty `ShortText`.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            len: 0,
            bytes: [0; Self::MAX_LEN],
        }
    }

    /// Creates a `ShortText` from a string slice, rejecting strings longer than `64` bytes.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `text.len() > Self::MAX_LEN`.
    pub fn new(text: &str) -> Result<Self, CipError> {
        let raw = text.as_bytes();
        if raw.len() > Self::MAX_LEN {
            return Err(CipError::InvalidAttributeValue);
        }
        let len = u8::try_from(raw.len()).map_err(|_| CipError::InvalidAttributeValue)?;
        let mut out = Self::empty();
        out.len = len;
        out.bytes[..raw.len()].copy_from_slice(raw);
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
        &self.bytes[..usize::from(self.len)]
    }

    /// Returns the stored UTF-8 string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or("")
    }

    /// Encodes as a CIP `SHORT_STRING` (`[len, bytes...]`).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ReplyDataTooLarge`] if `output` cannot hold `1 + self.len()` bytes.
    pub fn encode(&self, output: &mut [u8]) -> Result<usize, CipError> {
        let total = 1 + usize::from(self.len);
        let dst = output.get_mut(..total).ok_or(CipError::ReplyDataTooLarge)?;
        if let Some((head, rest)) = dst.split_first_mut() {
            *head = self.len;
            rest.copy_from_slice(self.as_bytes());
        }
        Ok(total)
    }
}

impl Default for ShortText {
    fn default() -> Self {
        Self::empty()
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

impl Hash for ShortText {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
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
        Self::new(text)
    }
}

impl FromStr for ShortText {
    type Err = CipError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

/// CIP Vol. 1 §5A-35.3 `Exception_Detail_Alarm` / `Exception_Detail_Warning` payload.
///
/// Encodes as 3 counted byte blocks:
/// - MFC (`sensors == 1`): `[2, c0, c1, 1, d0, 1, m0]` (`7` bytes)
/// - EMFC (`sensors >= 3`): `[2, c0, c1, 2, d0, d1, 1, m0]` (`8` bytes)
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
    ///
    /// cbindgen:ignore
    pub const COMMON_RESERVED_MASK: [u8; 2] = [0xA0, 0x82];
    /// Reserved bits in `device` bytes for EMFC (`Vol. 1 Table 6-39.10`): `[0] & 0xC0`, `[1] & 0xC0`.
    ///
    /// cbindgen:ignore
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

    /// Encodes the exception detail structure for `sensors` (`1` -> 7 bytes, `>= 3` -> 8 bytes).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ReplyDataTooLarge`] if `output` is shorter than the encoded record.
    pub fn encode(&self, sensors: u16, output: &mut [u8]) -> Result<usize, CipError> {
        if sensors >= EMFC_SENSOR_INSTANCES {
            write_slice(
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
            )
        } else {
            write_slice(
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
            )
        }
    }
}

/// Fixed-capacity raw byte payload (up to `64` bytes) for [`StandardValue::Bytes`].
///
/// Guarantees `len <= MAX_LEN` by construction so slice access never panics.
#[derive(Debug, Clone)]
pub struct StandardBytes {
    len: u8,
    data: [u8; Self::MAX_LEN],
}

impl StandardBytes {
    /// Maximum byte payload capacity carried by [`StandardBytes`].
    ///
    /// cbindgen:ignore
    pub const MAX_LEN: usize = 64;

    /// Creates an empty [`StandardBytes`].
    #[must_use]
    pub const fn empty() -> Self {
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
    pub fn new(slice: &[u8]) -> Result<Self, CipError> {
        if slice.len() > Self::MAX_LEN {
            return Err(CipError::TooMuchData);
        }
        let len = u8::try_from(slice.len()).map_err(|_| CipError::TooMuchData)?;
        let mut data = [0u8; Self::MAX_LEN];
        data[..slice.len()].copy_from_slice(slice);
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
        &self.data[..usize::from(self.len)]
    }
}

impl Default for StandardBytes {
    fn default() -> Self {
        Self::empty()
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
        Self::new(slice)
    }
}

/// Typed CIP attribute value exchanged with [`SemiconductorDevice::read_standard`] and
/// [`SemiconductorDevice::write_standard`].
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
    /// CIP `SHORT_STRING` (`1`-byte length prefix + up to `64` UTF-8 bytes).
    ShortString(ShortText),
    /// S-Device Supervisor `Exception_Detail_Alarm` / `Exception_Detail_Warning` (`7` or `8` bytes).
    ExceptionDetail(ExceptionDetail),
    /// Pre-encoded raw CIP byte sequence (up to [`StandardBytes::MAX_LEN`] bytes).
    Bytes(StandardBytes),
}

impl StandardValue {
    /// Maximum byte payload capacity carried by [`StandardValue::Bytes`].
    ///
    /// cbindgen:ignore
    pub const MAX_BYTES: usize = StandardBytes::MAX_LEN;

    /// Constructs a raw `Bytes` payload (up to `64` bytes).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::TooMuchData`] if `slice.len() > Self::MAX_BYTES`.
    pub fn bytes(slice: &[u8]) -> Result<Self, CipError> {
        Ok(Self::Bytes(StandardBytes::new(slice)?))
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
    /// - Returns [`CipError::InvalidAttributeValue`] if a [`StandardValue::Real`] is non-finite.
    pub fn encode(&self, sensors: u16, output: &mut [u8]) -> Result<usize, CipError> {
        match self {
            Self::Bool(v) => write_slice(output, &[u8::from(*v)]),
            Self::Usint(v) => write_slice(output, &[*v]),
            Self::Uint(v) => write_slice(output, &v.to_le_bytes()),
            Self::Udint(v) => write_slice(output, &v.to_le_bytes()),
            Self::Int(v) => write_slice(output, &v.to_le_bytes()),
            Self::Dint(v) => write_slice(output, &v.to_le_bytes()),
            Self::Real(v) => encode_f32(*v, output),
            Self::ShortString(text) => text.encode(output),
            Self::ExceptionDetail(detail) => detail.encode(sensors, output),
            Self::Bytes(bytes) => write_slice(output, bytes.as_slice()),
        }
    }
}

/// Zero-heap S-Gas Calibration (`0x34`) instance record for multi-instance devices.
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
    /// Optional Attribute `6` (`Full_Scale`) scalar flow magnitude (`REAL`).
    pub full_scale_amount: Option<f32>,
    /// Attribute `6` (`Full_Scale`) CIP engineering unit code (`ENGUNIT`, default `0x1401` sccm).
    pub full_scale_units: u16,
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
            gas_symbol: ShortText::empty(),
            full_scale_amount: None,
            full_scale_units: limits::GAS_FULL_SCALE_DEFAULT_UNITS,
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
}

/// Encodes `0x34/0/0x4B` (`Get_All_Instances`) as `[count: u16 LE] + N * [inst: u16, gas_std: u16, valid_sensor: u16]`.
///
/// # Errors
///
/// - Returns [`CipError::TooMuchData`] if `slots.len()` exceeds `u16::MAX`.
/// - Returns [`CipError::ReplyDataTooLarge`] if `output` cannot hold `2 + slots.len() * 6` bytes.
pub fn encode_gas_calibration_list(
    slots: &[GasCalibrationSlot],
    output: &mut [u8],
) -> Result<usize, CipError> {
    let count = u16::try_from(slots.len()).map_err(|_| CipError::TooMuchData)?;
    let total = 2usize
        .checked_add(slots.len().saturating_mul(limits::GAS_LIST_ENTRY_BYTES))
        .ok_or(CipError::ReplyDataTooLarge)?;
    let dst = output.get_mut(..total).ok_or(CipError::ReplyDataTooLarge)?;
    let (head, entries) = dst.split_at_mut(2);
    head.copy_from_slice(&count.to_le_bytes());
    let (chunks, _) = entries.as_chunks_mut::<{ limits::GAS_LIST_ENTRY_BYTES }>();
    for (slot, chunk) in slots.iter().zip(chunks) {
        let [i0, i1] = slot.instance.to_le_bytes();
        let [g0, g1] = slot.gas_standard_number.to_le_bytes();
        let [s0, s1] = slot.valid_sensor_instance.to_le_bytes();
        *chunk = [i0, i1, g0, g1, s0, s1];
    }
    Ok(total)
}

/// Encodes `slots` into a bounded [`StandardValue::Bytes`] for `read_standard((0x34, 0, Some(0x4B)))`.
///
/// # Errors
///
/// Returns [`CipError::TooMuchData`] if the encoded list exceeds [`StandardValue::MAX_BYTES`].
pub fn gas_calibration_list_value(slots: &[GasCalibrationSlot]) -> Result<StandardValue, CipError> {
    let mut buf = [0u8; StandardValue::MAX_BYTES];
    let len = encode_gas_calibration_list(slots, &mut buf).map_err(|err| match err {
        CipError::ReplyDataTooLarge => CipError::TooMuchData,
        other => other,
    })?;
    StandardValue::bytes(&buf[..len])
}

/// Reads an S-Gas Calibration (`0x34`) instance attribute from a slice of [`GasCalibrationSlot`].
///
/// # Errors
///
/// - Returns [`CipError::ObjectDoesNotExist`] if `path.instance` is not present in `slots`.
/// - Returns [`CipError::AttributeNotSupported`] if the attribute is optional and unset, or unknown.
/// - Returns [`CipError::InvalidAttributeValue`] if `full_scale_amount` is non-finite.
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
            let amount = slot
                .full_scale_amount
                .ok_or(CipError::AttributeNotSupported)?;
            if !amount.is_finite() {
                return Err(CipError::InvalidAttributeValue);
            }
            let [a0, a1, a2, a3] = amount.to_le_bytes();
            let [u0, u1] = slot.full_scale_units.to_le_bytes();
            StandardValue::bytes(&[a0, a1, a2, a3, u0, u1])
        }
        Some(attr::gas_calibration::ADDITIONAL_SCALER) => slot
            .additional_scaler
            .map(StandardValue::Real)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::CALIBRATION_DATE) => slot
            .calibration_date
            .map(StandardValue::Uint)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::CALIBRATION_GAS_NUMBER) => slot
            .calibration_gas_number
            .map(StandardValue::Uint)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::GAS_CORRECTION_FACTOR) => slot
            .gas_correction_factor
            .map(StandardValue::Real)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::CALIBRATION_PRESSURE) => slot
            .calibration_pressure
            .map(StandardValue::Real)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::CALIBRATION_TEMPERATURE) => slot
            .calibration_temperature
            .map(StandardValue::Real)
            .ok_or(CipError::AttributeNotSupported),
        Some(attr::gas_calibration::SUBCLASS) => Ok(StandardValue::Uint(1)),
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
        (Some(attr::gas_calibration::FULL_SCALE), StandardValue::Bytes(bytes))
            if bytes.len() == limits::GAS_FULL_SCALE_BYTES =>
        {
            let slice = bytes.as_slice();
            let amount = decode_f32(&slice[..4])?;
            slot.full_scale_amount = Some(amount);
            slot.full_scale_units = u16::from_le_bytes([slice[4], slice[5]]);
            Ok(())
        }
        (Some(attr::gas_calibration::ADDITIONAL_SCALER), StandardValue::Real(scaler)) => {
            if !scaler.is_finite() {
                return Err(CipError::InvalidAttributeValue);
            }
            slot.additional_scaler = Some(scaler);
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

/// S-Device Supervisor (`0x30/1/11`) state machine states (CIP Vol. 1 §5A-35.2).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SupervisorState {
    /// Power-up or diagnostic self-test in progress (`1`).
    SelfTesting = 1,
    /// Ready and idle; accepts configuration, setpoint writes, and `Start` (`2`).
    #[default]
    Idle = 2,
    /// Recoverable self-test failure; outputs inhibited until `Recover` or `Reset` (`3`).
    SelfTestException = 3,
    /// Active closed-loop execution; accepts setpoint writes, `Stop`, and `Abort` (`4`).
    Executing = 4,
    /// Aborted state; outputs inhibited until `Recover` or `Reset` (`5`).
    Abort = 5,
    /// Unrecoverable critical fault; rejects operational services and output writes (`6`).
    CriticalFault = 6,
}

impl SupervisorState {
    /// Decodes a raw `USINT` supervisor state.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `value` is outside `1..=6`.
    pub const fn from_raw(value: u8) -> Result<Self, CipError> {
        match value {
            1 => Ok(Self::SelfTesting),
            2 => Ok(Self::Idle),
            3 => Ok(Self::SelfTestException),
            4 => Ok(Self::Executing),
            5 => Ok(Self::Abort),
            6 => Ok(Self::CriticalFault),
            _ => Err(CipError::InvalidAttributeValue),
        }
    }

    /// Returns `true` if explicit output writes (setpoint / override / actuator) are allowed.
    #[must_use]
    pub const fn allows_output_write(self) -> bool {
        matches!(self, Self::Idle | Self::Executing)
    }
}

impl TryFrom<u8> for SupervisorState {
    type Error = CipError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_raw(value)
    }
}

impl From<SupervisorState> for u8 {
    fn from(state: SupervisorState) -> Self {
        state as Self
    }
}

impl fmt::Display for SupervisorState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SelfTesting => "self-testing",
            Self::Idle => "idle",
            Self::SelfTestException => "self-test-exception",
            Self::Executing => "executing",
            Self::Abort => "abort",
            Self::CriticalFault => "critical-fault",
        })
    }
}

/// Explicit service commands targeting S-Device Supervisor (`0x30/1`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SupervisorCommand {
    /// `Reset` (`0x05`): reset supervisor state machine to power-up self-test or idle.
    Reset,
    /// `Start` (`0x06`): transition from [`SupervisorState::Idle`] to [`SupervisorState::Executing`].
    Start,
    /// `Stop` (`0x07`): transition from [`SupervisorState::Executing`] to [`SupervisorState::Idle`].
    Stop,
    /// `Abort` (`0x4B`): immediately abort execution and enter [`SupervisorState::Abort`].
    Abort,
    /// `Perform_Diagnostics` (`0x4E`): run standard (`0`) or vendor (`128..=255`) diagnostic test ID.
    PerformDiagnostics(u8),
    /// `Recover` (`0x4C`): recover from `Abort`, `SelfTesting`, or `SelfTestException` to `Idle`.
    Recover,
}

/// I/O lifecycle notifications delivered to [`SemiconductorDevice::supervisor_event`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SupervisorEvent {
    /// An explicit or predefined I/O connection was opened.
    IoOpened,
    /// Fresh cyclic/poll I/O output data arrived from the scanner.
    IoDataReceived,
    /// An active I/O connection closed or timed out.
    IoClosed,
}

/// Notifies the device that an I/O connection has opened.
pub fn notify_io_opened<D: SemiconductorDevice + ?Sized>(device: &mut D) {
    let _ = device.supervisor_event(SupervisorEvent::IoOpened);
}

/// Notifies the device that fresh I/O output data was received.
pub fn notify_io_data<D: SemiconductorDevice + ?Sized>(device: &mut D) {
    let _ = device.supervisor_event(SupervisorEvent::IoDataReceived);
}

/// Notifies the device that an I/O connection has closed.
pub fn notify_io_closed<D: SemiconductorDevice + ?Sized>(device: &mut D) {
    let _ = device.supervisor_event(SupervisorEvent::IoClosed);
}

/// Returns `true` if the path/service belongs to the S-series objects (`0x30..=0x34`)
/// enabled under `capabilities` and `sensors`.
#[must_use]
pub const fn standard_declares(
    path: ObjectPath,
    service: u8,
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> bool {
    let _ = service;
    match path.class {
        CLASS_SUPERVISOR | CLASS_CONTROLLER => path.instance <= 1,
        CLASS_SENSOR => path.instance <= sensors,
        CLASS_ACTUATOR => capabilities.supports_actuator() && path.instance <= 1,
        CLASS_GAS_CALIBRATION => capabilities.supports_gas_calibration(),
        _ => false,
    }
}

fn check_supervisor_output_writable<D: SemiconductorDevice + ?Sized>(
    device: &D,
    conflict: CipError,
) -> Result<(), CipError> {
    match device.supervisor_state() {
        Ok(state) if state.allows_output_write() => Ok(()),
        Ok(_) => Err(conflict),
        Err(CipError::ResourceUnavailable) => Ok(()),
        Err(err) => Err(err),
    }
}

/// Checks Supervisor state before permitting an explicit setpoint/override/actuator write.
///
/// Rejects `SelfTesting`, `SelfTestException`, `Abort`, and `CriticalFault` with
/// [`CipError::DeviceStateConflict`] (`0x10`). Allows `Idle`, `Executing`, or devices
/// that return [`CipError::ResourceUnavailable`] (not tracking supervisor state).
///
/// # Errors
///
/// Returns [`CipError::DeviceStateConflict`] when the supervisor is in a non-writable state,
/// or propagates any other error from [`SemiconductorDevice::supervisor_state`].
pub fn ensure_output_writable<D: SemiconductorDevice + ?Sized>(device: &D) -> Result<(), CipError> {
    check_supervisor_output_writable(device, CipError::DeviceStateConflict)
}

/// Checks Supervisor state before permitting S-Analog Actuator (`0x32/1/5..=6`) writes.
///
/// Rejects `SelfTesting`, `SelfTestException`, `Abort`, and `CriticalFault` with
/// [`CipError::ObjectStateConflict`] (`0x0C`) per CIP Vol. 1 §5A-37 & CIP PCTS §4.35.
pub(crate) fn ensure_actuator_writable<D: SemiconductorDevice + ?Sized>(
    device: &D,
) -> Result<(), CipError> {
    check_supervisor_output_writable(device, CipError::ObjectStateConflict)
}

/// Dispatches Class `0` attributes (`1`, `2`, `3`, `99`) and S-Gas Calibration Class
/// service `0x4B` (`Gas_List`), plus non-numeric instance services for `0x30..=0x34`.
///
/// Numeric attributes (`Data_Type` attr `3`, `Value`/`Setpoint` attr `6`, `Override` attr `5`
/// on `0x32`, and `Exception_Status` `0x30/1/12`) are handled by [`crate::NumericState`]
/// before delegating here.
///
/// # Errors
///
/// Returns a [`CipError`] if the object, instance, attribute, service, payload, or device state
/// is invalid, or if `output` cannot hold the encoded reply.
pub fn dispatch_standard<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    sensors: u16,
) -> Result<usize, CipError> {
    let capabilities = device.capabilities();
    if !class_supported(request.path.class, capabilities) {
        return Err(CipError::ObjectDoesNotExist);
    }

    if request.path.instance == 0 {
        return dispatch_class0(device, request, output, sensors);
    }

    match request.path.class {
        CLASS_SUPERVISOR => dispatch_supervisor(device, request, output, capabilities, sensors),
        CLASS_SENSOR => dispatch_sensor(device, request, output, capabilities, sensors),
        CLASS_ACTUATOR => dispatch_actuator(device, request, output),
        CLASS_CONTROLLER => dispatch_controller(device, request, output, sensors),
        CLASS_GAS_CALIBRATION => dispatch_gas_calibration(device, request, output, sensors),
        _ => Err(CipError::ObjectDoesNotExist),
    }
}

const fn class_supported(class: u16, capabilities: DeviceCapabilities) -> bool {
    match class {
        CLASS_SUPERVISOR | CLASS_SENSOR | CLASS_CONTROLLER => true,
        CLASS_ACTUATOR => capabilities.supports_actuator(),
        CLASS_GAS_CALIBRATION => capabilities.supports_gas_calibration(),
        _ => false,
    }
}

pub(crate) const fn attr_path(class: u16, instance: u16, attribute: u16) -> ObjectPath {
    ObjectPath {
        class,
        instance,
        attribute: Some(attribute),
    }
}

fn dispatch_class0<D: SemiconductorDevice + ?Sized>(
    device: &D,
    request: Request<'_>,
    output: &mut [u8],
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.class == CLASS_GAS_CALIBRATION && request.service == SERVICE_GAS_LIST {
        if !request.data.is_empty() {
            return Err(CipError::TooMuchData);
        }
        return match device.read_standard(attr_path(
            CLASS_GAS_CALIBRATION,
            0,
            u16::from(SERVICE_GAS_LIST),
        )) {
            Ok(value) => value.encode(sensors, output),
            Err(CipError::AttributeNotSupported) => write_slice(output, &0u16.to_le_bytes()),
            Err(err) => Err(err),
        };
    }

    match request.service {
        SERVICE_GET_ATTRIBUTE_SINGLE => {
            if !request.data.is_empty() {
                return Err(CipError::TooMuchData);
            }
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            let value = match (request.path.class, attr) {
                (CLASS_SUPERVISOR, ATTR_CLASS_REVISION) => {
                    StandardValue::Uint(SUPERVISOR_CLASS_REVISION)
                }
                (CLASS_SENSOR..=CLASS_GAS_CALIBRATION, ATTR_CLASS_REVISION) => {
                    StandardValue::Uint(DEFAULT_CLASS_REVISION)
                }
                (CLASS_SENSOR, ATTR_MAX_INSTANCE | ATTR_NUM_INSTANCES) => {
                    StandardValue::Uint(sensors)
                }
                (CLASS_GAS_CALIBRATION, ATTR_MAX_INSTANCE | ATTR_NUM_INSTANCES) => {
                    match device.read_standard(request.path) {
                        Ok(val) => val,
                        Err(CipError::AttributeNotSupported | CipError::ObjectDoesNotExist) => {
                            let stats = gas_list_stats(device);
                            match (attr, stats) {
                                (ATTR_MAX_INSTANCE, Some((max_inst, _))) => {
                                    StandardValue::Uint(max_inst)
                                }
                                (ATTR_NUM_INSTANCES, Some((_, count))) => {
                                    StandardValue::Uint(count)
                                }
                                _ => StandardValue::Uint(SINGLE_INSTANCE_COUNT),
                            }
                        }
                        Err(err) => return Err(err),
                    }
                }
                (
                    CLASS_SUPERVISOR | CLASS_ACTUATOR | CLASS_CONTROLLER,
                    ATTR_MAX_INSTANCE | ATTR_NUM_INSTANCES,
                ) => StandardValue::Uint(SINGLE_INSTANCE_COUNT),
                // Class Attribute 99 (Subclass) is optional and must not be fabricated unless
                // explicitly backed by `device.read_standard` (CIP Vol. 1 §5A-35..39 / CIP PCTS §4.33..4.37).
                // `0x34/0/0x4B` is reserved inside `read_standard` for service `0x4B` (`Gas_List`);
                // Class Attribute `75` (`0x4B`) is undefined per CIP Vol. 1 §5A-39 & CIP PCTS §4.37.
                (CLASS_GAS_CALIBRATION, a) if a == u16::from(SERVICE_GAS_LIST) => {
                    return Err(CipError::AttributeNotSupported);
                }
                _ => match device.read_standard(request.path) {
                    Ok(val) => val,
                    Err(CipError::ObjectDoesNotExist) => {
                        return Err(CipError::AttributeNotSupported);
                    }
                    Err(err) => return Err(err),
                },
            };
            value.encode(sensors, output)
        }
        // CIP PCTS §4.0.1 / §4.33..4.37: Class 0 SET and other services return ServiceNotSupported.
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn validate_supervisor_transition<D: SemiconductorDevice + ?Sized>(
    device: &D,
    command: SupervisorCommand,
) -> Result<(), CipError> {
    let state = match device.supervisor_state() {
        Ok(s) => s,
        Err(CipError::ResourceUnavailable) => return Ok(()),
        Err(err) => return Err(err),
    };
    match command {
        SupervisorCommand::Start => match state {
            SupervisorState::Executing => Err(CipError::AlreadyInRequestedMode),
            SupervisorState::SelfTesting
            | SupervisorState::SelfTestException
            | SupervisorState::Abort
            | SupervisorState::CriticalFault => Err(CipError::ObjectStateConflict),
            SupervisorState::Idle => Ok(()),
        },
        SupervisorCommand::Stop => match state {
            SupervisorState::Idle => Err(CipError::AlreadyInRequestedMode),
            SupervisorState::SelfTesting
            | SupervisorState::SelfTestException
            | SupervisorState::Abort
            | SupervisorState::CriticalFault => Err(CipError::ObjectStateConflict),
            SupervisorState::Executing => Ok(()),
        },
        SupervisorCommand::Abort => match state {
            SupervisorState::Abort => Err(CipError::AlreadyInRequestedMode),
            SupervisorState::SelfTestException | SupervisorState::CriticalFault => {
                Err(CipError::ObjectStateConflict)
            }
            SupervisorState::SelfTesting | SupervisorState::Idle | SupervisorState::Executing => {
                Ok(())
            }
        },
        SupervisorCommand::Recover => match state {
            SupervisorState::Idle | SupervisorState::Executing | SupervisorState::CriticalFault => {
                Err(CipError::ObjectStateConflict)
            }
            SupervisorState::Abort
            | SupervisorState::SelfTesting
            | SupervisorState::SelfTestException => Ok(()),
        },
        SupervisorCommand::Reset | SupervisorCommand::PerformDiagnostics(_) => match state {
            SupervisorState::CriticalFault => Err(CipError::ObjectStateConflict),
            _ => Ok(()),
        },
    }
}

fn dispatch_supervisor_get<D: SemiconductorDevice + ?Sized>(
    device: &D,
    request: Request<'_>,
    output: &mut [u8],
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> Result<usize, CipError> {
    ensure_empty(request.data)?;
    let attr = request
        .path
        .attribute
        .ok_or(CipError::PathDestinationUnknown)?;
    match attr {
        ATTR_SUPERVISOR_DEVICE_STATUS => {
            let state = match device.supervisor_state() {
                Ok(s) => u8::from(s),
                Err(CipError::ResourceUnavailable) => match device.read_standard(request.path) {
                    Ok(StandardValue::Usint(v)) => v,
                    Ok(_) => return Err(CipError::InvalidAttributeValue),
                    Err(CipError::AttributeNotSupported) => u8::from(SupervisorState::Idle),
                    Err(err) => return Err(err),
                },
                Err(err) => return Err(err),
            };
            write_slice(output, &[state])
        }
        ATTR_SUPERVISOR_EXCEPTION_DETAIL_ALARM | ATTR_SUPERVISOR_EXCEPTION_DETAIL_WARNING => {
            if !capabilities.supports_extended_exception() {
                return Err(CipError::AttributeNotSupported);
            }
            match device.read_standard(request.path) {
                Ok(val) => val.encode(sensors, output),
                Err(CipError::AttributeNotSupported) => {
                    ExceptionDetail::default().encode(sensors, output)
                }
                Err(err) => Err(err),
            }
        }
        _ => device.read_standard(request.path)?.encode(sensors, output),
    }
}

fn dispatch_supervisor_set<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    capabilities: DeviceCapabilities,
) -> Result<usize, CipError> {
    let attr = request
        .path
        .attribute
        .ok_or(CipError::PathDestinationUnknown)?;
    match attr {
        ATTR_SUPERVISOR_DEVICE_STATUS | ATTR_SUPERVISOR_EXCEPTION_STATUS => {
            Err(CipError::AttributeNotSettable)
        }
        ATTR_SUPERVISOR_EXCEPTION_DETAIL_ALARM | ATTR_SUPERVISOR_EXCEPTION_DETAIL_WARNING => {
            if capabilities.supports_extended_exception() {
                Err(CipError::AttributeNotSettable)
            } else {
                Err(CipError::AttributeNotSupported)
            }
        }
        ATTR_SUPERVISOR_ALARM_ENABLE | ATTR_SUPERVISOR_WARNING_ENABLE => {
            let val = decode_bool(request.data)?;
            device.write_standard(request.path, StandardValue::Bool(val))?;
            Ok(0)
        }
        _ => {
            let val = StandardValue::bytes(request.data)?;
            match device.write_standard(request.path, val) {
                Ok(()) => Ok(0),
                Err(CipError::AttributeNotSupported) => {
                    if device.read_standard(request.path).is_ok() {
                        Err(CipError::AttributeNotSettable)
                    } else {
                        Err(CipError::AttributeNotSupported)
                    }
                }
                Err(err) => Err(err),
            }
        }
    }
}

fn dispatch_supervisor<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.instance != 1 {
        return Err(unsupported_instance(request.path.instance));
    }

    match request.service {
        s_service::SUPERVISOR_RESET => {
            match request.data {
                [] | [0] => {}
                [_] => return Err(CipError::InvalidParameter),
                _ => return Err(CipError::TooMuchData),
            }
            validate_supervisor_transition(device, SupervisorCommand::Reset)?;
            device.supervisor_command(SupervisorCommand::Reset)?;
            Ok(0)
        }
        s_service::SUPERVISOR_START => {
            ensure_empty(request.data)?;
            validate_supervisor_transition(device, SupervisorCommand::Start)?;
            device.supervisor_command(SupervisorCommand::Start)?;
            Ok(0)
        }
        s_service::SUPERVISOR_STOP => {
            ensure_empty(request.data)?;
            validate_supervisor_transition(device, SupervisorCommand::Stop)?;
            device.supervisor_command(SupervisorCommand::Stop)?;
            Ok(0)
        }
        s_service::SUPERVISOR_ABORT => {
            ensure_empty(request.data)?;
            validate_supervisor_transition(device, SupervisorCommand::Abort)?;
            device.supervisor_command(SupervisorCommand::Abort)?;
            Ok(0)
        }
        s_service::SUPERVISOR_RECOVER => {
            ensure_empty(request.data)?;
            validate_supervisor_transition(device, SupervisorCommand::Recover)?;
            device.supervisor_command(SupervisorCommand::Recover)?;
            Ok(0)
        }
        s_service::SUPERVISOR_PERFORM_DIAGNOSTICS => {
            let id = decode_usint(request.data)?;
            // CIP Vol. 1 §5A-35.4.5 / CIP PCTS §4.33: IDs 1..=127 are invalid.
            if (limits::DIAG_INVALID_ID_START..limits::DIAG_INVALID_ID_END_EXCL).contains(&id) {
                return Err(CipError::InvalidParameter);
            }
            let cmd = SupervisorCommand::PerformDiagnostics(id);
            validate_supervisor_transition(device, cmd)?;
            device.supervisor_command(cmd)?;
            Ok(0)
        }
        SERVICE_GET_ATTRIBUTE_SINGLE => {
            dispatch_supervisor_get(device, request, output, capabilities, sensors)
        }
        SERVICE_SET_ATTRIBUTE_SINGLE => dispatch_supervisor_set(device, request, capabilities),
        _ => Err(CipError::ServiceNotSupported),
    }
}

#[derive(Clone, Copy)]
enum SensorCalMismatchError {
    Conflict,
    InvalidValue,
}

impl SensorCalMismatchError {
    const fn into_cip(self) -> CipError {
        match self {
            Self::Conflict => CipError::ObjectStateConflict,
            Self::InvalidValue => CipError::InvalidAttributeValue,
        }
    }
}

#[derive(Clone, Copy)]
enum GasListLookup {
    InvalidList,
    NotFound,
    FoundSensor(u16),
}

fn parse_gas_list_chunks(bytes: &[u8]) -> Option<(u16, &[[u8; limits::GAS_LIST_ENTRY_BYTES]])> {
    let (head, rest) = bytes.split_first_chunk::<2>()?;
    let count = u16::from_le_bytes(*head);
    if rest.len() != usize::from(count).saturating_mul(limits::GAS_LIST_ENTRY_BYTES) {
        return None;
    }
    let (chunks, remainder) = rest.as_chunks::<{ limits::GAS_LIST_ENTRY_BYTES }>();
    if !remainder.is_empty() {
        return None;
    }
    Some((count, chunks))
}

fn parse_gas_list_record(bytes: &[u8], cal_id: u16) -> GasListLookup {
    let Some((_, chunks)) = parse_gas_list_chunks(bytes) else {
        return GasListLookup::InvalidList;
    };
    for chunk in chunks {
        let inst = u16::from_le_bytes([chunk[0], chunk[1]]);
        let sensor = u16::from_le_bytes([chunk[4], chunk[5]]);
        if inst == cal_id {
            return GasListLookup::FoundSensor(sensor);
        }
    }
    GasListLookup::NotFound
}

fn gas_list_stats<D: SemiconductorDevice + ?Sized>(device: &D) -> Option<(u16, u16)> {
    let value = device
        .read_standard(attr_path(
            CLASS_GAS_CALIBRATION,
            0,
            u16::from(SERVICE_GAS_LIST),
        ))
        .ok()?;
    let bytes = value.as_bytes()?;
    let (count, chunks) = parse_gas_list_chunks(bytes)?;
    let mut max_inst = 0u16;
    for chunk in chunks {
        let inst = u16::from_le_bytes([chunk[0], chunk[1]]);
        if inst > max_inst {
            max_inst = inst;
        }
    }
    Some((max_inst, count))
}

fn validate_gas_cal_instance<D: SemiconductorDevice + ?Sized>(
    device: &D,
    sensor_inst: u16,
    cal_id: u16,
    mismatch: SensorCalMismatchError,
) -> Result<(), CipError> {
    if cal_id == 0 {
        return Ok(());
    }
    match device.read_standard(attr_path(
        CLASS_GAS_CALIBRATION,
        cal_id,
        attr::gas_calibration::VALID_SENSOR_INSTANCE,
    )) {
        Ok(StandardValue::Uint(s)) => {
            if s == sensor_inst {
                Ok(())
            } else {
                Err(mismatch.into_cip())
            }
        }
        Ok(StandardValue::Usint(s)) => {
            if u16::from(s) == sensor_inst {
                Ok(())
            } else {
                Err(mismatch.into_cip())
            }
        }
        Ok(_) | Err(CipError::ObjectDoesNotExist) => Err(CipError::InvalidAttributeValue),
        Err(CipError::AttributeNotSupported) => {
            if let Ok(value) = device.read_standard(attr_path(
                CLASS_GAS_CALIBRATION,
                0,
                u16::from(SERVICE_GAS_LIST),
            )) && let Some(bytes) = value.as_bytes()
            {
                match parse_gas_list_record(bytes, cal_id) {
                    GasListLookup::FoundSensor(s) if s == sensor_inst => return Ok(()),
                    GasListLookup::FoundSensor(_) => return Err(mismatch.into_cip()),
                    GasListLookup::NotFound => return Err(CipError::InvalidAttributeValue),
                    GasListLookup::InvalidList => {}
                }
            }
            if cal_id == 1 {
                Ok(())
            } else {
                Err(CipError::InvalidAttributeValue)
            }
        }
        Err(err) => Err(err),
    }
}

pub(crate) fn dispatch_sensor_calibration<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    fmt: DataType,
) -> Result<usize, CipError> {
    let instance = request.path.instance;
    match request.service {
        s_service::SENSOR_ZERO_ADJUST => {
            let target = if request.data.is_empty() {
                None
            } else {
                Some(match fmt {
                    DataType::Int => SensorCalibrationValue::Int(decode_i16(request.data)?),
                    DataType::Real => SensorCalibrationValue::Real(decode_f32(request.data)?),
                })
            };
            device.calibrate_sensor(SensorCalibrationCommand::ZeroAdjust { instance, target })?;
            Ok(0)
        }
        s_service::SENSOR_GAIN_ADJUST => {
            let target = match fmt {
                DataType::Int => SensorCalibrationValue::Int(decode_i16(request.data)?),
                DataType::Real => SensorCalibrationValue::Real(decode_f32(request.data)?),
            };
            device.calibrate_sensor(SensorCalibrationCommand::GainAdjust { instance, target })?;
            Ok(0)
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn dispatch_sensor_get<D: SemiconductorDevice + ?Sized>(
    device: &D,
    request: Request<'_>,
    output: &mut [u8],
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> Result<usize, CipError> {
    ensure_empty(request.data)?;
    let attr = request
        .path
        .attribute
        .ok_or(CipError::PathDestinationUnknown)?;
    match attr {
        attr::sensor::ACTIVE_GAS_CAL_INSTANCE => {
            if !capabilities.supports_gas_calibration() {
                return Err(CipError::AttributeNotSupported);
            }
            let id = match device.read_standard(request.path) {
                Ok(StandardValue::Uint(id)) => id,
                Ok(StandardValue::Usint(id)) => u16::from(id),
                Ok(_) => return Err(CipError::InvalidAttributeValue),
                Err(CipError::AttributeNotSupported) => 0,
                Err(err) => return Err(err),
            };
            validate_gas_cal_instance(
                device,
                request.path.instance,
                id,
                SensorCalMismatchError::InvalidValue,
            )?;
            write_slice(output, &id.to_le_bytes())
        }
        attr::sensor::SUBCLASS => {
            if request.path.instance == 1 {
                write_slice(output, &1u16.to_le_bytes())
            } else {
                Err(CipError::AttributeNotSupported)
            }
        }
        _ => device.read_standard(request.path)?.encode(sensors, output),
    }
}

fn dispatch_sensor_set<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    capabilities: DeviceCapabilities,
) -> Result<usize, CipError> {
    let attr = request
        .path
        .attribute
        .ok_or(CipError::PathDestinationUnknown)?;
    match attr {
        attr::sensor::ACTIVE_GAS_CAL_INSTANCE => {
            if !capabilities.supports_gas_calibration() {
                return Err(CipError::AttributeNotSupported);
            }
            let id = decode_uint(request.data)?;
            validate_gas_cal_instance(
                device,
                request.path.instance,
                id,
                SensorCalMismatchError::Conflict,
            )?;
            match device.write_standard(request.path, StandardValue::Uint(id)) {
                Ok(()) | Err(CipError::AttributeNotSupported) => Ok(0),
                Err(err) => Err(err),
            }
        }
        attr::sensor::SUBCLASS => {
            if request.path.instance == 1 {
                Err(CipError::AttributeNotSettable)
            } else {
                Err(CipError::AttributeNotSupported)
            }
        }
        attr::sensor::DATA_UNITS => {
            let units = decode_uint(request.data)?;
            device.write_standard(request.path, StandardValue::Uint(units))?;
            Ok(0)
        }
        attr::sensor::STATUS => Err(CipError::AttributeNotSettable),
        attr::sensor::READING_VALID => {
            if device.read_standard(request.path).is_ok() {
                Err(CipError::AttributeNotSettable)
            } else {
                Err(CipError::AttributeNotSupported)
            }
        }
        _ => {
            let val = StandardValue::bytes(request.data)?;
            device.write_standard(request.path, val)?;
            Ok(0)
        }
    }
}

fn dispatch_sensor<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.instance > sensors {
        return Err(unsupported_instance(request.path.instance));
    }

    if matches!(
        request.service,
        s_service::SENSOR_ZERO_ADJUST | s_service::SENSOR_GAIN_ADJUST
    ) {
        let fmt = if capabilities.supports_real()
            && let Ok(StandardValue::Usint(raw)) = device.read_standard(attr_path(
                CLASS_SENSOR,
                request.path.instance,
                attr::sensor::DATA_TYPE,
            )) {
            DataType::from_raw(raw)?
        } else {
            DataType::Int
        };
        return dispatch_sensor_calibration(device, request, fmt);
    }

    match request.service {
        SERVICE_GET_ATTRIBUTE_SINGLE => {
            dispatch_sensor_get(device, request, output, capabilities, sensors)
        }
        SERVICE_SET_ATTRIBUTE_SINGLE => dispatch_sensor_set(device, request, capabilities),
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn dispatch_actuator<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
) -> Result<usize, CipError> {
    if request.path.instance != 1 {
        return Err(unsupported_instance(request.path.instance));
    }
    match request.service {
        SERVICE_GET_ATTRIBUTE_SINGLE => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            if attr == attr::SUBCLASS {
                return Err(CipError::AttributeNotSupported);
            }
            device.read_standard(request.path)?.encode(1, output)
        }
        SERVICE_SET_ATTRIBUTE_SINGLE => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                attr::actuator::STATUS => Err(CipError::AttributeNotSettable),
                attr::SUBCLASS => Err(CipError::AttributeNotSupported),
                attr::actuator::DATA_UNITS => {
                    let units = decode_uint(request.data)?;
                    device.write_standard(request.path, StandardValue::Uint(units))?;
                    Ok(0)
                }
                attr::actuator::ALARM_ENABLE | attr::actuator::WARNING_ENABLE => {
                    let _ = device.read_standard(request.path)?;
                    let val = decode_bool(request.data)?;
                    device.write_standard(request.path, StandardValue::Bool(val))?;
                    Ok(0)
                }
                attr::actuator::SAFE_STATE => {
                    let _ = device.read_standard(request.path)?;
                    let mode = decode_usint(request.data)?;
                    if mode > limits::ACTUATOR_MAX_SAFE_ACTION {
                        return Err(CipError::InvalidAttributeValue);
                    }
                    device.write_standard(request.path, StandardValue::Usint(mode))?;
                    Ok(0)
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn dispatch_controller<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.instance != 1 {
        return Err(unsupported_instance(request.path.instance));
    }
    match request.service {
        SERVICE_GET_ATTRIBUTE_SINGLE => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            if matches!(
                attr,
                attr::controller::CV_DATA_TYPE
                    | attr::controller::CONTROL_VARIABLE
                    | attr::SUBCLASS
            ) {
                return Err(CipError::AttributeNotSupported);
            }
            device.read_standard(request.path)?.encode(sensors, output)
        }
        SERVICE_SET_ATTRIBUTE_SINGLE => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                attr::controller::CV_DATA_TYPE
                | attr::controller::CONTROL_VARIABLE
                | attr::SUBCLASS => Err(CipError::AttributeNotSupported),
                attr::controller::STATUS => Err(CipError::AttributeNotSettable),
                attr::controller::PROCESS_VARIABLE => {
                    if sensors >= EMFC_SENSOR_INSTANCES
                        || device.read_standard(request.path).is_ok()
                    {
                        Err(CipError::AttributeNotSettable)
                    } else {
                        Err(CipError::AttributeNotSupported)
                    }
                }
                attr::controller::DATA_UNITS => {
                    let units = decode_uint(request.data)?;
                    device.write_standard(request.path, StandardValue::Uint(units))?;
                    Ok(0)
                }
                attr::controller::CONTROL_MODE => {
                    let mode = decode_usint(request.data)?;
                    device.write_standard(request.path, StandardValue::Usint(mode))?;
                    Ok(0)
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn gas_calibration_instance_exists<D: SemiconductorDevice + ?Sized>(
    device: &D,
    instance: u16,
) -> Result<(), CipError> {
    if let Ok(value) = device.read_standard(attr_path(
        CLASS_GAS_CALIBRATION,
        0,
        u16::from(SERVICE_GAS_LIST),
    )) && let Some(bytes) = value.as_bytes()
    {
        match parse_gas_list_record(bytes, instance) {
            GasListLookup::FoundSensor(_) => return Ok(()),
            GasListLookup::NotFound => return Err(CipError::ObjectDoesNotExist),
            GasListLookup::InvalidList => {}
        }
    }
    if instance == 1 {
        return Ok(());
    }
    match device.read_standard(attr_path(
        CLASS_GAS_CALIBRATION,
        instance,
        attr::gas_calibration::GAS_STD_NUMBER,
    )) {
        Ok(_) => Ok(()),
        Err(CipError::AttributeNotSupported | CipError::ObjectDoesNotExist) => {
            Err(CipError::ObjectDoesNotExist)
        }
        Err(err) => Err(err),
    }
}

fn decode_short_string(data: &[u8]) -> Result<ShortText, CipError> {
    let (&str_len, rest) = data.split_first().ok_or(CipError::NotEnoughData)?;
    let expected = usize::from(str_len);
    if expected > ShortText::MAX_LEN {
        return Err(CipError::InvalidAttributeValue);
    }
    if rest.len() < expected {
        return Err(CipError::NotEnoughData);
    }
    if rest.len() > expected {
        return Err(CipError::TooMuchData);
    }
    let text = core::str::from_utf8(rest).map_err(|_| CipError::InvalidAttributeValue)?;
    ShortText::new(text)
}

fn dispatch_gas_calibration<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    sensors: u16,
) -> Result<usize, CipError> {
    gas_calibration_instance_exists(device, request.path.instance)?;
    match request.service {
        SERVICE_GET_ATTRIBUTE_SINGLE => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                attr::gas_calibration::GAS_STD_NUMBER
                | attr::gas_calibration::VALID_SENSOR_INSTANCE => {
                    match device.read_standard(request.path) {
                        Ok(val) => val.encode(sensors, output),
                        Err(CipError::AttributeNotSupported) => {
                            write_slice(output, &0u16.to_le_bytes())
                        }
                        Err(err) => Err(err),
                    }
                }
                attr::gas_calibration::SUBCLASS => match device.read_standard(request.path) {
                    Ok(val) => val.encode(sensors, output),
                    Err(CipError::AttributeNotSupported) => {
                        write_slice(output, &1u16.to_le_bytes())
                    }
                    Err(err) => Err(err),
                },
                _ => device.read_standard(request.path)?.encode(sensors, output),
            }
        }
        SERVICE_SET_ATTRIBUTE_SINGLE => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                attr::gas_calibration::GAS_STD_NUMBER
                | attr::gas_calibration::VALID_SENSOR_INSTANCE
                | attr::gas_calibration::SUBCLASS => Err(CipError::AttributeNotSettable),
                attr::gas_calibration::CALIBRATION_DATE
                | attr::gas_calibration::CALIBRATION_GAS_NUMBER
                | attr::gas_calibration::GAS_CORRECTION_FACTOR
                | attr::gas_calibration::CALIBRATION_PRESSURE
                | attr::gas_calibration::CALIBRATION_TEMPERATURE => {
                    if device.read_standard(request.path).is_ok() {
                        Err(CipError::AttributeNotSettable)
                    } else {
                        Err(CipError::AttributeNotSupported)
                    }
                }
                attr::gas_calibration::GAS_SYMBOL => {
                    let text = decode_short_string(request.data)?;
                    device.write_standard(request.path, StandardValue::ShortString(text))?;
                    Ok(0)
                }
                attr::gas_calibration::FULL_SCALE => {
                    if request.data.len() < limits::GAS_FULL_SCALE_BYTES {
                        return Err(CipError::NotEnoughData);
                    }
                    if request.data.len() > limits::GAS_FULL_SCALE_BYTES {
                        return Err(CipError::TooMuchData);
                    }
                    let _ = decode_f32(&request.data[..4])?;
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
                attr::gas_calibration::ADDITIONAL_SCALER => {
                    let scaler = decode_f32(request.data)?;
                    device.write_standard(request.path, StandardValue::Real(scaler))?;
                    Ok(0)
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

pub(crate) fn ensure_empty(data: &[u8]) -> Result<(), CipError> {
    if data.is_empty() {
        Ok(())
    } else {
        Err(CipError::TooMuchData)
    }
}

pub(crate) fn decode_usint(data: &[u8]) -> Result<u8, CipError> {
    match data {
        [] => Err(CipError::NotEnoughData),
        [byte] => Ok(*byte),
        _ => Err(CipError::TooMuchData),
    }
}

pub(crate) fn decode_bool(data: &[u8]) -> Result<bool, CipError> {
    let raw = decode_usint(data)?;
    match raw {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(CipError::InvalidAttributeValue),
    }
}

pub(crate) fn decode_uint(data: &[u8]) -> Result<u16, CipError> {
    let Ok(bytes) = <[u8; 2]>::try_from(data) else {
        return Err(if data.len() < 2 {
            CipError::NotEnoughData
        } else {
            CipError::TooMuchData
        });
    };
    Ok(u16::from_le_bytes(bytes))
}

pub(crate) fn write_slice(output: &mut [u8], src: &[u8]) -> Result<usize, CipError> {
    let dst = output
        .get_mut(..src.len())
        .ok_or(CipError::ReplyDataTooLarge)?;
    dst.copy_from_slice(src);
    Ok(src.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IntInputs, OutputUpdate};

    struct TestDevice {
        caps: DeviceCapabilities,
        state: SupervisorState,
        last_diag: Option<u8>,
        slots: [GasCalibrationSlot; 5],
        gas_cal_inst: u16,
    }

    impl Default for TestDevice {
        fn default() -> Self {
            Self {
                caps: DeviceCapabilities::emfc(),
                state: SupervisorState::Idle,
                last_diag: None,
                slots: [
                    GasCalibrationSlot::new(1, 13, 1).with_symbol(ShortText::new("N2").unwrap()),
                    GasCalibrationSlot::new(2, 4, 2).with_symbol(ShortText::new("Ar").unwrap()),
                    GasCalibrationSlot::new(3, 14, 1).with_symbol(ShortText::new("O2").unwrap()),
                    GasCalibrationSlot::new(4, 21, 1).with_symbol(ShortText::new("CF4").unwrap()),
                    GasCalibrationSlot::new(5, 28, 1).with_symbol(ShortText::new("SF6").unwrap()),
                ],
                gas_cal_inst: 0,
            }
        }
    }

    impl SemiconductorDevice for TestDevice {
        fn capabilities(&self) -> DeviceCapabilities {
            self.caps
        }

        fn int_inputs(&self) -> IntInputs {
            IntInputs::default()
        }

        fn apply_int_outputs(&mut self, _update: OutputUpdate) -> Result<(), CipError> {
            Ok(())
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            Ok(self.state)
        }

        fn supervisor_command(&mut self, command: SupervisorCommand) -> Result<(), CipError> {
            if let SupervisorCommand::PerformDiagnostics(id) = command {
                self.last_diag = Some(id);
            }
            Ok(())
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            match (path.class, path.instance, path.attribute) {
                (0x34, 0, Some(0x4B)) => gas_calibration_list_value(&self.slots),
                (0x34, 1..=5, _) => read_gas_slot_attribute(&self.slots, path),
                (0x31, 1..=3, Some(35)) => Ok(StandardValue::Uint(self.gas_cal_inst)),
                (0x30, 1, Some(13)) => Ok(StandardValue::ExceptionDetail(ExceptionDetail::emfc(
                    [0x01, 0x02],
                    [0x03, 0x04],
                    0x05,
                ))),
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            match (path.class, path.instance, path.attribute, value) {
                (0x34, 1..=5, _, val) => write_gas_slot_attribute(&mut self.slots, path, val),
                (0x31, 1..=3, Some(35), StandardValue::Uint(id)) => {
                    self.gas_cal_inst = id;
                    Ok(())
                }
                _ => Err(CipError::AttributeNotSupported),
            }
        }
    }

    fn inst_path(class: u16, instance: u16) -> ObjectPath {
        ObjectPath {
            class,
            instance,
            attribute: None,
        }
    }

    fn get_attr(
        dev: &mut TestDevice,
        class: u16,
        inst: u16,
        attr: u16,
        sensors: u16,
    ) -> Result<[u8; 32], (CipError, usize)> {
        let mut out = [0u8; 32];
        let req = Request {
            service: 0x0E,
            path: attr_path(class, inst, attr),
            data: &[],
        };
        match dispatch_standard(dev, req, &mut out, sensors) {
            Ok(len) => {
                let mut copy = [0u8; 32];
                copy[..len].copy_from_slice(&out[..len]);
                if len == 0 {
                    Err((CipError::VendorSpecificError, 0))
                } else {
                    Ok(copy)
                }
            }
            Err(e) => Err((e, 0)),
        }
    }

    #[test]
    fn class0_attributes_across_s_series_match_cip_pcts() {
        let mut dev = TestDevice::default();
        let expected = [
            (0x30u16, 2u16, 1u16, 1u16),
            (0x31, 1, 3, 3),
            (0x32, 1, 1, 1),
            (0x33, 1, 1, 1),
            (0x34, 1, 5, 5),
        ];
        for (class, rev, max_inst, num_inst) in expected {
            let mut out = [0u8; 8];
            for (attr, want) in [(1, rev), (2, max_inst), (3, num_inst)] {
                let len = dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x0E,
                        path: attr_path(class, 0, attr),
                        data: &[],
                    },
                    &mut out,
                    3,
                )
                .unwrap();
                assert_eq!(len, 2);
                assert_eq!(u16::from_le_bytes([out[0], out[1]]), want);
            }
            // Class Attribute 99 (Subclass) returns 0x14 unless explicitly implemented by device.
            let sub0_err = dispatch_standard(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(class, 0, 99),
                    data: &[],
                },
                &mut out,
                3,
            )
            .unwrap_err();
            assert_eq!(sub0_err, CipError::AttributeNotSupported);
            // SET on Class 0 returns ServiceNotSupported (0x08) per CIP PCTS §4.0.1.
            let set_err = dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(class, 0, 1),
                    data: &[1, 0],
                },
                &mut out,
                3,
            )
            .unwrap_err();
            assert_eq!(set_err, CipError::ServiceNotSupported);
        }
        // Sensor 1 has Subclass 1, Sensor 2/3 do not.
        let sub1 = get_attr(&mut dev, 0x31, 1, 99, 3).unwrap();
        assert_eq!(&sub1[..2], &1u16.to_le_bytes());
        assert_eq!(
            get_attr(&mut dev, 0x31, 2, 99, 3).unwrap_err().0,
            CipError::AttributeNotSupported
        );
    }

    #[test]
    fn perform_diagnostics_validates_id_range() {
        // CIP Vol. 1 §5A-35.4.5 / CIP PCTS §4.33: 1..=127 => InvalidParameter (0x20); 0 and 128..=255 valid.
        let mut dev = TestDevice::default();
        let mut out = [0u8; 8];
        for invalid in [1u8, 2, 64, 127] {
            let err = dispatch_standard(
                &mut dev,
                Request {
                    service: 0x4E,
                    path: inst_path(0x30, 1),
                    data: &[invalid],
                },
                &mut out,
                3,
            )
            .unwrap_err();
            assert_eq!(err, CipError::InvalidParameter);
        }
        for valid in [0u8, 128, 200, 255] {
            let len = dispatch_standard(
                &mut dev,
                Request {
                    service: 0x4E,
                    path: inst_path(0x30, 1),
                    data: &[valid],
                },
                &mut out,
                3,
            )
            .unwrap();
            assert_eq!(len, 0);
            assert_eq!(dev.last_diag, Some(valid));
        }
    }

    #[test]
    fn gas_calibration_list_and_sensor_attr35_cross_validation() {
        let mut dev = TestDevice::default();
        let mut out = [0u8; 64];
        // Class service 0x4B Get_All_Instances on 0x34/0 returns 2 + 5*6 = 32 bytes.
        let len = dispatch_standard(
            &mut dev,
            Request {
                service: 0x4B,
                path: inst_path(0x34, 0),
                data: &[],
            },
            &mut out,
            3,
        )
        .unwrap();
        assert_eq!(len, 32);
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 5);
        assert_eq!(&out[2..8], &[1, 0, 13, 0, 1, 0]);
        assert_eq!(&out[8..14], &[2, 0, 4, 0, 2, 0]);

        // Attr 3 (Gas_Standard_Number) & Attr 4 (Valid_Sensor_Instance) are UINT RO; Attr 99 = 1.
        assert_eq!(
            get_attr(&mut dev, 0x34, 2, 3, 3).unwrap()[..2],
            4u16.to_le_bytes()
        );
        assert_eq!(
            get_attr(&mut dev, 0x34, 2, 4, 3).unwrap()[..2],
            2u16.to_le_bytes()
        );
        assert_eq!(
            get_attr(&mut dev, 0x34, 2, 99, 3).unwrap()[..2],
            1u16.to_le_bytes()
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x34, 1, 4),
                    data: &2u16.to_le_bytes(),
                },
                &mut out,
                3,
            )
            .unwrap_err(),
            CipError::AttributeNotSettable
        );
        assert_eq!(
            get_attr(&mut dev, 0x34, 99, 3, 3).unwrap_err().0,
            CipError::ObjectDoesNotExist
        );

        // Sensor 1 attr 35 cannot select cal instance 2 while 0x34/2/4 == 2
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x31, 1, 35),
                    data: &2u16.to_le_bytes(),
                },
                &mut out,
                3,
            )
            .unwrap_err(),
            CipError::ObjectStateConflict
        );
        // Sensor 2 attr 35 CAN select cal instance 2 while 0x34/2/4 == 2
        dispatch_standard(
            &mut dev,
            Request {
                service: 0x10,
                path: attr_path(0x31, 2, 35),
                data: &2u16.to_le_bytes(),
            },
            &mut out,
            3,
        )
        .unwrap();
        // Absent calibration instance ID (99) rejected with InvalidAttributeValue (0x09)
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x31, 2, 35),
                    data: &99u16.to_le_bytes(),
                },
                &mut out,
                3,
            )
            .unwrap_err(),
            CipError::InvalidAttributeValue
        );
        // Corrupted NV cal ID (999) rejected on GET too
        dev.gas_cal_inst = 999;
        assert_eq!(
            get_attr(&mut dev, 0x31, 1, 35, 3).unwrap_err().0,
            CipError::InvalidAttributeValue
        );
    }

    #[test]
    fn extended_exception_gated_on_capability() {
        let mut dev = TestDevice::default();
        let mut out = [0u8; 16];
        let len = dispatch_standard(
            &mut dev,
            Request {
                service: 0x0E,
                path: attr_path(0x30, 1, 13),
                data: &[],
            },
            &mut out,
            3,
        )
        .unwrap();
        assert_eq!(&out[..len], &[2, 1, 2, 2, 3, 4, 1, 5]);
        assert!(!ExceptionDetail::emfc([0x01, 0x02], [0x03, 0x04], 0x05).is_valid_emfc_bits());
        assert!(
            ExceptionDetail::emfc_masked([0xFF, 0xFF], [0xFF, 0xFF], 0x05).is_valid_emfc_bits()
        );

        dev.caps = dev.caps.without_extended_exception();
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x30, 1, 13),
                    data: &[],
                },
                &mut out,
                1,
            )
            .unwrap_err(),
            CipError::AttributeNotSupported
        );
    }

    #[test]
    fn s_series_opcodes_ro_guards_and_unsupported_attrs() {
        let mut dev = TestDevice::default();
        let mut out = [0u8; 64];

        // 0x30 opcodes: 0x4D/0x4F -> ServiceNotSupported (0x08), Attr 8 -> RO (0x0E), Attr 99 -> 0x14
        for svc in [0x4Du8, 0x4F] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: svc,
                        path: inst_path(0x30, 1),
                        data: &[]
                    },
                    &mut out,
                    3
                ),
                Err(CipError::ServiceNotSupported)
            );
        }
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x30, 1, 13),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSettable)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x30, 1, 8),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSupported)
        );
        // CIP Vol. 1 §5A-39 / CIP PCTS §4.37: Class 0 attr 75 (0x4B) must return 0x14
        // rather than colliding with service 0x4B (`Gas_List`).
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x34, 0, 0x4B),
                    data: &[],
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSupported)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x30, 1, 99),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSupported)
        );

        // 0x31 Attr 99 SET on inst 2..=3 -> AttributeNotSupported (0x14); inst 1 -> RO (0x0E)
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x31, 1, 99),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSettable)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x31, 2, 99),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSupported)
        );

        // 0x32 Attr 7 RO -> 0x0E, Attr 99 -> 0x14
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x32, 1, 7),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSettable)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x32, 1, 99),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSupported)
        );

        // 0x33 Attr 8/9/99 -> 0x14 (GET & SET), Attr 10 RO -> 0x0E
        for attr in [8u16, 9, 99] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x0E,
                        path: attr_path(0x33, 1, attr),
                        data: &[]
                    },
                    &mut out,
                    3,
                ),
                Err(CipError::AttributeNotSupported)
            );
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x10,
                        path: attr_path(0x33, 1, attr),
                        data: &[0]
                    },
                    &mut out,
                    3,
                ),
                Err(CipError::AttributeNotSupported)
            );
        }
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x33, 1, 10),
                    data: &[0]
                },
                &mut out,
                3,
            ),
            Err(CipError::AttributeNotSettable)
        );

        // 0x34 supports >= 6 slots (> 32B Bytes capacity up to 64B)
        let six_slots = [
            GasCalibrationSlot::new(1, 13, 1),
            GasCalibrationSlot::new(2, 4, 1),
            GasCalibrationSlot::new(3, 14, 1),
            GasCalibrationSlot::new(4, 21, 1),
            GasCalibrationSlot::new(5, 28, 1),
            GasCalibrationSlot::new(6, 30, 1),
        ];
        let val = gas_calibration_list_value(&six_slots).unwrap();
        let written = val.encode(3, &mut out).unwrap();
        assert_eq!(written, 2 + 6 * 6);
    }

    #[test]
    fn supervisor_recover_and_reset_payload_follow_vol1_table_5a_35_12() {
        let mut dev = TestDevice::default();
        let mut out = [0u8; 16];

        // Recover (0x4C) per CIP Vol. 1 Table 5A-35.12 & CIP PCTS §4.33 Step 6.7:
        // Ok in Abort | SelfTesting | SelfTestException; 0x0C in Idle | Executing | CriticalFault.
        for valid_state in [
            SupervisorState::Abort,
            SupervisorState::SelfTesting,
            SupervisorState::SelfTestException,
        ] {
            dev.state = valid_state;
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x4C,
                        path: inst_path(0x30, 1),
                        data: &[],
                    },
                    &mut out,
                    3,
                ),
                Ok(0),
                "0x30 Recover must succeed in {valid_state:?}"
            );
        }
        for conflict_state in [
            SupervisorState::Idle,
            SupervisorState::Executing,
            SupervisorState::CriticalFault,
        ] {
            dev.state = conflict_state;
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x4C,
                        path: inst_path(0x30, 1),
                        data: &[],
                    },
                    &mut out,
                    3,
                ),
                Err(CipError::ObjectStateConflict),
                "0x30 Recover must return 0x0C in {conflict_state:?}"
            );
        }

        // Reset (0x05): accepts [] and [0]; rejects [1]/[2] with 0x20 and >1B with 0x15.
        dev.state = SupervisorState::Idle;
        for valid_data in [&[][..], &[0][..]] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x05,
                        path: inst_path(0x30, 1),
                        data: valid_data,
                    },
                    &mut out,
                    3,
                ),
                Ok(0)
            );
        }
        for invalid_param in [&[1u8][..], &[2u8][..]] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x05,
                        path: inst_path(0x30, 1),
                        data: invalid_param,
                    },
                    &mut out,
                    3,
                ),
                Err(CipError::InvalidParameter)
            );
        }
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x05,
                    path: inst_path(0x30, 1),
                    data: &[0, 0],
                },
                &mut out,
                3,
            ),
            Err(CipError::TooMuchData)
        );
    }

    #[test]
    fn write_gas_slot_attribute_distinguishes_absent_optional_ro_from_present_ro() {
        let mut slots = [GasCalibrationSlot::new(1, 13, 1)];
        slots[0].calibration_date = Some(2026);
        for absent_attr in [9u16, 10, 95, 96] {
            assert_eq!(
                write_gas_slot_attribute(
                    &mut slots,
                    attr_path(0x34, 1, absent_attr),
                    StandardValue::Uint(1),
                ),
                Err(CipError::AttributeNotSupported)
            );
        }
        assert_eq!(
            write_gas_slot_attribute(&mut slots, attr_path(0x34, 1, 8), StandardValue::Uint(2027),),
            Err(CipError::AttributeNotSettable)
        );
    }

    #[test]
    fn standard_bytes_enforces_capacity_and_equality() {
        assert_eq!(
            StandardBytes::new(&[0u8; StandardBytes::MAX_LEN + 1]),
            Err(CipError::TooMuchData)
        );
        assert_eq!(
            StandardValue::bytes(&[0u8; StandardValue::MAX_BYTES + 1]),
            Err(CipError::TooMuchData)
        );
        let b1 = StandardBytes::new(&[1, 2, 3]).unwrap();
        let b2 = StandardBytes::try_from(&[1u8, 2, 3][..]).unwrap();
        let b3 = StandardBytes::new(&[1, 2, 4]).unwrap();
        assert_eq!(b1, b2);
        assert!(b1 < b3);
        assert_eq!(b1.len(), 3);
        assert!(!b1.is_empty());
        assert_eq!(b1.as_slice(), &[1, 2, 3]);
        assert!(StandardBytes::empty().is_empty());

        let val = StandardValue::Bytes(b1);
        assert_eq!(val.as_bytes(), Some(&[1u8, 2, 3][..]));
        let mut out = [0u8; 8];
        assert_eq!(val.encode(3, &mut out), Ok(3));
        assert_eq!(&out[..3], &[1, 2, 3]);

        // Non-finite StandardValue::Real is rejected on encode without mutating output.
        let mut out = [0xAA; 8];
        assert_eq!(
            StandardValue::Real(f32::NAN).encode(3, &mut out),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(out, [0xAA; 8]);
    }

    #[test]
    fn short_text_and_supervisor_state_traits() {
        let empty = ShortText::empty();
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        assert_eq!(empty.as_str(), "");

        let a = ShortText::try_from("ab").unwrap();
        let z = "z".parse::<ShortText>().unwrap();
        assert!(!a.is_empty());
        assert_eq!(a.len(), 2);
        assert_eq!(a.as_str(), "ab");
        assert_eq!(<ShortText as AsRef<[u8]>>::as_ref(&a), b"ab");
        assert_eq!(<ShortText as AsRef<str>>::as_ref(&a), "ab");
        // Lexicographical ordering: "ab" < "z" even though len("ab") > len("z").
        assert!(a < z);

        for (raw, state) in [
            (1u8, SupervisorState::SelfTesting),
            (2, SupervisorState::Idle),
            (3, SupervisorState::SelfTestException),
            (4, SupervisorState::Executing),
            (5, SupervisorState::Abort),
            (6, SupervisorState::CriticalFault),
        ] {
            assert_eq!(SupervisorState::try_from(raw), Ok(state));
            assert_eq!(u8::from(state), raw);
        }
        assert_eq!(
            SupervisorState::try_from(0),
            Err(CipError::InvalidAttributeValue)
        );
    }
}
