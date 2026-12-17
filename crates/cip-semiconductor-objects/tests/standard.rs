//! Integration tests for CIP Semiconductor S-Series (`0x30..=0x34`) objects and
//! [`FlowControllerProfile`] numeric coherence.

use cip_semiconductor_objects::{
    DataType, DeviceCapabilities, ExceptionDetail, ExceptionStatus, FlowControllerProfile,
    GasCalibrationEntry, IntInputs, IntOutputCommand, RealInputs, RealOutputCommand,
    SemiconductorDevice, ShortText, StandardValue, SupervisorCommand, SupervisorEvent,
    SupervisorState,
};
use devicenet_core::{
    CipError, ExplicitError, IoAssemblyPair, ObjectDictionary, ObjectPath, Request, ResetKind,
    RoutedDictionary,
};

struct Plant {
    is_emfc: bool,
    real_enabled: bool,
    state: SupervisorState,
    commands: usize,
    writes: usize,
    units: u16,
    selected: u16,
    nv_data_type: DataType,
    int_sp: i16,
    real_sp: f32,
    refuse: bool,
    last_diag: Option<u8>,
    last_reset: Option<ResetKind>,
}

impl Plant {
    fn idle(caps: DeviceCapabilities) -> Self {
        Self {
            is_emfc: caps.supports_gas_calibration(),
            real_enabled: caps.supports_real(),
            state: SupervisorState::Idle,
            commands: 0,
            writes: 0,
            units: 0x1001,
            selected: 0,
            nv_data_type: DataType::Int,
            int_sp: 0,
            real_sp: 0.0,
            refuse: false,
            last_diag: None,
            last_reset: None,
        }
    }
}

impl SemiconductorDevice for Plant {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        Ok(IntInputs {
            status: ExceptionStatus::from_bits(0x03),
            flow: 120,
            setpoint: self.int_sp,
            ..IntInputs::default()
        })
    }

    fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
        if let Some(sp) = command.setpoint() {
            self.int_sp = sp;
        }
        Ok(())
    }

    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        if !self.real_enabled {
            return Err(CipError::AttributeNotSupported);
        }
        Ok(RealInputs {
            status: ExceptionStatus::from_bits(0x05),
            flow: 12.5,
            setpoint: self.real_sp,
            ..RealInputs::default()
        })
    }

    fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
        if !self.real_enabled {
            return Err(CipError::AttributeNotSupported);
        }
        if let Some(sp) = command.setpoint() {
            self.real_sp = sp;
        }
        Ok(())
    }

    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        Ok(self.state)
    }

    fn supervisor_event(&mut self, event: SupervisorEvent) {
        match event {
            SupervisorEvent::IoDataReceived => self.state = SupervisorState::Executing,
            SupervisorEvent::IoClosed => self.state = SupervisorState::Idle,
            _ => {}
        }
    }

    fn supervisor_command(&mut self, command: SupervisorCommand) -> Result<(), CipError> {
        self.commands += 1;
        if self.refuse {
            return Err(CipError::DeviceStateConflict);
        }
        match command {
            SupervisorCommand::Reset => self.state = SupervisorState::SelfTesting,
            SupervisorCommand::Start => {
                if self.state == SupervisorState::Executing {
                    return Err(CipError::AlreadyInRequestedMode);
                }
                if self.state != SupervisorState::Idle {
                    return Err(CipError::ObjectStateConflict);
                }
                self.state = SupervisorState::Executing;
            }
            SupervisorCommand::Stop => {
                if self.state == SupervisorState::Idle {
                    return Err(CipError::AlreadyInRequestedMode);
                }
                if self.state != SupervisorState::Executing {
                    return Err(CipError::ObjectStateConflict);
                }
                self.state = SupervisorState::Idle;
            }
            SupervisorCommand::Abort => self.state = SupervisorState::Abort,
            SupervisorCommand::PerformDiagnostics(id) => {
                self.last_diag = Some(id);
                self.state = SupervisorState::Abort;
            }
            SupervisorCommand::Recover => {
                if self.state == SupervisorState::CriticalFault {
                    return Err(CipError::ObjectStateConflict);
                }
                self.state = SupervisorState::SelfTesting;
            }
            _ => return Err(CipError::ServiceNotSupported),
        }
        Ok(())
    }

    fn visit_gas_calibrations(
        &self,
        visit: &mut dyn FnMut(GasCalibrationEntry),
    ) -> Result<bool, CipError> {
        if !self.is_emfc {
            return Ok(false);
        }
        visit(GasCalibrationEntry {
            instance: 1,
            gas_standard_number: 13,
            valid_sensor_instance: 1,
        });
        Ok(true)
    }

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        match (path.class, path.instance, path.attribute) {
            (0x30, 1, Some(3)) => Ok(StandardValue::ShortString(ShortText::try_new(
                if self.is_emfc { "EMFC" } else { "MFC" },
            )?)),
            (0x30, 1, Some(4)) => Ok(StandardValue::ShortString(ShortText::try_new("E54-0997")?)),
            (0x30, 1, Some(5)) => Ok(StandardValue::ShortString(ShortText::try_new("Maker")?)),
            (0x30, 1, Some(13 | 14)) => Ok(StandardValue::ExceptionDetail(ExceptionDetail::emfc(
                [2, 0],
                [1, 0x10],
                0,
            ))),
            (0x31, 1, Some(3)) => Ok(StandardValue::Usint(self.nv_data_type.as_u8())),
            (0x31, 1, Some(4)) => Ok(StandardValue::Uint(self.units)),
            (0x31, 1, Some(5)) => Ok(StandardValue::Bool(true)),
            (0x31, 1..=3, Some(35)) => Ok(StandardValue::Uint(self.selected)),
            (0x34, 1, Some(3)) => Ok(StandardValue::Uint(13)),
            (0x34, 1, Some(4)) => Ok(StandardValue::Uint(1)),
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    fn write_standard(&mut self, path: ObjectPath, value: StandardValue) -> Result<(), CipError> {
        self.writes += 1;
        if self.refuse {
            return Err(CipError::StoreOperationFailure);
        }
        match (path.class, path.instance, path.attribute, value) {
            (0x31, 1, Some(3), StandardValue::Usint(raw)) => {
                self.nv_data_type = DataType::try_from(raw)?;
            }
            (0x31, 1, Some(4), StandardValue::Uint(units)) => {
                if !self.state.allows_output_write() || self.state != SupervisorState::Idle {
                    return Err(CipError::ObjectStateConflict);
                }
                if !matches!(units, 0x1001 | 0x1400) {
                    return Err(CipError::InvalidAttributeValue);
                }
                self.units = units;
            }
            (0x31, 1..=3, Some(35), StandardValue::Uint(id)) => self.selected = id,
            _ => return Err(CipError::AttributeNotSupported),
        }
        Ok(())
    }

    fn reset_application(&mut self, kind: ResetKind) {
        self.last_reset = Some(kind);
        self.int_sp = 0;
        self.real_sp = 0.0;
        if kind == ResetKind::RestoreDefaults {
            self.units = 0x1001;
            self.nv_data_type = DataType::Int;
        }
    }
}

