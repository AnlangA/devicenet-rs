//! Mass Flow Controller (MFC, device type `0x1A`) for `DeviceNet`.
//!
//! Implement [`SemiconductorDevice`] once for your hardware. [`Mfc`] exposes its
//! flow sensor (`0x31/1`), supervisor, valve and controller through the shared
//! [`FlowControllerProfile`] class registry. Gas calibration is optional. Use
//! [`MfcDevice`] to include the transport and built-in classes. Both types work
//! without `std` or heap allocation.
//!
//! # Assembly selection
//!
//! CIP Vol. 1 Ed. 3.37 Tables 6-29.6–8 require the following controller
//! assemblies. Input means produced by the device. A connection fixes the
//! numeric representation for the duration of active I/O (§6-29.6).
//!
//! | Format | Inputs | Outputs |
//! | --- | --- | --- |
//! | `INT` | 2, 6 | 7, 8 |
//! | `REAL` | 14, 18 | 19, 20 |
//!
//! [`new_device`] and [`init_device_in_place`] bind [`DEFAULT_POLL_PAIR`] (2, 7)
//! when Poll is enabled. Call [`Device::select_poll`] before allocation to change it.
//! A complete controller supplies both
//! `INT` and `REAL` callbacks and supports the actuator (Table 6-29.1).
//!
//! # Read a local INT sample
//!
//! This small example implements just the INT callbacks. [`DeviceConfig::new`]
//! selects local mode, so no CAN controller is needed.
//!
//! ```
//! # fn main() -> Result<(), devicenet_mfc::devicenet_core::ExplicitError> {
//! use devicenet_mfc::cip_semiconductor_objects::{IntInputs, IntOutputCommand};
//! use devicenet_mfc::devicenet_core::{AssemblyEndpoint, MacId, Request};
//! use devicenet_mfc::{
//!     CipError, DEFAULT_POLL_MAPPING, DEFAULT_POLL_PAIR, DeviceCapabilities, DeviceConfig,
//!     IoMapping, MfcDevice, ProductIdentity, SemiconductorDevice, identity, new_device,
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
//!     MacId::new(4).unwrap(),
//!     identity(ProductIdentity {
//!         vendor_id: 0x1234,
//!         product_code: 0x0001,
//!         major_revision: 1,
//!         minor_revision: 1,
//!         serial_number: 0x0000_0001,
//!     }),
//! );
//! let caps = DeviceCapabilities::mfc().without_real();
//! let mut dev: MfcDevice<_> = new_device(cfg, App { setpoint: 500 }, caps);
//! let poll = dev.dictionary().poll_mapping(DEFAULT_POLL_PAIR)?;
//! assert_eq!(poll, DEFAULT_POLL_MAPPING);
//! assert_eq!(
//!     poll,
//!     IoMapping::new(AssemblyEndpoint::new(2, 3), AssemblyEndpoint::new(7, 2))
//! );
//! let mut out = [0u8; 8];
//! let len = dev.dispatch(Request::get_attribute(0x04, 2, 3), &mut out)?;
//! assert_eq!(&out[..len], &[0x00, 0xF4, 0x01]);
//! # Ok(())
//! # }
//! ```
//!
//! # Decode a Poll reply on the host
//!
//! Enable `host-codec` for scanner-side assembly codecs. Pass the assembled
//! payload without CAN or fragmentation headers.
//!
//! ```
//! # #[cfg(feature = "host-codec")]
//! # fn main() -> Result<(), devicenet_mfc::CipError> {
//! use devicenet_mfc::{
//!     AssemblyLayout, IntOutputCommand, decode_int_input_assembly, encode_int_output_assembly,
//! };
//!
//! let sample = decode_int_input_assembly(AssemblyLayout::Input2, &[0, 0xf4, 0x01])?;
//! assert_eq!(sample.flow, 500);
//! let mut output = [0; 2];
//! let command = IntOutputCommand::Setpoint(750);
//! let n = encode_int_output_assembly(AssemblyLayout::Output7, command, &mut output)?;
//! assert_eq!(&output[..n], &750_i16.to_le_bytes());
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
    DataType, DeviceCapabilities, FlowControllerProfile, MfcDeviceException, SemiconductorDevice,
};
pub use devicenet_core::{CipError, Identity, IoAssemblyPair, IoMapping, PredefinedConnection};
pub use devicenet_device::{Device, DeviceConfig, NoStorage};

const PROFILE: ProfileKind = ProfileKind::Mfc;

/// CIP Device Type for Mass Flow Controller (`0x1A` = `26`, CIP Vol. 1 Ed. 3.37 §6-29).
pub const DEVICE_TYPE: u16 = PROFILE.device_type();

/// Number of S-Analog Sensor (`0x31`) instances for MFC (`1`, CIP Vol. 1 §6-29.1 Table 6-29.1).
pub const SENSOR_INSTANCES: u16 = PROFILE.sensors();

/// Primary mass flow sensor instance (`0x31/1`, CIP Vol. 1 §6-29.1.2 Table 6-29.2).
pub const FLOW_SENSOR_INSTANCE: u16 =
    cip_semiconductor_objects::protocol::sensor_instance::MASSFLOW;

/// Control valve actuator instance (`0x32/1`, CIP Vol. 1 §6-29.1 Table 6-29.1).
pub const ACTUATOR_INSTANCE: u16 = 1;

/// Mass flow closed-loop controller instance (`0x33/1`, CIP Vol. 1 §6-29.1 Table 6-29.1).
pub const CONTROLLER_INSTANCE: u16 = 1;

