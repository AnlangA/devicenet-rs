//! Numeric representation (`INT` vs `REAL`) scalar codecs, `Data_Type` caching, and I/O mutual exclusion.
//!
//! Manages per-instance S-series `Data_Type` (`0x31..=0x33` Attribute `3`) values via
//! [`NumericState`], enforces `INT`/`REAL` active I/O mutual exclusion, and provides
//! little-endian `INT`/`REAL` scalar codecs.

use core::fmt;
use core::num::NonZeroU8;

#[cfg(test)]
use devicenet_core::Request;
use devicenet_core::objects::write_value;
use devicenet_core::{CipError, ObjectPath, ResetKind};

use crate::assembly::AssemblyBinding;
use crate::protocol::{attr, class_id, limits, sensor_instance};
use crate::standard::{
    ProfileKind, StandardValue, SupervisorState, decode_array, decode_usint, ensure_supervisor_idle,
};
use crate::{DeviceCapabilities, SemiconductorDevice};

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
/// active consumed output assembly tracking, and active I/O format mutual exclusion across
/// INT and REAL representations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct NumericState {
    /// Cached per-instance `DataType`:
    /// `[0]=(0x31,1), [1]=(0x31,2), [2]=(0x31,3), [3]=(0x32,1), [4]=(0x33,1)`.
    formats: [Option<DataType>; 5],
    /// Active standard-assembly numeric format and open-connection reference count.
    standard_io: Option<(DataType, NonZeroU8)>,
    /// Open pure-vendor or untyped I/O connection count (does not lock `INT`/`REAL`).
    untyped_io: u8,
    /// Active consumed output assembly `(instance, refcount)` slots (`0` = free).
    active_outputs: [(u16, u8); 8],
    /// Last successful transition for applications without a state reader.
    pub(crate) supervisor: SupervisorState,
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
            active_outputs: [(0, 0); 8],
            supervisor: SupervisorState::Idle,
        }
    }

    #[must_use]
    pub(crate) fn is_output_active(&self, instance: u16) -> bool {
        instance != 0
            && self
                .active_outputs
                .iter()
                .any(|&(inst, count)| inst == instance && count > 0)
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
        let fmt = Self::load_format(device, class, instance)?.unwrap_or_default();
        *slot = Some(fmt);
        Ok(fmt)
    }

    fn load_format<D: SemiconductorDevice + ?Sized>(
        device: &D,
        class: u16,
        instance: u16,
    ) -> Result<Option<DataType>, CipError> {
        let path = ObjectPath::attribute(class, instance, attr::sensor::DATA_TYPE);
        match device.read_standard(path) {
            Ok(StandardValue::Usint(raw)) => DataType::try_from(raw).map(Some),
            Ok(_) => Err(CipError::InvalidAttributeValue),
            Err(CipError::AttributeNotSupported) => Ok(None),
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
        ensure_supervisor_idle(device, self.supervisor)?;
        // Vol. 1 Table 5A-36.2: Data_Type is nonvolatile. Only a value
        // confirmed by the backend can suppress a write. The cached INT
        // fallback alone does not establish that an NV slot has been saved.
        if Self::load_format(device, class, instance)? != Some(fmt) {
            Self::persist_format(device, class, instance, fmt)?;
        }
        let slot = self
            .formats
            .get_mut(idx)
            .ok_or(CipError::ObjectDoesNotExist)?;
        *slot = Some(fmt);
        Ok(())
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
        let mut format = DataType::Real;
        // Probe every active slot, including those after the first INT,
        // so a later backend error still reaches the caller.
        for (class, instance) in Self::ALL_SLOTS {
            if Self::slot_active(class, instance, capabilities, profile)
                && self.current(device, capabilities, class, instance)? == DataType::Int
            {
                format = DataType::Int;
            }
        }
        Ok(format)
    }

    /// Computes a candidate in RAM. Commit it only after persistence succeeds.
    /// A missing lock and a live lock have distinct representations, so a
    /// standard format can never be paired with zero active connections.
    pub(crate) fn with_io_open(mut self, binding: AssemblyBinding) -> Result<Self, CipError> {
        if let Some(requested) = binding.format {
            let next = match self.standard_io {
                Some((active, _)) if active != requested => {
                    return Err(CipError::ObjectStateConflict);
                }
                Some((_, count)) => count.checked_add(1).ok_or(CipError::ResourceUnavailable)?,
                None => NonZeroU8::MIN,
            };
            self.standard_io = Some((requested, next));
            self.formats.fill(Some(requested));
        } else {
            self.untyped_io = self
                .untyped_io
                .checked_add(1)
                .ok_or(CipError::ResourceUnavailable)?;
        }
        if let Some(consumed) = binding.mapping.consumed {
            let id = consumed.instance();
            if id == 0 {
                return Err(CipError::InvalidAttributeValue);
            }
            let mut free = None;
            let mut updated = false;
            for slot in &mut self.active_outputs {
                if slot.0 == id && slot.1 > 0 {
                    slot.1 = slot.1.checked_add(1).ok_or(CipError::ResourceUnavailable)?;
                    updated = true;
                    break;
                }
                if slot.0 == 0 && free.is_none() {
                    free = Some(slot);
                }
            }
            if !updated {
                *free.ok_or(CipError::ResourceUnavailable)? = (id, 1);
            }
        }
        Ok(self)
    }

    // AttributeNotSupported identifies an unimplemented optional hook.
    // ResourceUnavailable, access errors and storage failures must propagate.
    fn persist_format<D: SemiconductorDevice + ?Sized>(
        device: &mut D,
        class: u16,
        instance: u16,
        format: DataType,
    ) -> Result<bool, CipError> {
        let path = ObjectPath::attribute(class, instance, attr::sensor::DATA_TYPE);
        match device.write_standard(path, StandardValue::Usint(format.as_u8())) {
            Ok(()) => Ok(true),
            Err(CipError::AttributeNotSupported) => Ok(false),
            Err(err) => Err(err),
        }
    }

    pub(crate) fn sync_nv<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
        target: DataType,
    ) -> Result<(), CipError> {
        // Collect every rollback value before writing. Never use a cached
        // format to mask an unreadable NV slot. Skip unchanged slots and
        // leave them out of compensation if a later write fails.
        let mut prior = self.formats;
        for (slot, (class, instance)) in prior.iter_mut().zip(Self::ALL_SLOTS) {
            if !Self::slot_active(class, instance, capabilities, profile) {
                *slot = None;
                continue;
            }
            let stored = Self::load_format(device, class, instance)?;
            *slot = (stored != Some(target)).then_some(stored.or(*slot).unwrap_or_default());
        }

        for (idx, (slot, (class, instance))) in prior.iter_mut().zip(Self::ALL_SLOTS).enumerate() {
            if slot.is_none() {
                continue;
            }
            match Self::persist_format(device, class, instance, target) {
                Ok(true) => {}
                Ok(false) => *slot = None,
                Err(err) => {
                    self.rollback_nv_writes(device, &prior, idx);
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    fn rollback_nv_writes<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        prior: &[Option<DataType>],
        failed_index: usize,
    ) {
        let slots = self.formats.iter_mut().zip(prior).zip(Self::ALL_SLOTS);
        for ((cache, old), (class, instance)) in slots.take(failed_index) {
            if let Some(fmt) = *old {
                // Invalidate the cache when the backend could not restore the old value.
                *cache =
                    (Self::persist_format(device, class, instance, fmt) == Ok(true)).then_some(fmt);
            }
        }
    }

    /// Returns true only when a matching live binding has been released.
    pub(crate) fn on_io_close(&mut self, binding: AssemblyBinding) -> bool {
        let next_standard = match binding.format {
            Some(fmt) => {
                let Some((active, count)) = self.standard_io.filter(|(active, _)| *active == fmt)
                else {
                    return false;
                };
                Some(NonZeroU8::new(count.get() - 1).map(|remaining| (active, remaining)))
            }
            None if self.untyped_io != 0 => None,
            None => return false,
        };
        let mut target = None;
        if let Some(consumed) = binding.mapping.consumed {
            let id = consumed.instance();
            target = self
                .active_outputs
                .iter_mut()
                .find(|slot| id != 0 && slot.0 == id && slot.1 > 0);
            if target.is_none() {
                return false;
            }
        }
        match next_standard {
            Some(next) => self.standard_io = next,
            None => self.untyped_io -= 1,
        }
        if let Some(slot) = target {
            slot.1 -= 1;
            if slot.1 == 0 {
                slot.0 = 0;
            }
        }
        true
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
        self.active_outputs = [(0, 0); 8];
        self.supervisor = SupervisorState::Idle;
        device.reset_application(kind);
        match kind {
            ResetKind::PowerCycle => self.reload_after_power_cycle(device, capabilities, profile),
            ResetKind::RestoreDefaults => {
                // The application reset may have erased the backing store.
                // Re-probe it after errors instead of reporting false defaults.
                self.formats.fill(None);
                self.sync_nv(device, capabilities, profile, DataType::Int)?;
                self.formats.fill(Some(DataType::Int));
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn reload_after_power_cycle<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
    ) -> Result<(), CipError> {
        let mut result = Ok(());
        for (slot, (class, instance)) in self.formats.iter_mut().zip(Self::ALL_SLOTS) {
            if !Self::slot_active(class, instance, capabilities, profile) {
                continue;
            }
            if !capabilities.supports_real() {
                *slot = Some(DataType::Int);
                continue;
            }
            *slot = match Self::load_format(device, class, instance) {
                Ok(Some(fmt)) => Some(fmt),
                Ok(None) => *slot,
                Err(error) => {
                    // Refresh the remaining slots and retry failed reads on
                    // demand, retaining the first error for the caller.
                    result = result.and(Err(error));
                    None
                }
            };
        }
        result
    }

    #[cfg(test)]
    fn dispatch_s_series<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        crate::standard::dispatch_for_test(device, self, capabilities, profile, request, output)
    }

    pub(crate) fn read_exception_status<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        capabilities: DeviceCapabilities,
        profile: ProfileKind,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let status = match self.active_representation(device, capabilities, profile)? {
            DataType::Int => device.int_inputs()?.status,
            DataType::Real => device.real_inputs()?.status,
        };
        let summary = crate::standard::exception_status(device, capabilities, profile, status)?;
        write_value(output, &[summary.bits()])
    }

    pub(crate) fn read_data_type<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &D,
        capabilities: DeviceCapabilities,
        path: ObjectPath,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let fmt = self.current(device, capabilities, path.class, path.instance)?;
        write_value(output, &[fmt.as_u8()])
    }

    pub(crate) fn write_data_type<D: SemiconductorDevice + ?Sized>(
        &mut self,
        device: &mut D,
        capabilities: DeviceCapabilities,
        path: ObjectPath,
        data: &[u8],
    ) -> Result<usize, CipError> {
        let fmt = DataType::try_from(decode_usint(data)?)?;
        self.set_data_type(device, capabilities, path.class, path.instance, fmt)?;
        Ok(0)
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
        ExceptionStatus, IntInputs, IntOutputCommand, IntUpstream, RealInputs, RealUpstream,
        SensorCalibrationCommand, SensorCalibrationValue, ValveOverride,
    };
    use devicenet_core::{IoAssemblyPair, IoMapping};

    struct MockDevice {
        int_status: ExceptionStatus,
        real_status: ExceptionStatus,
        supervisor: SupervisorState,
        nv_supported: bool,
        nv_formats: [u8; 5],
        read_error: Option<CipError>,
        write_error: Option<CipError>,
        nv_writes: usize,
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
                read_error: None,
                write_error: None,
                nv_writes: 0,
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
            // Even a permissive backend cannot expose a profile-prohibited attribute.
            if path == ObjectPath::attribute(0x33, 1, 7) {
                return Ok(StandardValue::Uint(42));
            }
            if path.attribute == Some(3) {
                self.nv_reads.set(self.nv_reads.get() + 1);
                if let Some(error) = self.read_error {
                    return Err(error);
                }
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
                    return Err(CipError::AttributeNotSupported);
                }
                self.nv_writes += 1;
                if let Some(error) = self.write_error {
                    return Err(error);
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

        dev.write_error = Some(CipError::StoreOperationFailure);
        assert_eq!(
            num.set_data_type(&mut dev, caps, 0x31, 1, DataType::Int)
                .unwrap_err(),
            CipError::StoreOperationFailure
        );
        assert_eq!(num.current(&dev, caps, 0x31, 1).unwrap(), DataType::Real);

        dev.write_error = None;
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
    fn unavailable_data_type_storage_propagates_and_never_commits_ram_or_nv() {
        let caps = DeviceCapabilities::mfc();
        let mut dev = MockDevice::with_nv();
        let mut num = NumericState::new();
        let err = CipError::ResourceUnavailable;
        dev.read_error = Some(err);
        assert_eq!(num.current(&dev, caps, 0x31, 1), Err(err));
        dev.read_error = None;
        assert_eq!(num.current(&dev, caps, 0x31, 1), Ok(DataType::Int));

        // Recheck the backing store even if a previous GET populated the cache.
        dev.read_error = Some(err);
        assert_eq!(
            num.set_data_type(&mut dev, caps, 0x31, 1, DataType::Real),
            Err(err)
        );
        assert_eq!(
            num.sync_nv(&mut dev, caps, ProfileKind::Mfc, DataType::Real),
            Err(err)
        );
        assert_eq!(dev.nv_writes, 0);
        dev.read_error = None;
        dev.write_error = Some(err);
        assert_eq!(
            num.set_data_type(&mut dev, caps, 0x31, 1, DataType::Real),
            Err(err)
        );
        assert_eq!(dev.nv_writes, 1);
        assert_eq!(num.current(&dev, caps, 0x31, 1), Ok(DataType::Int));
        assert_eq!(dev.nv_formats, [DataType::Int.as_u8(); 5]);
        assert_eq!(
            NumericState::new().current(&dev, caps, 0x31, 1),
            Ok(DataType::Int)
        );

        dev.nv_formats[0] = DataType::Real.as_u8();
        assert_eq!(
            num.try_reset(&mut dev, caps, ProfileKind::Mfc, ResetKind::RestoreDefaults),
            Err(err)
        );
        assert_eq!(num.current(&dev, caps, 0x31, 1), Ok(DataType::Real));
    }

    #[test]
    fn only_confirmed_nv_values_suppress_writes_including_during_reset() {
        let caps = DeviceCapabilities::emfc();
        let mut dev = MockDevice::with_nv();
        let mut num = NumericState::new();
        dev.read_error = Some(CipError::AttributeNotSupported);
        assert_eq!(num.current(&dev, caps, 0x31, 1), Ok(DataType::Int));
        num.set_data_type(&mut dev, caps, 0x31, 1, DataType::Int)
            .unwrap();
        assert_eq!(dev.nv_writes, 1);
        dev.read_error = None;
        num.set_data_type(&mut dev, caps, 0x31, 1, DataType::Int)
            .unwrap();
        assert_eq!(dev.nv_writes, 1);
        dev.nv_formats[3] = DataType::Real.as_u8();
        num.sync_nv(&mut dev, caps, ProfileKind::Emfc, DataType::Int)
            .unwrap();
        assert_eq!(dev.nv_writes, 2);
        assert_eq!(dev.nv_formats, [DataType::Int.as_u8(); 5]);
        num.try_reset(
            &mut dev,
            caps,
            ProfileKind::Emfc,
            ResetKind::RestoreDefaults,
        )
        .unwrap();
        assert_eq!(dev.nv_writes, 2);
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
        num = num.with_io_open(untyped).unwrap();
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

        num = num.with_io_open(int_bind).unwrap();
        assert_eq!(num.active_io_format(), Some(DataType::Int));
        assert_eq!(
            num.with_io_open(real_bind).map(|_| ()),
            Err(CipError::ObjectStateConflict)
        );

        // Closing the INT connection releases the INT/REAL lock even while untyped I/O stays open.
        num.on_io_close(int_bind);
        assert!(num.has_io(), "untyped I/O is still open");
        assert_eq!(num.active_io_format(), None);
        assert_eq!(num.with_io_open(real_bind).map(|_| ()), Ok(()));

        num.on_io_close(untyped);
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
        num = num.with_io_open(binding).unwrap();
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
        num = num.with_io_open(real_binding).unwrap();
        num.sync_nv(&mut dev, caps, ProfileKind::Emfc, DataType::Real)
            .unwrap();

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

        num.on_io_close(real_binding);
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
        num = num.with_io_open(int_binding).unwrap();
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

        assert_eq!(
            num.dispatch_s_series(
                &mut dev,
                caps,
                ProfileKind::Mfc,
                Request::set_attribute(0x33, 1, 7, &[0, 0]),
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
    fn power_cycle_reports_failed_slots_and_retries_those_reads_on_demand() {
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
        assert_eq!(
            num.try_reset(&mut dev, caps, ProfileKind::Emfc, ResetKind::PowerCycle),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            num.current(&dev, caps, 0x31, 1),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            num.current(&dev, caps, 0x31, 2),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            num.current(&dev, caps, 0x31, 3),
            Err(CipError::StoreOperationFailure)
        );
        dev.responses[2] = Ok(StandardValue::Usint(DataType::Real.as_u8()));
        assert_eq!(num.current(&dev, caps, 0x31, 3), Ok(DataType::Real));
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
        let mut num = NumericState::new();
        let mut device = SelectiveNvDevice {
            errors: [Err(CipError::AttributeNotSupported); 5],
        };
        assert_eq!(
            num.sync_nv(&mut device, caps, ProfileKind::Emfc, DataType::Real),
            Ok(())
        );
        for error in [
            CipError::AttributeNotSettable,
            CipError::ObjectDoesNotExist,
            CipError::ResourceUnavailable,
            CipError::StoreOperationFailure,
        ] {
            device.errors[1] = Err(error);
            assert_eq!(
                num.sync_nv(&mut device, caps, ProfileKind::Emfc, DataType::Real),
                Err(error)
            );
            assert_eq!(
                num.try_reset(
                    &mut device,
                    caps,
                    ProfileKind::Emfc,
                    ResetKind::RestoreDefaults
                ),
                Err(error)
            );
        }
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
