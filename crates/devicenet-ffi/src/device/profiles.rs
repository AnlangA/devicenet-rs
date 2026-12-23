//! Shared MFC/EMFC C-ABI types, hook validation, and `SemiconductorDevice` bridge.

#[cfg(feature = "custom-objects")]
use super::custom::{
    DN_MAX_CUSTOM_ASSEMBLIES, DnReadAssemblyFn, DnWriteAssemblyFn, GenericAssemblies,
};
use crate::valid;
use crate::{DN_INVALID, DnCipStatus, DnStatus};
#[cfg(feature = "custom-objects")]
use cip_semiconductor_objects::VendorAssemblySpec;
use cip_semiconductor_objects::protocol::s_service;
use cip_semiconductor_objects::{
    DeviceCapabilities, ExceptionDetail, ExceptionStatus, GasCalibrationEntry, GasFullScale,
    IntInputs, IntOutputCommand, RealInputs, RealOutputCommand, SemiconductorDevice,
    SensorCalibrationCommand, SensorCalibrationValue, ShortText, StandardBytes, StandardValue,
    SupervisorCommand, SupervisorEvent, SupervisorState, ValveOverride,
};
use core::ffi::c_void;
use core::fmt;
use core::mem::MaybeUninit;
use core::ptr;
#[cfg(feature = "custom-objects")]
use devicenet_core::IoDirection;
use devicenet_core::{CipError, ObjectPath};

const _: () = {
    assert!(
        ShortText::MAX_LEN <= 64,
        "ShortText::MAX_LEN exceeds DnStandardPayload::bytes capacity"
    );
    assert!(
        StandardBytes::MAX_LEN <= 64,
        "StandardBytes::MAX_LEN exceeds DnStandardPayload::bytes capacity"
    );
};

/// Capability bitmask passed to MFC/EMFC profile initialization (`dn_profile_caps_t`).
pub type DnProfileCaps = u8;

/// Enable S-Analog Actuator (`0x32`) and actuator assemblies (`6`/`8`, `18`/`20`, `0x01`).
pub const DN_PROFILE_CAP_ACTUATOR: DnProfileCaps = 0x01;
/// Enable `REAL` (`0xCA`) process representation and `REAL` assemblies (`0x02`).
pub const DN_PROFILE_CAP_REAL: DnProfileCaps = 0x02;
/// Enable S-Gas Calibration (`0x34`) and Sensor attribute `35` (`0x04`).
pub const DN_PROFILE_CAP_GAS_CALIBRATION: DnProfileCaps = 0x04;
/// Enable `Exception_Detail_Alarm` (`0x30/1/13`) and `Exception_Detail_Warning` (`0x30/1/14`, `0x08`).
pub const DN_PROFILE_CAP_EXTENDED_EXCEPTION: DnProfileCaps = 0x08;
const DN_PROFILE_CAP_VALID_MASK: u8 = DN_PROFILE_CAP_ACTUATOR
    | DN_PROFILE_CAP_REAL
    | DN_PROFILE_CAP_GAS_CALIBRATION
    | DN_PROFILE_CAP_EXTENDED_EXCEPTION;

const _: () = {
    assert!(
        DN_PROFILE_CAP_ACTUATOR == DeviceCapabilities::ACTUATOR.bits(),
        "DN_PROFILE_CAP_ACTUATOR parity"
    );
    assert!(
        DN_PROFILE_CAP_REAL == DeviceCapabilities::REAL.bits(),
        "DN_PROFILE_CAP_REAL parity"
    );
    assert!(
        DN_PROFILE_CAP_GAS_CALIBRATION == DeviceCapabilities::GAS_CALIBRATION.bits(),
        "DN_PROFILE_CAP_GAS_CALIBRATION parity"
    );
    assert!(
        DN_PROFILE_CAP_EXTENDED_EXCEPTION == DeviceCapabilities::EXTENDED_EXCEPTION.bits(),
        "DN_PROFILE_CAP_EXTENDED_EXCEPTION parity"
    );
};

/// Baseline `INT` flow process inputs (`dn_mfc_int_inputs_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnFlowIntInputs {
    /// Device exception status byte (`S-Device Supervisor` attribute 12).
    pub status: u8,
    /// Active valve override mode (`DN_SEMI_ACTUATOR_OVERRIDE_*`, `0..=4`).
    pub override_mode: u8,
    /// Measured mass flow reading (`INT`).
    pub flow: i16,
    /// Active flow setpoint (`INT`).
    pub setpoint: i16,
    /// Valve position / drive reading (`INT`).
    pub valve: i16,
}

/// Baseline `REAL` flow process inputs (`dn_mfc_real_inputs_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DnFlowRealInputs {
    /// Device exception status byte (`S-Device Supervisor` attribute 12).
    pub status: u8,
    /// Active valve override mode (`DN_SEMI_ACTUATOR_OVERRIDE_*`, `0..=4`).
    pub override_mode: u8,
    /// Measured mass flow reading (`REAL`, must be finite).
    pub flow: f32,
    /// Active flow setpoint (`REAL`, must be finite).
    pub setpoint: f32,
    /// Valve position / drive reading (`REAL`, must be finite).
    pub valve: f32,
}

/// Output update bitmask flag indicating that `setpoint` is present (`1`).
pub const DN_OUTPUT_SETPOINT: u8 = 1;
/// Output update bitmask flag indicating that `override_mode` is present (`2`).
pub const DN_OUTPUT_OVERRIDE: u8 = 2;
/// Output update bitmask flag indicating that `valve` is present (`4`).
pub const DN_OUTPUT_VALVE: u8 = 4;

/// Unset / empty [`DnStandardValue`] tag (`0`).
pub const DN_STANDARD_UNSET: u8 = 0;
/// `BOOL` value in `data.bool_val` (`0` or `1`, `1`).
pub const DN_STANDARD_BOOL: u8 = 1;
/// `USINT` / `BYTE` value in `data.usint_val` (`2`).
pub const DN_STANDARD_USINT: u8 = 2;
/// `UINT` / `ENGUNIT` value in `data.uint_val` (`3`).
pub const DN_STANDARD_UINT: u8 = 3;
/// `UDINT` value in `data.udint_val` (`4`).
pub const DN_STANDARD_UDINT: u8 = 4;
/// `INT` value in `data.int_val` (`5`).
pub const DN_STANDARD_INT: u8 = 5;
/// `DINT` value in `data.dint_val` (`6`).
pub const DN_STANDARD_DINT: u8 = 6;
/// Finite `REAL` value in `data.real_val` (`7`).
pub const DN_STANDARD_REAL: u8 = 7;
/// UTF-8 `SHORT_STRING` value in `data.bytes[..len]` (`len <= 64`, `8`).
pub const DN_STANDARD_TEXT: u8 = 8;
/// S-Device Supervisor exception detail in `data.exception_detail` (`9`).
pub const DN_STANDARD_EXCEPTION_DETAIL: u8 = 9;
/// S-Gas Calibration `Full_Scale` (`REAL` + `ENGUNIT`) in `data.gas_full_scale` (`10`).
pub const DN_STANDARD_GAS_FULL_SCALE: u8 = 10;
/// Raw pre-encoded CIP bytes in `data.bytes[..len]` (`len <= 64`, `11`).
pub const DN_STANDARD_BYTES: u8 = 11;

