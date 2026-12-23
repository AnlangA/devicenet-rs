//! Core [`Device`] server state, constructors, getters, configuration, and [`Node`] implementation.

use crate::builtin_objects::DispatchOrigin;
use crate::config::{
    DeviceConfig, DeviceMode, IndicatorStatus, ModuleFaults, SwitchConfig, SwitchMismatches,
};
#[cfg(feature = "diagnostics")]
use crate::diagnostics::DeviceDiagnostics;
use crate::persistence::{
    BUS_OFF_INTERRUPT, DEVICENET_BAUD, DEVICENET_MAC, NonvolatileStore, load_nv_byte,
};
#[cfg(all(
    any(feature = "group2-only", feature = "ucmm"),
    any(feature = "cos", feature = "cyclic")
))]
use crate::predefined::PredefinedSet;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::predefined::TxAvailability;
use crate::switches::{ActiveBaudMode, ActiveMacMode, HardwareSwitches};
use crate::transport::CoreTransport;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::transport::{ExplicitOrigin, ExplicitPorts};
use crate::{NoStorage, assert_exp_cap, assert_io_cap, exp_cap_u16};
use core::fmt;
use core::mem::MaybeUninit;
use devicenet_core::NetworkAccess as Network;
use devicenet_core::protocol::{AllocationChoice, IdentityStatus, service};
use devicenet_core::{
    BaudRate, CanFrame, CipError, DuplicateFrame, ExplicitError, Identity, IoAssemblyMap,
    IoAssemblyPair, IoMapping, MacId, NetworkState, Node, ObjectDictionary, PendingTx,
    PredefinedConnection, ReceiveBusy, Request, StaticDictionary, TxCompletion, TxOutcome, TxToken,
    UcmmBodyFormats,
};

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PortReplyAction {
    ChangeMac(MacId),
    Reset {
        kind: devicenet_core::ResetKind,
        pending_mac: Option<MacId>,
    },
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[derive(Clone, Copy, Default)]
pub(crate) struct PendingPortReply {
    pub(crate) action: Option<PortReplyAction>,
    #[cfg(feature = "multiple-service-packet")]
    pub(crate) closing: Option<crate::transport::ExplicitDispatch>,
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[derive(Default)]
pub(crate) struct PendingReplyActions {
    predefined: PendingPortReply,
    #[cfg(feature = "ucmm")]
    ucmm: PendingPortReply,
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
impl PendingReplyActions {
    pub(crate) const fn slot_mut(&mut self, origin: ExplicitOrigin) -> &mut PendingPortReply {
        match origin {
            ExplicitOrigin::Predefined => &mut self.predefined,
            #[cfg(feature = "ucmm")]
            ExplicitOrigin::Ucmm => &mut self.ucmm,
        }
    }

    pub(crate) const fn get(&self, origin: ExplicitOrigin) -> &PendingPortReply {
        match origin {
            ExplicitOrigin::Predefined => &self.predefined,
            #[cfg(feature = "ucmm")]
            ExplicitOrigin::Ucmm => &self.ucmm,
        }
    }

    pub(crate) fn clear_for(&mut self, origin: ExplicitOrigin) {
        *self.slot_mut(origin) = PendingPortReply::default();
    }

    pub(crate) fn clear_all(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TxSource {
    Reply,
    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    Explicit(ExplicitOrigin),
    Network(TxToken),
    #[cfg(all(
        any(feature = "group2-only", feature = "ucmm"),
        any(feature = "cos", feature = "cyclic")
    ))]
    Producer,
}

/// Internal device state disjoint from [`ExplicitPorts`], enabling zero-copy explicit dispatch.
pub(crate) struct DeviceCore<D, S, const IO_CAP: usize> {
    pub(crate) mac: MacId,
    pub(crate) baud_rate: BaudRate,
    pub(crate) configured_baud_rate: BaudRate,
    pub(crate) switches: HardwareSwitches,
    pub(crate) identity: Identity,
    pub(crate) transport: CoreTransport<IO_CAP>,
    pub(crate) dictionary: D,
    pub(crate) store: Option<S>,
    pub(crate) restart_on_bus_off: bool,
    pub(crate) boi_accessed: bool,
    pub(crate) bus_off_counter: u8,
    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) pending_reply_actions: PendingReplyActions,
    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) ports_need_reset: bool,
    pub(crate) tx_token: TxToken,
    pub(crate) head_tx: Option<TxSource>,
    pub(crate) network: Network,
    pub(crate) reply: Option<CanFrame>,
    pub(crate) now: u64,
    #[cfg(feature = "diagnostics")]
    pub(crate) diagnostics: DeviceDiagnostics,
}

impl<D, S, const IO_CAP: usize> DeviceCore<D, S, IO_CAP> {
    pub(crate) const fn mode(&self) -> DeviceMode {
        self.transport.mode()
    }

    pub(crate) const fn state(&self) -> NetworkState {
        self.network.state()
    }

    pub(crate) fn supported_choices(&self) -> AllocationChoice {
        self.transport.supported_choices()
    }

    pub(crate) fn allocation_information(&self) -> [u8; 2] {
        self.transport.allocation_information()
    }

    pub(crate) fn capacity(&self) -> u16 {
        self.transport.capacity()
    }

    pub(crate) const fn predefined_instance_present(&self, instance: u16) -> bool {
        self.transport.predefined_instance_present(instance)
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) fn take_ports_need_reset(&mut self) -> bool {
        core::mem::take(&mut self.ports_need_reset)
    }
}

