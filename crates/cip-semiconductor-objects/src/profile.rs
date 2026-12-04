//! Shared CIP Semiconductor Flow Controller profile (`0x04` Assembly + `0x30..=0x34` S-Series).
//!
//! Wraps a [`SemiconductorDevice`] inside [`FlowControllerProfile`] to implement
//! `ObjectDictionary` and `RoutedDictionary`, unifying Assembly metadata/codecs,
//! optional vendor assemblies (`100..=199`), S-series explicit dispatch, and active
//! `INT`/`REAL` I/O mutual exclusion across MFC (`SENSORS = 1`) and EMFC (`SENSORS = 3`).

use devicenet_core::protocol::{
    attr as core_attr, can_id, class_id as core_class, identity_status, service,
};
use devicenet_core::{
    CipError, IoDirection, ObjectDictionary, ObjectPath, Request, ResetKind, RoutedDictionary,
};

use crate::numeric::{
    AssemblyBinding, DataType, NumericState, assembly_binding, decode_real_output_assembly,
    encode_f32, encode_real_input_assembly,
};
use crate::protocol::{EMFC_SENSOR_INSTANCES, MFC_SENSOR_INSTANCES, assembly, attr, class_id};
use crate::standard::{
    SupervisorState, ensure_empty, ensure_output_writable, notify_io_closed, notify_io_data,
    notify_io_opened, standard_declares, write_slice,
};
use crate::{
    AssemblyLayout, DeviceCapabilities, SemiconductorDevice, decode_int_output_assembly,
    encode_int_input_assembly, resolve_input_layout, resolve_output_layout, unsupported_instance,
};

/// Metadata describing a supported CIP Assembly (`0x04`) instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AssemblySpec {
    /// CIP Assembly (`0x04`) instance ID.
    pub instance: u16,
    /// Fixed payload length in bytes reported by Assembly attribute `4` (`Size`).
    pub size_bytes: usize,
    /// `true` for consuming (output) assemblies; `false` for producing (input) assemblies.
    pub is_output: bool,
    /// `true` for `REAL` (`0xCA`) assemblies; `false` for `INT` (`0xC3`) assemblies.
    pub is_real: bool,
}

/// Descriptor for an application-defined vendor-specific Assembly (`0x04`, `100..=199`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VendorAssemblySpec {
    /// Vendor Assembly (`0x04`) instance ID in the range `100..=199`.
    pub instance: u16,
    /// `true` for a consuming (output) assembly; `false` for a producing (input) assembly.
    pub is_output: bool,
    /// Fixed non-zero wire image length in bytes (`1..=255`).
    pub byte_len: u8,
}

const VENDOR_ASSEMBLY_MIN_INSTANCE: u16 = 100;
const VENDOR_ASSEMBLY_MAX_INSTANCE: u16 = 199;

#[derive(Clone, Copy)]
enum ResolvedAssembly {
    Standard(AssemblyLayout),
    Vendor(VendorAssemblySpec),
}

impl ResolvedAssembly {
    const fn is_output(self) -> bool {
        match self {
            Self::Standard(layout) => layout.is_output(),
            Self::Vendor(spec) => spec.is_output,
        }
    }

    const fn byte_len_u16(self) -> u16 {
        match self {
            Self::Standard(layout) => layout.byte_len_u16(),
            Self::Vendor(spec) => spec.byte_len as u16,
        }
    }
}

impl AssemblySpec {
    /// Builds an [`AssemblySpec`] from an [`AssemblyLayout`].
    #[must_use]
    pub const fn from_layout(layout: AssemblyLayout) -> Self {
        Self {
            instance: layout.instance(),
            size_bytes: layout.byte_len(),
            is_output: layout.is_output(),
            is_real: layout.is_real(),
        }
    }
}

/// Shared CIP Semiconductor Flow Controller profile wrapper (`0x04` + `0x30..=0x34`).
///
/// Parametrized by a [`SemiconductorDevice`] implementation and the sensor instance count
/// (`1` for MFC, `3` for EMFC), so `devicenet-mfc` and `devicenet-emfc` become thin wrappers
/// without duplicating Assembly routing, Class `0` attributes, `Data_Type` persistence, or
/// INT/REAL mutual exclusion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowControllerProfile<D, const SENSORS: u16> {
    device: D,
    numeric: NumericState,
}

impl<D: SemiconductorDevice, const SENSORS: u16> FlowControllerProfile<D, SENSORS> {
    /// Wraps `device` in a shared flow controller profile handler.
    ///
    /// Enforces at compile time that `SENSORS` is `1` (MFC) or `3` (EMFC).
    #[must_use]
    pub const fn new(device: D) -> Self {
        const {
            assert!(
                SENSORS == MFC_SENSOR_INSTANCES || SENSORS == EMFC_SENSOR_INSTANCES,
                "FlowControllerProfile SENSORS must be 1 (MFC) or 3 (EMFC)"
            );
        }
        Self {
            device,
            numeric: NumericState::new(),
        }
    }

    /// Borrows the underlying device implementation.
    #[must_use]
    pub const fn device(&self) -> &D {
        &self.device
    }

    /// Mutably borrows the underlying device implementation.
    #[must_use]
    pub fn device_mut(&mut self) -> &mut D {
        &mut self.device
    }

    /// Unwraps the underlying device implementation.
    #[must_use]
    pub fn into_device(self) -> D {
        self.device
    }

    /// Returns the device's static capability flags.
    #[must_use]
    pub fn capabilities(&self) -> DeviceCapabilities {
        self.device.capabilities()
    }

