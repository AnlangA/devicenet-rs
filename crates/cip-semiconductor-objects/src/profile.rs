//! Shared CIP Semiconductor Flow Controller profile (`0x04` Assembly + `0x30..=0x34` S-Series).
//!
//! Wraps a [`SemiconductorDevice`] inside [`FlowControllerProfile`] with immutable
//! [`DeviceCapabilities`] to implement [`ObjectDictionary`], [`IoAssemblyMap`], and
//! [`RoutedDictionary`], unifying Assembly metadata/codecs, optional validated vendor
//! assemblies (`100..=199`), S-series explicit dispatch, and active `INT`/`REAL` I/O
//! mutual exclusion across MFC (`SENSORS = 1`) and EMFC (`SENSORS = 3`).

use devicenet_core::objects::write_value;
use devicenet_core::protocol::{
    IdentityStatus, attr as core_attr, can_id, class_id as core_class, service,
};
use devicenet_core::{
    CipError, ExplicitError, IoAssemblyMap, IoAssemblyPair, IoDirection, IoMapping,
    ObjectDictionary, ObjectPath, PredefinedConnection, Request, ResetKind, RoutedDictionary,
};

use crate::assembly::{
    AssemblyBinding, AssemblyLayout, VendorAssemblySpec, check_exact_len,
    decode_int_output_assembly, decode_real_output_assembly, encode_int_input_assembly,
    encode_int_output_image, encode_real_input_assembly, encode_real_output_image,
    resolve_input_layout, resolve_output_layout, standard_binding,
};
use crate::numeric::{DataType, NumericState};
use crate::protocol::{EMFC_SENSOR_INSTANCES, MFC_SENSOR_INSTANCES, attr, class_id};
use crate::standard::{
    ProfileKind, SupervisorEvent, SupervisorState, ensure_empty, ensure_output_writable,
};
use crate::{DeviceCapabilities, SemiconductorDevice, unsupported_instance};

#[derive(Clone, Copy)]
enum ResolvedAssembly {
    Standard(AssemblyLayout),
    Vendor(VendorAssemblySpec),
}

impl ResolvedAssembly {
    const fn direction(self) -> IoDirection {
        match self {
            Self::Standard(layout) => layout.direction(),
            Self::Vendor(spec) => spec.direction(),
        }
    }

    const fn is_output(self) -> bool {
        matches!(self.direction(), IoDirection::Consumed)
    }

    const fn byte_len_u16(self) -> u16 {
        match self {
            Self::Standard(layout) => layout.byte_len_u16(),
            Self::Vendor(spec) => spec.byte_len() as u16,
        }
    }
}

/// Shared CIP Semiconductor Flow Controller profile wrapper (`0x04` + `0x30..=0x34`).
///
/// Parametrized by a [`SemiconductorDevice`] implementation and the sensor instance count
/// (`1` for MFC, `3` for EMFC), with [`DeviceCapabilities`] locked immutably at construction,
/// so `devicenet-mfc` and `devicenet-emfc` become thin facades without duplicating Assembly
/// routing, Class `0` attributes, `Data_Type` persistence, `IoAssemblyMap`, or INT/REAL
/// mutual exclusion.
///
/// # Examples
///
/// Switching an active Poll connection to `REAL` assemblies synchronizes S-series
/// `Data_Type` (`Attr 3`) and blocks conflicting `INT` I/O connections until closed:
///
/// ```
/// # fn main() -> Result<(), devicenet_core::ExplicitError> {
/// use cip_semiconductor_objects::{
///     DataType, DeviceCapabilities, FlowControllerProfile, IntInputs, IntOutputCommand,
///     RealInputs, RealOutputCommand, SemiconductorDevice,
/// };
/// use devicenet_core::{CipError, IoAssemblyPair, ObjectDictionary, Request};
///
/// struct RealMfc {
///     flow: f32,
///     setpoint: f32,
/// }
///
/// impl SemiconductorDevice for RealMfc {
///     fn int_inputs(&self) -> Result<IntInputs, CipError> {
///         Ok(IntInputs::default())
///     }
///
///     fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
///         Ok(())
///     }
///
///     fn real_inputs(&self) -> Result<RealInputs, CipError> {
///         Ok(RealInputs {
///             flow: self.flow,
///             setpoint: self.setpoint,
///             ..RealInputs::default()
///         })
///     }
///
///     fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
///         if let Some(sp) = command.setpoint() {
///             self.setpoint = sp;
///         }
///         Ok(())
///     }
/// }
///
/// let mut profile = FlowControllerProfile::<_, 1>::new(
///     RealMfc {
///         flow: 12.5,
///         setpoint: 12.5,
///     },
///     DeviceCapabilities::mfc().with_real(),
/// );
/// let real_pair = IoAssemblyPair::new(Some(14), Some(19));
/// let int_pair = IoAssemblyPair::new(Some(2), Some(7));
/// profile.on_io_open(real_pair)?;
/// assert_eq!(profile.active_representation()?, DataType::Real);
/// assert_eq!(
///     profile.validate_io_assemblies(int_pair),
///     Err(CipError::ObjectStateConflict)
/// );
///
/// let mut out = [0u8; 8];
/// let len = profile.dispatch(Request::get_attribute(0x31, 1, 6), &mut out)?;
/// assert_eq!(&out[..len], &12.5f32.to_le_bytes());
///
/// profile.on_io_close(real_pair);
/// profile.validate_io_assemblies(int_pair)?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowControllerProfile<D, const SENSORS: u16> {
    device: D,
    capabilities: DeviceCapabilities,
    numeric: NumericState,
}

impl<D: SemiconductorDevice, const SENSORS: u16> FlowControllerProfile<D, SENSORS> {
    /// Wraps `device` in a shared flow controller profile handler with locked `capabilities`.
    ///
    /// Enforces at compile time that `SENSORS` is `1` (MFC) or `3` (EMFC).
    #[must_use]
    pub const fn new(device: D, capabilities: DeviceCapabilities) -> Self {
        const {
            assert!(
                SENSORS == MFC_SENSOR_INSTANCES || SENSORS == EMFC_SENSOR_INSTANCES,
                "FlowControllerProfile SENSORS must be 1 (MFC) or 3 (EMFC)"
            );
        }
        Self {
            device,
            capabilities,
            numeric: NumericState::new(),
        }
    }

