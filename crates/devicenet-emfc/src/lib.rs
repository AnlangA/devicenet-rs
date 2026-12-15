//! Enhanced Mass Flow Controller (Device Type `0x27` / `39`) profile for `DeviceNet`, CIP Vol. 1 §6-39.
//!
//! Lean, zero-heap, `#![no_std]` facade over [`FlowControllerProfile`] configured with
//! `SENSORS = 3` (`0x31/1` flow, `0x31/2` upstream pressure, `0x31/3` upstream temperature),
//! S-Device Supervisor (`0x30`), S-Analog Actuator (`0x32`), S-Single-Stage Controller
//! (`0x33`), and S-Gas Calibration (`0x34`). Supports `INT` Assemblies `{2, 6, 7, 8, 21}` and
//! optional `REAL` Assemblies `{14, 18, 19, 20, 23}`, defaulting to Poll input Assembly `2`
//! and output Assembly `7` ([`DEFAULT_POLL_MAPPING`]).
//!
//! Enable the `host-codec` feature to re-export host-side Assembly encoders and decoders
//! from [`cip_semiconductor_objects`].
//!
//! # Examples
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use devicenet_emfc::cip_semiconductor_objects::{IntInputs, IntOutputCommand, IntUpstream};
//! use devicenet_emfc::devicenet_core::{AssemblyEndpoint, MacId, Request};
//! use devicenet_emfc::devicenet_device::DeviceMode;
//! use devicenet_emfc::{
//!     CipError, DeviceCapabilities, DeviceConfig, Emfc, EmfcDevice, IoAssemblyPair, IoMapping,
//!     ProductIdentity, SemiconductorDevice, identity, new_device,
//! };
//!
//! struct App {
//!     setpoint: i16,
//! }
//!
//! impl SemiconductorDevice for App {
//!     fn int_inputs(&self) -> Result<IntInputs, CipError> {
//!         Ok(IntInputs {
//!             flow: self.setpoint,
//!             setpoint: self.setpoint,
//!             upstream: Some(IntUpstream {
//!                 pressure: 1000,
//!                 temperature: 250,
//!             }),
//!             ..IntInputs::default()
//!         })
//!     }
//!
//!     fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
//!         if let Some(sp) = command.setpoint() {
//!             self.setpoint = sp;
//!         }
//!         Ok(())
//!     }
//! }
//!
//! let emfc = Emfc::new(App { setpoint: 500 });
//! let poll = emfc.poll_mapping(IoAssemblyPair::new(Some(21), Some(7)))?;
//! assert_eq!(
//!     poll,
//!     IoMapping::new(AssemblyEndpoint::new(21, 7), AssemblyEndpoint::new(7, 2))
//! );
//!
//! let cfg = DeviceConfig::new(
//!     MacId::try_from(2)?,
//!     identity(ProductIdentity {
//!         vendor_id: 0x1234,
//!         product_code: 0x0027,
//!         major_revision: 1,
//!         minor_revision: 0,
//!         serial_number: 0x0000_0001,
//!     }),
//! )
//! .with_mode(DeviceMode::Local);
//! let mut dev: EmfcDevice<_> = new_device(cfg, emfc.into_app(), DeviceCapabilities::emfc());
//! let mut out = [0u8; 8];
//! let len = dev.dispatch(Request::get_attribute(0x04, 21, 3), &mut out)?;
//! assert_eq!(&out[..len], &[0x00, 0xF4, 0x01, 0xE8, 0x03, 0xFA, 0x00]);
//! # Ok(())
//! # }
//! ```

#![no_std]
#![forbid(unsafe_code)]

use core::fmt;
use core::mem::MaybeUninit;
use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign};

pub use cip_semiconductor_objects;
pub use devicenet_core;
pub use devicenet_device;

pub use cip_semiconductor_objects::{
    DataType, DeviceCapabilities, FlowControllerProfile, SemiconductorDevice,
};
#[cfg(feature = "host-codec")]
pub use cip_semiconductor_objects::{
    IntInputs, IntOutputCommand, RealInputs, RealOutputCommand, decode_int_input_assembly,
    decode_real_input_assembly, encode_int_output_assembly, encode_real_output_assembly,
};
use devicenet_core::protocol::IdentityStatus;
pub use devicenet_core::{CipError, Identity, IoAssemblyPair, IoMapping, PredefinedConnection};
use devicenet_core::{
    ExplicitError, IoAssemblyMap, IoDirection, ObjectDictionary, ObjectPath, Request, ResetKind,
    RoutedDictionary,
};
pub use devicenet_device::{Device, DeviceConfig, NoStorage};

/// CIP Device Type for Enhanced Mass Flow Controller (`0x27` = `39`, CIP Vol. 1 Ed. 3.37 §6-39).
pub const DEVICE_TYPE: u16 = 0x27;

/// Number of S-Analog Sensor (`0x31`) instances required for EMFC (`3`, CIP Vol. 1 §6-39.4).
pub const SENSOR_INSTANCES: u16 = cip_semiconductor_objects::protocol::EMFC_SENSOR_INSTANCES;

/// Primary mass flow sensor instance (`0x31/1`, CIP Vol. 1 §6-39.2 Table 6-39.1).
pub const FLOW_SENSOR_INSTANCE: u16 =
    cip_semiconductor_objects::protocol::sensor_instance::MASSFLOW;

/// Upstream gas pressure sensor instance (`0x31/2`, CIP Vol. 1 §6-39.2 Table 6-39.1).
pub const PRESSURE_SENSOR_INSTANCE: u16 =
    cip_semiconductor_objects::protocol::sensor_instance::PRESSURE;

/// Upstream gas temperature sensor instance (`0x31/3`, CIP Vol. 1 §6-39.2 Table 6-39.1).
pub const TEMPERATURE_SENSOR_INSTANCE: u16 =
    cip_semiconductor_objects::protocol::sensor_instance::TEMPERATURE;

/// Control valve actuator instance (`0x32/1`, CIP Vol. 1 §6-39.2 Table 6-39.1).
pub const ACTUATOR_INSTANCE: u16 = 1;

/// Mass flow closed-loop controller instance (`0x33/1`, CIP Vol. 1 §6-39.2 Table 6-39.1).
pub const CONTROLLER_INSTANCE: u16 = 1;

/// Default Poll mapping (`Input 2` = `3` bytes, `Output 7` = `2` bytes), CIP Vol. 1 Tables 6-39.6/7.
pub const DEFAULT_POLL_MAPPING: IoMapping = cip_semiconductor_objects::DEFAULT_POLL_MAPPING;

/// Default Poll assembly instance pair (`Input 2`, `Output 7`), CIP Vol. 1 Tables 6-39.6/7.
pub const DEFAULT_POLL_PAIR: IoAssemblyPair = DEFAULT_POLL_MAPPING.instances();