/// Calibration target kind: no explicit target supplied (`0`).
pub const DN_CAL_TARGET_NONE: u8 = 0;
/// Calibration target kind: `INT` target in `int_val` (`1`).
pub const DN_CAL_TARGET_INT: u8 = 1;
/// Calibration target kind: finite `REAL` target in `real_val` (`2`).
pub const DN_CAL_TARGET_REAL: u8 = 2;

/// Partial `INT` controller/actuator output update (`dn_int_output_update_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnIntOutputUpdate {
    /// Bitmask of valid fields (`DN_OUTPUT_SETPOINT | DN_OUTPUT_OVERRIDE | DN_OUTPUT_VALVE`).
    pub fields: u8,
    /// Requested valve override mode (`DN_SEMI_ACTUATOR_OVERRIDE_*`) when `DN_OUTPUT_OVERRIDE` is set.
    pub override_mode: u8,
    /// Requested `INT` flow setpoint when `DN_OUTPUT_SETPOINT` is set.
    pub setpoint: i16,
    /// Requested `INT` valve actuator value when `DN_OUTPUT_VALVE` is set.
    pub valve: i16,
}

impl From<IntOutputCommand> for DnIntOutputUpdate {
    fn from(command: IntOutputCommand) -> Self {
        let mut fields = 0u8;
        let mut out = Self::default();
        if let Some(sp) = command.setpoint() {
            fields |= DN_OUTPUT_SETPOINT;
            out.setpoint = sp;
        }
        if let Some(mode) = command.override_mode() {
            fields |= DN_OUTPUT_OVERRIDE;
            out.override_mode = u8::from(mode);
        }
        if let Some(valve) = command.valve() {
            fields |= DN_OUTPUT_VALVE;
            out.valve = valve;
        }
        out.fields = fields;
        out
    }
}

/// Partial `REAL` controller/actuator output update (`dn_real_output_update_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DnRealOutputUpdate {
    /// Bitmask of valid fields (`DN_OUTPUT_SETPOINT | DN_OUTPUT_OVERRIDE | DN_OUTPUT_VALVE`).
    pub fields: u8,
    /// Requested valve override mode (`DN_SEMI_ACTUATOR_OVERRIDE_*`) when `DN_OUTPUT_OVERRIDE` is set.
    pub override_mode: u8,
    /// Requested `REAL` flow setpoint when `DN_OUTPUT_SETPOINT` is set.
    pub setpoint: f32,
    /// Requested `REAL` valve actuator value when `DN_OUTPUT_VALVE` is set.
    pub valve: f32,
}

impl From<RealOutputCommand> for DnRealOutputUpdate {
    fn from(command: RealOutputCommand) -> Self {
        let mut fields = 0u8;
        let mut out = Self::default();
        if let Some(sp) = command.setpoint() {
            fields |= DN_OUTPUT_SETPOINT;
            out.setpoint = sp;
        }
        if let Some(mode) = command.override_mode() {
            fields |= DN_OUTPUT_OVERRIDE;
            out.override_mode = u8::from(mode);
        }
        if let Some(valve) = command.valve() {
            fields |= DN_OUTPUT_VALVE;
            out.valve = valve;
        }
        out.fields = fields;
        out
    }
}

/// CIP path key for standard S-series attribute callbacks (`dn_standard_key_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnStandardKey {
    /// Target CIP Object Class ID (`0x30..=0x34`).
    pub class_id: u16,
    /// Target CIP Instance ID (`0` for class attributes or `>= 1` for instance attributes).
    pub instance_id: u16,
    /// Target CIP Attribute ID.
    pub attribute_id: u16,
}

impl TryFrom<ObjectPath> for DnStandardKey {
    type Error = CipError;

    fn try_from(path: ObjectPath) -> Result<Self, Self::Error> {
        Ok(Self {
            class_id: path.class,
            instance_id: path.instance,
            attribute_id: path.attribute.ok_or(CipError::AttributeNotSupported)?,
        })
    }
}

/// S-Device Supervisor exception detail payload (`dn_exception_detail_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnExceptionDetail {
    /// Two-byte common exception bitmask (`[byte0, byte1]`).
    pub common: [u8; 2],
    /// Profile-specific device exception bitmask (`[byte0, byte1]`; MFC uses `device[0]` only).
    pub device: [u8; 2],
    /// Manufacturer-specific exception byte. EMFC transmits zero (CIP Table 6-39.10).
    pub manufacturer: u8,
}

/// S-Gas Calibration (`0x34/<inst>/6`) `Full_Scale` payload (`dn_gas_full_scale_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DnGasFullScale {
    /// Finite full-scale magnitude (`REAL`).
    pub amount: f32,
    /// CIP engineering unit code (`ENGUNIT`, e.g. `0x1401` SLM).
    pub units: u16,
}

const fn canonical_real(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

/// Compact union payload carried inside [`DnStandardValue`] (`dn_standard_payload_t`).
///
/// Every union member is wrapped in [`MaybeUninit`] on the Rust side because C callbacks
/// populate only the active member matching `kind` (and `bytes[..len]`) and may leave
/// unused tail bytes or struct padding uninitialized. The C header preserves the exact
/// unwrapped field types for C11 callers.
#[repr(C)]
#[derive(Clone, Copy)]
pub union DnStandardPayload {
    /// `BOOL` payload (`0` or `1`) when `kind == DN_STANDARD_BOOL`.
    pub bool_val: MaybeUninit<u8>,
    /// `USINT` / `BYTE` payload when `kind == DN_STANDARD_USINT`.
    pub usint_val: MaybeUninit<u8>,
    /// `UINT` / `ENGUNIT` payload when `kind == DN_STANDARD_UINT`.
    pub uint_val: MaybeUninit<u16>,
    /// `UDINT` payload when `kind == DN_STANDARD_UDINT`.
    pub udint_val: MaybeUninit<u32>,
    /// `INT` payload when `kind == DN_STANDARD_INT`.
    pub int_val: MaybeUninit<i16>,
    /// `DINT` payload when `kind == DN_STANDARD_DINT`.
    pub dint_val: MaybeUninit<i32>,
    /// Finite `REAL` payload when `kind == DN_STANDARD_REAL`.
    pub real_val: MaybeUninit<f32>,
    /// Supervisor exception detail when `kind == DN_STANDARD_EXCEPTION_DETAIL`.
    pub exception_detail: MaybeUninit<DnExceptionDetail>,
    /// Gas calibration full scale when `kind == DN_STANDARD_GAS_FULL_SCALE`.
    pub gas_full_scale: MaybeUninit<DnGasFullScale>,
    /// Raw byte or UTF-8 string payload (`bytes[..len]`) for `DN_STANDARD_TEXT` / `DN_STANDARD_BYTES`.
    pub bytes: [MaybeUninit<u8>; 64],
}

impl fmt::Debug for DnStandardPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DnStandardPayload").finish_non_exhaustive()
    }
}

