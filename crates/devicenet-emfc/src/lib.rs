//! Enhanced Mass Flow Controller (EMFC, device type `0x27`) for `DeviceNet`.
//!
//! Implement [`SemiconductorDevice`] once for your hardware. [`Emfc`] exposes
//! three S-Analog Sensor instances (`0x31/1` flow, `0x31/2` upstream pressure,
//! `0x31/3` upstream temperature) through the shared [`FlowControllerProfile`]
//! class registry. [`EmfcDevice`] includes the transport and built-in classes.
//! Both types work without `std` or heap allocation.
//!
//! # Assembly selection
//!
//! CIP Vol. 1 Ed. 3.37 Tables 6-39.6–8 require the following controller
//! assemblies. Input means produced by the device. A connection fixes the
//! numeric representation for the duration of active I/O (§6-39.8.1).
//!
//! | Format | Inputs | Outputs |
//! | --- | --- | --- |
//! | `INT` | 2, 6, 21 | 7, 8 |
//! | `REAL` | 14, 18, 23 | 19, 20 |
//!
//! [`new_device`] and [`init_device_in_place`] bind [`DEFAULT_POLL_PAIR`] (2, 7)
//! when Poll is enabled. Call [`Device::select_poll`] before allocation to change it.
//! For pressure and temperature, select
//! input 21 or 23. A complete controller supplies both numeric formats,
//! the actuator and at least one gas calibration instance (Table 6-39.1).
//!
//! # Read an upstream sample
//!
//! This example implements just the INT callbacks. [`DeviceConfig::new`]
//! selects local mode, so no CAN controller is needed.
//!
//! ```
//! # fn main() -> Result<(), devicenet_emfc::devicenet_core::ExplicitError> {
//! use devicenet_emfc::cip_semiconductor_objects::{IntInputs, IntOutputCommand, IntUpstream};
//! use devicenet_emfc::devicenet_core::{AssemblyEndpoint, MacId, Request};
//! use devicenet_emfc::{
//!     CipError, DeviceCapabilities, DeviceConfig, EmfcDevice, IoAssemblyPair, IoMapping,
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
//! let cfg = DeviceConfig::new(
//!     MacId::new(2).unwrap(),
//!     identity(ProductIdentity {
//!         vendor_id: 0x1234,
//!         product_code: 0x0027,
//!         major_revision: 1,
//!         minor_revision: 1,
//!         serial_number: 0x0000_0001,
//!     }),
//! );
//! let caps = DeviceCapabilities::emfc().without_real().without_gas_calibration();
//! let mut dev: EmfcDevice<_> = new_device(cfg, App { setpoint: 500 }, caps);
//! let poll = dev.dictionary().poll_mapping(IoAssemblyPair::new(Some(21), Some(7)))?;
//! assert_eq!(
//!     poll,
//!     IoMapping::new(AssemblyEndpoint::new(21, 7), AssemblyEndpoint::new(7, 2))
//! );
//! let mut out = [0u8; 8];
//! let len = dev.dispatch(Request::get_attribute(0x04, 21, 3), &mut out)?;
//! assert_eq!(&out[..len], &[0x00, 0xF4, 0x01, 0xE8, 0x03, 0xFA, 0x00]);
//! # Ok(())
//! # }
//! ```
//!
//! # Read flow and upstream values on the host
//!
//! Enable `host-codec` for scanner-side assembly codecs. Input 23 contains
//! one status byte and three little-endian REAL values, after reassembly.
//!
//! ```
//! # #[cfg(feature = "host-codec")]
//! # fn main() -> Result<(), devicenet_emfc::CipError> {
//! use devicenet_emfc::{
//!     AssemblyLayout, RealOutputCommand, decode_real_input_assembly, encode_real_output_assembly,
//! };
//!
//! let input = [
//!     0,                   // Status
//!     0, 0, 0x48, 0x41,    // Flow 12.5
//!     0, 0, 0xc8, 0x42,    // Pressure 100
//!     0, 0, 0xc8, 0x41,    // Temperature 25
//! ];
//! let sample = decode_real_input_assembly(AssemblyLayout::Input23, &input)?;
//! let upstream = sample.upstream.expect("input 23 includes both upstream sensors");
//! assert_eq!((sample.flow, upstream.pressure, upstream.temperature), (12.5, 100.0, 25.0));
//! let mut output = [0; 4];
//! let command = RealOutputCommand::Setpoint(20.0);
//! let n = encode_real_output_assembly(AssemblyLayout::Output19, command, &mut output)?;
//! assert_eq!(&output[..n], &20.0_f32.to_le_bytes());
//! # Ok(())
//! # }
//! # #[cfg(not(feature = "host-codec"))]
//! # fn main() {}
//! ```