/// Synchronous, zero-heap `DeviceNet` server with compile-time buffer capacities.
///
/// `D` owns the application objects and process data. `S` is the optional
/// [`NonvolatileStore`], defaulting to [`NoStorage`]. The driver uses [`Node`]
/// when `D: ObjectDictionary` and `S: NonvolatileStore`. Resolving Assembly
/// IDs additionally requires [`IoAssemblyMap`].
///
/// `EXP_CAP` bounds each explicit body, including its service byte
/// (`7..=65535`, default 64). `IO_CAP` bounds a single I/O Assembly image
/// (`16..=255`, default 16). Buffer storage is inline and depends on the
/// compiled transports. UCMM builds include separate predefined and dynamic
/// fragment engines. [`Self::init_in_place`] accepts caller-owned storage.
/// Advance time with [`Self::on_time`] and report each [`Self::pending_tx`] token via [`Self::complete_tx`].
pub struct Device<D, S = NoStorage, const EXP_CAP: usize = 64, const IO_CAP: usize = 16> {
    pub(crate) core: DeviceCore<D, S, IO_CAP>,
    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) ports: ExplicitPorts<EXP_CAP>,
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Device<StaticDictionary, NoStorage>>();
    #[cfg(feature = "diagnostics")]
    assert_send_sync::<DeviceDiagnostics>();
};

impl<D: fmt::Debug, S, const EXP_CAP: usize, const IO_CAP: usize> fmt::Debug
    for Device<D, S, EXP_CAP, IO_CAP>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Device")
            .field("mac", &self.core.mac)
            .field("baud_rate", &self.core.baud_rate)
            .field("configured_baud_rate", &self.core.configured_baud_rate)
            .field("mode", &self.core.transport.mode())
            .field("state", &self.core.network.state())
            .field("identity", &self.core.identity)
            .field("bus_off_counter", &self.core.bus_off_counter)
            .field("restart_on_bus_off", &self.core.restart_on_bus_off)
            .field("has_storage", &self.core.store.is_some())
            .field("dictionary", &self.core.dictionary)
            .finish_non_exhaustive()
    }
}

/// Constructors and pure getters requiring no [`ObjectDictionary`] or [`NonvolatileStore`] bounds.
impl<D, S, const EXP_CAP: usize, const IO_CAP: usize> Device<D, S, EXP_CAP, IO_CAP> {
    /// Builds a device with a validated Identity instance 1.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if [`Identity::validate`]
    /// rejects the product information, before a Duplicate MAC ID probe is queued.
    pub fn try_new(config: DeviceConfig, dictionary: D) -> Result<Self, CipError> {
        config.identity.validate()?;
        Ok(Self::new(config, dictionary))
    }

    /// Builds a server and initializes the selected transport.
    ///
    /// In [`DeviceMode::Local`] the dictionary is immediately available via
    /// [`Self::dispatch`]. Network modes start in [`NetworkState::Checking`]
    /// with the first Duplicate MAC ID probe ready in [`Self::pending_tx`].
    /// An invalid identity leaves a network device in [`NetworkState::AwaitingIdentity`]
    /// without a probe. Use [`Self::try_new`] to reject the configuration up front.
    /// Use [`Self::bind_storage`] before passing that probe to the driver.
    ///
    /// Fails to compile unless `7 <= EXP_CAP <= 65535` and `16 <= IO_CAP <= 255`.
    #[must_use]
    pub fn new(config: DeviceConfig, dictionary: D) -> Self {
        let mut device = Self::unconfigured(&config, dictionary);
        device.finish_init(&config);
        device
    }

    /// Initializes a [`Device`] inside caller-owned [`MaybeUninit`] storage.
    ///
    /// Uses the same capacity checks and initial state as [`Self::new`].
    /// The transport and fragment engines are populated after writing the
    /// local-mode device into `slot`. This avoids passing a fully configured
    /// device by value. The returned reference borrows `slot` exclusively.
    ///
    /// [`MaybeUninit`] does not run destructors for its contents. When the
    /// dictionary or store needs to be dropped, prefer [`Self::new`] or manage
    /// the slot's lifetime explicitly. Reinitialization overwrites old values.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::mem::MaybeUninit;
    /// use devicenet_core::StaticDictionary;
    /// use devicenet_device::{Device, DeviceConfig, Identity, MacId, NoStorage};
    ///
    /// # let id = Identity { vendor_id: 1, device_type: 0x1a, product_code: 1,
    /// #                     major_revision: 1, minor_revision: 1, serial_number: 42 };
    /// type Server = Device<StaticDictionary, NoStorage, 128, 32>;
    /// let mut slot = MaybeUninit::<Server>::uninit();
    /// let config = DeviceConfig::new(MacId::new(5).unwrap(), id);
    /// let server = Server::init_in_place(&mut slot, config, StaticDictionary::new());
    /// assert_eq!(server.mac(), config.mac);
    /// assert!(server.pending_tx().is_none());
    /// ```
    #[inline]
    #[must_use]
    pub fn init_in_place(
        slot: &mut MaybeUninit<Self>,
        config: DeviceConfig,
        dictionary: D,
    ) -> &mut Self {
        let device = slot.write(Self::unconfigured(&config, dictionary));
        device.finish_init(&config);
        device
    }

    // Both constructors start with unit transport variants. Keep the storage
    // write ahead of finish_init so large fragment buffers are filled in place.
    #[inline]
    fn unconfigured(config: &DeviceConfig, dictionary: D) -> Self {
        const {
            assert_exp_cap::<EXP_CAP>();
            assert_io_cap::<IO_CAP>();
        }
        Self {
            core: DeviceCore {
                mac: config.mac,
                baud_rate: config.baud_rate,
                configured_baud_rate: config.baud_rate,
                switches: HardwareSwitches::hardware_locked(config.mac, config.baud_rate),
                identity: config.identity,
                transport: CoreTransport::Local,
                dictionary,
                store: None,
                restart_on_bus_off: false,
                boi_accessed: false,
                bus_off_counter: 0,
                #[cfg(any(feature = "group2-only", feature = "ucmm"))]
                pending_reply_actions: PendingReplyActions::default(),
                #[cfg(any(feature = "group2-only", feature = "ucmm"))]
                ports_need_reset: false,
                tx_token: TxToken::from_raw(1),
                head_tx: None,
                network: Network::awaiting_identity_at(config.mac, config.boot_time_ms),
                reply: None,
                now: config.boot_time_ms,
                #[cfg(feature = "diagnostics")]
                diagnostics: DeviceDiagnostics::ZERO,
            },
            #[cfg(any(feature = "group2-only", feature = "ucmm"))]
            ports: ExplicitPorts::Local,
        }
    }

