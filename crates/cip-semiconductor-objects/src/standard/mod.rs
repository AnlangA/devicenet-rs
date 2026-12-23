//! CIP Semiconductor S-Series (`0x30..=0x34`) standard object routing, codecs, and helpers.
//!
//! Implements Class `0` attributes, S-Device Supervisor (`0x30`) state transitions and
//! exception detail encoding, S-Analog Sensor (`0x31`) calibration and gas-slot validation,
//! S-Analog Actuator (`0x32`) / Controller (`0x33`) guards, and S-Gas Calibration (`0x34`)
//! multi-instance helpers per CIP Vol. 1 Ed. 3.37 §5A-35..§5A-39.

mod actuator;
mod controller;
mod gas_cal;
mod sensor;
mod supervisor;
mod types;
mod wire;

use devicenet_core::objects::write_value;
use devicenet_core::protocol::{attr as core_attr, service};
use devicenet_core::{CipError, ClassServer, ExplicitError, ObjectPath, Request};

use crate::numeric::NumericState;

use crate::protocol::{class_id, limits, sensor_instance};
use crate::{DeviceCapabilities, SemiconductorDevice};
#[cfg(test)]
use devicenet_core::ClassSet;

pub use gas_cal::ensure_gas_calibration_instance;
pub use supervisor::{SupervisorCommand, SupervisorEvent, SupervisorState};
pub(crate) use supervisor::{ensure_actuator_writable, ensure_output_writable, exception_status};
pub use types::{
    ExceptionDetail, GasCalibrationEntry, GasCalibrationSlot, GasFullScale, ProfileKind, ShortText,
    StandardBytes, StandardValue, encode_gas_calibration_list, read_gas_slot_attribute,
    visit_gas_slots, write_gas_slot_attribute,
};

/// Restricted view of the shared profile state used by the five S classes.
/// Instance handlers can borrow the application and format state together.
/// No service owns a second copy of either.
pub(crate) trait Context {
    type Device: SemiconductorDevice + ?Sized;
    fn capabilities(&self) -> DeviceCapabilities;
    fn profile(&self) -> ProfileKind;
    fn device(&self) -> &Self::Device;
    fn split(&mut self) -> (&mut Self::Device, &mut NumericState);
}

// On Cortex-M, keep each instance handler out of the common dispatch
// function. Otherwise full LTO merges the five paths and duplicates code
// for their local values and error returns. See the SDK size checks.
//
// One registration list for runtime dispatch and offline descriptor generation.
// The latter only needs the enabled predicate and does not instantiate a device.
macro_rules! register_classes {
    ($($class:ty),+ $(,)?) => {
        pub(crate) type Classes = devicenet_core::class_set!($($class),+);

        pub(crate) fn visit_classes(caps: DeviceCapabilities, visit: &mut dyn FnMut(u16)) {
            $(if <$class>::supported(caps) {
                visit(<$class>::DESCRIPTOR.id);
            })+
        }
    };
}

register_classes!(
    supervisor::Supervisor,
    sensor::Sensor,
    actuator::Actuator,
    controller::Controller,
    gas_cal::GasCalibration,
);

// Tables 5A-35.7, 5A-36.6, 5A-37.6 and 5A-38.6 define only
// Get_Attribute_Single at the class level. Gas adds two services in §5A-39.
fn read_class<C: Context, S: ClassServer<C>>(
    ctx: &C,
    request: Request<'_>,
    output: &mut [u8],
) -> Result<usize, ExplicitError> {
    if request.service != service::GET_ATTRIBUTE_SINGLE {
        return Err(CipError::ServiceNotSupported.into());
    }
    ensure_empty(request.data)?;
    let attr_id = request
        .path
        .attribute
        .ok_or(CipError::PathDestinationUnknown)?;
    let value = match attr_id {
        core_attr::CLASS_REVISION => StandardValue::Uint(S::CLASS.revision),
        core_attr::CLASS_MAX_INSTANCE => StandardValue::Uint(S::instance_stats(ctx)?.max),
        core_attr::CLASS_NUM_INSTANCES => StandardValue::Uint(S::instance_stats(ctx)?.count),
        // Tables 5A-35.1–5A-39.1. Only the common class attributes and
        // Subclass are assigned for these profiles. Preserve vendor ranges.
        id if !matches!(id, 4..=7 | 99) && !devicenet_core::classes::is_vendor_attribute(id) => {
            return Err(CipError::AttributeNotSupported.into());
        }
        // Optional class attributes, including Subclass (99), require a backend.
        _ => match ctx.device().read_standard(request.path) {
            Ok(val) => val,
            Err(CipError::ObjectDoesNotExist) => return Err(CipError::AttributeNotSupported.into()),
            Err(err) => return Err(err.into()),
        },
    };
    Ok(value.encode(ctx.profile(), output)?)
}