/// Default Poll mapping (`Input 2` = `3` bytes, `Output 7` = `2` bytes), CIP Vol. 1 Tables 6-29.6/7.
pub const DEFAULT_POLL_MAPPING: IoMapping = cip_semiconductor_objects::DEFAULT_POLL_MAPPING;

/// Default Poll assembly instance pair (`Input 2`, `Output 7`), CIP Vol. 1 Tables 6-29.6/7.
pub const DEFAULT_POLL_PAIR: IoAssemblyPair = DEFAULT_POLL_MAPPING.instances();

/// Manufacturing fields for the MFC Identity object (`0x01/1`).
///
/// [`identity`] and [`ProductIdentity::into_identity`] set the product's device
/// type to [`DEVICE_TYPE`] at compile time.
pub type ProductIdentity = cip_semiconductor_objects::ProductIdentity<DEVICE_TYPE>;

/// Constructs an MFC [`Identity`] with `device_type` pinned to [`DEVICE_TYPE`] (`0x1A`).
#[must_use]
pub const fn identity(product: ProductIdentity) -> Identity {
    product.into_identity()
}

/// [`Device`] specialized for an [`Mfc`] profile application.
///
/// `EXP_CAP` reserves `7..=65535` bytes for explicit messages (default 64).
/// `IO_CAP` reserves `16..=255` bytes for each I/O image (default 32). The largest
/// MFC assembly implemented here is input 18 at 14 bytes. Choose a larger
/// capacity if required by a vendor assembly. See [`Device::new`].
pub type MfcDevice<A, S = NoStorage, const EXP_CAP: usize = 64, const IO_CAP: usize = 32> =
    Device<Mfc<A>, S, EXP_CAP, IO_CAP>;

/// Creates an [`MfcDevice`] with the supplied application and fixed capabilities.
///
/// Start with [`DeviceCapabilities::mfc`] for the controller profile. The
/// constructor sets the Identity object type to [`DEVICE_TYPE`] and keeps the
/// other manufacturing fields. On Poll-enabled transports, the initial pair
/// is [`DEFAULT_POLL_PAIR`] (2, 7). A Type 1 reset restores that pair.
#[inline]
#[must_use]
pub fn new_device<A: SemiconductorDevice, S, const EXP_CAP: usize, const IO_CAP: usize>(
    mut config: DeviceConfig,
    app: A,
    capabilities: DeviceCapabilities,
) -> MfcDevice<A, S, EXP_CAP, IO_CAP> {
    config.identity.device_type = DEVICE_TYPE;
    let mut node = Device::new(config, Mfc::with_capabilities(app, capabilities));
    bind_default_poll(&mut node);
    node
}

// Tables 6-29.6 and 6-39.6. The default 3/2-byte pair always fits the
// device's minimum I/O capacity and a newly created node has no owner.
fn bind_default_poll<A, S, const E: usize, const I: usize>(node: &mut MfcDevice<A, S, E, I>) {
    let result = node.configure_poll(DEFAULT_POLL_MAPPING);
    debug_assert!(
        matches!(result, Ok(()) | Err(CipError::ServiceNotSupported)),
        "a Poll-enabled device must accept the standard 2/7 mapping"
    );
}

/// Initializes an [`MfcDevice`] in caller-owned [`MaybeUninit`] storage.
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
/// use devicenet_mfc::{DeviceCapabilities, DeviceConfig, MfcDevice, NoStorage,
///                     SemiconductorDevice, init_device_in_place};
///
/// // Keep 128 bytes for explicit messages and use the default I/O capacity.
/// type Node<A> = MfcDevice<A, NoStorage, 128>;
///
/// fn boot<A: SemiconductorDevice>(
///     slot: &mut MaybeUninit<Node<A>>,
///     config: DeviceConfig,
///     app: A,
/// ) -> &mut Node<A> {
///     init_device_in_place(slot, config, app, DeviceCapabilities::mfc())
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
    slot: &mut MaybeUninit<MfcDevice<A, S, EXP_CAP, IO_CAP>>,
    mut config: DeviceConfig,
    app: A,
    capabilities: DeviceCapabilities,
) -> &mut MfcDevice<A, S, EXP_CAP, IO_CAP> {
    config.identity.device_type = DEVICE_TYPE;
    let node = Device::init_in_place(slot, config, Mfc::with_capabilities(app, capabilities));
    bind_default_poll(node);
    node
}

/// Mass Flow Controller dictionary with `1` S-Analog Sensor instance.
///
/// The [`FlowControllerProfile`] owns the shared application state and class
/// registry (CIP Vol. 1 Ed. 3.37 Table 6-29.1).
pub type Mfc<A> = cip_semiconductor_objects::FlowController<A, SENSOR_INSTANCES>;

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<MfcDeviceException>();
    assert_send_sync::<ProductIdentity>();
    assert_send_sync::<Mfc<()>>();
    assert_send_sync::<MfcDevice<()>>();
};

#[cfg(test)]
mod tests {
    use super::*;
    use cip_semiconductor_objects::{
        ExceptionStatus, IntInputs, IntOutputCommand, RealInputs, RealOutputCommand, StandardValue,
        SupervisorEvent, SupervisorState, ValveOverride,
    };
    use devicenet_core::{
        AssemblyEndpoint, ExplicitError, ExtendedDictionary, IoAssemblyMap, MacId,
        ObjectDictionary, ObjectPath, Request, ResetKind, RoutedDictionary,
    };
    use devicenet_device::NonvolatileStore;