    fn finish_init(&mut self, config: &DeviceConfig) {
        self.core.transport.init_mode(config.mode);
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        self.ports.init_mode(config.mode);
        if let Some(sw) = config.switches {
            let (hw_mac, hw_baud) = self.core.switches.apply_config(sw);
            if let Some(hw_mac) = hw_mac {
                self.core.mac = hw_mac;
                self.core.network = Network::awaiting_identity_at(hw_mac, config.boot_time_ms);
            }
            if let Some(hw_baud) = hw_baud {
                self.core.baud_rate = hw_baud;
                self.core.configured_baud_rate = hw_baud;
            }
        }
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        if let Some(predefined) = self.core.transport.predefined_mut() {
            predefined.set_cos_sample_period_ms(config.cos_sample_period_ms, config.boot_time_ms);
        }
        #[cfg(feature = "ucmm")]
        self.core
            .transport
            .init_ucmm_formats(config.ucmm_body_formats);
        if self.mode() != DeviceMode::Local && config.identity.validate().is_ok() {
            self.core
                .network
                .set_identity(config.identity.vendor_id, config.identity.serial_number);
        }
        self.refresh_tx_head();
    }

    /// Returns the configured value of `DeviceNet` attribute `0x03/1/2`.
    ///
    /// [`Self::baud_rate`] continues to report the active bus rate until
    /// reset. During reset the hardware switches and stored settings are
    /// re-evaluated (Vol. 3 Ed. 1.16 §5-4.2.2).
    #[must_use]
    pub const fn pending_baud_rate(&self) -> BaudRate {
        self.core.configured_baud_rate
    }

    /// Returns `true` if a [`NonvolatileStore`] has been bound to this device.
    #[must_use]
    pub const fn has_storage(&self) -> bool {
        self.core.store.is_some()
    }

    /// Returns a shared reference to the bound [`NonvolatileStore`], if any.
    #[must_use]
    pub const fn storage(&self) -> Option<&S> {
        self.core.store.as_ref()
    }

    /// Returns a mutable reference to the bound [`NonvolatileStore`], if any.
    pub const fn storage_mut(&mut self) -> Option<&mut S> {
        self.core.store.as_mut()
    }

    /// Returns the active Bus-Off Interrupt (`0x03/1/3`) auto-recover setting (`true` = Reset/Restart).
    #[must_use]
    pub const fn restart_on_bus_off(&self) -> bool {
        self.core.restart_on_bus_off
    }

    /// Returns whether a single-attribute service has accessed BOI (`0x03/1/3`).
    ///
    /// Even a failed ordinary read or write can prevent [`Self::bind_storage`].
    /// A Multiple Service Packet records BOI access only if its response fits.
    #[must_use]
    pub const fn boi_accessed(&self) -> bool {
        self.core.boi_accessed
    }

    /// Returns the active node MAC ID.
    #[must_use]
    pub const fn mac(&self) -> MacId {
        self.core.mac
    }

    /// Returns the active CAN bus bit rate.
    #[must_use]
    pub const fn baud_rate(&self) -> BaudRate {
        self.core.baud_rate
    }

    /// Returns the device's CIP Identity Object metadata.
    #[must_use]
    pub const fn identity(&self) -> &Identity {
        &self.core.identity
    }

    /// Returns the current duplicate-MAC / network access state.
    #[must_use]
    pub const fn state(&self) -> NetworkState {
        self.core.state()
    }

    /// Returns the active [`DeviceMode`].
    #[must_use]
    pub const fn mode(&self) -> DeviceMode {
        self.core.mode()
    }

    /// Returns the saturating CAN bus-off counter (`0x03/1/4`).
    #[must_use]
    pub const fn bus_off_counter(&self) -> u8 {
        self.core.bus_off_counter
    }

    /// Returns a snapshot of the device's lightweight saturating diagnostic counters.
    #[cfg(feature = "diagnostics")]
    #[must_use]
    pub const fn diagnostics(&self) -> DeviceDiagnostics {
        self.core.diagnostics
    }

    /// Resets all diagnostic counters returned by [`Self::diagnostics`] back to zero.
    #[cfg(feature = "diagnostics")]
    pub const fn reset_diagnostics(&mut self) {
        self.core.diagnostics = DeviceDiagnostics::ZERO;
    }

    /// Returns a shared reference to the application object dictionary.
    #[must_use]
    pub const fn dictionary(&self) -> &D {
        &self.core.dictionary
    }

    /// Returns a mutable reference to the application object dictionary.
    ///
    /// Direct dictionary calls bypass device checks such as exclusive output
    /// ownership and deferred reply actions. Use [`Self::dispatch`] to exercise
    /// the local CIP object interface.
    pub const fn dictionary_mut(&mut self) -> &mut D {
        &mut self.core.dictionary
    }

    /// Returns the currently configured Poll [`IoMapping`], if Poll is enabled and configured.
    #[must_use]
    pub const fn poll_mapping(&self) -> Option<IoMapping> {
        #[cfg(all(any(feature = "group2-only", feature = "ucmm"), feature = "poll"))]
        if let Some(predefined) = self.core.transport.predefined() {
            return predefined.poll_mapping();
        }
        None
    }

    /// Returns the offered UCMM short message-body formats if running in `DeviceMode::Ucmm`.
    #[must_use]
    pub const fn ucmm_body_formats(&self) -> Option<UcmmBodyFormats> {
        #[cfg(feature = "ucmm")]
        if let CoreTransport::Ucmm(u) = &self.core.transport {
            return Some(u.ucmm.body_formats());
        }
        None
    }

    /// Returns the earliest absolute time in milliseconds for [`Self::on_time`].
    ///
    /// Includes duplicate MAC checks, connection watchdogs, explicit fragment
    /// retries and enabled I/O producer timers. `None` means no timer is armed.
    /// Check [`Self::pending_tx`] independently before sleeping.
    #[must_use]
    pub fn next_deadline(&self) -> Option<u64> {
        let base = self
            .core
            .network
            .next_deadline()
            .into_iter()
            .chain(self.core.transport.next_deadline());
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        {
            base.chain(self.ports.next_deadline()).min()
        }
        #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
        {
            base.min()
        }
    }