#[cfg(test)]
pub(crate) fn dispatch_for_test<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    numeric: &mut NumericState,
    capabilities: DeviceCapabilities,
    profile: ProfileKind,
    request: Request<'_>,
    output: &mut [u8],
) -> Result<usize, CipError> {
    struct Borrowed<'a, D: ?Sized>(
        &'a mut D,
        &'a mut NumericState,
        DeviceCapabilities,
        ProfileKind,
    );
    impl<D: SemiconductorDevice + ?Sized> Context for Borrowed<'_, D> {
        type Device = D;
        fn capabilities(&self) -> DeviceCapabilities {
            self.2
        }
        fn profile(&self) -> ProfileKind {
            self.3
        }
        fn device(&self) -> &D {
            self.0
        }
        fn split(&mut self) -> (&mut D, &mut NumericState) {
            (self.0, self.1)
        }
    }
    let mut ctx = Borrowed(device, numeric, capabilities, profile);
    Classes::route(&mut ctx, request, output)
        .ok_or(CipError::PathDestinationUnknown)?
        .map_err(|err| {
            err.cip_error()
                .expect("S-series classes return CIP statuses")
        })
}

pub(crate) fn decode_array<const N: usize>(data: &[u8]) -> Result<[u8; N], CipError> {
    let Ok(bytes) = <[u8; N]>::try_from(data) else {
        return Err(if data.len() < N {
            CipError::NotEnoughData
        } else {
            CipError::TooMuchData
        });
    };
    Ok(bytes)
}

pub(crate) fn ensure_empty(data: &[u8]) -> Result<(), CipError> {
    if data.is_empty() {
        Ok(())
    } else {
        Err(CipError::TooMuchData)
    }
}

pub(crate) fn decode_usint(data: &[u8]) -> Result<u8, CipError> {
    let [byte] = decode_array::<1>(data)?;
    Ok(byte)
}

pub(crate) fn decode_bool(data: &[u8]) -> Result<bool, CipError> {
    match decode_usint(data)? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(CipError::InvalidAttributeValue),
    }
}

pub(crate) fn decode_uint(data: &[u8]) -> Result<u16, CipError> {
    Ok(u16::from_le_bytes(decode_array::<2>(data)?))
}

pub(super) fn ensure_supervisor_idle<D: SemiconductorDevice + ?Sized>(
    device: &D,
    fallback: SupervisorState,
) -> Result<(), CipError> {
    match fallback.resolve(device)? {
        SupervisorState::Idle => Ok(()),
        _ => Err(CipError::ObjectStateConflict),
    }
}

