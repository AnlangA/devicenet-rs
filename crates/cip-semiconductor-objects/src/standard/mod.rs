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

use devicenet_core::objects::write_value;
use devicenet_core::protocol::{attr as core_attr, service};
use devicenet_core::{CipError, ObjectPath, Request};

use crate::protocol::{attr, class_id, limits, s_service};
use crate::{DeviceCapabilities, SemiconductorDevice};

pub(crate) use sensor::dispatch_sensor_calibration;
pub use supervisor::{SupervisorCommand, SupervisorEvent, SupervisorState};
pub(crate) use supervisor::{ensure_actuator_writable, ensure_output_writable};
pub use types::{
    ExceptionDetail, GasCalibrationEntry, GasCalibrationSlot, GasFullScale, ProfileKind, ShortText,
    StandardBytes, StandardValue, encode_gas_calibration_list, read_gas_slot_attribute,
    visit_gas_slots, write_gas_slot_attribute,
};

use actuator::dispatch_actuator;
use controller::dispatch_controller;
use gas_cal::dispatch_gas_calibration;
use sensor::dispatch_sensor;
use supervisor::dispatch_supervisor;
use types::gas_list_stats;

const SINGLE_INSTANCE_COUNT: u16 = 1;

/// First vendor-specific CIP attribute identifier (CIP Vol. 1 Ed. 3.37 Table 4-4.1).
///
/// Attributes `< 100` (including Class `0` attributes `1..=3` and standard S-series
/// attributes up to Subclass `99`) are strictly owned by the profile. Attributes `>= 100`
/// are left undeclared so composed extensions (`ExtendedDictionary`) can implement
/// vendor attributes on `0x04` and `0x30..=0x34` without shadowing mandatory attributes.
pub(crate) const VENDOR_ATTR_START: u16 = 100;

pub(crate) const fn standard_declares(
    path: ObjectPath,
    service: u8,
    capabilities: DeviceCapabilities,
    profile: ProfileKind,
) -> bool {
    let _ = service;
    if matches!(path.attribute, Some(attr) if attr >= VENDOR_ATTR_START) {
        return false;
    }
    match path.class {
        class_id::SUPERVISOR | class_id::CONTROLLER => path.instance <= 1,
        class_id::SENSOR => path.instance <= profile.sensors(),
        class_id::ACTUATOR => capabilities.supports_actuator() && path.instance <= 1,
        class_id::GAS_CALIBRATION => capabilities.supports_gas_calibration(),
        _ => false,
    }
}

pub(crate) fn dispatch_standard<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    capabilities: DeviceCapabilities,
    profile: ProfileKind,
    request: Request<'_>,
    output: &mut [u8],
) -> Result<usize, CipError> {
    if !class_supported(request.path.class, capabilities) {
        return Err(CipError::ObjectDoesNotExist);
    }

    if request.path.instance == 0 {
        return dispatch_class0(device, request, output, profile);
    }

    match request.path.class {
        class_id::SUPERVISOR => dispatch_supervisor(device, request, output, capabilities, profile),
        class_id::SENSOR => dispatch_sensor(device, request, output, capabilities, profile),
        class_id::ACTUATOR => dispatch_actuator(device, request, output, profile),
        class_id::CONTROLLER => dispatch_controller(device, request, output, profile),
        class_id::GAS_CALIBRATION => dispatch_gas_calibration(device, request, output, profile),
        _ => Err(CipError::ObjectDoesNotExist),
    }
}

const fn class_supported(class: u16, capabilities: DeviceCapabilities) -> bool {
    match class {
        class_id::SUPERVISOR | class_id::SENSOR | class_id::CONTROLLER => true,
        class_id::ACTUATOR => capabilities.supports_actuator(),
        class_id::GAS_CALIBRATION => capabilities.supports_gas_calibration(),
        _ => false,
    }
}

fn dispatch_gas_calibration_list<D: SemiconductorDevice + ?Sized>(
    device: &D,
    output: &mut [u8],
) -> Result<usize, CipError> {
    if output.len() < 2 {
        return Err(CipError::ReplyDataTooLarge);
    }
    let mut count = 0u16;
    let mut pos = 2usize;
    let mut overflow = false;
    let provided = device.visit_gas_calibrations(&mut |entry| {
        if overflow {
            return;
        }
        let Some(next_count) = count.checked_add(1) else {
            overflow = true;
            return;
        };
        let Some(end) = pos.checked_add(limits::GAS_LIST_ENTRY_BYTES) else {
            overflow = true;
            return;
        };
        let Some(dst) = output.get_mut(pos..end) else {
            overflow = true;
            return;
        };
        let [i0, i1] = entry.instance.to_le_bytes();
        let [g0, g1] = entry.gas_standard_number.to_le_bytes();
        let [s0, s1] = entry.valid_sensor_instance.to_le_bytes();
        dst.copy_from_slice(&[i0, i1, g0, g1, s0, s1]);
        count = next_count;
        pos = end;
    })?;
    if overflow {
        return Err(CipError::ReplyDataTooLarge);
    }
    if !provided {
        return write_value(output, &0u16.to_le_bytes());
    }
    let head = output.get_mut(..2).ok_or(CipError::ReplyDataTooLarge)?;
    head.copy_from_slice(&count.to_le_bytes());
    Ok(pos)
}