#[test]
fn supervisor_routes_all_service_states_and_keeps_failed_commands_atomic() {
    // CIP Vol. 1 Ed. 3.37 §§5A-35.4–6, Tables 5A-35.10–12.
    let caps = DeviceCapabilities::mfc();
    let mut profile = FlowControllerProfile::<_, 1>::new(Plant::idle(caps), caps);

    assert_eq!(
        profile.dispatch(Request::service(0x07, 0x30, 1, &[]), &mut []),
        Err(ExplicitError::from(CipError::AlreadyInRequestedMode))
    );

    profile.device_mut().refuse = true;
    assert_eq!(
        profile.dispatch(Request::service(0x06, 0x30, 1, &[]), &mut []),
        Err(ExplicitError::from(CipError::DeviceStateConflict))
    );
    assert_eq!(profile.device().state, SupervisorState::Idle);

    profile.device_mut().refuse = false;
    assert_eq!(
        profile.dispatch(Request::service(0x06, 0x30, 1, &[]), &mut []),
        Ok(0)
    );
    assert_eq!(profile.device().state, SupervisorState::Executing);
    assert_eq!(
        profile.dispatch(Request::service(0x06, 0x30, 1, &[]), &mut []),
        Err(ExplicitError::from(CipError::AlreadyInRequestedMode))
    );

    assert_eq!(
        profile.dispatch(Request::service(0x4e, 0x30, 1, &[1]), &mut []),
        Err(ExplicitError::from(CipError::InvalidParameter))
    );
    assert_eq!(
        profile.dispatch(Request::service(0x4e, 0x30, 1, &[63]), &mut []),
        Err(ExplicitError::from(CipError::InvalidParameter))
    );
    assert_eq!(
        profile.dispatch(Request::service(0x4e, 0x30, 1, &[64]), &mut []),
        Err(ExplicitError::from(CipError::InvalidParameter))
    );
    assert_eq!(
        profile.dispatch(Request::service(0x4e, 0x30, 1, &[127]), &mut []),
        Err(ExplicitError::from(CipError::InvalidParameter))
    );
    assert_eq!(profile.device().last_diag, None);
    assert_eq!(
        profile.dispatch(Request::service(0x4e, 0x30, 1, &[]), &mut []),
        Err(ExplicitError::from(CipError::NotEnoughData))
    );
    assert_eq!(
        profile.dispatch(Request::service(0x4e, 0x30, 1, &[0]), &mut []),
        Ok(0)
    );
    assert_eq!(profile.device().last_diag, Some(0));
    assert_eq!(profile.device().state, SupervisorState::Abort);

    assert_eq!(
        profile.dispatch(Request::service(0x4e, 0x30, 1, &[128]), &mut []),
        Ok(0)
    );
    assert_eq!(profile.device().last_diag, Some(128));

    assert_eq!(
        profile.dispatch(Request::service(0x05, 0x30, 1, &[]), &mut []),
        Ok(0)
    );
    assert_eq!(profile.device().state, SupervisorState::SelfTesting);
    assert_eq!(
        profile.dispatch(Request::service(0x06, 0x30, 1, &[]), &mut []),
        Err(ExplicitError::from(CipError::ObjectStateConflict))
    );

    let pair = IoAssemblyPair::new(Some(2), Some(7));
    profile.io_connection_opened(pair);
    profile.io_data_received();
    assert_eq!(profile.device().state, SupervisorState::Executing);
    profile.io_connection_closed(pair);
    assert_eq!(profile.device().state, SupervisorState::Idle);
}