    /// Borrows the next pending CAN frame together with its [`TxToken`].
    ///
    /// Capture the token before submitting the frame to the mailbox. Return
    /// it to [`Self::complete_tx`] on the same device. Tokens can wrap.
    #[must_use]
    pub fn pending_tx(&self) -> Option<PendingTx<'_>> {
        self.pending_frame().map(|frame| PendingTx {
            token: self.core.tx_token,
            frame,
        })
    }

    /// Borrows the next pending CAN frame without its transmit token.
    ///
    /// For asynchronous drivers use [`Self::pending_tx`] so a delayed completion
    /// can be checked against the original frame's generation.
    #[must_use]
    pub fn pending_frame(&self) -> Option<&CanFrame> {
        self.core.head_tx.and_then(|src| self.source_frame(src))
    }

    pub(crate) fn source_frame(&self, source: TxSource) -> Option<&CanFrame> {
        match source {
            TxSource::Reply => self.core.reply.as_ref(),
            #[cfg(any(feature = "group2-only", feature = "ucmm"))]
            TxSource::Explicit(origin) => self.ports.port(origin)?.engine.pending(),
            TxSource::Network(net_tok) => self
                .core
                .network
                .pending_tx()
                .filter(|pending| pending.token == net_tok)
                .map(|pending| pending.frame),
            #[cfg(all(
                any(feature = "group2-only", feature = "ucmm"),
                any(feature = "cos", feature = "cyclic")
            ))]
            TxSource::Producer => self
                .core
                .transport
                .predefined()
                .and_then(PredefinedSet::producer_frame),
        }
    }

    // Local operations and timer ticks can retire an in-flight frame without
    // completing its send. Invalidate the token before choosing another source.
    fn refresh_after_state_change(&mut self, previous: Option<CanFrame>) {
        if let Some(head) = self.core.head_tx
            && self.source_frame(head) != previous.as_ref()
        {
            self.core.tx_token = self.core.tx_token.next();
        }
        self.refresh_tx_head();
    }

    pub(crate) fn refresh_tx_head(&mut self) {
        if let Some(current) = self.core.head_tx
            && self.source_frame(current).is_some()
        {
            return;
        }
        let network_source = self
            .core
            .network
            .pending_tx()
            .map(|pending| TxSource::Network(pending.token));
        let candidates = [
            Some(TxSource::Reply),
            #[cfg(any(feature = "group2-only", feature = "ucmm"))]
            Some(TxSource::Explicit(ExplicitOrigin::Predefined)),
            #[cfg(feature = "ucmm")]
            Some(TxSource::Explicit(ExplicitOrigin::Ucmm)),
            network_source,
            #[cfg(all(
                any(feature = "group2-only", feature = "ucmm"),
                any(feature = "cos", feature = "cyclic")
            ))]
            Some(TxSource::Producer),
        ];
        self.core.head_tx = candidates
            .into_iter()
            .flatten()
            .find(|&src| self.source_frame(src).is_some());
    }
}