    /// Returns the static [`ProfileKind`] corresponding to `SENSORS` (`1` = MFC, `3` = EMFC).
    #[must_use]
    pub const fn profile_kind() -> ProfileKind {
        if SENSORS == EMFC_SENSOR_INSTANCES {
            ProfileKind::Emfc
        } else {
            ProfileKind::Mfc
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

    /// Returns the immutable capability flags locked at construction.
    #[must_use]
    pub const fn capabilities(&self) -> DeviceCapabilities {
        self.capabilities
    }

    fn resolve_vendor_assembly(&self, instance: u16) -> Option<VendorAssemblySpec> {
        self.device
            .vendor_assemblies()
            .iter()
            .copied()
            .find(|spec| spec.instance() == instance)
    }

    fn resolve_binding(&self, pair: IoAssemblyPair) -> Result<AssemblyBinding, CipError> {
        let caps = self.capabilities;
        let profile = Self::profile_kind();
        let std_in = pair
            .produced
            .and_then(|id| resolve_input_layout(id, caps, profile));
        let std_out = pair.consumed.and_then(|id| resolve_output_layout(id, caps));
        let vendor_in = match pair.produced {
            Some(id) if std_in.is_none() => Some(
                self.resolve_vendor_assembly(id)
                    .filter(|spec| spec.direction() == IoDirection::Produced)
                    .ok_or(CipError::InvalidAttributeValue)?,
            ),
            _ => None,
        };
        let vendor_out = match pair.consumed {
            Some(id) if std_out.is_none() => Some(
                self.resolve_vendor_assembly(id)
                    .filter(|spec| spec.direction() == IoDirection::Consumed)
                    .ok_or(CipError::InvalidAttributeValue)?,
            ),
            _ => None,
        };
        if vendor_in.is_none() && vendor_out.is_none() {
            return standard_binding(pair, caps, profile);
        }

        let format = match (std_in, std_out) {
            (Some(i), Some(o)) => {
                if i.is_real() != o.is_real() {
                    return Err(CipError::InvalidAttributeValue);
                }
                Some(i.data_type())
            }
            (Some(layout), None) | (None, Some(layout)) => Some(layout.data_type()),
            // Pure-vendor pairs do not bind a standard INT/REAL numeric representation.
            (None, None) => None,
        };
        let produced = std_in
            .map(AssemblyLayout::endpoint)
            .or_else(|| vendor_in.map(VendorAssemblySpec::endpoint));
        let consumed = std_out
            .map(AssemblyLayout::endpoint)
            .or_else(|| vendor_out.map(VendorAssemblySpec::endpoint));

        Ok(AssemblyBinding {
            format,
            mapping: IoMapping::new(produced, consumed),
        })
    }

    /// Resolves and validates a Poll I/O `(produced, consumed)` assembly pair.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if either assembly ID is unsupported,
    /// has the wrong direction, or mixes `INT` and `REAL` assemblies.
    pub fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        Ok(self.resolve_binding(pair)?.mapping)
    }

    /// Resolves and validates an I/O assembly pair for a specific [`PredefinedConnection`].
    ///
    /// - [`PredefinedConnection::Explicit`] requires an empty pair (`produced: None`, `consumed: None`).
    /// - [`PredefinedConnection::BitStrobe`] enforces `produced <= 8` bytes and `consumed <= 1` byte
    ///   per `DeviceNet` Vol. 3 §3-5.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidParameter`] if `kind` constraints are violated.
    /// - Returns [`CipError::InvalidAttributeValue`] if any assembly ID is unsupported, reversed,
    ///   or mixes `INT` and `REAL`.
    pub fn predefined_mapping(
        &self,
        kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        match kind {
            PredefinedConnection::Explicit => {
                if !pair.is_empty() {
                    return Err(CipError::InvalidParameter);
                }
                Ok(IoMapping::EMPTY)
            }
            PredefinedConnection::BitStrobe => {
                let mapping = self.poll_mapping(pair)?;
                if mapping
                    .produced
                    .is_some_and(|ep| usize::from(ep.size()) > can_id::MAX_DLC)
                    || mapping.consumed.is_some_and(|ep| ep.size() > 1)
                {
                    return Err(CipError::InvalidParameter);
                }
                Ok(mapping)
            }
            PredefinedConnection::Poll
            | PredefinedConnection::MulticastPoll
            | PredefinedConnection::ChangeOfState
            | PredefinedConnection::Cyclic => self.poll_mapping(pair),
        }
    }

    /// Resolves the byte width of an I/O assembly endpoint for `direction` without requiring
    /// the opposite direction to match yet.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if `instance` is not a supported assembly
    /// for `direction` under this profile's capabilities.
    pub fn resolve_io_assembly_size(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Result<usize, CipError> {
        let caps = self.capabilities;
        let std_len = match direction {
            IoDirection::Produced => resolve_input_layout(instance, caps, Self::profile_kind()),
            IoDirection::Consumed => resolve_output_layout(instance, caps),
        }
        .map(AssemblyLayout::byte_len);
        if let Some(len) = std_len {
            return Ok(len);
        }
        self.resolve_vendor_assembly(instance)
            .filter(|spec| spec.direction() == direction)
            .map(VendorAssemblySpec::byte_len_usize)
            .ok_or(CipError::InvalidAttributeValue)
    }

    /// Computes the device-wide coherent numeric representation (`INT` vs `REAL`).
    ///
    /// # Errors
    ///
    /// Propagates any error encountered while probing per-instance `Data_Type` slots.
    pub fn active_representation(&mut self) -> Result<DataType, CipError> {
        self.numeric
            .active_representation(&self.device, self.capabilities, Self::profile_kind())
    }

    /// Opens an I/O connection using `pair`, enforcing INT/REAL exclusion for standard endpoints.
    ///
    /// Pure-vendor and empty pairs increment the open-connection guard without altering
    /// S-series `Data_Type` slots or locking `INT`/`REAL`.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::InvalidAttributeValue`] if the assembly pair is invalid.
    /// - Returns [`CipError::ObjectStateConflict`] if an active standard I/O connection uses
    ///   the opposite numeric representation.
    /// - Propagates non-optional persistence errors (such as [`CipError::StoreOperationFailure`])
    ///   when synchronizing S-series `Data_Type` attributes fails.
    pub fn on_io_open(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        let binding = self.resolve_binding(pair)?;
        self.numeric.validate_io_open(binding)?;
        if let Some(fmt) = binding.format {
            self.numeric.sync_nv_for_io_open(
                &mut self.device,
                self.capabilities,
                Self::profile_kind(),
                fmt,
            )?;
        }
        self.numeric.on_io_open(binding)?;
        self.device.supervisor_event(SupervisorEvent::IoOpened);
        Ok(())
    }

    /// Closes an active I/O connection, releasing the INT/REAL lock when the last standard
    /// connection closes.
    pub fn on_io_close(&mut self, pair: IoAssemblyPair) {
        let was_open = self.numeric.has_io();
        let format = self.resolve_binding(pair).ok().and_then(|b| b.format);
        self.numeric.on_io_close(format);
        if was_open && !self.numeric.has_io() {
            self.device.supervisor_event(SupervisorEvent::IoClosed);
        }
    }

    fn read_vendor_image(
        &self,
        spec: VendorAssemblySpec,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        let expected = spec.byte_len_usize();
        let buf = output
            .get_mut(..expected)
            .ok_or(CipError::ReplyDataTooLarge)?;
        let len = self.device.read_vendor_assembly(spec.instance(), buf)?;
        if len != expected {
            return Err(CipError::ResourceUnavailable);
        }
        Ok(len)
    }

    fn read_standard_input(
        &self,
        layout: AssemblyLayout,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        if layout.is_real() {
            let inputs = self.device.real_inputs()?;
            encode_real_input_assembly(layout, &inputs, output)
        } else {
            let inputs = self.device.int_inputs()?;
            encode_int_input_assembly(layout, &inputs, output)
        }
    }

    fn write_resolved_output(
        &mut self,
        resolved: ResolvedAssembly,
        data: &[u8],
    ) -> Result<(), CipError> {
        match resolved {
            ResolvedAssembly::Standard(layout) => {
                if !layout.is_output() {
                    return Err(CipError::AttributeNotSettable);
                }
                if let Some(active) = self.numeric.active_io_format()
                    && layout.data_type() != active
                {
                    return Err(CipError::ObjectStateConflict);
                }
                if layout.is_real() {
                    let command = decode_real_output_assembly(layout, data)?;
                    ensure_output_writable(&self.device)?;
                    self.device.apply_real_outputs(command)
                } else {
                    let command = decode_int_output_assembly(layout, data)?;
                    ensure_output_writable(&self.device)?;
                    self.device.apply_int_outputs(command)
                }
            }
            ResolvedAssembly::Vendor(spec) => {
                if spec.direction() != IoDirection::Consumed {
                    return Err(CipError::AttributeNotSettable);
                }
                check_exact_len(data.len(), spec.byte_len_usize())?;
                ensure_output_writable(&self.device)?;
                self.device.write_vendor_assembly(spec.instance(), data)
            }
        }
    }

    /// Encodes a supported input assembly (`2`, `6`, `14`, `18`, `21`, `23`, or vendor `100..=199`)
    /// into `output`.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::AttributeNotGettable`] if `instance` is an output assembly.
    /// - Returns [`CipError::ObjectDoesNotExist`] / [`CipError::AttributeNotSupported`] if
    ///   `instance` is unknown.
    /// - Returns [`CipError::ReplyDataTooLarge`] if `output` is too small.
    /// - Returns [`CipError::InvalidAttributeValue`] if a `REAL` input field is non-finite.
    pub fn read_input_assembly(&self, instance: u16, output: &mut [u8]) -> Result<usize, CipError> {
        let Some(resolved) = self.resolve_any_assembly(instance) else {
            return Err(unsupported_instance(instance));
        };
        if resolved.is_output() {
            return Err(CipError::AttributeNotGettable);
        }
        match resolved {
            ResolvedAssembly::Standard(layout) => self.read_standard_input(layout, output),
            ResolvedAssembly::Vendor(spec) => self.read_vendor_image(spec, output),
        }
    }

    /// Decodes and applies a supported output assembly (`7`, `8`, `19`, `20`, or vendor `100..=199`),
    /// enforcing Supervisor writability and active I/O representation coherence.
    ///
    /// # Errors
    ///
    /// - Returns [`CipError::AttributeNotSettable`] if `instance` is an input assembly.
    /// - Returns [`CipError::ObjectDoesNotExist`] if `instance` is unsupported.
    /// - Returns [`CipError::ObjectStateConflict`] if an active standard I/O connection uses
    ///   the opposite representation.
    /// - Returns [`CipError::DeviceStateConflict`] if the supervisor state disallows writes.
    /// - Returns [`CipError::NotEnoughData`], [`CipError::TooMuchData`], or
    ///   [`CipError::InvalidAttributeValue`] if `data` is malformed.
    pub fn write_output_assembly(&mut self, instance: u16, data: &[u8]) -> Result<(), CipError> {
        let Some(resolved) = self.resolve_any_assembly(instance) else {
            return Err(unsupported_instance(instance));
        };
        self.write_resolved_output(resolved, data)
    }

    fn assembly_stats(&self) -> (u16, u16) {
        let caps = self.capabilities;
        let profile = Self::profile_kind();
        let mut count = 0u16;
        let mut max_id = 0u16;

        for layout in AssemblyLayout::ALL {
            if layout.is_supported(caps, profile) {
                count = count.saturating_add(1);
                max_id = max_id.max(layout.instance());
            }
        }

        // Deduplicate vendor assembly IDs (`100..=199`, 100 possible values) with a 128-bit mask.
        let mut seen_vendor = [0u64; 2];
        for spec in self.device.vendor_assemblies() {
            let offset = usize::from(spec.instance() - VendorAssemblySpec::MIN_INSTANCE);
            let word = offset / 64;
            let bit = 1u64 << (offset % 64);
            if let Some(slot) = seen_vendor.get_mut(word)
                && (*slot & bit) == 0
            {
                *slot |= bit;
                count = count.saturating_add(1);
                max_id = max_id.max(spec.instance());
            }
        }

        (max_id, count)
    }

    fn s_series_instance_exists(&self, class: u16, instance: u16) -> bool {
        match class {
            class_id::SUPERVISOR | class_id::CONTROLLER => instance <= 1,
            class_id::SENSOR => instance <= SENSORS,
            class_id::ACTUATOR => self.capabilities.supports_actuator() && instance <= 1,
            class_id::GAS_CALIBRATION => {
                self.capabilities.supports_gas_calibration()
                    && (instance == 0
                        || crate::standard::ensure_gas_calibration_instance(&self.device, instance)
                            .is_ok())
            }
            _ => false,
        }
    }

    fn resolve_any_assembly(&self, instance: u16) -> Option<ResolvedAssembly> {
        let caps = self.capabilities;
        resolve_input_layout(instance, caps, Self::profile_kind())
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
        if layout.is_real() {
            let inputs = self.device.real_inputs()?;
            encode_real_output_image(layout, inputs.setpoint, inputs.override_mode, output)
        } else {
            let inputs = self.device.int_inputs()?;
            encode_int_output_image(layout, inputs.setpoint, inputs.override_mode, output)
        }
    }

    fn dispatch_assembly_class0(
        &self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        if request.service != service::GET_ATTRIBUTE_SINGLE {
            return Err(CipError::ServiceNotSupported);
        }
        ensure_empty(request.data)?;
        let attr_id = request
            .path
            .attribute
            .ok_or(CipError::PathDestinationUnknown)?;
        let (max_inst, num_inst) = self.assembly_stats();
        let val = match attr_id {
            core_attr::CLASS_REVISION => attr::ASSEMBLY_CLASS_REVISION,
            core_attr::CLASS_MAX_INSTANCE => max_inst,
            core_attr::CLASS_NUM_INSTANCES => num_inst,
            _ => return Err(CipError::AttributeNotSupported),
        };
        write_value(output, &val.to_le_bytes())
    }

    fn dispatch_assembly(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        if request.path.instance == 0 {
            return self.dispatch_assembly_class0(request, output);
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

        let attr_id = request
            .path
            .attribute
            .ok_or(CipError::PathDestinationUnknown)?;

        match request.service {
            service::GET_ATTRIBUTE_SINGLE => {
                ensure_empty(request.data)?;
                match attr_id {
                    core_attr::assembly::DATA => match resolved {
                        ResolvedAssembly::Standard(layout) => {
                            if layout.is_output() {
                                self.read_output_image(layout, output)
                            } else {
                                self.read_standard_input(layout, output)
                            }
                        }
                        ResolvedAssembly::Vendor(spec) => self.read_vendor_image(spec, output),
                    },
                    core_attr::assembly::SIZE => {
                        write_value(output, &resolved.byte_len_u16().to_le_bytes())
                    }
                    _ => Err(CipError::AttributeNotSupported),
                }
            }
            service::SET_ATTRIBUTE_SINGLE => match attr_id {
                core_attr::assembly::DATA => {
                    self.write_resolved_output(resolved, request.data)?;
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
        Self::resolve_io_assembly_size(self, instance, direction)
    }

    fn validate_io_assemblies(&self, pair: IoAssemblyPair) -> Result<(), CipError> {
        let binding = self.resolve_binding(pair)?;
        self.numeric.validate_io_open(binding)
    }

    fn io_data_received(&mut self) {
        self.device
            .supervisor_event(SupervisorEvent::IoDataReceived);
    }

    fn io_connection_opened(&mut self, pair: IoAssemblyPair) {
        // `validate_io_assemblies` guards openings; ignore NV sync errors on infallible trait method.
        self.on_io_open(pair).ok();
    }

    fn try_io_connection_opened(&mut self, pair: IoAssemblyPair) -> Result<(), CipError> {
        self.on_io_open(pair)
    }

    fn io_connection_closed(&mut self, pair: IoAssemblyPair) {
        self.on_io_close(pair);
    }

    fn product_name(&self) -> &str {
        self.device.product_name()
    }

    fn identity_status(&self) -> IdentityStatus {
        match self.device.supervisor_state() {
            Ok(SupervisorState::SelfTestException | SupervisorState::Abort) => {
                IdentityStatus::MAJOR_RECOVERABLE_FAULT
            }
            Ok(SupervisorState::CriticalFault) => IdentityStatus::MAJOR_UNRECOVERABLE_FAULT,
            _ => IdentityStatus::EMPTY,
        }
    }

    fn reset_application(&mut self, kind: ResetKind) {
        self.try_reset_application(kind).ok();
    }

    fn try_reset_application(&mut self, kind: ResetKind) -> Result<(), CipError> {
        self.numeric.try_reset(
            &mut self.device,
            self.capabilities,
            Self::profile_kind(),
            kind,
        )
    }

    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        visit(core_class::ASSEMBLY);
        visit(class_id::SUPERVISOR);
        visit(class_id::SENSOR);
        if self.capabilities.supports_actuator() {
            visit(class_id::ACTUATOR);
        }
        visit(class_id::CONTROLLER);
        if self.capabilities.supports_gas_calibration() {
            visit(class_id::GAS_CALIBRATION);
        }
    }

    fn claims_extension(&self, path: ObjectPath, service: u8) -> bool {
        let _ = service;
        let is_vendor_attr =
            matches!(path.attribute, Some(attr) if attr >= crate::standard::VENDOR_ATTR_START);
        match path.class {
            core_class::ASSEMBLY => {
                if !is_vendor_attr {
                    return true;
                }
                path.instance != 0 && self.resolve_any_assembly(path.instance).is_none()
            }
            class_id::SUPERVISOR
            | class_id::SENSOR
            | class_id::ACTUATOR
            | class_id::CONTROLLER
            | class_id::GAS_CALIBRATION => {
                if !is_vendor_attr {
                    return true;
                }
                !self.s_series_instance_exists(path.class, path.instance)
            }
            _ => false,
        }
    }

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let len = if request.path.class == core_class::ASSEMBLY {
            self.dispatch_assembly(request, output)?
        } else {
            self.numeric.dispatch_s_series(
                &mut self.device,
                self.capabilities,
                Self::profile_kind(),
                request,
                output,
            )?
        };
        Ok(len)
    }
}

impl<D: SemiconductorDevice, const SENSORS: u16> IoAssemblyMap
    for FlowControllerProfile<D, SENSORS>
{
    fn poll_mapping(&self, pair: IoAssemblyPair) -> Result<IoMapping, CipError> {
        Self::poll_mapping(self, pair)
    }

    fn predefined_mapping(
        &self,
        kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<IoMapping, CipError> {
        Self::predefined_mapping(self, kind, pair)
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
    use crate::{
        ExceptionStatus, IntInputs, IntOutputCommand, IntUpstream, RealInputs, RealOutputCommand,
        RealUpstream, StandardValue, SupervisorCommand, SupervisorEvent, ValveOverride,
    };

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<FlowControllerProfile<DummyController, 1>>();
        assert_send_sync::<FlowControllerProfile<DummyController, 3>>();
    };

    #[derive(Clone)]
    struct DummyController {
        real_enabled: bool,
        state: SupervisorState,
        int_sp: i16,
        real_sp: f32,
        override_mode: ValveOverride,
        valve_int: i16,
        valve_real: f32,
        pressure: i16,
        temperature: i16,
        fail_int_read: bool,
        events: [Option<SupervisorEvent>; 4],
        event_count: usize,
        reset_seen: Option<ResetKind>,
    }

    impl DummyController {
        fn new(caps: DeviceCapabilities) -> Self {
            Self {
                real_enabled: caps.supports_real(),
                state: SupervisorState::Idle,
                int_sp: 100,
                real_sp: 10.5,
                override_mode: ValveOverride::Normal,
                valve_int: 250,
                valve_real: 25.0,
                pressure: 500,
                temperature: 295,
                fail_int_read: false,
                events: [None; 4],
                event_count: 0,
                reset_seen: None,
            }
        }
    }

    impl SemiconductorDevice for DummyController {
        #[expect(
            clippy::unnecessary_literal_bound,
            reason = "SemiconductorDevice::product_name borrows from self"
        )]
        fn product_name(&self) -> &str {
            "Test-MFC"
        }

        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            if self.fail_int_read {
                return Err(CipError::ResourceUnavailable);
            }
            Ok(IntInputs {
                status: ExceptionStatus::from_bits(0x03),
                flow: 99,
                setpoint: self.int_sp,
                valve: self.valve_int,
                override_mode: self.override_mode,
                upstream: Some(IntUpstream {
                    pressure: self.pressure,
                    temperature: self.temperature,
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
                self.valve_int = v;
            }
            Ok(())
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            if !self.real_enabled {
                return Err(CipError::AttributeNotSupported);
            }
            Ok(RealInputs {
                status: ExceptionStatus::from_bits(0x05),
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

        fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
            if !self.real_enabled {
                return Err(CipError::AttributeNotSupported);
            }
            if let Some(sp) = command.setpoint() {
                self.real_sp = sp;
            }
            if let Some(mode) = command.override_mode() {
                self.override_mode = mode;
            }
            if let Some(v) = command.valve() {
                self.valve_real = v;
            }
            Ok(())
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

        let caps = DeviceCapabilities::mfc();
        let mut basic = FlowControllerProfile::<_, 1>::new(DummyController::new(caps), caps);
        assert_eq!(
            basic.dispatch(Request::get_attribute(0x04, 0, 1), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 2);
        basic
            .dispatch(Request::get_attribute(0x04, 0, 2), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 19);
        basic
            .dispatch(Request::get_attribute(0x04, 0, 3), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 4);

        let int_only = DeviceCapabilities::mfc().without_real();
        let mut basic_int =
            FlowControllerProfile::<_, 1>::new(DummyController::new(int_only), int_only);
        basic_int
            .dispatch(Request::get_attribute(0x04, 0, 2), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 7);
        basic_int
            .dispatch(Request::get_attribute(0x04, 0, 3), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 2);

        let emfc_caps = DeviceCapabilities::emfc().with_real();
        let mut emfc =
            FlowControllerProfile::<_, 3>::new(DummyController::new(emfc_caps), emfc_caps);
        emfc.dispatch(Request::get_attribute(0x04, 0, 2), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 23);
        emfc.dispatch(Request::get_attribute(0x04, 0, 3), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 10);

        emfc.dispatch(Request::get_attribute(0x04, 23, 4), &mut out)
            .unwrap();
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 13);

        assert_eq!(
            emfc.dispatch(Request::set_attribute(0x04, 23, 4, &[13, 0]), &mut out),
            Err(ExplicitError::from(CipError::ServiceNotSupported))
        );
        assert_eq!(
            emfc.dispatch(Request::set_attribute(0x04, 20, 4, &[5, 0]), &mut out),
            Err(ExplicitError::from(CipError::AttributeNotSettable))
        );
    }

    #[test]
    fn io_mutual_exclusion_class_ids_and_predefined_explicit_precedence() {
        let caps = DeviceCapabilities::mfc_with_actuator().with_real();
        let mut mfc = FlowControllerProfile::<_, 1>::new(DummyController::new(caps), caps);
        let mut classes = [0u16; 8];
        let mut count = 0;
        mfc.for_each_class_id(&mut |id| {
            classes[count] = id;
            count += 1;
        });
        assert_eq!(&classes[..count], &[0x04, 0x30, 0x31, 0x32, 0x33]);

        // Predefined Explicit rejects unknown non-empty pairs with InvalidParameter first.
        assert_eq!(
            mfc.predefined_mapping(PredefinedConnection::Explicit, IoAssemblyPair::EMPTY),
            Ok(IoMapping::EMPTY)
        );
        assert_eq!(
            mfc.predefined_mapping(
                PredefinedConnection::Explicit,
                IoAssemblyPair::new(Some(999), None)
            ),
            Err(CipError::InvalidParameter)
        );
        assert_eq!(
            mfc.predefined_mapping(
                PredefinedConnection::BitStrobe,
                IoAssemblyPair::new(Some(18), None)
            ),
            Err(CipError::InvalidParameter)
        );
        assert_eq!(
            mfc.predefined_mapping(
                PredefinedConnection::BitStrobe,
                IoAssemblyPair::new(Some(2), Some(7))
            ),
            Err(CipError::InvalidParameter)
        );

        let int_pair = IoAssemblyPair::new(Some(2), Some(7));
        let real_pair = IoAssemblyPair::new(Some(14), Some(19));
        mfc.validate_io_assemblies(int_pair).unwrap();
        mfc.io_connection_opened(int_pair);

        assert_eq!(
            mfc.validate_io_assemblies(real_pair),
            Err(CipError::ObjectStateConflict)
        );
        mfc.validate_io_assemblies(IoAssemblyPair::new(Some(6), Some(8)))
            .unwrap();

        let mut out = [0u8; 8];
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(0x31, 1, 3, &[DataType::Real.as_u8()]),
                &mut out,
            ),
            Err(ExplicitError::from(CipError::ObjectStateConflict))
        );

        mfc.io_connection_closed(int_pair);
        mfc.validate_io_assemblies(real_pair).unwrap();
    }

    #[test]
    fn int_inputs_failure_propagates_to_explicit_and_assembly_reads() {
        let caps = DeviceCapabilities::mfc();
        let mut mfc = FlowControllerProfile::<_, 1>::new(DummyController::new(caps), caps);
        mfc.device_mut().fail_int_read = true;
        let mut out = [0u8; 8];

        assert_eq!(
            mfc.dispatch(Request::get_attribute(0x04, 2, 3), &mut out),
            Err(ExplicitError::from(CipError::ResourceUnavailable))
        );
        assert_eq!(
            mfc.dispatch(Request::get_attribute(0x31, 1, 6), &mut out),
            Err(ExplicitError::from(CipError::ResourceUnavailable))
        );
        assert_eq!(
            mfc.dispatch(Request::get_attribute(0x30, 1, 12), &mut out),
            Err(ExplicitError::from(CipError::ResourceUnavailable))
        );
    }

    #[test]
    fn supervisor_state_blocks_output_writes_when_faulted_or_aborted() {
        let caps = DeviceCapabilities::mfc_with_actuator();
        let mut mfc = FlowControllerProfile::<_, 1>::new(DummyController::new(caps), caps);
        let mut out = [0u8; 8];

        mfc.dispatch(
            Request::set_attribute(0x33, 1, 6, &500i16.to_le_bytes()),
            &mut out,
        )
        .unwrap();
        assert_eq!(mfc.device().int_sp, 500);

        mfc.device_mut().state = SupervisorState::Abort;
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(0x33, 1, 6, &600i16.to_le_bytes()),
                &mut out,
            ),
            Err(ExplicitError::from(CipError::DeviceStateConflict))
        );
        assert_eq!(
            mfc.dispatch(
                Request::set_attribute(0x04, 8, 3, &[1, 0x10, 0x00]),
                &mut out,
            ),
            Err(ExplicitError::from(CipError::DeviceStateConflict))
        );
        assert_eq!(
            mfc.identity_status(),
            IdentityStatus::MAJOR_RECOVERABLE_FAULT
        );

        mfc.device_mut().state = SupervisorState::Executing;
        mfc.dispatch(
            Request::set_attribute(0x04, 8, 3, &[ValveOverride::Open.as_u8(), 0x10, 0x00]),
            &mut out,
        )
        .unwrap();
        assert_eq!(mfc.device().override_mode, ValveOverride::Open);
        assert_eq!(mfc.device().int_sp, 0x0010);
    }

    #[test]
    fn emfc_atomic_upstream_assembly21_and_sensor2_sensor3() {
        let caps = DeviceCapabilities::emfc();
        let mut emfc = FlowControllerProfile::<_, 3>::new(DummyController::new(caps), caps);
        let mut out = [0u8; 16];

        let len = emfc
            .dispatch(Request::get_attribute(0x04, 21, 3), &mut out)
            .unwrap();
        assert_eq!(len, 7);
        assert_eq!(out[0], 0x03);
        assert_eq!(i16::from_le_bytes([out[1], out[2]]), 99);
        assert_eq!(i16::from_le_bytes([out[3], out[4]]), 500);
        assert_eq!(i16::from_le_bytes([out[5], out[6]]), 295);

        emfc.dispatch(Request::get_attribute(0x31, 2, 6), &mut out)
            .unwrap();
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 500);

        emfc.dispatch(Request::get_attribute(0x31, 3, 6), &mut out)
            .unwrap();
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 295);
    }

    #[test]
    fn real_output_assembly_readback_rejects_non_finite_setpoint() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut emfc = FlowControllerProfile::<_, 3>::new(DummyController::new(caps), caps);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            emfc.device_mut().real_sp = bad;
            for inst in [19u16, 20] {
                let mut out = [0xAA; 8];
                assert_eq!(
                    emfc.dispatch(Request::get_attribute(0x04, inst, 3), &mut out),
                    Err(ExplicitError::from(CipError::InvalidAttributeValue))
                );
                assert_eq!(out, [0xAA; 8]);
            }
        }
    }