#[test]
fn identifies_profiles_and_encodes_manufacturer_and_detail_without_padding() {
    // CIP Vol. 1 Ed. 3.37 §§5A-35.2–3, 6-29.7.1, 6-39.9.1.
    let mfc_caps = DeviceCapabilities::mfc().with_extended_exception();
    let emfc_caps = DeviceCapabilities::emfc();
    let mut mfc = FlowControllerProfile::<_, 1>::new(Plant::idle(mfc_caps), mfc_caps);
    let mut emfc = FlowControllerProfile::<_, 3>::new(Plant::idle(emfc_caps), emfc_caps);
    let mut out = [0xcc; 16];

    let n = mfc
        .dispatch(Request::get_attribute(0x30, 1, 3), &mut out)
        .unwrap();
    assert_eq!(&out[..n], b"\x03MFC");

    let n = mfc
        .dispatch(Request::get_attribute(0x30, 1, 5), &mut out)
        .unwrap();
    assert_eq!(&out[..n], b"\x05Maker");

    let n = mfc
        .dispatch(Request::get_attribute(0x30, 1, 14), &mut out)
        .unwrap();
    assert_eq!(&out[..n], &[2, 2, 0, 1, 1, 1, 0]);

    for (attr, expected) in [
        (3, &b"\x04EMFC"[..]),
        (4, &b"\x08E54-0997"[..]),
        (14, &[2, 2, 0, 2, 1, 0x10, 1, 0][..]),
    ] {
        let n = emfc
            .dispatch(Request::get_attribute(0x30, 1, attr), &mut out)
            .unwrap();
        assert_eq!(&out[..n], expected);
    }

    assert_eq!(
        ShortText::try_new(&"a".repeat(ShortText::MAX_LEN + 1)),
        Err(CipError::InvalidAttributeValue)
    );
}

#[test]
fn class0_attributes_and_routed_declarations_follow_profile_rules() {
    // CIP Vol. 1 Ed. 3.37 §§5A-36.8, 5A-39.5, 6-39.2/4/9; CIP PCTS §4.33–4.37.
    let emfc_caps = DeviceCapabilities::emfc();
    let mfc_caps = DeviceCapabilities::mfc();
    let mut emfc = FlowControllerProfile::<_, 3>::new(Plant::idle(emfc_caps), emfc_caps);
    let mfc = FlowControllerProfile::<_, 1>::new(Plant::idle(mfc_caps), mfc_caps);
    let mut out = [0u8; 16];

    for (class, rev, max_inst) in [
        (0x30u16, 2u16, 1u16),
        (0x31, 1, 3),
        (0x32, 1, 1),
        (0x33, 1, 1),
        (0x34, 1, 1),
    ] {
        for (attr, expected) in [(1, rev), (2, max_inst), (3, max_inst)] {
            let n = emfc
                .dispatch(Request::get_attribute(class, 0, attr), &mut out)
                .unwrap();
            assert_eq!(n, 2);
            assert_eq!(u16::from_le_bytes([out[0], out[1]]), expected);
        }
        assert_eq!(
            emfc.dispatch(Request::get_attribute(class, 0, 99), &mut out),
            Err(ExplicitError::from(CipError::AttributeNotSupported))
        );
    }

    assert!(
        mfc.declares(ObjectPath::attribute(0x31, 1, 99), 0x0e),
        "MFC declares sensor 1 standard attribute"
    );
    assert!(
        !mfc.declares(ObjectPath::attribute(0x31, 1, 100), 0x0e),
        "MFC leaves sensor 1 vendor attribute open to extensions"
    );
    assert!(
        mfc.declares(ObjectPath::attribute(0x31, 2, 99), 0x0e),
        "MFC owns missing sensor 2 standard attribute to return ObjectDoesNotExist"
    );
    assert!(
        mfc.declares(ObjectPath::attribute(0x31, 2, 100), 0x0e),
        "MFC blocks vendor attributes on missing sensor 2"
    );
    assert!(
        emfc.declares(ObjectPath::attribute(0x31, 2, 99), 0x0e),
        "EMFC declares sensor 2 standard attribute"
    );
    assert!(
        !emfc.declares(ObjectPath::attribute(0x31, 2, 100), 0x0e),
        "EMFC leaves sensor 2 vendor attribute open to extensions"
    );
    assert!(
        mfc.declares(ObjectPath::attribute(0x34, 1, 3), 0x0e),
        "MFC owns disabled gas calibration to return PathDestinationUnknown"
    );
    assert!(
        mfc.declares(ObjectPath::attribute(0x34, 1, 100), 0x0e),
        "baseline MFC blocks vendor attributes on disabled gas calibration"
    );
    assert!(
        !emfc.declares(ObjectPath::attribute(0x34, 1, 100), 0x0e),
        "EMFC leaves vendor attributes open on existing gas calibration instance 1"
    );
    assert!(
        emfc.declares(ObjectPath::attribute(0x34, 99, 100), 0x0e),
        "EMFC blocks vendor attributes on missing gas calibration instance 99"
    );
}