macro_rules! define_u8_bitflags {
    (
        $(#[$meta:meta])*
        pub struct $Name:ident {
            $(
                $(#[$flag_meta:meta])*
                const $FLAG:ident = $val:expr;
            )*
        }
    ) => {
        $(#[$meta])*
        #[repr(transparent)]
        #[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
        pub struct $Name(u8);

        impl $Name {
            /// Empty bitmask (`0x00`).
            pub const EMPTY: Self = Self(0);
            $(
                $(#[$flag_meta])*
                pub const $FLAG: Self = Self($val);
            )*

            /// Wraps a raw 8-bit bitmask.
            #[must_use]
            pub const fn from_bits(bits: u8) -> Self {
                Self(bits)
            }

            /// Returns the raw 8-bit bitmask.
            #[must_use]
            pub const fn bits(self) -> u8 {
                self.0
            }

            /// Returns `true` when no bits are set.
            #[must_use]
            pub const fn is_empty(self) -> bool {
                self.0 == 0
            }

            /// Returns `true` if every bit in `other` is set in `self`.
            #[must_use]
            pub const fn contains(self, other: Self) -> bool {
                (self.0 & other.0) == other.0
            }

            /// Returns `true` if any bit in `other` is set in `self`.
            #[must_use]
            pub const fn intersects(self, other: Self) -> bool {
                (self.0 & other.0) != 0
            }

            /// Returns the bitwise OR of `self` and `other`.
            #[must_use]
            pub const fn union(self, other: Self) -> Self {
                Self(self.0 | other.0)
            }

            /// Returns the bitwise AND of `self` and `other`.
            #[must_use]
            pub const fn intersection(self, other: Self) -> Self {
                Self(self.0 & other.0)
            }

            /// Returns `self` with all bits in `other` cleared.
            #[must_use]
            pub const fn difference(self, other: Self) -> Self {
                Self(self.0 & !other.0)
            }
        }

        impl From<$Name> for u8 {
            fn from(flags: $Name) -> Self {
                flags.bits()
            }
        }

        impl From<u8> for $Name {
            fn from(bits: u8) -> Self {
                Self::from_bits(bits)
            }
        }

        impl BitOr for $Name {
            type Output = Self;

            fn bitor(self, rhs: Self) -> Self {
                self.union(rhs)
            }
        }

        impl BitOrAssign for $Name {
            fn bitor_assign(&mut self, rhs: Self) {
                self.0 |= rhs.0;
            }
        }

        impl BitAnd for $Name {
            type Output = Self;

            fn bitand(self, rhs: Self) -> Self {
                self.intersection(rhs)
            }
        }

        impl BitAndAssign for $Name {
            fn bitand_assign(&mut self, rhs: Self) {
                self.0 &= rhs.0;
            }
        }

        impl fmt::LowerHex for $Name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::LowerHex::fmt(&self.0, f)
            }
        }

        impl fmt::UpperHex for $Name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::UpperHex::fmt(&self.0, f)
            }
        }

        impl fmt::Binary for $Name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Binary::fmt(&self.0, f)
            }
        }
    };
}

define_u8_bitflags! {
    /// EMFC Device Exception Detail Byte 0 bitflags (CIP Vol. 1 Ed. 3.37 §6-39.9.1 Table 6-39.10).
    pub struct EmfcDeviceException0 {
        /// Bit `0` (`0x01`): Flow sensor (`0x31/1`) reading not valid (Warning Detail only; always `0` in Alarm).
        const FLOW_NOT_READING_VALID = 0x01;
        /// Bit `1` (`0x02`): Flow sensor (`0x31/1`) reading below low threshold.
        const FLOW_LOW = 0x02;
        /// Bit `2` (`0x04`): Flow sensor (`0x31/1`) reading above high threshold.
        const FLOW_HIGH = 0x04;
        /// Bit `3` (`0x08`): S-Single-Stage Controller (`0x33/1`) flow control error band exceeded.
        const FLOW_CONTROL = 0x08;
        /// Bit `4` (`0x10`): Control valve actuator (`0x32/1`) below low threshold.
        const VALVE_LOW = 0x10;
        /// Bit `5` (`0x20`): Control valve actuator (`0x32/1`) above high threshold.
        const VALVE_HIGH = 0x20;
    }
}

define_u8_bitflags! {
    /// EMFC Device Exception Detail Byte 1 bitflags (CIP Vol. 1 Ed. 3.37 §6-39.9.1 Table 6-39.10).
    pub struct EmfcDeviceException1 {
        /// Bit `0` (`0x01`): Upstream pressure sensor (`0x31/2`) reading below low threshold.
        const PRESSURE_LOW = 0x01;
        /// Bit `1` (`0x02`): Upstream pressure sensor (`0x31/2`) reading above high threshold.
        const PRESSURE_HIGH = 0x02;
        /// Bit `2` (`0x04`): Upstream gas temperature sensor (`0x31/3`) reading below low threshold.
        const TEMP_LOW = 0x04;
        /// Bit `3` (`0x08`): Upstream gas temperature sensor (`0x31/3`) reading above high threshold.
        const TEMP_HIGH = 0x08;
        /// Bit `4` (`0x10`): Upstream pressure sensor (`0x31/2`) reading invalid (Warning only; `0` in Alarm).
        const PRESSURE_NOT_READING_VALID = 0x10;
        /// Bit `5` (`0x20`): Upstream temperature sensor (`0x31/3`) reading invalid (Warning only; `0` in Alarm).
        const TEMP_NOT_READING_VALID = 0x20;
    }
}

/// Product-specific manufacturing fields for constructing an EMFC [`Identity`].
///
/// Groups the five vendor/product attributes so callers cannot transpose positional
/// integer arguments; [`identity`] and [`From<ProductIdentity>`] pin `device_type`
/// to [`DEVICE_TYPE`] (`0x27`).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProductIdentity {
    /// ODVA-assigned Vendor ID.
    pub vendor_id: u16,
    /// Vendor-assigned Product Code.
    pub product_code: u16,
    /// Major revision byte.
    pub major_revision: u8,
    /// Minor revision byte.
    pub minor_revision: u8,
    /// Device serial number.
    pub serial_number: u32,
}

impl ProductIdentity {
    /// Converts these manufacturing fields into an [`Identity`] with `device_type = 0x27`.
    #[must_use]
    pub const fn into_identity(self) -> Identity {
        Identity {
            vendor_id: self.vendor_id,
            device_type: DEVICE_TYPE,
            product_code: self.product_code,
            major_revision: self.major_revision,
            minor_revision: self.minor_revision,
            serial_number: self.serial_number,
        }
    }
}

impl From<ProductIdentity> for Identity {
    fn from(product: ProductIdentity) -> Self {
        product.into_identity()
    }
}

/// Constructs an EMFC [`Identity`] with `device_type` pinned to [`DEVICE_TYPE`] (`0x27`).
#[must_use]
pub const fn identity(product: ProductIdentity) -> Identity {
    product.into_identity()
}

