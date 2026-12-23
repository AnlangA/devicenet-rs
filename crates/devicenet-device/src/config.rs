//! Static configuration, switch modes, and indicator status types.

use core::fmt;
use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign};
use devicenet_core::{BaudRate, Identity, MacId, NetworkState, UcmmBodyFormats};

/// Network personality selected per instance from the compiled capabilities.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DeviceMode {
    /// Local object-dictionary dispatch only, with no CAN network transport.
    #[default]
    Local,
    /// Group 2 Only Server with predefined Master/Slave connection set.
    #[cfg(feature = "group2-only")]
    Group2Only,
    /// UCMM-capable device supporting both dynamic explicit and predefined connections.
    #[cfg(feature = "ucmm")]
    Ucmm,
}

impl DeviceMode {
    /// Whether this mode exposes the Acknowledge Handler class (0x2B).
    ///
    /// A network transport with COS or cyclic I/O provides the handler, even before allocation
    /// (CIP Vol. 1 Ed. 3.37 §5A-31, `DeviceNet` Vol. 3 Ed. 1.16 §3-13).
    #[must_use]
    pub const fn has_ack_handler(self) -> bool {
        !matches!(self, Self::Local) && cfg!(any(feature = "cos", feature = "cyclic"))
    }
}

/// Hardware vs. software (PGM) MAC ID switch configuration at power-up or reset
/// (`DeviceNet` Vol. 3 Ed. 1.16 §5-4.2.1).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MacSwitchMode {
    /// A fixed address without a physical switch. Does not synchronize this key to NV.
    Fixed(MacId),
    /// Hardware switch locked to a validated [`MacId`] (`0..=63`); synced to NV on boot/reset.
    Hardware(MacId),
    /// Software-settable (PGM) mode; MAC loads from NV `(3,1,1)` or [`DeviceConfig::mac`].
    Software {
        /// Raw value reported in `0x03/1/8` (`MACID_Switch_Value`).
        switch_value: u8,
    },
}

impl MacSwitchMode {
    /// Decodes a raw rotary switch reading: `0..=63` selects [`Self::Hardware`],
    /// and `>= 64` (for example `64..=99`) selects [`Self::Software`].
    #[must_use]
    pub const fn from_rotary_switch(raw: u8) -> Self {
        match MacId::new(raw) {
            Some(mac) => Self::Hardware(mac),
            None => Self::Software { switch_value: raw },
        }
    }
}

/// Hardware vs. software (PGM) baud rate switch configuration at power-up or reset
/// (`DeviceNet` Vol. 3 Ed. 1.16 §5-4.2.2).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum BaudSwitchMode {
    /// A fixed rate without a physical switch. Does not synchronize this key to NV.
    Fixed(BaudRate),
    /// Hardware switch locked to a validated [`BaudRate`] (`0..=2`); synced to NV on boot/reset.
    Hardware(BaudRate),
    /// Software-settable (PGM) mode; baud loads from NV `(3,1,2)` or [`DeviceConfig::baud_rate`].
    Software {
        /// Raw value reported in `0x03/1/9` (`BaudRate_Switch_Value`).
        switch_value: u8,
    },
}

impl BaudSwitchMode {
    /// Decodes a raw rotary switch reading: `0..=2` selects [`Self::Hardware`],
    /// and `>= 3` (for example `3..=9`) selects [`Self::Software`].
    #[must_use]
    pub const fn from_rotary_switch(raw: u8) -> Self {
        match BaudRate::from_u8(raw) {
            Some(baud) => Self::Hardware(baud),
            None => Self::Software { switch_value: raw },
        }
    }
}

/// Bitflag set of module-level faults for ODVA Vol. 3 Ch. 9 Module Status (MS) LEDs.
///
/// Excludes network-only [`NetworkState::CommunicationFault`].
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ModuleFaults(u8);