#[test]
fn sensor_units_and_gas_calibration_cross_validation_follow_profile_rules() {
    // CIP Vol. 1 Ed. 3.37 §§5A-36.3.2/11, 5A-39.5; CIP PCTS §4.34, §4.37.
    let caps = DeviceCapabilities::emfc();
    let mut emfc = FlowControllerProfile::<_, 3>::new(Plant::idle(caps), caps);
    let mut out = [0u8; 16];

    assert_eq!(
        emfc.dispatch(
            Request::set_attribute(0x31, 1, 4, &0x1400u16.to_le_bytes()),
            &mut out
        ),
        Ok(0)
    );
    assert_eq!(emfc.device().units, 0x1400);

    emfc.device_mut().state = SupervisorState::Executing;
    assert_eq!(
        emfc.dispatch(
            Request::set_attribute(0x31, 1, 4, &0x1001u16.to_le_bytes()),
            &mut out
        ),
        Err(ExplicitError::from(CipError::ObjectStateConflict))
    );
    emfc.device_mut().state = SupervisorState::Idle;

    emfc.device_mut().refuse = true;
    assert_eq!(
        emfc.dispatch(
            Request::set_attribute(0x31, 1, 4, &0x1001u16.to_le_bytes()),
            &mut out
        ),
        Err(ExplicitError::from(CipError::StoreOperationFailure))
    );
    assert_eq!(emfc.device().units, 0x1400);
    emfc.device_mut().refuse = false;

    assert_eq!(
        emfc.dispatch(
            Request::set_attribute(0x31, 2, 35, &1u16.to_le_bytes()),
            &mut out
        ),
        Err(ExplicitError::from(CipError::InvalidAttributeValue))
    );
    assert_eq!(
        emfc.dispatch(
            Request::set_attribute(0x31, 1, 35, &1u16.to_le_bytes()),
            &mut out
        ),
        Ok(0)
    );
    assert_eq!(emfc.device().selected, 1);

    assert_eq!(
        emfc.dispatch(Request::service(0x4b, 0x34, 0, &[]), &mut out),
        Ok(8)
    );
    assert_eq!(&out[..8], &[1, 0, 1, 0, 13, 0, 1, 0]);
}

#[test]
fn flow_controller_profile_coheres_numeric_exception_status_and_reset_kinds() {
    let caps = DeviceCapabilities::mfc_with_actuator().with_real();
    let mut profile = FlowControllerProfile::<_, 1>::new(Plant::idle(caps), caps);
    let mut out = [0u8; 16];

    assert_eq!(profile.active_representation(), Ok(DataType::Int));
    assert_eq!(
        profile.dispatch(Request::get_attribute(0x30, 1, 12), &mut out),
        Ok(1)
    );
    assert_eq!(out[0], 0x03);

    for class in [0x31, 0x32, 0x33] {
        assert_eq!(
            profile.dispatch(
                Request::set_attribute(class, 1, 3, &[DataType::Real.as_u8()]),
                &mut out
            ),
            Ok(0)
        );
    }
    assert_eq!(profile.active_representation(), Ok(DataType::Real));
    assert_eq!(
        profile.dispatch(Request::get_attribute(0x30, 1, 12), &mut out),
        Ok(1)
    );
    assert_eq!(out[0], 0x05);

    profile.reset_application(ResetKind::PowerCycle);
    assert_eq!(profile.device().last_reset, Some(ResetKind::PowerCycle));
    assert_eq!(profile.active_representation(), Ok(DataType::Real));

    profile.reset_application(ResetKind::RestoreDefaults);
    assert_eq!(
        profile.device().last_reset,
        Some(ResetKind::RestoreDefaults)
    );
    assert_eq!(profile.active_representation(), Ok(DataType::Int));
}

struct VendorAttrs {
    user_full_scale: [f32; 3],
    calls: usize,
}

impl ObjectDictionary for VendorAttrs {
    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        for class in [0x31, 0x32, 0x34, 0x64] {
            visit(class);
        }
    }

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.calls += 1;
        if request.path.class == 0x31
            && (1..=3).contains(&request.path.instance)
            && request.path.attribute == Some(110)
        {
            let idx = usize::from(request.path.instance - 1);
            if request.service == 0x0E {
                let value = *self
                    .user_full_scale
                    .get(idx)
                    .ok_or(CipError::ObjectDoesNotExist)?;
                let dst = output.get_mut(..4).ok_or(CipError::ReplyDataTooLarge)?;
                dst.copy_from_slice(&value.to_le_bytes());
                return Ok(4);
            }
            if request.service == 0x10 {
                let Ok(raw) = <[u8; 4]>::try_from(request.data) else {
                    return Err(CipError::InvalidAttributeValue.into());
                };
                let slot = self
                    .user_full_scale
                    .get_mut(idx)
                    .ok_or(CipError::ObjectDoesNotExist)?;
                *slot = f32::from_le_bytes(raw);
                return Ok(0);
            }
        }
        if matches!(request.path.class, 0x04 | 0x30..=0x34)
            && request.path.attribute == Some(100)
            && request.service == 0x0E
        {
            *output.first_mut().ok_or(CipError::ReplyDataTooLarge)? = 0x5A;
            return Ok(1);
        }
        Err(CipError::AttributeNotSupported.into())
    }
}

