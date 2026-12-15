//! Numeric representation (`INT` vs `REAL`) scalar codecs, `Data_Type` caching, and I/O mutual exclusion.
//!
//! Manages per-instance S-series `Data_Type` (`0x31..=0x33` Attribute `3`) values via
//! [`NumericState`], enforces `INT`/`REAL` active I/O mutual exclusion, and provides
//! little-endian `INT`/`REAL` scalar codecs.

use core::fmt;

use devicenet_core::objects::write_value;
use devicenet_core::protocol::service;
use devicenet_core::{CipError, ObjectPath, Request, ResetKind};

use crate::assembly::AssemblyBinding;
use crate::protocol::{attr, class_id, limits, s_service, sensor_instance};
use crate::standard::{
    ProfileKind, StandardValue, SupervisorState, decode_array, decode_usint,
    dispatch_sensor_calibration, dispatch_standard, ensure_actuator_writable, ensure_empty,
    ensure_output_writable,
};
use crate::{
    DeviceCapabilities, IntOutputCommand, RealOutputCommand, SemiconductorDevice, ValveOverride,
};

#[derive(Clone, Copy)]
enum AttrOp {
    Get,
    Set,
}

/// CIP numeric representation code for S-series `Data_Type` (Attribute `3`).
///
/// CIP Vol. 1 Ed. 3.37 Appendix C / §5A-36..§5A-38.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DataType {
    /// Signed 16-bit integer (`INT`, `0xC3`, 2 bytes little-endian).
    #[default]
    Int = limits::DATA_TYPE_INT,
    /// IEEE-754 single-precision float (`REAL`, `0xCA`, 4 bytes little-endian).
    Real = limits::DATA_TYPE_REAL,
}

impl DataType {
    /// Returns the raw CIP data type code (`0xC3` or `0xCA`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a CIP `USINT` data type code (`0xC3` = `INT`, `0xCA` = `REAL`).
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            limits::DATA_TYPE_INT => Some(Self::Int),
            limits::DATA_TYPE_REAL => Some(Self::Real),
            _ => None,
        }
    }

    /// Returns the encoded byte width of one scalar process value (`2` or `4`).
    #[must_use]
    pub const fn byte_len(self) -> usize {
        match self {
            Self::Int => 2,
            Self::Real => 4,
        }
    }
}

impl TryFrom<u8> for DataType {
    type Error = CipError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_u8(value).ok_or(CipError::InvalidAttributeValue)
    }
}

impl From<DataType> for u8 {
    fn from(data_type: DataType) -> Self {
        data_type.as_u8()
    }
}

impl fmt::Display for DataType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Int => "INT",
            Self::Real => "REAL",
        })
    }
}

/// Normalizes `-0.0` to `+0.0` while preserving all other IEEE-754 values.
#[inline]
#[must_use]
pub(crate) const fn canonical_real(value: f32) -> f32 {
    if value == 0.0 { 0.0 } else { value }
}

/// Decodes a finite IEEE-754 little-endian `f32` from `data`, normalizing `-0.0` to `+0.0`.
pub(crate) fn decode_f32(data: &[u8]) -> Result<f32, CipError> {
    let bytes = decode_array::<4>(data)?;
    let val = f32::from_le_bytes(bytes);
    if !val.is_finite() {
        return Err(CipError::InvalidAttributeValue);
    }
    Ok(canonical_real(val))
}

/// Decodes a little-endian `i16` from `data`.
pub(crate) fn decode_i16(data: &[u8]) -> Result<i16, CipError> {
    Ok(i16::from_le_bytes(decode_array::<2>(data)?))
}

/// Encodes a finite IEEE-754 little-endian `f32` into `output`, normalizing `-0.0` to `+0.0`.
pub(crate) fn encode_f32(value: f32, output: &mut [u8]) -> Result<usize, CipError> {
    if !value.is_finite() {
        return Err(CipError::InvalidAttributeValue);
    }
    write_value(output, &canonical_real(value).to_le_bytes())
}

/// Owns per-instance `Data_Type` (`0x31..=0x33` Attr `3`) state, optional NV synchronization,
/// and active I/O format mutual exclusion across INT and REAL representations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct NumericState {
    /// Cached per-instance `DataType`:
    /// `[0]=(0x31,1), [1]=(0x31,2), [2]=(0x31,3), [3]=(0x32,1), [4]=(0x33,1)`.
    formats: [Option<DataType>; 5],
    /// Active standard-assembly numeric format and open-connection reference count.
    standard_io: Option<(DataType, u8)>,
    /// Open pure-vendor or untyped I/O connection count (does not lock `INT`/`REAL`).
    untyped_io: u8,
}