    /// Borrows the internal [`NumericState`] tracker.
    #[must_use]
    pub const fn numeric(&self) -> &NumericState {
        &self.numeric
    }

    /// Mutably borrows the internal [`NumericState`] tracker.
    #[must_use]
    pub fn numeric_mut(&mut self) -> &mut NumericState {
        &mut self.numeric
    }

    fn resolve_vendor_assembly(&self, instance: u16) -> Option<VendorAssemblySpec> {
        self.device
            .vendor_assemblies()
            .iter()
            .copied()
            .find(|spec| {
                spec.instance == instance
                    && (VENDOR_ASSEMBLY_MIN_INSTANCE..=VENDOR_ASSEMBLY_MAX_INSTANCE)
                        .contains(&spec.instance)
                    && spec.byte_len >= 1
            })
    }

    fn has_standard_endpoint(&self, input: Option<u16>, output: Option<u16>) -> bool {
        let caps = self.device.capabilities();
        input.is_some_and(|id| resolve_input_layout(id, caps, SENSORS).is_some())
            || output.is_some_and(|id| resolve_output_layout(id, caps).is_some())
    }

    /// Resolves and validates a Poll/Predefined `(input, output)` assembly pair.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if either assembly ID is unsupported or if
    /// an `INT` assembly is paired with a `REAL` assembly.
    pub fn poll_binding(
        &self,
        input: Option<u16>,
        output: Option<u16>,
    ) -> Result<AssemblyBinding, CipError> {
        let caps = self.device.capabilities();
        let std_in = input.and_then(|id| resolve_input_layout(id, caps, SENSORS));
        let std_out = output.and_then(|id| resolve_output_layout(id, caps));
        let vendor_in = match input {
            Some(id) if std_in.is_none() => Some(
                self.resolve_vendor_assembly(id)
                    .filter(|spec| !spec.is_output)
                    .ok_or(CipError::InvalidAttributeValue)?,
            ),
            _ => None,
        };
        let vendor_out = match output {
            Some(id) if std_out.is_none() => Some(
                self.resolve_vendor_assembly(id)
                    .filter(|spec| spec.is_output)
                    .ok_or(CipError::InvalidAttributeValue)?,
            ),
            _ => None,
        };
        if vendor_in.is_none() && vendor_out.is_none() {
            return assembly_binding(input, output, caps, SENSORS);
        }

        let format = match (std_in, std_out) {
            (Some(i), Some(o)) => {
                if i.is_real() != o.is_real() {
                    return Err(CipError::InvalidAttributeValue);
                }
                i.data_type()
            }
            (Some(layout), None) | (None, Some(layout)) => layout.data_type(),
            (None, None) => {
                if caps.supports_real() {
                    DataType::Real
                } else {
                    DataType::Int
                }
            }
        };
        let input_len = std_in
            .map(AssemblyLayout::byte_len)
            .or_else(|| vendor_in.map(|spec| usize::from(spec.byte_len)))
            .unwrap_or(0);
        let output_len = std_out
            .map(AssemblyLayout::byte_len)
            .or_else(|| vendor_out.map(|spec| usize::from(spec.byte_len)))
            .unwrap_or(0);

        Ok(AssemblyBinding {
            format,
            input_len,
            output_len,
        })
    }