    #[derive(Clone)]
    struct TestMfcApp {
        caps: DeviceCapabilities,
        state: SupervisorState,
        int_status: ExceptionStatus,
        int_flow: i16,
        int_setpoint: i16,
        int_valve: i16,
        override_mode: ValveOverride,
        real_status: ExceptionStatus,
        real_flow: f32,
        real_setpoint: f32,
        real_valve: f32,
        nv_types: [DataType; 3], // 0x31/1, 0x32/1, 0x33/1
        fail_nv: bool,
        nv_units: u16,
        resets: [Option<ResetKind>; 4],
        reset_count: usize,
        events: [Option<SupervisorEvent>; 8],
        event_count: usize,
    }

    impl TestMfcApp {
        fn new(caps: DeviceCapabilities) -> Self {
            Self {
                caps,
                state: SupervisorState::Idle,
                int_status: ExceptionStatus::from_bits(0x03),
                int_flow: -300,
                int_setpoint: 0x1234,
                int_valve: 450,
                override_mode: ValveOverride::Normal,
                real_status: ExceptionStatus::from_bits(0x05),
                real_flow: 12.5,
                real_setpoint: 25.25,
                real_valve: 60.0,
                nv_types: [DataType::Int; 3],
                fail_nv: false,
                nv_units: 0x1001,
                resets: [None; 4],
                reset_count: 0,
                events: [None; 8],
                event_count: 0,
            }
        }
    }

    impl Default for TestMfcApp {
        fn default() -> Self {
            Self::new(DeviceCapabilities::mfc())
        }
    }