/// Tagged CIP S-series attribute value (`dn_standard_value_t`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DnStandardValue {
    /// Active payload discriminator (`DN_STANDARD_*`).
    pub kind: u8,
    /// Byte length in `data.bytes[..len]` for `DN_STANDARD_TEXT` and `DN_STANDARD_BYTES`.
    pub len: u8,
    /// Tagged payload union; only the member matching `kind` is active.
    pub data: DnStandardPayload,
}

impl Default for DnStandardValue {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl fmt::Debug for DnStandardValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `kind`, `len`, and `data` are `pub` for C ABI / cbindgen emission, so safe Rust
        // callers may mismatch them or leave union members uninitialized; never read `data` here.
        f.debug_struct("DnStandardValue")
            .field("kind", &self.kind)
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

/// Construct tagged values for a standard attribute callback. Use the typed
/// constructors so the tag agrees with the active field.
///
/// # Examples
///
/// ```
/// use devicenet_ffi::{DnStandardValue, DN_STANDARD_REAL, DN_STANDARD_TEXT};
/// let name = DnStandardValue::new_text("N2")?;
/// assert_eq!((name.kind, name.len), (DN_STANDARD_TEXT, 2));
/// assert_eq!(DnStandardValue::new_real(1.5)?.kind, DN_STANDARD_REAL);
/// assert!(DnStandardValue::new_real(f32::NAN).is_err());
/// # Ok::<(), devicenet_core::CipError>(())
/// ```
impl DnStandardValue {
    /// Returns a zero-initialized [`DnStandardValue`] with `kind == DN_STANDARD_UNSET`.
    #[must_use]
    pub const fn zeroed() -> Self {
        Self {
            kind: DN_STANDARD_UNSET,
            len: 0,
            data: DnStandardPayload {
                bytes: [MaybeUninit::new(0); 64],
            },
        }
    }