impl ModuleFaults {
    /// No active module-level faults (`0x00`).
    pub const NONE: Self = Self(0x00);
    /// Minor recoverable fault (Identity Status bit `8` or live rotary switch mismatch, `0x01`).
    pub const MINOR_RECOVERABLE: Self = Self(0x01);
    /// Major recoverable fault (Identity Status bit `10` from application/supervisor, `0x02`).
    pub const MAJOR_RECOVERABLE: Self = Self(0x02);
    /// Unrecoverable fault (Identity Status bit `11` from application/supervisor, `0x04`).
    pub const UNRECOVERABLE: Self = Self(0x04);

    /// Returns the raw bitmask.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns `true` when no module faults are active.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` if every bit in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Returns `true` if any bit in `other` is set in `self`.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    /// Returns the bitwise union of `self` and `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns the bitwise intersection of `self` and `other`.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

impl BitOr for ModuleFaults {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for ModuleFaults {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

impl BitAnd for ModuleFaults {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        self.intersection(rhs)
    }
}

impl BitAndAssign for ModuleFaults {
    fn bitand_assign(&mut self, rhs: Self) {
        *self = self.intersection(rhs);
    }
}

impl fmt::LowerHex for ModuleFaults {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, f)
    }
}

impl fmt::UpperHex for ModuleFaults {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::UpperHex::fmt(&self.0, f)
    }
}

impl fmt::Binary for ModuleFaults {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Binary::fmt(&self.0, f)
    }
}

/// Bitflag set of live rotary switch mismatches (`DeviceNet` Vol. 3 §5-4.2.1/.2).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct SwitchMismatches(u8);

impl SwitchMismatches {
    /// No switch mismatches (`0x00`).
    pub const NONE: Self = Self(0x00);
    /// Live MAC rotary switch differs from the active MAC ID (`live <= 63 && live != active`, `0x01`).
    pub const MAC: Self = Self(0x01);
    /// Live baud rotary switch differs from the active baud rate (`live <= 2 && live != active`, `0x02`).
    pub const BAUD: Self = Self(0x02);

    /// Returns the raw bitmask.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns `true` when no switch mismatches are active.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` if every bit in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Returns `true` if any bit in `other` is set in `self`.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    /// Returns the bitwise union of `self` and `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns the bitwise intersection of `self` and `other`.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

impl BitOr for SwitchMismatches {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for SwitchMismatches {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

impl BitAnd for SwitchMismatches {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        self.intersection(rhs)
    }
}

impl BitAndAssign for SwitchMismatches {
    fn bitand_assign(&mut self, rhs: Self) {
        *self = self.intersection(rhs);
    }
}

impl fmt::LowerHex for SwitchMismatches {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, f)
    }
}

impl fmt::UpperHex for SwitchMismatches {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::UpperHex::fmt(&self.0, f)
    }
}

impl fmt::Binary for SwitchMismatches {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Binary::fmt(&self.0, f)
    }
}

/// Aggregated Module/Network status indicator inputs (`DeviceNet` Vol. 3 Ed. 1.16 Ch. 9,
/// CIP Vol. 1 Ed. 3.37 §5A-2.3.1.5).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct IndicatorStatus {
    /// Active duplicate-MAC / network access state.
    pub net_state: NetworkState,
    /// `true` when `Online` and at least one Explicit or I/O connection (Predefined or UCMM) is `Established`.
    pub has_established_conn: bool,
    /// `true` when `Online` and at least one I/O connection (never Explicit) is `TimedOut`.
    pub has_io_timed_out: bool,
    /// Active module-level faults (excluding network-only `CommunicationFault`).
    pub module_faults: ModuleFaults,
    /// Active live rotary switch mismatches (`live_sw != active`).
    pub switch_mismatches: SwitchMismatches,
}

impl IndicatorStatus {
    /// Returns `true` when a minor recoverable module fault or switch mismatch is active.
    #[must_use]
    pub const fn has_minor_recoverable_fault(self) -> bool {
        self.module_faults.contains(ModuleFaults::MINOR_RECOVERABLE)
    }

    /// Returns `true` when a major recoverable module fault is active.
    #[must_use]
    pub const fn has_major_recoverable_fault(self) -> bool {
        self.module_faults.contains(ModuleFaults::MAJOR_RECOVERABLE)
    }