#![no_std]
#![forbid(unsafe_code)]

use core::mem::MaybeUninit;

use cip_semiconductor_objects::ProfileKind;

pub use cip_semiconductor_objects;
pub use devicenet_core;
pub use devicenet_device;

#[cfg(feature = "host-codec")]
pub use cip_semiconductor_objects::{
    AssemblyLayout, IntInputs, IntOutputCommand, RealInputs, RealOutputCommand,
    decode_int_input_assembly, decode_real_input_assembly, encode_int_output_assembly,
    encode_real_output_assembly,
};
pub use cip_semiconductor_objects::{
    DataType, DeviceCapabilities, EmfcDeviceException0, EmfcDeviceException1,
    FlowControllerProfile, SemiconductorDevice,
};
pub use devicenet_core::{CipError, Identity, IoAssemblyPair, IoMapping, PredefinedConnection};
pub use devicenet_device::{Device, DeviceConfig, NoStorage};

const PROFILE: ProfileKind = ProfileKind::Emfc;

/// CIP Device Type for Enhanced Mass Flow Controller (`0x27` = `39`, CIP Vol. 1 Ed. 3.37 §6-39).
pub const DEVICE_TYPE: u16 = PROFILE.device_type();

/// Number of S-Analog Sensor (`0x31`) instances required for EMFC (`3`, CIP Vol. 1 Table 6-39.1).
pub const SENSOR_INSTANCES: u16 = PROFILE.sensors();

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

/// Manufacturing fields for the EMFC Identity object (`0x01/1`).
///
/// [`identity`] and [`ProductIdentity::into_identity`] set the product's device
/// type to [`DEVICE_TYPE`] at compile time.
pub type ProductIdentity = cip_semiconductor_objects::ProductIdentity<DEVICE_TYPE>;

/// Constructs an EMFC [`Identity`] with `device_type` pinned to [`DEVICE_TYPE`] (`0x27`).
#[must_use]
pub const fn identity(product: ProductIdentity) -> Identity {
    product.into_identity()
}

/// [`Device`] specialized for an [`Emfc`] profile application.
///
/// `EXP_CAP` reserves `7..=65535` bytes for explicit messages (default 64).
/// `IO_CAP` reserves `16..=255` bytes for each I/O image (default 32). The largest
/// EMFC assembly implemented here is input 18 at 14 bytes. Choose a larger
/// capacity if required by a vendor assembly. See [`Device::new`].
pub type EmfcDevice<A, S = NoStorage, const EXP_CAP: usize = 64, const IO_CAP: usize = 32> =
    Device<Emfc<A>, S, EXP_CAP, IO_CAP>;

/// Creates an [`EmfcDevice`] with the supplied application and fixed capabilities.
///
/// Start with [`DeviceCapabilities::emfc`] for the controller profile. The
/// constructor sets the Identity object type to [`DEVICE_TYPE`] and keeps the
/// other manufacturing fields. On Poll-enabled transports, the initial pair
/// is [`DEFAULT_POLL_PAIR`] (2, 7). A Type 1 reset restores that pair.
#[inline]
#[must_use]
pub fn new_device<A: SemiconductorDevice, S, const EXP_CAP: usize, const IO_CAP: usize>(
    mut config: DeviceConfig,
    app: A,
    capabilities: DeviceCapabilities,
) -> EmfcDevice<A, S, EXP_CAP, IO_CAP> {
    config.identity.device_type = DEVICE_TYPE;
    let mut node = Device::new(config, Emfc::with_capabilities(app, capabilities));
    bind_default_poll(&mut node);
    node
}

// Tables 6-29.6 and 6-39.6. The default 3/2-byte pair always fits the
// device's minimum I/O capacity and a newly created node has no owner.
fn bind_default_poll<A, S, const E: usize, const I: usize>(node: &mut EmfcDevice<A, S, E, I>) {
    let result = node.configure_poll(DEFAULT_POLL_MAPPING);
    debug_assert!(
        matches!(result, Ok(()) | Err(CipError::ServiceNotSupported)),
        "a Poll-enabled device must accept the standard 2/7 mapping"
    );
}