    /// Resolves the byte width of an I/O assembly endpoint for `direction` without requiring
    /// the opposite direction to match yet.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `instance` is not a supported assembly
    /// for `direction` under this device's capabilities.
    pub fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        let caps = self.device.capabilities();
        let std_len = match direction {
            IoDirection::Produced => resolve_input_layout(instance, caps, SENSORS),
            IoDirection::Consumed => resolve_output_layout(instance, caps),
        }
        .map(AssemblyLayout::byte_len);
        if let Some(len) = std_len {
            return Ok(len);
        }
        let expected_output = direction == IoDirection::Consumed;
        self.resolve_vendor_assembly(instance)
            .filter(|spec| spec.is_output == expected_output)
            .map(|spec| usize::from(spec.byte_len))
            .ok_or(CipError::InvalidAttributeValue)
    }

    /// Returns `(consumed_output_bytes, produced_input_bytes)` for an `(input, output)` pair.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if either assembly ID is unsupported or
    /// the pair mixes `INT` and `REAL`.
    pub fn predefined_binding(
        &self,
        input: Option<u16>,
        output: Option<u16>,
    ) -> Result<(usize, usize), CipError> {
        let binding = self.poll_binding(input, output)?;
        Ok((binding.output_len, binding.input_len))
    }

    /// Resolves and validates a Poll `(input, output)` pair, returning `(input_size, output_size)`
    /// as `u8` byte counts.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidAttributeValue`] if either assembly ID is unsupported or
    ///   the pair mixes `INT` and `REAL`.
    /// - Returns [`CipError::InvalidParameter`] if either byte length exceeds `u8::MAX`.
    pub fn poll_sizes_u8(&self, input: u16, output: u16) -> Result<(u8, u8), CipError> {
        let binding = self.poll_binding(Some(input), Some(output))?;
        let input_size = u8::try_from(binding.input_len).map_err(|_| CipError::InvalidParameter)?;
        let output_size =
            u8::try_from(binding.output_len).map_err(|_| CipError::InvalidParameter)?;
        Ok((input_size, output_size))
    }

    /// Resolves and validates a predefined `(input, output)` pair (`0` omits a direction),
    /// returning `(input_size, output_size)` as `u8` byte counts.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidAttributeValue`] if either non-zero assembly ID is
    ///   unsupported or the pair mixes `INT` and `REAL`.
    /// - Returns [`CipError::InvalidParameter`] if either byte length exceeds `u8::MAX`.
    pub fn predefined_sizes_u8(&self, input: u16, output: u16) -> Result<(u8, u8), CipError> {
        let (output_len, input_len) = self.predefined_binding(
            (input != 0).then_some(input),
            (output != 0).then_some(output),
        )?;
        let input_size = u8::try_from(input_len).map_err(|_| CipError::InvalidParameter)?;
        let output_size = u8::try_from(output_len).map_err(|_| CipError::InvalidParameter)?;
        Ok((input_size, output_size))
    }

    /// Resolves and validates a Bit-Strobe `(input, output)` pair (`input <= 8` bytes,
    /// `output <= 1` byte per `DeviceNet` Vol. 3 §3-5).
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidAttributeValue`] if either non-zero assembly ID is invalid.
    /// - Returns [`CipError::InvalidParameter`] if Bit-Strobe frame size limits are exceeded.
    pub fn bit_strobe_sizes_u8(&self, input: u16, output: u16) -> Result<(u8, u8), CipError> {
        let (input_size, output_size) = self.predefined_sizes_u8(input, output)?;
        if usize::from(input_size) > can_id::MAX_DLC || output_size > 1 {
            return Err(CipError::InvalidParameter);
        }
        Ok((input_size, output_size))
    }

    /// Computes the device-wide coherent numeric representation (`INT` vs `REAL`).
    ///
    /// # Errors
    ///
    /// Propagates any error encountered while probing per-instance `Data_Type` slots.
    pub fn active_representation(&mut self) -> Result<DataType, CipError> {
        self.numeric.active_representation(&self.device, SENSORS)
    }

    /// Opens an I/O connection using `(input, output)` assemblies, enforcing INT/REAL exclusion.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidAttributeValue`] if the assembly pair is invalid.
    /// - Returns [`CipError::ObjectStateConflict`] if an active I/O connection uses the opposite
    ///   numeric representation.
    pub fn on_io_open(&mut self, input: Option<u16>, output: Option<u16>) -> Result<(), CipError> {
        let binding = self.poll_binding(input, output)?;
        self.numeric.on_io_open(binding)?;
        if self.has_standard_endpoint(input, output) {
            self.numeric
                .sync_nv(&mut self.device, binding.format, SENSORS);
        }
        notify_io_opened(&mut self.device);
        Ok(())
    }

    /// Closes an active I/O connection, releasing the INT/REAL lock when the last closes.
    pub fn on_io_close(&mut self) {
        self.numeric.on_io_close();
        notify_io_closed(&mut self.device);
    }

    fn read_vendor_image(
        &self,
        spec: VendorAssemblySpec,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let expected = usize::from(spec.byte_len);
        if output.len() < expected {
            return Err(CipError::ReplyDataTooLarge);
        }
        let len = self
            .device
            .read_vendor_assembly(spec.instance, &mut output[..expected])?;
        if len != expected {
            return Err(CipError::ResourceUnavailable);
        }
        Ok(len)
    }

    /// Encodes a supported input assembly (`2`, `6`, `14`, `18`, `21`, `23`, or vendor `100..=199`) into `output`.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::AttributeNotGettable`] if `instance` is an output assembly.
    /// - Returns [`CipError::ObjectDoesNotExist`] / [`CipError::AttributeNotSupported`] if
    ///   `instance` is unknown.
    /// - Returns [`CipError::ReplyDataTooLarge`] if `output` is too small.
    /// - Returns [`CipError::InvalidAttributeValue`] if a `REAL` input field is non-finite.
    pub fn read_input_assembly(&self, instance: u16, output: &mut [u8]) -> Result<usize, CipError> {
        let caps = self.device.capabilities();
        let Some(layout) = resolve_input_layout(instance, caps, SENSORS) else {
            if resolve_output_layout(instance, caps).is_some() {
                return Err(CipError::AttributeNotGettable);
            }
            if let Some(spec) = self.resolve_vendor_assembly(instance) {
                if spec.is_output {
                    return Err(CipError::AttributeNotGettable);
                }
                return self.read_vendor_image(spec, output);
            }
            return Err(unsupported_instance(instance));
        };
        if layout.is_real() {
            let inputs = self.device.real_inputs()?;
            encode_real_input_assembly(layout, &inputs, output)
        } else {
            let inputs = self.device.int_inputs();
            encode_int_input_assembly(layout, &inputs, output)
        }
    }

    /// Decodes and applies a supported output assembly (`7`, `8`, `19`, `20`, or vendor `100..=199`),
    /// enforcing Supervisor writability and active I/O representation coherence.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::AttributeNotSettable`] if `instance` is an input assembly.
    /// - Returns [`CipError::ObjectDoesNotExist`] if `instance` is unsupported.
    /// - Returns [`CipError::ObjectStateConflict`] if an active I/O connection uses the opposite
    ///   representation.
    /// - Returns [`CipError::DeviceStateConflict`] if the supervisor state disallows writes.
    /// - Returns [`CipError::NotEnoughData`], [`CipError::TooMuchData`], or
    ///   [`CipError::InvalidAttributeValue`] if `data` is malformed.
    pub fn write_output_assembly(&mut self, instance: u16, data: &[u8]) -> Result<(), CipError> {
        let caps = self.device.capabilities();
        let Some(layout) = resolve_output_layout(instance, caps) else {
            if resolve_input_layout(instance, caps, SENSORS).is_some() {
                return Err(CipError::AttributeNotSettable);
            }
            if let Some(spec) = self.resolve_vendor_assembly(instance) {
                if !spec.is_output {
                    return Err(CipError::AttributeNotSettable);
                }
                let expected = usize::from(spec.byte_len);
                if data.len() < expected {
                    return Err(CipError::NotEnoughData);
                }
                if data.len() > expected {
                    return Err(CipError::TooMuchData);
                }
                ensure_output_writable(&self.device)?;
                return self.device.write_vendor_assembly(instance, data);
            }
            return Err(unsupported_instance(instance));
        };

        if let Some(active) = self.numeric.active_io_format() {
            let expected_real = active == DataType::Real;
            if layout.is_real() != expected_real {
                return Err(CipError::ObjectStateConflict);
            }
        }

        if layout.is_real() {
            let update = decode_real_output_assembly(layout, data)?;
            ensure_output_writable(&self.device)?;
            self.device.apply_real_outputs(update)
        } else {
            let update = decode_int_output_assembly(layout, data)?;
            ensure_output_writable(&self.device)?;
            self.device.apply_int_outputs(update)
        }
    }

    fn assembly_stats(&self) -> (u16, u16) {
        let caps = self.device.capabilities();
        let mut count = 2u16; // Input 2, Output 7
        let mut max_id = assembly::OUTPUT_7;

        if caps.supports_actuator() {
            count += 2; // Input 6, Output 8
            max_id = assembly::OUTPUT_8;
        }
        if caps.supports_real() {
            count += 2; // Input 14, Output 19
            max_id = assembly::OUTPUT_19;
            if caps.supports_actuator() {
                count += 2; // Input 18, Output 20
                max_id = assembly::OUTPUT_20;
            }
        }
        if SENSORS >= EMFC_SENSOR_INSTANCES {
            count += 1; // Input 21
            max_id = assembly::INPUT_21;
            if caps.supports_real() {
                count += 1; // Input 23
                max_id = assembly::INPUT_23;
            }
        }

        for spec in self.device.vendor_assemblies() {
            if (VENDOR_ASSEMBLY_MIN_INSTANCE..=VENDOR_ASSEMBLY_MAX_INSTANCE)
                .contains(&spec.instance)
                && spec.byte_len >= 1
            {
                count = count.saturating_add(1);
                max_id = max_id.max(spec.instance);
            }
        }

        (max_id, count)
    }

    fn resolve_any_assembly(&self, instance: u16) -> Option<ResolvedAssembly> {
        let caps = self.device.capabilities();
        resolve_input_layout(instance, caps, SENSORS)
            .or_else(|| resolve_output_layout(instance, caps))
            .map(ResolvedAssembly::Standard)
            .or_else(|| {
                self.resolve_vendor_assembly(instance)
                    .map(ResolvedAssembly::Vendor)
            })
    }

    fn read_output_image(
        &self,
        layout: AssemblyLayout,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        match layout {
            AssemblyLayout::Output7 => {
                let sp = self.device.int_inputs().setpoint;
                write_slice(output, &sp.to_le_bytes())
            }
            AssemblyLayout::Output8 => {
                let inputs = self.device.int_inputs();
                let [s0, s1] = inputs.setpoint.to_le_bytes();
                write_slice(output, &[u8::from(inputs.override_mode), s0, s1])
            }
            AssemblyLayout::Output19 => {
                let sp = self.device.real_inputs()?.setpoint;
                encode_f32(sp, output)
            }
            AssemblyLayout::Output20 => {
                let inputs = self.device.real_inputs()?;
                if !inputs.setpoint.is_finite() {
                    return Err(CipError::InvalidAttributeValue);
                }
                let [s0, s1, s2, s3] = inputs.setpoint.to_le_bytes();
                write_slice(output, &[u8::from(inputs.override_mode), s0, s1, s2, s3])
            }
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    fn dispatch_assembly(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        if request.path.instance == 0 {
            if request.service != service::GET_ATTRIBUTE_SINGLE {
                return Err(CipError::ServiceNotSupported);
            }
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            let (max_inst, num_inst) = self.assembly_stats();
            let val = match attr {
                core_attr::CLASS_REVISION => attr::ASSEMBLY_CLASS_REVISION,
                core_attr::CLASS_MAX_INSTANCE => max_inst,
                core_attr::CLASS_NUM_INSTANCES => num_inst,
                _ => return Err(CipError::AttributeNotSupported),
            };
            return write_slice(output, &val.to_le_bytes());
        }

        let Some(resolved) = self.resolve_any_assembly(request.path.instance) else {
            return Err(CipError::ObjectDoesNotExist);
        };

        // CIP Vol. 1 Ed. 3.37 §5A-5.4 / CIP PCTS §4.0: Input Assemblies only support GET (0x0E);
        // Output Assemblies support GET (0x0E) and SET (0x10).
        if request.service != service::GET_ATTRIBUTE_SINGLE
            && !(resolved.is_output() && request.service == service::SET_ATTRIBUTE_SINGLE)
        {
            return Err(CipError::ServiceNotSupported);
        }

        let attr = request
            .path
            .attribute
            .ok_or(CipError::PathDestinationUnknown)?;

        match request.service {
            service::GET_ATTRIBUTE_SINGLE => {
                ensure_empty(request.data)?;
                match attr {
                    core_attr::assembly::DATA => match resolved {
                        ResolvedAssembly::Standard(layout) => {
                            if layout.is_output() {
                                self.read_output_image(layout, output)
                            } else {
                                self.read_input_assembly(request.path.instance, output)
                            }
                        }
                        ResolvedAssembly::Vendor(spec) => self.read_vendor_image(spec, output),
                    },
                    core_attr::assembly::SIZE => {
                        write_slice(output, &resolved.byte_len_u16().to_le_bytes())
                    }
                    _ => Err(CipError::AttributeNotSupported),
                }
            }
            service::SET_ATTRIBUTE_SINGLE => match attr {
                core_attr::assembly::DATA => {
                    self.write_output_assembly(request.path.instance, request.data)?;
                    Ok(0)
                }
                core_attr::assembly::SIZE => Err(CipError::AttributeNotSettable),
                _ => Err(CipError::AttributeNotSupported),
            },
            _ => Err(CipError::ServiceNotSupported),
        }
    }
}

impl<D: SemiconductorDevice, const SENSORS: u16> ObjectDictionary
    for FlowControllerProfile<D, SENSORS>
{
    fn supports_io_path_config(&self) -> bool {
        true
    }

    fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        FlowControllerProfile::resolve_io_assembly_size(self, instance, direction)
    }

    fn validate_io_assemblies(
        &self,
        input: Option<u16>,
        output: Option<u16>,
    ) -> Result<(), CipError> {
        let binding = self.poll_binding(input, output)?;
        self.numeric.validate_io_open(binding)
    }

    fn io_data_received(&mut self) {
        notify_io_data(&mut self.device);
    }

    fn io_connection_opened(&mut self, input: Option<u16>, output: Option<u16>) {
        let _ = self.on_io_open(input, output);
    }

    fn io_connection_closed(&mut self, _input: Option<u16>, _output: Option<u16>) {
        self.on_io_close();
    }

    fn product_name(&self) -> &str {
        self.device.product_name()
    }

    fn identity_status(&self) -> u16 {
        match self.device.supervisor_state() {
            Ok(SupervisorState::SelfTestException | SupervisorState::Abort) => {
                identity_status::MAJOR_RECOVERABLE_FAULT
            }
            Ok(SupervisorState::CriticalFault) => identity_status::MAJOR_UNRECOVERABLE_FAULT,
            _ => 0,
        }
    }

    fn reset_application(&mut self, kind: ResetKind) {
        self.numeric.reset(&mut self.device, kind, SENSORS);
    }

    fn class_ids(&self, out: &mut [u16]) -> usize {
        let caps = self.device.capabilities();
        let mut classes = [0u16; 6];
        let mut len = 0usize;

        classes[len] = core_class::ASSEMBLY;
        len += 1;
        classes[len] = class_id::SUPERVISOR;
        len += 1;
        classes[len] = class_id::SENSOR;
        len += 1;
        if caps.supports_actuator() {
            classes[len] = class_id::ACTUATOR;
            len += 1;
        }
        classes[len] = class_id::CONTROLLER;
        len += 1;
        if caps.supports_gas_calibration() {
            classes[len] = class_id::GAS_CALIBRATION;
            len += 1;
        }

        let copy_len = len.min(out.len());
        out[..copy_len].copy_from_slice(&classes[..copy_len]);
        copy_len
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        path.class == core_class::ASSEMBLY
            || standard_declares(path, service, self.device.capabilities(), SENSORS)
    }

    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
        if request.path.class == core_class::ASSEMBLY {
            self.dispatch_assembly(request, output)
        } else {
            self.numeric
                .dispatch_s_series(&mut self.device, request, output, SENSORS)
        }
    }
}