// Vol. 1 Ed. 3.37 Tables 6-29.11–13, 6-39.1 and 6-39.11–14.
// Check assigned units from Appendix D, including the gaps in the pressure
// group. A product can impose tighter restrictions in its application hook.
fn validate_data_units(path: ObjectPath, units: u16) -> Result<(), CipError> {
    const COUNTS: u16 = 0x1001;
    const PERCENT: u16 = 0x1007;
    let valid = match (path.class, path.instance) {
        (class_id::SENSOR, sensor_instance::MASSFLOW) => {
            matches!(units, COUNTS | limits::SCCM..=0x1493)
        }
        (class_id::SENSOR, sensor_instance::PRESSURE) => {
            matches!(units, COUNTS | 0x1300..=0x1312 | 0x1314..=0x1326)
        }
        (class_id::SENSOR, sensor_instance::TEMPERATURE) => {
            // §6-39 assigns temperature to instance 3 without a further
            // profile limitation. Allow vendor units under §D-2.2 as well.
            matches!(units, COUNTS | 0x1200..=0x1207 | 0x0800..=0x0fff)
        }
        (class_id::ACTUATOR | class_id::CONTROLLER, 1) => {
            matches!(units, COUNTS | PERCENT | limits::SCCM..=0x1493 | 0x1c00..=0x1c09 | 0x2d00..=0x2d08)
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(CipError::InvalidAttributeValue)
    }
}

fn read_data_units<D: SemiconductorDevice + ?Sized>(
    device: &D,
    path: ObjectPath,
    output: &mut [u8],
) -> Result<usize, CipError> {
    let units = match device.read_standard(path)? {
        StandardValue::Uint(units) => units,
        StandardValue::Bytes(raw) => {
            decode_uint(raw.as_slice()).map_err(|_length_error| CipError::InvalidAttributeValue)?
        }
        _ => return Err(CipError::InvalidAttributeValue),
    };
    validate_data_units(path, units)?;
    write_value(output, &units.to_le_bytes())
}

fn write_data_units<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    fallback: SupervisorState,
    path: ObjectPath,
    data: &[u8],
) -> Result<usize, CipError> {
    let units = decode_uint(data)?;
    ensure_supervisor_idle(device, fallback)?;
    validate_data_units(path, units)?;
    write_standard_or_ro(device, path, StandardValue::Uint(units))
}

// Reject writes to present read-only optional attributes before calling a
// possibly permissive backend. Absent attributes retain their read status.
fn optional_read_only<D: SemiconductorDevice + ?Sized>(
    device: &D,
    path: ObjectPath,
) -> Result<usize, CipError> {
    let _ = device.read_standard(path)?;
    Err(CipError::AttributeNotSettable)
}

