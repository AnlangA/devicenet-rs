use cip_semiconductor_objects::standard::{
    dispatch_standard, notify_io_closed, notify_io_data, notify_io_opened, standard_declares,
};
use cip_semiconductor_objects::{
    DataType, DeviceCapabilities, ExceptionDetail, FlowControllerProfile, IntInputs, OutputUpdate,
    ProfileKind, RealInputs, RealOutputUpdate, SemiconductorDevice, ShortText, StandardValue,
    SupervisorCommand, SupervisorEvent, SupervisorState,
};
use devicenet_core::{CipError, ObjectDictionary, ObjectPath, Request, ResetKind};

struct Plant {
    caps: DeviceCapabilities,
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
            caps,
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
    fn capabilities(&self) -> DeviceCapabilities {
        self.caps
    }

    fn int_inputs(&self) -> IntInputs {
        IntInputs {
            status: 0x03,
            flow: 120,
            setpoint: self.int_sp,
            ..IntInputs::default()
        }
    }

    fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
        if let Some(sp) = update.setpoint {
            self.int_sp = sp;
        }
        Ok(())
    }

    fn real_inputs(&self) -> Result<RealInputs, CipError> {
        if !self.caps.supports_real() {
            return Err(CipError::AttributeNotSupported);
        }
        Ok(RealInputs {
            status: 0x05,
            flow: 12.5,
            setpoint: self.real_sp,
            ..RealInputs::default()
        })
    }

    fn apply_real_outputs(&mut self, update: RealOutputUpdate) -> Result<(), CipError> {
        if !self.caps.supports_real() {
            return Err(CipError::AttributeNotSupported);
        }
        if let Some(sp) = update.setpoint {
            self.real_sp = sp;
        }
        Ok(())
    }

    fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
        Ok(self.state)
    }

    fn supervisor_event(&mut self, event: SupervisorEvent) -> Result<(), CipError> {
        match event {
            SupervisorEvent::IoDataReceived => self.state = SupervisorState::Executing,
            SupervisorEvent::IoClosed => self.state = SupervisorState::Idle,
            _ => {}
        }
        Ok(())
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

    fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
        match (path.class, path.instance, path.attribute) {
            (0x30, 1, Some(3)) => Ok(StandardValue::ShortString(ShortText::new(
                if self.caps.supports_gas_calibration() {
                    "EMFC"
                } else {
                    "MFC"
                },
            )?)),
            (0x30, 1, Some(4)) => Ok(StandardValue::ShortString(ShortText::new("E54-0997")?)),
            (0x30, 1, Some(5)) => Ok(StandardValue::ShortString(ShortText::new("Maker")?)),
            (0x30, 1, Some(13 | 14)) => Ok(StandardValue::ExceptionDetail(ExceptionDetail::emfc(
                [2, 0],
                [1, 0x10],
                0,
            ))),
            (0x31, 1, Some(3)) => Ok(StandardValue::Usint(self.nv_data_type.to_raw())),
            (0x31, 1, Some(4)) => Ok(StandardValue::Uint(self.units)),
            (0x31, 1, Some(5)) => Ok(StandardValue::Bool(true)),
            (0x31, 1..=3, Some(35)) => Ok(StandardValue::Uint(self.selected)),
            (0x34, 0, Some(0x4b)) => StandardValue::bytes(&[1, 0, 1, 0, 13, 0, 1, 0]),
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
                self.nv_data_type = DataType::from_raw(raw)?;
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

fn req(service: u8, class: u16, instance: u16, attribute: Option<u16>, data: &[u8]) -> Request<'_> {
    Request {
        service,
        path: ObjectPath {
            class,
            instance,
            attribute,
        },
        data,
    }
}

#[test]
fn supervisor_routes_all_service_states_and_keeps_failed_commands_atomic() {
    // CIP Vol. 1 Ed. 3.37 §§5A-35.4–6, Tables 5A-35.10–12.
    let mut plant = Plant::idle(DeviceCapabilities::mfc());
    let sensors = ProfileKind::Mfc.sensors();

    assert_eq!(
        dispatch_standard(&mut plant, req(0x07, 0x30, 1, None, &[]), &mut [], sensors),
        Err(CipError::AlreadyInRequestedMode)
    );

    plant.refuse = true;
    assert_eq!(
        dispatch_standard(&mut plant, req(0x06, 0x30, 1, None, &[]), &mut [], sensors),
        Err(CipError::DeviceStateConflict)
    );
    assert_eq!(plant.state, SupervisorState::Idle);

    plant.refuse = false;
    assert_eq!(
        dispatch_standard(&mut plant, req(0x06, 0x30, 1, None, &[]), &mut [], sensors),
        Ok(0)
    );
    assert_eq!(plant.state, SupervisorState::Executing);
    assert_eq!(
        dispatch_standard(&mut plant, req(0x06, 0x30, 1, None, &[]), &mut [], sensors),
        Err(CipError::AlreadyInRequestedMode)
    );

    // PerformDiagnostics (0x4E): IDs 1..=127 rejected with InvalidParameter (0x20),
    // empty rejected with NotEnoughData, 0 and 128..=255 accepted.
    assert_eq!(
        dispatch_standard(&mut plant, req(0x4e, 0x30, 1, None, &[1]), &mut [], sensors),
        Err(CipError::InvalidParameter)
    );
    assert_eq!(
        dispatch_standard(
            &mut plant,
            req(0x4e, 0x30, 1, None, &[127]),
            &mut [],
            sensors
        ),
        Err(CipError::InvalidParameter)
    );
    assert_eq!(
        dispatch_standard(&mut plant, req(0x4e, 0x30, 1, None, &[]), &mut [], sensors),
        Err(CipError::NotEnoughData)
    );
    assert_eq!(
        dispatch_standard(&mut plant, req(0x4e, 0x30, 1, None, &[0]), &mut [], sensors),
        Ok(0)
    );
    assert_eq!(plant.last_diag, Some(0));
    assert_eq!(plant.state, SupervisorState::Abort);

    assert_eq!(
        dispatch_standard(
            &mut plant,
            req(0x4e, 0x30, 1, None, &[128]),
            &mut [],
            sensors
        ),
        Ok(0)
    );
    assert_eq!(plant.last_diag, Some(128));

    // Reset (0x05) then Recover
    assert_eq!(
        dispatch_standard(&mut plant, req(0x05, 0x30, 1, None, &[]), &mut [], sensors),
        Ok(0)
    );
    assert_eq!(plant.state, SupervisorState::SelfTesting);
    assert_eq!(
        dispatch_standard(&mut plant, req(0x06, 0x30, 1, None, &[]), &mut [], sensors),
        Err(CipError::ObjectStateConflict)
    );

    notify_io_opened(&mut plant);
    notify_io_data(&mut plant);
    assert_eq!(plant.state, SupervisorState::Executing);
    notify_io_closed(&mut plant);
    assert_eq!(plant.state, SupervisorState::Idle);
}

#[test]
fn identifies_profiles_and_encodes_manufacturer_and_detail_without_padding() {
    // CIP Vol. 1 Ed. 3.37 §§5A-35.2–3, 6-29.7.1, 6-39.9.1.
    let mut mfc = Plant::idle(DeviceCapabilities::mfc().with_extended_exception());
    let mut emfc = Plant::idle(DeviceCapabilities::emfc());
    let mut out = [0xcc; 16];

    let n = dispatch_standard(
        &mut mfc,
        req(0x0e, 0x30, 1, Some(3), &[]),
        &mut out,
        ProfileKind::Mfc.sensors(),
    )
    .unwrap();
    assert_eq!(&out[..n], b"\x03MFC");

    let n = dispatch_standard(
        &mut mfc,
        req(0x0e, 0x30, 1, Some(5), &[]),
        &mut out,
        ProfileKind::Mfc.sensors(),
    )
    .unwrap();
    assert_eq!(&out[..n], b"\x05Maker");

    let n = dispatch_standard(
        &mut mfc,
        req(0x0e, 0x30, 1, Some(14), &[]),
        &mut out,
        ProfileKind::Mfc.sensors(),
    )
    .unwrap();
    assert_eq!(&out[..n], &[2, 2, 0, 1, 1, 1, 0]);

    for (attr, expected) in [
        (3, &b"\x04EMFC"[..]),
        (4, &b"\x08E54-0997"[..]),
        (14, &[2, 2, 0, 2, 1, 0x10, 1, 0][..]),
    ] {
        let n = dispatch_standard(
            &mut emfc,
            req(0x0e, 0x30, 1, Some(attr), &[]),
            &mut out,
            ProfileKind::Emfc.sensors(),
        )
        .unwrap();
        assert_eq!(&out[..n], expected);
    }

    assert_eq!(
        ShortText::new(&"a".repeat(ShortText::MAX_LEN + 1)),
        Err(CipError::InvalidAttributeValue)
    );
}

#[test]
fn sensor_bounds_units_calibration_and_class0_follow_profile_rules() {
    // CIP Vol. 1 Ed. 3.37 §§5A-36.3.2/11, 5A-36.8, 5A-39.5, 6-39.2/4/9; CIP PCTS §4.33–4.37.
    let mut p = Plant::idle(DeviceCapabilities::emfc());
    let sensors = ProfileKind::Emfc.sensors();
    let mut out = [0u8; 16];

    // Class 0 attributes across S-series (1=Revision, 2=MaxInstance, 3=NumInstances, 99=Subclass)
    for (class, rev, max_inst) in [
        (0x30u16, 2u16, 1u16),
        (0x31, 1, 3),
        (0x32, 1, 1),
        (0x33, 1, 1),
        (0x34, 1, 1),
    ] {
        for (attr, expected) in [(1, rev), (2, max_inst), (3, max_inst)] {
            let n = dispatch_standard(
                &mut p,
                req(0x0e, class, 0, Some(attr), &[]),
                &mut out,
                sensors,
            )
            .unwrap();
            assert_eq!(n, 2);
            assert_eq!(u16::from_le_bytes([out[0], out[1]]), expected);
        }
        assert_eq!(
            dispatch_standard(
                &mut p,
                req(0x0e, class, 0, Some(99), &[]),
                &mut out,
                sensors
            ),
            Err(CipError::AttributeNotSupported)
        );
    }

    // Units write and state/value validation
    assert_eq!(
        dispatch_standard(
            &mut p,
            req(0x10, 0x31, 1, Some(4), &0x1400u16.to_le_bytes()),
            &mut out,
            sensors
        ),
        Ok(0)
    );
    assert_eq!(p.units, 0x1400);

    p.state = SupervisorState::Executing;
    assert_eq!(
        dispatch_standard(
            &mut p,
            req(0x10, 0x31, 1, Some(4), &0x1001u16.to_le_bytes()),
            &mut out,
            sensors
        ),
        Err(CipError::ObjectStateConflict)
    );
    p.state = SupervisorState::Idle;

    p.refuse = true;
    assert_eq!(
        dispatch_standard(
            &mut p,
            req(0x10, 0x31, 1, Some(4), &0x1001u16.to_le_bytes()),
            &mut out,
            sensors
        ),
        Err(CipError::StoreOperationFailure)
    );
    assert_eq!(p.units, 0x1400);
    p.refuse = false;

    // Sensor attr 35 cross-validated against 0x34/1/4 (UINT 1)
    assert_eq!(
        dispatch_standard(
            &mut p,
            req(0x10, 0x31, 2, Some(35), &1u16.to_le_bytes()),
            &mut out,
            sensors
        ),
        Err(CipError::ObjectStateConflict)
    );
    assert_eq!(
        dispatch_standard(
            &mut p,
            req(0x10, 0x31, 1, Some(35), &1u16.to_le_bytes()),
            &mut out,
            sensors
        ),
        Ok(0)
    );
    assert_eq!(p.selected, 1);

    // 0x34/0 service 0x4B Get_All_Instances
    assert_eq!(
        dispatch_standard(&mut p, req(0x4b, 0x34, 0, None, &[]), &mut out, sensors),
        Ok(8)
    );
    assert_eq!(&out[..8], &[1, 0, 1, 0, 13, 0, 1, 0]);

    let mfc_caps = DeviceCapabilities::mfc();
    let emfc_caps = DeviceCapabilities::emfc();
    assert!(standard_declares(
        ObjectPath {
            class: 0x31,
            instance: 1,
            attribute: Some(99),
        },
        0x0e,
        mfc_caps,
        1
    ));
    assert!(!standard_declares(
        ObjectPath {
            class: 0x31,
            instance: 2,
            attribute: Some(99),
        },
        0x0e,
        mfc_caps,
        1
    ));
    assert!(standard_declares(
        ObjectPath {
            class: 0x31,
            instance: 2,
            attribute: Some(99),
        },
        0x0e,
        emfc_caps,
        3
    ));
    assert!(!standard_declares(
        ObjectPath {
            class: 0x34,
            instance: 1,
            attribute: Some(3),
        },
        0x0e,
        mfc_caps,
        1
    ));
}

#[test]
fn flow_controller_profile_coheres_numeric_exception_status_and_reset_kinds() {
    let mut profile = FlowControllerProfile::<_, 1>::new(Plant::idle(
        DeviceCapabilities::mfc_with_actuator().with_real(),
    ));
    let mut out = [0u8; 16];

    // Default representation is INT (0xC3) -> ExceptionStatus 0x03
    assert_eq!(profile.active_representation(), Ok(DataType::Int));
    assert_eq!(
        profile.dispatch(req(0x0e, 0x30, 1, Some(12), &[]), &mut out),
        Ok(1)
    );
    assert_eq!(out[0], 0x03);

    // Changing Data_Type across 0x31..0x33 to REAL switches ExceptionStatus coherently
    for class in [0x31, 0x32, 0x33] {
        assert_eq!(
            profile.dispatch(
                req(0x10, class, 1, Some(3), &[DataType::Real.to_raw()]),
                &mut out
            ),
            Ok(0)
        );
    }
    assert_eq!(profile.active_representation(), Ok(DataType::Real));
    assert_eq!(
        profile.dispatch(req(0x0e, 0x30, 1, Some(12), &[]), &mut out),
        Ok(1)
    );
    assert_eq!(out[0], 0x05);

    // Type 0 PowerCycle preserves Data_Type=REAL; Type 1 RestoreDefaults resets to INT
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