impl<D: SemiconductorDevice, const SENSORS: u16> RoutedDictionary
    for FlowControllerProfile<D, SENSORS>
{
    fn declares(&self, path: ObjectPath, service: u8) -> bool {
        self.claims_extension(path, service)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standard::attr_path;
    use crate::{
        IntInputs, IntUpstream, OutputUpdate, RealInputs, RealOutputUpdate, RealUpstream,
        StandardValue, SupervisorCommand, SupervisorEvent, ValveOverride,
    };

    #[derive(Clone)]
    struct DummyController {
        caps: DeviceCapabilities,
        state: SupervisorState,
        int_sp: i16,
        real_sp: f32,
        override_mode: ValveOverride,
        valve_int: i16,
        valve_real: f32,
        pressure: i16,
        temperature: i16,
        events: [Option<SupervisorEvent>; 4],
        event_count: usize,
        reset_seen: Option<ResetKind>,
    }

    impl DummyController {
        fn new(caps: DeviceCapabilities) -> Self {
            Self {
                caps,
                state: SupervisorState::Idle,
                int_sp: 100,
                real_sp: 10.5,
                override_mode: ValveOverride::Normal,
                valve_int: 250,
                valve_real: 25.0,
                pressure: 500,
                temperature: 295,
                events: [None; 4],
                event_count: 0,
                reset_seen: None,
            }
        }
    }

    impl SemiconductorDevice for DummyController {
        fn capabilities(&self) -> DeviceCapabilities {
            self.caps
        }

        fn product_name(&self) -> &str {
            "Test-MFC"
        }

        fn int_inputs(&self) -> IntInputs {
            IntInputs {
                status: 0x03,
                flow: 99,
                setpoint: self.int_sp,
                valve: self.valve_int,
                override_mode: self.override_mode,
                upstream: Some(IntUpstream {
                    pressure: self.pressure,
                    temperature: self.temperature,
                }),
            }
        }

        fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
            if let Some(sp) = update.setpoint {
                self.int_sp = sp;
            }
            if let Some(mode) = update.override_mode {
                self.override_mode = mode;
            }
            if let Some(v) = update.valve {
                self.valve_int = v;
            }
            Ok(())
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            if !self.caps.supports_real() {
                return Err(CipError::AttributeNotSupported);
            }
            Ok(RealInputs {
                status: 0x05,
                flow: 9.75,
                setpoint: self.real_sp,
                valve: self.valve_real,
                override_mode: self.override_mode,
                upstream: Some(RealUpstream {
                    pressure: 101.25,
                    temperature: 23.5,
                }),
            })
        }

        fn apply_real_outputs(&mut self, update: RealOutputUpdate) -> Result<(), CipError> {
            if !self.caps.supports_real() {
                return Err(CipError::AttributeNotSupported);
            }
            if let Some(sp) = update.setpoint {
                self.real_sp = sp;
            }
            if let Some(mode) = update.override_mode {
                self.override_mode = mode;
            }
            if let Some(v) = update.valve {
                self.valve_real = v;
            }
            Ok(())
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            Ok(self.state)
        }

        fn supervisor_event(&mut self, event: SupervisorEvent) -> Result<(), CipError> {
            if self.event_count < self.events.len() {
                self.events[self.event_count] = Some(event);
                self.event_count += 1;
            }
            Ok(())
        }

        fn supervisor_command(&mut self, _command: SupervisorCommand) -> Result<(), CipError> {
            Ok(())
        }

        fn reset_application(&mut self, kind: ResetKind) {
            self.reset_seen = Some(kind);
        }
    }

    #[test]
    fn assembly_class0_and_size_attributes_reflect_capabilities() {
        let mut out = [0u8; 32];

        // Basic MFC without actuator/real: {2, 7} -> max=7, count=2
        let mut basic =
            FlowControllerProfile::<_, 1>::new(DummyController::new(DeviceCapabilities::mfc()));
        assert_eq!(
            basic
                .dispatch(
                    Request {
                        service: 0x0E,
                        path: attr_path(0x04, 0, 1),
                        data: &[],
                    },
                    &mut out,
                )
                .unwrap(),
            2
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 2); // Revision = 2
        basic
            .dispatch(
                Request {
                    service: 0x0E,
                    path: attr_path(0x04, 0, 2),
                    data: &[],
                },
                &mut out,
            )
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 7);
        basic
            .dispatch(
                Request {
                    service: 0x0E,
                    path: attr_path(0x04, 0, 3),
                    data: &[],
                },
                &mut out,
            )
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 2);

        // EMFC with real: {2, 6, 7, 8, 14, 18, 19, 20, 21, 23} -> max=23, count=10
        let mut emfc = FlowControllerProfile::<_, 3>::new(DummyController::new(
            DeviceCapabilities::emfc().with_real(),
        ));
        emfc.dispatch(
            Request {
                service: 0x0E,
                path: attr_path(0x04, 0, 2),
                data: &[],
            },
            &mut out,
        )
        .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 23);
        emfc.dispatch(
            Request {
                service: 0x0E,
                path: attr_path(0x04, 0, 3),
                data: &[],
            },
            &mut out,
        )
        .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 10);

        // Assembly Attribute 4 (Size) on Assembly 23 = 13 bytes
        emfc.dispatch(
            Request {
                service: 0x0E,
                path: attr_path(0x04, 23, 4),
                data: &[],
            },
            &mut out,
        )
        .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 13);

        // SET on Input Assembly (inst 23) -> ServiceNotSupported (0x08);
        // SET on Output Assembly Attr 4 Size (inst 20) -> AttributeNotSettable (0x0E).
        assert_eq!(
            emfc.dispatch(
                Request {
                    service: 0x10,
                    path: attr_path(0x04, 23, 4),
                    data: &[13, 0],
                },
                &mut out,
            )
            .unwrap_err(),
            CipError::ServiceNotSupported
        );
        assert_eq!(
            emfc.dispatch(
                Request {
                    service: 0x10,
                    path: attr_path(0x04, 20, 4),
                    data: &[5, 0],
                },
                &mut out,
            )
            .unwrap_err(),
            CipError::AttributeNotSettable
        );
    }

    #[test]
    fn io_mutual_exclusion_and_class_ids() {
        let mut mfc = FlowControllerProfile::<_, 1>::new(DummyController::new(
            DeviceCapabilities::mfc_with_actuator().with_real(),
        ));
        let mut classes = [0u16; 8];
        let count = mfc.class_ids(&mut classes);
        assert_eq!(&classes[..count], &[0x04, 0x30, 0x31, 0x32, 0x33]);

        // Open INT connection (2 / 7)
        mfc.validate_io_assemblies(Some(2), Some(7)).unwrap();
        mfc.io_connection_opened(Some(2), Some(7));

        // Conflicting REAL connection rejected with ObjectStateConflict
        assert_eq!(
            mfc.validate_io_assemblies(Some(14), Some(19)).unwrap_err(),
            CipError::ObjectStateConflict
        );
        // Same-format INT connection (6 / 8) permitted
        mfc.validate_io_assemblies(Some(6), Some(8)).unwrap();

        // Explicit Data_Type change blocked while I/O active
        let mut out = [0u8; 8];
        assert_eq!(
            mfc.dispatch(
                Request {
                    service: 0x10,
                    path: attr_path(0x31, 1, 3),
                    data: &[DataType::Real.to_raw()],
                },
                &mut out,
            )
            .unwrap_err(),
            CipError::ObjectStateConflict
        );

        // Closing I/O clears lock so REAL connection can open
        mfc.io_connection_closed(Some(2), Some(7));
        mfc.validate_io_assemblies(Some(14), Some(19)).unwrap();
    }

    #[test]
    fn supervisor_state_blocks_output_writes_when_faulted_or_aborted() {
        let mut mfc = FlowControllerProfile::<_, 1>::new(DummyController::new(
            DeviceCapabilities::mfc_with_actuator(),
        ));
        let mut out = [0u8; 8];

        // Idle permits setpoint & output assembly writes
        mfc.dispatch(
            Request {
                service: 0x10,
                path: attr_path(0x33, 1, 6),
                data: &500i16.to_le_bytes(),
            },
            &mut out,
        )
        .unwrap();
        assert_eq!(mfc.device().int_sp, 500);

        // Abort blocks output writes with DeviceStateConflict (0x10)
        mfc.device_mut().state = SupervisorState::Abort;
        assert_eq!(
            mfc.dispatch(
                Request {
                    service: 0x10,
                    path: attr_path(0x33, 1, 6),
                    data: &600i16.to_le_bytes(),
                },
                &mut out,
            )
            .unwrap_err(),
            CipError::DeviceStateConflict
        );
        assert_eq!(
            mfc.dispatch(
                Request {
                    service: 0x10,
                    path: attr_path(0x04, 8, 3),
                    data: &[1, 0x10, 0x00],
                },
                &mut out,
            )
            .unwrap_err(),
            CipError::DeviceStateConflict
        );
        assert_eq!(mfc.identity_status(), 0x0400);

        // Executing permits writes again
        mfc.device_mut().state = SupervisorState::Executing;
        mfc.dispatch(
            Request {
                service: 0x10,
                path: attr_path(0x04, 8, 3),
                data: &[ValveOverride::Open as u8, 0x10, 0x00],
            },
            &mut out,
        )
        .unwrap();
        assert_eq!(mfc.device().override_mode, ValveOverride::Open);
        assert_eq!(mfc.device().int_sp, 0x0010);
    }

    #[test]
    fn emfc_atomic_upstream_assembly21_and_sensor2_sensor3() {
        let mut emfc =
            FlowControllerProfile::<_, 3>::new(DummyController::new(DeviceCapabilities::emfc()));
        let mut out = [0u8; 16];

        let len = emfc
            .dispatch(
                Request {
                    service: 0x0E,
                    path: attr_path(0x04, 21, 3),
                    data: &[],
                },
                &mut out,
            )
            .unwrap();
        assert_eq!(len, 7);
        assert_eq!(out[0], 0x03);
        assert_eq!(i16::from_le_bytes([out[1], out[2]]), 99);
        assert_eq!(i16::from_le_bytes([out[3], out[4]]), 500);
        assert_eq!(i16::from_le_bytes([out[5], out[6]]), 295);

        emfc.dispatch(
            Request {
                service: 0x0E,
                path: attr_path(0x31, 2, 6),
                data: &[],
            },
            &mut out,
        )
        .unwrap();
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 500);

        emfc.dispatch(
            Request {
                service: 0x0E,
                path: attr_path(0x31, 3, 6),
                data: &[],
            },
            &mut out,
        )
        .unwrap();
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 295);
    }

    #[test]
    fn real_output_assembly_readback_rejects_non_finite_setpoint() {
        let mut emfc = FlowControllerProfile::<_, 3>::new(DummyController::new(
            DeviceCapabilities::emfc().with_real(),
        ));
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            emfc.device_mut().real_sp = bad;
            for inst in [19u16, 20] {
                let mut out = [0xAA; 8];
                assert_eq!(
                    emfc.dispatch(
                        Request {
                            service: 0x0E,
                            path: attr_path(0x04, inst, 3),
                            data: &[],
                        },
                        &mut out,
                    ),
                    Err(CipError::InvalidAttributeValue)
                );
                assert_eq!(out, [0xAA; 8]);
            }
        }
    }

    #[test]
    fn vendor_assemblies_support_explicit_poll_and_mixed_output_without_nv_mutation() {
        struct VendorApp {
            inner: DummyController,
            specs: [VendorAssemblySpec; 3],
            cmd_mode: u8,
            cmd_sp: f32,
            nv_datatype_writes: usize,
        }

        impl SemiconductorDevice for VendorApp {
            fn capabilities(&self) -> DeviceCapabilities {
                self.inner.capabilities()
            }

            fn int_inputs(&self) -> IntInputs {
                self.inner.int_inputs()
            }

            fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
                self.inner.apply_int_outputs(update)
            }

            fn real_inputs(&self) -> Result<RealInputs, CipError> {
                self.inner.real_inputs()
            }

            fn apply_real_outputs(&mut self, update: RealOutputUpdate) -> Result<(), CipError> {
                self.inner.apply_real_outputs(update)
            }

            fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
                self.inner.read_standard(path)
            }

            fn write_standard(
                &mut self,
                path: ObjectPath,
                value: StandardValue,
            ) -> Result<(), CipError> {
                if path.attribute == Some(attr::sensor::DATA_TYPE) {
                    self.nv_datatype_writes += 1;
                }
                self.inner.write_standard(path, value)
            }

            fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
                self.inner.supervisor_state()
            }

            fn vendor_assemblies(&self) -> &[VendorAssemblySpec] {
                &self.specs
            }

            fn read_vendor_assembly(
                &self,
                instance: u16,
                output: &mut [u8],
            ) -> Result<usize, CipError> {
                match instance {
                    0x64 => {
                        for (idx, chunk) in
                            output[..32].as_chunks_mut::<4>().0.iter_mut().enumerate()
                        {
                            chunk.copy_from_slice(&((idx as f32) + 1.5).to_le_bytes());
                        }
                        Ok(32)
                    }
                    0x65 => {
                        output[0] = self.cmd_mode;
                        output[1..5].copy_from_slice(&self.cmd_sp.to_le_bytes());
                        Ok(5)
                    }
                    0x66 => {
                        for (idx, chunk) in
                            output[..20].as_chunks_mut::<4>().0.iter_mut().enumerate()
                        {
                            chunk.copy_from_slice(&((idx as f32) + 10.25).to_le_bytes());
                        }
                        Ok(20)
                    }
                    _ => Err(CipError::ObjectDoesNotExist),
                }
            }

            fn write_vendor_assembly(
                &mut self,
                instance: u16,
                data: &[u8],
            ) -> Result<(), CipError> {
                if instance != 0x65 {
                    return Err(CipError::ObjectDoesNotExist);
                }
                let sp = f32::from_le_bytes([data[1], data[2], data[3], data[4]]);
                if !sp.is_finite() {
                    return Err(CipError::InvalidAttributeValue);
                }
                self.cmd_mode = data[0];
                self.cmd_sp = sp;
                Ok(())
            }
        }

        let mut emfc = FlowControllerProfile::<_, 3>::new(VendorApp {
            inner: DummyController::new(DeviceCapabilities::emfc().with_real()),
            specs: [
                VendorAssemblySpec {
                    instance: 0x64,
                    is_output: false,
                    byte_len: 32,
                },
                VendorAssemblySpec {
                    instance: 0x65,
                    is_output: true,
                    byte_len: 5,
                },
                VendorAssemblySpec {
                    instance: 0x66,
                    is_output: false,
                    byte_len: 20,
                },
            ],
            cmd_mode: 0,
            cmd_sp: 0.0,
            nv_datatype_writes: 0,
        });

        let mut out = [0u8; 64];
        // Class 0 Max Instance reflects 0x66 (102) and count includes 3 vendor assemblies.
        assert_eq!(
            emfc.dispatch(
                Request {
                    service: 0x0E,
                    path: attr_path(0x04, 0, 2),
                    data: &[],
                },
                &mut out,
            ),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 0x66);
        assert_eq!(
            emfc.dispatch(
                Request {
                    service: 0x0E,
                    path: attr_path(0x04, 0, 3),
                    data: &[],
                },
                &mut out,
            ),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 13);

        // Explicit Size & Data readback
        assert_eq!(
            emfc.resolve_io_assembly_size(0x64, IoDirection::Produced),
            Ok(32)
        );
        assert_eq!(
            emfc.resolve_io_assembly_size(0x65, IoDirection::Consumed),
            Ok(5)
        );
        assert_eq!(
            emfc.resolve_io_assembly_size(0x66, IoDirection::Produced),
            Ok(20)
        );
        assert_eq!(
            emfc.dispatch(
                Request {
                    service: 0x0E,
                    path: attr_path(0x04, 0x64, 4),
                    data: &[],
                },
                &mut out,
            ),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 32);
        assert_eq!(
            emfc.dispatch(
                Request {
                    service: 0x0E,
                    path: attr_path(0x04, 0x64, 3),
                    data: &[],
                },
                &mut out,
            ),
            Ok(32)
        );
        assert_eq!(f32::from_le_bytes([out[0], out[1], out[2], out[3]]), 1.5);
        assert_eq!(
            f32::from_le_bytes([out[28], out[29], out[30], out[31]]),
            8.5
        );

        // SET on Input 0x64 fails; SET on Output 0x65 writes mode + setpoint.
        assert_eq!(
            emfc.dispatch(
                Request {
                    service: 0x10,
                    path: attr_path(0x04, 0x64, 3),
                    data: &[0; 32],
                },
                &mut out,
            ),
            Err(CipError::ServiceNotSupported)
        );
        let mut cmd = [0u8; 5];
        cmd[0] = 0x15;
        cmd[1..5].copy_from_slice(&42.25f32.to_le_bytes());
        assert_eq!(
            emfc.dispatch(
                Request {
                    service: 0x10,
                    path: attr_path(0x04, 0x65, 3),
                    data: &cmd,
                },
                &mut out,
            ),
            Ok(0)
        );
        assert_eq!(emfc.device().cmd_mode, 0x15);
        assert_eq!(emfc.device().cmd_sp, 42.25);

        // Pure vendor Poll binding skips NV Data_Type writes; mixed vendor + standard 19 binds cleanly.
        let binding = emfc.poll_binding(Some(0x64), Some(0x65)).unwrap();
        assert_eq!((binding.input_len, binding.output_len), (32, 5));
        emfc.on_io_open(Some(0x64), Some(0x65)).unwrap();
        assert_eq!(emfc.device().nv_datatype_writes, 0);
        emfc.on_io_close();

        let mixed = emfc.poll_binding(Some(0x64), Some(19)).unwrap();
        assert_eq!(
            (mixed.format, mixed.input_len, mixed.output_len),
            (DataType::Real, 32, 4)
        );
        emfc.on_io_open(Some(0x64), Some(19)).unwrap();
        assert!(emfc.device().nv_datatype_writes > 0);
        emfc.on_io_close();
    }
}