    /// Constructs a zero-padded `BOOL` [`DnStandardValue`].
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "explicit CIP BOOL constructor matching new_<type> naming"
    )]
    #[must_use]
    pub const fn new_bool(val: bool) -> Self {
        let mut out = Self::zeroed();
        out.kind = DN_STANDARD_BOOL;
        out.data.bool_val = MaybeUninit::new(if val { 1 } else { 0 });
        out
    }

    /// Constructs a zero-padded `USINT` / `BYTE` [`DnStandardValue`].
    #[must_use]
    pub const fn new_usint(val: u8) -> Self {
        let mut out = Self::zeroed();
        out.kind = DN_STANDARD_USINT;
        out.data.usint_val = MaybeUninit::new(val);
        out
    }

    /// Constructs a zero-padded `UINT` / `ENGUNIT` [`DnStandardValue`].
    #[must_use]
    pub const fn new_uint(val: u16) -> Self {
        let mut out = Self::zeroed();
        out.kind = DN_STANDARD_UINT;
        out.data.uint_val = MaybeUninit::new(val);
        out
    }

    /// Constructs a zero-padded CIP `DATE` (`UINT` days since 1972-01-01) [`DnStandardValue`].
    #[must_use]
    pub const fn new_date(days_since_1972: u16) -> Self {
        Self::new_uint(days_since_1972)
    }

    /// Constructs a zero-padded `INT` [`DnStandardValue`].
    #[must_use]
    pub const fn new_int(val: i16) -> Self {
        let mut out = Self::zeroed();
        out.kind = DN_STANDARD_INT;
        out.data.int_val = MaybeUninit::new(val);
        out
    }

    /// Constructs a zero-padded `UDINT` [`DnStandardValue`].
    #[must_use]
    pub const fn new_udint(val: u32) -> Self {
        let mut out = Self::zeroed();
        out.kind = DN_STANDARD_UDINT;
        out.data.udint_val = MaybeUninit::new(val);
        out
    }

    /// Constructs a zero-padded `DINT` [`DnStandardValue`].
    #[must_use]
    pub const fn new_dint(val: i32) -> Self {
        let mut out = Self::zeroed();
        out.kind = DN_STANDARD_DINT;
        out.data.dint_val = MaybeUninit::new(val);
        out
    }

    /// Constructs a zero-padded finite `REAL` [`DnStandardValue`], normalizing `-0.0` to `+0.0`.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `val` is `NaN` or infinite.
    pub const fn new_real(val: f32) -> Result<Self, CipError> {
        if !val.is_finite() {
            return Err(CipError::InvalidAttributeValue);
        }
        let mut out = Self::zeroed();
        out.kind = DN_STANDARD_REAL;
        out.data.real_val = MaybeUninit::new(canonical_real(val));
        Ok(out)
    }

    /// Constructs a zero-padded `SHORT_STRING` [`DnStandardValue`].
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `text.len() > 64` or `text` cannot be
    /// represented in ISO-8859-1.
    pub fn new_text(text: &str) -> Result<Self, CipError> {
        let checked = ShortText::try_new(text)?;
        let raw = checked.as_bytes();
        let len = u8::try_from(raw.len()).map_err(|_err| CipError::InvalidAttributeValue)?;
        let mut buf = [MaybeUninit::new(0u8); 64];
        let dst = buf
            .get_mut(..raw.len())
            .ok_or(CipError::InvalidAttributeValue)?;
        for (slot, &b) in dst.iter_mut().zip(raw.iter()) {
            slot.write(b);
        }
        Ok(Self {
            kind: DN_STANDARD_TEXT,
            len,
            data: DnStandardPayload { bytes: buf },
        })
    }

    /// Constructs a zero-padded raw-byte [`DnStandardValue`].
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `bytes.len() > 64`.
    pub fn new_bytes(bytes: &[u8]) -> Result<Self, CipError> {
        let len = u8::try_from(bytes.len()).map_err(|_err| CipError::InvalidAttributeValue)?;
        let mut buf = [MaybeUninit::new(0u8); 64];
        let dst = buf
            .get_mut(..bytes.len())
            .ok_or(CipError::InvalidAttributeValue)?;
        for (slot, &b) in dst.iter_mut().zip(bytes.iter()) {
            slot.write(b);
        }
        Ok(Self {
            kind: DN_STANDARD_BYTES,
            len,
            data: DnStandardPayload { bytes: buf },
        })
    }

    /// Constructs a zero-padded S-Gas Calibration `Full_Scale` [`DnStandardValue`],
    /// normalizing `-0.0` to `+0.0`.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `amount` is `NaN` or infinite.
    pub const fn new_gas_full_scale(amount: f32, units: u16) -> Result<Self, CipError> {
        if !amount.is_finite() {
            return Err(CipError::InvalidAttributeValue);
        }
        let mut out = Self::zeroed();
        out.kind = DN_STANDARD_GAS_FULL_SCALE;
        out.data.gas_full_scale = MaybeUninit::new(DnGasFullScale {
            amount: canonical_real(amount),
            units,
        });
        Ok(out)
    }

    /// Constructs a zero-padded S-Device Supervisor `Exception_Detail_*` [`DnStandardValue`].
    #[must_use]
    pub const fn new_exception_detail(detail: DnExceptionDetail) -> Self {
        let mut out = Self::zeroed();
        out.kind = DN_STANDARD_EXCEPTION_DETAIL;
        out.data.exception_detail = MaybeUninit::new(detail);
        out
    }

    /// Converts a typed [`StandardValue`] into a fully zero-padded [`DnStandardValue`].
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if a float is non-finite or a byte/text
    /// payload exceeds `64` bytes.
    pub fn from_standard(value: StandardValue) -> Result<Self, CipError> {
        match value {
            StandardValue::Bool(v) => Ok(Self::new_bool(v)),
            StandardValue::Usint(v) => Ok(Self::new_usint(v)),
            StandardValue::Uint(v) => Ok(Self::new_uint(v)),
            StandardValue::Udint(v) => Ok(Self::new_udint(v)),
            StandardValue::Int(v) => Ok(Self::new_int(v)),
            StandardValue::Dint(v) => Ok(Self::new_dint(v)),
            StandardValue::Real(v) => Self::new_real(v),
            StandardValue::ShortString(text) => Self::new_text(text.as_str()),
            StandardValue::ExceptionDetail(detail) => {
                Ok(Self::new_exception_detail(DnExceptionDetail {
                    common: detail.common,
                    device: detail.device,
                    manufacturer: detail.manufacturer,
                }))
            }
            StandardValue::GasFullScale(fs) => Self::new_gas_full_scale(fs.amount, fs.units),
            StandardValue::Bytes(bytes) => Self::new_bytes(bytes.as_slice()),
            _ => Err(CipError::InvalidAttributeValue),
        }
    }

    /// # Safety
    ///
    /// Caller guarantees `ptr` is non-null and aligned, `(*ptr).len` is initialized, and
    /// `(*data_ptr).bytes[..len]` is initialized whenever `len <= 64`.
    unsafe fn decode_bytes_slice(
        ptr: *const Self,
        data_ptr: *const DnStandardPayload,
    ) -> Result<([u8; 64], usize), CipError> {
        // SAFETY: Caller guarantees `ptr` points to aligned `DnStandardValue` with initialized `len`.
        let len_ptr = unsafe { &raw const (*ptr).len };
        // SAFETY: `len` is initialized by caller contract for `DN_STANDARD_TEXT` / `DN_STANDARD_BYTES`.
        let len = unsafe { len_ptr.read() };
        let byte_len = usize::from(len);
        if byte_len > 64 {
            return Err(CipError::InvalidAttributeValue);
        }
        let mut buf = [0u8; 64];
        if byte_len > 0 {
            let base = data_ptr.cast::<u8>();
            // SAFETY: `#[repr(C)]` union field `bytes` starts at offset 0 of `data_ptr`,
            // `byte_len <= 64`, and caller guarantees `bytes[..byte_len]` is initialized.
            unsafe {
                ptr::copy_nonoverlapping(base, buf.as_mut_ptr(), byte_len);
            }
        }
        Ok((buf, byte_len))
    }

    /// Decodes a [`DnStandardValue`] via raw-pointer field projection without reading
    /// uninitialized union tail bytes or struct padding.
    ///
    /// # Safety
    ///
    /// `ptr` must be non-null, properly aligned for [`Self`], and valid for reads of `kind`,
    /// `len` (only required when `kind` is [`DN_STANDARD_TEXT`] or [`DN_STANDARD_BYTES`]), and
    /// whichever active payload bytes or scalar fields `kind` (and `len <= 64` for
    /// [`DN_STANDARD_TEXT`] / [`DN_STANDARD_BYTES`]) selects.
    pub(crate) unsafe fn decode_ptr(ptr: *const Self) -> Result<StandardValue, CipError> {
        // SAFETY: Caller guarantees `ptr` is non-null, aligned, and points to `DnStandardValue`.
        let kind_ptr = unsafe { &raw const (*ptr).kind };
        // SAFETY: `kind_ptr` points to initialized `kind` by caller contract.
        let kind = unsafe { kind_ptr.read() };
        // SAFETY: `ptr` points to `DnStandardValue`; `&raw const (*ptr).data` stays in bounds.
        let data_ptr = unsafe { &raw const (*ptr).data };
        // All `DnStandardPayload` `#[repr(C)]` union variants start at offset 0 (`data_ptr`).
        match kind {
            DN_STANDARD_BOOL => {
                // SAFETY: `kind == DN_STANDARD_BOOL` selects initialized `bool_val` (`u8`) at offset 0.
                let raw = unsafe { data_ptr.cast::<u8>().read() };
                match raw {
                    0 => Ok(StandardValue::Bool(false)),
                    1 => Ok(StandardValue::Bool(true)),
                    _ => Err(CipError::InvalidAttributeValue),
                }
            }
            DN_STANDARD_USINT => {
                // SAFETY: `kind == DN_STANDARD_USINT` selects initialized `usint_val` (`u8`).
                let v = unsafe { data_ptr.cast::<u8>().read() };
                Ok(StandardValue::Usint(v))
            }
            DN_STANDARD_UINT => {
                // SAFETY: `kind == DN_STANDARD_UINT` selects initialized `uint_val` (`u16`).
                let v = unsafe { data_ptr.cast::<u16>().read_unaligned() };
                Ok(StandardValue::Uint(v))
            }
            DN_STANDARD_UDINT => {
                // SAFETY: `kind == DN_STANDARD_UDINT` selects initialized `udint_val` (`u32`).
                let v = unsafe { data_ptr.cast::<u32>().read_unaligned() };
                Ok(StandardValue::Udint(v))
            }
            DN_STANDARD_INT => {
                // SAFETY: `kind == DN_STANDARD_INT` selects initialized `int_val` (`i16`).
                let v = unsafe { data_ptr.cast::<i16>().read_unaligned() };
                Ok(StandardValue::Int(v))
            }
            DN_STANDARD_DINT => {
                // SAFETY: `kind == DN_STANDARD_DINT` selects initialized `dint_val` (`i32`).
                let v = unsafe { data_ptr.cast::<i32>().read_unaligned() };
                Ok(StandardValue::Dint(v))
            }
            DN_STANDARD_REAL => {
                // SAFETY: `kind == DN_STANDARD_REAL` selects initialized `real_val` (`f32`).
                let v = unsafe { data_ptr.cast::<f32>().read_unaligned() };
                if !v.is_finite() {
                    return Err(CipError::InvalidAttributeValue);
                }
                Ok(StandardValue::Real(canonical_real(v)))
            }
            DN_STANDARD_TEXT => {
                // SAFETY: Caller guarantees `len` and `bytes[..len]` are initialized when `len <= 64`.
                let (buf, byte_len) = unsafe { Self::decode_bytes_slice(ptr, data_ptr)? };
                let slice = buf.get(..byte_len).ok_or(CipError::InvalidAttributeValue)?;
                let text =
                    core::str::from_utf8(slice).map_err(|_err| CipError::InvalidAttributeValue)?;
                Ok(StandardValue::ShortString(ShortText::try_new(text)?))
            }
            DN_STANDARD_EXCEPTION_DETAIL => {
                let detail_ptr = data_ptr.cast::<DnExceptionDetail>();
                // SAFETY: `detail_ptr` points to initialized `exception_detail` inside `data_ptr`.
                let common_ptr = unsafe { &raw const (*detail_ptr).common };
                // SAFETY: `common` is initialized by caller contract.
                let common = unsafe { common_ptr.read() };
                // SAFETY: `detail_ptr` points to `DnExceptionDetail`.
                let device_ptr = unsafe { &raw const (*detail_ptr).device };
                // SAFETY: `device` is initialized by caller contract.
                let device = unsafe { device_ptr.read() };
                // SAFETY: `detail_ptr` points to `DnExceptionDetail`.
                let mfg_ptr = unsafe { &raw const (*detail_ptr).manufacturer };
                // SAFETY: `manufacturer` is initialized by caller contract.
                let manufacturer = unsafe { mfg_ptr.read() };
                Ok(StandardValue::ExceptionDetail(ExceptionDetail {
                    common,
                    device,
                    manufacturer,
                }))
            }
            DN_STANDARD_GAS_FULL_SCALE => {
                // Read `amount` and `units` individually so 2-byte tail padding is never read.
                let fs_ptr = data_ptr.cast::<DnGasFullScale>();
                // SAFETY: `fs_ptr` points to `DnGasFullScale` inside `data_ptr`.
                let amount_ptr = unsafe { &raw const (*fs_ptr).amount };
                // SAFETY: `amount` is initialized by caller contract.
                let amount = unsafe { amount_ptr.read_unaligned() };
                // SAFETY: `fs_ptr` points to `DnGasFullScale`.
                let units_ptr = unsafe { &raw const (*fs_ptr).units };
                // SAFETY: `units` is initialized by caller contract.
                let units = unsafe { units_ptr.read_unaligned() };
                if !amount.is_finite() {
                    return Err(CipError::InvalidAttributeValue);
                }
                Ok(StandardValue::GasFullScale(GasFullScale::new(
                    canonical_real(amount),
                    units,
                )))
            }
            DN_STANDARD_BYTES => {
                // SAFETY: Caller guarantees `len` and `bytes[..len]` are initialized when `len <= 64`.
                let (buf, byte_len) = unsafe { Self::decode_bytes_slice(ptr, data_ptr)? };
                let slice = buf.get(..byte_len).ok_or(CipError::InvalidAttributeValue)?;
                StandardValue::bytes(slice)
            }
            _ => Err(CipError::InvalidAttributeValue),
        }
    }
}