pub(crate) fn write_standard_or_ro<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    path: ObjectPath,
    value: StandardValue,
) -> Result<usize, CipError> {
    match device.write_standard(path, value) {
        Ok(()) => Ok(0),
        Err(CipError::AttributeNotSupported) => optional_read_only(device, path),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IntInputs, IntOutputCommand};

    fn dispatch_standard<D: SemiconductorDevice + ?Sized>(
        device: &mut D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        dispatch_for_test(
            device,
            &mut NumericState::new(),
            capabilities,
            profile,
            request,
            output,
        )
    }

    struct TestDevice {
        state: Option<SupervisorState>,
        state_error: Option<CipError>,
        raw_status_fallback: u8,
        last_diag: Option<u8>,
        slots: [GasCalibrationSlot; 5],
        gas_cal_inst: u16,
        reject_attr35_write: bool,
        control_mode: u8,
        sensor_safe_state: u8,
        sensor_ro_full_scale: f32,
    }

    impl Default for TestDevice {
        fn default() -> Self {
            Self {
                state: Some(SupervisorState::Idle),
                state_error: None,
                raw_status_fallback: 2,
                last_diag: None,
                slots: [
                    GasCalibrationSlot::new(1, 13, 1)
                        .with_symbol(ShortText::try_new("N2").unwrap()),
                    GasCalibrationSlot::new(2, 4, 2).with_symbol(ShortText::try_new("Ar").unwrap()),
                    GasCalibrationSlot::new(3, 14, 1)
                        .with_symbol(ShortText::try_new("O2").unwrap()),
                    GasCalibrationSlot::new(4, 21, 1)
                        .with_symbol(ShortText::try_new("CF4").unwrap()),
                    GasCalibrationSlot::new(5, 28, 1)
                        .with_symbol(ShortText::try_new("SF6").unwrap()),
                ],
                gas_cal_inst: 0,
                reject_attr35_write: false,
                control_mode: 0,
                sensor_safe_state: 0,
                sensor_ro_full_scale: 100.0,
            }
        }
    }

    impl SemiconductorDevice for TestDevice {
        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            Ok(IntInputs::default())
        }

        fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
            Ok(())
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            if let Some(error) = self.state_error {
                return Err(error);
            }
            self.state.ok_or(CipError::AttributeNotSupported)
        }

        fn supervisor_command(&mut self, command: SupervisorCommand) -> Result<(), CipError> {
            if let SupervisorCommand::PerformDiagnostics(id) = command {
                self.last_diag = Some(id);
            }
            Ok(())
        }

        fn visit_gas_calibrations(
            &self,
            visit: &mut dyn FnMut(GasCalibrationEntry),
        ) -> Result<bool, CipError> {
            visit_gas_slots(&self.slots, visit)
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            match (path.class, path.instance, path.attribute) {
                (0x30, 1, Some(11)) => Ok(StandardValue::Usint(self.raw_status_fallback)),
                (0x34, 1..=5, _) => read_gas_slot_attribute(&self.slots, path),
                (0x31, 1..=3, Some(10)) => Ok(StandardValue::Real(self.sensor_ro_full_scale)),
                (0x31, 1..=3, Some(25)) => Ok(StandardValue::Usint(self.sensor_safe_state)),
                (0x31, 1..=3, Some(35)) => Ok(StandardValue::Uint(self.gas_cal_inst)),
                (0x33, 1, Some(5)) => Ok(StandardValue::Usint(self.control_mode)),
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
                (0x31, 1..=3, Some(25), StandardValue::Usint(s)) => {
                    self.sensor_safe_state = s;
                    Ok(())
                }
                (0x31, 1..=3, Some(35), StandardValue::Uint(id)) => {
                    if self.reject_attr35_write {
                        return Err(CipError::AttributeNotSupported);
                    }
                    self.gas_cal_inst = id;
                    Ok(())
                }
                (0x33, 1, Some(5), StandardValue::Usint(mode)) => {
                    self.control_mode = mode;
                    Ok(())
                }
                _ => Err(CipError::AttributeNotSupported),
            }
        }
    }

    fn get_attr(
        dev: &mut TestDevice,
        caps: DeviceCapabilities,
        class: u16,
        inst: u16,
        attr: u16,
        profile: ProfileKind,
    ) -> Result<[u8; 32], (CipError, usize)> {
        let mut out = [0u8; 32];
        let req = Request::get_attribute(class, inst, attr);
        match dispatch_standard(dev, caps, profile, req, &mut out) {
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
        let caps = DeviceCapabilities::emfc();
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
                    caps,
                    ProfileKind::Emfc,
                    Request::get_attribute(class, 0, attr),
                    &mut out,
                )
                .unwrap();
                assert_eq!(len, 2);
                assert_eq!(u16::from_le_bytes([out[0], out[1]]), want);
            }
            let sub0_err = dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::get_attribute(class, 0, 99),
                &mut out,
            )
            .unwrap_err();
            assert_eq!(sub0_err, CipError::AttributeNotSupported);
            let set_err = dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(class, 0, 1, &[1, 0]),
                &mut out,
            )
            .unwrap_err();
            if class == class_id::GAS_CALIBRATION {
                assert_eq!(set_err, CipError::AttributeNotSettable);
                let unsupported_err = dispatch_standard(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::set_attribute(class, 0, 200, &[1, 0]),
                    &mut out,
                )
                .unwrap_err();
                assert_eq!(unsupported_err, CipError::AttributeNotSupported);
            } else {
                assert_eq!(set_err, CipError::ServiceNotSupported);
            }
        }
        let sub1 = get_attr(&mut dev, caps, 0x31, 1, 99, ProfileKind::Emfc).unwrap();
        assert_eq!(&sub1[..2], &1u16.to_le_bytes());
        assert_eq!(
            get_attr(&mut dev, caps, 0x31, 2, 99, ProfileKind::Emfc)
                .unwrap_err()
                .0,
            CipError::AttributeNotSupported
        );
    }

    #[test]
    fn perform_diagnostics_validates_id_range() {
        let caps = DeviceCapabilities::emfc();
        let mut dev = TestDevice::default();
        let mut out = [0u8; 8];
        for invalid in [1u8, 2, 63, 64, 96, 127] {
            let err = dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::service(0x4E, 0x30, 1, &[invalid]),
                &mut out,
            )
            .unwrap_err();
            assert_eq!(err, CipError::InvalidParameter);
        }
        for valid in [0u8, 128, 200, 255] {
            let len = dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::service(0x4E, 0x30, 1, &[valid]),
                &mut out,
            )
            .unwrap();
            assert_eq!(len, 0);
            assert_eq!(dev.last_diag, Some(valid));
        }
    }

    #[test]
    fn gas_calibration_list_supports_more_than_ten_slots_and_sensor_attr35_propagates_errors() {
        struct ManyGasDevice;

        impl SemiconductorDevice for ManyGasDevice {
            fn int_inputs(&self) -> Result<IntInputs, CipError> {
                Ok(IntInputs::default())
            }

            fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
                Ok(())
            }

            fn visit_gas_calibrations(
                &self,
                visit: &mut dyn FnMut(GasCalibrationEntry),
            ) -> Result<bool, CipError> {
                for inst in 1u16..=12 {
                    visit(GasCalibrationEntry {
                        instance: inst,
                        gas_standard_number: 100 + inst,
                        valid_sensor_instance: 1,
                    });
                }
                Ok(true)
            }
        }

        let caps = DeviceCapabilities::emfc();
        let mut many = ManyGasDevice;
        let mut big = [0u8; 128];
        let len = dispatch_standard(
            &mut many,
            caps,
            ProfileKind::Emfc,
            Request::service(0x4B, 0x34, 0, &[]),
            &mut big,
        )
        .unwrap();
        assert_eq!(len, 2 + 12 * 6);
        assert_eq!(u16::from_le_bytes([big[0], big[1]]), 12);
        // Too-small reply buffer fails cleanly without overflowing.
        assert_eq!(
            dispatch_standard(
                &mut many,
                caps,
                ProfileKind::Emfc,
                Request::service(0x4B, 0x34, 0, &[]),
                &mut [0u8; 64],
            ),
            Err(CipError::ReplyDataTooLarge)
        );
        // Class 0 Max_Instance and Num_Instances both report 12.
        let mut out = [0u8; 8];
        assert_eq!(
            dispatch_standard(
                &mut many,
                caps,
                ProfileKind::Emfc,
                Request::get_attribute(0x34, 0, 2),
                &mut out,
            ),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 12);

        // Unimplemented attr 35 write must NOT silently return Ok(0).
        let mut dev = TestDevice {
            reject_attr35_write: true,
            ..TestDevice::default()
        };
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x31, 1, 35, &1u16.to_le_bytes()),
                &mut out,
            ),
            Err(CipError::AttributeNotSupported)
        );
    }

    #[test]
    fn gas_calibration_list_and_sensor_attr35_cross_validation() {
        let caps = DeviceCapabilities::emfc();
        let mut dev = TestDevice::default();
        let mut out = [0u8; 64];
        let len = dispatch_standard(
            &mut dev,
            caps,
            ProfileKind::Emfc,
            Request::service(0x4B, 0x34, 0, &[]),
            &mut out,
        )
        .unwrap();
        assert_eq!(len, 32);
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 5);
        assert_eq!(&out[2..8], &[1, 0, 13, 0, 1, 0]);
        assert_eq!(&out[8..14], &[2, 0, 4, 0, 2, 0]);

        assert_eq!(
            get_attr(&mut dev, caps, 0x34, 2, 3, ProfileKind::Emfc).unwrap()[..2],
            4u16.to_le_bytes()
        );
        assert_eq!(
            get_attr(&mut dev, caps, 0x34, 2, 4, ProfileKind::Emfc).unwrap()[..2],
            2u16.to_le_bytes()
        );
        assert_eq!(
            get_attr(&mut dev, caps, 0x34, 2, 99, ProfileKind::Emfc).unwrap()[..2],
            1u16.to_le_bytes()
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x34, 1, 4, &2u16.to_le_bytes()),
                &mut out,
            )
            .unwrap_err(),
            CipError::AttributeNotSettable
        );
        assert_eq!(
            get_attr(&mut dev, caps, 0x34, 99, 3, ProfileKind::Emfc)
                .unwrap_err()
                .0,
            CipError::ObjectDoesNotExist
        );

        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x31, 1, 35, &2u16.to_le_bytes()),
                &mut out,
            )
            .unwrap_err(),
            CipError::InvalidAttributeValue
        );
        dispatch_standard(
            &mut dev,
            caps,
            ProfileKind::Emfc,
            Request::set_attribute(0x31, 2, 35, &2u16.to_le_bytes()),
            &mut out,
        )
        .unwrap();
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x31, 2, 35, &99u16.to_le_bytes()),
                &mut out,
            )
            .unwrap_err(),
            CipError::InvalidAttributeValue
        );
        dev.gas_cal_inst = 999;
        assert_eq!(
            get_attr(&mut dev, caps, 0x31, 1, 35, ProfileKind::Emfc)
                .unwrap_err()
                .0,
            CipError::InvalidAttributeValue
        );
    }

    #[test]
    fn fallback_supervisor_state_also_guards_commands_configuration_and_outputs() {
        let caps = DeviceCapabilities::emfc();
        let mut dev = TestDevice {
            state: None,
            raw_status_fallback: SupervisorState::Abort.as_u8(),
            ..TestDevice::default()
        };
        let mut output = [0; 8];
        for (request, expected) in [
            (
                Request::service(0x06, 0x30, 1, &[]),
                CipError::ObjectStateConflict,
            ),
            (
                Request::service(0x4b, 0x30, 1, &[]),
                CipError::AlreadyInRequestedMode,
            ),
            (
                Request::set_attribute(0x31, 1, 3, &[0xca]),
                CipError::ObjectStateConflict,
            ),
            (
                Request::set_attribute(0x31, 1, 4, &[0, 0x14]),
                CipError::ObjectStateConflict,
            ),
            (
                Request::set_attribute(0x32, 1, 5, &[1]),
                CipError::ObjectStateConflict,
            ),
            (
                Request::set_attribute(0x33, 1, 6, &[1, 0]),
                CipError::DeviceStateConflict,
            ),
        ] {
            assert_eq!(
                dispatch_standard(&mut dev, caps, ProfileKind::Emfc, request, &mut output),
                Err(expected),
                "request {request:?} must observe the same state as 0x30/1/11"
            );
        }
        dev.raw_status_fallback = 99;
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x33, 1, 6, &[1, 0]),
                &mut output
            ),
            Err(CipError::InvalidAttributeValue),
        );
    }

    #[test]
    fn unreadable_supervisor_never_uses_an_idle_fallback() {
        use devicenet_core::{ObjectDictionary, protocol::IdentityStatus};

        let dev = TestDevice {
            state_error: Some(CipError::ResourceUnavailable),
            raw_status_fallback: SupervisorState::Idle.as_u8(),
            ..TestDevice::default()
        };
        let mut profile = crate::FlowControllerProfile::<_, 1>::new(dev, DeviceCapabilities::mfc());
        for request in [
            Request::get_attribute(0x30, 1, 11),
            Request::service(0x4B, 0x30, 1, &[]),
            Request::set_attribute(4, 7, 3, &[1, 0]),
            Request::set_attribute(0x32, 1, 5, &[1]),
            Request::set_attribute(0x33, 1, 6, &[1, 0]),
        ] {
            assert_eq!(
                profile.dispatch(request, &mut [0; 2]),
                Err(CipError::ResourceUnavailable.into())
            );
        }
        assert_eq!(
            profile.identity_status(),
            IdentityStatus::MINOR_RECOVERABLE_FAULT
        );
        profile.device_mut().state_error = None;
        assert_eq!(profile.identity_status(), IdentityStatus::EMPTY);
    }

    #[test]
    fn validates_device_status_fallback_control_mode_safe_state_and_ro_fallback() {
        let caps = DeviceCapabilities::emfc();
        let mut dev = TestDevice::default();
        let mut out = [0u8; 16];

        // Invalid Device_Status fallback (99) must be rejected with InvalidAttributeValue.
        dev.state = None;
        dev.raw_status_fallback = 99;
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::get_attribute(0x30, 1, 11),
                &mut out,
            ),
            Err(CipError::InvalidAttributeValue)
        );
        dev.raw_status_fallback = 4;
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::get_attribute(0x30, 1, 11),
                &mut out,
            ),
            Ok(1)
        );
        assert_eq!(out[0], 4);
        dev.state = Some(SupervisorState::Idle);

        // 0x33/1/5 Control_Mode rejects > 4 and accepts 0..=4.
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x33, 1, 5, &[5]),
                &mut out,
            ),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x33, 1, 5, &[3]),
                &mut out,
            ),
            Ok(0)
        );
        assert_eq!(dev.control_mode, 3);

        // 0x31/1/25 Safe_State rejects > 4 and accepts 0..=4.
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x31, 1, 25, &[5]),
                &mut out,
            ),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x31, 1, 25, &[4]),
                &mut out,
            ),
            Ok(0)
        );
        assert_eq!(dev.sensor_safe_state, 4);

        // Read-only optional attribute (0x31/1/10 Full_Scale) returns AttributeNotSettable (0x0E) on SET.
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x31, 1, 10, &1.0f32.to_le_bytes()),
                &mut out,
            ),
            Err(CipError::AttributeNotSettable)
        );

        // Default calibrate_sensor returns ServiceNotSupported (0x08).
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::service(0x4B, 0x31, 1, &[]),
                &mut out,
            ),
            Err(CipError::ServiceNotSupported)
        );
    }

    #[test]
    fn extended_exception_gated_on_capability() {
        let caps = DeviceCapabilities::emfc();
        let mut dev = TestDevice::default();
        let mut out = [0u8; 16];
        let len = dispatch_standard(
            &mut dev,
            caps,
            ProfileKind::Emfc,
            Request::get_attribute(0x30, 1, 13),
            &mut out,
        )
        .unwrap();
        assert_eq!(&out[..len], &[2, 1, 0, 2, 2, 4, 1, 0]);
        assert!(
            !ExceptionDetail::emfc([0x01, 0x02], [0x03, 0x04], 0x05).is_valid_emfc_bits(),
            "reserved bits should fail validation"
        );
        assert!(
            ExceptionDetail::emfc_masked([0xFF, 0xFF], [0xFF, 0xFF], 0x05).is_valid_emfc_bits(),
            "masked bits must pass validation"
        );

        let no_ext = caps.without_extended_exception();
        assert_eq!(
            dispatch_standard(
                &mut dev,
                no_ext,
                ProfileKind::Mfc,
                Request::get_attribute(0x30, 1, 13),
                &mut out,
            )
            .unwrap_err(),
            CipError::AttributeNotSupported
        );
    }

    #[test]
    fn supervisor_and_gas_class0_opcode_and_ro_guards() {
        let caps = DeviceCapabilities::emfc();
        let mut dev = TestDevice::default();
        let mut out = [0u8; 64];

        for svc in [0x4Du8, 0x4F] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::service(svc, 0x30, 1, &[]),
                    &mut out,
                ),
                Err(CipError::ServiceNotSupported)
            );
        }
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x30, 1, 13, &[0]),
                &mut out,
            ),
            Err(CipError::AttributeNotSettable)
        );
        // Hardware revision is required and read-only (Table 5A-35.2).
        for required in 3..=8 {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::set_attribute(0x30, 1, required, &[0]),
                    &mut out
                ),
                Err(CipError::AttributeNotSettable)
            );
        }
        for unsupported in [9u16, 10, 99] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::set_attribute(0x30, 1, unsupported, &[0]),
                    &mut out,
                ),
                Err(CipError::AttributeNotSupported)
            );
        }

        // Class 0 attr 75 (0x4B) must return AttributeNotSupported rather than colliding with service 0x4B.
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::get_attribute(0x34, 0, 0x4B),
                &mut out,
            ),
            Err(CipError::AttributeNotSupported)
        );
    }

    #[test]
    fn sensor_actuator_and_controller_ro_and_unsupported_attr_guards() {
        let caps = DeviceCapabilities::emfc();
        let mut dev = TestDevice::default();
        let mut out = [0u8; 64];

        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x31, 1, 99, &[0]),
                &mut out,
            ),
            Err(CipError::AttributeNotSettable)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x31, 2, 99, &[0]),
                &mut out,
            ),
            Err(CipError::AttributeNotSupported)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x32, 1, 7, &[0]),
                &mut out,
            ),
            Err(CipError::AttributeNotSettable)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x32, 1, 99, &[0]),
                &mut out,
            ),
            Err(CipError::AttributeNotSupported)
        );

        for attr in [8u16, 9, 99] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::get_attribute(0x33, 1, attr),
                    &mut out,
                ),
                Err(CipError::AttributeNotSupported)
            );
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::set_attribute(0x33, 1, attr, &[0]),
                    &mut out,
                ),
                Err(CipError::AttributeNotSupported)
            );
        }
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x33, 1, 10, &[0]),
                &mut out,
            ),
            Err(CipError::AttributeNotSettable)
        );
    }

    #[test]
    fn supervisor_recover_and_reset_payload_follow_vol1_table_5a_35_12() {
        let caps = DeviceCapabilities::emfc();
        let mut dev = TestDevice::default();
        let mut out = [0u8; 16];

        for valid_state in [
            SupervisorState::Abort,
            SupervisorState::SelfTesting,
            SupervisorState::SelfTestException,
        ] {
            dev.state = Some(valid_state);
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::service(0x4C, 0x30, 1, &[]),
                    &mut out,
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
            dev.state = Some(conflict_state);
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::service(0x4C, 0x30, 1, &[]),
                    &mut out,
                ),
                Err(CipError::ObjectStateConflict),
                "0x30 Recover must return 0x0C in {conflict_state:?}"
            );
        }

        dev.state = Some(SupervisorState::Idle);
        for valid_data in [&[][..], &[0][..]] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::service(0x05, 0x30, 1, valid_data),
                    &mut out,
                ),
                Ok(0)
            );
        }
        for invalid_param in [&[1u8][..], &[2u8][..]] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::service(0x05, 0x30, 1, invalid_param),
                    &mut out,
                ),
                Err(CipError::InvalidParameter)
            );
        }
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::service(0x05, 0x30, 1, &[0, 0]),
                &mut out,
            ),
            Err(CipError::TooMuchData)
        );
    }

    #[test]
    fn actuator_and_controller_data_units_set_require_idle_and_gas_cal_subclass_unimplemented() {
        struct UnimplementedSubclassDevice {
            state: SupervisorState,
        }

        impl SemiconductorDevice for UnimplementedSubclassDevice {
            fn int_inputs(&self) -> Result<IntInputs, CipError> {
                Ok(IntInputs::default())
            }

            fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
                Ok(())
            }

            fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
                Ok(self.state)
            }

            fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
                if matches!(
                    (path.class, path.instance, path.attribute),
                    (0x34, 1, Some(3))
                ) {
                    return Ok(StandardValue::Uint(1));
                }
                Err(CipError::AttributeNotSupported)
            }
        }

        let caps = DeviceCapabilities::emfc();
        let mut dev = UnimplementedSubclassDevice {
            state: SupervisorState::Executing,
        };
        let mut out = [0u8; 8];
        let sccm = 0x1400u16.to_le_bytes();

        // 0x32/1/4 and 0x33/1/4 Data_Units SET must return ObjectStateConflict (0x0C) when not Idle.
        for class in [0x32u16, 0x33] {
            assert_eq!(
                dispatch_standard(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::set_attribute(class, 1, 4, &sccm),
                    &mut out,
                ),
                Err(CipError::ObjectStateConflict)
            );
        }

        // 0x34/<inst>/99 Subclass returns AttributeNotSupported (0x14) when unimplemented.
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::get_attribute(0x34, 1, 99),
                &mut out,
            ),
            Err(CipError::AttributeNotSupported)
        );
        assert_eq!(
            dispatch_standard(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x34, 1, 99, &1u16.to_le_bytes()),
                &mut out,
            ),
            Err(CipError::AttributeNotSupported)
        );
    }
}
