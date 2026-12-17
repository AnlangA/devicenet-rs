//! CIP Semiconductor Assembly (`0x04`) layouts, validated vendor descriptors, and wire codecs.
//!
//! Centralizes standard MFC/EMFC Assembly (`0x04`) layout descriptors ([`AssemblyLayout`]),
//! validated vendor assembly descriptors ([`VendorAssemblySpec`]), `INT`/`REAL` pair validation,
//! and zero-allocation little-endian encoders and decoders per CIP Vol. 1 Ed. 3.37 §5A-5,
//! §6-29, and §6-39.

use core::num::NonZeroU16;

use devicenet_core::objects::write_value;
use devicenet_core::{AssemblyEndpoint, CipError, IoAssemblyPair, IoDirection, IoMapping};

#[cfg(feature = "host-codec")]
use crate::ExceptionStatus;
use crate::numeric::{DataType, canonical_real, decode_f32, encode_f32};
use crate::protocol::assembly;
use crate::standard::{ProfileKind, decode_array};
use crate::{
    DeviceCapabilities, IntInputs, IntOutputCommand, RealInputs, RealOutputCommand, ValveOverride,
};
#[cfg(feature = "host-codec")]
use crate::{IntUpstream, RealUpstream};

/// Supported standard Assembly (`0x04`) layout descriptor.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssemblyLayout {
    /// Input Assembly `2` (`3` bytes, `INT`): `[status: u8, flow: i16]`.
    Input2,
    /// Input Assembly `6` (`8` bytes, `INT`): `[status: u8, flow: i16, setpoint: i16, override: u8, valve: i16]`.
    Input6,
    /// Input Assembly `14` (`5` bytes, `REAL`): `[status: u8, flow: f32]`.
    Input14,
    /// Input Assembly `18` (`14` bytes, `REAL`): `[status: u8, flow: f32, setpoint: f32, override: u8, valve: f32]`.
    Input18,
    /// EMFC Input Assembly `21` (`7` bytes, `INT`): `[status: u8, flow: i16, pressure: i16, temperature: i16]`.
    Input21,
    /// EMFC Input Assembly `23` (`13` bytes, `REAL`): `[status: u8, flow: f32, pressure: f32, temperature: f32]`.
    Input23,
    /// Output Assembly `7` (`2` bytes, `INT`): `[setpoint: i16]`.
    Output7,
    /// Output Assembly `8` (`3` bytes, `INT`): `[override: u8, setpoint: i16]`.
    Output8,
    /// Output Assembly `19` (`4` bytes, `REAL`): `[setpoint: f32]`.
    Output19,
    /// Output Assembly `20` (`5` bytes, `REAL`): `[override: u8, setpoint: f32]`.
    Output20,
}

impl AssemblyLayout {
    pub(crate) const ALL: [Self; 10] = [
        Self::Input2,
        Self::Input6,
        Self::Output7,
        Self::Output8,
        Self::Input14,
        Self::Input18,
        Self::Output19,
        Self::Output20,
        Self::Input21,
        Self::Input23,
    ];

    /// Returns the CIP Assembly instance number.
    #[must_use]
    pub const fn instance(self) -> u16 {
        match self {
            Self::Input2 => assembly::INPUT_2,
            Self::Input6 => assembly::INPUT_6,
            Self::Input14 => assembly::INPUT_14,
            Self::Input18 => assembly::INPUT_18,
            Self::Input21 => assembly::INPUT_21,
            Self::Input23 => assembly::INPUT_23,
            Self::Output7 => assembly::OUTPUT_7,
            Self::Output8 => assembly::OUTPUT_8,
            Self::Output19 => assembly::OUTPUT_19,
            Self::Output20 => assembly::OUTPUT_20,
        }
    }

    /// Returns the fixed byte size reported by Assembly Attribute `4` (`Size`).
    #[must_use]
    pub const fn byte_len(self) -> usize {
        self.byte_len_u16() as usize
    }

    /// Returns the fixed byte size as a CIP `UINT` (`u16`) without narrowing casts.
    #[must_use]
    pub const fn byte_len_u16(self) -> u16 {
        match self {
            Self::Input2 => assembly::LEN_INPUT_2 as u16,
            Self::Input6 => assembly::LEN_INPUT_6 as u16,
            Self::Input14 => assembly::LEN_INPUT_14 as u16,
            Self::Input18 => assembly::LEN_INPUT_18 as u16,
            Self::Input21 => assembly::LEN_INPUT_21 as u16,
            Self::Input23 => assembly::LEN_INPUT_23 as u16,
            Self::Output7 => assembly::LEN_OUTPUT_7 as u16,
            Self::Output8 => assembly::LEN_OUTPUT_8 as u16,
            Self::Output19 => assembly::LEN_OUTPUT_19 as u16,
            Self::Output20 => assembly::LEN_OUTPUT_20 as u16,
        }
    }