/// [`Device`] specialized for an [`Emfc`] profile application.
///
/// Defaults `IO_CAP` to `32` bytes (covering all standard EMFC assemblies up to `17` bytes and
/// common vendor assemblies). Applications with larger vendor assemblies can specify a higher
/// `IO_CAP` explicitly (for example, `255`).
pub type EmfcDevice<A, S = NoStorage, const EXP_CAP: usize = 64, const IO_CAP: usize = 32> =
    Device<Emfc<A>, S, EXP_CAP, IO_CAP>;

/// Constructs an [`EmfcDevice`] hosting an [`Emfc`] object dictionary with locked `capabilities`.
#[inline]
#[must_use]
pub fn new_device<A: SemiconductorDevice, S, const EXP_CAP: usize, const IO_CAP: usize>(
    config: DeviceConfig,
    app: A,
    capabilities: DeviceCapabilities,
) -> EmfcDevice<A, S, EXP_CAP, IO_CAP> {
    Device::new(config, Emfc::with_capabilities(app, capabilities))
}

/// Initializes an [`EmfcDevice`] directly in caller-owned [`MaybeUninit`] storage.
#[inline]
#[must_use]
pub fn init_device_in_place<
    A: SemiconductorDevice,
    S,
    const EXP_CAP: usize,
    const IO_CAP: usize,
>(
    slot: &mut MaybeUninit<EmfcDevice<A, S, EXP_CAP, IO_CAP>>,
    config: DeviceConfig,
    app: A,
    capabilities: DeviceCapabilities,
) -> &mut EmfcDevice<A, S, EXP_CAP, IO_CAP> {
    Device::init_in_place(slot, config, Emfc::with_capabilities(app, capabilities))
}

/// Enhanced Mass Flow Controller CIP profile dictionary (`0x04` + `0x30..=0x34`, `3` sensors).
///
/// Thin facade over [`FlowControllerProfile`] with `SENSORS = 3`, forwarding Assembly
/// routing, Class `0` attributes, `Data_Type` persistence, [`IoAssemblyMap`], and
/// `INT`/`REAL` mutual exclusion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emfc<A> {
    profile: FlowControllerProfile<A, SENSOR_INSTANCES>,
}

impl<A> Emfc<A> {
    /// Wraps an already-constructed three-sensor [`FlowControllerProfile`].
    #[must_use]
    pub const fn from_profile(profile: FlowControllerProfile<A, SENSOR_INSTANCES>) -> Self {
        Self { profile }
    }

    /// Borrows the underlying shared [`FlowControllerProfile`].
    #[must_use]
    pub const fn profile(&self) -> &FlowControllerProfile<A, SENSOR_INSTANCES> {
        &self.profile
    }

    /// Mutably borrows the underlying shared [`FlowControllerProfile`].
    #[must_use]
    pub fn profile_mut(&mut self) -> &mut FlowControllerProfile<A, SENSOR_INSTANCES> {
        &mut self.profile
    }

    /// Unwraps and returns the underlying shared [`FlowControllerProfile`].
    #[must_use]
    pub fn into_profile(self) -> FlowControllerProfile<A, SENSOR_INSTANCES> {
        self.profile
    }
}

impl<A: SemiconductorDevice> Emfc<A> {
    /// Wraps `app` with default mandatory EMFC capabilities ([`DeviceCapabilities::emfc`]).
    #[inline]
    #[must_use]
    pub const fn new(app: A) -> Self {
        Self::with_capabilities(app, DeviceCapabilities::emfc())
    }

    /// Wraps `app` as an EMFC (`SENSORS = 3`) profile with explicit locked `capabilities`.
    #[inline]
    #[must_use]
    pub const fn with_capabilities(app: A, capabilities: DeviceCapabilities) -> Self {
        Self {
            profile: FlowControllerProfile::new(app, capabilities),
        }
    }

    /// Initializes an [`Emfc`] profile directly in caller-owned [`MaybeUninit`] storage.
    #[inline]
    #[must_use]
    pub fn init_in_place(
        slot: &mut MaybeUninit<Self>,
        app: A,
        capabilities: DeviceCapabilities,
    ) -> &mut Self {
        slot.write(Self::with_capabilities(app, capabilities))
    }

    /// Borrows the underlying application device.
    #[must_use]
    pub const fn app(&self) -> &A {
        self.profile.device()
    }

    /// Mutably borrows the underlying application device.
    #[must_use]
    pub fn app_mut(&mut self) -> &mut A {
        self.profile.device_mut()
    }

    /// Unwraps and returns the underlying application device.
    #[must_use]
    pub fn into_app(self) -> A {
        self.profile.into_device()
    }

    /// Returns the immutable capability flags locked at construction.
    #[must_use]
    pub const fn capabilities(&self) -> DeviceCapabilities {
        self.profile.capabilities()
    }

    /// Computes the device-wide coherent numeric representation (`INT` vs `REAL`).
    ///
    /// # Errors
    ///
    /// Propagates any error encountered while probing per-instance `Data_Type` slots.
    pub fn active_representation(&mut self) -> Result<DataType, CipError> {
        self.profile.active_representation()
    }

    /// Resolves and validates a Poll `(produced, consumed)` assembly pair supported by this device.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidAttributeValue`] if either assembly is missing, unsupported,
    ///   has the wrong direction, or mixes `INT` and `REAL`.
    /// - Returns [`CipError::InvalidParameter`] if either byte length exceeds `u8::MAX`.
    pub fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        self.profile.poll_mapping(pair)
    }

    /// Resolves and validates a predefined I/O `(produced, consumed)` assembly pair.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidParameter`] if `kind` is [`PredefinedConnection::Explicit`]
    ///   with a non-empty `pair`, or if sizes violate `kind` limits (e.g., Bit-Strobe `> 8`
    ///   produced bytes or `> 1` consumed byte).
    /// - Returns [`CipError::InvalidAttributeValue`] if either present assembly is unsupported,
    ///   has the wrong direction, or mixes `INT` and `REAL`.
    pub fn predefined_mapping(
        &self,
        kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        self.profile.predefined_mapping(kind, pair)
    }
}

impl<A: SemiconductorDevice + Default> Default for Emfc<A> {
    fn default() -> Self {
        Self::new(A::default())
    }
}

impl<A> From<FlowControllerProfile<A, SENSOR_INSTANCES>> for Emfc<A> {
    fn from(profile: FlowControllerProfile<A, SENSOR_INSTANCES>) -> Self {
        Self::from_profile(profile)
    }
}

impl<A> From<Emfc<A>> for FlowControllerProfile<A, SENSOR_INSTANCES> {
    fn from(emfc: Emfc<A>) -> Self {
        emfc.into_profile()
    }
}

