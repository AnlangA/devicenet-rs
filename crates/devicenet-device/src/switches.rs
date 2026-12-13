//! Hardware and software (PGM) rotary switch tracking (`DeviceNet` Vol. 3 Ed. 1.16 §5-4.2).

use crate::config::{BaudSwitchMode, MacSwitchMode, SwitchConfig};
use crate::persistence::NonvolatileStore;
use devicenet_core::protocol::can_id;
use devicenet_core::{BaudRate, CipError, MacId, ObjectPath};

const MAX_BAUD_RATE_RAW: u8 = BaudRate::Baud500k as u8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ActiveMacMode {
    /// Hardware-locked MAC switch (`0..=63`); `sync_nv` is `true` when physical switches are configured.
    Hardware { mac: MacId, sync_nv: bool },
    /// Software-settable (PGM) mode (`>= 64`).
    Software,
}

impl ActiveMacMode {
    pub(crate) const fn from_live_switch(raw: u8) -> Self {
        match MacId::new(raw) {
            Some(mac) => Self::Hardware { mac, sync_nv: true },
            None => Self::Software,
        }
    }

    pub(crate) const fn from_config(mode: MacSwitchMode) -> (Self, u8) {
        match mode {
            MacSwitchMode::Hardware(mac) => (Self::Hardware { mac, sync_nv: true }, mac.get()),
            MacSwitchMode::Software { switch_value } => (Self::Software, switch_value),
        }
    }

    pub(crate) const fn is_software(self) -> bool {
        matches!(self, Self::Software)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ActiveBaudMode {
    /// Hardware-locked baud switch (`0..=2`); `sync_nv` is `true` when physical switches are configured.
    Hardware { baud: BaudRate, sync_nv: bool },
    /// Software-settable (PGM) mode (`>= 3`).
    Software,
}

impl ActiveBaudMode {
    pub(crate) const fn from_live_switch(raw: u8) -> Self {
        match BaudRate::from_u8(raw) {
            Some(baud) => Self::Hardware {
                baud,
                sync_nv: true,
            },
            None => Self::Software,
        }
    }

    pub(crate) const fn from_config(mode: BaudSwitchMode) -> (Self, u8) {
        match mode {
            BaudSwitchMode::Hardware(baud) => (
                Self::Hardware {
                    baud,
                    sync_nv: true,
                },
                baud.as_u8(),
            ),
            BaudSwitchMode::Software { switch_value } => (Self::Software, switch_value),
        }
    }

    pub(crate) const fn is_software(self) -> bool {
        matches!(self, Self::Software)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SwitchAxis<M> {
    pub(crate) mode: M,
    pub(crate) boot_value: u8,
    pub(crate) live_value: u8,
    pub(crate) changed: bool,
    pub(crate) mismatch: bool,
}

impl<M> SwitchAxis<M> {
    pub(crate) const fn new(mode: M, initial_value: u8) -> Self {
        Self {
            mode,
            boot_value: initial_value,
            live_value: initial_value,
            changed: false,
            mismatch: false,
        }
    }

    pub(crate) fn clear_on_reset(&mut self) {
        self.boot_value = self.live_value;
        self.changed = false;
        self.mismatch = false;
    }
}

pub(crate) struct HardwareSwitches {
    pub(crate) mac: SwitchAxis<ActiveMacMode>,
    pub(crate) baud: SwitchAxis<ActiveBaudMode>,
    pub(crate) live_updated: bool,
}

impl HardwareSwitches {
    pub(crate) const fn hardware_locked(mac: MacId, baud_rate: BaudRate) -> Self {
        Self {
            mac: SwitchAxis::new(
                ActiveMacMode::Hardware {
                    mac,
                    sync_nv: false,
                },
                mac.get(),
            ),
            baud: SwitchAxis::new(
                ActiveBaudMode::Hardware {
                    baud: baud_rate,
                    sync_nv: false,
                },
                baud_rate.as_u8(),
            ),
            live_updated: false,
        }
    }

    pub(crate) fn apply_config(
        &mut self,
        switches: SwitchConfig,
    ) -> (Option<MacId>, Option<BaudRate>) {
        let (mac_mode, mac_val) = ActiveMacMode::from_config(switches.mac_switch);
        let (baud_mode, baud_val) = ActiveBaudMode::from_config(switches.baud_switch);
        self.mac = SwitchAxis::new(mac_mode, mac_val);
        self.baud = SwitchAxis::new(baud_mode, baud_val);
        let hw_mac = match mac_mode {
            ActiveMacMode::Hardware { mac, .. } => Some(mac),
            ActiveMacMode::Software => None,
        };
        let hw_baud = match baud_mode {
            ActiveBaudMode::Hardware { baud, .. } => Some(baud),
            ActiveBaudMode::Software => None,
        };
        (hw_mac, hw_baud)
    }

    pub(crate) fn update_live(
        &mut self,
        mac_switch: u8,
        baud_switch: u8,
        active_mac: MacId,
        active_baud: BaudRate,
    ) {
        self.live_updated = true;
        self.mac.live_value = mac_switch;
        self.baud.live_value = baud_switch;
        if mac_switch != self.mac.boot_value {
            self.mac.changed = true;
        }
        if baud_switch <= MAX_BAUD_RATE_RAW && baud_switch != self.baud.boot_value {
            self.baud.changed = true;
        }
        self.mac.mismatch = mac_switch <= can_id::MAX_MAC_ID && mac_switch != active_mac.get();
        self.baud.mismatch = baud_switch <= MAX_BAUD_RATE_RAW && baud_switch != active_baud.as_u8();
    }

    pub(crate) fn latch_on_reset(&mut self) {
        if self.live_updated {
            self.mac.mode = ActiveMacMode::from_live_switch(self.mac.live_value);
            self.baud.mode = ActiveBaudMode::from_live_switch(self.baud.live_value);
            self.live_updated = false;
        }
        self.mac.clear_on_reset();
        self.baud.clear_on_reset();
    }

    pub(crate) fn refresh_mac_mismatch(&mut self, active_mac: MacId) {
        self.mac.mismatch =
            self.mac.live_value <= can_id::MAX_MAC_ID && self.mac.live_value != active_mac.get();
    }

    pub(crate) fn refresh_mismatches(&mut self, active_mac: MacId, active_baud: BaudRate) {
        self.refresh_mac_mismatch(active_mac);
        self.baud.mismatch = self.baud.live_value <= MAX_BAUD_RATE_RAW
            && self.baud.live_value != active_baud.as_u8();
    }
}

pub(crate) fn load_nv_byte<S: NonvolatileStore>(store: &mut S, key: ObjectPath) -> Option<u8> {
    let mut byte = [0u8; 1];
    match store.load(key, &mut byte) {
        Ok(Some(1)) => byte.first().copied(),
        _ => None,
    }
}

pub(crate) fn sync_nv_byte_if_changed<S: NonvolatileStore>(
    store: &mut S,
    key: ObjectPath,
    value: u8,
) -> Result<(), CipError> {
    if load_nv_byte(store, key) != Some(value) {
        store.save(key, &[value])?;
    }
    Ok(())
}