fn dispatch_class0<D: SemiconductorDevice + ?Sized>(
    device: &D,
    request: Request<'_>,
    output: &mut [u8],
    profile: ProfileKind,
) -> Result<usize, CipError> {
    if request.path.class == class_id::GAS_CALIBRATION
        && request.service == s_service::GAS_CAL_GET_ALL_INSTANCES
    {
        ensure_empty(request.data)?;
        return dispatch_gas_calibration_list(device, output);
    }

    if request.path.class == class_id::GAS_CALIBRATION
        && request.service == service::SET_ATTRIBUTE_SINGLE
    {
        let attr_id = request
            .path
            .attribute
            .ok_or(CipError::PathDestinationUnknown)?;
        let supported = matches!(
            attr_id,
            core_attr::CLASS_REVISION
                | core_attr::CLASS_MAX_INSTANCE
                | core_attr::CLASS_NUM_INSTANCES
        ) || device.read_standard(request.path).is_ok();
        return Err(if supported {
            CipError::AttributeNotSettable
        } else {
            CipError::AttributeNotSupported
        });
    }

    if request.service != service::GET_ATTRIBUTE_SINGLE {
        // CIP PCTS §4.0.1 / §4.33..4.36: Class 0 SET and other services return ServiceNotSupported.
        return Err(CipError::ServiceNotSupported);
    }

    ensure_empty(request.data)?;
    let attr_id = request
        .path
        .attribute
        .ok_or(CipError::PathDestinationUnknown)?;
    let value = match (request.path.class, attr_id) {
        (class_id::SUPERVISOR, core_attr::CLASS_REVISION) => {
            StandardValue::Uint(attr::SUPERVISOR_CLASS_REVISION)
        }
        (class_id::SENSOR..=class_id::GAS_CALIBRATION, core_attr::CLASS_REVISION) => {
            StandardValue::Uint(attr::DEFAULT_CLASS_REVISION)
        }
        (class_id::SENSOR, core_attr::CLASS_MAX_INSTANCE | core_attr::CLASS_NUM_INSTANCES) => {
            StandardValue::Uint(profile.sensors())
        }
        (
            class_id::GAS_CALIBRATION,
            core_attr::CLASS_MAX_INSTANCE | core_attr::CLASS_NUM_INSTANCES,
        ) => read_gas_class0_instance_stat(device, request.path, attr_id)?,
        (
            class_id::SUPERVISOR | class_id::ACTUATOR | class_id::CONTROLLER,
            core_attr::CLASS_MAX_INSTANCE | core_attr::CLASS_NUM_INSTANCES,
        ) => StandardValue::Uint(SINGLE_INSTANCE_COUNT),
        // Class Attribute 99 (Subclass) is optional and must not be fabricated unless
        // explicitly backed by `device.read_standard` (CIP Vol. 1 §5A-35..39 / CIP PCTS §4.33..4.37).
        _ => match device.read_standard(request.path) {
            Ok(val) => val,
            Err(CipError::ObjectDoesNotExist) => {
                return Err(CipError::AttributeNotSupported);
            }
            Err(err) => return Err(err),
        },
    };
    value.encode(profile, output)
}

fn read_gas_class0_instance_stat<D: SemiconductorDevice + ?Sized>(
    device: &D,
    path: ObjectPath,
    attr_id: u16,
) -> Result<StandardValue, CipError> {
    match device.read_standard(path) {
        Ok(val) => Ok(val),
        Err(CipError::AttributeNotSupported | CipError::ObjectDoesNotExist) => {
            let stats = gas_list_stats(device)?;
            let value = match (attr_id, stats) {
                (core_attr::CLASS_MAX_INSTANCE, Some((max_inst, _))) => max_inst,
                (core_attr::CLASS_NUM_INSTANCES, Some((_, count))) => count,
                _ => SINGLE_INSTANCE_COUNT,
            };
            Ok(StandardValue::Uint(value))
        }
        Err(err) => Err(err),
    }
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
) -> Result<(), CipError> {
    match device.supervisor_state() {
        Ok(SupervisorState::Idle) | Err(CipError::AttributeNotSupported) => Ok(()),
        Ok(_) => Err(CipError::ObjectStateConflict),
        Err(err) => Err(err),
    }
}

pub(crate) fn write_standard_or_ro<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    path: ObjectPath,
    value: StandardValue,
) -> Result<usize, CipError> {
    match device.write_standard(path, value) {
        Ok(()) => Ok(0),
        Err(CipError::AttributeNotSupported) => {
            if device.read_standard(path).is_ok() {
                Err(CipError::AttributeNotSettable)
            } else {
                Err(CipError::AttributeNotSupported)
            }
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IntInputs, IntOutputCommand};

    struct TestDevice {
        state: Option<SupervisorState>,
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
            self.state.ok_or(CipError::ResourceUnavailable)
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
        for invalid in [1u8, 2, 63] {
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
        for valid in [0u8, 64, 127, 128, 200, 255] {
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
        assert_eq!(&out[..len], &[2, 1, 2, 2, 3, 4, 1, 5]);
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
        for unsupported in [8u16, 99] {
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
                if matches!((path.class, path.instance, path.attribute), (0x34, 1, Some(3))) {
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