impl<A> AsRef<FlowControllerProfile<A, SENSOR_INSTANCES>> for Emfc<A> {
    fn as_ref(&self) -> &FlowControllerProfile<A, SENSOR_INSTANCES> {
        self.profile()
    }
}

impl<A> AsMut<FlowControllerProfile<A, SENSOR_INSTANCES>> for Emfc<A> {
    fn as_mut(&mut self) -> &mut FlowControllerProfile<A, SENSOR_INSTANCES> {
        self.profile_mut()
    }
}

impl<A: SemiconductorDevice> IoAssemblyMap for Emfc<A> {
    fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        self.profile.poll_mapping(pair)
    }

    fn predefined_mapping(
        &self,
        kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        self.profile.predefined_mapping(kind, pair)
    }
}

impl<A: SemiconductorDevice> ObjectDictionary for Emfc<A> {
    fn supports_io_path_config(&self) -> bool {
        self.profile.supports_io_path_config()
    }

    fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        self.profile.resolve_io_assembly_size(instance, direction)
    }

    fn validate_io_assemblies(&self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.profile.validate_io_assemblies(pair)
    }

    fn io_data_received(&mut self) {
        self.profile.io_data_received();
    }

    fn io_connection_opened(&mut self, pair: IoAssemblyPair) {
        self.profile.io_connection_opened(pair);
    }

    fn try_io_connection_opened(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.profile.try_io_connection_opened(pair)
    }

    fn io_connection_closed(&mut self, pair: IoAssemblyPair) {
        self.profile.io_connection_closed(pair);
    }

    fn product_name(&self) -> &str {
        self.profile.product_name()
    }

    fn identity_status(&self) -> IdentityStatus {
        self.profile.identity_status()
    }

    fn reset_application(&mut self, kind: ResetKind) {
        self.profile.reset_application(kind);
    }

    fn try_reset_application(&mut self, kind: ResetKind) -> Result<(), CipError> {
        self.profile.try_reset_application(kind)
    }

    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        self.profile.for_each_class_id(visit);
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        self.profile.claims_extension(path, service)
    }

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.profile.dispatch(request, output)
    }
}

impl<A: SemiconductorDevice> RoutedDictionary for Emfc<A> {
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        self.profile.declares(path, service)
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<EmfcDeviceException0>();
    assert_send_sync::<EmfcDeviceException1>();
    assert_send_sync::<ProductIdentity>();
    assert_send_sync::<Emfc<()>>();
    assert_send_sync::<EmfcDevice<()>>();
};

#[cfg(test)]
mod tests {
    use super::*;
    use cip_semiconductor_objects::{
        ExceptionStatus, GasCalibrationEntry, IntInputs, IntOutputCommand, IntUpstream, RealInputs,
        RealOutputCommand, RealUpstream, ShortText, StandardValue, SupervisorState, ValveOverride,
    };
    use devicenet_core::{AssemblyEndpoint, MacId, NetworkState, TxOutcome};

    struct TestEmfc {
        caps: DeviceCapabilities,
        state: SupervisorState,
        int_flow: i16,
        int_sp: i16,
        int_valve: i16,
        int_pressure: i16,
        int_temp: i16,
        real_flow: f32,
        real_sp: f32,
        real_valve: f32,
        real_pressure: f32,
        real_temp: f32,
        override_mode: ValveOverride,
        nv_data_types: [u8; 5],
        nv_backed: bool,
        fail_nv: bool,
        active_gas_sensor: u16,
        gas_std_id: u16,
        gas_factor: f32,
        sensor_35: [u16; 3],
        resets: [Option<ResetKind>; 4],
        reset_count: usize,
    }

    impl TestEmfc {
        fn new(caps: DeviceCapabilities) -> Self {
            Self {
                caps,
                state: SupervisorState::Idle,
                int_flow: 1000,
                int_sp: 2000,
                int_valve: 300,
                int_pressure: 500,
                int_temp: -10,
                real_flow: 1.25,
                real_sp: -2.5,
                real_valve: 0.125,
                real_pressure: 9.25,
                real_temp: -18.5,
                override_mode: ValveOverride::Normal,
                nv_data_types: [DataType::Int.as_u8(); 5],
                nv_backed: false,
                fail_nv: false,
                active_gas_sensor: 1,
                gas_std_id: 13,
                gas_factor: 1.0,
                sensor_35: [0; 3],
                resets: [None; 4],
                reset_count: 0,
            }
        }

        fn nv_slot(class: u16, inst: u16) -> Option<usize> {
            match (class, inst) {
                (0x31, 1) => Some(0),
                (0x31, 2) => Some(1),
                (0x31, 3) => Some(2),
                (0x32, 1) => Some(3),
                (0x33, 1) => Some(4),
                _ => None,
            }
        }
    }

    impl Default for TestEmfc {
        fn default() -> Self {
            Self::new(DeviceCapabilities::emfc())
        }
    }