    impl SemiconductorDevice for TestMfcApp {
        #[expect(
            clippy::unnecessary_literal_bound,
            reason = "SemiconductorDevice::product_name borrows from self"
        )]
        fn product_name(&self) -> &str {
            "Mass Flow Controller"
        }

        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            Ok(IntInputs {
                status: self.int_status,
                flow: self.int_flow,
                setpoint: self.int_setpoint,
                valve: self.int_valve,
                override_mode: self.override_mode,
                upstream: None,
            })
        }

        fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
            if let Some(sp) = command.setpoint() {
                self.int_setpoint = sp;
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
                status: self.real_status,
                flow: self.real_flow,
                setpoint: self.real_setpoint,
                valve: self.real_valve,
                override_mode: self.override_mode,
                upstream: None,
            })
        }

        fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
            if !self.caps.supports_real() {
                return Err(CipError::AttributeNotSupported);
            }
            if let Some(sp) = command.setpoint() {
                self.real_setpoint = sp;
            }
            if let Some(mode) = command.override_mode() {
                self.override_mode = mode;
            }
            if let Some(v) = command.valve() {
                self.real_valve = v;
            }
            Ok(())
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            match (path.class, path.instance, path.attribute) {
                (0x31, 1, Some(3)) => Ok(StandardValue::Usint(self.nv_types[0].as_u8())),
                (0x32, 1, Some(3)) if self.caps.supports_actuator() => {
                    Ok(StandardValue::Usint(self.nv_types[1].as_u8()))
                }
                (0x33, 1, Some(3)) => Ok(StandardValue::Usint(self.nv_types[2].as_u8())),
                (0x31, 1, Some(4)) => Ok(StandardValue::Uint(self.nv_units)),
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            if self.fail_nv && path.attribute == Some(3) {
                return Err(CipError::StoreOperationFailure);
            }
            match (path.class, path.instance, path.attribute, value) {
                (0x31, 1, Some(3), StandardValue::Usint(raw)) => {
                    self.nv_types[0] = DataType::try_from(raw)?;
                    Ok(())
                }
                (0x32, 1, Some(3), StandardValue::Usint(raw)) if self.caps.supports_actuator() => {
                    self.nv_types[1] = DataType::try_from(raw)?;
                    Ok(())
                }
                (0x33, 1, Some(3), StandardValue::Usint(raw)) => {
                    self.nv_types[2] = DataType::try_from(raw)?;
                    Ok(())
                }
                (0x31, 1, Some(4), StandardValue::Uint(units)) => {
                    self.nv_units = units;
                    Ok(())
                }
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            Ok(self.state)
        }

        fn supervisor_event(&mut self, event: SupervisorEvent) {
            if self.event_count < self.events.len() {
                self.events[self.event_count] = Some(event);
                self.event_count += 1;
            }
        }

        fn reset_application(&mut self, kind: ResetKind) {
            if self.reset_count < self.resets.len() {
                self.resets[self.reset_count] = Some(kind);
                self.reset_count += 1;
            }
            self.int_setpoint = 0;
            self.real_setpoint = 0.0;
            self.override_mode = ValveOverride::Normal;
            if kind == ResetKind::RestoreDefaults {
                // The profile restores Data_Type through the persistence hook.
                self.nv_units = 0x1001;
            }
        }
    }

    #[derive(Default)]
    struct MemStore {
        boi: Option<u8>,
        clears: usize,
    }

    impl NonvolatileStore for MemStore {
        fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
            if key.class == 0x03 && key.attribute == Some(3) {
                if let Some(v) = self.boi {
                    out[0] = v;
                    return Ok(Some(1));
                }
                return Ok(None);
            }
            Ok(None)
        }

        fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
            if key.class == 0x03 && key.attribute == Some(3) {
                self.boi = Some(data[0]);
            }
            Ok(())
        }

        fn clear_all(&mut self) -> Result<(), CipError> {
            self.boi = None;
            self.clears += 1;
            Ok(())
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
    fn mfc_poll_and_predefined_mappings_validate_direction_format_and_explicit_precedence() {
        assert_eq!(DEVICE_TYPE, 0x1A);
        assert_eq!(
            DEFAULT_POLL_MAPPING,
            IoMapping::new(AssemblyEndpoint::new(2, 3), AssemblyEndpoint::new(7, 2))
        );
        assert_eq!(DEFAULT_POLL_PAIR, pair(2, 7));

        let full_caps = DeviceCapabilities::mfc_with_actuator().with_real();
        let mfc = Mfc::with_capabilities(TestMfcApp::new(full_caps), full_caps);

        // All 4 paired Poll configurations + reversed/mixed/EMFC rejections.
        for (input, output, in_len, out_len) in
            [(2, 7, 3, 2), (6, 8, 8, 3), (14, 19, 5, 4), (18, 20, 14, 5)]
        {
            let map = mfc.poll_mapping(pair(input, output)).unwrap();
            assert_eq!(
                map,
                IoMapping::new(
                    AssemblyEndpoint::new(input, in_len),
                    AssemblyEndpoint::new(output, out_len),
                )
            );
            assert_eq!(
                mfc.poll_mapping(pair(output, input)),
                Err(CipError::InvalidAttributeValue)
            );
        }
        assert_eq!(
            mfc.poll_mapping(pair(2, 19)),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            mfc.poll_mapping(pair(14, 7)),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            mfc.poll_mapping(pair(21, 7)),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            mfc.poll_mapping(pair(23, 19)),
            Err(CipError::InvalidAttributeValue)
        );

        // Predefined mappings allow omitted directions and validate BitStrobe <= 8B.
        assert_eq!(
            mfc.predefined_mapping(
                PredefinedConnection::ChangeOfState,
                IoAssemblyPair::new(Some(2), None),
            ),
            Ok(IoMapping::new(AssemblyEndpoint::new(2, 3), None))
        );
        assert_eq!(
            mfc.predefined_mapping(
                PredefinedConnection::BitStrobe,
                IoAssemblyPair::new(Some(6), None),
            ),
            Ok(IoMapping::new(AssemblyEndpoint::new(6, 8), None))
        );
        assert_eq!(
            mfc.predefined_mapping(
                PredefinedConnection::BitStrobe,
                IoAssemblyPair::new(Some(18), None),
            ),
            Err(CipError::InvalidParameter)
        );
        assert_eq!(
            mfc.predefined_mapping(PredefinedConnection::Cyclic, pair(7, 2)),
            Err(CipError::InvalidAttributeValue)
        );

        // Explicit rejects ANY non-empty pair (even invalid/EMFC IDs) with InvalidParameter first.
        assert_eq!(
            mfc.predefined_mapping(PredefinedConnection::Explicit, IoAssemblyPair::EMPTY),
            Ok(IoMapping::EMPTY)
        );
        assert_eq!(
            mfc.predefined_mapping(
                PredefinedConnection::Explicit,
                IoAssemblyPair::new(Some(999), None),
            ),
            Err(CipError::InvalidParameter)
        );

        // CIP Vol. 1 Ed. 3.37 Table 6-29.1 requires both valve and controller.
        let standard = Mfc::<TestMfcApp>::default();
        assert_eq!(standard.capabilities(), DeviceCapabilities::mfc());
        assert!(standard.poll_mapping(pair(6, 8)).is_ok());
        let reduced = DeviceCapabilities::mfc().without_actuator();
        let minimal = Mfc::with_capabilities(TestMfcApp::new(reduced), reduced);
        assert_eq!(
            minimal.poll_mapping(pair(6, 8)),
            Err(CipError::InvalidAttributeValue)
        );
        assert!(minimal.poll_mapping(pair(14, 19)).is_ok());

        let int_only = Mfc::with_capabilities(
            TestMfcApp::new(DeviceCapabilities::mfc().without_real()),
            DeviceCapabilities::mfc().without_real(),
        );
        assert_eq!(
            int_only.poll_mapping(pair(14, 19)),
            Err(CipError::InvalidAttributeValue)
        );
    }

    #[test]
    fn mfc_assemblies_2_6_7_8_14_18_19_20_encode_decode_and_gate_capabilities() {
        let full_caps = DeviceCapabilities::mfc_with_actuator().with_real();
        let mut mfc = Mfc::with_capabilities(TestMfcApp::new(full_caps), full_caps);
        let mut out = [0u8; 16];

        // Assembly 2 (INT Status + Flow, 3B)
        assert_eq!(
            mfc.dispatch(Request::get_attribute(4, 2, 3), &mut out),
            Ok(3)
        );
        assert_eq!(&out[..3], &[0x03, 0xd4, 0xfe]);

        // Assembly 6 (INT Status + Flow + Setpoint + Override + Valve, 8B)
        assert_eq!(
            mfc.dispatch(Request::get_attribute(4, 6, 3), &mut out),
            Ok(8)
        );
        assert_eq!(&out[..8], &[0x03, 0xd4, 0xfe, 0x34, 0x12, 0, 0xc2, 0x01]);

        // Assembly 7 (INT Setpoint output, 2B)
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(4, 7, 3, &(-500i16).to_le_bytes()),
                &mut out,
            ),
            Ok(0)
        );
        assert_eq!(
            mfc.dispatch(Request::get_attribute(4, 7, 3), &mut out),
            Ok(2)
        );
        assert_eq!(&out[..2], &(-500i16).to_le_bytes());

        // Assembly 8 (INT Override + Setpoint output, 3B)
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(4, 8, 3, &[ValveOverride::Open.as_u8(), 0x10, 0x01]),
                &mut out,
            ),
            Ok(0)
        );
        assert_eq!(
            mfc.dispatch(Request::get_attribute(4, 8, 3), &mut out),
            Ok(3)
        );
        assert_eq!(&out[..3], &[ValveOverride::Open.as_u8(), 0x10, 0x01]);

        // Assembly 14 (REAL Status + Flow, 5B)
        assert_eq!(
            mfc.dispatch(Request::get_attribute(4, 14, 3), &mut out),
            Ok(5)
        );
        assert_eq!(out[0], 0x05);
        assert_eq!(&out[1..5], &12.5f32.to_le_bytes());

        // Assembly 19 (REAL Setpoint output, 4B)
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(4, 19, 3, &42.5f32.to_le_bytes()),
                &mut out,
            ),
            Ok(0)
        );
        assert_eq!(
            mfc.dispatch(Request::get_attribute(4, 19, 3), &mut out),
            Ok(4)
        );
        assert_eq!(&out[..4], &42.5f32.to_le_bytes());

        // Assembly 20 (REAL Override + Setpoint output, 5B)
        let mut a20 = [0u8; 5];
        a20[0] = ValveOverride::Hold.as_u8();
        a20[1..5].copy_from_slice(&77.25f32.to_le_bytes());
        assert_eq!(
            mfc.dispatch(Request::set_attribute(4, 20, 3, &a20), &mut out),
            Ok(0)
        );
        assert_eq!(
            mfc.dispatch(Request::get_attribute(4, 20, 3), &mut out),
            Ok(5)
        );
        assert_eq!(&out[..5], &a20);

        // Assembly 18 (REAL Status + Flow + Setpoint + Override + Valve, 14B)
        assert_eq!(
            mfc.dispatch(Request::get_attribute(4, 18, 3), &mut out),
            Ok(14)
        );
        assert_eq!(out[0], 0x05);
        assert_eq!(&out[1..5], &12.5f32.to_le_bytes());
        assert_eq!(&out[5..9], &77.25f32.to_le_bytes());
        assert_eq!(out[9], ValveOverride::Hold.as_u8());
        assert_eq!(&out[10..14], &60.0f32.to_le_bytes());

        // EMFC assemblies 21 and 23 do not exist on MFC.
        for emfc_inst in [21, 23] {
            assert_eq!(
                mfc.dispatch(Request::get_attribute(4, emfc_inst, 3), &mut out),
                Err(ExplicitError::from(CipError::ObjectDoesNotExist))
            );
        }

        // Minimal MFC without actuator hides {6, 8, 18, 20}; without actuator or REAL hides {6, 8, 14, 18, 19, 20}.
        let reduced = DeviceCapabilities::mfc().without_actuator();
        let mut minimal = Mfc::with_capabilities(TestMfcApp::new(reduced), reduced);
        for hidden in [6, 8, 18, 20] {
            assert_eq!(
                minimal.dispatch(Request::get_attribute(4, hidden, 3), &mut out),
                Err(ExplicitError::from(CipError::ObjectDoesNotExist))
            );
        }
        let int_only_caps = reduced.without_real();
        let mut int_only = Mfc::with_capabilities(TestMfcApp::new(int_only_caps), int_only_caps);
        for hidden in [6, 8, 14, 18, 19, 20] {
            assert_eq!(
                int_only.dispatch(Request::get_attribute(4, hidden, 3), &mut out),
                Err(ExplicitError::from(CipError::ObjectDoesNotExist))
            );
        }
    }

    #[test]
    fn assembly_class0_and_attribute4_size_match_capabilities() {
        let mut out = [0u8; 8];

        // 1) Reduced configuration {2, 7, 14, 19} -> max=19, count=4
        let reduced = DeviceCapabilities::mfc().without_actuator();
        let mut basic = Mfc::with_capabilities(TestMfcApp::new(reduced), reduced);
        assert_eq!(
            basic.dispatch(Request::get_attribute(4, 0, 1), &mut out),
            Ok(2)
        );
        // Assembly revision, CIP Vol. 1 Ed. 3.37 Table 5A-5.3.
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 3);
        assert_eq!(
            basic.dispatch(Request::get_attribute(4, 0, 2), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 19);
        assert_eq!(
            basic.dispatch(Request::get_attribute(4, 0, 3), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 4);
        assert_eq!(
            basic.dispatch(Request::set_attribute(4, 0, 2, &[8, 0]), &mut out),
            Err(ExplicitError::from(CipError::ServiceNotSupported))
        );

        // 1b) Basic INT-only MFC {2, 7} -> max=7, count=2
        let int_caps = reduced.without_real();
        let mut int_mfc = Mfc::with_capabilities(TestMfcApp::new(int_caps), int_caps);
        assert_eq!(
            int_mfc.dispatch(Request::get_attribute(4, 0, 2), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 7);
        assert_eq!(
            int_mfc.dispatch(Request::get_attribute(4, 0, 3), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 2);

        // 2) Actuator MFC (REAL enabled by default) {2, 6, 7, 8, 14, 18, 19, 20} -> max=20, count=8
        let mut act = Mfc::new(TestMfcApp::default());
        assert_eq!(
            act.dispatch(Request::get_attribute(4, 0, 2), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 20);
        assert_eq!(
            act.dispatch(Request::get_attribute(4, 0, 3), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 8);

        // 3) Actuator + REAL MFC {2, 6, 7, 8, 14, 18, 19, 20} -> max=20, count=8
        let full_caps = DeviceCapabilities::mfc_with_actuator().with_real();
        let mut full = Mfc::with_capabilities(TestMfcApp::new(full_caps), full_caps);
        assert_eq!(
            full.dispatch(Request::get_attribute(4, 0, 2), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 20);
        assert_eq!(
            full.dispatch(Request::get_attribute(4, 0, 3), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 8);

        for (inst, expected_size, is_output) in [
            (2u16, 3u16, false),
            (6, 8, false),
            (7, 2, true),
            (8, 3, true),
            (14, 5, false),
            (18, 14, false),
            (19, 4, true),
            (20, 5, true),
        ] {
            assert_eq!(
                full.dispatch(Request::get_attribute(4, inst, 4), &mut out),
                Ok(2)
            );
            assert_eq!(u16::from_le_bytes([out[0], out[1]]), expected_size);
            let expected_err = if is_output {
                CipError::AttributeNotSettable
            } else {
                CipError::ServiceNotSupported
            };
            assert_eq!(
                full.dispatch(Request::set_attribute(4, inst, 4, &[0, 0]), &mut out),
                Err(ExplicitError::from(expected_err))
            );
        }
    }

    #[test]
    fn datatype_and_int_real_mutual_exclusion() {
        let full_caps = DeviceCapabilities::mfc_with_actuator().with_real();
        let mut mfc = Mfc::with_capabilities(TestMfcApp::new(full_caps), full_caps);
        let mut out = [0u8; 8];

        // Default representation is INT (0xC3).
        assert_eq!(mfc.active_representation(), Ok(DataType::Int));
        assert_eq!(
            mfc.dispatch(Request::get_attribute(0x31, 1, 3), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], DataType::Int.as_u8());

        // Set all Data_Type instances to REAL (0xCA) when idle and no I/O is open.
        for class in [0x31, 0x32, 0x33] {
            assert_eq!(
                mfc.dispatch(
                    Request::set_attribute(class, 1, 3, &[DataType::Real.as_u8()]),
                    &mut out,
                ),
                Ok(0)
            );
        }
        assert_eq!(mfc.active_representation(), Ok(DataType::Real));
        assert_eq!(
            mfc.dispatch(Request::get_attribute(0x30, 1, 12), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], 0x05);

        // Open INT I/O connection (2, 7) -> active_io_format becomes INT.
        mfc.validate_io_assemblies(pair(2, 7)).unwrap();
        mfc.io_connection_opened(pair(2, 7));
        assert_eq!(mfc.active_representation(), Ok(DataType::Int));
        assert_eq!(
            mfc.dispatch(Request::get_attribute(0x30, 1, 12), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], 0x03);

        // Same-format INT (6, 8) allowed; conflicting REAL (14, 19) rejected.
        mfc.validate_io_assemblies(pair(6, 8)).unwrap();
        mfc.io_connection_opened(pair(6, 8));
        assert_eq!(
            mfc.validate_io_assemblies(pair(14, 19)),
            Err(CipError::ObjectStateConflict)
        );

        // Explicit Data_Type change & REAL output write blocked while INT I/O active.
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(0x31, 1, 3, &[DataType::Real.as_u8()]),
                &mut out,
            ),
            Err(ExplicitError::from(CipError::ObjectStateConflict))
        );
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(4, 19, 3, &1.0f32.to_le_bytes()),
                &mut out,
            ),
            Err(ExplicitError::from(CipError::ObjectStateConflict))
        );

        // Closing one connection retains lock; closing the last releases lock.
        mfc.io_connection_closed(pair(2, 7));
        assert_eq!(
            mfc.validate_io_assemblies(pair(14, 19)),
            Err(CipError::ObjectStateConflict)
        );
        mfc.io_connection_closed(pair(6, 8));

        // Now REAL I/O (14, 19) opens and blocks INT (2, 7) + INT output write (7).
        mfc.validate_io_assemblies(pair(14, 19)).unwrap();
        mfc.io_connection_opened(pair(14, 19));
        assert_eq!(mfc.active_representation(), Ok(DataType::Real));
        assert_eq!(
            mfc.validate_io_assemblies(pair(2, 7)),
            Err(CipError::ObjectStateConflict)
        );
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(4, 7, 3, &10i16.to_le_bytes()),
                &mut out,
            ),
            Err(ExplicitError::from(CipError::ObjectStateConflict))
        );
    }

    #[test]
    fn reset_kind_type0_vs_type1_and_mfc_device_integration() {
        let id = identity(ProductIdentity {
            vendor_id: 0x1234,
            product_code: 0x0001,
            major_revision: 1,
            minor_revision: 2,
            serial_number: 0xdead_beef,
        });
        assert_eq!(id.device_type, DEVICE_TYPE);
        let cfg = DeviceConfig::group2_only(MacId::new(4).unwrap(), id);

        let full_caps = DeviceCapabilities::mfc_with_actuator().with_real();
        let mut slot: MaybeUninit<MfcDevice<TestMfcApp, MemStore>> = MaybeUninit::uninit();
        let dev = init_device_in_place(&mut slot, cfg, TestMfcApp::new(full_caps), full_caps);
        let store = MemStore {
            boi: Some(1),
            ..MemStore::default()
        };
        dev.bind_storage(store).unwrap();
        dev.select_poll(DEFAULT_POLL_PAIR).unwrap();

        let mut out = [0u8; 32];
        // Message Router Object_list includes 0x01..0x05, (0x2B if cos/cyclic), 0x30..0x33 (no 0x34).
        let list_len = dev
            .dispatch(Request::get_attribute(2, 1, 1), &mut out)
            .unwrap();
        let count = usize::from(u16::from_le_bytes([out[0], out[1]]));
        assert_eq!(list_len, 2 + count * 2);
        let mut classes = [0u16; 16];
        for (slot, pair_bytes) in classes.iter_mut().zip(out[2..list_len].as_chunks::<2>().0) {
            *slot = u16::from_le_bytes(*pair_bytes);
        }
        let has_ack = dev
            .dispatch(Request::get_attribute(0x2b, 0, 1), &mut out)
            .is_ok();
        let expected_classes: &[u16] = if has_ack {
            &[0x01, 0x02, 0x03, 0x04, 0x05, 0x2b, 0x30, 0x31, 0x32, 0x33]
        } else {
            &[0x01, 0x02, 0x03, 0x04, 0x05, 0x30, 0x31, 0x32, 0x33]
        };
        assert_eq!(&classes[..count], expected_classes);

        // Store REAL and SCCM. Inductance (0x2002) is invalid for flow (Table 6-29.11).
        for class in [0x31, 0x32, 0x33] {
            assert_eq!(
                dev.dispatch(
                    Request::set_attribute(class, 1, 3, &[DataType::Real.as_u8()]),
                    &mut out,
                ),
                Ok(0)
            );
        }
        assert_eq!(
            dev.dispatch(
                Request::set_attribute(0x31, 1, 4, &0x2002u16.to_le_bytes()),
                &mut out,
            ),
            Err(ExplicitError::from(CipError::InvalidAttributeValue))
        );
        assert_eq!(
            dev.dispatch(
                Request::set_attribute(0x31, 1, 4, &0x1400u16.to_le_bytes()),
                &mut out,
            ),
            Ok(0)
        );
        assert_eq!(
            dev.dispatch(
                Request::set_attribute(4, 19, 3, &33.5f32.to_le_bytes()),
                &mut out,
            ),
            Ok(0)
        );

        // Invalid Identity Reset type (2) rejected with InvalidParameter.
        assert_eq!(
            dev.dispatch(Request::service(0x05, 1, 1, &[2]), &mut out),
            Err(ExplicitError::from(CipError::InvalidParameter))
        );

        // Type 0 (PowerCycle): retains NV DataType (0xCA), NV Units (0x1400), and BOI (1).
        assert_eq!(
            dev.dispatch(Request::service(0x05, 1, 1, &[0]), &mut out),
            Ok(0)
        );
        assert_eq!(
            dev.dictionary().app().resets[0],
            Some(ResetKind::PowerCycle)
        );
        assert_eq!(
            dev.dictionary().app().real_setpoint.to_bits(),
            0.0f32.to_bits()
        );
        assert_eq!(read_u8(dev, 0x31, 1, 3), DataType::Real.as_u8());
        assert_eq!(read_u16(dev, 0x31, 1, 4), 0x1400);
        assert_eq!(read_u8(dev, 3, 1, 3), 1);

        // Type 1 (RestoreDefaults): clears NV store, resets BOI=0, DataType=INT (0xC3), Units=0x1001.
        assert_eq!(
            dev.dispatch(Request::service(0x05, 1, 1, &[1]), &mut out),
            Ok(0)
        );
        assert_eq!(
            dev.dictionary().app().resets[1],
            Some(ResetKind::RestoreDefaults)
        );
        for class in [0x31, 0x32, 0x33] {
            assert_eq!(read_u8(dev, class, 1, 3), DataType::Int.as_u8());
        }
        assert_eq!(read_u16(dev, 0x31, 1, 4), 0x1001);
        assert_eq!(read_u8(dev, 3, 1, 3), 0);
    }

    fn read_u8<S: NonvolatileStore>(
        dev: &mut MfcDevice<TestMfcApp, S>,
        class: u16,
        inst: u16,
        attr: u16,
    ) -> u8 {
        let mut out = [0u8; 4];
        assert_eq!(
            dev.dispatch(Request::get_attribute(class, inst, attr), &mut out),
            Ok(1)
        );
        out[0]
    }

    fn read_u16<S: NonvolatileStore>(
        dev: &mut MfcDevice<TestMfcApp, S>,
        class: u16,
        inst: u16,
        attr: u16,
    ) -> u16 {
        let mut out = [0u8; 4];
        assert_eq!(
            dev.dispatch(Request::get_attribute(class, inst, attr), &mut out),
            Ok(2)
        );
        u16::from_le_bytes([out[0], out[1]])
    }

    struct VendorClass;
    impl RoutedDictionary for VendorClass {
        fn declares(&self, path: ObjectPath, _service: u8) -> bool {
            path.class == 0x70
        }
    }
    impl ObjectDictionary for VendorClass {
        fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
            // A vendor extension must not advertise the disabled Gas Calibration
            // class as its own (Vol. 1 Ed. 3.37 §§4-10.2.1, 6-29.1).
            visit(0x34);
            visit(0x70);
        }

        fn dispatch(
            &mut self,
            request: Request<'_>,
            output: &mut [u8],
        ) -> Result<usize, ExplicitError> {
            if request.path.class == 0x70 && request.service == 0x0E {
                output[0] = 0xab;
                Ok(1)
            } else {
                Err(CipError::PathDestinationUnknown.into())
            }
        }
    }

    #[test]
    fn extended_dictionary_and_profile_conversions_round_trip() {
        let profile = FlowControllerProfile::<_, SENSOR_INSTANCES>::new(
            TestMfcApp::default(),
            DeviceCapabilities::mfc(),
        );
        let mut mfc = Mfc::from(profile);
        assert_eq!(mfc.as_ref().capabilities(), DeviceCapabilities::mfc());
        assert_eq!(mfc.as_mut().active_representation(), Ok(DataType::Int));
        let back: FlowControllerProfile<_, SENSOR_INSTANCES> = mfc.into();

        let ext = ExtendedDictionary::new(Mfc::from_profile(back), VendorClass);
        assert_eq!(
            ext.poll_mapping(DEFAULT_POLL_PAIR),
            Ok(DEFAULT_POLL_MAPPING)
        );
        let (ids, count) = collect_classes(&ext);
        assert_eq!(&ids[..count], &[0x04, 0x30, 0x31, 0x32, 0x33, 0x70]);

        // MfcDeviceException bitflags compose cleanly.
        let mut flags = MfcDeviceException::FLOW_LOW | MfcDeviceException::VALVE_HIGH;
        assert!(flags.contains(MfcDeviceException::FLOW_LOW), "FLOW_LOW set");
        assert!(
            flags.intersects(MfcDeviceException::VALVE_HIGH),
            "VALVE_HIGH set"
        );
        flags &= MfcDeviceException::FLOW_LOW;
        assert_eq!(flags.bits(), 0x02);
        assert_eq!(u8::from(flags), 0x02);
        assert_eq!(MfcDeviceException::from(0x02), MfcDeviceException::FLOW_LOW);
    }

    #[test]
    fn mfc_device_nv_failure_propagates_on_io_open_and_reset_type1_and_init_in_place() {
        use devicenet_core::{CanFrame, CanId, TxOutcome};

        let mut mfc_slot = MaybeUninit::<Mfc<TestMfcApp>>::uninit();
        let mfc_ref = Mfc::init_in_place(
            &mut mfc_slot,
            TestMfcApp::default(),
            DeviceCapabilities::mfc().with_real(),
        );
        assert_eq!(
            mfc_ref.capabilities(),
            DeviceCapabilities::mfc().with_real()
        );

        let cfg = DeviceConfig::group2_only(
            MacId::new(2).unwrap(),
            identity(ProductIdentity {
                vendor_id: 0x1234,
                product_code: 0x001A,
                major_revision: 1,
                minor_revision: 1,
                serial_number: 1,
            }),
        );
        let mut dev_slot = MaybeUninit::<MfcDevice<TestMfcApp, NoStorage, 64, 32>>::uninit();
        let dev = init_device_in_place(
            &mut dev_slot,
            cfg,
            TestMfcApp::new(DeviceCapabilities::mfc().with_real()),
            DeviceCapabilities::mfc().with_real(),
        );
        dev.select_poll(DEFAULT_POLL_PAIR).unwrap();

        // Bring online via DupMAC check.
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(1_000);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(2_000);

        // Wire 0x4B allocate Explicit + Poll.
        let msg6 = CanId::new(0x416).unwrap();
        let msg4 = CanId::new(0x414).unwrap();
        dev.on_frame(&CanFrame::new(msg6, &[1, 0x4b, 3, 1, 3, 1]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0xcb, 0]);
        dev.tx_result(TxOutcome::Sent);

        // Start from REAL so selecting the INT assembly requires a write.
        dev.dictionary_mut().app_mut().nv_types.fill(DataType::Real);
        // Inject StoreOperationFailure during Set(0x05/2/9 EPR = 100 ms) -> try_io_connection_opened.
        dev.dictionary_mut().app_mut().fail_nv = true;
        dev.on_frame(&CanFrame::new(msg4, &[1, 0x10, 5, 2, 9, 100, 0]).unwrap())
            .unwrap();
        assert_eq!(
            dev.pending_frame().unwrap().data(),
            &[1, 0x94, CipError::StoreOperationFailure as u8, 0xff],
            "NV sync failure on 0x05/2/9 must propagate StoreOperationFailure on wire"
        );
        dev.tx_result(TxOutcome::Sent);

        // Connection 2 remains in Configuring (1) after failed establishment.
        dev.on_frame(&CanFrame::new(msg4, &[1, 0x0e, 5, 2, 1]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_frame().unwrap().data(), &[1, 0x8e, 1]);
        dev.tx_result(TxOutcome::Sent);

        // Recover NV and retry EPR -> Established (3).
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
        dev.dictionary_mut().app_mut().nv_types.fill(DataType::Real);
        // Local Reset(1) (RestoreDefaults) propagates StoreOperationFailure via try_reset_application.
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
        let caps = DeviceCapabilities::mfc();
        let product = ProductIdentity {
            vendor_id: 0x1234,
            product_code: 0x0042,
            major_revision: 1,
            minor_revision: 2,
            serial_number: 0xABCD_1234,
        };
        let mut wrong = identity(product);
        wrong.device_type = 0x27;
        let config = DeviceConfig::group2_only(MacId::new(7).unwrap(), wrong);
        let mut standard: MfcDevice<_> = new_device(config, TestMfcApp::new(caps), caps);
        let mut slot: MaybeUninit<MfcDevice<TestMfcApp>> = MaybeUninit::uninit();
        let placed = init_device_in_place(&mut slot, config, TestMfcApp::new(caps), caps);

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
        let local: MfcDevice<_> = new_device(
            DeviceConfig::new(config.mac, wrong),
            TestMfcApp::new(caps),
            caps,
        );
        assert_eq!(local.identity().device_type, DEVICE_TYPE);
        assert_eq!(local.poll_mapping(), None);
    }
}