impl NumericState {
    const ALL_SLOTS: [(u16, u16); 5] = [
        (class_id::SENSOR, sensor_instance::MASSFLOW),
        (class_id::SENSOR, sensor_instance::PRESSURE),
        (class_id::SENSOR, sensor_instance::TEMPERATURE),
        (class_id::ACTUATOR, 1),
        (class_id::CONTROLLER, 1),
    ];

    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            formats: [None; 5],
            standard_io: None,
            untyped_io: 0,
        }
    }

    #[must_use]
    pub(crate) const fn has_io(self) -> bool {
        self.standard_io.is_some() || self.untyped_io > 0
    }

    #[must_use]
    pub(crate) const fn active_io_format(self) -> Option<DataType> {
        match self.standard_io {
            Some((fmt, _)) => Some(fmt),
            None => None,
        }
    }

    pub(crate) fn current<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        capabilities: DeviceCapabilities,
        class: u16,
        instance: u16,
    ) -> Result<DataType, CipError> {
        let Some(slot) = Self::slot_index(class, instance).and_then(|i| self.formats.get_mut(i))
        else {
            return Err(CipError::ObjectDoesNotExist);
        };
        if !capabilities.supports_real() {
            *slot = Some(DataType::Int);
            return Ok(DataType::Int);
        }
        if let Some(fmt) = *slot {
            return Ok(fmt);
        }
        match device.read_standard(ObjectPath::attribute(
            class,
            instance,
            attr::sensor::DATA_TYPE,
        )) {
            Ok(StandardValue::Usint(raw)) => {
                let fmt = DataType::try_from(raw)?;
                *slot = Some(fmt);
                Ok(fmt)
            }
            Ok(_) => Err(CipError::InvalidAttributeValue),
            Err(CipError::AttributeNotSupported | CipError::ResourceUnavailable) => {
                *slot = Some(DataType::Int);
                Ok(DataType::Int)
            }
            Err(err) => Err(err),
        }
    }

    pub(crate) fn set_data_type<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        capabilities: DeviceCapabilities,
        class: u16,
        instance: u16,
        fmt: DataType,
    ) -> Result<(), CipError> {
        let Some(idx) = Self::slot_index(class, instance) else {
            return Err(CipError::ObjectDoesNotExist);
        };
        if fmt == DataType::Real && !capabilities.supports_real() {
            return Err(CipError::InvalidAttributeValue);
        }
        if self.has_io() {
            return Err(CipError::ObjectStateConflict);
        }
        match device.supervisor_state() {
            Ok(SupervisorState::Idle) | Err(CipError::ResourceUnavailable) => {}
            Ok(_) => return Err(CipError::ObjectStateConflict),
            Err(err) => return Err(err),
        }
        match device.write_standard(
            ObjectPath::attribute(class, instance, attr::sensor::DATA_TYPE),
            StandardValue::Usint(fmt.as_u8()),
        ) {
            Ok(()) | Err(CipError::AttributeNotSupported | CipError::ResourceUnavailable) => {
                if let Some(slot) = self.formats.get_mut(idx) {
                    *slot = Some(fmt);
                }
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    pub(crate) fn active_representation<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
    ) -> Result<DataType, CipError> {
        if !capabilities.supports_real() {
            return Ok(DataType::Int);
        }
        if let Some(fmt) = self.active_io_format() {
            return Ok(fmt);
        }
        let mut saw_int = false;
        let mut saw_real = false;
        for (class, instance) in Self::ALL_SLOTS {
            if !Self::slot_active(class, instance, capabilities, profile) {
                continue;
            }
            match self.current(device, capabilities, class, instance)? {
                DataType::Int => saw_int = true,
                DataType::Real => saw_real = true,
            }
        }
        match (saw_int, saw_real) {
            (false, true) => Ok(DataType::Real),
            (_, false) | (true, true) => Ok(DataType::Int),
        }
    }

    pub(crate) const fn validate_io_open(self, binding: AssemblyBinding) -> Result<(), CipError> {
        if let (Some(requested), Some((active, _))) = (binding.format, self.standard_io)
            && active as u8 != requested as u8
        {
            return Err(CipError::ObjectStateConflict);
        }
        Ok(())
    }

    pub(crate) fn on_io_open(&mut self, binding: AssemblyBinding) -> Result<(), CipError> {
        self.validate_io_open(binding)?;
        match binding.format {
            Some(fmt) => {
                let next_count = match self.standard_io {
                    Some((_, count)) => count.saturating_add(1),
                    None => 1,
                };
                self.standard_io = Some((fmt, next_count));
                self.formats = [Some(fmt); 5];
            }
            None => {
                self.untyped_io = self.untyped_io.saturating_add(1);
            }
        }
        Ok(())
    }

    pub(crate) fn sync_nv<D: SemiconductorDevice + ?Sized>(
        device: &mut D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
        format: DataType,
    ) -> Result<(), CipError> {
        for (class, instance) in Self::ALL_SLOTS {
            if !Self::slot_active(class, instance, capabilities, profile) {
                continue;
            }
            match device.write_standard(
                ObjectPath::attribute(class, instance, attr::sensor::DATA_TYPE),
                StandardValue::Usint(format.as_u8()),
            ) {
                Ok(())
                | Err(
                    CipError::AttributeNotSupported
                    | CipError::AttributeNotSettable
                    | CipError::ObjectDoesNotExist
                    | CipError::ResourceUnavailable,
                ) => {}
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    fn probe_slot<D: SemiconductorDevice + ?Sized>(
        self,
        device: &D,
        capabilities: DeviceCapabilities,
        idx: usize,
        class: u16,
        instance: u16,
    ) -> Option<DataType> {
        if !capabilities.supports_real() {
            return Some(DataType::Int);
        }
        if let Some(fmt) = self.formats.get(idx).copied().flatten() {
            return Some(fmt);
        }
        match device.read_standard(ObjectPath::attribute(
            class,
            instance,
            attr::sensor::DATA_TYPE,
        )) {
            Ok(StandardValue::Usint(raw)) => DataType::from_u8(raw),
            Err(
                CipError::AttributeNotSupported
                | CipError::ObjectDoesNotExist
                | CipError::ResourceUnavailable,
            ) => Some(DataType::Int),
            Ok(_) | Err(_) => None,
        }
    }

    pub(crate) fn sync_nv_for_io_open<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
        target: DataType,
    ) -> Result<(), CipError> {
        let mut prior = [None; 5];
        for (idx, (class, instance)) in Self::ALL_SLOTS.into_iter().enumerate() {
            if Self::slot_active(class, instance, capabilities, profile)
                && let Some(slot) = prior.get_mut(idx)
            {
                *slot = self.probe_slot(device, capabilities, idx, class, instance);
            }
        }

        let mut wrote = [false; 5];
        for (idx, (class, instance)) in Self::ALL_SLOTS.into_iter().enumerate() {
            if !Self::slot_active(class, instance, capabilities, profile) {
                continue;
            }
            match device.write_standard(
                ObjectPath::attribute(class, instance, attr::sensor::DATA_TYPE),
                StandardValue::Usint(target.as_u8()),
            ) {
                Ok(()) => {
                    if let Some(flag) = wrote.get_mut(idx) {
                        *flag = true;
                    }
                }
                Err(
                    CipError::AttributeNotSupported
                    | CipError::AttributeNotSettable
                    | CipError::ObjectDoesNotExist
                    | CipError::ResourceUnavailable,
                ) => {}
                Err(err) => {
                    self.rollback_nv_writes(device, prior, wrote, idx);
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    fn rollback_nv_writes<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        prior: [Option<DataType>; 5],
        wrote: [bool; 5],
        failed_idx: usize,
    ) {
        for (idx, (class, instance)) in Self::ALL_SLOTS.into_iter().enumerate().take(failed_idx) {
            if !wrote.get(idx).copied().unwrap_or(false) {
                continue;
            }
            let restored = prior.get(idx).copied().flatten().filter(|&prev| {
                device
                    .write_standard(
                        ObjectPath::attribute(class, instance, attr::sensor::DATA_TYPE),
                        StandardValue::Usint(prev.as_u8()),
                    )
                    .is_ok()
            });
            if let Some(cache) = self.formats.get_mut(idx) {
                *cache = restored;
            }
        }
    }

    pub(crate) fn on_io_close(&mut self, format: Option<DataType>) {
        match format {
            Some(fmt) => {
                if let Some((active, count)) = self.standard_io
                    && active == fmt
                {
                    if count <= 1 {
                        self.standard_io = None;
                    } else {
                        self.standard_io = Some((active, count - 1));
                    }
                }
            }
            None => {
                self.untyped_io = self.untyped_io.saturating_sub(1);
            }
        }
    }

    pub(crate) fn try_reset<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
        kind: ResetKind,
    ) -> Result<(), CipError> {
        self.standard_io = None;
        self.untyped_io = 0;

        match kind {
            ResetKind::PowerCycle => {
                device.reset_application(ResetKind::PowerCycle);
                self.reload_after_power_cycle(device, capabilities, profile);
                Ok(())
            }
            ResetKind::RestoreDefaults => {
                self.formats = [Some(DataType::Int); 5];
                device.reset_application(ResetKind::RestoreDefaults);
                Self::sync_nv(device, capabilities, profile, DataType::Int)
            }
            _ => {
                device.reset_application(kind);
                Ok(())
            }
        }
    }

    fn reload_after_power_cycle<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
    ) {
        for (slot, (class, instance)) in self.formats.iter_mut().zip(Self::ALL_SLOTS) {
            if !Self::slot_active(class, instance, capabilities, profile) {
                continue;
            }
            if !capabilities.supports_real() {
                *slot = Some(DataType::Int);
                continue;
            }
            match device.read_standard(ObjectPath::attribute(
                class,
                instance,
                attr::sensor::DATA_TYPE,
            )) {
                Ok(StandardValue::Usint(raw)) => {
                    *slot = Some(DataType::from_u8(raw).unwrap_or(DataType::Int));
                }
                Err(CipError::AttributeNotSupported | CipError::ResourceUnavailable) => {
                    if slot.is_none() {
                        *slot = Some(DataType::Int);
                    }
                }
                Ok(_) | Err(_) => {
                    *slot = Some(DataType::Int);
                }
            }
        }
    }

    pub(crate) fn dispatch_s_series<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let path = request.path;
        let sensors = profile.sensors();
        if path.class == class_id::SENSOR
            && path.instance >= 1
            && path.instance <= sensors
            && matches!(
                request.service,
                s_service::SENSOR_ZERO_ADJUST | s_service::SENSOR_GAIN_ADJUST
            )
        {
            let fmt = self.current(device, capabilities, class_id::SENSOR, path.instance)?;
            return dispatch_sensor_calibration(device, request, fmt);
        }

        let attr_op = match request.service {
            service::GET_ATTRIBUTE_SINGLE => Some(AttrOp::Get),
            service::SET_ATTRIBUTE_SINGLE => Some(AttrOp::Set),
            _ => None,
        };

        if path.instance != 0
            && let Some(op) = attr_op
            && let Some(attr) = path.attribute
            && let Some(res) =
                self.dispatch_numeric_attr(device, capabilities, profile, op, attr, request, output)
        {
            return res;
        }

        dispatch_standard(device, capabilities, profile, request, output)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal dispatch helper passes profile context without extra wrapper structs"
    )]
    fn dispatch_numeric_attr<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
        op: AttrOp,
        attr: u16,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Option<Result<usize, CipError>> {
        let sensors = profile.sensors();
        let path = request.path;
        match (path.class, path.instance, attr) {
            (class_id::SUPERVISOR, 1, attr::supervisor::EXCEPTION_STATUS) => Some(match op {
                AttrOp::Get => {
                    self.read_exception_status(device, capabilities, profile, request.data, output)
                }
                AttrOp::Set => Err(CipError::AttributeNotSettable),
            }),
            (class_id::SENSOR, inst, attr::sensor::DATA_TYPE) if inst <= sensors => {
                Some(self.handle_data_type(
                    device,
                    capabilities,
                    op,
                    request.data,
                    output,
                    class_id::SENSOR,
                    inst,
                ))
            }
            (class_id::SENSOR, inst, attr::sensor::VALUE) if inst <= sensors => Some(match op {
                AttrOp::Get => ensure_empty(request.data)
                    .and_then(|()| self.read_sensor_value(device, capabilities, inst, output)),
                AttrOp::Set => Err(CipError::AttributeNotSettable),
            }),
            (class_id::ACTUATOR, 1, attr::actuator::DATA_TYPE)
                if capabilities.supports_actuator() =>
            {
                Some(self.handle_data_type(
                    device,
                    capabilities,
                    op,
                    request.data,
                    output,
                    class_id::ACTUATOR,
                    1,
                ))
            }
            (class_id::ACTUATOR, 1, attr::actuator::OVERRIDE)
                if capabilities.supports_actuator() =>
            {
                Some(self.handle_actuator_override(device, capabilities, op, request.data, output))
            }
            (class_id::ACTUATOR, 1, attr::actuator::VALUE) if capabilities.supports_actuator() => {
                Some(self.handle_actuator_value(device, capabilities, op, request.data, output))
            }
            (class_id::CONTROLLER, 1, attr::controller::DATA_TYPE) => Some(self.handle_data_type(
                device,
                capabilities,
                op,
                request.data,
                output,
                class_id::CONTROLLER,
                1,
            )),
            (class_id::CONTROLLER, 1, attr::controller::SETPOINT) => Some(
                self.handle_controller_setpoint(device, capabilities, op, request.data, output),
            ),
            (class_id::CONTROLLER, 1, attr::controller::PROCESS_VARIABLE)
                if profile == ProfileKind::Emfc =>
            {
                Some(match op {
                    AttrOp::Get => ensure_empty(request.data).and_then(|()| {
                        self.read_controller_process_variable(device, capabilities, output)
                    }),
                    AttrOp::Set => Err(CipError::AttributeNotSettable),
                })
            }
            _ => None,
        }
    }

    fn read_exception_status<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
        data: &[u8],
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        ensure_empty(data)?;
        let status = match self.active_representation(device, capabilities, profile)? {
            DataType::Int => device.int_inputs()?.status,
            DataType::Real => device.real_inputs()?.status,
        };
        write_value(output, &[status.bits()])
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal attribute handler forwards target slot and payload cleanly"
    )]
    fn handle_data_type<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        capabilities: DeviceCapabilities,
        op: AttrOp,
        data: &[u8],
        output: &mut [u8],
        class: u16,
        instance: u16,
    ) -> Result<usize, CipError> {
        match op {
            AttrOp::Get => {
                ensure_empty(data)?;
                let fmt = self.current(device, capabilities, class, instance)?;
                write_value(output, &[fmt.as_u8()])
            }
            AttrOp::Set => {
                let raw = decode_usint(data)?;
                let fmt = DataType::try_from(raw)?;
                self.set_data_type(device, capabilities, class, instance, fmt)?;
                Ok(0)
            }
        }
    }

    fn read_controller_process_variable<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        capabilities: DeviceCapabilities,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let fmt = self.current(device, capabilities, class_id::CONTROLLER, 1)?;
        match fmt {
            DataType::Int => write_value(output, &device.int_inputs()?.flow.to_le_bytes()),
            DataType::Real => encode_f32(device.real_inputs()?.flow, output),
        }
    }

    fn read_sensor_value<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        capabilities: DeviceCapabilities,
        instance: u16,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let fmt = self.current(device, capabilities, class_id::SENSOR, instance)?;
        match fmt {
            DataType::Int => {
                let inputs = device.int_inputs()?;
                let value = match instance {
                    sensor_instance::MASSFLOW => inputs.flow,
                    sensor_instance::PRESSURE => inputs.upstream.unwrap_or_default().pressure,
                    sensor_instance::TEMPERATURE => inputs.upstream.unwrap_or_default().temperature,
                    _ => return Err(CipError::ObjectDoesNotExist),
                };
                write_value(output, &value.to_le_bytes())
            }
            DataType::Real => {
                let inputs = device.real_inputs()?;
                let value = match instance {
                    sensor_instance::MASSFLOW => inputs.flow,
                    sensor_instance::PRESSURE => inputs.upstream.unwrap_or_default().pressure,
                    sensor_instance::TEMPERATURE => inputs.upstream.unwrap_or_default().temperature,
                    _ => return Err(CipError::ObjectDoesNotExist),
                };
                encode_f32(value, output)
            }
        }
    }

    fn handle_actuator_override<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        capabilities: DeviceCapabilities,
        op: AttrOp,
        data: &[u8],
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        match op {
            AttrOp::Get => {
                ensure_empty(data)?;
                let fmt = self.current(device, capabilities, class_id::ACTUATOR, 1)?;
                let mode = match fmt {
                    DataType::Int => device.int_inputs()?.override_mode,
                    DataType::Real => device.real_inputs()?.override_mode,
                };
                write_value(output, &[mode.as_u8()])
            }
            AttrOp::Set => {
                let mode = ValveOverride::try_from(decode_usint(data)?)?;
                ensure_actuator_writable(device)?;
                let fmt = self.current(device, capabilities, class_id::ACTUATOR, 1)?;
                match fmt {
                    DataType::Int => device.apply_int_outputs(IntOutputCommand::Override(mode))?,
                    DataType::Real => {
                        device.apply_real_outputs(RealOutputCommand::Override(mode))?;
                    }
                }
                Ok(0)
            }
        }
    }

    fn handle_actuator_value<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        capabilities: DeviceCapabilities,
        op: AttrOp,
        data: &[u8],
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        match op {
            AttrOp::Get => {
                ensure_empty(data)?;
                let fmt = self.current(device, capabilities, class_id::ACTUATOR, 1)?;
                match fmt {
                    DataType::Int => write_value(output, &device.int_inputs()?.valve.to_le_bytes()),
                    DataType::Real => encode_f32(device.real_inputs()?.valve, output),
                }
            }
            AttrOp::Set => {
                let fmt = self.current(device, capabilities, class_id::ACTUATOR, 1)?;
                match fmt {
                    DataType::Int => {
                        let v = decode_i16(data)?;
                        ensure_actuator_writable(device)?;
                        device.apply_int_outputs(IntOutputCommand::Valve(v))?;
                        Ok(0)
                    }
                    DataType::Real => {
                        let v = decode_f32(data)?;
                        ensure_actuator_writable(device)?;
                        device.apply_real_outputs(RealOutputCommand::Valve(v))?;
                        Ok(0)
                    }
                }
            }
        }
    }

    fn handle_controller_setpoint<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        capabilities: DeviceCapabilities,
        op: AttrOp,
        data: &[u8],
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        match op {
            AttrOp::Get => {
                ensure_empty(data)?;
                let fmt = self.current(device, capabilities, class_id::CONTROLLER, 1)?;
                match fmt {
                    DataType::Int => {
                        write_value(output, &device.int_inputs()?.setpoint.to_le_bytes())
                    }
                    DataType::Real => encode_f32(device.real_inputs()?.setpoint, output),
                }
            }
            AttrOp::Set => {
                let fmt = self.current(device, capabilities, class_id::CONTROLLER, 1)?;
                match fmt {
                    DataType::Int => {
                        let sp = decode_i16(data)?;
                        ensure_output_writable(device)?;
                        device.apply_int_outputs(IntOutputCommand::Setpoint(sp))?;
                        Ok(0)
                    }
                    DataType::Real => {
                        let sp = decode_f32(data)?;
                        ensure_output_writable(device)?;
                        device.apply_real_outputs(RealOutputCommand::Setpoint(sp))?;
                        Ok(0)
                    }
                }
            }
        }
    }

    const fn slot_index(class: u16, instance: u16) -> Option<usize> {
        match (class, instance) {
            (class_id::SENSOR, sensor_instance::MASSFLOW) => Some(0),
            (class_id::SENSOR, sensor_instance::PRESSURE) => Some(1),
            (class_id::SENSOR, sensor_instance::TEMPERATURE) => Some(2),
            (class_id::ACTUATOR, 1) => Some(3),
            (class_id::CONTROLLER, 1) => Some(4),
            _ => None,
        }
    }

    const fn slot_active(
        class: u16,
        instance: u16,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
    ) -> bool {
        match (class, instance) {
            (class_id::SENSOR, inst) => inst >= 1 && inst <= profile.sensors(),
            (class_id::ACTUATOR, 1) => capabilities.supports_actuator(),
            (class_id::CONTROLLER, 1) => true,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::standard_binding;
    use crate::{
        ExceptionStatus, IntInputs, IntUpstream, RealInputs, RealUpstream,
        SensorCalibrationCommand, SensorCalibrationValue,
    };
    use devicenet_core::{IoAssemblyPair, IoMapping};

    struct MockDevice {
        int_status: ExceptionStatus,
        real_status: ExceptionStatus,
        supervisor: SupervisorState,
        nv_supported: bool,
        nv_formats: [u8; 5],
        fail_nv_write: bool,
        nv_reads: core::cell::Cell<usize>,
        last_calibration: Option<SensorCalibrationCommand>,
    }

    impl MockDevice {
        fn ram_only() -> Self {
            Self {
                int_status: ExceptionStatus::from_bits(0x11),
                real_status: ExceptionStatus::from_bits(0x22),
                supervisor: SupervisorState::Idle,
                nv_supported: false,
                nv_formats: [DataType::Int.as_u8(); 5],
                fail_nv_write: false,
                nv_reads: core::cell::Cell::new(0),
                last_calibration: None,
            }
        }

        fn with_nv() -> Self {
            Self {
                nv_supported: true,
                ..Self::ram_only()
            }
        }

        fn nv_slot(class: u16, inst: u16) -> Option<usize> {
            NumericState::slot_index(class, inst)
        }
    }

    impl SemiconductorDevice for MockDevice {
        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            Ok(IntInputs {
                status: self.int_status,
                flow: 1234,
                setpoint: 567,
                valve: 890,
                override_mode: ValveOverride::Normal,
                upstream: Some(IntUpstream {
                    pressure: 200,
                    temperature: 300,
                }),
            })
        }

        fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
            Ok(())
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            Ok(RealInputs {
                status: self.real_status,
                flow: 12.5,
                setpoint: 5.5,
                valve: 42.0,
                override_mode: ValveOverride::Normal,
                upstream: Some(RealUpstream {
                    pressure: 101.3,
                    temperature: 25.0,
                }),
            })
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            Ok(self.supervisor)
        }

        fn calibrate_sensor(&mut self, command: SensorCalibrationCommand) -> Result<(), CipError> {
            self.last_calibration = Some(command);
            Ok(())
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            if path.attribute == Some(3) {
                self.nv_reads.set(self.nv_reads.get() + 1);
                if !self.nv_supported {
                    return Err(CipError::AttributeNotSupported);
                }
                if let Some(idx) = Self::nv_slot(path.class, path.instance) {
                    return Ok(StandardValue::Usint(self.nv_formats[idx]));
                }
            }
            Err(CipError::AttributeNotSupported)
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            if path.attribute == Some(3) {
                if !self.nv_supported {
                    return Err(CipError::ResourceUnavailable);
                }
                if self.fail_nv_write {
                    return Err(CipError::StoreOperationFailure);
                }
                if let (Some(idx), StandardValue::Usint(v)) =
                    (Self::nv_slot(path.class, path.instance), value)
                {
                    self.nv_formats[idx] = v;
                    return Ok(());
                }
            }
            Err(CipError::AttributeNotSupported)
        }
    }

    #[test]
    fn data_type_conversions_round_trip() {
        assert_eq!(DataType::try_from(0xC3), Ok(DataType::Int));
        assert_eq!(DataType::try_from(0xCA), Ok(DataType::Real));
        assert_eq!(
            DataType::try_from(0x00),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(u8::from(DataType::Int), 0xC3);
        assert_eq!(u8::from(DataType::Real), 0xCA);
    }

    #[test]
    fn numeric_state_ram_fallback_and_power_cycle_vs_restore_defaults() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut dev = MockDevice::ram_only();
        let mut num = NumericState::new();

        assert_eq!(num.current(&dev, caps, 0x31, 1).unwrap(), DataType::Int);
        assert_eq!(num.current(&dev, caps, 0x33, 1).unwrap(), DataType::Int);

        num.set_data_type(&mut dev, caps, 0x31, 1, DataType::Real)
            .unwrap();
        assert_eq!(num.current(&dev, caps, 0x31, 1).unwrap(), DataType::Real);

        num.try_reset(&mut dev, caps, ProfileKind::Emfc, ResetKind::PowerCycle)
            .unwrap();
        assert_eq!(num.current(&dev, caps, 0x31, 1).unwrap(), DataType::Real);

        num.try_reset(
            &mut dev,
            caps,
            ProfileKind::Emfc,
            ResetKind::RestoreDefaults,
        )
        .unwrap();
        assert_eq!(num.current(&dev, caps, 0x31, 1).unwrap(), DataType::Int);
    }

    #[test]
    fn numeric_state_nv_persistence_and_store_error_propagation() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut dev = MockDevice::with_nv();
        dev.nv_formats[0] = DataType::Real.as_u8();
        let mut num = NumericState::new();

        assert_eq!(num.current(&dev, caps, 0x31, 1).unwrap(), DataType::Real);

        dev.fail_nv_write = true;
        assert_eq!(
            num.set_data_type(&mut dev, caps, 0x31, 1, DataType::Int)
                .unwrap_err(),
            CipError::StoreOperationFailure
        );
        assert_eq!(num.current(&dev, caps, 0x31, 1).unwrap(), DataType::Real);

        dev.fail_nv_write = false;
        num.try_reset(
            &mut dev,
            caps,
            ProfileKind::Emfc,
            ResetKind::RestoreDefaults,
        )
        .unwrap();
        assert_eq!(dev.nv_formats[0], DataType::Int.as_u8());
        assert_eq!(num.current(&dev, caps, 0x31, 1).unwrap(), DataType::Int);
    }

    #[test]
    fn untyped_io_does_not_overwrite_formats_or_lock_int_real() {
        let caps = DeviceCapabilities::emfc().with_real();
        let dev = MockDevice::ram_only();
        let mut num = NumericState::new();

        assert_eq!(num.current(&dev, caps, 0x31, 1), Ok(DataType::Int));
        let untyped = AssemblyBinding {
            format: None,
            mapping: IoMapping::EMPTY,
        };
        num.on_io_open(untyped).unwrap();
        assert!(num.has_io(), "untyped I/O marks has_io");
        assert_eq!(num.active_io_format(), None);
        assert_eq!(num.current(&dev, caps, 0x31, 1), Ok(DataType::Int));

        let int_bind = standard_binding(
            IoAssemblyPair::new(Some(2), Some(7)),
            caps,
            ProfileKind::Emfc,
        )
        .unwrap();
        let real_bind = standard_binding(
            IoAssemblyPair::new(Some(14), Some(19)),
            caps,
            ProfileKind::Emfc,
        )
        .unwrap();

        num.on_io_open(int_bind).unwrap();
        assert_eq!(num.active_io_format(), Some(DataType::Int));
        assert_eq!(
            num.validate_io_open(real_bind),
            Err(CipError::ObjectStateConflict)
        );

        // Closing the INT connection releases the INT/REAL lock even while untyped I/O stays open.
        num.on_io_close(Some(DataType::Int));
        assert!(num.has_io(), "untyped I/O is still open");
        assert_eq!(num.active_io_format(), None);
        assert_eq!(num.validate_io_open(real_bind), Ok(()));

        num.on_io_close(None);
        assert!(!num.has_io(), "all connections closed");
    }

    #[test]
    fn exception_status_follows_coherent_active_representation() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut dev = MockDevice::ram_only();
        let mut num = NumericState::new();
        let mut out = [0u8; 8];

        num.set_data_type(&mut dev, caps, 0x31, 1, DataType::Real)
            .unwrap();
        assert_eq!(
            num.active_representation(&dev, caps, ProfileKind::Emfc)
                .unwrap(),
            DataType::Int
        );
        let len = num
            .dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::get_attribute(0x30, 1, 12),
                &mut out,
            )
            .unwrap();
        assert_eq!(len, 1);
        assert_eq!(out[0], dev.int_status.bits());

        for (class, inst) in [(0x31, 2), (0x31, 3), (0x32, 1), (0x33, 1)] {
            num.set_data_type(&mut dev, caps, class, inst, DataType::Real)
                .unwrap();
        }
        assert_eq!(
            num.active_representation(&dev, caps, ProfileKind::Emfc)
                .unwrap(),
            DataType::Real
        );
        let len = num
            .dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::get_attribute(0x30, 1, 12),
                &mut out,
            )
            .unwrap();
        assert_eq!(len, 1);
        assert_eq!(out[0], dev.real_status.bits());

        let binding = standard_binding(
            IoAssemblyPair::new(Some(2), Some(7)),
            caps,
            ProfileKind::Emfc,
        )
        .unwrap();
        num.on_io_open(binding).unwrap();
        assert_eq!(
            num.active_representation(&dev, caps, ProfileKind::Emfc)
                .unwrap(),
            DataType::Int
        );
        let len = num
            .dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::get_attribute(0x30, 1, 12),
                &mut out,
            )
            .unwrap();
        assert_eq!(out[0], dev.int_status.bits());
        assert_eq!(len, 1);
    }

    #[test]
    fn io_open_synchronizes_and_retains_device_wide_data_type() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut dev = MockDevice::ram_only();
        let mut num = NumericState::new();
        let mut out = [0u8; 8];

        assert_eq!(num.current(&dev, caps, 0x31, 1).unwrap(), DataType::Int);
        assert_eq!(
            num.active_representation(&dev, caps, ProfileKind::Emfc)
                .unwrap(),
            DataType::Int
        );

        let real_binding = standard_binding(
            IoAssemblyPair::new(Some(18), Some(20)),
            caps,
            ProfileKind::Emfc,
        )
        .unwrap();
        num.on_io_open(real_binding).unwrap();
        NumericState::sync_nv(&mut dev, caps, ProfileKind::Emfc, DataType::Real).unwrap();

        for (class, inst) in [(0x31, 1), (0x31, 2), (0x31, 3), (0x32, 1), (0x33, 1)] {
            assert_eq!(
                num.current(&dev, caps, class, inst).unwrap(),
                DataType::Real
            );
            let len = num
                .dispatch_s_series(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::get_attribute(class, inst, 3),
                    &mut out,
                )
                .unwrap();
            assert_eq!(&out[..len], &[DataType::Real.as_u8()]);
        }

        num.on_io_close(Some(DataType::Real));
        assert!(!num.has_io(), "lock released after last close");
        assert_eq!(num.current(&dev, caps, 0x31, 1).unwrap(), DataType::Real);
        assert_eq!(
            num.active_representation(&dev, caps, ProfileKind::Emfc)
                .unwrap(),
            DataType::Real
        );

        let int_binding = standard_binding(
            IoAssemblyPair::new(Some(2), Some(7)),
            caps,
            ProfileKind::Emfc,
        )
        .unwrap();
        num.on_io_open(int_binding).unwrap();
        assert_eq!(num.current(&dev, caps, 0x31, 1).unwrap(), DataType::Int);
        assert_eq!(num.current(&dev, caps, 0x32, 1).unwrap(), DataType::Int);
        assert_eq!(num.current(&dev, caps, 0x33, 1).unwrap(), DataType::Int);
    }

    #[test]
    fn malformed_get_or_override_rejected_before_nv_probe() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut dev = MockDevice::with_nv();
        let mut num = NumericState::new();
        let mut out = [0u8; 8];

        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::new(0x0E, ObjectPath::attribute(0x32, 1, 5), &[0]),
                &mut out,
            ),
            Err(CipError::TooMuchData)
        );
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x32, 1, 5, &[9]),
                &mut out,
            ),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::new(0x0E, ObjectPath::attribute(0x33, 1, 6), &[0]),
                &mut out,
            ),
            Err(CipError::TooMuchData)
        );
        assert_eq!(
            dev.nv_reads.get(),
            0,
            "malformed requests must not probe NV storage"
        );
    }

    #[test]
    fn controller_process_variable_respects_data_type_and_profile() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut dev = MockDevice::ram_only();
        let mut num = NumericState::new();
        let mut out = [0u8; 8];

        let pv_len = num
            .dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::get_attribute(0x33, 1, 7),
                &mut out,
            )
            .unwrap();
        assert_eq!(pv_len, 2);
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 1234);
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x33, 1, 7, &[0, 0]),
                &mut out,
            ),
            Err(CipError::AttributeNotSettable)
        );
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Mfc,
                Request::get_attribute(0x33, 1, 7),
                &mut out,
            ),
            Err(CipError::AttributeNotSupported)
        );

        num.set_data_type(&mut dev, caps, 0x33, 1, DataType::Real)
            .unwrap();
        let pv_len = num
            .dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::get_attribute(0x33, 1, 7),
                &mut out,
            )
            .unwrap();
        assert_eq!(pv_len, 4);
        assert_eq!(
            f32::from_le_bytes(out[..4].try_into().unwrap()).to_bits(),
            12.5f32.to_bits()
        );
    }

    #[test]
    fn sensor_zero_and_gain_adjust_validate_payloads_and_data_type() {
        let caps = DeviceCapabilities::emfc().with_real();
        let call = |num: &mut NumericState, dev: &mut MockDevice, service: u8, data: &[u8]| {
            let mut out = [0u8; 8];
            num.dispatch_s_series(
                dev,
                caps,
                ProfileKind::Emfc,
                Request::service(service, 0x31, 1, data),
                &mut out,
            )
        };

        let mut dev = MockDevice::ram_only();
        let mut num = NumericState::new();

        assert_eq!(call(&mut num, &mut dev, 0x4B, &[]), Ok(0));
        assert_eq!(
            dev.last_calibration,
            Some(SensorCalibrationCommand::ZeroAdjust {
                instance: 1,
                target: None,
            })
        );
        assert_eq!(
            call(&mut num, &mut dev, 0x4B, &[0; 5]),
            Err(CipError::TooMuchData)
        );
        assert_eq!(
            call(&mut num, &mut dev, 0x4C, &[]),
            Err(CipError::NotEnoughData)
        );
        assert_eq!(
            call(&mut num, &mut dev, 0x4C, &1000i16.to_le_bytes()),
            Ok(0)
        );
        assert_eq!(
            dev.last_calibration,
            Some(SensorCalibrationCommand::GainAdjust {
                instance: 1,
                target: SensorCalibrationValue::Int(1000),
            })
        );

        num.set_data_type(&mut dev, caps, 0x31, 1, DataType::Real)
            .unwrap();
        assert_eq!(
            call(&mut num, &mut dev, 0x4C, &[0, 0]),
            Err(CipError::NotEnoughData)
        );
        assert_eq!(
            call(&mut num, &mut dev, 0x4C, &f32::NAN.to_le_bytes()),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            call(&mut num, &mut dev, 0x4C, &100.0f32.to_le_bytes()),
            Ok(0)
        );
        assert_eq!(
            dev.last_calibration,
            Some(SensorCalibrationCommand::GainAdjust {
                instance: 1,
                target: SensorCalibrationValue::Real(100.0),
            })
        );
    }

    #[test]
    fn actuator_override_and_value_return_object_state_conflict_outside_idle_executing() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut dev = MockDevice::ram_only();
        let mut num = NumericState::new();
        let mut out = [0u8; 8];

        for state in [
            SupervisorState::Abort,
            SupervisorState::SelfTesting,
            SupervisorState::SelfTestException,
            SupervisorState::CriticalFault,
        ] {
            dev.supervisor = state;
            assert_eq!(
                num.dispatch_s_series(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::set_attribute(0x32, 1, 5, &[ValveOverride::Closed.as_u8()]),
                    &mut out,
                ),
                Err(CipError::ObjectStateConflict),
                "0x32/1/5 in {state:?} must return 0x0C"
            );
            assert_eq!(
                num.dispatch_s_series(
                    &mut dev,
                    caps,
                    ProfileKind::Emfc,
                    Request::set_attribute(0x32, 1, 6, &100i16.to_le_bytes()),
                    &mut out,
                ),
                Err(CipError::ObjectStateConflict),
                "0x32/1/6 INT in {state:?} must return 0x0C"
            );
        }

        dev.supervisor = SupervisorState::Idle;
        num.set_data_type(&mut dev, caps, 0x32, 1, DataType::Real)
            .unwrap();
        dev.supervisor = SupervisorState::Abort;
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x32, 1, 6, &1.5f32.to_le_bytes()),
                &mut out,
            ),
            Err(CipError::ObjectStateConflict)
        );
        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                Request::set_attribute(0x33, 1, 6, &100i16.to_le_bytes()),
                &mut out,
            ),
            Err(CipError::DeviceStateConflict)
        );
    }

    #[test]
    fn reload_after_power_cycle_clears_stale_real_on_nv_error_or_invalid_byte() {
        struct CorruptNvDevice {
            responses: [Result<StandardValue, CipError>; 5],
        }

        impl SemiconductorDevice for CorruptNvDevice {
            fn int_inputs(&self) -> Result<IntInputs, CipError> {
                Ok(IntInputs::default())
            }

            fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
                Ok(())
            }

            fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
                if path.attribute == Some(attr::sensor::DATA_TYPE)
                    && let Some(idx) = NumericState::slot_index(path.class, path.instance)
                {
                    return self.responses[idx].clone();
                }
                Err(CipError::AttributeNotSupported)
            }

            fn write_standard(
                &mut self,
                path: ObjectPath,
                _value: StandardValue,
            ) -> Result<(), CipError> {
                if path.attribute == Some(attr::sensor::DATA_TYPE) {
                    return Ok(());
                }
                Err(CipError::AttributeNotSupported)
            }
        }

        let caps = DeviceCapabilities::emfc().with_real();
        let mut dev = CorruptNvDevice {
            responses: [
                Ok(StandardValue::Usint(DataType::Real.as_u8())),
                Ok(StandardValue::Usint(DataType::Real.as_u8())),
                Ok(StandardValue::Usint(DataType::Real.as_u8())),
                Ok(StandardValue::Usint(DataType::Real.as_u8())),
                Ok(StandardValue::Usint(DataType::Real.as_u8())),
            ],
        };
        let mut num = NumericState::new();
        for (class, inst) in NumericState::ALL_SLOTS {
            assert_eq!(num.current(&dev, caps, class, inst), Ok(DataType::Real));
        }

        // Simulate NV corruption / hard read failures across active slots on PowerCycle:
        // slot 0: invalid USINT byte (0xFF)
        // slot 1: wrong StandardValue variant
        // slot 2: hard NV error (StoreOperationFailure)
        // slot 3: valid REAL (must remain REAL)
        // slot 4: valid INT (must update to INT)
        dev.responses = [
            Ok(StandardValue::Usint(0xFF)),
            Ok(StandardValue::Uint(DataType::Real.as_u8().into())),
            Err(CipError::StoreOperationFailure),
            Ok(StandardValue::Usint(DataType::Real.as_u8())),
            Ok(StandardValue::Usint(DataType::Int.as_u8())),
        ];
        num.try_reset(&mut dev, caps, ProfileKind::Emfc, ResetKind::PowerCycle)
            .unwrap();

        // Replace responses with valid INT for slot 0..=2 reads? No, slot 0..=2 were reset
        // to Some(DataType::Int) in RAM, so `current` returns cached Int without reading NV again.
        assert_eq!(num.current(&dev, caps, 0x31, 1), Ok(DataType::Int));
        assert_eq!(num.current(&dev, caps, 0x31, 2), Ok(DataType::Int));
        assert_eq!(num.current(&dev, caps, 0x31, 3), Ok(DataType::Int));
        assert_eq!(num.current(&dev, caps, 0x32, 1), Ok(DataType::Real));
        assert_eq!(num.current(&dev, caps, 0x33, 1), Ok(DataType::Int));
    }

    #[test]
    fn sync_nv_and_try_reset_propagate_hard_nv_errors_and_tolerate_optional_absence() {
        struct SelectiveNvDevice {
            errors: [Result<(), CipError>; 5],
        }

        impl SemiconductorDevice for SelectiveNvDevice {
            fn int_inputs(&self) -> Result<IntInputs, CipError> {
                Ok(IntInputs::default())
            }

            fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
                Ok(())
            }

            fn write_standard(
                &mut self,
                path: ObjectPath,
                _value: StandardValue,
            ) -> Result<(), CipError> {
                if path.attribute == Some(attr::sensor::DATA_TYPE)
                    && let Some(idx) = NumericState::slot_index(path.class, path.instance)
                {
                    return self.errors[idx];
                }
                Err(CipError::AttributeNotSupported)
            }
        }

        let caps = DeviceCapabilities::emfc().with_real();
        let mut optional_absent = SelectiveNvDevice {
            errors: [
                Ok(()),
                Err(CipError::AttributeNotSupported),
                Err(CipError::AttributeNotSettable),
                Err(CipError::ObjectDoesNotExist),
                Err(CipError::ResourceUnavailable),
            ],
        };
        assert_eq!(
            NumericState::sync_nv(
                &mut optional_absent,
                caps,
                ProfileKind::Emfc,
                DataType::Real
            ),
            Ok(())
        );

        let mut dev = MockDevice::with_nv();
        dev.fail_nv_write = true;
        let mut num = NumericState::new();
        assert_eq!(
            NumericState::sync_nv(&mut dev, caps, ProfileKind::Emfc, DataType::Real),
            Err(CipError::StoreOperationFailure)
        );
        assert_eq!(
            num.try_reset(
                &mut dev,
                caps,
                ProfileKind::Emfc,
                ResetKind::RestoreDefaults,
            ),
            Err(CipError::StoreOperationFailure)
        );
    }

    #[test]
    fn real_scalar_codec_canonicalizes_negative_zero() {
        let mut out = [0xAA; 4];
        assert_eq!(encode_f32(-0.0f32, &mut out), Ok(4));
        assert_eq!(out, 0.0f32.to_le_bytes());

        let decoded = decode_f32(&(-0.0f32).to_le_bytes()).unwrap();
        assert_eq!(decoded.to_bits(), 0.0f32.to_bits());
    }
}