    impl SemiconductorDevice for TestEmfc {
        #[expect(
            clippy::unnecessary_literal_bound,
            reason = "SemiconductorDevice::product_name borrows from self"
        )]
        fn product_name(&self) -> &str {
            "Enhanced Mass Flow Controller"
        }

        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            Ok(IntInputs {
                status: ExceptionStatus::from_bits(0x01),
                flow: self.int_flow,
                setpoint: self.int_sp,
                valve: self.int_valve,
                override_mode: self.override_mode,
                upstream: Some(IntUpstream {
                    pressure: self.int_pressure,
                    temperature: self.int_temp,
                }),
            })
        }

        fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
            if let Some(sp) = command.setpoint() {
                self.int_sp = sp;
            }
            if let Some(mode) = command.override_mode() {
                self.override_mode = mode;
            }
            if let Some(v) = command.valve() {
                self.int_valve = v;
            }
            Ok(())
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            if !self.caps.supports_real() {
                return Err(CipError::AttributeNotSupported);
            }
            Ok(RealInputs {
                status: ExceptionStatus::from_bits(0x05),
                flow: self.real_flow,
                setpoint: self.real_sp,
                valve: self.real_valve,
                override_mode: self.override_mode,
                upstream: Some(RealUpstream {
                    pressure: self.real_pressure,
                    temperature: self.real_temp,
                }),
            })
        }

        fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
            if !self.caps.supports_real() {
                return Err(CipError::AttributeNotSupported);
            }
            if let Some(sp) = command.setpoint() {
                self.real_sp = sp;
            }
            if let Some(mode) = command.override_mode() {
                self.override_mode = mode;
            }
            if let Some(v) = command.valve() {
                self.real_valve = v;
            }
            Ok(())
        }

        fn visit_gas_calibrations(
            &self,
            visit: &mut dyn FnMut(GasCalibrationEntry),
        ) -> Result<bool, CipError> {
            visit(GasCalibrationEntry {
                instance: 1,
                gas_standard_number: self.gas_std_id,
                valid_sensor_instance: self.active_gas_sensor,
            });
            Ok(true)
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            if path.attribute == Some(3)
                && let Some(idx) = Self::nv_slot(path.class, path.instance)
            {
                if !self.nv_backed {
                    return Err(CipError::AttributeNotSupported);
                }
                return Ok(StandardValue::Usint(self.nv_data_types[idx]));
            }
            match (path.class, path.instance, path.attribute) {
                (0x30, 1, Some(3)) => Ok(StandardValue::ShortString(ShortText::try_new("EMFC")?)),
                (0x31, inst @ 1..=3, Some(35)) => {
                    Ok(StandardValue::Uint(self.sensor_35[usize::from(inst - 1)]))
                }
                (0x34, 1, Some(3)) => Ok(StandardValue::Uint(self.gas_std_id)),
                (0x34, 1, Some(4)) => Ok(StandardValue::Uint(self.active_gas_sensor)),
                (0x34, 1, Some(7)) => Ok(StandardValue::Real(self.gas_factor)),
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            if path.attribute == Some(3)
                && let Some(idx) = Self::nv_slot(path.class, path.instance)
            {
                if !self.nv_backed {
                    return Err(CipError::ResourceUnavailable);
                }
                if self.fail_nv {
                    return Err(CipError::StoreOperationFailure);
                }
                let StandardValue::Usint(raw) = value else {
                    return Err(CipError::InvalidAttributeValue);
                };
                self.nv_data_types[idx] = raw;
                return Ok(());
            }
            match (path.class, path.instance, path.attribute, value) {
                (0x31, inst @ 1..=3, Some(35), StandardValue::Uint(v)) => {
                    self.sensor_35[usize::from(inst - 1)] = v;
                    Ok(())
                }
                (0x34, 1, Some(7), StandardValue::Real(f)) => {
                    self.gas_factor = f;
                    Ok(())
                }
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            Ok(self.state)
        }

        fn reset_application(&mut self, kind: ResetKind) {
            if self.reset_count < self.resets.len() {
                self.resets[self.reset_count] = Some(kind);
                self.reset_count += 1;
            }
            if kind == ResetKind::RestoreDefaults {
                self.int_sp = 0;
                self.real_sp = 0.0;
                self.override_mode = ValveOverride::Normal;
                self.active_gas_sensor = 1;
                self.gas_std_id = 13;
                self.sensor_35 = [0; 3];
            }
        }
    }

    fn pair(input: u16, output: u16) -> IoAssemblyPair {
        IoAssemblyPair::new(Some(input), Some(output))
    }

    fn collect_classes(dict: &impl ObjectDictionary) -> ([u16; 16], usize) {
        let mut ids = [0u16; 16];
        let mut len = 0usize;
        dict.for_each_class_id(&mut |id| {
            if len < ids.len() {
                ids[len] = id;
                len += 1;
            }
        });
        (ids, len)
    }

    #[test]
    fn emfc_poll_and_predefined_mappings_validate_directions_formats_and_explicit_precedence() {
        let full_caps = DeviceCapabilities::emfc().with_real();
        let emfc = Emfc::with_capabilities(TestEmfc::new(full_caps), full_caps);

        // All valid INT and REAL EMFC Poll pairs: {2, 6, 7, 8, 14, 18, 19, 20, 21, 23}
        for (input, output, in_len, out_len) in [
            (2, 7, 3, 2),
            (6, 8, 8, 3),
            (21, 7, 7, 2),
            (14, 19, 5, 4),
            (18, 20, 14, 5),
            (23, 19, 13, 4),
        ] {
            let poll = emfc.poll_mapping(pair(input, output)).unwrap();
            assert_eq!(
                poll,
                IoMapping::new(
                    AssemblyEndpoint::new(input, in_len),
                    AssemblyEndpoint::new(output, out_len),
                )
            );
            let pre = emfc
                .predefined_mapping(PredefinedConnection::Poll, pair(input, output))
                .unwrap();
            assert_eq!(pre, poll);
        }

        // Unidirectional predefined mappings
        let in_only = emfc
            .predefined_mapping(
                PredefinedConnection::ChangeOfState,
                IoAssemblyPair::new(Some(23), None),
            )
            .unwrap();
        assert_eq!(in_only, IoMapping::new(AssemblyEndpoint::new(23, 13), None));
        let out_only = emfc
            .predefined_mapping(
                PredefinedConnection::Cyclic,
                IoAssemblyPair::new(None, Some(8)),
            )
            .unwrap();
        assert_eq!(out_only, IoMapping::new(None, AssemblyEndpoint::new(8, 3)));

        // BitStrobe and Explicit connection constraints (including invalid IDs on Explicit)
        let strobe = emfc
            .predefined_mapping(
                PredefinedConnection::BitStrobe,
                IoAssemblyPair::new(Some(2), None),
            )
            .unwrap();
        assert_eq!(strobe, IoMapping::new(AssemblyEndpoint::new(2, 3), None));
        assert_eq!(
            emfc.predefined_mapping(
                PredefinedConnection::BitStrobe,
                IoAssemblyPair::new(Some(18), None),
            )
            .unwrap_err(),
            CipError::InvalidParameter
        );
        assert_eq!(
            emfc.predefined_mapping(PredefinedConnection::BitStrobe, pair(2, 7))
                .unwrap_err(),
            CipError::InvalidParameter
        );
        assert_eq!(
            emfc.predefined_mapping(PredefinedConnection::Explicit, IoAssemblyPair::EMPTY)
                .unwrap(),
            IoMapping::EMPTY
        );
        assert_eq!(
            emfc.predefined_mapping(
                PredefinedConnection::Explicit,
                IoAssemblyPair::new(Some(2), None),
            )
            .unwrap_err(),
            CipError::InvalidParameter
        );
        assert_eq!(
            emfc.predefined_mapping(
                PredefinedConnection::Explicit,
                IoAssemblyPair::new(None, Some(999)),
            )
            .unwrap_err(),
            CipError::InvalidParameter
        );

        // Reversed directions & mixed INT/REAL rejected
        for (input, output) in [
            (7, 2),
            (8, 6),
            (19, 14),
            (20, 18),
            (7, 21),
            (19, 23),
            (2, 19),
            (21, 20),
            (14, 7),
            (23, 8),
        ] {
            assert_eq!(
                emfc.poll_mapping(pair(input, output)).unwrap_err(),
                CipError::InvalidAttributeValue
            );
        }
    }

    #[test]
    fn all_ten_emfc_assemblies_encode_and_decode_wire_layouts() {
        let full_caps = DeviceCapabilities::emfc().with_real();
        let mut emfc = Emfc::with_capabilities(TestEmfc::new(full_caps), full_caps);
        let mut out = [0u8; 16];

        // Input 2: [status, flow_le]
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 2, 3), &mut out),
            Ok(3)
        );
        assert_eq!(&out[..3], &[0x01, 0xE8, 0x03]);
        // Input 6: [status, flow, sp, override, valve]
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 6, 3), &mut out),
            Ok(8)
        );
        assert_eq!(
            &out[..8],
            &[
                0x01,
                0xE8,
                0x03,
                0xD0,
                0x07,
                ValveOverride::Normal.as_u8(),
                0x2C,
                0x01,
            ]
        );
        // Input 21: [status, flow, pressure, temperature]
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 21, 3), &mut out),
            Ok(7)
        );
        assert_eq!(&out[..7], &[0x01, 0xE8, 0x03, 0xF4, 0x01, 0xF6, 0xFF]);
        // Input 14: [status, flow_f32]
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 14, 3), &mut out),
            Ok(5)
        );
        assert_eq!(out[0], 0x05);
        assert_eq!(&out[1..5], &1.25f32.to_le_bytes());
        // Input 18: [status, flow, sp, override, valve]
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 18, 3), &mut out),
            Ok(14)
        );
        assert_eq!(&out[1..5], &1.25f32.to_le_bytes());
        assert_eq!(&out[5..9], &(-2.5f32).to_le_bytes());
        assert_eq!(out[9], ValveOverride::Normal.as_u8());
        assert_eq!(&out[10..14], &0.125f32.to_le_bytes());
        // Input 23: [status, flow, pressure, temperature]
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 23, 3), &mut out),
            Ok(13)
        );
        assert_eq!(&out[5..9], &9.25f32.to_le_bytes());
        assert_eq!(&out[9..13], &(-18.5f32).to_le_bytes());

        // Output 7, 8, 19, 20
        assert_eq!(
            emfc.dispatch(
                Request::set_attribute(0x04, 7, 3, &1234i16.to_le_bytes()),
                &mut [],
            ),
            Ok(0)
        );
        assert_eq!(emfc.app().int_sp, 1234);
        assert_eq!(
            emfc.dispatch(
                Request::set_attribute(0x04, 8, 3, &[ValveOverride::Hold.as_u8(), 0x34, 0x12]),
                &mut [],
            ),
            Ok(0)
        );
        assert_eq!(emfc.app().override_mode, ValveOverride::Hold);
        assert_eq!(emfc.app().int_sp, 0x1234);
        assert_eq!(
            emfc.dispatch(
                Request::set_attribute(0x04, 19, 3, &4.5f32.to_le_bytes()),
                &mut [],
            ),
            Ok(0)
        );
        assert_eq!(emfc.app().real_sp.to_bits(), 4.5f32.to_bits());
        let mut out20 = [0u8; 5];
        out20[0] = ValveOverride::Open.as_u8();
        out20[1..5].copy_from_slice(&7.25f32.to_le_bytes());
        assert_eq!(
            emfc.dispatch(Request::set_attribute(0x04, 20, 3, &out20), &mut []),
            Ok(0)
        );
        assert_eq!(emfc.app().override_mode, ValveOverride::Open);
        assert_eq!(emfc.app().real_sp.to_bits(), 7.25f32.to_bits());

        // Input assembly does not support SET (0x10) -> ServiceNotSupported (0x08)
        assert_eq!(
            emfc.dispatch(Request::set_attribute(0x04, 21, 3, &[0; 7]), &mut []),
            Err(ExplicitError::from(CipError::ServiceNotSupported))
        );
    }

    #[test]
    fn assembly_class0_and_attr4_size_reflect_capabilities() {
        let mut out = [0u8; 8];

        // Full EMFC (actuator + real): {2, 6, 7, 8, 14, 18, 19, 20, 21, 23} => max=23, count=10
        let full_caps = DeviceCapabilities::emfc().with_real();
        let mut full = Emfc::with_capabilities(TestEmfc::new(full_caps), full_caps);
        assert_eq!(
            full.dispatch(Request::get_attribute(0x04, 0, 1), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 2);
        assert_eq!(
            full.dispatch(Request::get_attribute(0x04, 0, 2), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 23);
        assert_eq!(
            full.dispatch(Request::get_attribute(0x04, 0, 3), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 10);

        for (inst, expected_size, is_output) in [
            (2u16, 3u16, false),
            (6, 8, false),
            (7, 2, true),
            (8, 3, true),
            (14, 5, false),
            (18, 14, false),
            (19, 4, true),
            (20, 5, true),
            (21, 7, false),
            (23, 13, false),
        ] {
            assert_eq!(
                full.dispatch(Request::get_attribute(0x04, inst, 4), &mut out),
                Ok(2)
            );
            assert_eq!(u16::from_le_bytes([out[0], out[1]]), expected_size);
            let expected_err = if is_output {
                CipError::AttributeNotSettable
            } else {
                CipError::ServiceNotSupported
            };
            assert_eq!(
                full.dispatch(
                    Request::set_attribute(0x04, inst, 4, &expected_size.to_le_bytes()),
                    &mut [],
                ),
                Err(ExplicitError::from(expected_err))
            );
        }

        // Minimal EMFC (no actuator, with REAL): {2, 7, 14, 19, 21, 23} => max=23, count=6
        let minimal_caps = DeviceCapabilities::emfc().without_actuator();
        let mut minimal = Emfc::with_capabilities(TestEmfc::new(minimal_caps), minimal_caps);
        assert_eq!(
            minimal.dispatch(Request::get_attribute(0x04, 0, 2), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 23);
        assert_eq!(
            minimal.dispatch(Request::get_attribute(0x04, 0, 3), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 6);
        assert_eq!(
            minimal.dispatch(Request::get_attribute(0x04, 6, 4), &mut out),
            Err(ExplicitError::from(CipError::ObjectDoesNotExist))
        );
        assert_eq!(
            minimal.dispatch(Request::get_attribute(0x04, 23, 4), &mut out),
            Ok(2)
        );

        // Minimal INT-only EMFC (no actuator, no REAL): {2, 7, 21} => max=21, count=3
        let int_only_caps = DeviceCapabilities::emfc().without_actuator().without_real();
        let mut int_only = Emfc::with_capabilities(TestEmfc::new(int_only_caps), int_only_caps);
        assert_eq!(
            int_only.dispatch(Request::get_attribute(0x04, 0, 2), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 21);
        assert_eq!(
            int_only.dispatch(Request::get_attribute(0x04, 0, 3), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 3);
        assert_eq!(
            int_only.dispatch(Request::get_attribute(0x04, 23, 4), &mut out),
            Err(ExplicitError::from(CipError::ObjectDoesNotExist))
        );
        assert_eq!(
            minimal.dispatch(Request::set_attribute(0x04, 0, 1, &[2, 0]), &mut []),
            Err(ExplicitError::from(CipError::ServiceNotSupported))
        );
    }

    #[test]
    fn three_sensor_instances_and_gas_calibration_0x4b() {
        let full_caps = DeviceCapabilities::emfc().with_real();
        let mut emfc = Emfc::with_capabilities(TestEmfc::new(full_caps), full_caps);
        let mut out = [0u8; 16];

        // Class 0x31 Instance 0: Max Instance = 3, Num Instances = 3
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 0, 2), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 3);
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 0, 3), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 3);

        // Sensor 1..=3 INT values, Instance 4 -> ObjectDoesNotExist
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 1, 6), &mut out),
            Ok(2)
        );
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 1000);
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 2, 6), &mut out),
            Ok(2)
        );
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 500);
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 3, 6), &mut out),
            Ok(2)
        );
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), -10);
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 4, 6), &mut out),
            Err(ExplicitError::from(CipError::ObjectDoesNotExist))
        );

        // Subclass attr 99 only on sensor instance 1
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 1, 99), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 1);
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 2, 99), &mut out),
            Err(ExplicitError::from(CipError::AttributeNotSupported))
        );

        // Class 0x34 Gas Calibration: Class 0 attrs & service 0x4B Get_All_Instances
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x34, 0, 2), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 1);
        assert_eq!(
            emfc.dispatch(Request::service(0x4B, 0x34, 0, &[]), &mut out),
            Ok(8)
        );
        assert_eq!(&out[..8], &[1, 0, 1, 0, 13, 0, 1, 0]);
        assert_eq!(
            emfc.dispatch(Request::service(0x4B, 0x34, 0, &[0]), &mut out),
            Err(ExplicitError::from(CipError::TooMuchData))
        );

        // Sensor Attr 35 cross-validation with 0x34/1/4 (currently sensor 1)
        assert_eq!(
            emfc.dispatch(
                Request::set_attribute(0x31, 2, 35, &1u16.to_le_bytes()),
                &mut [],
            ),
            Err(ExplicitError::from(CipError::InvalidAttributeValue))
        );
        assert_eq!(
            emfc.dispatch(
                Request::set_attribute(0x31, 1, 35, &1u16.to_le_bytes()),
                &mut [],
            ),
            Ok(0)
        );
        emfc.app_mut().active_gas_sensor = 2;
        assert_eq!(
            emfc.dispatch(
                Request::set_attribute(0x31, 2, 35, &1u16.to_le_bytes()),
                &mut [],
            ),
            Ok(0)
        );
        // RO attrs 3 and 4 rejected with AttributeNotSettable (0x0E)
        assert_eq!(
            emfc.dispatch(
                Request::set_attribute(0x34, 1, 4, &2u16.to_le_bytes()),
                &mut [],
            ),
            Err(ExplicitError::from(CipError::AttributeNotSettable))
        );

        // class IDs include 0x32 and 0x34 when enabled
        let (classes, count) = collect_classes(&emfc);
        assert_eq!(&classes[..count], &[0x04, 0x30, 0x31, 0x32, 0x33, 0x34]);
        assert!(
            emfc.declares(ObjectPath::instance(0x34, 0), 0x4B),
            "0x34/0 service 0x4B declared"
        );
    }

    #[test]
    fn int_real_mutual_exclusion_and_reset_kinds() {
        let full_caps = DeviceCapabilities::emfc().with_real();
        let mut emfc = Emfc::with_capabilities(TestEmfc::new(full_caps), full_caps);
        emfc.app_mut().nv_backed = true;
        let mut out = [0u8; 8];

        // Switch sensor 2 to REAL while Idle and no I/O active
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 2, 3), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], DataType::Int.as_u8());
        assert_eq!(
            emfc.dispatch(
                Request::set_attribute(0x31, 2, 3, &[DataType::Real.as_u8()]),
                &mut [],
            ),
            Ok(0)
        );
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 2, 6), &mut out),
            Ok(4)
        );
        assert_eq!(&out[..4], &9.25f32.to_le_bytes());

        // Type 0 (PowerCycle) retains NV/cached REAL DataType
        emfc.reset_application(ResetKind::PowerCycle);
        assert_eq!(emfc.app().resets[0], Some(ResetKind::PowerCycle));
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 2, 3), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], DataType::Real.as_u8());

        // Open INT I/O connection (21 / 7) -> blocks REAL I/O and Data_Type writes
        emfc.validate_io_assemblies(pair(21, 7)).unwrap();
        emfc.io_connection_opened(pair(21, 7));
        assert_eq!(
            emfc.validate_io_assemblies(pair(23, 19)),
            Err(CipError::ObjectStateConflict)
        );
        assert_eq!(
            emfc.dispatch(
                Request::set_attribute(0x31, 1, 3, &[DataType::Real.as_u8()]),
                &mut [],
            ),
            Err(ExplicitError::from(CipError::ObjectStateConflict))
        );

        // Close I/O connection -> releases lock so REAL I/O is allowed
        emfc.io_connection_closed(pair(21, 7));
        emfc.validate_io_assemblies(pair(23, 19)).unwrap();

        // Type 1 (RestoreDefaults) resets DataType slots to INT (0xC3) and resets app defaults
        emfc.reset_application(ResetKind::RestoreDefaults);
        assert_eq!(emfc.app().resets[1], Some(ResetKind::RestoreDefaults));
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 2, 3), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], DataType::Int.as_u8());
        assert_eq!(emfc.app().nv_data_types, [DataType::Int.as_u8(); 5]);
    }

    #[test]
    fn emfc_device_group2_poll_and_identity_reset_types() {
        let id = identity(ProductIdentity {
            vendor_id: 0x1234,
            product_code: 0x0027,
            major_revision: 1,
            minor_revision: 2,
            serial_number: 0xAABB_CCDD,
        });
        assert_eq!(id.device_type, DEVICE_TYPE);
        let cfg = DeviceConfig::group2_only(MacId::new(2).unwrap(), id);
        let full_caps = DeviceCapabilities::emfc().with_real();
        let mut dev: EmfcDevice<_, NoStorage, 64, 16> =
            new_device(cfg, TestEmfc::new(full_caps), full_caps);
        dev.select_poll(DEFAULT_POLL_PAIR).unwrap();

        // Complete Duplicate MAC check -> Online
        assert_eq!(dev.pending_frame().unwrap().id().raw(), 0x417);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(1_000);
        assert_eq!(dev.pending_frame().unwrap().id().raw(), 0x417);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(2_000);
        assert_eq!(dev.state(), NetworkState::Online);

        // Check Identity Device Type (0x01/1/2 = 0x27) & Message Router Object_list (0x02/1/1)
        let mut out = [0u8; 32];
        assert_eq!(
            dev.dispatch(Request::get_attribute(0x01, 1, 2), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), DEVICE_TYPE);
        let list_len = dev
            .dispatch(Request::get_attribute(0x02, 1, 1), &mut out)
            .unwrap();
        let count = usize::from(u16::from_le_bytes([out[0], out[1]]));
        assert_eq!(list_len, 2 + count * 2);
        let mut has_gas_cal = false;
        let mut has_sensor = false;
        let (pairs, remainder) = out[2..list_len].as_chunks::<2>();
        assert!(remainder.is_empty(), "class list has even byte length");
        for &pair_bytes in pairs {
            let class_id = u16::from_le_bytes(pair_bytes);
            if class_id == 0x34 {
                has_gas_cal = true;
            }
            if class_id == 0x31 {
                has_sensor = true;
            }
        }
        assert!(has_sensor && has_gas_cal, "EMFC exposes 0x31 and 0x34");

        // Local Identity Reset Type 0 vs Type 1
        dev.dispatch(
            Request::set_attribute(0x31, 3, 3, &[DataType::Real.as_u8()]),
            &mut [],
        )
        .unwrap();
        assert_eq!(
            dev.dispatch(Request::get_attribute(0x31, 3, 3), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], DataType::Real.as_u8());

        // Type 0 retains DataType
        dev.dispatch(Request::service(0x05, 0x01, 1, &[0]), &mut out)
            .unwrap();
        assert_eq!(
            dev.dictionary().app().resets[0],
            Some(ResetKind::PowerCycle)
        );
        assert_eq!(
            dev.dispatch(Request::get_attribute(0x31, 3, 3), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], DataType::Real.as_u8());

        // Type 1 restores INT default
        dev.dispatch(Request::service(0x05, 0x01, 1, &[1]), &mut out)
            .unwrap();
        assert_eq!(
            dev.dictionary().app().resets[1],
            Some(ResetKind::RestoreDefaults)
        );
        assert_eq!(
            dev.dispatch(Request::get_attribute(0x31, 3, 3), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], DataType::Int.as_u8());

        // Invalid reset type rejected with InvalidParameter (0x20)
        assert_eq!(
            dev.dispatch(Request::service(0x05, 0x01, 1, &[2]), &mut out),
            Err(ExplicitError::from(CipError::InvalidParameter))
        );
    }

    #[test]
    fn profile_conversions_default_and_exception_bitflags() {
        let mut emfc = Emfc::<TestEmfc>::default();
        assert_eq!(emfc.capabilities(), DeviceCapabilities::emfc());
        assert_eq!(emfc.as_mut().active_representation(), Ok(DataType::Int));
        let profile: FlowControllerProfile<_, SENSOR_INSTANCES> = emfc.into();
        let back = Emfc::from(profile);
        assert_eq!(back.as_ref().capabilities(), DeviceCapabilities::emfc());

        let mut b0 = EmfcDeviceException0::FLOW_LOW | EmfcDeviceException0::VALVE_HIGH;
        assert!(b0.contains(EmfcDeviceException0::FLOW_LOW), "FLOW_LOW set");
        b0 &= EmfcDeviceException0::VALVE_HIGH;
        assert_eq!(u8::from(b0), 0x20);
        assert_eq!(
            EmfcDeviceException0::from(0x20),
            EmfcDeviceException0::VALVE_HIGH
        );

        let b1 = EmfcDeviceException1::PRESSURE_HIGH | EmfcDeviceException1::TEMP_LOW;
        assert_eq!(b1.bits(), 0x06);
        assert!(
            b1.intersects(EmfcDeviceException1::PRESSURE_HIGH),
            "PRESSURE_HIGH set"
        );
    }

    #[test]
    fn emfc_init_in_place_and_nv_failure_propagation_end_to_end() {
        use devicenet_core::{CanFrame, CanId};

        let full_caps = DeviceCapabilities::emfc().with_real();
        let mut emfc_slot = MaybeUninit::<Emfc<TestEmfc>>::uninit();
        let emfc_ref = Emfc::init_in_place(&mut emfc_slot, TestEmfc::new(full_caps), full_caps);
        assert_eq!(emfc_ref.capabilities(), full_caps);

        let cfg = DeviceConfig::group2_only(
            MacId::new(2).unwrap(),
            identity(ProductIdentity {
                vendor_id: 0x1234,
                product_code: 0x0027,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 2,
            }),
        );
        let mut dev_slot = MaybeUninit::<EmfcDevice<TestEmfc, NoStorage, 64, 32>>::uninit();
        let mut app = TestEmfc::new(full_caps);
        app.nv_backed = true;
        let dev = init_device_in_place(&mut dev_slot, cfg, app, full_caps);
        dev.select_poll(DEFAULT_POLL_PAIR).unwrap();

        dev.tx_result(TxOutcome::Sent);
        dev.on_time(1_000);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(2_000);
        assert_eq!(dev.state(), NetworkState::Online);

        // Wire 0x4B allocate Explicit + Poll.
        let msg6 = CanId::new(0x416).unwrap();
        let msg4 = CanId::new(0x414).unwrap();
        dev.on_frame(&CanFrame::new(msg6, &[1, 0x4b, 3, 1, 3, 1]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0xcb, 0]);
        dev.tx_result(TxOutcome::Sent);

        // Fail NV on Poll EPR set (0x05/2/9) -> StoreOperationFailure propagated from sync_nv.
        dev.dictionary_mut().app_mut().fail_nv = true;
        dev.on_frame(&CanFrame::new(msg4, &[1, 0x10, 5, 2, 9, 100, 0]).unwrap())
            .unwrap();
        assert_eq!(
            dev.pending_frame().unwrap().data(),
            &[1, 0x94, CipError::StoreOperationFailure as u8, 0xff],
            "Emfc try_io_connection_opened must propagate StoreOperationFailure"
        );
        dev.tx_result(TxOutcome::Sent);

        // Instance 2 remains Configuring (1).
        dev.on_frame(&CanFrame::new(msg4, &[1, 0x0e, 5, 2, 1]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x8e, 1]);
        dev.tx_result(TxOutcome::Sent);

        // Clear NV failure -> EPR succeeds and transitions Instance 2 to Established (3).
        dev.dictionary_mut().app_mut().fail_nv = false;
        dev.on_frame(&CanFrame::new(msg4, &[1, 0x10, 5, 2, 9, 100, 0]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x90, 100, 0]);
        dev.tx_result(TxOutcome::Sent);

        dev.on_frame(&CanFrame::new(msg4, &[1, 0x0e, 5, 2, 1]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x8e, 3]);
        dev.tx_result(TxOutcome::Sent);

        // Reset(1) (RestoreDefaults) propagates StoreOperationFailure via try_reset_application.
        dev.dictionary_mut().app_mut().fail_nv = true;
        assert_eq!(
            dev.reset_with(ResetKind::RestoreDefaults),
            Err(CipError::StoreOperationFailure)
        );
        let mut out = [0u8; 8];
        assert_eq!(
            dev.dispatch(Request::service(0x05, 1, 1, &[1]), &mut out),
            Err(ExplicitError::from(CipError::StoreOperationFailure))
        );
    }
}