    /// Returns the validated [`AssemblyEndpoint`] for this layout.
    #[must_use]
    pub const fn endpoint(self) -> AssemblyEndpoint {
        const fn nz(value: u16) -> NonZeroU16 {
            match NonZeroU16::new(value) {
                Some(v) => v,
                None => panic!("standard assembly instance and byte length must be non-zero"),
            }
        }
        match self {
            Self::Input2 => AssemblyEndpoint::from_non_zero(
                const { nz(assembly::INPUT_2) },
                const { nz(assembly::LEN_INPUT_2 as u16) },
            ),
            Self::Input6 => AssemblyEndpoint::from_non_zero(
                const { nz(assembly::INPUT_6) },
                const { nz(assembly::LEN_INPUT_6 as u16) },
            ),
            Self::Input14 => AssemblyEndpoint::from_non_zero(
                const { nz(assembly::INPUT_14) },
                const { nz(assembly::LEN_INPUT_14 as u16) },
            ),
            Self::Input18 => AssemblyEndpoint::from_non_zero(
                const { nz(assembly::INPUT_18) },
                const { nz(assembly::LEN_INPUT_18 as u16) },
            ),
            Self::Input21 => AssemblyEndpoint::from_non_zero(
                const { nz(assembly::INPUT_21) },
                const { nz(assembly::LEN_INPUT_21 as u16) },
            ),
            Self::Input23 => AssemblyEndpoint::from_non_zero(
                const { nz(assembly::INPUT_23) },
                const { nz(assembly::LEN_INPUT_23 as u16) },
            ),
            Self::Output7 => AssemblyEndpoint::from_non_zero(
                const { nz(assembly::OUTPUT_7) },
                const { nz(assembly::LEN_OUTPUT_7 as u16) },
            ),
            Self::Output8 => AssemblyEndpoint::from_non_zero(
                const { nz(assembly::OUTPUT_8) },
                const { nz(assembly::LEN_OUTPUT_8 as u16) },
            ),
            Self::Output19 => AssemblyEndpoint::from_non_zero(
                const { nz(assembly::OUTPUT_19) },
                const { nz(assembly::LEN_OUTPUT_19 as u16) },
            ),
            Self::Output20 => AssemblyEndpoint::from_non_zero(
                const { nz(assembly::OUTPUT_20) },
                const { nz(assembly::LEN_OUTPUT_20 as u16) },
            ),
        }
    }

    /// Returns the numeric representation ([`DataType::Int`] or [`DataType::Real`]) of this layout.
    #[must_use]
    pub const fn data_type(self) -> DataType {
        if self.is_real() {
            DataType::Real
        } else {
            DataType::Int
        }
    }

    /// Returns the I/O direction ([`IoDirection::Produced`] or [`IoDirection::Consumed`]).
    #[must_use]
    pub const fn direction(self) -> IoDirection {
        if self.is_output() {
            IoDirection::Consumed
        } else {
            IoDirection::Produced
        }
    }

    /// Returns `true` if this assembly carries `REAL` (`0xCA`) process values.
    #[must_use]
    pub const fn is_real(self) -> bool {
        matches!(
            self,
            Self::Input14 | Self::Input18 | Self::Input23 | Self::Output19 | Self::Output20
        )
    }

    /// Returns `true` if this assembly is a consuming (output) assembly.
    #[must_use]
    pub const fn is_output(self) -> bool {
        matches!(
            self,
            Self::Output7 | Self::Output8 | Self::Output19 | Self::Output20
        )
    }

    pub(crate) const fn is_supported(
        self,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
    ) -> bool {
        match self {
            Self::Input2 | Self::Output7 => true,
            Self::Input6 | Self::Output8 => capabilities.supports_actuator(),
            Self::Input14 | Self::Output19 => capabilities.supports_real(),
            Self::Input18 | Self::Output20 => {
                capabilities.supports_real() && capabilities.supports_actuator()
            }
            Self::Input21 => matches!(profile, ProfileKind::Emfc),
            Self::Input23 => matches!(profile, ProfileKind::Emfc) && capabilities.supports_real(),
        }
    }
}

/// Visits supported standard I/O assemblies in ascending instance order.
///
/// The object dictionary and offline descriptors use the same layout filters
/// (CIP Vol. 1 Ed. 3.37 §6-29.4 and §6-39.7).
pub fn visit_standard_assemblies(
    capabilities: DeviceCapabilities,
    profile: ProfileKind,
    visit: &mut dyn FnMut(AssemblyLayout),
) {
    for layout in AssemblyLayout::ALL {
        if layout.is_supported(capabilities, profile) {
            visit(layout);
        }
    }
}

/// Validated descriptor for an application-defined vendor-specific Assembly (`0x04`, `100..=199`).
///
/// Guarantees by construction that `instance` lies in `100..=199` and `byte_len` is non-zero.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), devicenet_core::ExplicitError> {
/// use cip_semiconductor_objects::{
///     DeviceCapabilities, FlowControllerProfile, IntInputs, IntOutputCommand,
///     SemiconductorDevice, VendorAssemblySpec,
/// };
/// use devicenet_core::{CipError, IoDirection, ObjectDictionary, Request};
///
/// struct CustomEmfc {
///     specs: [VendorAssemblySpec; 1],
///     payload: [u8; 4],
/// }
///
/// impl SemiconductorDevice for CustomEmfc {
///     fn int_inputs(&self) -> Result<IntInputs, CipError> {
///         Ok(IntInputs::default())
///     }
///
///     fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
///         Ok(())
///     }
///
///     fn vendor_assemblies(&self) -> &[VendorAssemblySpec] {
///         &self.specs
///     }
///
///     fn read_vendor_assembly(&self, instance: u16, output: &mut [u8]) -> Result<usize, CipError> {
///         if instance != 100 {
///             return Err(CipError::ObjectDoesNotExist);
///         }
///         output[..4].copy_from_slice(&self.payload);
///         Ok(4)
///     }
/// }
///
/// let spec = VendorAssemblySpec::try_new(100, IoDirection::Produced, 4)?;
/// let mut profile = FlowControllerProfile::<_, 3>::new(
///     CustomEmfc {
///         specs: [spec],
///         payload: [0x10, 0x20, 0x30, 0x40],
///     },
///     DeviceCapabilities::emfc(),
/// );
/// let mut out = [0u8; 8];
/// let len = profile.dispatch(Request::get_attribute(0x04, 100, 3), &mut out)?;
/// assert_eq!(&out[..len], &[0x10, 0x20, 0x30, 0x40]);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VendorAssemblySpec {
    endpoint: AssemblyEndpoint,
    direction: IoDirection,
}