fn vendor_attr_matcher(path: ObjectPath, service: u8) -> bool {
    matches!(service, 0x0E | 0x10)
        && ((matches!(path.class, 0x04 | 0x30..=0x34) && path.attribute == Some(100))
            || (path.class == 0x31
                && (1..=3).contains(&path.instance)
                && path.attribute == Some(110))
            // Intentional overlaps on standard attrs (< 100) and missing instances must be ignored.
            || (path.class == 0x31 && path.instance == 1 && path.attribute == Some(6))
            || (path.class == 0x30 && path.instance == 2 && path.attribute == Some(1))
            || (path.class == 0x31 && path.instance == 4 && path.attribute == Some(6)))
}

#[test]
fn extended_profile_routes_vendor_attributes_on_assembly_and_s_series_while_protecting_standard_attrs()
 {
    // CIP Vol. 1 Ed. 3.37 Tables 4-10.5/6: vendor attributes extend existing
    // instances without shadowing standard attributes.
    use devicenet_core::{DeclaredDictionary, ExtendedDictionary};

    let caps = DeviceCapabilities::emfc();
    let profile = FlowControllerProfile::<_, 3>::new(Plant::idle(caps), caps);
    let ext = DeclaredDictionary::new(
        VendorAttrs {
            user_full_scale: [100.0, 200.0, 300.0],
            calls: 0,
        },
        vendor_attr_matcher,
    );
    let mut dict = ExtendedDictionary::new(profile, ext);
    let mut out = [0u8; 8];

    // Vendor attr 100 works on existing instances of 0x04 and every enabled S-series class 0x30..=0x34.
    for (class, inst) in [
        (0x04u16, 2u16),
        (0x30, 1),
        (0x31, 1),
        (0x32, 1),
        (0x33, 1),
        (0x34, 1),
    ] {
        out[0] = 0;
        assert_eq!(
            dict.dispatch(Request::get_attribute(class, inst, 100), &mut out),
            Ok(1),
            "vendor attr 100 on class 0x{class:02X}/inst {inst} must route to extension"
        );
        assert_eq!(
            out[0], 0x5A,
            "extension reply for 0x{class:02X}/{inst}/100 must match"
        );
    }

    // Sensor instances 1..=3 vendor attr 110 (e.g. User Full Scale) supports Get and Set.
    assert_eq!(
        dict.dispatch(
            Request::set_attribute(0x31, 2, 110, &250.5_f32.to_le_bytes()),
            &mut out
        ),
        Ok(0)
    );
    assert_eq!(
        dict.dispatch(Request::get_attribute(0x31, 2, 110), &mut out),
        Ok(4)
    );
    assert_eq!(&out[..4], &250.5_f32.to_le_bytes());

    // Standard attribute 0x31/1/6 (Value) stays owned by FlowControllerProfile despite overlap.
    let calls_before = dict.extension.inner().calls;
    assert_eq!(
        dict.dispatch(Request::get_attribute(0x31, 1, 6), &mut out),
        Ok(2)
    );
    assert_eq!(&out[..2], &120_i16.to_le_bytes());
    assert_eq!(
        dict.dispatch(Request::set_attribute(0x31, 1, 6, &[0, 0]), &mut out),
        Err(ExplicitError::from(CipError::AttributeNotSettable))
    );
    // Unclaimed vendor attribute 199 falls back cleanly to FlowControllerProfile.
    assert_eq!(
        dict.dispatch(Request::get_attribute(0x31, 1, 199), &mut out),
        Err(ExplicitError::from(CipError::AttributeNotSupported))
    );

    // Non-existent instances must return ObjectDoesNotExist without invoking the extension.
    for (class, inst, attr) in [
        (0x04u16, 1u16, 100u16),
        (0x04, 99, 100),
        (0x30, 2, 100),
        (0x30, 2, 1),
        (0x31, 4, 100),
        (0x31, 4, 6),
        (0x32, 2, 100),
        (0x33, 2, 100),
        (0x34, 99, 100),
    ] {
        assert_eq!(
            dict.dispatch(Request::get_attribute(class, inst, attr), &mut out),
            Err(ExplicitError::from(CipError::ObjectDoesNotExist)),
            "0x{class:02X}/{inst}/{attr} must return ObjectDoesNotExist"
        );
    }
    assert_eq!(
        dict.extension.inner().calls,
        calls_before,
        "extension must not be called for standard attrs or missing instances"
    );
}