impl<D, S, const EXP_CAP: usize, const IO_CAP: usize> Device<D, S, EXP_CAP, IO_CAP> {
    /// Activates optional nonvolatile attributes after loading their persisted values.
    ///
    /// Must be called at most once before BOI (`0x03/1/3`) is accessed and before the node
    /// reaches [`NetworkState::Online`] or [`NetworkState::CommunicationFault`]. All
    /// fallible storage reads and hardware-switch sync writes complete before live device
    /// state is modified; on error, the device remains unchanged with `has_storage() == false`.
    /// A change of MAC ID or baud rate restarts duplicate address checks and invalidates the
    /// previous [`TxToken`]. Unchanged MAC ID and baud rate preserve any pending check or wait timer.
    ///
    /// # Examples
    ///
    /// ```
    /// use devicenet_core::{CipError, MacId, ObjectPath, StaticDictionary};
    /// use devicenet_device::{Device, DeviceConfig, Identity, NonvolatileStore};
    ///
    /// struct MemoryStore(Option<u8>);
    /// impl NonvolatileStore for MemoryStore {
    ///     fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
    ///         if key == ObjectPath::attribute(3, 1, 3) && let Some(v) = self.0 {
    ///             *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = v;
    ///             return Ok(Some(1));
    ///         }
    ///         Ok(None)
    ///     }
    ///     fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
    ///         if key == ObjectPath::attribute(3, 1, 3) {
    ///             self.0 = data.first().copied();
    ///         }
    ///         Ok(())
    ///     }
    /// }
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let identity = Identity {
    ///     vendor_id: 1, device_type: 0x1A, product_code: 1,
    ///     major_revision: 1, minor_revision: 1, serial_number: 1,
    /// };
    /// let mut device: Device<_, MemoryStore> =
    ///     Device::new(DeviceConfig::new(MacId::try_from(2)?, identity), StaticDictionary::new());
    /// device.bind_storage(MemoryStore(Some(1)))?;
    /// assert!(device.restart_on_bus_off());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ObjectStateConflict`] if storage is already bound, BOI was
    /// already accessed, or the device is already [`NetworkState::Online`] or
    /// [`NetworkState::CommunicationFault`], [`CipError::StoreOperationFailure`] if
    /// a present key has a length other than one byte or the BOI value exceeds
    /// one, or any error propagated from [`NonvolatileStore::load`] or
    /// [`NonvolatileStore::save`]. Invalid software MAC IDs or baud selectors
    /// leave the configured startup values unchanged. Earlier successful writes
    /// to the store remain visible if a later write fails.
    pub fn bind_storage(&mut self, mut store: S) -> Result<(), CipError>
    where
        S: NonvolatileStore,
    {
        if self.core.store.is_some()
            || self.core.boi_accessed
            || matches!(
                self.state(),
                NetworkState::Online | NetworkState::CommunicationFault
            )
        {
            return Err(CipError::ObjectStateConflict);
        }
        let restart = match load_nv_byte(&mut store, BUS_OFF_INTERRUPT)? {
            None | Some(0) => false,
            Some(1) => true,
            Some(_) => return Err(CipError::StoreOperationFailure),
        };
        let nv_mac = load_nv_byte(&mut store, DEVICENET_MAC)?;
        let nv_baud = load_nv_byte(&mut store, DEVICENET_BAUD)?;

        // Run all fallible NV hardware-sync writes BEFORE mutating live device state.
        let next_mac = match self.core.switches.mac.mode {
            ActiveMacMode::Software => nv_mac.and_then(MacId::new),
            ActiveMacMode::Hardware { mac, sync_nv: true } => {
                // Vol. 3 Ed. 1.16 §5-4.2.1: sync valid HW switch MAC into NV on boot/reset if changed.
                let raw = mac.get();
                if nv_mac != Some(raw) {
                    store.save(DEVICENET_MAC, &[raw])?;
                }
                None
            }
            ActiveMacMode::Hardware { sync_nv: false, .. } => None,
        };
        let next_baud = match self.core.switches.baud.mode {
            ActiveBaudMode::Software => nv_baud.and_then(BaudRate::from_u8),
            ActiveBaudMode::Hardware {
                baud,
                sync_nv: true,
            } => {
                // Vol. 3 Ed. 1.16 §5-4.2.2: sync valid HW switch baud into NV on boot/reset if changed.
                let raw = baud.as_u8();
                if nv_baud != Some(raw) {
                    store.save(DEVICENET_BAUD, &[raw])?;
                }
                None
            }
            ActiveBaudMode::Hardware { sync_nv: false, .. } => None,
        };

        // Commit live state atomically once all storage I/O succeeded.
        // Table 5-4.3: switch-change latches are cleared only at power-up
        // or reset. Loading storage may change a mismatch, not the history.
        let mac_changed = next_mac.is_some_and(|new_mac| new_mac != self.core.mac);
        let baud_changed = next_baud.is_some_and(|new_baud| new_baud != self.core.baud_rate);
        if let Some(new_mac) = next_mac {
            self.core.mac = new_mac;
        }
        if let Some(new_baud) = next_baud {
            self.core.baud_rate = new_baud;
            self.core.configured_baud_rate = new_baud;
        }
        if (mac_changed || baud_changed) && self.mode() != DeviceMode::Local {
            // Vol. 3 Ed. 1.16 §§5-4.2.1/.2, 2-3.3: only a check on the new MAC/baud can
            // start its wait. Retire the driver-visible token as well as the network slot.
            self.core.tx_token = self.core.tx_token.next();
            self.core.head_tx = None;
            self.core.network.set_mac_at(self.core.mac, self.core.now);
        }
        self.core
            .switches
            .refresh_mismatches(self.core.mac, self.core.baud_rate);
        self.core.restart_on_bus_off = restart;
        self.core.store = Some(store);
        self.refresh_tx_head();
        Ok(())
    }

    /// Updates live hardware MAC and baud switch readings (`0x03/1/6..=9`).
    ///
    /// Per `DeviceNet` Vol. 3 Ed. 1.16 §5-4.2.1/.2:
    /// - Keeps the active boot/reset `Hardware`/`Software` mode intact until reset.
    /// - Updates live switch values (`Attr 8` / `Attr 9`).
    /// - Latches `Attr 6` (`MACID_Switch_Changed`) when `mac_switch != boot_mac_value`, and
    ///   `Attr 7` (`BaudRate_Switch_Changed`) when `baud_switch != boot_baud_value`
    ///   (including dialing baud from `0..=2` to `PGM >= 3`).
    /// - Recomputes live mismatch flags (`mac_switch <= 63 && mac_switch != active_mac`,
    ///   `baud_switch <= 2 && baud_switch != active_baud`) without latching so dialing back or
    ///   to PGM clears Identity Bit 8 (`0x0100` `MINOR_RECOVERABLE_FAULT`) immediately.
    ///
    /// An invalid sample is ignored as a pair. Use [`SwitchConfig::valid_readings`]
    /// to detect readings outside Table 5-4.3 before submitting them.
    pub fn update_hardware_switches(&mut self, mac_switch: u8, baud_switch: u8) {
        if !SwitchConfig::valid_readings(mac_switch, baud_switch) {
            return;
        }
        self.core
            .switches
            .update_live(mac_switch, baud_switch, self.core.mac, self.core.baud_rate);
    }

    /// Returns structured indicator status inputs for driving ODVA Vol. 3 Ch. 9 MS/NS LEDs.
    ///
    /// Module fault flags exclude network-only [`NetworkState::CommunicationFault`], and
    /// `has_io_timed_out` reads the connection table directly so it is never masked by
    /// Extended Device Status faults.
    #[must_use]
    pub fn indicator_status(&self) -> IndicatorStatus
    where
        D: ObjectDictionary,
    {
        let net_state = self.state();
        let online = net_state == NetworkState::Online;
        let app_status = self
            .core
            .dictionary
            .identity_status()
            .intersection(IdentityStatus::APPLICATION_MASK);
        let mut switch_mismatches = SwitchMismatches::NONE;
        if self.core.switches.mac.mismatch {
            switch_mismatches |= SwitchMismatches::MAC;
        }
        if self.core.switches.baud.mismatch {
            switch_mismatches |= SwitchMismatches::BAUD;
        }
        let mut module_faults = ModuleFaults::NONE;
        if app_status.contains(IdentityStatus::MINOR_RECOVERABLE_FAULT)
            || !switch_mismatches.is_empty()
        {
            module_faults |= ModuleFaults::MINOR_RECOVERABLE;
        }
        if app_status.contains(IdentityStatus::MAJOR_RECOVERABLE_FAULT) {
            module_faults |= ModuleFaults::MAJOR_RECOVERABLE;
        }
        if app_status.contains(IdentityStatus::MAJOR_UNRECOVERABLE_FAULT) {
            module_faults |= ModuleFaults::UNRECOVERABLE;
        }
        IndicatorStatus {
            net_state,
            has_established_conn: online && self.core.transport.has_established_connection(),
            has_io_timed_out: online && self.core.transport.has_io_timed_out(),
            module_faults,
            switch_mismatches,
        }
    }

    /// Selects the short message-body formats offered for dynamic UCMM connections
    /// (`DeviceNet` Vol. 3 Table 2-7.4).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ServiceNotSupported`] if this instance is not in UCMM mode
    /// (`DeviceMode::Ucmm`, requires the `ucmm` feature), or
    /// [`CipError::ObjectStateConflict`] if a dynamic connection is already open.
    pub fn set_ucmm_body_formats(&mut self, formats: UcmmBodyFormats) -> Result<(), CipError> {
        #[cfg(feature = "ucmm")]
        if let CoreTransport::Ucmm(u) = &mut self.core.transport {
            return u.ucmm.set_body_formats(formats);
        }
        let _ = formats;
        Err(CipError::ServiceNotSupported)
    }

    /// Sets the Change-of-State sampling period in milliseconds.
    ///
    /// Use zero to sample on [`Self::notify_cos_dirty`] or heartbeat only.
    /// Has no effect without an active network transport and COS/cyclic support.
    pub fn set_cos_sample_period_ms(&mut self, period_ms: u64) {
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        if let Some(predefined) = self.core.transport.predefined_mut() {
            predefined.set_cos_sample_period_ms(period_ms, self.core.now);
        }
        let _ = period_ms;
    }

    /// Notifies an established Change-of-State producer that application inputs changed.
    ///
    /// This may queue a CAN frame immediately. Inspect [`Self::pending_tx`]
    /// after the call. In local mode or without event support this is a no-op.
    pub fn notify_cos_dirty(&mut self)
    where
        D: ObjectDictionary,
    {
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        if let Some(predefined) = self.core.transport.predefined_mut() {
            predefined.mark_cos_dirty();
            self.core.synchronize_io();
            self.refresh_tx_head();
        }
    }

    /// Takes and clears the latched Acknowledge Handler Retry Limit Reached event.
    ///
    /// Returns `false` when no event is pending or the [handler is disabled](DeviceMode::has_ack_handler).
    /// See CIP Vol. 1 Table 5A-31.7.
    pub fn take_retry_limit_reached(&mut self) -> bool {
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        if let Some(predefined) = self.core.transport.predefined_mut() {
            return predefined.take_retry_limit_reached();
        }
        false
    }

    /// Configures a predefined endpoint before it has been allocated.
    ///
    /// For [`PredefinedConnection::Poll`], the first valid mapping configured is also
    /// retained as the factory-default Poll mapping restored on
    /// [`devicenet_core::ResetKind::RestoreDefaults`].
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ServiceNotSupported`] when the transport or feature is disabled,
    /// [`CipError::ObjectStateConflict`] if the predefined set is already owned, or
    /// [`CipError::InvalidParameter`] if sizes exceed `IO_CAP` or Bit-Strobe limits.
    pub fn configure_predefined(
        &mut self,
        kind: PredefinedConnection,
        mapping: IoMapping,
    ) -> Result<(), CipError> {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if let Some(predefined) = self.core.transport.predefined_mut() {
            return predefined.configure(kind, mapping);
        }
        let _ = (kind, mapping);
        Err(CipError::ServiceNotSupported)
    }

    /// Resolves and configures a predefined connection's Assembly pair via [`IoAssemblyMap`].
    ///
    /// # Errors
    ///
    /// Returns any [`CipError`] from [`IoAssemblyMap::predefined_mapping`],
    /// [`CipError::InvalidParameter`] if returned instances do not match `pair`,
    /// or any error from [`Self::configure_predefined`].
    pub fn select_predefined(
        &mut self,
        kind: PredefinedConnection,
        pair: IoAssemblyPair,
    ) -> Result<(), CipError>
    where
        D: IoAssemblyMap,
    {
        let map = self.core.dictionary.predefined_mapping(kind, pair)?;
        if map.instances() != pair {
            return Err(CipError::InvalidParameter);
        }
        self.configure_predefined(kind, map)
    }

    /// Binds manually described Poll Assembly Data endpoints before allocation.
    ///
    /// # Errors
    ///
    /// Returns any [`CipError`] from [`Self::configure_predefined`].
    pub fn configure_poll(&mut self, mapping: IoMapping) -> Result<(), CipError> {
        self.configure_predefined(PredefinedConnection::Poll, mapping)
    }

    /// Binds a Poll input/output pair with sizes and directions verified by the dictionary.
    ///
    /// # Errors
    ///
    /// Returns any [`CipError`] from [`IoAssemblyMap::poll_mapping`],
    /// [`CipError::InvalidParameter`] if instances mismatch, or any error from
    /// [`Self::configure_poll`].
    pub fn select_poll(&mut self, pair: IoAssemblyPair) -> Result<(), CipError>
    where
        D: IoAssemblyMap,
    {
        let map = self.core.dictionary.poll_mapping(pair)?;
        if map.instances() != pair {
            return Err(CipError::InvalidParameter);
        }
        self.configure_poll(map)
    }

    /// Binds optional Assembly images on the two COS/cyclic acknowledgement paths.
    ///
    /// Passing [`IoMapping::EMPTY`] clears any previously configured ACK Assembly mapping.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ServiceNotSupported`] when COS/cyclic is disabled or the device is
    /// in [`DeviceMode::Local`], [`CipError::ObjectStateConflict`] if owned, or
    /// [`CipError::InvalidParameter`] if sizes exceed `IO_CAP`.
    pub fn configure_ack(&mut self, mapping: IoMapping) -> Result<(), CipError> {
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        if let Some(predefined) = self.core.transport.predefined_mut() {
            return predefined.configure_ack(mapping);
        }
        let _ = mapping;
        Err(CipError::ServiceNotSupported)
    }