impl TryFrom<StandardValue> for DnStandardValue {
    type Error = CipError;

    fn try_from(value: StandardValue) -> Result<Self, Self::Error> {
        Self::from_standard(value)
    }
}

/// Summary record emitted for each active S-Gas Calibration (`0x34`) instance (`dn_gas_calibration_entry_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DnGasCalibrationEntry {
    /// 1-based S-Gas Calibration (`0x34`) instance ID.
    pub instance_id: u16,
    /// Attribute `3` (`Gas_Standard_Number`, `UINT`): SEMI E52 standard gas code.
    pub gas_standard_number: u16,
    /// S-Analog Sensor bound to the slot (attribute 4). Zero is unassigned.
    /// The highest supported sensor instance is 1 for MFC or 3 for EMFC.
    pub valid_sensor_instance: u16,
}

/// Visitor sink invoked once per active gas calibration slot inside [`DnVisitGasCalibrationsFn`].
pub type DnGasCalibrationVisitFn =
    unsafe extern "C" fn(visit_ctx: *mut c_void, entry: *const DnGasCalibrationEntry);

/// Callback enumerating S-Gas Calibration (`0x34`) slots for `0x34/0/0x4B` (`Get_All_Instances`).
///
/// Call `visit(visit_ctx, &entry)` once per active calibration slot and return
/// `DN_CIP_STATUS_SUCCESS` (`0`). This list also drives instance lookups and
/// attributes 3 and 4. An empty enumeration means there are no instances.
/// With no callback, the profile falls back to instance 1.
///
/// Call the visitor synchronously and serially with the supplied context.
/// Never retain the visitor or its context. Each entry must be readable and
/// initialized for the duration of the visitor call.
pub type DnVisitGasCalibrationsFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        visit: DnGasCalibrationVisitFn,
        visit_ctx: *mut c_void,
    ) -> DnCipStatus,
>;

/// S-Analog Sensor (`0x31`) calibration service arguments (`dn_sensor_calibration_t`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DnSensorCalibration {
    /// Target S-Analog Sensor (`0x31`) instance ID.
    pub instance_id: u16,
    /// CIP service code (`DN_SEMI_SENSOR_SVC_ZERO_ADJUST = 0x4B` or `DN_SEMI_SENSOR_SVC_GAIN_ADJUST = 0x4C`).
    pub service: u8,
    /// Target value encoding (`DN_CAL_TARGET_NONE`, `DN_CAL_TARGET_INT`, or `DN_CAL_TARGET_REAL`).
    pub target_kind: u8,
    /// `INT` calibration target when `target_kind == DN_CAL_TARGET_INT`; `0` otherwise.
    pub int_val: i16,
    /// Explicit padding bytes for C ABI alignment (always `0`).
    pub reserved: u16,
    /// Finite `REAL` calibration target when `target_kind == DN_CAL_TARGET_REAL`; `0.0` otherwise.
    pub real_val: f32,
}

impl TryFrom<SensorCalibrationCommand> for DnSensorCalibration {
    type Error = CipError;

    fn try_from(command: SensorCalibrationCommand) -> Result<Self, Self::Error> {
        let (instance_id, service, target) = match command {
            SensorCalibrationCommand::ZeroAdjust { instance, target } => {
                (instance, s_service::SENSOR_ZERO_ADJUST, target)
            }
            SensorCalibrationCommand::GainAdjust { instance, target } => {
                (instance, s_service::SENSOR_GAIN_ADJUST, Some(target))
            }
            _ => return Err(CipError::ServiceNotSupported),
        };
        match target {
            None => Ok(Self {
                instance_id,
                service,
                target_kind: DN_CAL_TARGET_NONE,
                int_val: 0,
                reserved: 0,
                real_val: 0.0,
            }),
            Some(SensorCalibrationValue::Int(val)) => Ok(Self {
                instance_id,
                service,
                target_kind: DN_CAL_TARGET_INT,
                int_val: val,
                reserved: 0,
                real_val: 0.0,
            }),
            Some(SensorCalibrationValue::Real(val)) => {
                if !val.is_finite() {
                    return Err(CipError::InvalidAttributeValue);
                }
                Ok(Self {
                    instance_id,
                    service,
                    target_kind: DN_CAL_TARGET_REAL,
                    int_val: 0,
                    reserved: 0,
                    real_val: val,
                })
            }
            Some(_) => Err(CipError::InvalidAttributeValue),
        }
    }
}