#[test]
fn disabled_s_series_classes_reject_vendor_attributes_without_calling_extension() {
    use devicenet_core::{DeclaredDictionary, ExtendedDictionary};

    let mfc_caps = DeviceCapabilities::mfc().without_actuator();
    let mfc_profile = FlowControllerProfile::<_, 1>::new(Plant::idle(mfc_caps), mfc_caps);
    let mfc_ext = DeclaredDictionary::new(
        VendorAttrs {
            user_full_scale: [100.0, 200.0, 300.0],
            calls: 0,
        },
        vendor_attr_matcher,
    );
    let mut mfc_dict = ExtendedDictionary::new(mfc_profile, mfc_ext);
    let mut classes = Vec::new();
    mfc_dict.for_each_class_id(&mut |id| classes.push(id));
    assert_eq!(
        classes,
        [0x04, 0x30, 0x31, 0x33, 0x64],
        "Extensions cannot re-enable reserved classes"
    );
    let mut out = [0u8; 8];
    for class in [0x32u16, 0x34] {
        assert_eq!(
            mfc_dict.dispatch(Request::get_attribute(class, 1, 100), &mut out),
            Err(ExplicitError::from(CipError::PathDestinationUnknown)),
            "disabled class 0x{class:02X}/1/100 must return PathDestinationUnknown (Table B-1.1)"
        );
    }
    assert_eq!(
        mfc_dict.extension.inner().calls,
        0,
        "extension must not be called for disabled S-series classes"
    );
}

#[test]
fn online_and_offline_class_sets_agree_for_all_capability_combinations() {
    use cip_semiconductor_objects::{visit_profile_classes, visit_standard_assemblies};

    fn check<const N: u16>(caps: DeviceCapabilities) {
        let mut profile = FlowControllerProfile::<_, N>::new(Plant::idle(caps), caps);
        let mut runtime = Vec::new();
        profile.for_each_class_id(&mut |id| runtime.push(id));
        let mut offline = Vec::new();
        visit_profile_classes(caps, &mut |id| offline.push(id));
        assert_eq!(runtime, offline);
        let mut out = [0u8; 2];
        for (class, revision) in [
            (4, 3),
            (0x30, 2),
            (0x31, 1),
            (0x32, 1),
            (0x33, 1),
            (0x34, 1),
        ] {
            let enabled = runtime.contains(&class);
            assert_eq!(profile.contains_instance(class, 0), enabled);
            let res = profile.dispatch(Request::get_attribute(class, 0, 1), &mut out);
            if enabled {
                assert_eq!(res, Ok(2));
                assert_eq!(u16::from_le_bytes(out), revision);
            } else {
                assert_eq!(res, Err(CipError::PathDestinationUnknown.into()));
            }
        }
        let mut layouts = Vec::new();
        visit_standard_assemblies(
            caps,
            FlowControllerProfile::<Plant, N>::profile_kind(),
            &mut |a| layouts.push(a),
        );
        assert!(
            layouts.is_sorted_by_key(|a| a.instance()),
            "Assembly IDs must be ordered"
        );
        for layout in &layouts {
            assert!(
                profile.contains_instance(4, layout.instance()),
                "Missing {layout:?}"
            );
            assert_eq!(
                profile.dispatch(Request::get_attribute(4, layout.instance(), 4), &mut out),
                Ok(2)
            );
            assert_eq!(u16::from_le_bytes(out), layout.byte_len_u16());
        }
        assert_eq!(
            profile.dispatch(Request::get_attribute(4, 0, 3), &mut out),
            Ok(2)
        );
        assert_eq!(usize::from(u16::from_le_bytes(out)), layouts.len());
    }
    // Tables 6-29.1 and 6-39.1 require an actuator on both standard controllers.
    for caps in [DeviceCapabilities::mfc(), DeviceCapabilities::emfc()] {
        assert!(
            caps.supports_actuator(),
            "Controller must implement S-Analog Actuator"
        );
    }
    assert!(
        DeviceCapabilities::emfc().supports_gas_calibration(),
        "EMFC requires gas calibration"
    );
    for flags in 0..=15 {
        let caps = DeviceCapabilities::from_bits_truncate(flags);
        check::<1>(caps);
        check::<3>(caps);
    }
}