    /// Resolves and binds optional COS/cyclic ACK Assembly images via [`IoAssemblyMap`].
    ///
    /// Passing [`IoAssemblyPair::EMPTY`] clears the mapping without consulting the
    /// dictionary. Otherwise the configured event connection chooses the mapping.
    /// If both modes are available and neither is configured yet, the dictionary
    /// is asked for COS first, then cyclic on failure.
    ///
    /// # Errors
    ///
    /// Returns any [`CipError`] from [`IoAssemblyMap::predefined_mapping`],
    /// [`CipError::InvalidParameter`] on instance mismatch, or any error from
    /// [`Self::configure_ack`].
    pub fn select_ack(&mut self, pair: IoAssemblyPair) -> Result<(), CipError>
    where
        D: IoAssemblyMap,
    {
        #[cfg(not(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        )))]
        {
            let _ = pair;
            Err(CipError::ServiceNotSupported)
        }
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        {
            let Some(predefined) = self.core.transport.predefined() else {
                return Err(CipError::ServiceNotSupported);
            };
            if pair.is_empty() {
                return self.configure_ack(IoMapping::EMPTY);
            }
            let map = predefined.ack_mapping(&self.core.dictionary, pair)?;
            if map.instances() != pair {
                return Err(CipError::InvalidParameter);
            }
            self.configure_ack(map)
        }
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    Device<D, S, EXP_CAP, IO_CAP>
{
    /// Handles a local request without synthesizing CAN ownership or watchdog activity.
    ///
    /// Uses the same unified [`ExplicitError`] representation as on-wire explicit messaging,
    /// preserving additional CIP status bytes for both built-in and vendor objects.
    /// The request path selects class-level services with instance zero.
    /// Success returns the length of service data written to `output`, excluding
    /// the service code. Local Identity reset and MAC ID changes apply immediately.
    /// An explicit write to an Assembly output held by an active I/O connection
    /// fails with [`CipError::ObjectStateConflict`].
    ///
    /// # Examples
    ///
    /// ```
    /// # use devicenet_core::StaticDictionary;
    /// # use devicenet_device::{Device, DeviceConfig, Identity, MacId, Request};
    /// # let id = Identity { vendor_id: 1, device_type: 0x1a, product_code: 1,
    /// #                     major_revision: 1, minor_revision: 1, serial_number: 42 };
    /// # let cfg = DeviceConfig::new(MacId::new(5).unwrap(), id);
    /// # let mut device: Device<_> = Device::new(cfg, StaticDictionary::new());
    /// use devicenet_core::protocol::{attr, class_id};
    /// let mut out = [0; 2];
    /// let request = Request::get_attribute(class_id::DEVICENET, 0, attr::CLASS_REVISION);
    /// assert_eq!(device.dispatch(request, &mut out), Ok(2));
    /// assert_eq!(u16::from_le_bytes(out), 2);
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an [`ExplicitError`] if the addressed class, instance, attribute, service, or
    /// payload is unsupported or conflicts with active I/O state, or if `output` is too small.
    /// A service code with the response bit set fails with [`CipError::InvalidParameter`]
    /// before invoking any application callback.
    /// With `multiple-service-packet`, [`CipError::EmbeddedServiceError`] means
    /// at least one embedded service failed. Successful siblings may already
    /// have updated state. Do not retry a batch assuming it was rolled back.
    pub fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        if request.service & service::REPLY_BIT != 0 {
            return Err(CipError::InvalidParameter.into());
        }
        let prev_frame = self.pending_frame().copied();
        let res = self.core.dispatch_request(
            exp_cap_u16::<EXP_CAP>(),
            request,
            output,
            DispatchOrigin::Local,
        );
        self.reconcile_closed_ports();
        self.refresh_after_state_change(prev_frame);
        res
    }

    /// Accepts a received CAN frame, returning [`ReceiveBusy`] before mutating application state.
    ///
    /// Driver loopback of local transmissions must be filtered by the adapter.
    /// An ignored frame also returns `Ok(())`. Check [`Self::pending_tx`]
    /// after each accepted frame for a reply or fragment acknowledgment.
    ///
    /// # Errors
    ///
    /// Returns [`ReceiveBusy`] when the device already holds a pending transmit frame
    /// that must be drained before accepting a frame requiring a reply.
    /// Keep the original frame and retry after [`Self::complete_tx`].
    /// Diagnostic counters include retried receive attempts.
    pub fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        #[cfg(feature = "diagnostics")]
        self.core.diagnostics.inc_rx_frames();
        match self.core.network.receive_duplicate(frame) {
            Ok(DuplicateFrame::Matched) => {
                if self.state() == NetworkState::CommunicationFault {
                    self.clear_connections();
                }
                self.refresh_tx_head();
                return Ok(());
            }
            Ok(DuplicateFrame::Ignored) => {}
            Err(ReceiveBusy) => {
                #[cfg(feature = "diagnostics")]
                self.core.diagnostics.inc_rx_busy_drops();
                return Err(ReceiveBusy);
            }
        }
        if self.state() != NetworkState::Online {
            #[cfg(feature = "diagnostics")]
            self.core.diagnostics.inc_silent_drop_inactive_state();
            return Ok(());
        }
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let result = self.dispatch_online_frame(frame);
        #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
        let result = Ok(());
        #[cfg(feature = "diagnostics")]
        if result.is_err() {
            self.core.diagnostics.inc_rx_busy_drops();
        }
        self.refresh_tx_head();
        result
    }