    /// Returns `true` when an unrecoverable module fault is active.
    #[must_use]
    pub const fn has_unrecoverable_fault(self) -> bool {
        self.module_faults.contains(ModuleFaults::UNRECOVERABLE)
    }

    /// Returns `true` when the live MAC rotary switch differs from the active MAC ID.
    #[must_use]
    pub const fn has_mac_switch_mismatch(self) -> bool {
        self.switch_mismatches.contains(SwitchMismatches::MAC)
    }

    /// Returns `true` when the live baud rotary switch differs from the active baud rate.
    #[must_use]
    pub const fn has_baud_switch_mismatch(self) -> bool {
        self.switch_mismatches.contains(SwitchMismatches::BAUD)
    }
}

/// Switch configuration for `DeviceNet` (`0x03`) Attributes `1..=2` and `6..=9` (Vol. 3 §5-4.2).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SwitchConfig {
    /// Hardware or software (PGM) MAC ID switch selection.
    pub mac_switch: MacSwitchMode,
    /// Hardware or software (PGM) baud rate switch selection.
    pub baud_switch: BaudSwitchMode,
}

impl SwitchConfig {
    pub(crate) const MAX_MAC_READING: u8 = 99;
    pub(crate) const MAX_BAUD_READING: u8 = 9;

    /// Whether the two switch readings fit attributes 8 and 9 of the
    /// `DeviceNet` object (Vol. 3 Ed. 1.16 Table 5-4.3). This includes PGM positions.
    #[must_use]
    pub const fn valid_readings(mac: u8, baud: u8) -> bool {
        mac <= Self::MAX_MAC_READING && baud <= Self::MAX_BAUD_READING
    }

    /// Creates a switch configuration from explicit MAC and baud switch modes.
    #[must_use]
    pub const fn new(mac_switch: MacSwitchMode, baud_switch: BaudSwitchMode) -> Self {
        Self {
            mac_switch,
            baud_switch,
        }
    }

    /// Configures hardware-locked MAC and baud switches from validated values.
    #[must_use]
    pub const fn hardware(mac: MacId, baud: BaudRate) -> Self {
        Self {
            mac_switch: MacSwitchMode::Hardware(mac),
            baud_switch: BaudSwitchMode::Hardware(baud),
        }
    }

    /// Decodes raw physical rotary switch readings into hardware-locked or software (PGM) modes.
    /// Check [`Self::valid_readings`] first when readings come from an untrusted source.
    /// Out-of-range values select software mode and their value attributes report
    /// [`devicenet_core::CipError::ObjectStateConflict`] until a valid sample is received.
    ///
    /// MAC readings `0..=63` select [`MacSwitchMode::Hardware`], `>= 64` select PGM;
    /// baud readings `0..=2` select [`BaudSwitchMode::Hardware`], `>= 3` select PGM.
    #[must_use]
    pub const fn from_rotary_switches(mac_raw: u8, baud_raw: u8) -> Self {
        Self {
            mac_switch: MacSwitchMode::from_rotary_switch(mac_raw),
            baud_switch: BaudSwitchMode::from_rotary_switch(baud_raw),
        }
    }

    /// Configures software-settable (PGM) MAC and baud switches reporting `mac_switch_raw` and `baud_switch_raw`.
    ///
    /// For a reading in the hardware range, this represents a dial disabled
    /// by configuration (Vol. 3 §§5-4.2.1–2). Its live readings remain
    /// visible but cannot change the network settings on reset. For a PGM
    /// position the next valid hardware selection is latched on reset.
    #[must_use]
    pub const fn software(mac_switch_raw: u8, baud_switch_raw: u8) -> Self {
        Self {
            mac_switch: MacSwitchMode::Software {
                switch_value: mac_switch_raw,
            },
            baud_switch: BaudSwitchMode::Software {
                switch_value: baud_switch_raw,
            },
        }
    }
}