impl VendorAssemblySpec {
    /// Lowest CIP vendor-specific Assembly (`0x04`) instance ID (`100`).
    pub const MIN_INSTANCE: u16 = 100;

    /// Highest CIP vendor-specific Assembly (`0x04`) instance ID (`199`).
    pub const MAX_INSTANCE: u16 = 199;

    /// Validates and constructs a vendor Assembly (`0x04`) descriptor.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `instance` is outside `100..=199`
    /// or if `byte_len == 0`.
    pub const fn try_new(
        instance: u16,
        direction: IoDirection,
        byte_len: u8,
    ) -> Result<Self, CipError> {
        if instance < Self::MIN_INSTANCE || instance > Self::MAX_INSTANCE {
            return Err(CipError::InvalidAttributeValue);
        }
        let Some(endpoint) = AssemblyEndpoint::new(instance, byte_len as u16) else {
            return Err(CipError::InvalidAttributeValue);
        };
        Ok(Self {
            endpoint,
            direction,
        })
    }

    /// Returns the vendor Assembly (`0x04`) instance ID (`100..=199`).
    #[must_use]
    pub const fn instance(self) -> u16 {
        self.endpoint.instance()
    }

    /// Returns whether this assembly is device-produced (`Input`) or device-consumed (`Output`).
    #[must_use]
    pub const fn direction(self) -> IoDirection {
        self.direction
    }

    /// Returns the fixed non-zero wire image length in bytes (`1..=255`).
    #[must_use]
    pub const fn byte_len(self) -> u8 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "try_new constructs endpoint from u8 byte_len, so size is always 1..=255"
        )]
        {
            self.endpoint.size() as u8
        }
    }

    /// Returns the fixed wire image length as `usize`.
    #[must_use]
    pub const fn byte_len_usize(self) -> usize {
        self.endpoint.size() as usize
    }

    /// Returns the validated [`AssemblyEndpoint`] for this vendor assembly.
    #[must_use]
    pub const fn endpoint(self) -> AssemblyEndpoint {
        self.endpoint
    }
}

/// Validated I/O assembly format and endpoints for an active or proposed I/O connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct AssemblyBinding {
    /// Resolved standard numeric representation (`None` for pure-vendor or empty pairs).
    pub(crate) format: Option<DataType>,
    /// Resolved produced and consumed assembly endpoints.
    pub(crate) mapping: IoMapping,
}

pub(crate) const fn resolve_input_layout(
    instance: u16,
    capabilities: DeviceCapabilities,
    profile: ProfileKind,
) -> Option<AssemblyLayout> {
    let layout = match instance {
        assembly::INPUT_2 => AssemblyLayout::Input2,
        assembly::INPUT_6 => AssemblyLayout::Input6,
        assembly::INPUT_14 => AssemblyLayout::Input14,
        assembly::INPUT_18 => AssemblyLayout::Input18,
        assembly::INPUT_21 => AssemblyLayout::Input21,
        assembly::INPUT_23 => AssemblyLayout::Input23,
        _ => return None,
    };
    if layout.is_supported(capabilities, profile) {
        Some(layout)
    } else {
        None
    }
}

pub(crate) const fn resolve_output_layout(
    instance: u16,
    capabilities: DeviceCapabilities,
) -> Option<AssemblyLayout> {
    let layout = match instance {
        assembly::OUTPUT_7 => AssemblyLayout::Output7,
        assembly::OUTPUT_8 => AssemblyLayout::Output8,
        assembly::OUTPUT_19 => AssemblyLayout::Output19,
        assembly::OUTPUT_20 => AssemblyLayout::Output20,
        _ => return None,
    };
    if layout.is_supported(capabilities, ProfileKind::Mfc) {
        Some(layout)
    } else {
        None
    }
}

pub(crate) const fn standard_binding(
    pair: IoAssemblyPair,
    capabilities: DeviceCapabilities,
    profile: ProfileKind,
) -> Result<AssemblyBinding, CipError> {
    let in_layout = match pair.produced {
        Some(id) => match resolve_input_layout(id, capabilities, profile) {
            Some(layout) => Some(layout),
            None => return Err(CipError::InvalidAttributeValue),
        },
        None => None,
    };
    let out_layout = match pair.consumed {
        Some(id) => match resolve_output_layout(id, capabilities) {
            Some(layout) => Some(layout),
            None => return Err(CipError::InvalidAttributeValue),
        },
        None => None,
    };

    let format = match (in_layout, out_layout) {
        (Some(i), Some(o)) => {
            if i.is_real() != o.is_real() {
                return Err(CipError::InvalidAttributeValue);
            }
            Some(i.data_type())
        }
        (Some(layout), None) | (None, Some(layout)) => Some(layout.data_type()),
        (None, None) => None,
    };

    let produced = match in_layout {
        Some(i) => Some(i.endpoint()),
        None => None,
    };
    let consumed = match out_layout {
        Some(o) => Some(o.endpoint()),
        None => None,
    };

    Ok(AssemblyBinding {
        format,
        mapping: IoMapping::new(produced, consumed),
    })
}