    /// Advances the network, connection, fragmentation and producer timers.
    ///
    /// `now_ms` is an absolute millisecond timestamp in the time domain of
    /// [`DeviceConfig::boot_time_ms`]. Older timestamps never move time backwards.
    /// A timeout can invalidate the token of an in-flight frame.
    /// Expired connection watchdogs signal [`ObjectDictionary::connection_timed_out`]
    /// before applying the configured action. Closing I/O bindings then signal
    /// [`ObjectDictionary::io_connection_closed`].
    pub fn on_time(&mut self, now_ms: u64) {
        self.core.now = self.core.now.max(now_ms);
        let prev_frame = self.pending_frame().copied();
        self.core.network.on_time(self.core.now);
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let before = self.core.io_bindings();
        self.core
            .transport
            .on_time(self.core.now, &mut self.core.dictionary);
        self.reconcile_closed_ports();
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        {
            let aborted = self.ports.on_time(
                self.core.now,
                #[cfg(feature = "diagnostics")]
                &mut self.core.diagnostics,
            );
            if aborted.predefined {
                self.core
                    .pending_reply_actions
                    .clear_for(ExplicitOrigin::Predefined);
            }
            #[cfg(feature = "ucmm")]
            if aborted.ucmm {
                self.core
                    .pending_reply_actions
                    .clear_for(ExplicitOrigin::Ucmm);
            }
            self.core.bindings_changed(before);
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            self.core.synchronize_io();
        }
        self.refresh_after_state_change(prev_frame);
    }