/// Callback applying an `INT` setpoint, override, or valve command.
pub type DnApplyIntOutputsFn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, update: *const DnIntOutputUpdate) -> DnCipStatus>;
/// Callback applying a `REAL` setpoint, override, or valve command.
pub type DnApplyRealOutputsFn = Option<
    unsafe extern "C" fn(ctx: *mut c_void, update: *const DnRealOutputUpdate) -> DnCipStatus,
>;
/// Callback reading an optional standard S-series (`0x30..=0x34`) attribute.
///
/// On success initialize `kind` and the corresponding active union field.
/// For text or bytes also set `len` and initialize exactly that prefix. Unused
/// union bytes and padding are ignored. Do not retain the output pointer.
pub type DnReadStandardFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        key: DnStandardKey,
        value: *mut MaybeUninit<DnStandardValue>,
    ) -> DnCipStatus,
>;
/// Callback writing an optional standard S-series (`0x30..=0x34`) attribute.
///
/// Inspect `kind` before reading the matching union field. The borrowed
/// pointer expires at return. Report failure before committing any partial update.
pub type DnWriteStandardFn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        key: DnStandardKey,
        value: *const DnStandardValue,
    ) -> DnCipStatus,
>;
/// Callback querying the current S-Device Supervisor (`0x30/1/11`) state (`DN_SEMI_DEV_STATUS_*`).
/// If omitted, `read_standard` may supply Device Status. Without either reader
/// the profile tracks successful commands and I/O transitions. A read failure
/// such as `DN_CIP_STATUS_RESOURCE_UNAVAILABLE` inhibits command and output writes.
pub type DnSupervisorStateFn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, state: *mut u8) -> DnCipStatus>;
/// Callback executing an S-Device Supervisor (`0x30`) service (`DN_SEMI_SUP_SVC_*`).
/// `next_state` is the immediate transition from CIP Table 5A-35.12. Report
/// completion of self-test separately through the supervisor state reader.
pub type DnSupervisorCommandFn = Option<
    unsafe extern "C" fn(ctx: *mut c_void, service: u8, test_id: u8, next_state: u8) -> DnCipStatus,
>;
/// Callback notified of a transition on valid I/O data, watchdog timeout or close
/// (`DN_SEMI_DEV_STATUS_*`). Opening a connection does not start execution.
/// Supply a state reader to account for device-controlled transitions and faults.
pub type DnSupervisorIoStateFn = Option<unsafe extern "C" fn(ctx: *mut c_void, next_state: u8)>;
/// Callback executing an S-Analog Sensor (`0x31`) `Zero_Adjust` or `Gain_Adjust` calibration command.
pub type DnCalibrateSensorFn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, cmd: *const DnSensorCalibration) -> DnCipStatus>;

#[cfg(feature = "custom-objects")]
const VENDOR_SPEC_PLACEHOLDER: VendorAssemblySpec =
    match VendorAssemblySpec::try_new(VendorAssemblySpec::MIN_INSTANCE, IoDirection::Produced, 1) {
        Ok(spec) => spec,
        Err(_) => panic!("placeholder vendor assembly spec must be valid"),
    };

#[cfg(feature = "custom-objects")]
#[derive(Clone, Copy)]
pub(crate) struct VendorAssemblyTable {
    ctx: *mut c_void,
    specs: [VendorAssemblySpec; DN_MAX_CUSTOM_ASSEMBLIES],
    len: u8,
    locked: bool,
    read_cb: DnReadAssemblyFn,
    write_cb: DnWriteAssemblyFn,
}

#[cfg(feature = "custom-objects")]
impl Default for VendorAssemblyTable {
    fn default() -> Self {
        Self {
            ctx: ptr::null_mut(),
            specs: [VENDOR_SPEC_PLACEHOLDER; DN_MAX_CUSTOM_ASSEMBLIES],
            len: 0,
            locked: false,
            read_cb: None,
            write_cb: None,
        }
    }
}

#[cfg(feature = "custom-objects")]
impl VendorAssemblyTable {
    pub(crate) const fn is_locked(&self) -> bool {
        self.locked
    }

    pub(crate) fn lock(&mut self) {
        self.locked = true;
    }

    pub(crate) fn is_vendor_instance(instance: u16) -> bool {
        (VendorAssemblySpec::MIN_INSTANCE..=VendorAssemblySpec::MAX_INSTANCE).contains(&instance)
    }

    /// Converts validated generic assembly descriptors into an MFC/EMFC vendor (`100..=199`) table.
    pub(crate) fn try_from_generic(source: &GenericAssemblies) -> Result<Self, DnStatus> {
        let mut table = Self::default();
        let entries = source.as_slice();
        if entries.is_empty() {
            return Ok(table);
        }
        for (idx, entry) in entries.iter().enumerate() {
            let Ok(byte_len) = u8::try_from(entry.byte_len_u16()) else {
                return Err(DN_INVALID);
            };
            let Ok(spec) =
                VendorAssemblySpec::try_new(entry.instance(), entry.direction(), byte_len)
            else {
                return Err(DN_INVALID);
            };
            let slot = table.specs.get_mut(idx).ok_or(DN_INVALID)?;
            *slot = spec;
        }
        table.ctx = source.ctx();
        table.len = u8::try_from(entries.len()).map_err(|_err| DN_INVALID)?;
        table.read_cb = source.read_cb();
        table.write_cb = source.write_cb();
        Ok(table)
    }

    pub(crate) fn as_slice(&self) -> &[VendorAssemblySpec] {
        self.specs.get(..usize::from(self.len)).unwrap_or(&[])
    }

    pub(crate) fn read(&self, instance: u16, output: &mut [u8]) -> Result<usize, CipError> {
        let read = self.read_cb.ok_or(CipError::ObjectDoesNotExist)?;
        let out_ptr = if output.is_empty() {
            ptr::null_mut()
        } else {
            output.as_mut_ptr()
        };
        let mut written = 0usize;
        // SAFETY: Callback pointer and `self.ctx` remain valid until replaced or `dn_device_deinit`;
        // `out_ptr` matches `output` (or `NULL` when empty) and `&raw mut written` is a local `usize`.
        let status = unsafe { read(self.ctx, instance, out_ptr, output.len(), &raw mut written) };
        cip_status_result(status)?;
        if written > output.len() {
            return Err(CipError::ReplyDataTooLarge);
        }
        Ok(written)
    }

