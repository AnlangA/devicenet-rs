//! Assembly class backend for MFC and EMFC (Vol. 1 Ed. 3.37 §§5A-5, 6-29.4, 6-39.7).
//! The shared class owns service and attribute validation. This backend supplies
//! supported layouts, one coherent process snapshot and the I/O write guards.

use crate::assembly::{
    AssemblyLayout, VendorAssemblySpec, check_exact_len, decode_int_output_assembly,
    decode_real_output_assembly, encode_int_input_assembly, encode_int_output_image,
    encode_real_input_assembly, encode_real_output_image, resolve_input_layout,
    resolve_output_layout,
};
use crate::standard::ensure_output_writable;
use crate::{SemiconductorDevice, unsupported_instance, visit_standard_assemblies};
use devicenet_core::classes::AssemblyBackend;
use devicenet_core::{CipError, ExplicitError, InstanceStats, IoDirection};

use super::FlowControllerProfile;

#[derive(Clone, Copy)]
pub(super) enum ResolvedAssembly {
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

pub(super) struct Backend;

impl<D: SemiconductorDevice, const SENSORS: u16> AssemblyBackend<FlowControllerProfile<D, SENSORS>>
    for Backend
{
    type Entry = ResolvedAssembly;

    fn stats(ctx: &FlowControllerProfile<D, SENSORS>) -> InstanceStats {
        ctx.assembly_stats()
    }

    fn resolve(ctx: &FlowControllerProfile<D, SENSORS>, instance: u16) -> Option<Self::Entry> {
        ctx.resolve_any_assembly(instance)
    }

    fn direction(entry: &Self::Entry) -> IoDirection {
        entry.direction()
    }

    fn size(entry: &Self::Entry) -> u16 {
        entry.byte_len_u16()
    }

    fn read(
        ctx: &FlowControllerProfile<D, SENSORS>,
        entry: Self::Entry,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Ok(ctx.read_resolved(entry, output)?)
    }

    fn write(
        ctx: &mut FlowControllerProfile<D, SENSORS>,
        entry: Self::Entry,
        data: &[u8],
    ) -> Result<(), ExplicitError> {
        Ok(ctx.write_resolved_output(entry, data)?)
    }
}

impl<D: SemiconductorDevice, const SENSORS: u16> FlowControllerProfile<D, SENSORS> {
    fn read_resolved(&self, entry: ResolvedAssembly, output: &mut [u8]) -> Result<usize, CipError> {
        match entry {
            ResolvedAssembly::Standard(layout) if layout.is_output() => {
                self.read_output_image(layout, output)
            }
            ResolvedAssembly::Standard(layout) => self.read_standard_input(layout, output),
            ResolvedAssembly::Vendor(spec) => self.read_vendor_image(spec, output),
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
        self.read_resolved(resolved, output)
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

    fn assembly_stats(&self) -> InstanceStats {
        let caps = self.capabilities;
        let profile = Self::profile_kind();
        let mut count = 0u16;
        let mut max_id = 0u16;

        visit_standard_assemblies(caps, profile, &mut |layout| {
            count = count.saturating_add(1);
            max_id = max_id.max(layout.instance());
        });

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

        InstanceStats { max: max_id, count }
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
}