    /// Completes a pending transmission if `token` matches the active [`TxToken`].
    ///
    /// With [`TxOutcome::Sent`] this advances the queue and may commit a
    /// deferred reset, MAC ID change or reassembled request. [`TxOutcome::Retry`]
    /// keeps the frame pending. Return the token captured by [`Self::pending_tx`].
    ///
    /// Returns [`TxCompletion::Stale`] when no matching frame remains, for
    /// example after reset, bus-off or a prior successful transmission.
    pub fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        if token != self.core.tx_token {
            return TxCompletion::Stale;
        }
        self.apply_tx_result(outcome)
    }

    /// Reports an outcome for the current frame without checking a token.
    ///
    /// Use only with synchronous drivers that cannot deliver a stale completion.
    /// For interrupt-driven mailboxes, use [`Self::complete_tx`].
    pub fn tx_result(&mut self, outcome: TxOutcome) {
        let _completion = self.apply_tx_result(outcome);
    }

    fn record_sent(&mut self) {
        #[cfg(feature = "diagnostics")]
        self.core.diagnostics.inc_tx_frames();
        self.core.tx_token = self.core.tx_token.next();
    }

    fn apply_tx_result(&mut self, outcome: TxOutcome) -> TxCompletion {
        let Some(head) = self.core.head_tx else {
            return TxCompletion::Stale;
        };
        if self.source_frame(head).is_none() {
            self.refresh_tx_head();
            return TxCompletion::Stale;
        }
        let sent = outcome == TxOutcome::Sent;
        if let TxSource::Network(net_tok) = head
            && self
                .core
                .network
                .complete_tx_at(net_tok, outcome, self.core.now)
                == TxCompletion::Stale
        {
            self.refresh_tx_head();
            return TxCompletion::Stale;
        }
        if sent {
            self.record_sent();
        }
        match head {
            TxSource::Reply => {
                if sent && let Some(previous) = self.core.reply.take() {
                    #[cfg(all(
                        any(feature = "group2-only", feature = "ucmm"),
                        any(
                            feature = "poll",
                            feature = "multicast-poll",
                            feature = "cos",
                            feature = "cyclic"
                        )
                    ))]
                    if let Some(predefined) = self.core.transport.predefined_mut() {
                        self.core.reply =
                            predefined.next_io_continuation(previous.id(), self.core.mac);
                    }
                    #[cfg(not(all(
                        any(feature = "group2-only", feature = "ucmm"),
                        any(
                            feature = "poll",
                            feature = "multicast-poll",
                            feature = "cos",
                            feature = "cyclic"
                        )
                    )))]
                    let _ = previous;
                }
            }
            #[cfg(any(feature = "group2-only", feature = "ucmm"))]
            TxSource::Explicit(origin) => self.complete_explicit_port(origin, outcome),
            #[cfg(all(
                any(feature = "group2-only", feature = "ucmm"),
                any(feature = "cos", feature = "cyclic")
            ))]
            TxSource::Producer => {
                let mac = self.core.mac;
                let now = self.core.now;
                if let Some(predefined) = self.core.transport.predefined_mut() {
                    predefined.producer_sent(outcome, now);
                    // Re-arbitrate after the final fragment so a fresh production
                    // cannot starve a queued Duplicate MAC reply (Vol. 3 §2-3.1).
                    if sent && predefined.producer_frame().is_none() {
                        self.core.head_tx = None;
                    }
                    predefined.synchronize_io(mac, now, &mut self.core.dictionary);
                }
            }
            TxSource::Network(_) => {} // handled before record_sent
        }
        self.refresh_tx_head();
        TxCompletion::Applied
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn dispatch_online_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        #[cfg(feature = "multiple-service-packet")]
        if self.receive_closing_ack(frame)? {
            return Ok(());
        }
        let tx_state = if self.pending_frame().is_some() {
            TxAvailability::Busy
        } else {
            TxAvailability::Ready
        };
        if let Some(predefined) = self.core.transport.predefined_mut() {
            #[cfg(any(feature = "cos", feature = "cyclic"))]
            if predefined.consume_ack(
                self.core.mac,
                frame,
                self.core.now,
                &mut self.core.dictionary,
                #[cfg(feature = "diagnostics")]
                &mut self.core.diagnostics,
            ) {
                // An ACK can unblock a pending change immediately.
                self.core.synchronize_io();
                return Ok(());
            }
            if let Some(res) = predefined.receive_io(
                self.core.mac,
                frame,
                self.core.now,
                tx_state,
                &mut self.core.dictionary,
                #[cfg(feature = "diagnostics")]
                &mut self.core.diagnostics,
            ) {
                if let Some(reply) = res? {
                    self.core.reply = Some(reply);
                }
                return Ok(());
            }
        }
        match self.mode() {
            DeviceMode::Local => Ok(()),
            #[cfg(feature = "group2-only")]
            DeviceMode::Group2Only => self.receive_group2(frame),
            #[cfg(feature = "ucmm")]
            DeviceMode::Ucmm => self.receive_ucmm(frame),
        }
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize> Node
    for Device<D, S, EXP_CAP, IO_CAP>
{
    fn on_frame(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        Self::on_frame(self, frame)
    }

    fn on_time(&mut self, now_ms: u64) {
        Self::on_time(self, now_ms);
    }

    fn next_deadline(&self) -> Option<u64> {
        Self::next_deadline(self)
    }

    fn pending_tx(&self) -> Option<PendingTx<'_>> {
        Self::pending_tx(self)
    }

    fn complete_tx(&mut self, token: TxToken, outcome: TxOutcome) -> TxCompletion {
        Self::complete_tx(self, token, outcome)
    }
}
