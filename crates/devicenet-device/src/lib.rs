#![no_std]
#![forbid(unsafe_code)]

//! Synchronous DeviceNet server. The application supplies its object dictionary and clock.
//! Predefined explicit connections use 8/8 addresses. Dynamic UCMM connections
//! can negotiate any of the four DeviceNet short message-body formats.

mod capabilities;
#[cfg(all(
    any(feature = "group2-only", feature = "ucmm"),
    any(feature = "cos", feature = "cyclic")
))]
mod cos_cyclic;
mod objects;
mod persistence;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
mod poll;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
mod predefined;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
mod predefined_commands;
mod transport;

use core::mem::MaybeUninit;
use devicenet_core::NetworkAccess as Network;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::{ExplicitError, ObjectPath};
use devicenet_core::{
    CanFrame, CipError, MacId, Node, ObjectDictionary, Request, TaggedNode,
};
use objects::{GET, SET, read_only, write_value};
use persistence::BUS_OFF_INTERRUPT;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use predefined::{Bindings, PredefinedSet};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use transport::{ExplicitPortState, ReplyRoute};
use transport::Transport;

pub use capabilities::{PredefinedCapability, PredefinedConnection};
pub use devicenet_core::{BaudRate, Identity, NetworkState, ReceiveBusy, ResetKind};
pub use persistence::{NoStorage, NonvolatileStore};

/// Network personality selected per instance from the compiled capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeviceMode {
    #[cfg_attr(not(any(feature = "group2-only", feature = "ucmm")), default)]
    Local,
    #[cfg(feature = "group2-only")]
    #[default]
    Group2Only,
    #[cfg(feature = "ucmm")]
    #[cfg_attr(not(feature = "group2-only"), default)]
    Ucmm,
}

/// Unified static configuration for constructing a [`Device`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeviceConfig {
    pub mac: MacId,
    pub baud_rate: BaudRate,
    pub identity: Identity,
    pub mode: DeviceMode,
    /// Bitmask of UCMM short message body formats (bits 0..=3, default `0x01` = 8/8).
    pub ucmm_body_formats: u8,
    /// COS sampling interval in milliseconds (default `1`; `0` = sample on notify/heartbeat only).
    pub cos_sample_period_ms: u64,
}

impl DeviceConfig {
    pub const fn new(mac: MacId, identity: Identity) -> Self {
        Self {
            mac,
            baud_rate: BaudRate::Baud125k,
            identity,
            mode: default_device_mode(),
            ucmm_body_formats: 0x01,
            cos_sample_period_ms: 1,
        }
    }

    pub const fn with_mode(mut self, mode: DeviceMode) -> Self {
        self.mode = mode;
        self
    }

    pub const fn with_baud_rate(mut self, baud_rate: BaudRate) -> Self {
        self.baud_rate = baud_rate;
        self
    }

    pub const fn with_ucmm_body_formats(mut self, mask: u8) -> Self {
        self.ucmm_body_formats = mask;
        self
    }

    pub const fn with_cos_sample_period_ms(mut self, period_ms: u64) -> Self {
        self.cos_sample_period_ms = period_ms;
        self
    }
}