/// Initializes an [`EmfcDevice`] in caller-owned [`MaybeUninit`] storage.
///
/// Applies the same identity and default Poll settings as [`new_device`].
/// The returned reference borrows `slot`. Reusing a slot does not run the
/// previous device's destructor. See [`Device::init_in_place`] for capacity
/// constraints and how the transport is initialized.
///
/// # Examples
///
/// ```
/// use core::mem::MaybeUninit;
/// use devicenet_emfc::{DeviceCapabilities, DeviceConfig, EmfcDevice, NoStorage,
///                     SemiconductorDevice, init_device_in_place};
///
/// // Keep 128 bytes for explicit messages and use the default I/O capacity.
/// type Node<A> = EmfcDevice<A, NoStorage, 128>;
///
/// fn boot<A: SemiconductorDevice>(
///     slot: &mut MaybeUninit<Node<A>>,
///     config: DeviceConfig,
///     app: A,
/// ) -> &mut Node<A> {
///     init_device_in_place(slot, config, app, DeviceCapabilities::emfc())
/// }
/// ```
#[inline]
#[must_use]
pub fn init_device_in_place<
    A: SemiconductorDevice,
    S,
    const EXP_CAP: usize,
    const IO_CAP: usize,
>(
    slot: &mut MaybeUninit<EmfcDevice<A, S, EXP_CAP, IO_CAP>>,
    mut config: DeviceConfig,
    app: A,
    capabilities: DeviceCapabilities,
) -> &mut EmfcDevice<A, S, EXP_CAP, IO_CAP> {
    config.identity.device_type = DEVICE_TYPE;
    let node = Device::init_in_place(slot, config, Emfc::with_capabilities(app, capabilities));
    bind_default_poll(node);
    node
}

/// Enhanced Mass Flow Controller dictionary with `3` S-Analog Sensor instances.
///
/// The [`FlowControllerProfile`] owns the shared application state and class
/// registry (CIP Vol. 1 Ed. 3.37 Table 6-39.1).
pub type Emfc<A> = cip_semiconductor_objects::FlowController<A, SENSOR_INSTANCES>;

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
    use devicenet_core::{
        AssemblyEndpoint, ExplicitError, MacId, NetworkState, ObjectDictionary, ObjectPath,
        Request, ResetKind, RoutedDictionary, TxOutcome,
    };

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
                    return Err(CipError::AttributeNotSupported);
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
        // Assembly revision, CIP Vol. 1 Ed. 3.37 Table 5A-5.3.
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 3);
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
                minor_revision: 1,
                serial_number: 2,
            }),
        );
        let mut dev_slot = MaybeUninit::<EmfcDevice<TestEmfc, NoStorage, 64, 32>>::uninit();
        let mut app = TestEmfc::new(full_caps);
        app.nv_backed = true;
        app.nv_data_types.fill(DataType::Real.as_u8());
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

        // The store must differ from the INT factory value to exercise a failed save.
        dev.dictionary_mut()
            .app_mut()
            .nv_data_types
            .fill(DataType::Real.as_u8());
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

    #[test]
    fn profile_constructors_pin_identity_and_retain_factory_poll_after_remapping() {
        let caps = DeviceCapabilities::emfc();
        let product = ProductIdentity {
            vendor_id: 0x1234,
            product_code: 0x0042,
            major_revision: 1,
            minor_revision: 2,
            serial_number: 0xABCD_1234,
        };
        let mut wrong = identity(product);
        wrong.device_type = 0x1A;
        let config = DeviceConfig::group2_only(MacId::new(7).unwrap(), wrong);
        let mut standard: EmfcDevice<_> = new_device(config, TestEmfc::new(caps), caps);
        let mut slot: MaybeUninit<EmfcDevice<TestEmfc>> = MaybeUninit::uninit();
        let placed = init_device_in_place(&mut slot, config, TestEmfc::new(caps), caps);

        for node in [&mut standard, placed] {
            assert_eq!(node.identity(), &identity(product));
            assert_eq!(node.poll_mapping(), Some(DEFAULT_POLL_MAPPING));
            let mut out = [0; 2];
            assert_eq!(
                node.dispatch(Request::get_attribute(1, 1, 2), &mut out),
                Ok(2)
            );
            assert_eq!(u16::from_le_bytes(out), DEVICE_TYPE);
            node.select_poll(pair(18, 20)).unwrap();
            node.reset_with(ResetKind::PowerCycle).unwrap();
            assert_eq!(node.poll_mapping().unwrap().instances(), pair(18, 20));
            node.reset_with(ResetKind::RestoreDefaults).unwrap();
            assert_eq!(node.poll_mapping(), Some(DEFAULT_POLL_MAPPING));
        }
        let local: EmfcDevice<_> = new_device(
            DeviceConfig::new(config.mac, wrong),
            TestEmfc::new(caps),
            caps,
        );
        assert_eq!(local.identity().device_type, DEVICE_TYPE);
        assert_eq!(local.poll_mapping(), None);
    }
}
