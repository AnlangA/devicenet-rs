//! Device reset, bus-off recovery, MAC ID transition, and I/O binding lifecycle hooks.

use crate::config::DeviceMode;
use crate::device::{Device, DeviceCore};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::device::{ExplicitOrigin, TxSource};
use crate::persistence::{DEVICENET_BAUD, DEVICENET_MAC, NonvolatileStore};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::predefined::{Bindings, PredefinedSet};
use crate::switches::{ActiveBaudMode, ActiveMacMode, load_nv_byte, sync_nv_byte_if_changed};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::transport::{CoreTransport, ExplicitPorts};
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

impl<D: ObjectDictionary, S: NonvolatileStore, const IO_CAP: usize> DeviceCore<D, S, IO_CAP> {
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

    pub(crate) fn reset_with_core(&mut self, kind: ResetKind) -> Result<(), CipError> {
        self.reset_with_core_and_mac(kind, None)
    }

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

    pub(crate) fn apply_core_reset_state(&mut self, kind: ResetKind) -> Result<(), CipError> {
        self.apply_core_reset_state_with_mac(kind, None)
    }

    pub(crate) fn apply_core_reset_state_with_mac(
        &mut self,
        kind: ResetKind,
        pending_mac: Option<MacId>,
    ) -> Result<(), CipError> {
        self.clear_core_connections();
        self.bus_off_counter = 0;
        self.switches.latch_on_reset();

        let (mac_changed, mac_sync_err) = self.reset_mac_address(kind, pending_mac);
        let baud_sync_err = self.reset_baud_rate(kind);

        let app_res = self.dictionary.try_reset_application(kind);
        if self.mode() != DeviceMode::Local {
            if mac_changed {
                self.network.set_mac(self.mac);
            }
            self.network.reset_at(self.now);
        }
        app_res?;
        mac_sync_err?;
        baud_sync_err
    }

    fn reset_mac_address(
        &mut self,
        kind: ResetKind,
        pending_mac: Option<MacId>,
    ) -> (bool, Result<(), CipError>) {
        match self.switches.mac.mode {
            ActiveMacMode::Hardware {
                mac: hw_mac,
                sync_nv,
            } => {
                let changed = hw_mac != self.mac;
                self.mac = hw_mac;
                let sync_res = if sync_nv && let Some(store) = &mut self.store {
                    sync_nv_byte_if_changed(store, DEVICENET_MAC, hw_mac.get())
                } else {
                    Ok(())
                };
                (changed, sync_res)
            }
            ActiveMacMode::Software => {
                if kind == ResetKind::RestoreDefaults {
                    let changed = self.default_mac != self.mac;
                    self.mac = self.default_mac;
                    (changed, Ok(()))
                } else if let Some(new_mac) = pending_mac {
                    let changed = new_mac != self.mac;
                    self.mac = new_mac;
                    (changed, Ok(()))
                } else if let Some(store) = &mut self.store
                    && let Some(raw_mac) = load_nv_byte(store, DEVICENET_MAC)
                    && let Some(nv_mac) = MacId::new(raw_mac)
                {
                    let changed = nv_mac != self.mac;
                    self.mac = nv_mac;
                    (changed, Ok(()))
                } else {
                    (false, Ok(()))
                }
            }
        }
    }

    fn reset_baud_rate(&mut self, kind: ResetKind) -> Result<(), CipError> {
        let mut sync_res = Ok(());
        match self.switches.baud.mode {
            ActiveBaudMode::Hardware {
                baud: hw_baud,
                sync_nv,
            } => {
                self.configured_baud_rate = hw_baud;
                if sync_nv && let Some(store) = &mut self.store {
                    sync_res = sync_nv_byte_if_changed(store, DEVICENET_BAUD, hw_baud.as_u8());
                }
            }
            ActiveBaudMode::Software => {
                // DeviceNet Vol. 3 Ed. 1.16 §5-4.2.2: software-settable (PGM) baud defaults to 125 kbps
                // when no valid NV baud is stored or on Type 1 Reset.
                if kind == ResetKind::RestoreDefaults {
                    self.configured_baud_rate = BaudRate::Baud125k;
                } else if let Some(store) = &mut self.store
                    && let Some(raw_baud) = load_nv_byte(store, DEVICENET_BAUD)
                    && let Some(nv_baud) = BaudRate::from_u8(raw_baud)
                {
                    self.configured_baud_rate = nv_baud;
                } else {
                    self.configured_baud_rate = BaudRate::Baud125k;
                }
            }
        }
        self.baud_rate = self.configured_baud_rate;
        sync_res
    }