/// Unified static configuration for constructing a [`crate::Device`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DeviceConfig {
    /// Startup MAC ID. Use [`MacId::OUT_OF_BOX`] for a factory-new software-configured node.
    /// Type 1 reset always restores software addressing to 63 (Vol. 3 §5-4.2.1).
    pub mac: MacId,
    /// Default CAN bus bit rate.
    pub baud_rate: BaudRate,
    /// CIP Identity Object (`0x01`) product metadata.
    pub identity: Identity,
    /// Transport mode compiled into this device instance.
    pub mode: DeviceMode,
    /// Optional power-up switch configuration (`None` = hardware-locked to `mac` and `baud_rate`).
    pub switches: Option<SwitchConfig>,
    /// Validated set of offered UCMM short message body formats (default [`UcmmBodyFormats::EIGHT_EIGHT`]).
    pub ucmm_body_formats: UcmmBodyFormats,
    /// COS sampling interval in milliseconds (default `1`; `0` = sample on notify/heartbeat only).
    pub cos_sample_period_ms: u64,
    /// Monotonic boot timestamp in milliseconds (`0` by default).
    pub boot_time_ms: u64,
}

impl DeviceConfig {
    /// Creates a configuration in [`DeviceMode::Local`] with 125 kbps baud and hardware-locked switches.
    #[must_use]
    pub const fn new(mac: MacId, identity: Identity) -> Self {
        Self {
            mac,
            baud_rate: BaudRate::Baud125k,
            identity,
            mode: DeviceMode::Local,
            switches: None,
            ucmm_body_formats: UcmmBodyFormats::EIGHT_EIGHT,
            cos_sample_period_ms: 1,
            boot_time_ms: 0,
        }
    }

    /// Creates a configuration in [`DeviceMode::Group2Only`] with 125 kbps baud and hardware-locked switches.
    #[cfg(feature = "group2-only")]
    #[must_use]
    pub const fn group2_only(mac: MacId, identity: Identity) -> Self {
        Self::new(mac, identity).with_mode(DeviceMode::Group2Only)
    }

    /// Creates a configuration in [`DeviceMode::Ucmm`] with 125 kbps baud and hardware-locked switches.
    #[cfg(feature = "ucmm")]
    #[must_use]
    pub const fn ucmm(mac: MacId, identity: Identity) -> Self {
        Self::new(mac, identity).with_mode(DeviceMode::Ucmm)
    }

    /// Overrides the transport [`DeviceMode`].
    #[must_use]
    pub const fn with_mode(mut self, mode: DeviceMode) -> Self {
        self.mode = mode;
        self
    }

    /// Overrides the default [`BaudRate`].
    #[must_use]
    pub const fn with_baud_rate(mut self, baud_rate: BaudRate) -> Self {
        self.baud_rate = baud_rate;
        self
    }

    /// Configures power-up hardware or software (PGM) switch mode (`0x03/1/6..=9`).
    #[must_use]
    pub const fn with_switches(mut self, switches: SwitchConfig) -> Self {
        self.switches = Some(switches);
        self
    }

    /// Sets the offered UCMM short message-body formats (`DeviceNet` Vol. 3 Table 2-7.4).
    #[must_use]
    pub const fn with_ucmm_body_formats(mut self, formats: UcmmBodyFormats) -> Self {
        self.ucmm_body_formats = formats;
        self
    }

    /// Sets the Change-of-State sampling period in milliseconds (`0` disables periodic polling).
    #[must_use]
    pub const fn with_cos_sample_period_ms(mut self, period_ms: u64) -> Self {
        self.cos_sample_period_ms = period_ms;
        self
    }

    /// Sets the monotonic boot timestamp in milliseconds (`0` by default).
    ///
    /// Ensures the initial Duplicate MAC ID wait lasts a full 1 000 ms per check
    /// even when `boot_time_ms >= 1_000` and [`crate::Device::complete_tx`] runs
    /// before the first [`crate::Device::on_time`] tick.
    #[must_use]
    pub const fn with_boot_time_ms(mut self, boot_time_ms: u64) -> Self {
        self.boot_time_ms = boot_time_ms;
        self
    }
}
