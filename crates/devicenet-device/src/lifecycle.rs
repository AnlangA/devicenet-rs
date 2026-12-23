//! Device reset, bus-off recovery, MAC ID transition, and I/O binding lifecycle hooks.

use crate::config::DeviceMode;
use crate::device::{Device, DeviceCore};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::device::{PortReplyAction, TxSource};
use crate::persistence::{
    BUS_OFF_INTERRUPT, DEVICENET_BAUD, DEVICENET_MAC, NonvolatileStore, load_nv_byte,
    sync_nv_byte_if_changed,
};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::predefined::{Bindings, PredefinedSet};
use crate::switches::{ActiveBaudMode, ActiveMacMode};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::transport::ExplicitOrigin;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::CanFrame;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::PredefinedConnection;
#[cfg(all(
    any(feature = "group2-only", feature = "ucmm"),
    feature = "multiple-service-packet"
))]
use devicenet_core::protocol::general_status;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::protocol::{can_id, fragment, service};
use devicenet_core::{BaudRate, CipError, MacId, NetworkState, ObjectDictionary, ResetKind};

impl<D: ObjectDictionary, S, const IO_CAP: usize> DeviceCore<D, S, IO_CAP> {
    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) fn io_bindings(&self) -> Bindings {
        self.transport
            .predefined()
            .map_or_else(Bindings::default, PredefinedSet::io_bindings)
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) fn bindings_changed(&mut self, before: Bindings) {
        let after = self.io_bindings();
        for ((kind, old), (_, new)) in before.entries().into_iter().zip(after.entries()) {
            if old != new
                && let Some(pair) = old
            {
                let closed_reply_id = match kind {
                    PredefinedConnection::Poll => {
                        Some(can_id::Group1Message::Poll.can_id(self.mac))
                    }
                    PredefinedConnection::BitStrobe => {
                        Some(can_id::Group1Message::BitStrobe.can_id(self.mac))
                    }
                    PredefinedConnection::MulticastPoll => {
                        Some(can_id::Group1Message::MulticastPoll.can_id(self.mac))
                    }
                    PredefinedConnection::Explicit
                    | PredefinedConnection::ChangeOfState
                    | PredefinedConnection::Cyclic => None,
                };
                if let Some(reply_id) = closed_reply_id
                    && self.reply.is_some_and(|frame| frame.id() == reply_id)
                {
                    self.reply = None;
                    if self.head_tx == Some(TxSource::Reply) {
                        self.head_tx = None;
                        self.tx_token = self.tx_token.next();
                    }
                }
                if let Some(predefined) = self.transport.predefined_mut() {
                    predefined.clear_io_run(kind);
                }
                self.dictionary.io_connection_closed(pair);
            }
        }
    }

    #[cfg(all(
        any(feature = "group2-only", feature = "ucmm"),
        any(feature = "cos", feature = "cyclic")
    ))]
    pub(crate) fn synchronize_io(&mut self) {
        let Some(predefined) = self.transport.predefined_mut() else {
            return;
        };
        let previous = predefined.producer_generation();
        predefined.synchronize_io(self.mac, self.now, &mut self.dictionary);
        if self.head_tx == Some(TxSource::Producer) && previous != predefined.producer_generation()
        {
            self.tx_token = self.tx_token.next();
        }
    }

    pub(crate) fn clear_core_connections(&mut self) {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let before = self.io_bindings();
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        {
            self.pending_reply_actions.clear_all();
            self.ports_need_reset = true;
        }
        self.tx_token = self.tx_token.next();
        self.head_tx = None;
        self.transport.reset(self.now);
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        self.bindings_changed(before);
        self.reply = None;
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const IO_CAP: usize> DeviceCore<D, S, IO_CAP> {
    pub(crate) fn reset_with_core_and_mac(
        &mut self,
        kind: ResetKind,
        pending_mac: Option<MacId>,
    ) -> Result<(), CipError> {
        if kind == ResetKind::RestoreDefaults {
            if let Some(store) = &mut self.store {
                store.clear_all()?;
            }
            self.restart_on_bus_off = false;
            self.transport.restore_defaults();
        }
        self.apply_core_reset_state_with_mac(kind, pending_mac)
    }

    pub(crate) fn apply_core_reset_state_with_mac(
        &mut self,
        kind: ResetKind,
        pending_mac: Option<MacId>,
    ) -> Result<(), CipError> {
        self.clear_core_connections();
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        if let Some(predefined) = self.transport.predefined_mut() {
            predefined.reset_ack_handler();
        }
        self.bus_off_counter = 0;
        let previous_baud_mode = self.switches.baud.mode;
        self.switches.latch_on_reset();

        // After clear_all succeeds, the reset is committed. Run all callbacks
        // and restart admission even when a switch or application hook fails.
        let mac_result = self.reset_mac_address(kind, pending_mac);
        let baud_result = self.reset_baud_rate(kind, previous_baud_mode);
        let boi_result = self.reset_bus_off_policy(kind);
        let app_result = self.dictionary.try_reset_application(kind);
        if self.mode() != DeviceMode::Local {
            self.network.set_mac_at(self.mac, self.now);
        }
        app_result.and(mac_result).and(baud_result).and(boi_result)
    }

    fn reset_bus_off_policy(&mut self, kind: ResetKind) -> Result<(), CipError> {
        // Vol. 3 Table 5-4.3: BOI is nonvolatile. A store may provide only
        // per-key writes. A missing key already defaults to hold-in-reset.
        if kind == ResetKind::RestoreDefaults
            && let Some(store) = &mut self.store
            && load_nv_byte(store, BUS_OFF_INTERRUPT)?.is_some_and(|raw| raw != 0)
        {
            store.save(BUS_OFF_INTERRUPT, &[0])?;
        }
        Ok(())
    }

    fn reset_mac_address(
        &mut self,
        kind: ResetKind,
        pending_mac: Option<MacId>,
    ) -> Result<(), CipError> {
        match self.switches.mac.mode {
            ActiveMacMode::Hardware { mac, sync_nv } => {
                self.mac = mac;
                if sync_nv && let Some(store) = &mut self.store {
                    sync_nv_byte_if_changed(store, DEVICENET_MAC, mac.get())?;
                }
            }
            ActiveMacMode::Software if kind == ResetKind::RestoreDefaults => {
                // Vol. 3 §5-4.2.1: the application's startup address may
                // differ from the mandatory out-of-box software address.
                self.mac = MacId::OUT_OF_BOX;
                // An empty store means "use the application's startup config".
                // Store the reset value explicitly so a cold boot cannot undo it.
                if let Some(store) = &mut self.store {
                    sync_nv_byte_if_changed(store, DEVICENET_MAC, self.mac.get())?;
                }
            }
            ActiveMacMode::Software => {
                if let Some(mac) = pending_mac {
                    self.mac = mac;
                } else if let Some(store) = &mut self.store
                    && let Some(mac) = load_nv_byte(store, DEVICENET_MAC)?.and_then(MacId::new)
                {
                    self.mac = mac;
                }
            }
        }
        Ok(())
    }

    fn reset_baud_rate(
        &mut self,
        kind: ResetKind,
        previous_mode: ActiveBaudMode,
    ) -> Result<(), CipError> {
        match self.switches.baud.mode {
            ActiveBaudMode::Hardware { baud, sync_nv } => {
                self.baud_rate = baud;
                self.configured_baud_rate = baud;
                if sync_nv && let Some(store) = &mut self.store {
                    sync_nv_byte_if_changed(store, DEVICENET_BAUD, baud.as_u8())?;
                }
            }
            ActiveBaudMode::Software => {
                // Vol. 3 §5-4.2.2: apply a software selection on Type 0 reset.
                // Without a store, the configured rate survives a soft reset.
                // A newly disabled hardware switch has no software selection.
                let baud = match (kind, &mut self.store) {
                    (ResetKind::PowerCycle, Some(store)) => load_nv_byte(store, DEVICENET_BAUD)?
                        .and_then(BaudRate::from_u8)
                        .unwrap_or(BaudRate::Baud125k),
                    (ResetKind::PowerCycle, None) if previous_mode.is_software() => {
                        self.configured_baud_rate
                    }
                    _ => BaudRate::Baud125k,
                };
                self.configured_baud_rate = baud;
                self.baud_rate = baud;
                if kind == ResetKind::RestoreDefaults
                    && let Some(store) = &mut self.store
                {
                    sync_nv_byte_if_changed(store, DEVICENET_BAUD, baud.as_u8())?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn apply_mac_change_core(&mut self, new_mac: MacId) {
        self.clear_core_connections();
        self.mac = new_mac;
        self.switches.refresh_mac_mismatch(new_mac);
        if self.mode() != DeviceMode::Local {
            self.network.set_mac_at(new_mac, self.now);
        }
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    Device<D, S, EXP_CAP, IO_CAP>
{
    /// Reports a CAN bus-off condition and invalidates outstanding transmit tokens.
    ///
    /// An online device with [BOI](Self::restart_on_bus_off) enabled restarts duplicate
    /// MAC ID detection. Otherwise a network device enters
    /// [`NetworkState::CommunicationFault`] and ignores further bus-off indications
    /// until reset. Each accepted event increments [`Self::bus_off_counter`] up to 255.
    /// Local mode only updates the counter and clears pending connections.
    /// See `DeviceNet` Vol. 3 Ed. 1.16 §§2-3.1 and 5-4.2.3.
    pub fn bus_off(&mut self) {
        if self.mode() != DeviceMode::Local
            && !matches!(self.state(), NetworkState::Checking | NetworkState::Online)
        {
            return;
        }
        self.core.bus_off_counter = self.core.bus_off_counter.saturating_add(1);
        #[cfg(feature = "diagnostics")]
        self.core.diagnostics.inc_bus_off_events();
        let retry = self.state() == NetworkState::Online && self.core.restart_on_bus_off;
        self.clear_connections();
        if self.mode() != DeviceMode::Local {
            if retry {
                self.core.network.reset_at(self.core.now);
            } else {
                self.core.network.bus_off();
            }
        }
        self.refresh_tx_head();
    }

    /// Performs a best-effort power cycle (Identity Reset Type `0`).
    ///
    /// This convenience method discards storage and application errors. Use
    /// [`Self::reset_with`] with [`ResetKind::PowerCycle`] to observe those errors.
    pub fn reset(&mut self) {
        let _best_effort = self.reset_with(ResetKind::PowerCycle);
    }

    /// Resets the device according to `kind` ([`ResetKind::PowerCycle`] or [`ResetKind::RestoreDefaults`]).
    ///
    /// For [`ResetKind::RestoreDefaults`], clears bound nonvolatile storage first, resets
    /// BOI, and restores the initial factory-default Poll [`devicenet_core::IoMapping`]
    /// (CIP Vol. 1 Ed. 3.37 §5A-2.4.1) before reinitializing volatile state.
    /// Software addressing returns to MAC ID 63 and software baud to 125 kbit/s.
    /// Hardware selections retain priority (Vol. 3 §§5-4.2.1–2). After erasing
    /// storage, software selections are saved explicitly for the next cold boot.
    /// An error saving one selection is reported after applying both in RAM.
    ///
    /// # Errors
    ///
    /// If [`NonvolatileStore::clear_all`] fails, the device keeps its current
    /// connections and pending transmissions. The storage provider is responsible
    /// for the atomicity of the erase.
    ///
    /// Once reset starts, the device closes its connections, retires old tokens,
    /// calls [`ObjectDictionary::try_reset_application`] and restarts network
    /// admission even when a hook fails. The returned error is the first failure
    /// in priority order (application, MAC ID, baud rate, BOI). A failed storage read
    /// preserves the prior software setting. Hardware selections still take
    /// effect, with no write to the unreadable key.
    pub fn reset_with(&mut self, kind: ResetKind) -> Result<(), CipError> {
        let res = self.core.reset_with_core_and_mac(kind, None);
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if self.core.take_ports_need_reset() {
            self.ports.reset();
        }
        self.refresh_tx_head();
        res
    }

    /// Resets the device according to `kind` at monotonic time `now_ms` milliseconds.
    ///
    /// Updates the internal clock to `now_ms` (monotonically) before restarting Duplicate
    /// MAC ID admission so the full 1 000 ms wait applies even if [`Self::complete_tx`]
    /// is called before the next [`Self::on_time`] tick. The clock remains
    /// advanced even if erasing persistent defaults fails.
    ///
    /// # Errors
    ///
    /// Propagates the same [`CipError`] conditions as [`Self::reset_with`].
    pub fn reset_with_at(&mut self, kind: ResetKind, now_ms: u64) -> Result<(), CipError> {
        self.core.now = self.core.now.max(now_ms);
        self.reset_with(kind)
    }

    pub(crate) fn clear_connections(&mut self) {
        self.core.clear_core_connections();
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        {
            let _ = self.core.take_ports_need_reset();
            self.ports.reset();
        }
    }

    #[cfg_attr(
        not(any(feature = "group2-only", feature = "ucmm")),
        expect(
            clippy::unused_self,
            reason = "reconciles feature-gated explicit ports when group2-only or ucmm is enabled"
        )
    )]
    pub(crate) fn reconcile_closed_ports(&mut self) {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        {
            if self.core.take_ports_need_reset() || self.state() != NetworkState::Online {
                self.ports.reset();
                self.core.pending_reply_actions.clear_all();
                if self.core.reply.take().is_some()
                    || matches!(
                        self.core.head_tx,
                        Some(TxSource::Reply | TxSource::Explicit(_))
                    )
                {
                    self.core.head_tx = None;
                    self.core.tx_token = self.core.tx_token.next();
                }
                return;
            }
            for origin in [
                ExplicitOrigin::Predefined,
                #[cfg(feature = "ucmm")]
                ExplicitOrigin::Ucmm,
            ] {
                if self.core.transport.port_open(origin) {
                    continue;
                }
                let Some(port) = self.ports.port_mut(origin) else {
                    continue;
                };
                // A Delete/Release embedded in the originating MSP has already
                // freed its objects. Only that reply may outlive the connection.
                #[cfg(feature = "multiple-service-packet")]
                if self
                    .core
                    .pending_reply_actions
                    .get(origin)
                    .closing
                    .is_some()
                    && port.engine.transmitting()
                {
                    continue;
                }
                port.on_connection_closed();
                self.core.pending_reply_actions.clear_for(origin);
            }
        }
    }

    #[cfg(all(test, feature = "group2-only"))]
    pub(crate) fn execute_wire_reset(&mut self, kind: ResetKind) {
        self.execute_wire_reset_with_mac(kind, None);
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) fn execute_wire_reset_with_mac(
        &mut self,
        kind: ResetKind,
        pending_mac: Option<MacId>,
    ) {
        if kind == ResetKind::RestoreDefaults {
            // The wire response is already confirmed. Restore volatile
            // defaults even if the backing store cannot be erased.
            if let Some(store) = &mut self.core.store {
                let _best_effort = store.clear_all();
            }
            self.core.restart_on_bus_off = false;
            self.core.transport.restore_defaults();
        }
        let _best_effort = self.core.apply_core_reset_state_with_mac(kind, pending_mac);
        let _ = self.core.take_ports_need_reset();
        self.ports.reset();
        self.refresh_tx_head();
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) fn apply_mac_change(&mut self, new_mac: MacId) {
        self.core.apply_mac_change_core(new_mac);
        let _ = self.core.take_ports_need_reset();
        self.ports.reset();
        self.refresh_tx_head();
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) fn confirmed_reply_action(
        &mut self,
        origin: ExplicitOrigin,
        frame: &CanFrame,
    ) -> bool {
        const RESET_REPLY: u8 = service::RESET | service::REPLY_BIT;
        const SET_REPLY: u8 = service::SET_ATTRIBUTE_SINGLE | service::REPLY_BIT;
        let Some(action) = self.core.pending_reply_actions.get(origin).action else {
            return false;
        };
        let data = frame.data();
        #[cfg(feature = "multiple-service-packet")]
        let msp_final = is_msp_final_reply(data);
        #[cfg(not(feature = "multiple-service-packet"))]
        let msp_final = false;
        match action {
            PortReplyAction::Reset { kind, pending_mac }
                if msp_final
                    || matches!(data, [header, RESET_REPLY] if header & fragment::EXPLICIT_FRAG_BIT == 0) =>
            {
                self.execute_wire_reset_with_mac(kind, pending_mac);
            }
            PortReplyAction::ChangeMac(new_mac)
                if msp_final
                    || matches!(data, [header, SET_REPLY] if header & fragment::EXPLICIT_FRAG_BIT == 0) =>
            {
                self.apply_mac_change(new_mac);
            }
            _ => return false,
        }
        true
    }
}

#[cfg(all(
    any(feature = "group2-only", feature = "ucmm"),
    feature = "multiple-service-packet"
))]
fn is_msp_final_reply(data: &[u8]) -> bool {
    // CIP Vol. 1 Ed. 3.37 App. A-4.10 & DeviceNet Vol. 3 Ed. 1.16 §§2-7.3.4, 2-9.3:
    // Positive Multiple_Service_Packet replies are always >= 9 bytes (fragmented, ending in
    // KIND_LAST), while mixed-failure replies emit unfragmented [header, 0x94, 0x1E, 0xFF].
    const ERROR_REPLY: u8 = service::ERROR_RESPONSE;
    const EMBEDDED_ERR: u8 = general_status::EMBEDDED_SERVICE_ERROR;
    match data {
        [header, ctrl, ..]
            if header & fragment::EXPLICIT_FRAG_BIT != 0
                && (ctrl >> fragment::KIND_SHIFT) == fragment::KIND_LAST =>
        {
            true
        }
        [header, ERROR_REPLY, EMBEDDED_ERR, _] if header & fragment::EXPLICIT_FRAG_BIT == 0 => true,
        _ => false,
    }
}