    struct VendorApp {
        inner: DummyController,
        specs: [VendorAssemblySpec; 4],
        cmd_mode: u8,
        cmd_sp: f32,
        nv_datatype_writes: usize,
    }

    impl VendorApp {
        fn new() -> Self {
            let caps = DeviceCapabilities::emfc().with_real();
            Self {
                inner: DummyController::new(caps),
                specs: [
                    VendorAssemblySpec::try_new(0x64, IoDirection::Produced, 32).unwrap(),
                    VendorAssemblySpec::try_new(0x65, IoDirection::Consumed, 5).unwrap(),
                    VendorAssemblySpec::try_new(0x66, IoDirection::Produced, 20).unwrap(),
                    // Duplicate instance ID 0x64 must not double-count in Class 0 Num Instances.
                    VendorAssemblySpec::try_new(0x64, IoDirection::Produced, 32).unwrap(),
                ],
                cmd_mode: 0,
                cmd_sp: 0.0,
                nv_datatype_writes: 0,
            }
        }
    }

    impl SemiconductorDevice for VendorApp {
        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            self.inner.int_inputs()
        }

        fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
            self.inner.apply_int_outputs(command)
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            self.inner.real_inputs()
        }

        fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
            self.inner.apply_real_outputs(command)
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
                    for (idx, chunk) in output[..32].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let idx = u16::try_from(idx).expect("32-byte chunk count fits u16");
                        chunk.copy_from_slice(&(f32::from(idx) + 1.5).to_le_bytes());
                    }
                    Ok(32)
                }
                0x65 => {
                    output[0] = self.cmd_mode;
                    output[1..5].copy_from_slice(&self.cmd_sp.to_le_bytes());
                    Ok(5)
                }
                0x66 => {
                    for (idx, chunk) in output[..20].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let idx = u16::try_from(idx).expect("20-byte chunk count fits u16");
                        chunk.copy_from_slice(&(f32::from(idx) + 10.25).to_le_bytes());
                    }
                    Ok(20)
                }
                _ => Err(CipError::ObjectDoesNotExist),
            }
        }

        fn write_vendor_assembly(&mut self, instance: u16, data: &[u8]) -> Result<(), CipError> {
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

    #[test]
    fn vendor_assemblies_deduplicate_class0_and_support_read_write() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut emfc = FlowControllerProfile::<_, 3>::new(VendorApp::new(), caps);
        let mut out = [0u8; 64];

        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 0, 2), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 0x66);
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 0, 3), &mut out),
            Ok(2)
        );
        // 10 standard + 3 distinct vendor (duplicate 0x64 ignored) = 13.
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 13);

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
            emfc.dispatch(Request::get_attribute(0x04, 0x64, 4), &mut out),
            Ok(2)
        );
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 32);
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x04, 0x64, 3), &mut out),
            Ok(32)
        );
        assert_eq!(
            f32::from_le_bytes([out[0], out[1], out[2], out[3]]).to_bits(),
            1.5f32.to_bits()
        );
        assert_eq!(
            f32::from_le_bytes([out[28], out[29], out[30], out[31]]).to_bits(),
            8.5f32.to_bits()
        );

        assert_eq!(
            emfc.dispatch(Request::set_attribute(0x04, 0x64, 3, &[0; 32]), &mut out),
            Err(ExplicitError::from(CipError::ServiceNotSupported))
        );
        let mut cmd = [0u8; 5];
        cmd[0] = 0x15;
        cmd[1..5].copy_from_slice(&42.25f32.to_le_bytes());
        assert_eq!(
            emfc.dispatch(Request::set_attribute(0x04, 0x65, 3, &cmd), &mut out),
            Ok(0)
        );
        assert_eq!(emfc.device().cmd_mode, 0x15);
        assert_eq!(emfc.device().cmd_sp.to_bits(), 42.25f32.to_bits());
    }

    #[test]
    fn pure_vendor_poll_preserves_int_datatype_and_allows_concurrent_standard_io() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut emfc = FlowControllerProfile::<_, 3>::new(VendorApp::new(), caps);
        let mut out = [0u8; 8];

        let vendor_pair = IoAssemblyPair::new(Some(0x64), Some(0x65));
        let int_cos = IoAssemblyPair::new(Some(2), None);
        let real_poll = IoAssemblyPair::new(Some(14), Some(19));

        let mapping = emfc.poll_mapping(vendor_pair).unwrap();
        assert_eq!(
            (
                mapping.produced.map(devicenet_core::AssemblyEndpoint::size),
                mapping.consumed.map(devicenet_core::AssemblyEndpoint::size),
            ),
            (Some(32), Some(5))
        );

        // Opening pure-vendor Poll on a REAL-capable device keeps RAM Data_Type = INT and skips NV writes.
        emfc.on_io_open(vendor_pair).unwrap();
        assert_eq!(emfc.device().nv_datatype_writes, 0);
        assert_eq!(emfc.active_representation(), Ok(DataType::Int));
        assert_eq!(
            emfc.dispatch(Request::get_attribute(0x31, 1, 3), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], DataType::Int.as_u8());

        // Concurrent standard INT connection succeeds, locks INT, then releases lock on close.
        emfc.validate_io_assemblies(int_cos).unwrap();
        emfc.on_io_open(int_cos).unwrap();
        assert_eq!(
            emfc.validate_io_assemblies(real_poll),
            Err(CipError::ObjectStateConflict)
        );
        emfc.on_io_close(int_cos);
        emfc.validate_io_assemblies(real_poll).unwrap();
        emfc.on_io_close(vendor_pair);

        // Mixed vendor + standard REAL 19 binds cleanly and syncs NV Data_Type.
        let mixed_pair = IoAssemblyPair::new(Some(0x64), Some(19));
        let mixed = emfc.poll_mapping(mixed_pair).unwrap();
        assert_eq!(
            (
                mixed.produced.map(devicenet_core::AssemblyEndpoint::size),
                mixed.consumed.map(devicenet_core::AssemblyEndpoint::size),
            ),
            (Some(32), Some(4))
        );
        emfc.on_io_open(mixed_pair).unwrap();
        assert_eq!(emfc.active_representation(), Ok(DataType::Real));
        assert!(
            emfc.device().nv_datatype_writes > 0,
            "standard endpoint must sync NV Data_Type"
        );
        emfc.on_io_close(mixed_pair);
    }

    #[test]
    fn try_io_connection_opened_and_try_reset_propagate_store_operation_failure() {
        struct NvFailDevice {
            inner: DummyController,
            fail_nv: bool,
        }

        impl SemiconductorDevice for NvFailDevice {
            fn int_inputs(&self) -> Result<IntInputs, CipError> {
                self.inner.int_inputs()
            }

            fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
                self.inner.apply_int_outputs(command)
            }

            fn real_inputs(&self) -> Result<RealInputs, CipError> {
                self.inner.real_inputs()
            }

            fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
                self.inner.apply_real_outputs(command)
            }

            fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
                self.inner.supervisor_state()
            }

            fn supervisor_event(&mut self, event: SupervisorEvent) {
                self.inner.supervisor_event(event);
            }

            fn write_standard(
                &mut self,
                path: ObjectPath,
                value: StandardValue,
            ) -> Result<(), CipError> {
                if path.attribute == Some(attr::sensor::DATA_TYPE) && self.fail_nv {
                    return Err(CipError::StoreOperationFailure);
                }
                self.inner.write_standard(path, value)
            }

            fn reset_application(&mut self, kind: ResetKind) {
                self.inner.reset_application(kind);
            }
        }

        let caps = DeviceCapabilities::emfc().with_real();
        let mut profile = FlowControllerProfile::<_, 3>::new(
            NvFailDevice {
                inner: DummyController::new(caps),
                fail_nv: true,
            },
            caps,
        );
        let real_pair = IoAssemblyPair::new(Some(14), Some(19));

        assert_eq!(
            profile.try_io_connection_opened(real_pair),
            Err(CipError::StoreOperationFailure)
        );
        assert_eq!(profile.device().inner.event_count, 0);
        // Since NV write failed before committing RAM lock, INT assembly remains valid.
        profile
            .validate_io_assemblies(IoAssemblyPair::new(Some(2), Some(7)))
            .unwrap();

        assert_eq!(
            profile.try_reset_application(ResetKind::RestoreDefaults),
            Err(CipError::StoreOperationFailure)
        );
        assert_eq!(
            profile.device().inner.reset_seen,
            Some(ResetKind::RestoreDefaults)
        );

        profile.device_mut().fail_nv = false;
        assert_eq!(profile.try_io_connection_opened(real_pair), Ok(()));
        assert_eq!(profile.active_representation(), Ok(DataType::Real));
        assert_eq!(
            profile.try_reset_application(ResetKind::RestoreDefaults),
            Ok(())
        );
        assert_eq!(profile.active_representation(), Ok(DataType::Int));
    }

    #[test]
    fn real_profile_dispatch_and_assembly_canonicalize_negative_zero() {
        struct NegZeroDevice;

        impl SemiconductorDevice for NegZeroDevice {
            fn int_inputs(&self) -> Result<IntInputs, CipError> {
                Ok(IntInputs::default())
            }

            fn apply_int_outputs(&mut self, _command: IntOutputCommand) -> Result<(), CipError> {
                Ok(())
            }

            fn real_inputs(&self) -> Result<RealInputs, CipError> {
                Ok(RealInputs {
                    status: ExceptionStatus::from_bits(0x01),
                    flow: -0.0,
                    setpoint: -0.0,
                    valve: -0.0,
                    override_mode: ValveOverride::Normal,
                    upstream: Some(RealUpstream {
                        pressure: -0.0,
                        temperature: -0.0,
                    }),
                })
            }
        }

        let caps = DeviceCapabilities::emfc().with_real();
        let mut profile = FlowControllerProfile::<_, 3>::new(NegZeroDevice, caps);
        let mut neg_img = [0u8; 16];
        let mut pos_img = [0u8; 16];

        let n1 = profile.read_input_assembly(18, &mut neg_img).unwrap();
        assert_eq!(n1, 14);
        assert_eq!(&neg_img[1..5], &0.0f32.to_le_bytes());
        assert_eq!(&neg_img[5..9], &0.0f32.to_le_bytes());
        assert_eq!(neg_img[9], ValveOverride::Normal.as_u8());
        assert_eq!(&neg_img[10..14], &0.0f32.to_le_bytes());

        let n2 = profile
            .dispatch(Request::get_attribute(0x04, 23, 3), &mut pos_img)
            .unwrap();
        assert_eq!(n2, 13);
        assert_eq!(&pos_img[1..5], &0.0f32.to_le_bytes());
        assert_eq!(&pos_img[5..9], &0.0f32.to_le_bytes());
        assert_eq!(&pos_img[9..13], &0.0f32.to_le_bytes());

        profile
            .dispatch(
                Request::set_attribute(0x31, 1, 3, &[DataType::Real.as_u8()]),
                &mut [],
            )
            .unwrap();
        let n3 = profile
            .dispatch(Request::get_attribute(0x31, 1, 6), &mut neg_img)
            .unwrap();
        assert_eq!(n3, 4);
        assert_eq!(&neg_img[..4], &0.0f32.to_le_bytes());
    }

    #[test]
    fn on_io_close_emits_io_closed_only_when_last_io_connection_closes() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut emfc = FlowControllerProfile::<_, 3>::new(DummyController::new(caps), caps);
        let pair1 = IoAssemblyPair::new(Some(14), Some(19));
        let pair2 = IoAssemblyPair::new(Some(18), None);

        emfc.io_connection_opened(pair1);
        emfc.io_connection_opened(pair2);
        assert_eq!(emfc.device().event_count, 2);

        // Closing the first I/O connection leaves pair2 active -> no IoClosed event yet.
        emfc.io_connection_closed(pair1);
        assert_eq!(emfc.device().event_count, 2);

        // Closing the final I/O connection transitions has_io() to false -> emits IoClosed.
        emfc.io_connection_closed(pair2);
        assert_eq!(emfc.device().event_count, 3);
        assert_eq!(emfc.device().events[2], Some(SupervisorEvent::IoClosed));
    }

    struct MidFailNvDevice {
        inner: DummyController,
        nv_formats: [u8; 5],
        fail_sensor2: bool,
        fail_rollback: bool,
        sensor1_writes: usize,
    }

    impl MidFailNvDevice {
        fn slot(class: u16, instance: u16) -> Option<usize> {
            match (class, instance) {
                (0x31, 1) => Some(0),
                (0x31, 2) => Some(1),
                (0x31, 3) => Some(2),
                (0x32, 1) => Some(3),
                (0x33, 1) => Some(4),
                _ => None,
            }
        }
    }

    impl SemiconductorDevice for MidFailNvDevice {
        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            self.inner.int_inputs()
        }

        fn apply_int_outputs(&mut self, command: IntOutputCommand) -> Result<(), CipError> {
            self.inner.apply_int_outputs(command)
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            self.inner.real_inputs()
        }

        fn apply_real_outputs(&mut self, command: RealOutputCommand) -> Result<(), CipError> {
            self.inner.apply_real_outputs(command)
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            self.inner.supervisor_state()
        }

        fn supervisor_event(&mut self, event: SupervisorEvent) {
            self.inner.supervisor_event(event);
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            if path.attribute == Some(attr::sensor::DATA_TYPE)
                && let Some(idx) = Self::slot(path.class, path.instance)
            {
                return Ok(StandardValue::Usint(self.nv_formats[idx]));
            }
            self.inner.read_standard(path)
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            if path.attribute == Some(attr::sensor::DATA_TYPE)
                && let (Some(idx), StandardValue::Usint(raw)) =
                    (Self::slot(path.class, path.instance), &value)
            {
                let raw = *raw;
                if idx == 1 && self.fail_sensor2 {
                    return Err(CipError::StoreOperationFailure);
                }
                if idx == 0 {
                    self.sensor1_writes += 1;
                    if self.fail_rollback && raw == DataType::Int.as_u8() {
                        return Err(CipError::StoreOperationFailure);
                    }
                }
                self.nv_formats[idx] = raw;
                return Ok(());
            }
            self.inner.write_standard(path, value)
        }
    }

    #[test]
    fn on_io_open_rolls_back_prior_nv_slots_on_mid_loop_failure() {
        let caps = DeviceCapabilities::emfc().with_real();
        let mut profile = FlowControllerProfile::<_, 3>::new(
            MidFailNvDevice {
                inner: DummyController::new(caps),
                nv_formats: [DataType::Int.as_u8(); 5],
                fail_sensor2: true,
                fail_rollback: false,
                sensor1_writes: 0,
            },
            caps,
        );
        let real_pair = IoAssemblyPair::new(Some(14), Some(19));

        assert_eq!(
            profile.on_io_open(real_pair),
            Err(CipError::StoreOperationFailure),
            "mid-loop NV write failure on 0x31/2/3 must abort on_io_open"
        );
        assert_eq!(
            profile.device().sensor1_writes,
            2,
            "0x31/1/3 must be written to REAL and then rolled back to INT"
        );
        assert_eq!(
            profile.device().nv_formats[0],
            DataType::Int.as_u8(),
            "0x31/1/3 must be rolled back to INT on the device"
        );
        assert_eq!(
            profile.device().inner.event_count,
            0,
            "failed on_io_open must not emit IoOpened"
        );
        assert_eq!(
            profile.active_representation(),
            Ok(DataType::Int),
            "active representation must remain INT after rollback"
        );

        let mut out = [0u8; 4];
        assert_eq!(
            profile.dispatch(Request::get_attribute(0x31, 1, 3), &mut out),
            Ok(1),
            "GET 0x31/1/3 must succeed after rollback"
        );
        assert_eq!(
            out[0],
            DataType::Int.as_u8(),
            "GET 0x31/1/3 must report INT after rollback"
        );

        // If rollback itself fails, cache for 0x31/1/3 must be invalidated instead of staying stale.
        profile.device_mut().fail_rollback = true;
        assert_eq!(
            profile.on_io_open(real_pair),
            Err(CipError::StoreOperationFailure),
            "mid-loop NV failure still returns StoreOperationFailure when rollback fails"
        );
        assert_eq!(
            profile.device().nv_formats[0],
            DataType::Real.as_u8(),
            "failed rollback leaves 0x31/1/3 at REAL in NV"
        );
        assert_eq!(
            profile.dispatch(Request::get_attribute(0x31, 1, 3), &mut out),
            Ok(1),
            "GET 0x31/1/3 must re-probe NV after failed rollback"
        );
        assert_eq!(
            out[0],
            DataType::Real.as_u8(),
            "invalidated cache must observe true NV REAL value rather than stale INT"
        );
    }
}