    pub(crate) fn write(&self, instance: u16, data: &[u8]) -> Result<(), CipError> {
        let write = self.write_cb.ok_or(CipError::ObjectDoesNotExist)?;
        let data_ptr = if data.is_empty() {
            ptr::null()
        } else {
            data.as_ptr()
        };
        // SAFETY: Callback pointer and `self.ctx` remain valid until replaced or `dn_device_deinit`;
        // `data_ptr` points to `data.len()` initialized bytes (or `NULL` when empty).
        let status = unsafe { write(self.ctx, instance, data_ptr, data.len()) };
        cip_status_result(status)
    }
}

pub(crate) fn cip_status_result(code: DnCipStatus) -> Result<(), CipError> {
    if code == 0 {
        Ok(())
    } else {
        Err(CipError::from_code(code).unwrap_or(CipError::VendorSpecificError))
    }
}

/// Validates the override code before passing a flow snapshot to the profile.
impl TryFrom<DnFlowIntInputs> for IntInputs {
    type Error = CipError;

    fn try_from(raw: DnFlowIntInputs) -> Result<Self, Self::Error> {
        Ok(Self {
            status: ExceptionStatus::from_bits(raw.status),
            flow: raw.flow,
            setpoint: raw.setpoint,
            valve: raw.valve,
            override_mode: ValveOverride::try_from(raw.override_mode)?,
            upstream: None,
        })
    }
}

/// Rejects non-finite sensor or actuator data and invalid override codes.
impl TryFrom<DnFlowRealInputs> for RealInputs {
    type Error = CipError;

    fn try_from(raw: DnFlowRealInputs) -> Result<Self, Self::Error> {
        if !raw.flow.is_finite() || !raw.setpoint.is_finite() || !raw.valve.is_finite() {
            return Err(CipError::InvalidAttributeValue);
        }
        Ok(Self {
            status: ExceptionStatus::from_bits(raw.status),
            flow: raw.flow,
            setpoint: raw.setpoint,
            valve: raw.valve,
            override_mode: ValveOverride::try_from(raw.override_mode)?,
            upstream: None,
        })
    }
}

struct GasVisitor<'a> {
    sink: &'a mut dyn FnMut(GasCalibrationEntry),
}