pub(crate) fn encode_int_input_assembly(
    layout: AssemblyLayout,
    inputs: &IntInputs,
    output: &mut [u8],
) -> Result<usize, CipError> {
    match layout {
        AssemblyLayout::Input2 => {
            let [f0, f1] = inputs.flow.to_le_bytes();
            write_value(output, &[inputs.status.bits(), f0, f1])
        }
        AssemblyLayout::Input6 => {
            let [f0, f1] = inputs.flow.to_le_bytes();
            let [s0, s1] = inputs.setpoint.to_le_bytes();
            let [v0, v1] = inputs.valve.to_le_bytes();
            write_value(
                output,
                &[
                    inputs.status.bits(),
                    f0,
                    f1,
                    s0,
                    s1,
                    inputs.override_mode.as_u8(),
                    v0,
                    v1,
                ],
            )
        }
        AssemblyLayout::Input21 => {
            let upstream = inputs.upstream.unwrap_or_default();
            let [f0, f1] = inputs.flow.to_le_bytes();
            let [p0, p1] = upstream.pressure.to_le_bytes();
            let [t0, t1] = upstream.temperature.to_le_bytes();
            write_value(output, &[inputs.status.bits(), f0, f1, p0, p1, t0, t1])
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

pub(crate) fn decode_int_output_assembly(
    layout: AssemblyLayout,
    data: &[u8],
) -> Result<IntOutputCommand, CipError> {
    match layout {
        AssemblyLayout::Output7 => {
            let bytes = decode_array::<2>(data)?;
            Ok(IntOutputCommand::Setpoint(i16::from_le_bytes(bytes)))
        }
        AssemblyLayout::Output8 => {
            let [mode_raw, sp0, sp1] = decode_array::<3>(data)?;
            Ok(IntOutputCommand::OverrideAndSetpoint {
                override_mode: ValveOverride::try_from(mode_raw)?,
                setpoint: i16::from_le_bytes([sp0, sp1]),
            })
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

pub(crate) fn encode_real_input_assembly(
    layout: AssemblyLayout,
    inputs: &RealInputs,
    output: &mut [u8],
) -> Result<usize, CipError> {
    match layout {
        AssemblyLayout::Input14 => {
            if !inputs.flow.is_finite() {
                return Err(CipError::InvalidAttributeValue);
            }
            let [f0, f1, f2, f3] = canonical_real(inputs.flow).to_le_bytes();
            write_value(output, &[inputs.status.bits(), f0, f1, f2, f3])
        }
        AssemblyLayout::Input18 => {
            if !inputs.flow.is_finite() || !inputs.setpoint.is_finite() || !inputs.valve.is_finite()
            {
                return Err(CipError::InvalidAttributeValue);
            }
            let [f0, f1, f2, f3] = canonical_real(inputs.flow).to_le_bytes();
            let [s0, s1, s2, s3] = canonical_real(inputs.setpoint).to_le_bytes();
            let [v0, v1, v2, v3] = canonical_real(inputs.valve).to_le_bytes();
            write_value(
                output,
                &[
                    inputs.status.bits(),
                    f0,
                    f1,
                    f2,
                    f3,
                    s0,
                    s1,
                    s2,
                    s3,
                    inputs.override_mode.as_u8(),
                    v0,
                    v1,
                    v2,
                    v3,
                ],
            )
        }
        AssemblyLayout::Input23 => {
            let upstream = inputs.upstream.unwrap_or_default();
            if !inputs.flow.is_finite()
                || !upstream.pressure.is_finite()
                || !upstream.temperature.is_finite()
            {
                return Err(CipError::InvalidAttributeValue);
            }
            let [f0, f1, f2, f3] = canonical_real(inputs.flow).to_le_bytes();
            let [p0, p1, p2, p3] = canonical_real(upstream.pressure).to_le_bytes();
            let [t0, t1, t2, t3] = canonical_real(upstream.temperature).to_le_bytes();
            write_value(
                output,
                &[
                    inputs.status.bits(),
                    f0,
                    f1,
                    f2,
                    f3,
                    p0,
                    p1,
                    p2,
                    p3,
                    t0,
                    t1,
                    t2,
                    t3,
                ],
            )
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

pub(crate) fn decode_real_output_assembly(
    layout: AssemblyLayout,
    data: &[u8],
) -> Result<RealOutputCommand, CipError> {
    match layout {
        AssemblyLayout::Output19 => Ok(RealOutputCommand::Setpoint(decode_f32(data)?)),
        AssemblyLayout::Output20 => {
            let [mode_raw, f0, f1, f2, f3] = decode_array::<5>(data)?;
            let override_mode = ValveOverride::try_from(mode_raw)?;
            let setpoint = decode_f32(&[f0, f1, f2, f3])?;
            Ok(RealOutputCommand::OverrideAndSetpoint {
                override_mode,
                setpoint,
            })
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

pub(crate) fn encode_int_output_image(
    layout: AssemblyLayout,
    setpoint: i16,
    override_mode: ValveOverride,
    output: &mut [u8],
) -> Result<usize, CipError> {
    match layout {
        AssemblyLayout::Output7 => write_value(output, &setpoint.to_le_bytes()),
        AssemblyLayout::Output8 => {
            let [s0, s1] = setpoint.to_le_bytes();
            write_value(output, &[override_mode.as_u8(), s0, s1])
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

pub(crate) fn encode_real_output_image(
    layout: AssemblyLayout,
    setpoint: f32,
    override_mode: ValveOverride,
    output: &mut [u8],
) -> Result<usize, CipError> {
    if !setpoint.is_finite() {
        return Err(CipError::InvalidAttributeValue);
    }
    match layout {
        AssemblyLayout::Output19 => encode_f32(setpoint, output),
        AssemblyLayout::Output20 => {
            let [s0, s1, s2, s3] = canonical_real(setpoint).to_le_bytes();
            write_value(output, &[override_mode.as_u8(), s0, s1, s2, s3])
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Decodes an `INT` input assembly (`2`, `6`, or `21`) produced by a device.
///
/// # Errors
///
/// - Returns [`CipError::NotEnoughData`] if `data` is shorter than `layout.byte_len()`.
/// - Returns [`CipError::TooMuchData`] if `data` is longer than `layout.byte_len()`.
/// - Returns [`CipError::InvalidAttributeValue`] if `Input6` carries an invalid [`ValveOverride`] byte.
/// - Returns [`CipError::AttributeNotSupported`] if `layout` is not an `INT` input layout.
#[cfg(feature = "host-codec")]
pub fn decode_int_input_assembly(
    layout: AssemblyLayout,
    data: &[u8],
) -> Result<IntInputs, CipError> {
    match layout {
        AssemblyLayout::Input2 => {
            let [status, f0, f1] = decode_array::<3>(data)?;
            Ok(IntInputs {
                status: ExceptionStatus::from_bits(status),
                flow: i16::from_le_bytes([f0, f1]),
                ..IntInputs::default()
            })
        }
        AssemblyLayout::Input6 => {
            let [status, f0, f1, s0, s1, mode, v0, v1] = decode_array::<8>(data)?;
            Ok(IntInputs {
                status: ExceptionStatus::from_bits(status),
                flow: i16::from_le_bytes([f0, f1]),
                setpoint: i16::from_le_bytes([s0, s1]),
                valve: i16::from_le_bytes([v0, v1]),
                override_mode: ValveOverride::try_from(mode)?,
                upstream: None,
            })
        }
        AssemblyLayout::Input21 => {
            let [status, f0, f1, p0, p1, t0, t1] = decode_array::<7>(data)?;
            Ok(IntInputs {
                status: ExceptionStatus::from_bits(status),
                flow: i16::from_le_bytes([f0, f1]),
                upstream: Some(IntUpstream {
                    pressure: i16::from_le_bytes([p0, p1]),
                    temperature: i16::from_le_bytes([t0, t1]),
                }),
                ..IntInputs::default()
            })
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Encodes an `INT` output assembly (`7` or `8`) sent by a host/scanner.
///
/// [`AssemblyLayout::Output7`] accepts [`IntOutputCommand::Setpoint`];
/// [`AssemblyLayout::Output8`] accepts [`IntOutputCommand::OverrideAndSetpoint`].
///
/// # Errors
///
/// - Returns [`CipError::InvalidParameter`] if `command` does not match the target layout fields.
/// - Returns [`CipError::ReplyDataTooLarge`] if `output` is shorter than `layout.byte_len()`.
/// - Returns [`CipError::AttributeNotSupported`] if `layout` is not an `INT` output layout.
#[cfg(feature = "host-codec")]
pub fn encode_int_output_assembly(
    layout: AssemblyLayout,
    command: IntOutputCommand,
    output: &mut [u8],
) -> Result<usize, CipError> {
    match (layout, command) {
        (AssemblyLayout::Output7, IntOutputCommand::Setpoint(setpoint)) => {
            encode_int_output_image(layout, setpoint, ValveOverride::Normal, output)
        }
        (
            AssemblyLayout::Output8,
            IntOutputCommand::OverrideAndSetpoint {
                override_mode,
                setpoint,
            },
        ) => encode_int_output_image(layout, setpoint, override_mode, output),
        (AssemblyLayout::Output7 | AssemblyLayout::Output8, _) => Err(CipError::InvalidParameter),
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Decodes a `REAL` input assembly (`14`, `18`, or `23`) produced by a device.
///
/// # Errors
///
/// - Returns [`CipError::NotEnoughData`] if `data` is shorter than `layout.byte_len()`.
/// - Returns [`CipError::TooMuchData`] if `data` is longer than `layout.byte_len()`.
/// - Returns [`CipError::InvalidAttributeValue`] if any `f32` field is non-finite or `Input18` carries an invalid [`ValveOverride`] byte.
/// - Returns [`CipError::AttributeNotSupported`] if `layout` is not a `REAL` input layout.
#[cfg(feature = "host-codec")]
pub fn decode_real_input_assembly(
    layout: AssemblyLayout,
    data: &[u8],
) -> Result<RealInputs, CipError> {
    match layout {
        AssemblyLayout::Input14 => {
            let [status, f0, f1, f2, f3] = decode_array::<5>(data)?;
            Ok(RealInputs {
                status: ExceptionStatus::from_bits(status),
                flow: decode_f32(&[f0, f1, f2, f3])?,
                ..RealInputs::default()
            })
        }
        AssemblyLayout::Input18 => {
            let [status, f0, f1, f2, f3, s0, s1, s2, s3, mode, v0, v1, v2, v3] =
                decode_array::<14>(data)?;
            Ok(RealInputs {
                status: ExceptionStatus::from_bits(status),
                flow: decode_f32(&[f0, f1, f2, f3])?,
                setpoint: decode_f32(&[s0, s1, s2, s3])?,
                valve: decode_f32(&[v0, v1, v2, v3])?,
                override_mode: ValveOverride::try_from(mode)?,
                upstream: None,
            })
        }
        AssemblyLayout::Input23 => {
            let [status, f0, f1, f2, f3, p0, p1, p2, p3, t0, t1, t2, t3] =
                decode_array::<13>(data)?;
            Ok(RealInputs {
                status: ExceptionStatus::from_bits(status),
                flow: decode_f32(&[f0, f1, f2, f3])?,
                upstream: Some(RealUpstream {
                    pressure: decode_f32(&[p0, p1, p2, p3])?,
                    temperature: decode_f32(&[t0, t1, t2, t3])?,
                }),
                ..RealInputs::default()
            })
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Encodes a `REAL` output assembly (`19` or `20`) sent by a host/scanner.
///
/// [`AssemblyLayout::Output19`] accepts [`RealOutputCommand::Setpoint`];
/// [`AssemblyLayout::Output20`] accepts [`RealOutputCommand::OverrideAndSetpoint`].
///
/// # Errors
///
/// - Returns [`CipError::InvalidParameter`] if `command` does not match the target layout fields.
/// - Returns [`CipError::InvalidAttributeValue`] if `setpoint` is `NaN` or infinite.
/// - Returns [`CipError::ReplyDataTooLarge`] if `output` is shorter than `layout.byte_len()`.
/// - Returns [`CipError::AttributeNotSupported`] if `layout` is not a `REAL` output layout.
#[cfg(feature = "host-codec")]
pub fn encode_real_output_assembly(
    layout: AssemblyLayout,
    command: RealOutputCommand,
    output: &mut [u8],
) -> Result<usize, CipError> {
    match (layout, command) {
        (AssemblyLayout::Output19, RealOutputCommand::Setpoint(setpoint)) => {
            encode_real_output_image(layout, setpoint, ValveOverride::Normal, output)
        }
        (
            AssemblyLayout::Output20,
            RealOutputCommand::OverrideAndSetpoint {
                override_mode,
                setpoint,
            },
        ) => encode_real_output_image(layout, setpoint, override_mode, output),
        (AssemblyLayout::Output19 | AssemblyLayout::Output20, _) => Err(CipError::InvalidParameter),
        _ => Err(CipError::AttributeNotSupported),
    }
}

pub(crate) const fn check_exact_len(data_len: usize, expected: usize) -> Result<(), CipError> {
    if data_len < expected {
        return Err(CipError::NotEnoughData);
    }
    if data_len > expected {
        return Err(CipError::TooMuchData);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExceptionStatus, RealUpstream};

    #[test]
    fn standard_binding_rejects_mixed_int_and_real_and_leaves_empty_untyped() {
        let caps = DeviceCapabilities::emfc().with_real();
        let int_bind = standard_binding(
            IoAssemblyPair::new(Some(2), Some(7)),
            caps,
            ProfileKind::Emfc,
        )
        .unwrap();
        assert_eq!(int_bind.format, Some(DataType::Int));
        assert_eq!(
            (
                int_bind.mapping.produced.map(AssemblyEndpoint::size),
                int_bind.mapping.consumed.map(AssemblyEndpoint::size),
            ),
            (Some(3), Some(2))
        );

        let real_bind = standard_binding(
            IoAssemblyPair::new(Some(14), Some(19)),
            caps,
            ProfileKind::Emfc,
        )
        .unwrap();
        assert_eq!(real_bind.format, Some(DataType::Real));
        assert_eq!(
            (
                real_bind.mapping.produced.map(AssemblyEndpoint::size),
                real_bind.mapping.consumed.map(AssemblyEndpoint::size),
            ),
            (Some(5), Some(4))
        );

        let empty = standard_binding(IoAssemblyPair::EMPTY, caps, ProfileKind::Emfc).unwrap();
        assert_eq!(empty.format, None);
        assert!(empty.mapping.is_empty(), "empty pair yields empty mapping");

        for pair in [
            IoAssemblyPair::new(Some(2), Some(19)),
            IoAssemblyPair::new(Some(14), Some(7)),
            IoAssemblyPair::new(Some(23), Some(8)),
        ] {
            assert_eq!(
                standard_binding(pair, caps, ProfileKind::Emfc),
                Err(CipError::InvalidAttributeValue)
            );
        }
    }

    #[test]
    fn vendor_assembly_spec_validates_bounds_at_construction() {
        assert_eq!(
            VendorAssemblySpec::try_new(99, IoDirection::Produced, 4),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            VendorAssemblySpec::try_new(200, IoDirection::Produced, 4),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            VendorAssemblySpec::try_new(100, IoDirection::Produced, 0),
            Err(CipError::InvalidAttributeValue)
        );
        let spec = VendorAssemblySpec::try_new(100, IoDirection::Consumed, 5).unwrap();
        assert_eq!(spec.instance(), 100);
        assert_eq!(spec.direction(), IoDirection::Consumed);
        assert_eq!(spec.byte_len(), 5);
        assert_eq!(spec.endpoint(), AssemblyEndpoint::new(100, 5).unwrap());
    }

    #[test]
    fn assembly_layout_sizes_match_protocol_table() {
        for layout in AssemblyLayout::ALL {
            assert_eq!(
                assembly::standard_size(layout.instance()),
                Some(layout.byte_len()),
                "layout {layout:?}"
            );
            assert_eq!(
                usize::from(layout.byte_len_u16()),
                layout.byte_len(),
                "u16 len {layout:?}"
            );
            assert_eq!(layout.endpoint().size(), layout.byte_len_u16());
        }
    }

    #[test]
    fn real_encoding_rejects_non_finite_floats_atomically() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut out = [0xAA; 16];
            assert_eq!(
                encode_f32(bad, &mut out),
                Err(CipError::InvalidAttributeValue)
            );
            assert_eq!(out, [0xAA; 16]);

            let inputs_flow = RealInputs {
                flow: bad,
                ..RealInputs::default()
            };
            assert_eq!(
                encode_real_input_assembly(AssemblyLayout::Input14, &inputs_flow, &mut out),
                Err(CipError::InvalidAttributeValue)
            );
            assert_eq!(out, [0xAA; 16]);

            let inputs_sp = RealInputs {
                setpoint: bad,
                ..RealInputs::default()
            };
            assert_eq!(
                encode_real_input_assembly(AssemblyLayout::Input18, &inputs_sp, &mut out),
                Err(CipError::InvalidAttributeValue)
            );
            assert_eq!(out, [0xAA; 16]);

            let inputs_temp = RealInputs {
                upstream: Some(RealUpstream {
                    pressure: 1.0,
                    temperature: bad,
                }),
                ..RealInputs::default()
            };
            assert_eq!(
                encode_real_input_assembly(AssemblyLayout::Input23, &inputs_temp, &mut out),
                Err(CipError::InvalidAttributeValue)
            );
            assert_eq!(out, [0xAA; 16]);
        }
    }

    #[cfg(feature = "host-codec")]
    #[test]
    fn int_host_codecs_round_trip_and_validate() {
        let mut buf = [0u8; 16];
        let in2 = IntInputs {
            status: ExceptionStatus::from_bits(0x05),
            flow: -1234,
            ..IntInputs::default()
        };
        let n2 = encode_int_input_assembly(AssemblyLayout::Input2, &in2, &mut buf).unwrap();
        assert_eq!(n2, 3);
        assert_eq!(
            decode_int_input_assembly(AssemblyLayout::Input2, &buf[..n2]),
            Ok(in2)
        );

        let in6 = IntInputs {
            status: ExceptionStatus::from_bits(0x81),
            flow: 1000,
            setpoint: 1200,
            valve: 550,
            override_mode: ValveOverride::Hold,
            upstream: None,
        };
        let n6 = encode_int_input_assembly(AssemblyLayout::Input6, &in6, &mut buf).unwrap();
        assert_eq!(n6, 8);
        assert_eq!(
            decode_int_input_assembly(AssemblyLayout::Input6, &buf[..n6]),
            Ok(in6)
        );

        let in21 = IntInputs {
            status: ExceptionStatus::from_bits(0x02),
            flow: 345,
            upstream: Some(IntUpstream {
                pressure: 760,
                temperature: 250,
            }),
            ..IntInputs::default()
        };
        let n21 = encode_int_input_assembly(AssemblyLayout::Input21, &in21, &mut buf).unwrap();
        assert_eq!(n21, 7);
        assert_eq!(
            decode_int_input_assembly(AssemblyLayout::Input21, &buf[..n21]),
            Ok(in21)
        );

        let out7 = IntOutputCommand::Setpoint(-42);
        let o7 = encode_int_output_assembly(AssemblyLayout::Output7, out7, &mut buf).unwrap();
        assert_eq!(o7, 2);
        assert_eq!(
            decode_int_output_assembly(AssemblyLayout::Output7, &buf[..o7]),
            Ok(out7)
        );

        let out8 = IntOutputCommand::OverrideAndSetpoint {
            setpoint: 3210,
            override_mode: ValveOverride::Open,
        };
        let o8 = encode_int_output_assembly(AssemblyLayout::Output8, out8, &mut buf).unwrap();
        assert_eq!(o8, 3);
        assert_eq!(
            decode_int_output_assembly(AssemblyLayout::Output8, &buf[..o8]),
            Ok(out8)
        );

        assert_eq!(
            encode_int_output_assembly(AssemblyLayout::Output7, out8, &mut buf),
            Err(CipError::InvalidParameter)
        );
        assert_eq!(
            encode_int_output_assembly(AssemblyLayout::Output8, out7, &mut buf),
            Err(CipError::InvalidParameter)
        );
        assert_eq!(
            decode_int_input_assembly(AssemblyLayout::Input2, &[0x01, 0x02]),
            Err(CipError::NotEnoughData)
        );
        assert_eq!(
            decode_int_input_assembly(AssemblyLayout::Input2, &[0x01, 0x02, 0x03, 0x04]),
            Err(CipError::TooMuchData)
        );
        assert_eq!(
            decode_int_input_assembly(AssemblyLayout::Output7, &[0x00, 0x01]),
            Err(CipError::AttributeNotSupported)
        );
        assert_eq!(
            encode_int_output_assembly(AssemblyLayout::Input2, out7, &mut buf),
            Err(CipError::AttributeNotSupported)
        );
    }

    #[cfg(feature = "host-codec")]
    #[test]
    fn real_host_codecs_round_trip_and_validate() {
        let mut buf = [0u8; 16];
        let in14 = RealInputs {
            status: ExceptionStatus::from_bits(0x11),
            flow: 12.5,
            ..RealInputs::default()
        };
        let n14 = encode_real_input_assembly(AssemblyLayout::Input14, &in14, &mut buf).unwrap();
        assert_eq!(n14, 5);
        assert_eq!(
            decode_real_input_assembly(AssemblyLayout::Input14, &buf[..n14]),
            Ok(in14)
        );

        let in18 = RealInputs {
            status: ExceptionStatus::from_bits(0x07),
            flow: 45.25,
            setpoint: 50.0,
            valve: 61.5,
            override_mode: ValveOverride::Closed,
            upstream: None,
        };
        let n18 = encode_real_input_assembly(AssemblyLayout::Input18, &in18, &mut buf).unwrap();
        assert_eq!(n18, 14);
        assert_eq!(
            decode_real_input_assembly(AssemblyLayout::Input18, &buf[..n18]),
            Ok(in18)
        );

        let in23 = RealInputs {
            status: ExceptionStatus::from_bits(0x03),
            flow: 99.5,
            upstream: Some(RealUpstream {
                pressure: 101.325,
                temperature: 23.75,
            }),
            ..RealInputs::default()
        };
        let n23 = encode_real_input_assembly(AssemblyLayout::Input23, &in23, &mut buf).unwrap();
        assert_eq!(n23, 13);
        assert_eq!(
            decode_real_input_assembly(AssemblyLayout::Input23, &buf[..n23]),
            Ok(in23)
        );

        let out19 = RealOutputCommand::Setpoint(33.25);
        let o19 = encode_real_output_assembly(AssemblyLayout::Output19, out19, &mut buf).unwrap();
        assert_eq!(o19, 4);
        assert_eq!(
            decode_real_output_assembly(AssemblyLayout::Output19, &buf[..o19]),
            Ok(out19)
        );

        let out20 = RealOutputCommand::OverrideAndSetpoint {
            setpoint: 77.5,
            override_mode: ValveOverride::Safe,
        };
        let o20 = encode_real_output_assembly(AssemblyLayout::Output20, out20, &mut buf).unwrap();
        assert_eq!(o20, 5);
        assert_eq!(
            decode_real_output_assembly(AssemblyLayout::Output20, &buf[..o20]),
            Ok(out20)
        );

        assert_eq!(
            encode_real_output_assembly(
                AssemblyLayout::Output19,
                RealOutputCommand::Setpoint(f32::NAN),
                &mut buf
            ),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            encode_real_output_assembly(AssemblyLayout::Output19, out20, &mut buf),
            Err(CipError::InvalidParameter)
        );
        assert_eq!(
            decode_real_input_assembly(AssemblyLayout::Input14, &[0x01, 0x02, 0x03, 0x04]),
            Err(CipError::NotEnoughData)
        );
        assert_eq!(
            decode_real_input_assembly(
                AssemblyLayout::Input14,
                &[0x01, 0x02, 0x03, 0x04, 0x05, 0x06]
            ),
            Err(CipError::TooMuchData)
        );
        assert_eq!(
            decode_real_input_assembly(AssemblyLayout::Output19, &[0x00; 4]),
            Err(CipError::AttributeNotSupported)
        );
        assert_eq!(
            encode_real_output_assembly(AssemblyLayout::Input14, out19, &mut buf),
            Err(CipError::AttributeNotSupported)
        );
    }

    #[test]
    fn real_assembly_encoding_canonicalizes_negative_zero() {
        let mut neg_buf = [0u8; 16];
        let mut pos_buf = [0u8; 16];

        let neg_inputs = RealInputs {
            status: ExceptionStatus::from_bits(0x03),
            flow: -0.0,
            setpoint: -0.0,
            valve: -0.0,
            override_mode: ValveOverride::Normal,
            upstream: Some(RealUpstream {
                pressure: -0.0,
                temperature: -0.0,
            }),
        };
        let pos_inputs = RealInputs {
            status: ExceptionStatus::from_bits(0x03),
            flow: 0.0,
            setpoint: 0.0,
            valve: 0.0,
            override_mode: ValveOverride::Normal,
            upstream: Some(RealUpstream {
                pressure: 0.0,
                temperature: 0.0,
            }),
        };

        for layout in [
            AssemblyLayout::Input14,
            AssemblyLayout::Input18,
            AssemblyLayout::Input23,
        ] {
            let n_neg = encode_real_input_assembly(layout, &neg_inputs, &mut neg_buf).unwrap();
            let n_pos = encode_real_input_assembly(layout, &pos_inputs, &mut pos_buf).unwrap();
            assert_eq!(n_neg, n_pos);
            assert_eq!(
                &neg_buf[..n_neg],
                &pos_buf[..n_pos],
                "{layout:?} must encode -0.0 identically to +0.0"
            );
        }

        for layout in [AssemblyLayout::Output19, AssemblyLayout::Output20] {
            let n_neg = encode_real_output_image(layout, -0.0, ValveOverride::Normal, &mut neg_buf)
                .unwrap();
            let n_pos =
                encode_real_output_image(layout, 0.0, ValveOverride::Normal, &mut pos_buf).unwrap();
            assert_eq!(n_neg, n_pos);
            assert_eq!(
                &neg_buf[..n_neg],
                &pos_buf[..n_pos],
                "{layout:?} must encode -0.0 identically to +0.0"
            );
        }

        let cmd19 = decode_real_output_assembly(AssemblyLayout::Output19, &(-0.0f32).to_le_bytes())
            .unwrap();
        assert_eq!(cmd19.setpoint().unwrap().to_bits(), 0.0f32.to_bits());
    }
}
