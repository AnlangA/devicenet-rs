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
        Ok(0)
    );
    assert_eq!(profile.device().last_diag, Some(64));
    assert_eq!(
        profile.dispatch(Request::service(0x4e, 0x30, 1, &[127]), &mut []),
        Ok(0)
    );
    assert_eq!(profile.device().last_diag, Some(127));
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
        "MFC declares sensor 1"
    );
    assert!(
        !mfc.declares(ObjectPath::attribute(0x31, 2, 99), 0x0e),
        "MFC does not declare sensor 2"
    );
    assert!(
        emfc.declares(ObjectPath::attribute(0x31, 2, 99), 0x0e),
        "EMFC declares sensor 2"
    );
    assert!(
        !mfc.declares(ObjectPath::attribute(0x34, 1, 3), 0x0e),
        "baseline MFC does not declare gas calibration"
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

#[test]
fn extended_profile_routes_vendor_attributes_on_assembly_and_s_series_while_protecting_standard_attrs()
 {
    // CIP Vol. 1 Ed. 3.37 Table 4-4.1: attributes >= 100 are vendor-specific and must be
    // claimable by composed extensions without shadowing standard attributes (< 100).
    use devicenet_core::{DeclaredDictionary, ExtendedDictionary};

    struct VendorAttrs {
        user_full_scale: [f32; 3],
        calls: usize,
    }

    impl ObjectDictionary for VendorAttrs {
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
                    let dst = output.get_mut(..4).ok_or(CipError::ReplyDataTooLarge)?;
                    dst.copy_from_slice(&self.user_full_scale[idx].to_le_bytes());
                    return Ok(4);
                }
                if request.service == 0x10 {
                    let Ok(raw) = <[u8; 4]>::try_from(request.data) else {
                        return Err(CipError::InvalidAttributeValue.into());
                    };
                    self.user_full_scale[idx] = f32::from_le_bytes(raw);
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

    let caps = DeviceCapabilities::emfc();
    let profile = FlowControllerProfile::<_, 3>::new(Plant::idle(caps), caps);
    let ext = DeclaredDictionary::new(
        VendorAttrs {
            user_full_scale: [100.0, 200.0, 300.0],
            calls: 0,
        },
        |path: ObjectPath, service: u8| {
            matches!(service, 0x0E | 0x10)
                && ((matches!(path.class, 0x04 | 0x30..=0x34) && path.attribute == Some(100))
                    || (path.class == 0x31
                        && (1..=3).contains(&path.instance)
                        && path.attribute == Some(110))
                    // Intentional overlap on standard attribute 6 (< 100) must be ignored.
                    || (path.class == 0x31 && path.instance == 1 && path.attribute == Some(6)))
        },
    );
    let mut dict = ExtendedDictionary::new(profile, ext);
    let mut out = [0u8; 8];

    // Vendor attr 100 works on 0x04 and every S-series class 0x30..=0x34.
    for class in [0x04u16, 0x30, 0x31, 0x32, 0x33, 0x34] {
        out[0] = 0;
        assert_eq!(
            dict.dispatch(Request::get_attribute(class, 1, 100), &mut out),
            Ok(1),
            "vendor attr 100 on class 0x{class:02X} must route to extension"
        );
        assert_eq!(out[0], 0x5A);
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
    assert_eq!(dict.extension.inner().calls, calls_before);
}