const fn default_device_mode() -> DeviceMode {
    #[cfg(feature = "group2-only")]
    {
        DeviceMode::Group2Only
    }
    #[cfg(all(not(feature = "group2-only"), feature = "ucmm"))]
    {
        DeviceMode::Ucmm
    }
    #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
    {
        DeviceMode::Local
    }
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[derive(Clone, Copy, Eq, PartialEq)]
enum ExplicitPort {
    Unconnected,
    Predefined,
    #[cfg(feature = "ucmm")]
    Dynamic(u8),
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
impl ExplicitPort {
    fn format(self) -> u8 {
        match self {
            Self::Predefined | Self::Unconnected => 0,
            #[cfg(feature = "ucmm")]
            Self::Dynamic(format) => format,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TxSource {
    Reply,
    Predefined,
    #[cfg(feature = "ucmm")]
    Ucmm,
    Network,
    Producer,
}

/// Device-produced input and device-consumed output Assembly instances.
/// Each direction uses its negotiated size to select raw or fragmented I/O.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PollConfig {
    pub input_instance: u16,
    pub output_instance: u16,
    pub input_size: u8,
    pub output_size: u8,
}

/// Resolves a produced/consumed Assembly pair supported by this dictionary.
/// The mapping uses the same layouts as dispatch and does not sample or write
/// process data. Unknown instances and reversed directions must be rejected.
pub trait PollAssemblyMap: ObjectDictionary {
    fn poll_config(
        &self,
        input_instance: u16,
        output_instance: u16,
    ) -> Result<PollConfig, CipError>;
    fn predefined_config(
        &self,
        _kind: PredefinedConnection,
        input: u16,
        output: u16,
    ) -> Result<PollConfig, CipError> {
        self.poll_config(input, output)
    }
}

/// Extending a profile retains the Poll mappings owned by its base dictionary.
impl<B: PollAssemblyMap + devicenet_core::RoutedDictionary, E: devicenet_core::RoutedDictionary>
    PollAssemblyMap for devicenet_core::ExtendedDictionary<B, E>
{
    fn poll_config(
        &self,
        input_instance: u16,
        output_instance: u16,
    ) -> Result<PollConfig, CipError> {
        self.base.poll_config(input_instance, output_instance)
    }
    fn predefined_config(
        &self,
        kind: PredefinedConnection,
        input: u16,
        output: u16,
    ) -> Result<PollConfig, CipError> {
        self.base.predefined_config(kind, input, output)
    }
}

pub struct Device<D, S = NoStorage, const EXP_CAP: usize = 64, const IO_CAP: usize = 16> {
    mac: MacId,
    baud_rate: BaudRate,
    identity: Identity,
    transport: Transport<EXP_CAP, IO_CAP>,
    dictionary: D,
    store: Option<S>,
    restart_on_bus_off: bool,
    bus_off_counter: u8,
    reset_after_reply: Option<ResetKind>,
    tx_generation: u32,
    head_tx: Option<TxSource>,
    network: Network,
    reply: Option<CanFrame>,
    now: u64,
}

impl<D: ObjectDictionary, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    Device<D, S, EXP_CAP, IO_CAP>
{
    /// Constructs a DeviceNet server with compile-time static capacities.
    pub fn new(config: DeviceConfig, dictionary: D) -> Self {
        const {
            assert!(EXP_CAP >= 7 && EXP_CAP <= u16::MAX as usize);
            assert!(IO_CAP >= 16 && IO_CAP <= 255);
        }
        let mut device = Self {
            mac: config.mac,
            baud_rate: config.baud_rate,
            identity: config.identity,
            transport: Transport::empty(config.mode),
            dictionary,
            store: None,
            restart_on_bus_off: false,
            bus_off_counter: 0,
            reset_after_reply: None,
            tx_generation: 1,
            head_tx: None,
            network: Network::awaiting_identity(config.mac),
            reply: None,
            now: 0,
        };
        device.finish_init(config);
        device
    }

    /// Initializes a `Device` directly into caller-owned `MaybeUninit` storage
    /// to avoid large stack temporaries on Cortex-M4 targets.
    pub fn init_in_place(
        slot: &mut MaybeUninit<Self>,
        config: DeviceConfig,
        dictionary: D,
    ) -> &mut Self {
        const {
            assert!(EXP_CAP >= 7 && EXP_CAP <= u16::MAX as usize);
            assert!(IO_CAP >= 16 && IO_CAP <= 255);
        }
        let device = slot.write(Self {
            mac: config.mac,
            baud_rate: config.baud_rate,
            identity: config.identity,
            transport: Transport::empty(config.mode),
            dictionary,
            store: None,
            restart_on_bus_off: false,
            bus_off_counter: 0,
            reset_after_reply: None,
            tx_generation: 1,
            head_tx: None,
            network: Network::awaiting_identity(config.mac),
            reply: None,
            now: 0,
        });
        device.finish_init(config);
        device
    }

    fn finish_init(&mut self, config: DeviceConfig) {
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        if let Some(predefined) = self.transport.predefined_mut() {
            predefined.set_cos_sample_period_ms(config.cos_sample_period_ms, 0);
        }
        #[cfg(feature = "ucmm")]
        if let Transport::Ucmm(u) = &mut self.transport {
            let mask = config.ucmm_body_formats & 0x0f;
            if mask != 0 {
                let _ = u.ucmm.set_body_formats(mask);
            }
        }
        if self.mode() != DeviceMode::Local {
            self.network
                .set_identity(config.identity.vendor_id, config.identity.serial_number);
        }
        self.refresh_tx_head();
    }

    /// Activates optional nonvolatile attributes after loading their persisted values.
    /// Must be called at most once before the node reaches `Online` or `CommunicationFault`.
    pub fn bind_storage(&mut self, mut store: S) -> Result<(), CipError> {
        if self.store.is_some()
            || matches!(
                self.state(),
                NetworkState::Online | NetworkState::CommunicationFault
            )
        {
            return Err(CipError::ObjectStateConflict);
        }
        let mut byte = [0];
        let restart = match store.load(BUS_OFF_INTERRUPT, &mut byte)? {
            None => false,
            Some(1) if byte[0] <= 1 => byte[0] == 1,
            _ => return Err(CipError::StoreOperationFailure),
        };
        self.restart_on_bus_off = restart;
        self.store = Some(store);
        Ok(())
    }

    pub fn has_storage(&self) -> bool {
        self.store.is_some()
    }

    pub fn mac(&self) -> MacId {
        self.mac
    }

    pub fn baud_rate(&self) -> BaudRate {
        self.baud_rate
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub fn state(&self) -> NetworkState {
        self.network.state()
    }

    pub fn mode(&self) -> DeviceMode {
        self.transport.mode()
    }

    pub fn bus_off_counter(&self) -> u8 {
        self.bus_off_counter
    }

    pub fn dictionary(&self) -> &D {
        &self.dictionary
    }

    pub fn dictionary_mut(&mut self) -> &mut D {
        &mut self.dictionary
    }

    /// Selects the formats offered for new dynamic UCMM connections (Vol. 3 Table 2-7.4).
    /// Bits 0–3 select 8/8, 8/16, 16/16 and 16/8. Default is bit 0.
    pub fn set_ucmm_body_formats(&mut self, mask: u8) -> Result<(), CipError> {
        #[cfg(feature = "ucmm")]
        if let Transport::Ucmm(u) = &mut self.transport {
            return u.ucmm.set_body_formats(mask);
        }
        let _ = mask;
        Err(CipError::ServiceNotSupported)
    }

    /// Updates the COS sampling period in milliseconds (`0` = sample on `notify_cos_dirty()` or heartbeat).
    pub fn set_cos_sample_period_ms(&mut self, period_ms: u64) {
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        if let Some(predefined) = self.transport.predefined_mut() {
            predefined.set_cos_sample_period_ms(period_ms, self.now);
        }
        let _ = period_ms;
    }

    /// Notifies an established Change-of-State producer that application inputs changed.
    pub fn notify_cos_dirty(&mut self) {
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        if let Some(predefined) = self.transport.predefined_mut() {
            predefined.mark_cos_dirty();
            self.synchronize_io();
            self.refresh_tx_head();
        }
    }

    /// Takes the latched Acknowledge Handler Retry Limit Reached event (Vol. 1 Table 5A-31.7).
    pub fn take_retry_limit_reached(&mut self) -> bool {
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        if let Some(predefined) = self.transport.predefined_mut() {
            return predefined.take_retry_limit_reached();
        }
        false
    }

    /// Configure a predefined endpoint before it has been allocated.
    pub fn configure_predefined(
        &mut self,
        kind: PredefinedConnection,
        mapping: PollConfig,
    ) -> Result<(), CipError> {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if let Some(predefined) = self.transport.predefined_mut() {
            return predefined.configure(kind, mapping);
        }
        let _ = (kind, mapping);
        Err(CipError::ServiceNotSupported)
    }

    pub fn select_predefined(
        &mut self,
        kind: PredefinedConnection,
        input: u16,
        output: u16,
    ) -> Result<(), CipError>
    where
        D: PollAssemblyMap,
    {
        let map = self.dictionary.predefined_config(kind, input, output)?;
        if (map.input_instance, map.output_instance) != (input, output) {
            return Err(CipError::InvalidParameter);
        }
        self.configure_predefined(kind, map)
    }

    /// Binds manually described Poll Assembly Data endpoints before allocation.
    pub fn configure_poll(&mut self, config: PollConfig) -> Result<(), CipError> {
        self.configure_predefined(PredefinedConnection::Poll, config)
    }

    /// Binds an input/output pair with sizes and directions verified by the dictionary.
    pub fn select_poll(&mut self, input_instance: u16, output_instance: u16) -> Result<(), CipError>
    where
        D: PollAssemblyMap,
    {
        let config = self
            .dictionary
            .poll_config(input_instance, output_instance)?;
        if (config.input_instance, config.output_instance) != (input_instance, output_instance) {
            return Err(CipError::InvalidParameter);
        }
        self.configure_poll(config)
    }

    /// Binds optional Assembly images on the two COS/cyclic acknowledgement paths.
    pub fn configure_ack(&mut self, mapping: PollConfig) -> Result<(), CipError> {
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        if let Some(predefined) = self.transport.predefined_mut() {
            return predefined.configure_ack(mapping);
        }
        let _ = mapping;
        Err(CipError::ServiceNotSupported)
    }

    pub fn select_ack(&mut self, input: u16, output: u16) -> Result<(), CipError>
    where
        D: PollAssemblyMap,
    {
        let kind = if cfg!(feature = "cos") {
            PredefinedConnection::ChangeOfState
        } else {
            PredefinedConnection::Cyclic
        };
        if input == 0 && output == 0 {
            return self.configure_ack(PollConfig {
                input_instance: 0,
                output_instance: 0,
                input_size: 0,
                output_size: 0,
            });
        }
        let map = self.dictionary.predefined_config(kind, input, output)?;
        if (map.input_instance, map.output_instance) != (input, output) {
            return Err(CipError::InvalidParameter);
        }
        self.configure_ack(map)
    }

    /// Handles a local request without synthesizing CAN ownership or watchdog activity.
    pub fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
        self.dispatch_request(request, output, false, D::dispatch)
    }

    fn has_ack_handler(&self) -> bool {
        self.mode() != DeviceMode::Local
            && cfg!(all(
                any(feature = "group2-only", feature = "ucmm"),
                any(feature = "cos", feature = "cyclic")
            ))
    }

    fn supported_choices(&self) -> u8 {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if let Some(predefined) = self.transport.predefined() {
            return predefined.supported_choices();
        }
        0
    }

    fn allocation_information(&self) -> [u8; 2] {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if let Some(predefined) = self.transport.predefined() {
            return predefined.allocation_information();
        }
        [0, 0xff]
    }

    fn capacity(&self) -> u16 {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if let Some(predefined) = self.transport.predefined() {
            let slots = predefined.capacity_slots();
            #[cfg(feature = "ucmm")]
            if self.mode() == DeviceMode::Ucmm {
                return slots + 1;
            }
            return slots;
        }
        0
    }

    fn predefined_instance_present(&self, instance: u16) -> bool {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if let Some(predefined) = self.transport.predefined() {
            return predefined.instance_present(instance);
        }
        let _ = instance;
        false
    }

    #[cfg(feature = "ucmm")]
    fn ucmm_is_open(&self) -> bool {
        if let Transport::Ucmm(u) = &self.transport {
            return u.ucmm.is_open();
        }
        false
    }

    fn connection_max_instance(&self) -> u16 {
        #[allow(unused_mut)]
        let mut max_id = 0u16;
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if let Some(predefined) = self.transport.predefined() {
            max_id = predefined.instance_stats().0;
        }
        #[cfg(feature = "ucmm")]
        if let Transport::Ucmm(u) = &self.transport
            && u.ucmm.is_open()
        {
            max_id = max_id.max(devicenet_core::UCMM_INSTANCE);
        }
        max_id
    }

    fn connection_instance_count(&self) -> u16 {
        #[allow(unused_mut)]
        let mut count = 0u16;
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if let Some(predefined) = self.transport.predefined() {
            count += predefined.instance_stats().1;
        }
        #[cfg(feature = "ucmm")]
        if let Transport::Ucmm(u) = &self.transport
            && u.ucmm.is_open()
        {
            count += 1;
        }
        count
    }

    fn dispatch_request<E: From<CipError>>(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
        on_wire: bool,
        dispatch_application: impl FnOnce(&mut D, Request<'_>, &mut [u8]) -> Result<usize, E>,
    ) -> Result<usize, E> {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if request.path.class == 4
            && request.service == SET
            && self
                .io_bindings()
                .0
                .into_iter()
                .flatten()
                .any(|(i, o)| i == Some(request.path.instance) || o == Some(request.path.instance))
        {
            return Err(CipError::ObjectStateConflict.into());
        }
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let before = self.io_bindings();
        #[cfg(feature = "ucmm")]
        let dynamic_was_open = self.ucmm_is_open();

        let length = match request.path.class {
            0x01..=0x03 | 0x05 if self.application_extends(request) => {
                dispatch_application(&mut self.dictionary, request, output)?
            }
            0x01 => {
                let (len, reset_kind) = self.identity.dispatch_product(
                    request,
                    output,
                    || self.identity_word(),
                    || self.dictionary.product_name(),
                )?;
                if let Some(kind) = reset_kind {
                    if on_wire {
                        self.reset_after_reply = Some(kind);
                    } else {
                        if kind == ResetKind::RestoreDefaults {
                            if let Some(store) = &mut self.store {
                                store.clear_all()?;
                            }
                            self.restart_on_bus_off = false;
                        }
                        self.reset_with(kind);
                    }
                    return Ok(0);
                }
                len
            }
            0x02 => self.router_object(request, output)?,
            0x03 => self.device_object(request, output)?,
            0x05 => self.connection_object(request, output)?,
            #[cfg(all(
                any(feature = "cos", feature = "cyclic"),
                any(feature = "group2-only", feature = "ucmm")
            ))]
            0x2b if self.has_ack_handler() => self
                .transport
                .predefined_mut()
                .ok_or(CipError::ObjectDoesNotExist)?
                .ack_object_dispatch(request, output)?,
            _ => dispatch_application(&mut self.dictionary, request, output)?,
        };

        #[cfg(feature = "ucmm")]
        if dynamic_was_open
            && !self.ucmm_is_open()
            && let Transport::Ucmm(u) = &mut self.transport
        {
            u.predefined.dynamic_parent_closed();
        }
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        {
            self.bindings_changed(before);
            if request.path.class == 5 && matches!(request.service, SET | 0x09) {
                self.synchronize_io();
            }
        }
        self.reconcile_closed_ports();
        if length > output.len() {
            return Err(CipError::ReplyDataTooLarge.into());
        }
        Ok(length)
    }

    fn application_extends(&self, request: Request<'_>) -> bool {
        let path = request.path;
        let access = matches!(request.service, GET | SET);
        let connection_attribute = access && matches!(path.attribute, None | Some(1..=9 | 12..=17));
        let standard = match (path.class, path.instance) {
            (5, 1..=5) if self.mode() != DeviceMode::Local => {
                request.service == 0x09
                    || connection_attribute
                    || !self.predefined_instance_present(path.instance)
            }
            #[cfg(feature = "ucmm")]
            (5, devicenet_core::UCMM_INSTANCE) if self.mode() == DeviceMode::Ucmm => {
                !self.ucmm_is_open() || request.service == 0x09 || connection_attribute
            }
            (1, 1) if matches!(request.service, 0x01 | 0x05) => true,
            (3, 1) if matches!(request.service, 0x4b | 0x4c) => true,
            _ if !access => false,
            (1, 0) => matches!(path.attribute, Some(1..=3)),
            (1, 1) => matches!(path.attribute, Some(1..=7)),
            (2, 0) => matches!(path.attribute, Some(1..=3)),
            (2, 1) => matches!(path.attribute, Some(1 | 2)),
            (3, 0) => matches!(path.attribute, Some(1..=3)),
            (3, 1) => matches!(path.attribute, Some(1..=5)),
            (5, 0) => matches!(path.attribute, Some(1..=3)),
            _ => false,
        };
        !standard && self.dictionary.claims_extension(path, request.service)
    }

    fn router_object(&self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
        if request.path.instance > 1 {
            return Err(CipError::ObjectDoesNotExist);
        }
        read_only(request)?;
        if request.path.instance == 0 {
            return match request.path.attribute {
                Some(1..=3) => write_value(output, &1u16.to_le_bytes()),
                _ => Err(CipError::AttributeNotSupported),
            };
        }
        match request.path.attribute {
            Some(1) => self.write_object_list(output),
            Some(2) => write_value(output, &self.capacity().to_le_bytes()),
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    fn write_object_list(&self, output: &mut [u8]) -> Result<usize, CipError> {
        let mut classes = [0u16; 64];
        let mut count = 4usize;
        classes[..4].copy_from_slice(&[0x01, 0x02, 0x03, 0x05]);
        if self.has_ack_handler() {
            classes[count] = 0x2b;
            count += 1;
        }
        let dict_count = self.dictionary.class_ids(&mut classes[count..]);
        let raw_len = (count + dict_count).min(classes.len());
        for i in 1..raw_len {
            let key = classes[i];
            let mut j = i;
            while j > 0 && classes[j - 1] > key {
                classes[j] = classes[j - 1];
                j -= 1;
            }
            classes[j] = key;
        }
        let mut unique = 0usize;
        for i in 0..raw_len {
            if unique == 0 || classes[i] != classes[unique - 1] {
                classes[unique] = classes[i];
                unique += 1;
            }
        }
        let total_bytes = 2 + unique * 2;
        let dest = output
            .get_mut(..total_bytes)
            .ok_or(CipError::ReplyDataTooLarge)?;
        dest[..2].copy_from_slice(&(unique as u16).to_le_bytes());
        for (idx, class_id) in classes[..unique].iter().enumerate() {
            let offset = 2 + idx * 2;
            dest[offset..offset + 2].copy_from_slice(&class_id.to_le_bytes());
        }
        Ok(total_bytes)
    }

    fn device_object(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        if request.path.instance > 1 {
            return Err(CipError::ObjectDoesNotExist);
        }
        if request.path.instance == 0 {
            read_only(request)?;
            return match request.path.attribute {
                Some(1) => write_value(output, &2u16.to_le_bytes()),
                Some(2 | 3) => write_value(output, &1u16.to_le_bytes()),
                _ => Err(CipError::AttributeNotSupported),
            };
        }
        if request.path == BUS_OFF_INTERRUPT {
            if request.service == SET {
                let value = match request.data {
                    [] => return Err(CipError::NotEnoughData),
                    [value @ 0..=1] => *value,
                    [_] => return Err(CipError::InvalidAttributeValue),
                    _ => return Err(CipError::TooMuchData),
                };
                let Some(store) = &mut self.store else {
                    return Err(CipError::AttributeNotSettable);
                };
                store.save(BUS_OFF_INTERRUPT, &[value])?;
                self.restart_on_bus_off = value == 1;
                return Ok(0);
            }
            read_only(request)?;
            return write_value(output, &[u8::from(self.restart_on_bus_off)]);
        }
        match request.path.attribute {
            Some(1) => {
                read_only(request)?;
                write_value(output, &[self.mac.get()])
            }
            Some(2) => {
                read_only(request)?;
                write_value(output, &[self.baud_rate.as_u8()])
            }
            Some(4) => {
                read_only(request)?;
                write_value(output, &[self.bus_off_counter])
            }
            Some(5) => {
                read_only(request)?;
                write_value(output, &self.allocation_information())
            }
            _ => {
                if matches!(request.service, GET | SET) {
                    Err(CipError::AttributeNotSupported)
                } else {
                    Err(CipError::ServiceNotSupported)
                }
            }
        }
    }

    fn connection_object(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        if request.path.instance == 0 {
            read_only(request)?;
            return match request.path.attribute {
                Some(1) => write_value(output, &1u16.to_le_bytes()),
                Some(2) => write_value(output, &self.connection_max_instance().to_le_bytes()),
                Some(3) => write_value(output, &self.connection_instance_count().to_le_bytes()),
                _ => Err(CipError::AttributeNotSupported),
            };
        }

        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if (1..=5).contains(&request.path.instance)
            && self.mode() != DeviceMode::Local
        {
            self.validate_io_start(request)?;
            if request.service == 0x09 {
                if !request.data.is_empty() {
                    return Err(CipError::TooMuchData);
                }
                self.transport
                    .predefined_mut()
                    .ok_or(CipError::ObjectDoesNotExist)?
                    .delete_instance(request.path.instance)?;
                return Ok(0);
            }
            #[cfg(feature = "ucmm")]
            if request.path.instance == 5
                && request.path.attribute == Some(5)
                && request.service == SET
                && request.data == self.group2(1).to_le_bytes()
                && matches!(&self.transport, Transport::Ucmm(u) if u.ucmm.dynamic_group2_in_use())
            {
                return Err(CipError::ResourceUnavailable);
            }
            let now = self.now;
            let mac = self.mac;
            return self
                .transport
                .predefined_mut()
                .ok_or(CipError::ObjectDoesNotExist)?
                .dispatch(mac, EXP_CAP as u16, request, output, now);
        }

        #[cfg(feature = "ucmm")]
        if let Transport::Ucmm(u) = &mut self.transport
            && request.path.instance == devicenet_core::UCMM_INSTANCE
        {
            let len = u.ucmm.object(self.mac, request, output, self.now)?;
            if request.service == GET && matches!(request.path.attribute, Some(7 | 8)) {
                return write_value(output, &(EXP_CAP as u16).to_le_bytes());
            }
            return Ok(len);
        }

        Err(CipError::ObjectDoesNotExist)
    }

    fn clear_connections(&mut self) {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let before = self.io_bindings();
        self.reset_after_reply = None;
        self.tx_generation = self.tx_generation.wrapping_add(1);
        self.head_tx = None;
        self.transport.reset(self.now);
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        self.bindings_changed(before);
        self.reply = None;
    }

    /// Reports bus-off. Increments the saturating Bus-Off Counter (`0x03/1/4`).
    /// With BOI enabled, an online port restarts duplicate MAC detection (Vol. 3 §2-3.1, §5-4).
    pub fn bus_off(&mut self) {
        self.bus_off_counter = self.bus_off_counter.saturating_add(1);
        let retry = self.state() == NetworkState::Online && self.restart_on_bus_off;
        self.clear_connections();
        if self.mode() != DeviceMode::Local {
            if retry {
                self.network.reset();
            } else {
                self.network.bus_off();
            }
        }
        self.refresh_tx_head();
    }

    /// Power-cycle reset (Identity Reset Type `0`), retaining NV attributes.
    pub fn reset(&mut self) {
        self.reset_with(ResetKind::PowerCycle);
    }

    /// Resets the device according to `kind` (`PowerCycle` or `RestoreDefaults`).
    pub fn reset_with(&mut self, kind: ResetKind) {
        self.clear_connections();
        self.bus_off_counter = 0;
        self.dictionary.reset_application(kind);
        if self.mode() != DeviceMode::Local {
            self.network.reset();
        }
        self.refresh_tx_head();
    }

    fn execute_wire_reset(&mut self, kind: ResetKind) {
        if kind == ResetKind::RestoreDefaults {
            if let Some(store) = &mut self.store {
                let _ = store.clear_all();
            }
            self.restart_on_bus_off = false;
        }
        self.reset_with(kind);
    }

    fn identity_word(&self) -> u16 {
        let application = self.dictionary.identity_status() & 0x0f04;
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let (owned, io_extended) = self
            .transport
            .predefined()
            .map_or((false, 3), PredefinedSet::io_status);
        #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
        let (owned, io_extended) = (false, 3u8);
        let extended =
            if application & 0x0c00 != 0 || self.state() == NetworkState::CommunicationFault {
                5
            } else if self.state() == NetworkState::Online {
                u16::from(io_extended)
            } else {
                0
            };
        application
            | u16::from(owned)
            | (extended << 4)
            | if self.state() == NetworkState::CommunicationFault {
                0x0400
            } else {
                0
            }
    }

    fn confirmed_reset_response(&mut self, frame: &CanFrame) -> bool {
        if let Some(kind) = self.reset_after_reply
            && matches!(frame.data(), [header, 0x85] if header & 0x80 == 0)
        {
            self.execute_wire_reset(kind);
            true
        } else {
            false
        }
    }

    /// Pairs a pending frame with the token for its driver completion.
    pub fn pending_transmission(&self) -> Option<(u32, &CanFrame)> {
        self.pending_tx().map(|frame| (self.tx_generation, frame))
    }

    /// Ignores completions for work invalidated by reset, bus-off or a prior TX.
    pub fn complete_transmission(&mut self, token: u32, sent: bool) -> bool {
        if token != self.tx_generation || self.pending_tx().is_none() {
            return false;
        }
        self.tx_result(sent);
        true
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn group2(&self, message: u16) -> u16 {
        0x400 | (u16::from(self.mac.get()) << 3) | message
    }

    fn source_frame(&self, source: TxSource) -> Option<&CanFrame> {
        match source {
            TxSource::Reply => self.reply.as_ref(),
            TxSource::Predefined => {
                #[cfg(any(feature = "group2-only", feature = "ucmm"))]
                {
                    self.transport
                        .predefined_port()
                        .and_then(|p| p.engine.pending())
                }
                #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
                {
                    None
                }
            }
            #[cfg(feature = "ucmm")]
            TxSource::Ucmm => self
                .transport
                .ucmm_port()
                .and_then(|p| p.engine.pending()),
            TxSource::Network => self.network.pending_tx(),
            TxSource::Producer => {
                #[cfg(any(feature = "group2-only", feature = "ucmm"))]
                {
                    self.transport
                        .predefined()
                        .and_then(PredefinedSet::producer_frame)
                }
                #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
                {
                    None
                }
            }
        }
    }

    fn refresh_tx_head(&mut self) {
        if let Some(current) = self.head_tx
            && self.source_frame(current).is_some()
        {
            return;
        }
        let candidates = [
            TxSource::Reply,
            TxSource::Predefined,
            #[cfg(feature = "ucmm")]
            TxSource::Ucmm,
            TxSource::Network,
            TxSource::Producer,
        ];
        self.head_tx = candidates
            .into_iter()
            .find(|&src| self.source_frame(src).is_some());
    }

    fn reconcile_closed_ports(&mut self) {
        match &mut self.transport {
            Transport::Local => {}
            #[cfg(feature = "group2-only")]
            Transport::Group2(g) => {
                if !g.predefined.explicit_available() {
                    g.port.on_connection_closed();
                }
            }
            #[cfg(feature = "ucmm")]
            Transport::Ucmm(u) => {
                if !u.predefined.explicit_available() {
                    u.predefined_port.on_connection_closed();
                }
                if !u.ucmm.is_open() {
                    u.ucmm_port.on_connection_closed();
                }
            }
        }
    }

    /// Accepts a received frame, or returns `ReceiveBusy` before dispatching its service.
    /// Driver loopback of local transmissions must be filtered by the adapter.
    pub fn try_on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if self.network.receive_duplicate(frame)? {
            if self.state() == NetworkState::CommunicationFault {
                self.clear_connections();
            }
            self.refresh_tx_head();
            return Ok(());
        }
        if self.state() != NetworkState::Online {
            return Ok(());
        }
        let result = self.dispatch_online_frame(frame);
        self.refresh_tx_head();
        result
    }

    fn dispatch_online_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        {
            let busy = self.pending_tx().is_some();
            if let Some(predefined) = self.transport.predefined_mut() {
                if predefined.consume_ack(self.mac, frame, self.now, &mut self.dictionary) {
                    return Ok(());
                }
                if let Some(res) = predefined.receive_io(
                    self.mac,
                    frame,
                    self.now,
                    busy,
                    &mut self.dictionary,
                ) {
                    if let Some(reply) = res? {
                        self.reply = Some(reply);
                    }
                    return Ok(());
                }
            }
        }
        #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
        let _ = frame;
        match self.mode() {
            DeviceMode::Local => Ok(()),
            #[cfg(feature = "group2-only")]
            DeviceMode::Group2Only => self.receive_group2(frame),
            #[cfg(feature = "ucmm")]
            DeviceMode::Ucmm => self.receive_ucmm(frame),
        }
    }

    #[cfg(feature = "group2-only")]
    fn receive_group2(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if frame.id() == self.group2(4) {
            return self.receive_predefined_explicit(frame);
        }
        if frame.id() != self.group2(6) {
            return Ok(());
        }
        let &[header, service, ref body @ ..] = frame.data() else {
            return Ok(());
        };
        if header & 0x80 != 0 || service & 0x80 != 0 {
            return Ok(());
        }
        if self.pending_tx().is_some() {
            return Err(ReceiveBusy);
        }
        let mut bytes = [0u8; 8];
        let result =
            self.explicit_service(ExplicitPort::Unconnected, service, body, &mut bytes[2..]);
        self.queue_unconnected_reply(self.group2(3), header, service, bytes, result);
        Ok(())
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn receive_predefined_explicit(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        let Some(&header) = frame.data().first() else {
            return Ok(());
        };
        let Some(predefined) = self.transport.predefined() else {
            return Ok(());
        };
        if !predefined.explicit_available()
            || predefined.owner().map(MacId::get) != Some(header & 0x3f)
        {
            return Ok(());
        }
        let route = ReplyRoute {
            id: self.group2(3),
            header: header & 0x7f,
        };
        self.receive_connected_explicit(ExplicitPort::Predefined, frame, route)
    }

    #[cfg(feature = "ucmm")]
    fn receive_ucmm(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if frame.id() == self.group2(4) {
            return self.receive_predefined_explicit(frame);
        }
        let &[header, service, ref args @ ..] = frame.data() else {
            return Ok(());
        };
        let management = (0x780..=0x7bf).contains(&frame.id());
        if management {
            if header & 0x3f != self.mac.get() || header & 0x80 != 0 || service & 0x80 != 0 {
                return Ok(());
            }
            if self.pending_tx().is_some() {
                return Err(ReceiveBusy);
            }
            let peer = (frame.id() & 0x3f) as u8;
            let reply_header = (header & 0x40) | peer;
            let reply_id = 0x740 | u16::from(self.mac.get());

            if service == 0x4c
                && let [low, high] = *args
            {
                let instance = u16::from_le_bytes([low, high]);
                if (1..=5).contains(&instance) {
                    let path = ObjectPath {
                        class: 5,
                        instance,
                        attribute: None,
                    };
                    let result = self
                        .dispatch(
                            Request {
                                path,
                                service: 0x09,
                                data: &[],
                            },
                            &mut [],
                        )
                        .map_err(|e| (e.code(), 0xff));
                    self.queue_unconnected_reply(reply_id, reply_header, service, [0; 8], result);
                    return Ok(());
                }
            }

            let multicast = self
                .transport
                .predefined()
                .and_then(PredefinedSet::multicast_consumed_id)
                == Some(self.group2(1));
            let mut bytes = [0u8; 8];
            let result = if service == 0x4b
                && args.len() == 2
                && args[1] >> 4 == 1
                && multicast
            {
                Err((0x02, 3))
            } else {
                let before = self.io_bindings();
                let Transport::Ucmm(u) = &mut self.transport else {
                    return Ok(());
                };
                let was_open = u.ucmm.is_open();
                let res = u
                    .ucmm
                    .management(peer, service, args, self.now, &mut bytes[2..]);
                if was_open && !u.ucmm.is_open() {
                    u.ucmm_port.on_connection_closed();
                    u.predefined.dynamic_parent_closed();
                }
                self.bindings_changed(before);
                if was_open && !self.ucmm_is_open() {
                    self.synchronize_io();
                }
                res
            };
            self.queue_unconnected_reply(reply_id, reply_header, service, bytes, result);
            return Ok(());
        }

        let Transport::Ucmm(u) = &self.transport else {
            return Ok(());
        };
        let Some((tx_id, tx_header)) = u.ucmm.connected_route(self.mac, frame, header) else {
            return Ok(());
        };
        let format = u.ucmm.body_format();
        self.receive_connected_explicit(
            ExplicitPort::Dynamic(format),
            frame,
            ReplyRoute {
                id: tx_id,
                header: tx_header,
            },
        )
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn receive_connected_explicit(
        &mut self,
        port_kind: ExplicitPort,
        frame: &CanFrame,
        route: ReplyRoute,
    ) -> Result<(), ReceiveBusy> {
        let bytes = frame.data();
        let Some(&first) = bytes.first() else {
            return Ok(());
        };
        let Some(&second) = bytes.get(1) else {
            return Ok(());
        };
        let fragmented = first & 0x80 != 0;
        if (!fragmented && second & 0x80 != 0)
            || (fragmented
                && second == 0
                && bytes.get(2).is_some_and(|s| s & 0x80 != 0))
        {
            return Ok(());
        }

        if fragmented {
            let is_ack = second >> 6 == 3;
            if !is_ack && self.pending_tx().is_some() {
                return Err(ReceiveBusy);
            }
            let now = self.now;
            let complete = {
                let port = self.port_mut(port_kind).ok_or(ReceiveBusy)?;
                port.engine
                    .receive_fragment(bytes, route.id, route.header, now)?
                    .is_some()
            };
            let activity = self
                .port_mut(port_kind)
                .is_some_and(|p| p.engine.take_received_activity());
            if activity {
                self.touch_explicit_port(port_kind);
            }
            if complete && let Some(port) = self.port_mut(port_kind) {
                port.pending_dispatch = Some(route);
            }
            return Ok(());
        }

        if self.pending_tx().is_some() {
            return Err(ReceiveBusy);
        }
        {
            let port = self.port_mut(port_kind).ok_or(ReceiveBusy)?;
            port.engine.accept_unfragmented()?;
            port.pending_dispatch = None;
        }
        self.touch_explicit_port(port_kind);
        let (&service, args) = bytes[1..].split_first().unwrap_or((&0, &[]));
        let mut resp = [0u8; EXP_CAP];
        let len = Self::encode_explicit_reply(
            self.explicit_service(port_kind, service, args, &mut resp[1..]),
            service,
            &mut resp,
        );
        if len != 0
            && let Some(port) = self.port_mut(port_kind)
        {
            port.engine.response_buffer()[..len].copy_from_slice(&resp[..len]);
            port.engine.finish_response(len, route.id, route.header);
        }
        self.reconcile_closed_ports();
        Ok(())
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn port_mut(&mut self, port: ExplicitPort) -> Option<&mut ExplicitPortState<EXP_CAP>> {
        match port {
            ExplicitPort::Unconnected => None,
            ExplicitPort::Predefined => self.transport.predefined_port_mut(),
            #[cfg(feature = "ucmm")]
            ExplicitPort::Dynamic(_) => self.transport.ucmm_port_mut(),
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn touch_explicit_port(&mut self, port: ExplicitPort) {
        let now = self.now;
        match port {
            ExplicitPort::Unconnected => {}
            ExplicitPort::Predefined => {
                if let Some(predefined) = self.transport.predefined_mut() {
                    predefined.touch_explicit(now);
                }
            }
            #[cfg(feature = "ucmm")]
            ExplicitPort::Dynamic(_) => {
                if let Transport::Ucmm(u) = &mut self.transport {
                    u.ucmm.touch(now);
                }
            }
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn encode_explicit_reply(
        result: Result<usize, (u8, u8)>,
        service: u8,
        reply: &mut [u8],
    ) -> usize {
        match result {
            Ok(n) => {
                reply[0] = service | 0x80;
                n + 1
            }
            Err((general, additional)) => {
                reply[..3].copy_from_slice(&[0x94, general, additional]);
                3
            }
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn queue_unconnected_reply(
        &mut self,
        id: u16,
        header: u8,
        service: u8,
        mut bytes: [u8; 8],
        result: Result<usize, (u8, u8)>,
    ) {
        bytes[0] = header;
        let len = match result {
            Ok(count) => {
                bytes[1] = service | 0x80;
                2 + count
            }
            Err((general, additional)) => {
                bytes[1..4].copy_from_slice(&[0x94, general, additional]);
                4
            }
        };
        self.reply = CanFrame::new(id, &bytes[..len]).ok();
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn explicit_service(
        &mut self,
        port: ExplicitPort,
        service: u8,
        body: &[u8],
        output: &mut [u8],
    ) -> Result<usize, (u8, u8)> {
        let unconnected = port == ExplicitPort::Unconnected;
        if unconnected && !matches!(service, 0x4b | 0x4c) {
            return Err((0x02, 0x03)); // Volume 3 Ed. 1.16 §3-14
        }
        let Some((class, instance, arguments)) =
            devicenet_core::decode_explicit_path(port.format(), body)
        else {
            return Err((CipError::NotEnoughData.code(), 0xff));
        };
        if (class, instance) == (3, 1) && matches!(service, 0x4b | 0x4c) {
            let before = self.io_bindings();
            let result = self.allocation_service(port, service, arguments, output);
            self.bindings_changed(before);
            self.synchronize_io();
            self.reconcile_closed_ports();
            return result;
        }
        if unconnected {
            return Err((0x02, 0x03));
        }
        let (attribute, data) = match service {
            GET | SET => {
                let (attribute, data) = arguments
                    .split_first()
                    .ok_or((CipError::NotEnoughData.code(), 0xff))?;
                (Some(u16::from(*attribute)), data)
            }
            _ => (None, arguments),
        };
        let path = ObjectPath {
            class,
            instance,
            attribute,
        };
        let request = Request {
            service,
            path,
            data,
        };
        self.dispatch_request(request, output, true, D::dispatch_explicit)
            .map_err(|error| match error {
                ExplicitError::Standard(error) => self.object_error(request, error),
                ExplicitError::Detailed {
                    general,
                    additional,
                } => (general.get(), additional),
            })
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn allocation_service(
        &mut self,
        port: ExplicitPort,
        service: u8,
        body: &[u8],
        out: &mut [u8],
    ) -> Result<usize, (u8, u8)> {
        let now = self.now;
        #[cfg(feature = "ucmm")]
        let dynamic = matches!(port, ExplicitPort::Dynamic(_));
        #[cfg(not(feature = "ucmm"))]
        let dynamic = false;

        let Some(predefined) = self.transport.predefined_mut() else {
            return Err((0x08, 0xff));
        };
        if service == 0x4b {
            predefined.allocation_request(body, now, dynamic)?;
            if out.is_empty() {
                return Err((CipError::ReplyDataTooLarge.code(), 0xff));
            }
            out[0] = port.format(); // Vol. 3 §3-5.1.3: format of the requesting port.
            Ok(1)
        } else {
            predefined.release_request(body)?;
            Ok(0)
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn io_bindings(&self) -> Bindings {
        self.transport
            .predefined()
            .map_or_else(Bindings::default, PredefinedSet::io_bindings)
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn bindings_changed(&mut self, before: Bindings) {
        let after = self.io_bindings();
        let kinds = [
            PredefinedConnection::Poll,
            PredefinedConnection::BitStrobe,
            PredefinedConnection::ChangeOfState,
            PredefinedConnection::Cyclic,
            PredefinedConnection::MulticastPoll,
        ];
        for ((old, new), kind) in before.0.into_iter().zip(after.0).zip(kinds) {
            if old != new
                && let Some((input, output)) = old
            {
                if let Some(predefined) = self.transport.predefined_mut() {
                    predefined.record_io(kind, false);
                }
                self.dictionary.io_connection_closed(input, output);
            }
        }
        for (old, new) in before.0.into_iter().zip(after.0) {
            if old != new
                && let Some((input, output)) = new
            {
                self.dictionary.io_connection_opened(input, output);
            }
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn validate_io_start(&self, req: Request<'_>) -> Result<(), CipError> {
        if req.service == SET
            && req.path.attribute == Some(9)
            && req.data.len() == 2
            && let Some(predefined) = self.transport.predefined()
            && let Some(mapping) = predefined.mapping_for_instance(req.path.instance)
        {
            let (input, output) = predefined::assembly_pair(mapping);
            let current = self.io_bindings();
            let active = match req.path.instance {
                2 => current.0[0].is_some(),
                3 => current.0[1].is_some(),
                4 => current.0[2].is_some() || current.0[3].is_some(),
                5 => current.0[4].is_some(),
                _ => true,
            };
            if !active {
                self.dictionary.validate_io_assemblies(input, output)?;
            }
        }
        Ok(())
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn object_error(&self, req: Request<'_>, err: CipError) -> (u8, u8) {
        if err == CipError::InvalidAttributeValue
            && let Some(predefined) = self.transport.predefined()
        {
            let attribute = predefined.object_error(req);
            if attribute != 0xff {
                return (err.code(), attribute);
            }
            if self.validate_io_start(req).is_err()
                && let Some(map) = predefined.mapping_for_instance(req.path.instance)
            {
                let (input, output) = predefined::assembly_pair(map);
                let outgoing = input.is_some()
                    && (output.is_none()
                        || self.dictionary.validate_io_assemblies(input, None).is_err());
                return (err.code(), if outgoing { 14 } else { 16 });
            }
        }
        (err.code(), 0xff)
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn synchronize_io(&mut self) {
        let was_producer_head = self.head_tx == Some(TxSource::Producer);
        let mac = self.mac;
        let now = self.now;
        let prev_gen = self
            .transport
            .predefined()
            .map_or(0, PredefinedSet::producer_generation);
        if let Some(predefined) = self.transport.predefined_mut() {
            predefined.synchronize_io(mac, now, &mut self.dictionary);
        }
        let next_gen = self
            .transport
            .predefined()
            .map_or(0, PredefinedSet::producer_generation);
        if was_producer_head && prev_gen != next_gen {
            self.tx_generation = self.tx_generation.wrapping_add(1);
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn complete_explicit_port(&mut self, port_kind: ExplicitPort, sent: bool) {
        if sent
            && let Some(frame) = self
                .port_mut(port_kind)
                .and_then(|p| p.engine.pending().copied())
            && self.confirmed_reset_response(&frame)
        {
            return;
        }
        let now = self.now;
        let pending_dispatch = if let Some(port) = self.port_mut(port_kind) {
            port.engine.tx_result(sent, now);
            if sent {
                port.pending_dispatch.take()
            } else {
                None
            }
        } else {
            None
        };

        if let Some(route) = pending_dispatch {
            let mut input_buf = [0u8; EXP_CAP];
            let mut resp_buf = [0u8; EXP_CAP];
            let input_len = if let Some(port) = self.port_mut(port_kind) {
                let (body, _) = port.engine.buffers();
                let n = body.len();
                input_buf[..n].copy_from_slice(body);
                n
            } else {
                0
            };
            if let Some((&service, args)) = input_buf[..input_len].split_first()
                && service & 0x80 == 0
            {
                let res = self.explicit_service(port_kind, service, args, &mut resp_buf[1..]);
                let resp_len = Self::encode_explicit_reply(res, service, &mut resp_buf);
                if resp_len != 0
                    && let Some(port) = self.port_mut(port_kind)
                {
                    port.engine.response_buffer()[..resp_len]
                        .copy_from_slice(&resp_buf[..resp_len]);
                    port.engine.finish_response(resp_len, route.id, route.header);
                }
            }
        }
        self.reconcile_closed_ports();
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize> Node
    for Device<D, S, EXP_CAP, IO_CAP>
{
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        self.try_on_frame(frame)
    }

    fn on_time(&mut self, now_ms: u64) {
        self.now = self.now.max(now_ms);
        let prev_frame = self.pending_tx().copied();
        self.network.on_time(self.now);
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let before = self.io_bindings();
        self.transport.on_time(self.now);
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        {
            self.bindings_changed(before);
            self.synchronize_io();
        }
        if let Some(head) = self.head_tx
            && self.source_frame(head) != prev_frame.as_ref()
        {
            self.tx_generation = self.tx_generation.wrapping_add(1);
        }
        self.refresh_tx_head();
    }

    fn next_deadline(&self) -> Option<u64> {
        self.network
            .next_deadline()
            .into_iter()
            .chain(self.transport.next_deadline())
            .min()
    }

    fn pending_tx(&self) -> Option<&CanFrame> {
        self.head_tx.and_then(|src| self.source_frame(src))
    }

    fn tx_result(&mut self, sent: bool) {
        let Some(head) = self.head_tx else {
            return;
        };
        if sent
            && head == TxSource::Reply
            && let Some(response) = self.reply
            && self.confirmed_reset_response(&response)
        {
            return;
        }
        if sent && self.source_frame(head).is_some() {
            self.tx_generation = self.tx_generation.wrapping_add(1);
        }
        match head {
            TxSource::Reply => {
                if sent && let Some(previous) = self.reply.take() {
                    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
                    if let Some(predefined) = self.transport.predefined_mut() {
                        self.reply = predefined.next_io_continuation(previous.id(), self.mac);
                    }
                    #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
                    let _ = previous;
                }
            }
            TxSource::Predefined => {
                #[cfg(any(feature = "group2-only", feature = "ucmm"))]
                self.complete_explicit_port(ExplicitPort::Predefined, sent);
            }
            #[cfg(feature = "ucmm")]
            TxSource::Ucmm => {
                let format = match &self.transport {
                    Transport::Ucmm(u) => u.ucmm.body_format(),
                    _ => 0,
                };
                self.complete_explicit_port(ExplicitPort::Dynamic(format), sent);
            }
            TxSource::Network => {
                self.network.tx_result(sent);
            }
            TxSource::Producer => {
                #[cfg(any(feature = "group2-only", feature = "ucmm"))]
                {
                    let mac = self.mac;
                    let now = self.now;
                    if let Some(predefined) = self.transport.predefined_mut() {
                        predefined.producer_sent(sent, now, &mut self.dictionary);
                        predefined.synchronize_io(mac, now, &mut self.dictionary);
                    }
                }
            }
        }
        self.refresh_tx_head();
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    TaggedNode for Device<D, S, EXP_CAP, IO_CAP>
{
    fn pending_transmission(&self) -> Option<(u32, &CanFrame)> {
        self.pending_tx().map(|frame| (self.tx_generation, frame))
    }

    fn complete_transmission(&mut self, token: u32, sent: bool) -> bool {
        if token != self.tx_generation || self.pending_tx().is_none() {
            return false;
        }
        self.tx_result(sent);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devicenet_core::{ObjectPath, StaticDictionary};

    fn test_identity() -> Identity {
        Identity {
            vendor_id: 0x1234,
            device_type: 0x1a,
            product_code: 0x0042,
            major_revision: 2,
            minor_revision: 3,
            serial_number: 0x1122_3344,
        }
    }

    fn test_config(mode: DeviceMode) -> DeviceConfig {
        DeviceConfig::new(MacId::new(5).unwrap(), test_identity())
            .with_mode(mode)
            .with_baud_rate(BaudRate::Baud250k)
    }

    fn get_req(class: u16, instance: u16, attr: u16) -> Request<'static> {
        Request {
            service: GET,
            path: ObjectPath {
                class,
                instance,
                attribute: Some(attr),
            },
            data: &[],
        }
    }

    #[test]
    fn mandatory_base_objects_and_init_in_place() {
        let mut slot = MaybeUninit::<Device<StaticDictionary, NoStorage, 64, 16>>::uninit();
        let dev = Device::init_in_place(&mut slot, test_config(DeviceMode::default()), StaticDictionary::new());

        // Class 0x01 Identity (Vol. 1 §5A-2)
        let mut out = [0u8; 32];
        assert_eq!(dev.dispatch(get_req(1, 0, 1), &mut out), Ok(2));
        assert_eq!(&out[..2], &1u16.to_le_bytes());
        assert_eq!(dev.dispatch(get_req(1, 1, 1), &mut out), Ok(2));
        assert_eq!(&out[..2], &0x1234u16.to_le_bytes());

        // Class 0x02 Message Router (Vol. 1 §5A-3): Instance 0 attrs 1..=3 & Instance 1 Object_list
        for attr in 1..=3 {
            assert_eq!(dev.dispatch(get_req(2, 0, attr), &mut out), Ok(2));
            assert_eq!(&out[..2], &1u16.to_le_bytes());
        }
        let n = dev.dispatch(get_req(2, 1, 1), &mut out).unwrap();
        let count = u16::from_le_bytes([out[0], out[1]]) as usize;
        assert_eq!(n, 2 + count * 2);
        let expected: &[u16] = if cfg!(all(
            any(feature = "cos", feature = "cyclic"),
            any(feature = "group2-only", feature = "ucmm")
        )) && dev.mode() != DeviceMode::Local
        {
            &[0x01, 0x02, 0x03, 0x05, 0x2b]
        } else {
            &[0x01, 0x02, 0x03, 0x05]
        };
        assert_eq!(count, expected.len());
        for (i, &cls) in expected.iter().enumerate() {
            assert_eq!(u16::from_le_bytes([out[2 + i * 2], out[3 + i * 2]]), cls);
        }

        // Class 0x03 DeviceNet Object (Vol. 3 §5-4): Instance 0 + Attrs 1..=5
        assert_eq!(dev.dispatch(get_req(3, 0, 1), &mut out), Ok(2));
        assert_eq!(&out[..2], &2u16.to_le_bytes());
        assert_eq!(dev.dispatch(get_req(3, 0, 2), &mut out), Ok(2));
        assert_eq!(&out[..2], &1u16.to_le_bytes());
        assert_eq!(dev.dispatch(get_req(3, 0, 3), &mut out), Ok(2));
        assert_eq!(&out[..2], &1u16.to_le_bytes());

        assert_eq!(dev.dispatch(get_req(3, 1, 1), &mut out), Ok(1));
        assert_eq!(out[0], 5);
        assert_eq!(dev.dispatch(get_req(3, 1, 2), &mut out), Ok(1));
        assert_eq!(out[0], BaudRate::Baud250k.as_u8());
        // Attr 3 (BOI): GET returns 0; SET > 1 returns 0x09 even with NoStorage; SET 0/1 returns 0x0E with NoStorage.
        assert_eq!(dev.dispatch(get_req(3, 1, 3), &mut out), Ok(1));
        assert_eq!(out[0], 0);
        assert_eq!(
            dev.dispatch(
                Request {
                    service: SET,
                    path: ObjectPath {
                        class: 3,
                        instance: 1,
                        attribute: Some(3),
                    },
                    data: &[2],
                },
                &mut out,
            ),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            dev.dispatch(
                Request {
                    service: SET,
                    path: ObjectPath {
                        class: 3,
                        instance: 1,
                        attribute: Some(3),
                    },
                    data: &[1],
                },
                &mut out,
            ),
            Err(CipError::AttributeNotSettable)
        );
        // Attr 4 (Bus-Off Counter): saturates on bus_off().
        assert_eq!(dev.dispatch(get_req(3, 1, 4), &mut out), Ok(1));
        assert_eq!(out[0], 0);
        dev.bus_off();
        assert_eq!(dev.dispatch(get_req(3, 1, 4), &mut out), Ok(1));
        assert_eq!(out[0], 1);
    }

    #[cfg(all(feature = "ucmm", feature = "poll"))]
    #[test]
    fn ucmm_device_supports_concurrent_explicit_ports_and_poll_and_reset_type1() {
        #[derive(Default)]
        struct Store {
            boi: Option<u8>,
            cleared: bool,
        }
        impl NonvolatileStore for Store {
            fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
                if key == BUS_OFF_INTERRUPT {
                    return Ok(self.boi.map(|v| {
                        out[0] = v;
                        1
                    }));
                }
                Ok(None)
            }
            fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
                if key == BUS_OFF_INTERRUPT {
                    self.boi = Some(data[0]);
                }
                Ok(())
            }
            fn clear_all(&mut self) -> Result<(), CipError> {
                self.boi = None;
                self.cleared = true;
                Ok(())
            }
        }

        struct App {
            last_reset: Option<ResetKind>,
            output: [u8; 2],
            input: [u8; 2],
        }
        impl ObjectDictionary for App {
            fn class_ids(&self, out: &mut [u16]) -> usize {
                out[0] = 0x04;
                out[1] = 0x30;
                2
            }
            fn reset_application(&mut self, kind: ResetKind) {
                self.last_reset = Some(kind);
            }
            fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
                match (req.service, req.path.class, req.path.instance, req.path.attribute) {
                    (GET, 4, 2, Some(3)) => {
                        out[..2].copy_from_slice(&self.input);
                        Ok(2)
                    }
                    (SET, 4, 7, Some(3)) => {
                        self.output.copy_from_slice(req.data);
                        Ok(0)
                    }
                    (GET, 0x30, 1, Some(1)) => {
                        let data = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
                        out[..10].copy_from_slice(&data);
                        Ok(10)
                    }
                    _ => Err(CipError::PathDestinationUnknown),
                }
            }
        }

        let mut dev = Device::<App, Store, 64, 16>::new(
            test_config(DeviceMode::Ucmm),
            App {
                last_reset: None,
                output: [0; 2],
                input: [0xaa, 0x55],
            },
        );
        dev.bind_storage(Store {
            boi: Some(1),
            cleared: false,
        })
        .unwrap();
        dev.configure_poll(PollConfig {
            input_instance: 2,
            output_instance: 7,
            input_size: 2,
            output_size: 2,
        })
        .unwrap();

        // Bring online.
        dev.tx_result(true);
        dev.on_time(1_000);
        dev.tx_result(true);
        dev.on_time(2_000);
        assert_eq!(dev.state(), NetworkState::Online);
        // bind_storage while Online fails.
        assert_eq!(
            dev.bind_storage(Store::default()).err(),
            Some(CipError::ObjectStateConflict)
        );

        // Open UCMM Instance 6 (client MAC 1 -> server MAC 5).
        dev.on_frame(&CanFrame::new(0x781, &[0x05, 0x4b, 0x00, 0x30]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x01, 0xcb, 0, 0, 6, 0]);
        dev.tx_result(true);

        // Allocate Predefined Explicit + Poll (0x03) over UCMM Instance 6!
        dev.on_frame(&CanFrame::new(0x601, &[0x05, 0x4b, 0x03, 0x01, 0x03, 0x01]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x01, 0xcb, 0]);
        dev.tx_result(true);

        // Check Class 0x05 Attrs 7/8 report EXP_CAP (64) consistently on-wire & locally.
        let mut out = [0u8; 4];
        assert_eq!(dev.dispatch(get_req(5, 1, 7), &mut out), Ok(2));
        assert_eq!(&out[..2], &64u16.to_le_bytes());
        assert_eq!(dev.dispatch(get_req(5, 6, 7), &mut out), Ok(2));
        assert_eq!(&out[..2], &64u16.to_le_bytes());

        // Concurrent fragmented explicit exchanges on BOTH Predefined Port 1 AND UCMM Port 6!
        // Port 1 receives First fragment of 10-byte GET 0x30/1/1? Wait: GET 0x30/1/1 is 4 bytes,
        // let's send a fragmented 8-byte request on Port 1 (first + last) and interleave Port 6!
        dev.on_frame(&CanFrame::new(0x42c, &[0x81, 0x00, 0x0e, 0x30, 0x01, 0x01]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x81, 0xc0, 0]);
        dev.tx_result(true);

        // Now Port 1 is mid-reception (`receiving() == true`). Send a complete request on Port 6!
        dev.on_frame(&CanFrame::new(0x601, &[0x05, 0x0e, 0x05, 0x06, 0x07]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x01, 0x8e, 64, 0]);
        dev.tx_result(true);

        // Finish Port 1's fragmented request; Port 1 returns fragmented 11-byte response!
        dev.on_frame(&CanFrame::new(0x42c, &[0x81, 0x81]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x81, 0xc1, 0]); // Final ACK
        dev.tx_result(true);
        assert_eq!(
            dev.pending_tx().unwrap().data(),
            &[0x81, 0x00, 0x8e, 1, 2, 3, 4, 5]
        );
        dev.tx_result(true);
        // While Port 1 is transmitting (awaiting peer ACK), Port 6 can still start a fragmented request!
        dev.on_frame(&CanFrame::new(0x601, &[0x85, 0x00, 0x0e, 0x02, 0x01, 0x01]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x81, 0xc0, 0]); // ACK 0 on Port 6, NOT 0x02/0xff!
        dev.tx_result(true);

        // Complete Port 1 ACK -> sends second fragment of Port 1 response.
        dev.on_frame(&CanFrame::new(0x42c, &[0x81, 0xc0, 0]).unwrap())
            .unwrap();
        assert_eq!(
            dev.pending_tx().unwrap().data(),
            &[0x81, 0x81, 6, 7, 8, 9, 10]
        );
        dev.tx_result(true);
        dev.on_frame(&CanFrame::new(0x42c, &[0x81, 0xc1, 0]).unwrap())
            .unwrap();

        // Complete Port 6's fragmented request -> gets Object_list (0x02/1/1) including 0x04, 0x30!
        dev.on_frame(&CanFrame::new(0x601, &[0x85, 0x81]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x81, 0xc1, 0]);
        dev.tx_result(true);
        // Object_list: count + 6 or 7 classes = 14 or 16 bytes -> fragmented!
        assert_eq!(dev.pending_tx().unwrap().data()[1], 0x00);
        dev.tx_result(true);
        dev.on_frame(&CanFrame::new(0x601, &[0x85, 0xc0, 0]).unwrap())
            .unwrap();
        dev.tx_result(true);
        if dev.pending_tx().is_some() {
            dev.tx_result(true);
        }
        dev.on_frame(&CanFrame::new(0x601, &[0x85, 0xc1, 0]).unwrap())
            .unwrap();
        if let Some(frame) = dev.pending_tx()
            && frame.data()[1] & 0xc0 == 0x80
        {
            dev.tx_result(true);
            dev.on_frame(&CanFrame::new(0x601, &[0x85, 0xc2, 0]).unwrap())
                .unwrap();
        }
        assert!(dev.pending_tx().is_none());

        // Set Poll EPR and verify Vol. 3 §3-11.2 0-byte Poll Idle stays Idle (Extended Status 7)!
        dev.on_frame(&CanFrame::new(0x42c, &[0x01, 0x10, 0x05, 0x02, 0x09, 0x00, 0x00]).unwrap())
            .unwrap();
        dev.tx_result(true);
        dev.on_frame(&CanFrame::new(0x42d, &[]).unwrap()).unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0xaa, 0x55]);
        dev.tx_result(true);
        assert_eq!(dev.identity_word() & 0x00f0, 0x0070); // Idle (7)

        // Identity Reset Type 1 (RestoreDefaults) clears NV after confirmed 0x85 TX!
        dev.on_frame(&CanFrame::new(0x601, &[0x05, 0x05, 0x01, 0x01, 0x01]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x01, 0x85]);
        // Before TX confirmation, still Online and BOI still true.
        assert_eq!(dev.state(), NetworkState::Online);
        dev.tx_result(true);
        assert_eq!(dev.state(), NetworkState::Checking);
        assert_eq!(dev.dictionary().last_reset, Some(ResetKind::RestoreDefaults));
        assert!(dev.store.as_ref().unwrap().cleared);
        assert!(!dev.restart_on_bus_off);
    }

    #[cfg(all(feature = "group2-only", feature = "bit-strobe"))]
    #[test]
    fn ignored_bit_strobe_frame_does_not_clear_pending_reply() {
        struct StrobeApp {
            writes: u8,
        }
        impl ObjectDictionary for StrobeApp {
            fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
                match (req.service, req.path.class, req.path.instance, req.path.attribute) {
                    (GET, 4, 8, Some(3)) => {
                        out[..2].copy_from_slice(&[0xa5, 0xa5]);
                        Ok(2)
                    }
                    (SET, 4, 9, Some(3)) => {
                        self.writes += 1;
                        Ok(0)
                    }
                    _ => Err(CipError::PathDestinationUnknown),
                }
            }
        }

        let mut dev = Device::<StrobeApp, NoStorage, 64, 16>::new(
            DeviceConfig::new(MacId::new(9).unwrap(), test_identity())
                .with_mode(DeviceMode::Group2Only),
            StrobeApp { writes: 0 },
        );
        dev.configure_predefined(
            PredefinedConnection::BitStrobe,
            PollConfig {
                input_instance: 8,
                output_instance: 9,
                input_size: 2,
                output_size: 1,
            },
        )
        .unwrap();
        dev.tx_result(true);
        dev.on_time(1_000);
        dev.tx_result(true);
        dev.on_time(2_000);
        assert_eq!(dev.state(), NetworkState::Online);

        // Allocate Explicit + Bit-Strobe (0x05) from MAC 1, then set Bit-Strobe EPR = 0.
        dev.on_frame(&CanFrame::new(0x44e, &[1, 0x4b, 3, 1, 5, 1]).unwrap())
            .unwrap();
        dev.tx_result(true);
        dev.on_frame(&CanFrame::new(0x44c, &[1, 0x10, 5, 3, 9, 0, 0]).unwrap())
            .unwrap();
        dev.tx_result(true);

        // Trigger valid 8-byte Bit-Strobe run frame -> queues 0x389 reply.
        let run = CanFrame::new(0x408, &[0, 2, 0, 0, 0, 0, 0, 0]).unwrap();
        dev.on_frame(&run).unwrap();
        let expected_reply = CanFrame::new(0x389, &[0xa5, 0xa5]).unwrap();
        assert_eq!(dev.pending_tx(), Some(&expected_reply));
        dev.tx_result(false);

        // Invalid-length (7-byte) Bit-Strobe frame returns Ok(()) but MUST NOT clobber pending reply!
        dev.on_frame(&CanFrame::new(0x408, &[9; 7]).unwrap()).unwrap();
        assert_eq!(dev.pending_tx(), Some(&expected_reply));
        assert_eq!(dev.on_frame(&run), Err(ReceiveBusy));
        assert_eq!(dev.dictionary().writes, 1);
    }
}