#[test]
fn standard_ownership_and_instance_errors_follow_the_class_registry() {
    // Vol. 1 Ed. 3.37 Tables 4-10.6, 4-10.8 and B-1.1.
    let caps = DeviceCapabilities::mfc();
    let mut profile = FlowControllerProfile::<_, 1>::new(Plant::idle(caps), caps);
    for attr in [99, 200, 0x2ff, 0x500, 0x8ff, 0xd00] {
        assert_eq!(
            profile.try_declares(ObjectPath::attribute(0x31, 1, attr), 0x0e),
            Ok(true)
        );
    }
    for attr in [100, 199, 0x300, 0x4ff, 0x900, 0xcff] {
        assert_eq!(
            profile.try_declares(ObjectPath::attribute(0x31, 1, attr), 0x0e),
            Ok(false)
        );
        assert_eq!(
            profile.try_declares(ObjectPath::attribute(0x31, 2, attr), 0x0e),
            Err(CipError::ObjectDoesNotExist)
        );
    }
    let sensor = ObjectPath::instance(0x31, 1);
    for svc in [0x32, 0x4a] {
        assert_eq!(profile.try_declares(sensor, svc), Ok(false));
    }
    for svc in [0x31, 0x4b, 0x4c] {
        assert_eq!(profile.try_declares(sensor, svc), Ok(true));
    }
    for (class, instance, err) in [
        (0x34, 1, CipError::PathDestinationUnknown),
        (0x35, 0, CipError::PathDestinationUnknown),
        (0x31, 2, CipError::ObjectDoesNotExist),
        (4, 21, CipError::ObjectDoesNotExist),
    ] {
        assert_eq!(profile.check_instance(class, instance), Err(err));
        assert_eq!(
            profile.dispatch(Request::get_attribute(class, instance, 1), &mut [0; 2]),
            Err(err.into())
        );
    }
}

#[derive(Default)]
struct GasTable {
    entries: Option<&'static [u16]>,
    probes: std::cell::Cell<usize>,
    failed: bool,
}

impl SemiconductorDevice for GasTable {
    fn int_inputs(&self) -> Result<IntInputs, CipError> {
        Ok(IntInputs::default())
    }
    fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
        Ok(())
    }
    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        // No backend callback may create an extra instance or override the
        // authoritative row. Instance 1 has no data without an enumerator.
        if path.class == 0x34 && path.instance != 1 {
            return Ok(StandardValue::Uint(42));
        }
        Err(CipError::AttributeNotSupported)
    }
    fn write_standard(&mut self, path: ObjectPath, _value: StandardValue) -> Result<(), CipError> {
        if path == ObjectPath::attribute(0x31, 1, 35) {
            return Ok(());
        }
        Err(CipError::AttributeNotSupported)
    }
    fn visit_gas_calibrations(
        &self,
        visit: &mut dyn FnMut(GasCalibrationEntry),
    ) -> Result<bool, CipError> {
        self.probes.set(self.probes.get() + 1);
        if self.failed {
            return Err(CipError::ResourceUnavailable);
        }
        let Some(entries) = self.entries else {
            return Ok(false);
        };
        for &instance in entries {
            visit(GasCalibrationEntry {
                instance,
                gas_standard_number: 13,
                valid_sensor_instance: 1,
            });
        }
        Ok(true)
    }
}

#[test]
fn gas_class_list_and_instance_statistics_distinguish_empty_and_default_tables() {
    // Tables 5A-39.2 and 5A-39.4. No enumerator means the default instance
    // with zeroed required attributes. An explicit empty table has zero slots.
    let mut profile = FlowControllerProfile::<_, 1>::new(
        GasTable::default(),
        DeviceCapabilities::mfc().with_gas_calibration(),
    );
    let mut out = [0u8; 16];
    let list = Request::service(0x4b, 0x34, 0, &[]);
    assert_eq!(profile.dispatch(list, &mut out), Ok(8));
    assert_eq!(&out[..8], &[1, 0, 1, 0, 0, 0, 0, 0]);
    assert_eq!(
        profile.dispatch(list, &mut [0; 7]),
        Err(CipError::ReplyDataTooLarge.into())
    );
    assert_eq!(profile.check_instance(0x34, 1), Ok(()));
    assert_eq!(
        profile.check_instance(0x34, 2),
        Err(CipError::ObjectDoesNotExist)
    );
    // Table 5A-39.2 specifies sensor ID zero as no valid sensor.
    assert_eq!(
        profile.dispatch(Request::set_attribute(0x31, 1, 35, &[1, 0]), &mut out),
        Err(CipError::InvalidAttributeValue.into())
    );
    profile.device_mut().entries = Some(&[]);
    assert_eq!(profile.dispatch(list, &mut out), Ok(2));
    assert_eq!(&out[..2], &[0, 0]);
    assert_eq!(
        profile.check_instance(0x34, 1),
        Err(CipError::ObjectDoesNotExist)
    );
    profile.device_mut().entries = Some(&[2, 9]);
    assert_eq!(profile.dispatch(list, &mut out), Ok(14));
    assert_eq!(&out[..14], &[2, 0, 2, 0, 13, 0, 1, 0, 9, 0, 13, 0, 1, 0]);
    for (attr, expected) in [(3, 13), (4, 1)] {
        let before = profile.device().probes.get();
        assert_eq!(
            profile.dispatch(Request::get_attribute(0x34, 9, attr), &mut out),
            Ok(2)
        );
        assert_eq!(&out[..2], &[expected, 0]);
        assert_eq!(profile.device().probes.get(), before + 1);
    }
    assert_eq!(
        profile.dispatch(Request::set_attribute(0x31, 1, 35, &[9, 0]), &mut out),
        Ok(0)
    );
    for (attr, expected) in [(2, 9), (3, 2)] {
        assert_eq!(
            profile.dispatch(Request::get_attribute(0x34, 0, attr), &mut out),
            Ok(2)
        );
        assert_eq!(&out[..2], &[expected, 0]);
    }
}