    pub(crate) fn apply_mac_change_core(&mut self, new_mac: MacId) {
        self.clear_core_connections();
        self.mac = new_mac;
        self.switches.refresh_mac_mismatch(new_mac);
        if self.mode() != DeviceMode::Local {
            self.network.set_mac(new_mac);
            self.network.reset_at(self.now);
        }
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    Device<D, S, EXP_CAP, IO_CAP>
{
    /// Reports a CAN bus-off condition and increments the saturating Bus-Off Counter (`0x03/1/4`).
    ///
    /// With Bus-Off Interrupt (BOI) enabled, an online port restarts duplicate MAC ID detection
    /// (`DeviceNet` Vol. 3 §2-3.1, §5-4).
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

    /// Power-cycle reset (Identity Reset Type `0`), retaining NV attributes.
    pub fn reset(&mut self) {
        if self
            .core
            .apply_core_reset_state(ResetKind::PowerCycle)
            .is_err()
        {
            // Infallible PowerCycle reset ignores best-effort HW-switch NV sync errors.
        }
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        {
            let _ = self.core.take_ports_need_reset();
            self.ports.reset();
        }
        self.refresh_tx_head();
    }

    /// Resets the device according to `kind` ([`ResetKind::PowerCycle`] or [`ResetKind::RestoreDefaults`]).
    ///
    /// For [`ResetKind::RestoreDefaults`], clears bound nonvolatile storage first, resets
    /// BOI, and restores the initial factory-default Poll [`devicenet_core::IoMapping`]
    /// (CIP Vol. 1 Ed. 3.37 §5A-2.4.1) before reinitializing volatile state.
    ///
    /// # Errors
    ///
    /// Propagates any [`CipError`] returned by [`NonvolatileStore::clear_all`] during a
    /// [`ResetKind::RestoreDefaults`] reset without mutating device state, or any error
    /// returned when syncing hardware switches to nonvolatile storage or resetting the
    /// application dictionary.
    pub fn reset_with(&mut self, kind: ResetKind) -> Result<(), CipError> {
        let res = self.core.reset_with_core(kind);
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if self.core.take_ports_need_reset() || res.is_ok() || kind == ResetKind::PowerCycle {
            self.ports.reset();
        }
        self.refresh_tx_head();
        res
    }

    /// Resets the device according to `kind` at monotonic time `now_ms` milliseconds.
    ///
    /// Updates the internal clock to `now_ms` (monotonically) before restarting Duplicate
    /// MAC ID admission so the full 1 000 ms wait applies even if [`Self::complete_tx`]
    /// is called before the next [`Self::on_time`] tick.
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

    #[cfg(all(
        any(feature = "group2-only", feature = "ucmm"),
        any(feature = "cos", feature = "cyclic")
    ))]
    pub(crate) fn synchronize_io(&mut self) {
        self.core.synchronize_io();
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
                let ucmm_head = {
                    #[cfg(feature = "ucmm")]
                    {
                        self.core.head_tx == Some(TxSource::Ucmm)
                    }
                    #[cfg(not(feature = "ucmm"))]
                    {
                        false
                    }
                };
                if self.core.reply.take().is_some()
                    || matches!(
                        self.core.head_tx,
                        Some(TxSource::Reply | TxSource::Predefined)
                    )
                    || ucmm_head
                {
                    self.core.head_tx = None;
                    self.core.tx_token = self.core.tx_token.next();
                }
                return;
            }
            match (&self.core.transport, &mut self.ports) {
                #[cfg(feature = "group2-only")]
                (CoreTransport::Group2(predefined), ExplicitPorts::Group2(port))
                    if !predefined.explicit_available() =>
                {
                    port.on_connection_closed();
                    self.core
                        .pending_reply_actions
                        .clear_for(ExplicitOrigin::Predefined);
                }
                #[cfg(feature = "ucmm")]
                (
                    CoreTransport::Ucmm(u),
                    ExplicitPorts::Ucmm {
                        predefined: predef_port,
                        ucmm: ucmm_port,
                    },
                ) => {
                    if !u.predefined.explicit_available() {
                        predef_port.on_connection_closed();
                        self.core
                            .pending_reply_actions
                            .clear_for(ExplicitOrigin::Predefined);
                    }
                    if !u.ucmm.is_open() {
                        ucmm_port.on_connection_closed();
                        self.core
                            .pending_reply_actions
                            .clear_for(ExplicitOrigin::Ucmm);
                    }
                }
                _ => {}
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
            if let Some(store) = &mut self.core.store
                && store.clear_all().is_err()
            {
                // Best-effort NV erase; wire reset must still restore volatile defaults.
            }
            self.core.restart_on_bus_off = false;
            self.core.transport.restore_defaults();
        }
        if self
            .core
            .apply_core_reset_state_with_mac(kind, pending_mac)
            .is_err()
        {
            // Wire reset must always complete even when NV storage fails.
        }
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
        let Some(action) = self.core.pending_reply_actions.get(origin) else {
            return false;
        };
        let data = frame.data();
        #[cfg(feature = "multiple-service-packet")]
        let msp_final = is_msp_final_reply(data);
        #[cfg(not(feature = "multiple-service-packet"))]
        let msp_final = false;
        if let Some(kind) = action.reset {
            if matches!(data, [header, RESET_REPLY] if header & fragment::EXPLICIT_FRAG_BIT == 0)
                || msp_final
            {
                self.execute_wire_reset_with_mac(kind, action.pending_mac);
                return true;
            }
        } else if let Some(new_mac) = action.pending_mac
            && (matches!(data, [header, SET_REPLY] if header & fragment::EXPLICIT_FRAG_BIT == 0)
                || msp_final)
        {
            self.apply_mac_change(new_mac);
            return true;
        }
        false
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