/// C callback trampoline bridging [`DnGasCalibrationVisitFn`] to [`GasVisitor`].
///
/// # Safety
///
/// - If non-null, `visit_ctx` must point to a live, uniquely borrowed [`GasVisitor`] on the stack
///   of the synchronous `visit_gas_calibrations` call and must not be retained past its return.
/// - If non-null and aligned, `entry` must point to a valid, readable [`DnGasCalibrationEntry`]
///   for the duration of this call.
unsafe extern "C" fn gas_visit_trampoline(
    visit_ctx: *mut c_void,
    entry: *const DnGasCalibrationEntry,
) {
    if visit_ctx.is_null() || !valid(entry) {
        return;
    }
    // SAFETY: `entry` was validated non-null and aligned and points to a readable `DnGasCalibrationEntry`.
    let raw = unsafe { entry.read() };
    // SAFETY: `visit_ctx` points to a stack-local `GasVisitor` for the duration of the synchronous
    // `visit_gas_calibrations` call.
    let visitor = unsafe { &mut *visit_ctx.cast::<GasVisitor<'_>>() };
    (visitor.sink)(GasCalibrationEntry {
        instance: raw.instance_id,
        gas_standard_number: raw.gas_standard_number,
        valid_sensor_instance: raw.valid_sensor_instance,
    });
}

/// The two operations of a process representation are registered together.
/// Only a successfully validated pair can reach a live profile.
struct ProcessCallbacks<I, O> {
    read: unsafe extern "C" fn(*mut c_void, *mut I) -> DnCipStatus,
    apply: unsafe extern "C" fn(*mut c_void, *const O) -> DnCipStatus,
}

impl<I: Default, O> ProcessCallbacks<I, O> {
    /// # Safety
    /// The context and callback must belong to the same live registration.
    /// The callback must not retain the temporary output pointer.
    unsafe fn read(&self, ctx: *mut c_void) -> Result<I, CipError> {
        let mut raw = I::default();
        // SAFETY: The caller supplies the matching registration. The callback
        // receives a uniquely borrowed, initialized snapshot for this call.
        let status = unsafe { (self.read)(ctx, &raw mut raw) };
        cip_status_result(status)?;
        Ok(raw)
    }
}

/// The concrete input types bind the C layout at compile time. INT is always
/// available and REAL has a single presence bit for both callbacks.
pub(crate) struct ProfileBackend<I, R> {
    ctx: *mut c_void,
    int: ProcessCallbacks<I, DnIntOutputUpdate>,
    real: Option<ProcessCallbacks<R, DnRealOutputUpdate>>,
    read_standard: DnReadStandardFn,
    write_standard: DnWriteStandardFn,
    visit_gas_calibrations: DnVisitGasCalibrationsFn,
    supervisor_state: DnSupervisorStateFn,
    supervisor_command: DnSupervisorCommandFn,
    supervisor_io_state: DnSupervisorIoStateFn,
    calibrate_sensor: DnCalibrateSensorFn,
    #[cfg(feature = "custom-objects")]
    vendor_assemblies: VendorAssemblyTable,
}

// Keep both public repr(C) definitions explicit for cbindgen. This private
// adapter checks the common names and the two distinct C callback ABIs.
macro_rules! bind_profile {
    ($hooks:ty, $int:ty, $real:ty) => {
        impl ProfileBackend<$int, $real> {
            /// # Safety
            /// Each registered callback and context must remain valid until
            /// deinitialization. No callback may retain borrowed buffers, unwind
            /// or transfer control out of the Rust call stack.
            pub(super) unsafe fn bind(
                hooks: $hooks,
            ) -> Result<(Self, DeviceCapabilities), DnStatus> {
                if hooks.capabilities & !DN_PROFILE_CAP_VALID_MASK != 0 {
                    return Err(DN_INVALID);
                }
                let int = ProcessCallbacks {
                    read: hooks.read_int_inputs.ok_or(DN_INVALID)?,
                    apply: hooks.apply_int_outputs.ok_or(DN_INVALID)?,
                };
                let mut caps = DeviceCapabilities::from_bits_truncate(hooks.capabilities);
                let real = match (hooks.read_real_inputs, hooks.apply_real_outputs) {
                    (Some(read), Some(apply)) => {
                        caps = caps.with_real();
                        Some(ProcessCallbacks { read, apply })
                    }
                    (None, None) if !caps.supports_real() => None,
                    _ => return Err(DN_INVALID),
                };
                let backend = Self {
                    ctx: hooks.ctx,
                    int,
                    real,
                    read_standard: hooks.read_standard,
                    write_standard: hooks.write_standard,
                    visit_gas_calibrations: hooks.visit_gas_calibrations,
                    supervisor_state: hooks.supervisor_state,
                    supervisor_command: hooks.supervisor_command,
                    supervisor_io_state: hooks.supervisor_io_state,
                    calibrate_sensor: hooks.calibrate_sensor,
                    #[cfg(feature = "custom-objects")]
                    vendor_assemblies: VendorAssemblyTable::default(),
                };
                Ok((backend, caps))
            }
        }
    };
}

#[cfg(feature = "mfc")]
bind_profile!(super::mfc::DnMfcHooks, DnFlowIntInputs, DnFlowRealInputs);
#[cfg(feature = "emfc")]
bind_profile!(
    super::emfc::DnEmfcHooks,
    super::emfc::DnEmfcIntInputs,
    super::emfc::DnEmfcRealInputs
);

#[cfg(feature = "custom-objects")]
impl<I, R> ProfileBackend<I, R> {
    pub(super) fn vendor_table_mut(&mut self) -> &mut VendorAssemblyTable {
        &mut self.vendor_assemblies
    }
}

impl<I, R> SemiconductorDevice for ProfileBackend<I, R>
where
    I: Default + TryInto<IntInputs, Error = CipError>,
    R: Default + TryInto<RealInputs, Error = CipError>,
{
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        // SAFETY: bind paired this reader with self.ctx until deinitialization.
        unsafe { self.int.read(self.ctx) }?.try_into()
    }

    fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
        let raw = DnIntOutputUpdate::from(command);
        // SAFETY: bind established the callback lifetime. The update is borrowed
        // only during this synchronous callback.
        let status = unsafe { (self.int.apply)(self.ctx, &raw const raw) };
        cip_status_result(status)
    }

    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        let real = self.real.as_ref().ok_or(CipError::AttributeNotSupported)?;
        // SAFETY: bind paired this reader with self.ctx until deinitialization.
        unsafe { real.read(self.ctx) }?.try_into()
    }

    fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
        let real = self.real.as_ref().ok_or(CipError::AttributeNotSupported)?;
        let raw = DnRealOutputUpdate::from(command);
        // SAFETY: bind established the callback lifetime. The update is borrowed
        // only during this synchronous callback.
        let status = unsafe { (real.apply)(self.ctx, &raw const raw) };
        cip_status_result(status)
    }

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        let read = self.read_standard.ok_or(CipError::AttributeNotSupported)?;
        let key = DnStandardKey::try_from(path)?;
        let mut out = MaybeUninit::new(DnStandardValue::zeroed());
        // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`;
        // `&raw mut out` points to a valid, zero-initialized `MaybeUninit<DnStandardValue>`.
        let status = unsafe { read(self.ctx, key, &raw mut out) };
        cip_status_result(status)?;
        // SAFETY: Callback returned `DN_CIP_STATUS_SUCCESS` and wrote `kind` (and active payload);
        // `decode_ptr` reads only the active bytes/fields without touching uninit tail/padding.
        unsafe { DnStandardValue::decode_ptr(out.as_ptr()) }
    }

    fn write_standard(&mut self, path: ObjectPath, value: StandardValue) -> Result<(), CipError> {
        let write = self.write_standard.ok_or(CipError::AttributeNotSupported)?;
        let key = DnStandardKey::try_from(path)?;
        let raw = DnStandardValue::try_from(value)?;
        // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`;
        // `&raw const raw` points to an initialized `DnStandardValue` for the synchronous call.
        let status = unsafe { write(self.ctx, key, &raw const raw) };
        cip_status_result(status)
    }

    fn visit_gas_calibrations(
        &self,
        visit: &mut dyn FnMut(GasCalibrationEntry),
    ) -> Result<bool, CipError> {
        let Some(callback) = self.visit_gas_calibrations else {
            return Ok(false);
        };
        let mut visitor = GasVisitor { sink: visit };
        let visit_ctx = (&raw mut visitor).cast::<c_void>();
        // SAFETY: `callback` and `self.ctx` remain valid until `dn_device_deinit`;
        // `visit_ctx` points to the stack-local `sink` fat pointer for this synchronous call.
        let status = unsafe { callback(self.ctx, gas_visit_trampoline, visit_ctx) };
        cip_status_result(status)?;
        Ok(true)
    }

    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        let read = self
            .supervisor_state
            .ok_or(CipError::AttributeNotSupported)?;
        let mut raw = 0u8;
        // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`;
        // `&raw mut raw` is a valid local byte for the duration of the synchronous call.
        let status = unsafe { read(self.ctx, &raw mut raw) };
        cip_status_result(status)?;
        SupervisorState::try_from(raw)
    }

    fn supervisor_event_with_state(
        &mut self,
        _event: SupervisorEvent,
        target: Option<SupervisorState>,
    ) {
        if let (Some(notify), Some(next)) = (self.supervisor_io_state, target) {
            // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`.
            unsafe { notify(self.ctx, next.as_u8()) };
        }
    }

    fn supervisor_command_with_state(
        &mut self,
        command: SupervisorCommand,
        target: SupervisorState,
    ) -> Result<(), CipError> {
        let send = self
            .supervisor_command
            .ok_or(CipError::ServiceNotSupported)?;
        let (service, test_id) = match command {
            SupervisorCommand::Reset => (s_service::SUPERVISOR_RESET, 0),
            SupervisorCommand::Start => (s_service::SUPERVISOR_START, 0),
            SupervisorCommand::Stop => (s_service::SUPERVISOR_STOP, 0),
            SupervisorCommand::Abort => (s_service::SUPERVISOR_ABORT, 0),
            SupervisorCommand::Recover => (s_service::SUPERVISOR_RECOVER, 0),
            SupervisorCommand::PerformDiagnostics(id) => {
                (s_service::SUPERVISOR_PERFORM_DIAGNOSTICS, id)
            }
            _ => return Err(CipError::ServiceNotSupported),
        };
        // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`.
        let status = unsafe { send(self.ctx, service, test_id, target.as_u8()) };
        cip_status_result(status)
    }

    fn calibrate_sensor(&mut self, command: SensorCalibrationCommand) -> Result<(), CipError> {
        let cb = self.calibrate_sensor.ok_or(CipError::ServiceNotSupported)?;
        let raw = DnSensorCalibration::try_from(command)?;
        // SAFETY: Callback pointer and `self.ctx` remain valid until `dn_device_deinit`;
        // `&raw const raw` is a valid initialized `DnSensorCalibration`.
        let status = unsafe { cb(self.ctx, &raw const raw) };
        cip_status_result(status)
    }

    #[cfg(feature = "custom-objects")]
    fn vendor_assemblies(&self) -> &[VendorAssemblySpec] {
        self.vendor_assemblies.as_slice()
    }

    #[cfg(feature = "custom-objects")]
    fn read_vendor_assembly(&self, instance: u16, output: &mut [u8]) -> Result<usize, CipError> {
        self.vendor_assemblies.read(instance, output)
    }

    #[cfg(feature = "custom-objects")]
    fn write_vendor_assembly(&mut self, instance: u16, data: &[u8]) -> Result<(), CipError> {
        self.vendor_assemblies.write(instance, data)
    }
}