#[test]
fn sparse_gas_vendor_lookup_is_fallible_and_probes_once_per_request() {
    use cip_semiconductor_objects::FlowController;
    use devicenet_core::{DeclaredDictionary, ExtendedDictionary};
    let table = GasTable {
        entries: Some(&[2, 9]),
        ..GasTable::default()
    };
    let profile = FlowControllerProfile::<_, 3>::new(table, DeviceCapabilities::emfc());
    let handler = VendorAttrs {
        user_full_scale: [0.0; 3],
        calls: 0,
    };
    let mut dict = ExtendedDictionary::new(
        profile,
        DeclaredDictionary::new(handler, vendor_attr_matcher),
    );
    let mut out = [0u8; 1];
    assert_eq!(
        dict.dispatch(Request::get_attribute(0x34, 9, 100), &mut out),
        Ok(1)
    );
    assert_eq!(dict.base.device().probes.get(), 1);
    assert_eq!(
        dict.dispatch(Request::get_attribute(0x34, 3, 100), &mut out),
        Err(CipError::ObjectDoesNotExist.into())
    );
    assert_eq!(dict.base.device().probes.get(), 2);
    dict.base.device_mut().failed = true;
    assert_eq!(
        dict.dispatch(Request::get_attribute(0x34, 9, 100), &mut out),
        Err(CipError::ResourceUnavailable.into())
    );
    assert_eq!(dict.base.device().probes.get(), 3);
    assert_eq!(dict.extension.inner().calls, 1);

    // The public controller adapter must preserve the same single-pass lookup
    // for both standard operations and delegated vendor attributes.
    dict.base.device_mut().failed = false;
    let mut wrapped =
        ExtendedDictionary::new(FlowController::from_profile(dict.base), dict.extension);
    let mut value = [0u8; 2];
    assert_eq!(
        wrapped.dispatch(Request::get_attribute(0x34, 9, 3), &mut value),
        Ok(2)
    );
    assert_eq!(value, 13u16.to_le_bytes());
    assert_eq!(wrapped.base.app().probes.get(), 4);
    assert_eq!(wrapped.extension.inner().calls, 1);
    assert_eq!(
        wrapped.dispatch(Request::get_attribute(0x34, 9, 100), &mut value),
        Ok(1)
    );
    assert_eq!(wrapped.base.app().probes.get(), 5);
    assert_eq!(wrapped.extension.inner().calls, 2);

    // No extension claims attribute 110 on this class. Resolving ownership
    // must not probe the same dynamic slot again before the fallback read.
    assert_eq!(
        wrapped.dispatch(Request::get_attribute(0x34, 9, 110), &mut value),
        Ok(2)
    );
    assert_eq!(
        value,
        42u16.to_le_bytes(),
        "read_standard supplies the fallback"
    );
    assert_eq!(wrapped.base.app().probes.get(), 6);
    assert_eq!(wrapped.extension.inner().calls, 2);
}

#[test]
fn read_only_instance_attributes_do_not_reach_a_permissive_write_hook() {
    // Vol. 1 Ed. 3.37 Tables 5A-35.2 through 5A-39.2 and 6-29.2/6-39.2.
    struct Permissive {
        writes: usize,
    }
    impl SemiconductorDevice for Permissive {
        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            Ok(IntInputs::default())
        }
        fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
            Ok(())
        }
        fn read_standard(&self, _path: ObjectPath) -> Result<StandardValue, CipError> {
            Ok(StandardValue::Uint(42))
        }
        fn write_standard(
            &mut self,
            _path: ObjectPath,
            _value: StandardValue,
        ) -> Result<(), CipError> {
            self.writes += 1;
            Ok(())
        }
    }
    let mut profile =
        FlowControllerProfile::<_, 3>::new(Permissive { writes: 0 }, DeviceCapabilities::emfc());
    let mut out = [0u8; 2];
    assert_eq!(
        profile.dispatch(Request::get_attribute(0x31, 1, 99), &mut out),
        Ok(2)
    );
    assert_eq!(out, 1u16.to_le_bytes());
    for (class, attrs) in [
        (
            0x30,
            &[
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 18, 19, 20, 21, 23, 24, 99,
            ][..],
        ),
        (0x31, &[1, 2, 5, 6, 7, 10, 11, 13, 15, 28, 30, 32, 33, 99]),
        (0x32, &[1, 2, 7, 12, 14]),
        (0x33, &[1, 2, 7, 10]),
        (0x34, &[1, 2, 3, 4, 8, 9, 10, 95, 96, 99]),
    ] {
        for &attr in attrs {
            assert_eq!(
                profile.dispatch(Request::set_attribute(class, 1, attr, &[1]), &mut out),
                Err(CipError::AttributeNotSettable.into()),
                "Unexpected SET response for {class:#X}/1/{attr}"
            );
        }
    }
    assert_eq!(
        profile.device().writes,
        0,
        "Read-only attributes must not reach write_standard"
    );
}
