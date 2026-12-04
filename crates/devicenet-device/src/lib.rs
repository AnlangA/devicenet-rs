#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Synchronous, zero-heap DeviceNet server implementing CIP core objects and transports.
//!
//! Applications supply an [`ObjectDictionary`], a monotonic millisecond clock via
//! [`Node::on_time`], and an optional [`NonvolatileStore`]. Built-in CIP objects cover
//! Identity (`0x01`), Message Router (`0x02`), DeviceNet (`0x03`), Connection (`0x05`),
//! and (when `cos` or `cyclic` is enabled) Acknowledge Handler (`0x2B`) per DeviceNet
//! Vol. 3 Ed. 1.16 §§2–5.
//!
//! Compile-time Cargo features select available transports (`group2-only`, `ucmm`) and
//! predefined I/O modes (`poll`, `bit-strobe`, `multicast-poll`, `cos`, `cyclic`), while
//! [`DeviceMode`] picks the per-instance network personality. Predefined explicit
//! connections use 8/8 addresses; dynamic UCMM connections negotiate any of the four
//! DeviceNet short message-body formats (Vol. 3 Table 2-7.4).
//!
//! # Examples
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use devicenet_core::{MacId, ObjectPath, Request, StaticDictionary};
//! use devicenet_device::{Device, DeviceConfig, Identity};
//!
//! let identity = Identity {
//!     vendor_id: 0x1234,
//!     device_type: 0x1A,
//!     product_code: 1,
//!     major_revision: 1,
//!     minor_revision: 0,
//!     serial_number: 0x0001_0002,
//! };
//! let config = DeviceConfig::new(MacId::try_from(2)?, identity);
//! let mut device: Device<_> = Device::new(config, StaticDictionary::new());
//!
//! let req = Request {
//!     service: 0x0E,
//!     path: ObjectPath {
//!         class: 0x01,
//!         instance: 1,
//!         attribute: Some(1),
//!     },
//!     data: &[],
//! };
//! let mut out = [0u8; 8];
//! let len = device.dispatch(req, &mut out)?;
//! assert_eq!(&out[..len], &0x1234u16.to_le_bytes());
//! # Ok(())
//! # }
//! ```

mod capabilities;
#[cfg(all(
    any(feature = "group2-only", feature = "ucmm"),
    any(feature = "cos", feature = "cyclic")
))]
mod cos_cyclic;
mod objects;
mod persistence;
#[cfg(all(
    any(feature = "group2-only", feature = "ucmm"),
    any(
        feature = "poll",
        feature = "multicast-poll",
        feature = "cos",
        feature = "cyclic"
    )
))]
mod poll;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
mod predefined;
#[cfg(all(any(feature = "group2-only", feature = "ucmm"), feature = "bit-strobe"))]
mod predefined_commands;
mod transport;

use core::fmt;
use core::mem::MaybeUninit;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::ExplicitError;
#[cfg(feature = "ucmm")]
use devicenet_core::MessageBodyFormat;
use devicenet_core::NetworkAccess as Network;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::protocol::epath;
use devicenet_core::protocol::{
    additional_status, attr, can_id, class_id, connection, fragment, identity_status, service,
};
use devicenet_core::{
    CanFrame, CipError, MacId, Node, ObjectDictionary, ObjectPath, Request, TaggedNode,
};
use objects::{GET, SET, read_only, write_value};
use persistence::{BUS_OFF_INTERRUPT, DEVICENET_BAUD, DEVICENET_MAC};
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use predefined::{Bindings, PredefinedSet};
use transport::Transport;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use transport::{ExplicitPortState, ReplyRoute};

pub use capabilities::{InvalidPredefinedConnection, PredefinedCapability, PredefinedConnection};
pub use devicenet_core::{
    BaudRate, Identity, IoDirection, NetworkState, ReceiveBusy, ResetKind, TxOutcome,
};
pub use persistence::{NoStorage, NonvolatileStore};

pub(crate) const fn assert_exp_cap<const EXP_CAP: usize>() {
    assert!(
        EXP_CAP >= 7 && EXP_CAP <= u16::MAX as usize,
        "EXP_CAP must be between 7 and 65535 bytes"
    );
}

pub(crate) const fn assert_io_cap<const IO_CAP: usize>() {
    assert!(
        IO_CAP >= 16 && IO_CAP <= 255,
        "IO_CAP must be between 16 and 255 bytes"
    );
}

const DEVICENET_CLASS_REVISION: u16 = 2;
const MESSAGE_ROUTER_CLASS_REVISION: u16 = 1;
const CONNECTION_CLASS_REVISION: u16 = 1;
const MAX_BAUD_RATE_RAW: u8 = BaudRate::Baud500k as u8;
/// Default UCMM short message body format bitmask (`0x01` = 8/8 format, Vol. 3 Table 2-7.4).
const DEFAULT_UCMM_BODY_FORMATS: u8 = 0x01;
#[cfg(feature = "ucmm")]
const UCMM_BODY_FORMAT_MASK: u8 = 0x0F;
const MESSAGE_ROUTER_CLASS_LIST_CAP: usize = 64;

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const CONNECTION_INSTANCE_POLL: u16 = connection::INSTANCE_POLL;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const ATTR_PRODUCED_CONNECTION_PATH: u16 = attr::connection::PRODUCED_CONN_PATH;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const ATTR_CONSUMED_CONNECTION_PATH: u16 = attr::connection::CONSUMED_CONN_PATH;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const CLASS_ASSEMBLY: u16 = class_id::ASSEMBLY;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const ATTR_ASSEMBLY_DATA: u16 = attr::assembly::DATA;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const LOGICAL_SEGMENT_CLASS_8: u8 = epath::LOGICAL_CLASS_8;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const LOGICAL_SEGMENT_CLASS_16: u8 = epath::LOGICAL_CLASS_16;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const LOGICAL_SEGMENT_INSTANCE_8: u8 = epath::LOGICAL_INSTANCE_8;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const LOGICAL_SEGMENT_INSTANCE_16: u8 = epath::LOGICAL_INSTANCE_16;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const LOGICAL_SEGMENT_ATTR_8: u8 = epath::LOGICAL_ATTR_8;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
const LOGICAL_SEGMENT_ATTR_16: u8 = epath::LOGICAL_ATTR_16;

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

/// Hardware vs. software (PGM) MAC ID switch configuration at power-up or reset (Vol. 3 Ed. 1.16 §5-4.2.1).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MacSwitchMode {
    /// Hardware switch reading (`0..=63` locks MAC and syncs to NV; `>= 64`, e.g. `64..=99`, enters PGM/Software mode).
    Hardware(u8),
    /// Software-settable (PGM) mode; MAC loads from NV `(3,1,1)` or [`DeviceConfig::mac`].
    Software {
        /// Raw value reported in `0x03/1/8` (`MACID_Switch_Value`).
        switch_value: u8,
    },
}

/// Hardware vs. software (PGM) baud rate switch configuration at power-up or reset (Vol. 3 Ed. 1.16 §5-4.2.2).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum BaudSwitchMode {
    /// Hardware switch reading (`0..=2` locks baud and syncs to NV; `>= 3`, e.g. `3..=9`, enters PGM/Software mode).
    Hardware(u8),
    /// Software-settable (PGM) mode; baud loads from NV `(3,1,2)` or [`DeviceConfig::baud_rate`].
    Software {
        /// Raw value reported in `0x03/1/9` (`BaudRate_Switch_Value`).
        switch_value: u8,
    },
}

/// Aggregated Module/Network status indicator inputs (Vol. 3 Ed. 1.16 Ch. 9, Vol. 1 Ed. 3.37 §5A-2.3.1.5).
#[non_exhaustive]
#[expect(
    clippy::struct_excessive_bools,
    reason = "models 7 orthogonal ODVA Vol. 3 Ch. 9 MS/NS indicator flags exposed verbatim across the C ABI"
)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct IndicatorStatus {
    /// Active duplicate-MAC / network access state.
    pub net_state: NetworkState,
    /// `true` when `Online` and at least one Explicit or I/O connection (Predefined or UCMM) is `Established`.
    pub has_established_conn: bool,
    /// `true` when `Online` and at least one I/O connection (never Explicit) is `TimedOut`.
    pub has_io_timed_out: bool,
    /// Module-level minor recoverable fault (`0x0100` from application dictionary or live switch mismatch).
    pub mod_minor_recoverable: bool,
    /// Module-level major recoverable fault (`0x0400` from application dictionary / supervisor, excluding network-only `CommunicationFault`).
    pub mod_major_recoverable: bool,
    /// Module-level unrecoverable fault (`0x0800` from application dictionary / supervisor).
    pub mod_unrecoverable: bool,
    /// Live MAC rotary switch mismatch (`live_mac_sw <= 63 && live_mac_sw != active_mac`).
    pub mac_switch_mismatch: bool,
    /// Live Baud rotary switch mismatch (`live_baud_sw <= 2 && live_baud_sw != active_baud`).
    pub baud_switch_mismatch: bool,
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
    /// Creates a switch configuration from explicit MAC and baud switch modes.
    #[must_use]
    pub const fn new(mac_switch: MacSwitchMode, baud_switch: BaudSwitchMode) -> Self {
        Self {
            mac_switch,
            baud_switch,
        }
    }

    /// Configures hardware-locked MAC and baud switches.
    #[must_use]
    pub const fn hardware(mac_switch: u8, baud_switch: u8) -> Self {
        Self {
            mac_switch: MacSwitchMode::Hardware(mac_switch),
            baud_switch: BaudSwitchMode::Hardware(baud_switch),
        }
    }

    /// Configures software-settable (PGM) MAC and baud switches reporting `mac_switch_raw` and `baud_switch_raw`.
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

/// Unified static configuration for constructing a [`Device`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DeviceConfig {
    /// Default MAC ID used when hardware switches are not overridden or in PGM fallback.
    pub mac: MacId,
    /// Default CAN bus bit rate.
    pub baud_rate: BaudRate,
    /// CIP Identity Object (`0x01`) product metadata.
    pub identity: Identity,
    /// Transport mode compiled into this device instance.
    pub mode: DeviceMode,
    /// Optional power-up switch configuration (`None` = hardware-locked to `mac` and `baud_rate`).
    pub switches: Option<SwitchConfig>,
    /// Bitmask of UCMM short message body formats (bits 0..=3, default `0x01` = 8/8).
    pub ucmm_body_formats: u8,
    /// COS sampling interval in milliseconds (default `1`; `0` = sample on notify/heartbeat only).
    pub cos_sample_period_ms: u64,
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
            ucmm_body_formats: DEFAULT_UCMM_BODY_FORMATS,
            cos_sample_period_ms: 1,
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

    /// Sets the offered UCMM short message-body format bitmask (bits 0..=3).
    #[must_use]
    pub const fn with_ucmm_body_formats(mut self, mask: u8) -> Self {
        self.ucmm_body_formats = mask;
        self
    }

    /// Sets the Change-of-State sampling period in milliseconds (`0` disables periodic polling).
    #[must_use]
    pub const fn with_cos_sample_period_ms(mut self, period_ms: u64) -> Self {
        self.cos_sample_period_ms = period_ms;
        self
    }
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[derive(Clone, Copy, Eq, PartialEq)]
enum ExplicitPort {
    Unconnected,
    Predefined,
    #[cfg(feature = "ucmm")]
    Dynamic(MessageBodyFormat),
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
impl ExplicitPort {
    fn format(self) -> u8 {
        match self {
            Self::Predefined | Self::Unconnected => 0,
            #[cfg(feature = "ucmm")]
            Self::Dynamic(format) => format.as_u8(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PendingReplyAction {
    Reset(ResetKind),
    ChangeMac(MacId),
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
///
/// Each direction uses its negotiated byte size to select raw (`<= 8` bytes) or fragmented I/O.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PollConfig {
    /// Assembly instance produced by this device (`0` when `input_size == 0`).
    pub input_instance: u16,
    /// Assembly instance consumed by this device (`0` when `output_size == 0`).
    pub output_instance: u16,
    /// Byte length of the produced input Assembly image.
    pub input_size: u8,
    /// Byte length of the consumed output Assembly image.
    pub output_size: u8,
}

/// Resolves a produced/consumed Assembly pair supported by an object dictionary.
///
/// Implementations must match the same layouts as dispatch without sampling or writing
/// process data, rejecting unknown instances and reversed directions.
pub trait PollAssemblyMap: ObjectDictionary {
    /// Resolves and validates the Poll input/output Assembly pair.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if either Assembly instance is unknown or has the wrong direction.
    fn poll_config(
        &self,
        input_instance: u16,
        output_instance: u16,
    ) -> Result<PollConfig, CipError>;

    /// Resolves and validates an Assembly pair for a specific [`PredefinedConnection`] type.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the connection kind or Assembly pair is not supported.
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ActiveMacMode {
    /// Hardware-locked MAC switch (`0..=63`); `sync_nv` is `true` when physical switches are configured.
    Hardware { mac: MacId, sync_nv: bool },
    /// Software-settable (PGM) mode (`>= 64`).
    Software,
}

impl ActiveMacMode {
    const fn from_live_switch(raw: u8) -> Self {
        match MacId::new(raw) {
            Some(mac) => Self::Hardware { mac, sync_nv: true },
            None => Self::Software,
        }
    }

    const fn from_config(mode: MacSwitchMode) -> (Self, u8) {
        match mode {
            MacSwitchMode::Hardware(raw) => (Self::from_live_switch(raw), raw),
            MacSwitchMode::Software { switch_value } => (Self::Software, switch_value),
        }
    }

    const fn is_software(self) -> bool {
        matches!(self, Self::Software)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ActiveBaudMode {
    /// Hardware-locked baud switch (`0..=2`); `sync_nv` is `true` when physical switches are configured.
    Hardware { baud: BaudRate, sync_nv: bool },
    /// Software-settable (PGM) mode (`>= 3`).
    Software,
}

impl ActiveBaudMode {
    const fn from_live_switch(raw: u8) -> Self {
        match BaudRate::from_u8(raw) {
            Some(baud) => Self::Hardware {
                baud,
                sync_nv: true,
            },
            None => Self::Software,
        }
    }

    const fn from_config(mode: BaudSwitchMode) -> (Self, u8) {
        match mode {
            BaudSwitchMode::Hardware(raw) => (Self::from_live_switch(raw), raw),
            BaudSwitchMode::Software { switch_value } => (Self::Software, switch_value),
        }
    }

    const fn is_software(self) -> bool {
        matches!(self, Self::Software)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SwitchAxis<M> {
    mode: M,
    boot_value: u8,
    live_value: u8,
    changed: bool,
    mismatch: bool,
}

impl<M> SwitchAxis<M> {
    const fn new(mode: M, initial_value: u8) -> Self {
        Self {
            mode,
            boot_value: initial_value,
            live_value: initial_value,
            changed: false,
            mismatch: false,
        }
    }

    fn clear_on_reset(&mut self) {
        self.boot_value = self.live_value;
        self.changed = false;
        self.mismatch = false;
    }
}

struct HardwareSwitches {
    mac: SwitchAxis<ActiveMacMode>,
    baud: SwitchAxis<ActiveBaudMode>,
    live_updated: bool,
}

impl HardwareSwitches {
    const fn hardware_locked(mac: MacId, baud_rate: BaudRate) -> Self {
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
}

fn load_nv_byte<S: NonvolatileStore>(store: &mut S, key: ObjectPath) -> Option<u8> {
    let mut byte = [0u8; 1];
    match store.load(key, &mut byte) {
        Ok(Some(1)) => Some(byte[0]),
        _ => None,
    }
}

fn sync_nv_byte_if_changed<S: NonvolatileStore>(store: &mut S, key: ObjectPath, value: u8) {
    if load_nv_byte(store, key) != Some(value) {
        let _ = store.save(key, &[value]);
    }
}

/// Synchronous, zero-heap `DeviceNet` server with compile-time buffer capacities.
///
/// `EXP_CAP` sets the maximum explicit message body size (`7..=65535` bytes), and
/// `IO_CAP` sets the maximum I/O assembly image size (`16..=255` bytes).
pub struct Device<D, S = NoStorage, const EXP_CAP: usize = 64, const IO_CAP: usize = 16> {
    mac: MacId,
    default_mac: MacId,
    baud_rate: BaudRate,
    configured_baud_rate: BaudRate,
    switches: HardwareSwitches,
    identity: Identity,
    transport: Transport<EXP_CAP, IO_CAP>,
    dictionary: D,
    store: Option<S>,
    restart_on_bus_off: bool,
    bus_off_counter: u8,
    pending_reply_action: Option<PendingReplyAction>,
    tx_generation: u32,
    head_tx: Option<TxSource>,
    network: Network,
    reply: Option<CanFrame>,
    now: u64,
}

impl<D: fmt::Debug, S, const EXP_CAP: usize, const IO_CAP: usize> fmt::Debug
    for Device<D, S, EXP_CAP, IO_CAP>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Device")
            .field("mac", &self.mac)
            .field("baud_rate", &self.baud_rate)
            .field("configured_baud_rate", &self.configured_baud_rate)
            .field("mode", &self.transport.mode())
            .field("state", &self.network.state())
            .field("identity", &self.identity)
            .field("bus_off_counter", &self.bus_off_counter)
            .field("has_storage", &self.store.is_some())
            .field("dictionary", &self.dictionary)
            .finish_non_exhaustive()
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize>
    Device<D, S, EXP_CAP, IO_CAP>
{
    /// Constructs a `DeviceNet` server with compile-time static capacities.
    ///
    /// Fails to compile unless `7 <= EXP_CAP <= 65535` and `16 <= IO_CAP <= 255`.
    #[must_use]
    pub fn new(config: DeviceConfig, dictionary: D) -> Self {
        const {
            assert_exp_cap::<EXP_CAP>();
            assert_io_cap::<IO_CAP>();
        }
        let mut device = Self {
            mac: config.mac,
            default_mac: config.mac,
            baud_rate: config.baud_rate,
            configured_baud_rate: config.baud_rate,
            switches: HardwareSwitches::hardware_locked(config.mac, config.baud_rate),
            identity: config.identity,
            transport: Transport::empty(config.mode),
            dictionary,
            store: None,
            restart_on_bus_off: false,
            bus_off_counter: 0,
            pending_reply_action: None,
            tx_generation: 1,
            head_tx: None,
            network: Network::awaiting_identity(config.mac),
            reply: None,
            now: 0,
        };
        device.finish_init(config);
        device
    }

    /// Initializes a [`Device`] directly inside caller-owned [`MaybeUninit`] storage.
    ///
    /// Avoids large stack temporaries on resource-constrained targets such as Cortex-M.
    /// Fails to compile unless `7 <= EXP_CAP <= 65535` and `16 <= IO_CAP <= 255`.
    pub fn init_in_place(
        slot: &mut MaybeUninit<Self>,
        config: DeviceConfig,
        dictionary: D,
    ) -> &mut Self {
        const {
            assert_exp_cap::<EXP_CAP>();
            assert_io_cap::<IO_CAP>();
        }
        let device = slot.write(Self {
            mac: config.mac,
            default_mac: config.mac,
            baud_rate: config.baud_rate,
            configured_baud_rate: config.baud_rate,
            switches: HardwareSwitches::hardware_locked(config.mac, config.baud_rate),
            identity: config.identity,
            transport: Transport::empty(config.mode),
            dictionary,
            store: None,
            restart_on_bus_off: false,
            bus_off_counter: 0,
            pending_reply_action: None,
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
        if let Some(sw) = config.switches {
            let (mac_mode, mac_val) = ActiveMacMode::from_config(sw.mac_switch);
            let (baud_mode, baud_val) = ActiveBaudMode::from_config(sw.baud_switch);
            self.switches.mac = SwitchAxis::new(mac_mode, mac_val);
            self.switches.baud = SwitchAxis::new(baud_mode, baud_val);
            if let ActiveMacMode::Hardware { mac: hw_mac, .. } = mac_mode {
                self.mac = hw_mac;
                self.network = Network::awaiting_identity(hw_mac);
            }
            if let ActiveBaudMode::Hardware { baud: hw_baud, .. } = baud_mode {
                self.baud_rate = hw_baud;
                self.configured_baud_rate = hw_baud;
            }
        }
        #[cfg(all(
            any(feature = "group2-only", feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ))]
        if let Some(predefined) = self.transport.predefined_mut() {
            predefined.set_cos_sample_period_ms(config.cos_sample_period_ms, 0);
        }
        #[cfg(feature = "ucmm")]
        if let Transport::Ucmm(u) = &mut self.transport {
            let mask = config.ucmm_body_formats & UCMM_BODY_FORMAT_MASK;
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
    ///
    /// Must be called at most once before the node reaches [`NetworkState::Online`] or
    /// [`NetworkState::CommunicationFault`].
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ObjectStateConflict`] if storage is already bound or the device
    /// is already [`NetworkState::Online`] or [`NetworkState::CommunicationFault`],
    /// [`CipError::StoreOperationFailure`] if persisted bytes are malformed, or any error
    /// propagated from [`NonvolatileStore::load`].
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
        let nv_mac = match store.load(DEVICENET_MAC, &mut byte)? {
            None => None,
            Some(1) => Some(byte[0]),
            _ => return Err(CipError::StoreOperationFailure),
        };
        let nv_baud = match store.load(DEVICENET_BAUD, &mut byte)? {
            None => None,
            Some(1) => Some(byte[0]),
            _ => return Err(CipError::StoreOperationFailure),
        };
        self.switches.mac.changed = false;
        self.switches.baud.changed = false;
        match self.switches.mac.mode {
            ActiveMacMode::Software => {
                if let Some(raw_mac) = nv_mac
                    && let Some(nv_mac_id) = MacId::new(raw_mac)
                {
                    self.mac = nv_mac_id;
                    if self.mode() != DeviceMode::Local {
                        self.network.set_mac(nv_mac_id);
                    }
                }
            }
            ActiveMacMode::Hardware { mac, sync_nv: true } => {
                // Vol. 3 Ed. 1.16 §5-4.2.1: sync valid HW switch MAC into NV on boot/reset if changed.
                let raw = mac.get();
                if nv_mac != Some(raw) {
                    store.save(DEVICENET_MAC, &[raw])?;
                }
            }
            ActiveMacMode::Hardware { sync_nv: false, .. } => {}
        }
        match self.switches.baud.mode {
            ActiveBaudMode::Software => {
                if let Some(raw_baud) = nv_baud
                    && let Some(nv_baud_rate) = BaudRate::from_u8(raw_baud)
                {
                    self.baud_rate = nv_baud_rate;
                    self.configured_baud_rate = nv_baud_rate;
                }
            }
            ActiveBaudMode::Hardware {
                baud,
                sync_nv: true,
            } => {
                // Vol. 3 Ed. 1.16 §5-4.2.2: sync valid HW switch baud into NV on boot/reset if changed.
                let raw = baud.as_u8();
                if nv_baud != Some(raw) {
                    store.save(DEVICENET_BAUD, &[raw])?;
                }
            }
            ActiveBaudMode::Hardware { sync_nv: false, .. } => {}
        }
        self.restart_on_bus_off = restart;
        self.store = Some(store);
        self.refresh_tx_head();
        Ok(())
    }

    /// Updates live hardware MAC and baud switch readings (`0x03/1/6..=9`).
    ///
    /// Per Vol. 3 Ed. 1.16 §5-4.2.1/.2:
    /// - Keeps the active boot/reset `Hardware`/`Software` mode intact until reset.
    /// - Updates live switch values (`Attr 8` / `Attr 9`).
    /// - Latches `Attr 6` (`MACID_Switch_Changed`) when `mac_switch != boot_mac_value`, and
    ///   `Attr 7` (`BaudRate_Switch_Changed`) when `baud_switch <= 2 && baud_switch != boot_baud_value`
    ///   (dialing baud to PGM `> 2` is ignored at runtime).
    /// - Recomputes live mismatch flags (`mac_switch <= 63 && mac_switch != active_mac`,
    ///   `baud_switch <= 2 && baud_switch != active_baud`) without latching so dialing back or
    ///   to PGM clears Identity Bit 8 (`0x0100` `MINOR_RECOVERABLE_FAULT`) immediately.
    pub fn update_hardware_switches(&mut self, mac_switch: u8, baud_switch: u8) {
        self.switches.live_updated = true;
        self.switches.mac.live_value = mac_switch;
        self.switches.baud.live_value = baud_switch;
        if mac_switch != self.switches.mac.boot_value {
            self.switches.mac.changed = true;
        }
        if baud_switch <= MAX_BAUD_RATE_RAW && baud_switch != self.switches.baud.boot_value {
            self.switches.baud.changed = true;
        }
        self.switches.mac.mismatch =
            mac_switch <= can_id::MAX_MAC_ID && mac_switch != self.mac.get();
        self.switches.baud.mismatch =
            baud_switch <= MAX_BAUD_RATE_RAW && baud_switch != self.baud_rate.as_u8();
    }

    /// Returns structured indicator status inputs for driving ODVA Vol. 3 Ch. 9 MS/NS LEDs.
    ///
    /// Module fault flags exclude network-only [`NetworkState::CommunicationFault`], and
    /// `has_io_timed_out` reads the connection table directly so it is never masked by
    /// Extended Device Status faults.
    #[must_use]
    pub fn indicator_status(&self) -> IndicatorStatus {
        let net_state = self.state();
        let online = net_state == NetworkState::Online;
        let app_status = self.dictionary.identity_status() & identity_status::APPLICATION_MASK;
        let mac_switch_mismatch = self.switches.mac.mismatch;
        let baud_switch_mismatch = self.switches.baud.mismatch;
        IndicatorStatus {
            net_state,
            has_established_conn: online && self.transport.has_established_connection(),
            has_io_timed_out: online && self.transport.has_io_timed_out(),
            mod_minor_recoverable: (app_status & identity_status::MINOR_RECOVERABLE_FAULT != 0)
                || mac_switch_mismatch
                || baud_switch_mismatch,
            mod_major_recoverable: app_status & identity_status::MAJOR_RECOVERABLE_FAULT != 0,
            mod_unrecoverable: app_status & identity_status::MAJOR_UNRECOVERABLE_FAULT != 0,
            mac_switch_mismatch,
            baud_switch_mismatch,
        }
    }

    /// Returns the configured baud rate that takes effect on the next reset.
    #[must_use]
    pub const fn pending_baud_rate(&self) -> BaudRate {
        self.configured_baud_rate
    }

    /// Returns `true` if a [`NonvolatileStore`] has been bound to this device.
    #[must_use]
    pub fn has_storage(&self) -> bool {
        self.store.is_some()
    }

    /// Returns the active node MAC ID.
    #[must_use]
    pub fn mac(&self) -> MacId {
        self.mac
    }

    /// Returns the active CAN bus bit rate.
    #[must_use]
    pub fn baud_rate(&self) -> BaudRate {
        self.baud_rate
    }

    /// Returns the device's CIP Identity Object metadata.
    #[must_use]
    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Returns the current duplicate-MAC / network access state.
    #[must_use]
    pub fn state(&self) -> NetworkState {
        self.network.state()
    }

    /// Returns the active [`DeviceMode`].
    #[must_use]
    pub fn mode(&self) -> DeviceMode {
        self.transport.mode()
    }

    /// Returns the saturating CAN bus-off counter (`0x03/1/4`).
    #[must_use]
    pub fn bus_off_counter(&self) -> u8 {
        self.bus_off_counter
    }

    /// Returns a shared reference to the application object dictionary.
    #[must_use]
    pub fn dictionary(&self) -> &D {
        &self.dictionary
    }

    /// Returns a mutable reference to the application object dictionary.
    pub fn dictionary_mut(&mut self) -> &mut D {
        &mut self.dictionary
    }

    /// Selects the short message-body formats offered for dynamic UCMM connections (Vol. 3 Table 2-7.4).
    ///
    /// Bits `0..=3` select 8/8, 8/16, 16/16, and 16/8 formats respectively; bit `0` is enabled by default.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ServiceNotSupported`] if this instance is not in UCMM mode
    /// (`DeviceMode::Ucmm`, requires the `ucmm` feature), or a [`CipError`] from UCMM
    /// configuration if `mask` is invalid or a dynamic connection is open.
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

    /// Configures a predefined endpoint before it has been allocated.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ServiceNotSupported`] when the transport or feature is disabled,
    /// [`CipError::ObjectStateConflict`] if the predefined set is already owned, or
    /// [`CipError::InvalidParameter`] if sizes exceed `IO_CAP` or non-zero sizes use instance `0`.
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

    /// Resolves and configures a predefined connection's Assembly pair via [`PollAssemblyMap`].
    ///
    /// # Errors
    ///
    /// Returns any [`CipError`] from [`PollAssemblyMap::predefined_config`],
    /// [`CipError::InvalidParameter`] if returned instances do not match the requested ones,
    /// or any error from [`Self::configure_predefined`].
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
    ///
    /// # Errors
    ///
    /// Returns any [`CipError`] from [`Self::configure_predefined`].
    pub fn configure_poll(&mut self, config: PollConfig) -> Result<(), CipError> {
        self.configure_predefined(PredefinedConnection::Poll, config)
    }

    /// Binds an input/output pair with sizes and directions verified by the dictionary.
    ///
    /// # Errors
    ///
    /// Returns any [`CipError`] from [`PollAssemblyMap::poll_config`],
    /// [`CipError::InvalidParameter`] if instances mismatch, or any error from
    /// [`Self::configure_poll`].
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
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ServiceNotSupported`] when COS/cyclic is disabled or the device is
    /// in [`DeviceMode::Local`], [`CipError::ObjectStateConflict`] if owned, or
    /// [`CipError::InvalidParameter`] if sizes or instance IDs are invalid.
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

    /// Resolves and binds optional COS/cyclic ACK Assembly images via [`PollAssemblyMap`].
    ///
    /// Passing `(0, 0)` clears any previously configured ACK Assembly mapping.
    ///
    /// # Errors
    ///
    /// Returns any [`CipError`] from [`PollAssemblyMap::predefined_config`],
    /// [`CipError::InvalidParameter`] on instance mismatch, or any error from
    /// [`Self::configure_ack`].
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
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the addressed class, instance, attribute, service, or
    /// payload is unsupported or conflicts with active I/O state, or if `output` is too small.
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
        [0, additional_status::NONE]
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
        self.transport.connection_instance_stats().0
    }

    fn connection_instance_count(&self) -> u16 {
        self.transport.connection_instance_stats().1
    }

    fn dispatch_request<E: From<CipError>>(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
        on_wire: bool,
        dispatch_application: impl FnOnce(&mut D, Request<'_>, &mut [u8]) -> Result<usize, E>,
    ) -> Result<usize, E> {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if request.path.class == class_id::ASSEMBLY
            && request.service == SET
            && request.path.attribute == Some(attr::assembly::DATA)
            && self
                .io_bindings()
                .entries()
                .into_iter()
                .filter_map(|(_, pair)| pair)
                .any(|(_i, o)| o == Some(request.path.instance))
        {
            return Err(CipError::ObjectStateConflict.into());
        }
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let before = self.io_bindings();
        #[cfg(feature = "ucmm")]
        let dynamic_was_open = self.ucmm_is_open();

        let length = match request.path.class {
            class_id::IDENTITY..=class_id::DEVICENET | class_id::CONNECTION
                if self.application_extends(request) =>
            {
                dispatch_application(&mut self.dictionary, request, output)?
            }
            class_id::IDENTITY => {
                let (len, reset_kind) = self.identity.dispatch_product(
                    request,
                    output,
                    || self.identity_word(),
                    || self.dictionary.product_name(),
                )?;
                if let Some(kind) = reset_kind {
                    if on_wire {
                        self.pending_reply_action = Some(PendingReplyAction::Reset(kind));
                    } else {
                        self.reset_with(kind)?;
                    }
                    return Ok(0);
                }
                len
            }
            class_id::MESSAGE_ROUTER => self.router_object(request, output)?,
            class_id::DEVICENET => {
                let (len, pending) = self.device_object(request, output)?;
                if let Some(PendingReplyAction::ChangeMac(new_mac)) = pending {
                    if on_wire {
                        self.pending_reply_action = Some(PendingReplyAction::ChangeMac(new_mac));
                    } else {
                        self.apply_mac_change(new_mac);
                    }
                }
                len
            }
            class_id::CONNECTION => self.connection_object(request, output)?,
            #[cfg(all(
                any(feature = "cos", feature = "cyclic"),
                any(feature = "group2-only", feature = "ucmm")
            ))]
            class_id::ACK_HANDLER if self.has_ack_handler() => self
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
            if request.path.class == class_id::CONNECTION
                && matches!(request.service, SET | service::DELETE)
            {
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
        let connection_attribute = access
            && matches!(
                path.attribute,
                None | Some(
                    attr::connection::STATE..=attr::connection::EXPECTED_PACKET_RATE
                        | attr::connection::WATCHDOG_TIMEOUT_ACTION..=attr::connection::PRODUCED_INHIBIT_TIME
                )
            );
        let standard = match (path.class, path.instance) {
            (
                class_id::CONNECTION,
                connection::INSTANCE_EXPLICIT..=connection::INSTANCE_MULTICAST_POLL,
            ) if self.mode() != DeviceMode::Local => {
                request.service == service::DELETE
                    || connection_attribute
                    || !self.predefined_instance_present(path.instance)
            }
            #[cfg(feature = "ucmm")]
            (class_id::CONNECTION, devicenet_core::UCMM_INSTANCE)
                if self.mode() == DeviceMode::Ucmm =>
            {
                !self.ucmm_is_open() || request.service == service::DELETE || connection_attribute
            }
            (class_id::IDENTITY, 1)
                if matches!(
                    request.service,
                    service::GET_ATTRIBUTES_ALL | service::RESET
                ) =>
            {
                true
            }
            (class_id::DEVICENET, 1)
                if matches!(
                    request.service,
                    service::ALLOCATE_MASTER_SLAVE | service::RELEASE_MASTER_SLAVE
                ) =>
            {
                true
            }
            _ if !access => false,
            (class_id::IDENTITY, 0) => {
                matches!(
                    path.attribute,
                    Some(attr::CLASS_REVISION..=attr::CLASS_NUM_INSTANCES)
                )
            }
            (class_id::IDENTITY, 1) => matches!(
                path.attribute,
                Some(attr::identity::VENDOR_ID..=attr::identity::PRODUCT_NAME)
            ),
            (class_id::MESSAGE_ROUTER, 0) => {
                matches!(
                    path.attribute,
                    Some(attr::CLASS_REVISION..=attr::CLASS_NUM_INSTANCES)
                )
            }
            (class_id::MESSAGE_ROUTER, 1) => matches!(
                path.attribute,
                Some(attr::message_router::OBJECT_LIST | attr::message_router::NUMBER_AVAILABLE)
            ),
            (class_id::DEVICENET, 0) => {
                matches!(
                    path.attribute,
                    Some(attr::CLASS_REVISION..=attr::CLASS_NUM_INSTANCES)
                )
            }
            (class_id::DEVICENET, 1) => matches!(
                path.attribute,
                Some(attr::devicenet::MAC_ID..=attr::devicenet::BAUD_SWITCH_VALUE)
            ),
            (class_id::CONNECTION, 0) => {
                matches!(
                    path.attribute,
                    Some(attr::CLASS_REVISION..=attr::CLASS_NUM_INSTANCES)
                )
            }
            _ => false,
        };
        !standard && self.dictionary.claims_extension(path, request.service)
    }

    fn router_object(&self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError> {
        if request.path.instance > 1 {
            return Err(CipError::ObjectDoesNotExist);
        }
        if !matches!(request.service, GET | SET) {
            return Err(CipError::ServiceNotSupported);
        }
        if request.path.instance == 0 {
            if !matches!(
                request.path.attribute,
                Some(attr::CLASS_REVISION..=attr::CLASS_NUM_INSTANCES)
            ) {
                return Err(CipError::AttributeNotSupported);
            }
            read_only(request)?;
            return write_value(output, &MESSAGE_ROUTER_CLASS_REVISION.to_le_bytes());
        }
        // CIP Vol. 1 Ed. 3.37 §5A-3 / CIP PCTS §4.0: Message Router Instance 1 only supports GET (0x0E).
        if request.service != GET {
            return Err(CipError::ServiceNotSupported);
        }
        match request.path.attribute {
            Some(attr::message_router::OBJECT_LIST) => {
                read_only(request)?;
                self.write_object_list(output)
            }
            Some(attr::message_router::NUMBER_AVAILABLE) => {
                read_only(request)?;
                write_value(output, &self.capacity().to_le_bytes())
            }
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    fn write_object_list(&self, output: &mut [u8]) -> Result<usize, CipError> {
        let mut classes = [0u16; MESSAGE_ROUTER_CLASS_LIST_CAP];
        let mut count = 4usize;
        classes[..4].copy_from_slice(&[
            class_id::IDENTITY,
            class_id::MESSAGE_ROUTER,
            class_id::DEVICENET,
            class_id::CONNECTION,
        ]);
        if self.has_ack_handler()
            && let Some(slot) = classes.get_mut(count)
        {
            *slot = class_id::ACK_HANDLER;
            count += 1;
        }
        let tail = classes.get_mut(count..).unwrap_or(&mut []);
        let dict_count = self.dictionary.class_ids(tail).min(tail.len());
        let raw_len = count + dict_count;
        let active = classes
            .get_mut(..raw_len)
            .ok_or(CipError::ReplyDataTooLarge)?;
        active.sort_unstable();
        let mut unique = 0usize;
        let mut prev = None;
        for &class_id in active.iter() {
            if prev != Some(class_id) {
                unique += 1;
                prev = Some(class_id);
            }
        }
        let total_bytes = 2 + unique * 2;
        let dest = output
            .get_mut(..total_bytes)
            .ok_or(CipError::ReplyDataTooLarge)?;
        let (count_slot, body) = dest.split_at_mut(2);
        let unique_u16 = u16::try_from(unique).map_err(|_| CipError::ReplyDataTooLarge)?;
        count_slot.copy_from_slice(&unique_u16.to_le_bytes());
        let mut prev = None;
        let mut out_iter = body.as_chunks_mut::<2>().0.iter_mut();
        for &class_id in active.iter() {
            if prev != Some(class_id)
                && let Some(chunk) = out_iter.next()
            {
                *chunk = class_id.to_le_bytes();
                prev = Some(class_id);
            }
        }
        Ok(total_bytes)
    }

    fn device_object(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<(usize, Option<PendingReplyAction>), CipError> {
        if request.path.instance > 1 {
            return Err(CipError::ObjectDoesNotExist);
        }
        if request.path.instance == 0 {
            if !matches!(request.service, GET | SET) {
                return Err(CipError::ServiceNotSupported);
            }
            let value = match request.path.attribute {
                Some(attr::CLASS_REVISION) => DEVICENET_CLASS_REVISION,
                Some(attr::CLASS_MAX_INSTANCE | attr::CLASS_NUM_INSTANCES) => 1u16,
                _ => return Err(CipError::AttributeNotSupported),
            };
            read_only(request)?;
            return Ok((write_value(output, &value.to_le_bytes())?, None));
        }
        if !matches!(request.service, GET | SET) {
            return Err(CipError::ServiceNotSupported);
        }
        if request.path == BUS_OFF_INTERRUPT {
            return self.device_object_boi(request, output);
        }
        match request.path.attribute {
            Some(attr::devicenet::MAC_ID) => self.device_object_mac(request, output),
            Some(attr::devicenet::BAUD_RATE) => self.device_object_baud(request, output),
            Some(attr::devicenet::BUS_OFF_COUNTER) => {
                if request.service == SET {
                    let _ = decode_usint(request.data)?;
                    self.bus_off_counter = 0;
                    return Ok((0, None));
                }
                read_only(request)?;
                Ok((write_value(output, &[self.bus_off_counter])?, None))
            }
            Some(attr::devicenet::ALLOCATION_INFO) => {
                read_only(request)?;
                Ok((write_value(output, &self.allocation_information())?, None))
            }
            Some(attr::devicenet::MAC_SWITCH_CHANGED) => {
                read_only(request)?;
                Ok((
                    write_value(output, &[u8::from(self.switches.mac.changed)])?,
                    None,
                ))
            }
            Some(attr::devicenet::BAUD_SWITCH_CHANGED) => {
                read_only(request)?;
                Ok((
                    write_value(output, &[u8::from(self.switches.baud.changed)])?,
                    None,
                ))
            }
            Some(attr::devicenet::MAC_SWITCH_VALUE) => {
                read_only(request)?;
                Ok((write_value(output, &[self.switches.mac.live_value])?, None))
            }
            Some(attr::devicenet::BAUD_SWITCH_VALUE) => {
                read_only(request)?;
                Ok((write_value(output, &[self.switches.baud.live_value])?, None))
            }
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    fn device_object_boi(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<(usize, Option<PendingReplyAction>), CipError> {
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
            return Ok((0, None));
        }
        read_only(request)?;
        Ok((
            write_value(output, &[u8::from(self.restart_on_bus_off)])?,
            None,
        ))
    }

    fn device_object_mac(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<(usize, Option<PendingReplyAction>), CipError> {
        if request.service == SET {
            if !self.switches.mac.mode.is_software() {
                return Err(CipError::AttributeNotSettable);
            }
            let raw = decode_usint(request.data)?;
            let new_mac = MacId::new(raw).ok_or(CipError::InvalidAttributeValue)?;
            if let Some(store) = &mut self.store {
                store.save(DEVICENET_MAC, &[new_mac.get()])?;
            }
            return Ok((0, Some(PendingReplyAction::ChangeMac(new_mac))));
        }
        read_only(request)?;
        Ok((write_value(output, &[self.mac.get()])?, None))
    }

    fn device_object_baud(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<(usize, Option<PendingReplyAction>), CipError> {
        if request.service == SET {
            if !self.switches.baud.mode.is_software() {
                return Err(CipError::AttributeNotSettable);
            }
            let raw = decode_usint(request.data)?;
            let new_baud = BaudRate::from_u8(raw).ok_or(CipError::InvalidAttributeValue)?;
            if let Some(store) = &mut self.store {
                store.save(DEVICENET_BAUD, &[new_baud.as_u8()])?;
            }
            self.configured_baud_rate = new_baud;
            return Ok((0, None));
        }
        read_only(request)?;
        Ok((
            write_value(output, &[self.configured_baud_rate.as_u8()])?,
            None,
        ))
    }

    fn connection_object(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, CipError> {
        if request.path.instance == 0 {
            if !matches!(request.service, GET | SET) {
                return Err(CipError::ServiceNotSupported);
            }
            let value = match request.path.attribute {
                Some(attr::CLASS_REVISION) => CONNECTION_CLASS_REVISION,
                Some(attr::CLASS_MAX_INSTANCE) => self.connection_max_instance(),
                Some(attr::CLASS_NUM_INSTANCES) => self.connection_instance_count(),
                _ => return Err(CipError::AttributeNotSupported),
            };
            read_only(request)?;
            return write_value(output, &value.to_le_bytes());
        }

        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        if (connection::INSTANCE_EXPLICIT..=connection::INSTANCE_MULTICAST_POLL)
            .contains(&request.path.instance)
            && self.mode() != DeviceMode::Local
        {
            self.validate_io_start(request)?;
            if request.service == service::DELETE {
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
            if request.path.instance == connection::INSTANCE_MULTICAST_POLL
                && request.path.attribute == Some(attr::connection::CONSUMED_CONN_ID)
                && request.service == SET
                && request.data == self.group2(can_id::GROUP2_MSG_MULTICAST_CMD).to_le_bytes()
                && matches!(&self.transport, Transport::Ucmm(u) if u.ucmm.dynamic_group2_in_use())
            {
                return Err(CipError::ResourceUnavailable);
            }
            if request.path.instance == CONNECTION_INSTANCE_POLL
                && request.service == SET
                && matches!(
                    request.path.attribute,
                    Some(ATTR_PRODUCED_CONNECTION_PATH | ATTR_CONSUMED_CONNECTION_PATH)
                )
                && self.dictionary.supports_io_path_config()
            {
                return self.set_poll_connection_path(request);
            }
            let now = self.now;
            let mac = self.mac;
            let exp_cap = u16::try_from(EXP_CAP).unwrap_or(u16::MAX);
            return self
                .transport
                .predefined_mut()
                .ok_or(CipError::ObjectDoesNotExist)?
                .dispatch(mac, exp_cap, request, output, now);
        }

        #[cfg(feature = "ucmm")]
        if let Transport::Ucmm(u) = &mut self.transport
            && request.path.instance == devicenet_core::UCMM_INSTANCE
        {
            let len = u.ucmm.object(self.mac, request, output, self.now)?;
            if request.service == GET
                && matches!(
                    request.path.attribute,
                    Some(
                        attr::connection::PRODUCED_CONN_SIZE | attr::connection::CONSUMED_CONN_SIZE
                    )
                )
            {
                let exp_cap = u16::try_from(EXP_CAP).unwrap_or(u16::MAX);
                return write_value(output, &exp_cap.to_le_bytes());
            }
            return Ok(len);
        }

        Err(CipError::ObjectDoesNotExist)
    }

    fn clear_connections(&mut self) {
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let before = self.io_bindings();
        self.pending_reply_action = None;
        self.tx_generation = self.tx_generation.wrapping_add(1);
        self.head_tx = None;
        self.transport.reset(self.now);
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        self.bindings_changed(before);
        self.reply = None;
    }

    /// Reports a CAN bus-off condition and increments the saturating Bus-Off Counter (`0x03/1/4`).
    ///
    /// With Bus-Off Interrupt (BOI) enabled, an online port restarts duplicate MAC ID detection
    /// (Vol. 3 §2-3.1, §5-4).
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
        self.apply_reset_state(ResetKind::PowerCycle);
    }

    /// Resets the device according to `kind` ([`ResetKind::PowerCycle`] or [`ResetKind::RestoreDefaults`]).
    ///
    /// For [`ResetKind::RestoreDefaults`], clears bound nonvolatile storage first and
    /// resets BOI before reinitializing volatile state.
    ///
    /// # Errors
    ///
    /// Propagates any [`CipError`] returned by [`NonvolatileStore::clear_all`] during a
    /// [`ResetKind::RestoreDefaults`] reset without mutating device state.
    pub fn reset_with(&mut self, kind: ResetKind) -> Result<(), CipError> {
        if kind == ResetKind::RestoreDefaults {
            if let Some(store) = &mut self.store {
                store.clear_all()?;
            }
            self.restart_on_bus_off = false;
        }
        self.apply_reset_state(kind);
        Ok(())
    }

    fn apply_reset_state(&mut self, kind: ResetKind) {
        self.clear_connections();
        self.bus_off_counter = 0;

        if self.switches.live_updated {
            self.switches.mac.mode = ActiveMacMode::from_live_switch(self.switches.mac.live_value);
            self.switches.baud.mode =
                ActiveBaudMode::from_live_switch(self.switches.baud.live_value);
            self.switches.live_updated = false;
        }
        self.switches.mac.clear_on_reset();
        self.switches.baud.clear_on_reset();

        let mac_changed = match self.switches.mac.mode {
            ActiveMacMode::Hardware {
                mac: hw_mac,
                sync_nv,
            } => {
                let changed = hw_mac != self.mac;
                self.mac = hw_mac;
                if sync_nv && let Some(store) = &mut self.store {
                    sync_nv_byte_if_changed(store, DEVICENET_MAC, hw_mac.get());
                }
                changed
            }
            ActiveMacMode::Software => {
                if kind == ResetKind::RestoreDefaults {
                    let changed = self.default_mac != self.mac;
                    self.mac = self.default_mac;
                    changed
                } else if let Some(store) = &mut self.store
                    && let Some(raw_mac) = load_nv_byte(store, DEVICENET_MAC)
                    && let Some(nv_mac) = MacId::new(raw_mac)
                {
                    let changed = nv_mac != self.mac;
                    self.mac = nv_mac;
                    changed
                } else {
                    false
                }
            }
        };
        match self.switches.baud.mode {
            ActiveBaudMode::Hardware {
                baud: hw_baud,
                sync_nv,
            } => {
                self.configured_baud_rate = hw_baud;
                if sync_nv && let Some(store) = &mut self.store {
                    sync_nv_byte_if_changed(store, DEVICENET_BAUD, hw_baud.as_u8());
                }
            }
            ActiveBaudMode::Software => {
                // DeviceNet Vol. 3 Ed. 1.16 §5-4.2.2: software-settable (PGM) baud defaults to 125 kbps on Type 1 Reset.
                if kind == ResetKind::RestoreDefaults {
                    self.configured_baud_rate = BaudRate::Baud125k;
                } else if let Some(store) = &mut self.store
                    && let Some(raw_baud) = load_nv_byte(store, DEVICENET_BAUD)
                    && let Some(nv_baud) = BaudRate::from_u8(raw_baud)
                {
                    self.configured_baud_rate = nv_baud;
                }
            }
        }
        self.baud_rate = self.configured_baud_rate;

        self.dictionary.reset_application(kind);
        if self.mode() != DeviceMode::Local {
            if mac_changed {
                self.network.set_mac(self.mac);
            } else {
                self.network.reset();
            }
        }
        self.refresh_tx_head();
    }

    fn execute_wire_reset(&mut self, kind: ResetKind) {
        if self.reset_with(kind).is_err() {
            if kind == ResetKind::RestoreDefaults {
                self.restart_on_bus_off = false;
            }
            self.apply_reset_state(kind);
        }
    }

    fn apply_mac_change(&mut self, new_mac: MacId) {
        self.clear_connections();
        self.mac = new_mac;
        self.switches.mac.mismatch = self.switches.mac.live_value <= can_id::MAX_MAC_ID
            && self.switches.mac.live_value != new_mac.get();
        if self.mode() != DeviceMode::Local {
            self.network.set_mac(new_mac);
        }
        self.refresh_tx_head();
    }

    fn identity_word(&self) -> u16 {
        let switch_mismatch = self.switches.mac.mismatch || self.switches.baud.mismatch;
        let application = (self.dictionary.identity_status() & identity_status::APPLICATION_MASK)
            | if switch_mismatch {
                // Vol. 3 Ed. 1.16 §5-4.2.1/.2, Vol. 1 Ed. 3.37 §5A-2.3.1.5: live switch mismatch is Minor Recoverable Fault (Bit 8).
                identity_status::MINOR_RECOVERABLE_FAULT
            } else {
                0
            };
        #[cfg(any(feature = "group2-only", feature = "ucmm"))]
        let (owned, io_extended) = self.transport.predefined().map_or(
            (false, identity_status::EXT_NO_IO),
            PredefinedSet::io_status,
        );
        #[cfg(not(any(feature = "group2-only", feature = "ucmm")))]
        let (owned, io_extended) = (false, identity_status::EXT_NO_IO);
        let major_fault_mask =
            identity_status::MAJOR_RECOVERABLE_FAULT | identity_status::MAJOR_UNRECOVERABLE_FAULT;
        let extended = if application & major_fault_mask != 0
            || self.state() == NetworkState::CommunicationFault
        {
            identity_status::EXT_MINOR_FAULT
        } else if self.state() == NetworkState::Online {
            io_extended
        } else {
            identity_status::EXT_SELF_TESTING
        };
        application
            | u16::from(owned)
            | (extended << identity_status::EXTENDED_SHIFT)
            | if self.state() == NetworkState::CommunicationFault {
                identity_status::MAJOR_RECOVERABLE_FAULT
            } else {
                0
            }
    }

    fn confirmed_reply_action(&mut self, frame: &CanFrame) -> bool {
        const RESET_REPLY: u8 = service::RESET | service::REPLY_BIT;
        const SET_REPLY: u8 = service::SET_ATTRIBUTE_SINGLE | service::REPLY_BIT;
        let Some(action) = self.pending_reply_action else {
            return false;
        };
        match action {
            PendingReplyAction::Reset(kind) if matches!(frame.data(), [header, RESET_REPLY] if header & fragment::EXPLICIT_FRAG_BIT == 0) =>
            {
                self.execute_wire_reset(kind);
                true
            }
            PendingReplyAction::ChangeMac(new_mac) if matches!(frame.data(), [header, SET_REPLY] if header & fragment::EXPLICIT_FRAG_BIT == 0) =>
            {
                self.apply_mac_change(new_mac);
                true
            }
            _ => false,
        }
    }

    /// Pairs a pending frame with the token for its driver completion.
    #[must_use]
    pub fn pending_transmission(&self) -> Option<(u32, &CanFrame)> {
        self.pending_tx().map(|frame| (self.tx_generation, frame))
    }

    /// Ignores completions for work invalidated by reset, bus-off or a prior TX.
    pub fn complete_transmission(&mut self, token: u32, outcome: TxOutcome) -> bool {
        if token != self.tx_generation || self.pending_tx().is_none() {
            return false;
        }
        self.tx_result(outcome);
        true
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn group2(&self, message: u16) -> u16 {
        can_id::GROUP2_BASE | (u16::from(self.mac.get()) << can_id::MAC_SHIFT) | message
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
            TxSource::Ucmm => self.transport.ucmm_port().and_then(|p| p.engine.pending()),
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

    /// Accepts a received CAN frame, returning [`ReceiveBusy`] before dispatching its service.
    ///
    /// Driver loopback of local transmissions must be filtered by the adapter.
    ///
    /// # Errors
    ///
    /// Returns [`ReceiveBusy`] when the device already holds a pending transmit frame
    /// that must be drained before accepting a frame requiring a reply.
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
                if let Some(res) =
                    predefined.receive_io(self.mac, frame, self.now, busy, &mut self.dictionary)
                {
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
        if frame.id() == self.group2(can_id::GROUP2_MSG_EXPLICIT_REQ) {
            return self.receive_predefined_explicit(frame);
        }
        if frame.id() != self.group2(can_id::GROUP2_MSG_ALLOC) {
            return Ok(());
        }
        let &[header, service, ref body @ ..] = frame.data() else {
            return Ok(());
        };
        if header & fragment::EXPLICIT_FRAG_BIT != 0 || service & service::REPLY_BIT != 0 {
            return Ok(());
        }
        if self.pending_tx().is_some() {
            return Err(ReceiveBusy);
        }
        let mut bytes = [0u8; can_id::MAX_DLC];
        let result =
            self.explicit_service(ExplicitPort::Unconnected, service, body, &mut bytes[2..]);
        self.queue_unconnected_reply(
            self.group2(can_id::GROUP2_MSG_EXPLICIT_RSP),
            header,
            service,
            bytes,
            result,
        );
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
            || predefined.owner().map(MacId::get) != Some(header & can_id::MAC_MASK)
        {
            return Ok(());
        }
        let route = ReplyRoute {
            id: self.group2(can_id::GROUP2_MSG_EXPLICIT_RSP),
            header: header & fragment::EXPLICIT_HEADER_MASK,
        };
        self.receive_connected_explicit(ExplicitPort::Predefined, frame, route)
    }

    #[cfg(feature = "ucmm")]
    fn receive_ucmm(&mut self, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if frame.id() == self.group2(can_id::GROUP2_MSG_EXPLICIT_REQ) {
            return self.receive_predefined_explicit(frame);
        }
        let &[header, service, ref args @ ..] = frame.data() else {
            return Ok(());
        };
        let management =
            (can_id::UCMM_REQUEST_BASE..=can_id::UCMM_REQUEST_END).contains(&frame.id());
        if management {
            return self.receive_ucmm_management(frame.id(), header, service, args);
        }

        let Transport::Ucmm(u) = &self.transport else {
            return Ok(());
        };
        let Some((tx_id, tx_header)) = u.ucmm.connected_route(self.mac, frame, header) else {
            return Ok(());
        };
        let format = u.ucmm.body_format().unwrap_or_default();
        self.receive_connected_explicit(
            ExplicitPort::Dynamic(format),
            frame,
            ReplyRoute {
                id: tx_id,
                header: tx_header,
            },
        )
    }

    #[cfg(feature = "ucmm")]
    fn receive_ucmm_management(
        &mut self,
        frame_id: u16,
        header: u8,
        service: u8,
        args: &[u8],
    ) -> Result<(), ReceiveBusy> {
        if header & can_id::MAC_MASK != self.mac.get()
            || header & fragment::EXPLICIT_FRAG_BIT != 0
            || service & service::REPLY_BIT != 0
        {
            return Ok(());
        }
        if self.pending_tx().is_some() {
            return Err(ReceiveBusy);
        }
        let peer = u8::try_from(frame_id & u16::from(can_id::MAC_MASK)).unwrap_or(0);
        let reply_header = (header & fragment::EXPLICIT_XID_BIT) | peer;
        let reply_id = can_id::UCMM_RESPONSE_BASE | u16::from(self.mac.get());

        if service == service::UCMM_CLOSE
            && let [low, high] = *args
        {
            let instance = u16::from_le_bytes([low, high]);
            if (connection::INSTANCE_EXPLICIT..=connection::INSTANCE_MULTICAST_POLL)
                .contains(&instance)
            {
                let path = ObjectPath {
                    class: class_id::CONNECTION,
                    instance,
                    attribute: None,
                };
                let result = self
                    .dispatch(
                        Request {
                            path,
                            service: service::DELETE,
                            data: &[],
                        },
                        &mut [],
                    )
                    .map_err(|e| (e.code(), additional_status::NONE));
                self.queue_unconnected_reply(
                    reply_id,
                    reply_header,
                    service,
                    [0; can_id::MAX_DLC],
                    result,
                );
                return Ok(());
            }
        }

        let multicast = self
            .transport
            .predefined()
            .and_then(PredefinedSet::multicast_consumed_id)
            == Some(self.group2(can_id::GROUP2_MSG_MULTICAST_CMD));
        let mut bytes = [0u8; can_id::MAX_DLC];
        let result = if service == service::UCMM_OPEN
            && let [_, group_byte] = *args
            && group_byte >> can_id::UCMM_GROUP_SHIFT == devicenet_core::ExplicitGroup::Two as u8
            && multicast
        {
            Err((
                CipError::ResourceUnavailable.code(),
                additional_status::NO_MORE_IDENTIFIERS,
            ))
        } else {
            let before = self.io_bindings();
            let Transport::Ucmm(u) = &mut self.transport else {
                return Ok(());
            };
            let was_open = u.ucmm.is_open();
            let res = u
                .ucmm
                .management(peer, service, args, self.now, &mut bytes[2..])
                .map_err(ExplicitError::codes);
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
        Ok(())
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn receive_connected_explicit(
        &mut self,
        port_kind: ExplicitPort,
        frame: &CanFrame,
        route: ReplyRoute,
    ) -> Result<(), ReceiveBusy> {
        let bytes = frame.data();
        let Some((&first, after_header)) = bytes.split_first() else {
            return Ok(());
        };
        let Some((&second, args)) = after_header.split_first() else {
            return Ok(());
        };
        let fragmented = first & fragment::EXPLICIT_FRAG_BIT != 0;
        if (!fragmented && second & service::REPLY_BIT != 0)
            || (fragmented
                && second == 0
                && args.first().is_some_and(|s| s & service::REPLY_BIT != 0))
        {
            return Ok(());
        }

        if fragmented {
            let is_ack = second >> fragment::KIND_SHIFT == fragment::KIND_ACK;
            if !is_ack && self.pending_tx().is_some() {
                return Err(ReceiveBusy);
            }
            let (complete, activity, drop_gt_7f) = {
                let port = self.port_mut(port_kind).ok_or(ReceiveBusy)?;
                let complete = port
                    .engine
                    .receive_fragment(bytes, route.id, route.header)?
                    .is_some();
                let drop_gt_7f = !is_ack
                    && port
                        .engine
                        .buffers()
                        .0
                        .first()
                        .is_some_and(|s| s & service::REPLY_BIT != 0);
                if drop_gt_7f {
                    port.engine.reset();
                    port.pending_dispatch = None;
                }
                let activity = !drop_gt_7f && port.engine.take_received_activity();
                (complete, activity, drop_gt_7f)
            };
            if drop_gt_7f {
                return Ok(());
            }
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
        let service = second;
        let mut resp = [0u8; EXP_CAP];
        let len = Self::encode_explicit_reply(
            self.explicit_service(port_kind, service, args, &mut resp[1..]),
            service,
            &mut resp,
        );
        if len != 0
            && let Some(port) = self.port_mut(port_kind)
            && let (Some(dst), Some(src)) = (
                port.engine.response_buffer().get_mut(..len),
                resp.get(..len),
            )
        {
            dst.copy_from_slice(src);
            let _ = port.engine.finish_response(len, route.id, route.header);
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
                if n < reply.len()
                    && let Some(first) = reply.first_mut()
                {
                    *first = service | service::REPLY_BIT;
                    return n + 1;
                }
                0
            }
            Err((general, additional)) => {
                if let Some(slot) = reply.get_mut(..3) {
                    slot.copy_from_slice(&[service::ERROR_RESPONSE, general, additional]);
                    return 3;
                }
                0
            }
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn queue_unconnected_reply(
        &mut self,
        id: u16,
        header: u8,
        service: u8,
        mut bytes: [u8; can_id::MAX_DLC],
        result: Result<usize, (u8, u8)>,
    ) {
        bytes[0] = header;
        let len = match result {
            Ok(count) => {
                bytes[1] = service | service::REPLY_BIT;
                2usize.saturating_add(count)
            }
            Err((general, additional)) => {
                bytes[1..4].copy_from_slice(&[service::ERROR_RESPONSE, general, additional]);
                4
            }
        };
        self.reply = bytes
            .get(..len)
            .and_then(|slice| CanFrame::new(id, slice).ok());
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
        if unconnected
            && !matches!(
                service,
                service::ALLOCATE_MASTER_SLAVE | service::RELEASE_MASTER_SLAVE
            )
        {
            return Err((
                CipError::ResourceUnavailable.code(),
                additional_status::NO_MORE_IDENTIFIERS,
            )); // Volume 3 Ed. 1.16 §3-14
        }
        let Some((class, instance, arguments)) =
            devicenet_core::decode_explicit_path(port.format(), body)
        else {
            return Err((CipError::NotEnoughData.code(), additional_status::NONE));
        };
        if (class, instance) == (class_id::DEVICENET, 1)
            && matches!(
                service,
                service::ALLOCATE_MASTER_SLAVE | service::RELEASE_MASTER_SLAVE
            )
        {
            let before = self.io_bindings();
            let result = self.allocation_service(port, service, arguments, output);
            self.bindings_changed(before);
            self.synchronize_io();
            self.reconcile_closed_ports();
            return result;
        }
        if unconnected {
            return Err((
                CipError::ResourceUnavailable.code(),
                additional_status::NO_MORE_IDENTIFIERS,
            ));
        }
        let (attribute, data) = match service {
            GET | SET => {
                let (attribute, data) = arguments
                    .split_first()
                    .ok_or((CipError::NotEnoughData.code(), additional_status::NONE))?;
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
                other => other.codes(),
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
            return Err((
                CipError::ServiceNotSupported.code(),
                additional_status::NONE,
            ));
        };
        if service == service::ALLOCATE_MASTER_SLAVE {
            predefined.allocation_request(body, now, dynamic)?;
            let first = out
                .first_mut()
                .ok_or((CipError::ReplyDataTooLarge.code(), additional_status::NONE))?;
            *first = port.format(); // Vol. 3 §3-5.1.3: format of the requesting port.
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
        for ((kind, old), (_, new)) in before.entries().into_iter().zip(after.entries()) {
            if old != new
                && let Some((input, output)) = old
            {
                if let Some(predefined) = self.transport.predefined_mut() {
                    predefined.record_io(kind, false);
                }
                self.dictionary.io_connection_closed(input, output);
            }
        }
        for ((_, old), (_, new)) in before.entries().into_iter().zip(after.entries()) {
            if old != new
                && let Some((input, output)) = new
            {
                self.dictionary.io_connection_opened(input, output);
            }
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn set_poll_connection_path(&mut self, request: Request<'_>) -> Result<usize, CipError> {
        let predefined = self
            .transport
            .predefined()
            .ok_or(CipError::ObjectDoesNotExist)?;
        if !predefined.instance_present(CONNECTION_INSTANCE_POLL) {
            return Err(CipError::ObjectDoesNotExist);
        }
        if !predefined.is_poll_owner() {
            return Err(CipError::AttributeNotSettable);
        }
        if !predefined.poll_is_configuring() {
            return Err(CipError::ObjectStateConflict);
        }
        let instance = parse_assembly_epath(request.data)?;
        let direction = if request.path.attribute == Some(ATTR_PRODUCED_CONNECTION_PATH) {
            IoDirection::Produced
        } else {
            IoDirection::Consumed
        };
        let size = self
            .dictionary
            .resolve_io_assembly_size(instance, direction)?;
        if size > IO_CAP {
            return Err(CipError::InvalidAttributeValue);
        }
        let size_u8 = u8::try_from(size).map_err(|_| CipError::InvalidAttributeValue)?;
        self.transport
            .predefined_mut()
            .ok_or(CipError::ObjectDoesNotExist)?
            .update_poll_endpoint(direction, instance, size_u8)?;
        Ok(0)
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn validate_io_start(&self, req: Request<'_>) -> Result<(), CipError> {
        if req.service == SET
            && req.path.attribute == Some(attr::connection::EXPECTED_PACKET_RATE)
            && req.data.len() == 2
            && let Some(predefined) = self.transport.predefined()
            && let Some(mapping) = predefined.mapping_for_instance(req.path.instance)
        {
            let (input, output) = predefined::assembly_pair(mapping);
            let current = self.io_bindings();
            let active = match req.path.instance {
                connection::INSTANCE_POLL => current.poll.is_some(),
                connection::INSTANCE_BIT_STROBE => current.bit_strobe.is_some(),
                connection::INSTANCE_COS_CYCLIC => {
                    current.cos.is_some() || current.cyclic.is_some()
                }
                connection::INSTANCE_MULTICAST_POLL => current.multicast.is_some(),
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
            if attribute != additional_status::NONE {
                return (err.code(), attribute);
            }
            if self.validate_io_start(req).is_err()
                && let Some(map) = predefined.mapping_for_instance(req.path.instance)
            {
                let (input, output) = predefined::assembly_pair(map);
                let outgoing = input.is_some()
                    && (output.is_none()
                        || self.dictionary.validate_io_assemblies(input, None).is_err());
                let path_attr = if outgoing {
                    attr::connection::PRODUCED_CONN_PATH
                } else {
                    attr::connection::CONSUMED_CONN_PATH
                };
                return (
                    err.code(),
                    u8::try_from(path_attr).unwrap_or(additional_status::NONE),
                );
            }
        }
        (err.code(), additional_status::NONE)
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
    fn complete_explicit_port(&mut self, port_kind: ExplicitPort, outcome: TxOutcome) {
        let sent = outcome == TxOutcome::Sent;
        if sent
            && let Some(frame) = self
                .port_mut(port_kind)
                .and_then(|p| p.engine.pending().copied())
            && self.confirmed_reply_action(&frame)
        {
            return;
        }
        let now = self.now;
        let pending_dispatch = if let Some(port) = self.port_mut(port_kind) {
            port.engine.tx_result(outcome, now);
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
                let n = body.len().min(EXP_CAP);
                if let (Some(dst), Some(src)) = (input_buf.get_mut(..n), body.get(..n)) {
                    dst.copy_from_slice(src);
                    n
                } else {
                    0
                }
            } else {
                0
            };
            match input_buf.get(..input_len).and_then(<[u8]>::split_first) {
                Some((&service, args)) if service & service::REPLY_BIT == 0 => {
                    let res = self.explicit_service(port_kind, service, args, &mut resp_buf[1..]);
                    let resp_len = Self::encode_explicit_reply(res, service, &mut resp_buf);
                    if resp_len != 0
                        && let Some(port) = self.port_mut(port_kind)
                        && let (Some(dst), Some(src)) = (
                            port.engine.response_buffer().get_mut(..resp_len),
                            resp_buf.get(..resp_len),
                        )
                    {
                        dst.copy_from_slice(src);
                        let _ = port
                            .engine
                            .finish_response(resp_len, route.id, route.header);
                    }
                }
                None => {
                    if let Some(port) = self.port_mut(port_kind)
                        && let Some(dst) = port.engine.response_buffer().get_mut(..3)
                    {
                        dst.copy_from_slice(&[
                            service::ERROR_RESPONSE,
                            CipError::NotEnoughData.code(),
                            additional_status::NONE,
                        ]);
                        let _ = port.engine.finish_response(3, route.id, route.header);
                    }
                }
                _ => {}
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

    fn tx_result(&mut self, outcome: TxOutcome) {
        let Some(head) = self.head_tx else {
            return;
        };
        let sent = outcome == TxOutcome::Sent;
        if sent
            && head == TxSource::Reply
            && let Some(response) = self.reply
            && self.confirmed_reply_action(&response)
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
                self.complete_explicit_port(ExplicitPort::Predefined, outcome);
            }
            #[cfg(feature = "ucmm")]
            TxSource::Ucmm => {
                let format = match &self.transport {
                    Transport::Ucmm(u) => u.ucmm.body_format().unwrap_or_default(),
                    _ => MessageBodyFormat::default(),
                };
                self.complete_explicit_port(ExplicitPort::Dynamic(format), outcome);
            }
            TxSource::Network => {
                self.network.tx_result(outcome);
            }
            TxSource::Producer => {
                #[cfg(any(feature = "group2-only", feature = "ucmm"))]
                {
                    let mac = self.mac;
                    let now = self.now;
                    if let Some(predefined) = self.transport.predefined_mut() {
                        predefined.producer_sent(outcome, now, &mut self.dictionary);
                        predefined.synchronize_io(mac, now, &mut self.dictionary);
                    }
                }
            }
        }
        self.refresh_tx_head();
    }
}

impl<D: ObjectDictionary, S: NonvolatileStore, const EXP_CAP: usize, const IO_CAP: usize> TaggedNode
    for Device<D, S, EXP_CAP, IO_CAP>
{
    fn pending_transmission(&self) -> Option<(u32, &CanFrame)> {
        Self::pending_transmission(self)
    }

    fn complete_transmission(&mut self, token: u32, outcome: TxOutcome) -> bool {
        Self::complete_transmission(self, token, outcome)
    }
}

fn decode_usint(data: &[u8]) -> Result<u8, CipError> {
    match data {
        [] => Err(CipError::NotEnoughData),
        [value] => Ok(*value),
        _ => Err(CipError::TooMuchData),
    }
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
fn parse_assembly_epath(data: &[u8]) -> Result<u16, CipError> {
    if data.is_empty() {
        return Err(CipError::NotEnoughData);
    }
    let (class_id, after_class) = match data {
        [LOGICAL_SEGMENT_CLASS_8, class, rest @ ..] => (u16::from(*class), rest),
        [LOGICAL_SEGMENT_CLASS_16, 0, lo, hi, rest @ ..] => (u16::from_le_bytes([*lo, *hi]), rest),
        _ => return Err(CipError::InvalidAttributeValue),
    };
    if class_id != CLASS_ASSEMBLY {
        return Err(CipError::InvalidAttributeValue);
    }

    let (instance, after_inst) = match after_class {
        [LOGICAL_SEGMENT_INSTANCE_8, inst, rest @ ..] => (u16::from(*inst), rest),
        [LOGICAL_SEGMENT_INSTANCE_16, 0, lo, hi, rest @ ..] => {
            (u16::from_le_bytes([*lo, *hi]), rest)
        }
        _ => return Err(CipError::InvalidAttributeValue),
    };
    if instance == 0 {
        return Err(CipError::InvalidAttributeValue);
    }

    match after_inst {
        [] => Ok(instance),
        [LOGICAL_SEGMENT_ATTR_8, attr, rest @ ..] => {
            if u16::from(*attr) != ATTR_ASSEMBLY_DATA {
                return Err(CipError::InvalidAttributeValue);
            }
            if !rest.is_empty() {
                return Err(CipError::TooMuchData);
            }
            Ok(instance)
        }
        [LOGICAL_SEGMENT_ATTR_16, 0, lo, hi, rest @ ..] => {
            if u16::from_le_bytes([*lo, *hi]) != ATTR_ASSEMBLY_DATA {
                return Err(CipError::InvalidAttributeValue);
            }
            if !rest.is_empty() {
                return Err(CipError::TooMuchData);
            }
            Ok(instance)
        }
        _ => Err(CipError::InvalidAttributeValue),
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
        let dev = Device::init_in_place(
            &mut slot,
            test_config(DeviceMode::default()),
            StaticDictionary::new(),
        );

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
                match (
                    req.service,
                    req.path.class,
                    req.path.instance,
                    req.path.attribute,
                ) {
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
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(1_000);
        dev.tx_result(TxOutcome::Sent);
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
        dev.tx_result(TxOutcome::Sent);

        // Allocate Predefined Explicit + Poll (0x03) over UCMM Instance 6!
        dev.on_frame(&CanFrame::new(0x601, &[0x05, 0x4b, 0x03, 0x01, 0x03, 0x01]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x01, 0xcb, 0]);
        dev.tx_result(TxOutcome::Sent);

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
        dev.tx_result(TxOutcome::Sent);

        // Now Port 1 is mid-reception (`receiving() == true`). Send a complete request on Port 6!
        dev.on_frame(&CanFrame::new(0x601, &[0x05, 0x0e, 0x05, 0x06, 0x07]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x01, 0x8e, 64, 0]);
        dev.tx_result(TxOutcome::Sent);

        // Finish Port 1's fragmented request; Port 1 returns fragmented 11-byte response!
        dev.on_frame(&CanFrame::new(0x42c, &[0x81, 0x81]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x81, 0xc1, 0]); // Final ACK
        dev.tx_result(TxOutcome::Sent);
        assert_eq!(
            dev.pending_tx().unwrap().data(),
            &[0x81, 0x00, 0x8e, 1, 2, 3, 4, 5]
        );
        dev.tx_result(TxOutcome::Sent);
        // While Port 1 is transmitting (awaiting peer ACK), Port 6 can still start a fragmented request!
        dev.on_frame(&CanFrame::new(0x601, &[0x85, 0x00, 0x0e, 0x02, 0x01, 0x01]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x81, 0xc0, 0]); // ACK 0 on Port 6, NOT 0x02/0xff!
        dev.tx_result(TxOutcome::Sent);

        // Complete Port 1 ACK -> sends second fragment of Port 1 response.
        dev.on_frame(&CanFrame::new(0x42c, &[0x81, 0xc0, 0]).unwrap())
            .unwrap();
        assert_eq!(
            dev.pending_tx().unwrap().data(),
            &[0x81, 0x81, 6, 7, 8, 9, 10]
        );
        dev.tx_result(TxOutcome::Sent);
        dev.on_frame(&CanFrame::new(0x42c, &[0x81, 0xc1, 0]).unwrap())
            .unwrap();

        // Complete Port 6's fragmented request -> gets Object_list (0x02/1/1) including 0x04, 0x30!
        dev.on_frame(&CanFrame::new(0x601, &[0x85, 0x81]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x81, 0xc1, 0]);
        dev.tx_result(TxOutcome::Sent);
        // Object_list: count + 6 or 7 classes = 14 or 16 bytes -> fragmented!
        assert_eq!(dev.pending_tx().unwrap().data()[1], 0x00);
        dev.tx_result(TxOutcome::Sent);
        dev.on_frame(&CanFrame::new(0x601, &[0x85, 0xc0, 0]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);
        if dev.pending_tx().is_some() {
            dev.tx_result(TxOutcome::Sent);
        }
        dev.on_frame(&CanFrame::new(0x601, &[0x85, 0xc1, 0]).unwrap())
            .unwrap();
        if let Some(frame) = dev.pending_tx()
            && frame.data()[1] & 0xc0 == 0x80
        {
            dev.tx_result(TxOutcome::Sent);
            dev.on_frame(&CanFrame::new(0x601, &[0x85, 0xc2, 0]).unwrap())
                .unwrap();
        }
        assert!(dev.pending_tx().is_none());

        // Set Poll EPR and verify Vol. 3 §3-11.2 0-byte Poll Idle stays Idle (Extended Status 7)!
        dev.on_frame(&CanFrame::new(0x42c, &[0x01, 0x10, 0x05, 0x02, 0x09, 0x00, 0x00]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);
        dev.on_frame(&CanFrame::new(0x42d, &[]).unwrap()).unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0xaa, 0x55]);
        dev.tx_result(TxOutcome::Sent);
        assert_eq!(dev.identity_word() & 0x00f0, 0x0070); // Idle (7)

        // Identity Reset Type 1 (RestoreDefaults) clears NV after confirmed 0x85 TX!
        dev.on_frame(&CanFrame::new(0x601, &[0x05, 0x05, 0x01, 0x01, 0x01]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x01, 0x85]);
        // Before TX confirmation, still Online and BOI still true.
        assert_eq!(dev.state(), NetworkState::Online);
        dev.tx_result(TxOutcome::Sent);
        assert_eq!(dev.state(), NetworkState::Checking);
        assert_eq!(
            dev.dictionary().last_reset,
            Some(ResetKind::RestoreDefaults)
        );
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
                match (
                    req.service,
                    req.path.class,
                    req.path.instance,
                    req.path.attribute,
                ) {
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
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(1_000);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(2_000);
        assert_eq!(dev.state(), NetworkState::Online);

        // Allocate Explicit + Bit-Strobe (0x05) from MAC 1, then set Bit-Strobe EPR = 0.
        dev.on_frame(&CanFrame::new(0x44e, &[1, 0x4b, 3, 1, 5, 1]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);
        dev.on_frame(&CanFrame::new(0x44c, &[1, 0x10, 5, 3, 9, 0, 0]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);

        // Trigger valid 8-byte Bit-Strobe run frame -> queues 0x389 reply.
        let run = CanFrame::new(0x408, &[0, 2, 0, 0, 0, 0, 0, 0]).unwrap();
        dev.on_frame(&run).unwrap();
        let expected_reply = CanFrame::new(0x389, &[0xa5, 0xa5]).unwrap();
        assert_eq!(dev.pending_tx(), Some(&expected_reply));
        dev.tx_result(TxOutcome::Retry);

        // Invalid-length (7-byte) Bit-Strobe frame returns Ok(()) but MUST NOT clobber pending reply!
        dev.on_frame(&CanFrame::new(0x408, &[9; 7]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx(), Some(&expected_reply));
        assert_eq!(dev.on_frame(&run), Err(ReceiveBusy));
        assert_eq!(dev.dictionary().writes, 1);
    }

    #[test]
    fn base_objects_attribute_precedence_and_bus_off_counter_reset() {
        let mut dev: Device<_> =
            Device::new(test_config(DeviceMode::Local), StaticDictionary::new());
        let mut out = [0u8; 8];

        // Class 0x02 (Inst 0), Class 0x03 (Inst 0 & 1), Class 0x05 (Inst 0):
        // SET on unsupported attr 99 returns AttributeNotSupported (0x14), not 0x0E;
        // Class 0x02 Inst 1 does not support SET -> ServiceNotSupported (0x08).
        assert_eq!(
            dev.dispatch(
                Request {
                    service: SET,
                    path: ObjectPath {
                        class: 2,
                        instance: 1,
                        attribute: Some(99),
                    },
                    data: &[0],
                },
                &mut out,
            ),
            Err(CipError::ServiceNotSupported)
        );
        for (class, instance) in [(2u16, 0u16), (3, 0), (3, 1), (5, 0)] {
            let set_unsupported = Request {
                service: SET,
                path: ObjectPath {
                    class,
                    instance,
                    attribute: Some(99),
                },
                data: &[0],
            };
            assert_eq!(
                dev.dispatch(set_unsupported, &mut out),
                Err(CipError::AttributeNotSupported)
            );
            let bad_svc = Request {
                service: 0x35,
                path: ObjectPath {
                    class,
                    instance,
                    attribute: Some(99),
                },
                data: &[],
            };
            assert_eq!(
                dev.dispatch(bad_svc, &mut out),
                Err(CipError::ServiceNotSupported)
            );
        }

        // Bus-Off Counter (0x03/1/4): increments on bus_off, resets to 0 on 1-byte SET.
        dev.bus_off();
        assert_eq!(dev.dispatch(get_req(3, 1, 4), &mut out), Ok(1));
        assert_eq!(out[0], 1);
        assert_eq!(
            dev.dispatch(
                Request {
                    service: SET,
                    path: ObjectPath {
                        class: 3,
                        instance: 1,
                        attribute: Some(4),
                    },
                    data: &[],
                },
                &mut out,
            ),
            Err(CipError::NotEnoughData)
        );
        assert_eq!(
            dev.dispatch(
                Request {
                    service: SET,
                    path: ObjectPath {
                        class: 3,
                        instance: 1,
                        attribute: Some(4),
                    },
                    data: &[0x50],
                },
                &mut out,
            ),
            Ok(0)
        );
        assert_eq!(dev.dispatch(get_req(3, 1, 4), &mut out), Ok(1));
        assert_eq!(out[0], 0);
    }

    #[cfg(all(feature = "group2-only", feature = "poll"))]
    #[test]
    fn active_assembly_conflict_only_applies_to_attribute_3() {
        struct IoApp {
            writes: u8,
        }
        impl ObjectDictionary for IoApp {
            fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
                match (
                    req.service,
                    req.path.class,
                    req.path.instance,
                    req.path.attribute,
                ) {
                    (GET, 4, 2, Some(3)) => {
                        out[..2].copy_from_slice(&[1, 2]);
                        Ok(2)
                    }
                    (SET, 4, 2, Some(3)) | (SET, 4, 7, Some(4)) => {
                        Err(CipError::AttributeNotSettable)
                    }
                    (SET, 4, 7, Some(3)) => {
                        self.writes += 1;
                        Ok(0)
                    }
                    (GET, 4, 7, Some(4)) => write_value(out, &2u16.to_le_bytes()),
                    (GET | SET, 4, 7, Some(_)) => Err(CipError::AttributeNotSupported),
                    _ => Err(CipError::PathDestinationUnknown),
                }
            }
        }

        let mut dev = Device::<IoApp, NoStorage, 64, 16>::new(
            test_config(DeviceMode::Group2Only),
            IoApp { writes: 0 },
        );
        dev.configure_poll(PollConfig {
            input_instance: 2,
            output_instance: 7,
            input_size: 2,
            output_size: 2,
        })
        .unwrap();
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(1_000);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(2_000);
        assert_eq!(dev.state(), NetworkState::Online);

        // Allocate Poll + Explicit (0x03) from MAC 1, then establish Poll with EPR=100.
        dev.on_frame(&CanFrame::new(0x42e, &[1, 0x4b, 3, 1, 3, 1]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);
        dev.on_frame(&CanFrame::new(0x42c, &[1, 0x10, 5, 2, 9, 100, 0]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);

        // Active Output Assembly 7 SET attr 3 -> ObjectStateConflict (0x0C),
        // while SET attr 4 -> AttributeNotSettable (0x0E) and SET attr 99 -> AttributeNotSupported (0x14).
        let set_asm = |attr: u16, data: &'static [u8]| Request {
            service: SET,
            path: ObjectPath {
                class: 4,
                instance: 7,
                attribute: Some(attr),
            },
            data,
        };
        assert_eq!(
            dev.dispatch(set_asm(3, &[0, 0]), &mut []),
            Err(CipError::ObjectStateConflict)
        );
        assert_eq!(
            dev.dispatch(set_asm(4, &[2, 0]), &mut []),
            Err(CipError::AttributeNotSettable)
        );
        assert_eq!(
            dev.dispatch(set_asm(99, &[0]), &mut []),
            Err(CipError::AttributeNotSupported)
        );
        // Active read-only Input Assembly 2 SET attr 3 returns AttributeNotSettable (0x0E), not 0x0C.
        assert_eq!(
            dev.dispatch(
                Request {
                    service: SET,
                    path: ObjectPath {
                        class: 4,
                        instance: 2,
                        attribute: Some(3),
                    },
                    data: &[0, 0],
                },
                &mut [],
            ),
            Err(CipError::AttributeNotSettable)
        );
    }

    #[cfg(feature = "group2-only")]
    #[test]
    fn switch_config_pgm_mode_tx_confirm_and_hw_oob_fault() {
        #[derive(Default)]
        struct MapStore {
            mac: Option<u8>,
            baud: Option<u8>,
            boi: Option<u8>,
            clears: u32,
        }
        impl NonvolatileStore for MapStore {
            fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
                let val = match (key.class, key.instance, key.attribute) {
                    (3, 1, Some(1)) => self.mac,
                    (3, 1, Some(2)) => self.baud,
                    (3, 1, Some(3)) => self.boi,
                    _ => None,
                };
                Ok(val.map(|v| {
                    out[0] = v;
                    1
                }))
            }
            fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
                match (key.class, key.instance, key.attribute) {
                    (3, 1, Some(1)) => self.mac = Some(data[0]),
                    (3, 1, Some(2)) => self.baud = Some(data[0]),
                    (3, 1, Some(3)) => self.boi = Some(data[0]),
                    _ => return Err(CipError::AttributeNotSupported),
                }
                Ok(())
            }
            fn clear_all(&mut self) -> Result<(), CipError> {
                self.mac = None;
                self.baud = None;
                self.boi = None;
                self.clears += 1;
                Ok(())
            }
        }

        // 1. Hardware switch >= 64 (MAC) or >= 3 (Baud) enters Software (PGM) mode cleanly
        //    instead of CommunicationFault (Vol. 3 Ed. 1.16 §5-4.2.1/.2).
        let mut pgm_mac_dev: Device<_> = Device::new(
            DeviceConfig::new(MacId::new(63).unwrap(), test_identity())
                .with_mode(DeviceMode::Group2Only)
                .with_switches(SwitchConfig::hardware(64, 0)),
            StaticDictionary::new(),
        );
        assert_eq!(pgm_mac_dev.state(), NetworkState::Checking);
        assert_eq!(pgm_mac_dev.mac().get(), 63);
        assert!(pgm_mac_dev.pending_tx().is_some());
        let mut out = [0u8; 4];
        assert_eq!(pgm_mac_dev.dispatch(get_req(3, 1, 8), &mut out), Ok(1));
        assert_eq!(out[0], 64);

        let mut pgm_baud_dev: Device<_> = Device::new(
            DeviceConfig::new(MacId::new(2).unwrap(), test_identity())
                .with_baud_rate(BaudRate::Baud250k)
                .with_mode(DeviceMode::Group2Only)
                .with_switches(SwitchConfig::hardware(2, 3)),
            StaticDictionary::new(),
        );
        assert_eq!(pgm_baud_dev.state(), NetworkState::Checking);
        assert_eq!(pgm_baud_dev.baud_rate(), BaudRate::Baud250k);
        assert!(pgm_baud_dev.pending_tx().is_some());
        assert_eq!(pgm_baud_dev.dispatch(get_req(3, 1, 9), &mut out), Ok(1));
        assert_eq!(out[0], 3);

        // 2. Software (PGM) mode: Attrs 8/9 report raw PGM switch values, SET MAC waits for TX confirm,
        //    SET Baud updates pending_baud_rate and GET 0x03/1/2 immediately, applies to baud_rate on Reset.
        let cfg = DeviceConfig::new(MacId::new(63).unwrap(), test_identity())
            .with_mode(DeviceMode::Group2Only)
            .with_switches(SwitchConfig::software(99, 3));
        let mut dev: Device<_, MapStore, 64, 16> = Device::new(cfg, StaticDictionary::new());
        dev.bind_storage(MapStore::default()).unwrap();

        assert_eq!(dev.dispatch(get_req(3, 1, 8), &mut out), Ok(1));
        assert_eq!(out[0], 99);
        assert_eq!(dev.dispatch(get_req(3, 1, 9), &mut out), Ok(1));
        assert_eq!(out[0], 3);

        // Bring online on default PGM MAC 63 and allocate Group 2 Explicit from MAC 1.
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(1_000);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(2_000);
        assert_eq!(dev.state(), NetworkState::Online);
        dev.on_frame(&CanFrame::new(0x400 | (63 << 3) | 6, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);

        // Invalid MAC > 63 rejected with 0x09.
        dev.on_frame(&CanFrame::new(0x400 | (63 << 3) | 4, &[1, 0x10, 3, 1, 1, 64]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[1, 0x94, 0x09, 0xff]);
        dev.tx_result(TxOutcome::Sent);

        // Valid PGM SET 0x03/1/1 = 12 sends 0x90 on old MAC 63 BEFORE adopting MAC 12 and DupMAC Checking.
        dev.on_frame(&CanFrame::new(0x400 | (63 << 3) | 4, &[1, 0x10, 3, 1, 1, 12]).unwrap())
            .unwrap();
        let reply = dev.pending_tx().unwrap();
        assert_eq!(reply.id(), 0x400 | (63 << 3) | 3);
        assert_eq!(reply.data(), &[1, 0x90]);
        assert_eq!(dev.mac().get(), 63);
        assert_eq!(dev.state(), NetworkState::Online);
        dev.tx_result(TxOutcome::Sent);
        assert_eq!(dev.mac().get(), 12);
        assert_eq!(dev.state(), NetworkState::Checking);
        assert_eq!(dev.pending_tx().unwrap().id(), 0x407 | (12 << 3));

        // Bring online at MAC 12, allocate, set Baud=500k (2), verify immediate GET and deferred bus baud.
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(3_000);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(4_000);
        assert_eq!(dev.state(), NetworkState::Online);
        dev.on_frame(&CanFrame::new(0x400 | (12 << 3) | 6, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);
        dev.on_frame(&CanFrame::new(0x400 | (12 << 3) | 4, &[1, 0x10, 3, 1, 2, 2]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[1, 0x90]);
        dev.tx_result(TxOutcome::Sent);
        assert_eq!(dev.baud_rate(), BaudRate::Baud125k);
        assert_eq!(dev.pending_baud_rate(), BaudRate::Baud500k);
        assert_eq!(dev.dispatch(get_req(3, 1, 2), &mut out), Ok(1));
        assert_eq!(out[0], 2);

        // Reset Type 0 applies pending baud rate and retains NV MAC 12.
        dev.reset_with(ResetKind::PowerCycle).unwrap();
        assert_eq!(dev.baud_rate(), BaudRate::Baud500k);
        assert_eq!(dev.mac().get(), 12);

        // Reset Type 1 clears NV and restores default MAC 63 and default baud 125k.
        dev.execute_wire_reset(ResetKind::RestoreDefaults);
        assert_eq!(dev.mac().get(), 63);
        assert_eq!(dev.baud_rate(), BaudRate::Baud125k);
        assert_eq!(dev.store.as_ref().unwrap().clears, 1);

        // Even when a PGM-baud device boots with a non-125k fallback baud (e.g. 500k),
        // Reset Type 1 must still restore 125k per Vol. 3 §5-4.2.2.
        let cfg_500k = DeviceConfig::group2_only(MacId::new(2).unwrap(), test_identity())
            .with_baud_rate(BaudRate::Baud500k)
            .with_switches(SwitchConfig::new(
                MacSwitchMode::Hardware(2),
                BaudSwitchMode::Software { switch_value: 3 },
            ));
        let mut dev_500k: Device<_, NoStorage, 64, 16> =
            Device::new(cfg_500k, StaticDictionary::new());
        assert_eq!(dev_500k.baud_rate(), BaudRate::Baud500k);
        dev_500k.execute_wire_reset(ResetKind::RestoreDefaults);
        assert_eq!(dev_500k.baud_rate(), BaudRate::Baud125k);
        assert_eq!(dev_500k.pending_baud_rate(), BaudRate::Baud125k);
    }

    #[test]
    fn runtime_hardware_switch_change_latches_attrs_6_to_9_and_clears_minor_recoverable_on_dial_back()
     {
        // Vol. 3 Ed. 1.16 §5-4.2.1/.2, Vol. 1 Ed. 3.37 §5A-2.3.1.5:
        // Live mismatch sets Bit 8 (0x0100 MINOR_RECOVERABLE_FAULT), never Bit 9 (0x0200),
        // keeps reserved bits (0xF00A) zero, and clears immediately when dialed back or to PGM.
        let mut dev: Device<_> = Device::new(
            test_config(DeviceMode::Local).with_switches(SwitchConfig::hardware(5, 1)),
            StaticDictionary::new(),
        );
        let mut out = [0u8; 4];
        assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
        assert_eq!(out[0], 0);
        assert_eq!(dev.identity_word() & 0x0100, 0);
        assert_eq!(dev.identity_word() & 0xF00A, 0);

        dev.update_hardware_switches(11, 2);
        assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
        assert_eq!(out[0], 1);
        assert_eq!(dev.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
        assert_eq!(out[0], 1);
        assert_eq!(dev.dispatch(get_req(3, 1, 8), &mut out), Ok(1));
        assert_eq!(out[0], 11);
        assert_eq!(dev.dispatch(get_req(3, 1, 9), &mut out), Ok(1));
        assert_eq!(out[0], 2);
        let status = dev.identity_word();
        assert_eq!(status & 0x0100, 0x0100);
        assert_eq!(status & 0x0200, 0);
        assert_eq!(status & 0xF00A, 0);
        let ind = dev.indicator_status();
        assert!(ind.mac_switch_mismatch);
        assert!(ind.baud_switch_mismatch);
        assert!(ind.mod_minor_recoverable);

        // Dialing back to active boot values clears Bit 8 and live mismatches immediately,
        // while Attr 6 and Attr 7 stay latched until Reset.
        dev.update_hardware_switches(5, 1);
        assert_eq!(dev.identity_word() & 0x0100, 0);
        let ind = dev.indicator_status();
        assert!(!ind.mac_switch_mismatch);
        assert!(!ind.baud_switch_mismatch);
        assert!(!ind.mod_minor_recoverable);
        assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
        assert_eq!(out[0], 1);
        assert_eq!(dev.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
        assert_eq!(out[0], 1);

        // Move again and verify Reset applies the new HW values and clears Attr 6/7.
        dev.update_hardware_switches(11, 2);
        assert_eq!(dev.identity_word() & 0x0100, 0x0100);
        dev.reset();
        assert_eq!(dev.mac().get(), 11);
        assert_eq!(dev.baud_rate(), BaudRate::Baud500k);
        assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
        assert_eq!(out[0], 0);
        assert_eq!(dev.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
        assert_eq!(out[0], 0);
        assert_eq!(dev.identity_word() & 0x0100, 0);
        assert!(!dev.indicator_status().mod_minor_recoverable);
    }

    #[cfg(feature = "group2-only")]
    #[test]
    fn runtime_baud_pgm_noop_nv_sync_and_ct71_hw_to_pgm_handoff() {
        #[derive(Default)]
        struct CountingStore {
            mac: Option<u8>,
            baud: Option<u8>,
            boi: Option<u8>,
            mac_saves: usize,
            baud_saves: usize,
            clears: usize,
        }
        impl NonvolatileStore for &mut CountingStore {
            fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
                let v = match key {
                    DEVICENET_MAC => self.mac,
                    DEVICENET_BAUD => self.baud,
                    BUS_OFF_INTERRUPT => self.boi,
                    _ => None,
                };
                Ok(v.map(|b| {
                    out[0] = b;
                    1
                }))
            }
            fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
                match key {
                    DEVICENET_MAC => {
                        self.mac = Some(data[0]);
                        self.mac_saves += 1;
                    }
                    DEVICENET_BAUD => {
                        self.baud = Some(data[0]);
                        self.baud_saves += 1;
                    }
                    BUS_OFF_INTERRUPT => self.boi = Some(data[0]),
                    _ => {}
                }
                Ok(())
            }
            fn clear_all(&mut self) -> Result<(), CipError> {
                self.mac = None;
                self.baud = None;
                self.boi = None;
                self.clears += 1;
                Ok(())
            }
        }

        // Vol. 3 Ed. 1.16 §5-4.2.1/.2 & DNetCT 7.1:
        // Booting with HW MAC=42, Baud=500k (2) syncs NV only when changed, leaves Attr 6/7 = 0.
        let mut store = CountingStore {
            mac: Some(5),
            baud: Some(0),
            boi: Some(1),
            ..Default::default()
        };
        let hw_cfg = DeviceConfig::group2_only(MacId::new(63).unwrap(), test_identity())
            .with_switches(SwitchConfig::hardware(42, 2));
        let mut out = [0u8; 4];
        {
            let mut dev: Device<_, &mut CountingStore, 64, 16> =
                Device::new(hw_cfg, StaticDictionary::new());
            dev.bind_storage(&mut store).unwrap();
            assert_eq!(dev.mac().get(), 42);
            assert_eq!(dev.baud_rate(), BaudRate::Baud500k);
            assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
            assert_eq!(out[0], 0);
            assert_eq!(dev.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
            assert_eq!(out[0], 0);
            assert_eq!(dev.dispatch(get_req(3, 1, 8), &mut out), Ok(1));
            assert_eq!(out[0], 42);
            assert_eq!(dev.dispatch(get_req(3, 1, 9), &mut out), Ok(1));
            assert_eq!(out[0], 2);

            // Bring online.
            dev.tx_result(TxOutcome::Sent);
            dev.on_time(1_000);
            dev.tx_result(TxOutcome::Sent);
            dev.on_time(2_000);
            assert_eq!(dev.state(), NetworkState::Online);

            // Runtime turn Baud -> PGM (3..=9): no fault, no baud_changed, no baud_switch_mismatch,
            // Attr 9 updates live, active mode stays Hardware until Reset, BOI=1 bus-off still recovers!
            for pgm_baud in 3u8..=9 {
                dev.update_hardware_switches(42, pgm_baud);
                assert_eq!(dev.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
                assert_eq!(out[0], 0, "PGM baud {pgm_baud} must not set Attr 7");
                assert_eq!(dev.dispatch(get_req(3, 1, 9), &mut out), Ok(1));
                assert_eq!(out[0], pgm_baud);
                assert_eq!(dev.identity_word() & 0x0100, 0);
                let ind = dev.indicator_status();
                assert!(!ind.baud_switch_mismatch);
                assert!(!ind.mod_minor_recoverable);
            }
            // Set 0x03/1/2 still returns 0x0E (AttributeNotSettable) until Reset.
            let set_baud_req = Request {
                service: SET,
                path: ObjectPath {
                    class: 3,
                    instance: 1,
                    attribute: Some(2),
                },
                data: &[1],
            };
            assert_eq!(
                dev.dispatch(set_baud_req, &mut out),
                Err(CipError::AttributeNotSettable)
            );
            // BOI=1 Bus-Off while Baud switch is at PGM must recover into Checking (not CommunicationFault!).
            dev.bus_off();
            assert_eq!(dev.state(), NetworkState::Checking);
            dev.tx_result(TxOutcome::Sent);
            dev.on_time(3_000);
            dev.tx_result(TxOutcome::Sent);
            dev.on_time(4_000);
            assert_eq!(dev.state(), NetworkState::Online);

            // Runtime HW Baud 2 -> 1 raises mismatch, then -> 3 (PGM) clears mismatch immediately.
            dev.update_hardware_switches(42, 1);
            assert!(dev.indicator_status().baud_switch_mismatch);
            assert_eq!(dev.identity_word() & 0x0100, 0x0100);
            dev.update_hardware_switches(42, 3);
            assert!(!dev.indicator_status().baud_switch_mismatch);
            assert_eq!(dev.identity_word() & 0x0100, 0);

            // Runtime turn MAC -> 99 (PGM) & Reset(0) switches cleanly to Software mode inheriting NV (42, 500k).
            dev.update_hardware_switches(99, 3);
            assert!(!dev.indicator_status().mac_switch_mismatch);
            assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
            assert_eq!(out[0], 1);
            dev.reset_with(ResetKind::PowerCycle).unwrap();
            assert_eq!(dev.state(), NetworkState::Checking);
            assert_eq!(dev.mac().get(), 42);
            assert_eq!(dev.baud_rate(), BaudRate::Baud500k);
            assert_eq!(dev.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
            assert_eq!(out[0], 0);
            assert_eq!(dev.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
            assert_eq!(out[0], 0);
            // Now in Software mode, Set 0x03/1/2 succeeds and persists to NV.
            assert_eq!(dev.dispatch(set_baud_req, &mut out), Ok(0));
            assert_eq!(dev.pending_baud_rate(), BaudRate::Baud250k);

            // Reset(1) in Software mode clears NV and restores default_mac (63) + 125k (0).
            dev.reset_with(ResetKind::RestoreDefaults).unwrap();
            assert_eq!(dev.mac().get(), 63);
            assert_eq!(dev.baud_rate(), BaudRate::Baud125k);
        }

        // Verify NV write skipping on matching reboot + HW Reset(1) re-syncing HW switches to NV.
        assert_eq!(store.mac_saves, 1, "only changed boot HW MAC wrote NV");
        assert_eq!(store.baud_saves, 2, "boot HW baud + SET baud wrote NV");
        store.mac = Some(42);
        store.baud = Some(2);
        let saves_before = (store.mac_saves, store.baud_saves);
        {
            let mut dev2: Device<_, &mut CountingStore, 64, 16> =
                Device::new(hw_cfg, StaticDictionary::new());
            dev2.bind_storage(&mut store).unwrap();
        }
        assert_eq!(
            (store.mac_saves, store.baud_saves),
            saves_before,
            "unchanged HW MAC/Baud must skip redundant EEPROM writes"
        );

        // Reboot in PGM (99, 3) with NV={42, 2} comes online at MAC 42, Baud 500k, Attr 6/7 == 0 (CT 7.1).
        let pgm_cfg = DeviceConfig::group2_only(MacId::new(63).unwrap(), test_identity())
            .with_switches(SwitchConfig::hardware(99, 3));
        {
            let mut dev3: Device<_, &mut CountingStore, 64, 16> =
                Device::new(pgm_cfg, StaticDictionary::new());
            dev3.bind_storage(&mut store).unwrap();
            assert_eq!(dev3.mac().get(), 42);
            assert_eq!(dev3.baud_rate(), BaudRate::Baud500k);
            assert_eq!(dev3.dispatch(get_req(3, 1, 6), &mut out), Ok(1));
            assert_eq!(out[0], 0);
            assert_eq!(dev3.dispatch(get_req(3, 1, 7), &mut out), Ok(1));
            assert_eq!(out[0], 0);
            // Dial HW MAC 20 in Software mode -> mismatch; Reset(1) in HW mode keeps HW 20 and syncs NV!
            dev3.update_hardware_switches(20, 1);
            assert!(dev3.indicator_status().mac_switch_mismatch);
            assert!(dev3.indicator_status().baud_switch_mismatch);
            dev3.reset_with(ResetKind::RestoreDefaults).unwrap();
            assert_eq!(dev3.mac().get(), 20);
            assert_eq!(dev3.baud_rate(), BaudRate::Baud250k);
        }
        assert_eq!(store.mac, Some(20));
        assert_eq!(store.baud, Some(1));
    }

    #[cfg(all(feature = "group2-only", feature = "poll"))]
    #[test]
    fn indicator_status_matches_ct72_tests_1_to_6_and_fault_isolation() {
        // Vol. 3 Ed. 1.16 Ch. 9 & DNetCT.exe 7.2 Tests 1-6 + MS/NS fault isolation.
        struct FaultyPollApp {
            app_status: u16,
            input: [u8; 2],
            output: [u8; 2],
        }
        impl ObjectDictionary for FaultyPollApp {
            fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
                match (
                    req.service,
                    req.path.class,
                    req.path.instance,
                    req.path.attribute,
                ) {
                    (GET, class_id::ASSEMBLY, 1, Some(attr::assembly::DATA)) => {
                        out[..2].copy_from_slice(&self.input);
                        Ok(2)
                    }
                    (SET, class_id::ASSEMBLY, 2, Some(attr::assembly::DATA))
                        if req.data.len() == 2 =>
                    {
                        self.output.copy_from_slice(req.data);
                        Ok(0)
                    }
                    _ => Err(CipError::PathDestinationUnknown),
                }
            }
            fn identity_status(&self) -> u16 {
                self.app_status
            }
        }
        impl PollAssemblyMap for FaultyPollApp {
            fn poll_config(&self, input: u16, output: u16) -> Result<PollConfig, CipError> {
                Ok(PollConfig {
                    input_instance: input,
                    output_instance: output,
                    input_size: 2,
                    output_size: 2,
                })
            }
        }

        let bring_online = |dev: &mut Device<FaultyPollApp, NoStorage, 64, 16>, t: &mut u64| {
            dev.tx_result(TxOutcome::Sent);
            *t += 1_000;
            dev.on_time(*t);
            dev.tx_result(TxOutcome::Sent);
            *t += 1_000;
            dev.on_time(*t);
            assert_eq!(dev.state(), NetworkState::Online);
        };
        let alloc_em_and_poll = |dev: &mut Device<FaultyPollApp, NoStorage, 64, 16>,
                                 em_wta: u8,
                                 poll_epr_ms: u16| {
            // Allocate Group 2 Explicit + Poll (choice = 0x03) from Master MAC 1.
            dev.on_frame(&CanFrame::new(0x400 | (5 << 3) | 6, &[1, 0x4b, 3, 1, 3, 1]).unwrap())
                .unwrap();
            dev.tx_result(TxOutcome::Sent);
            // Set EM (0x05/1) WTA = em_wta.
            dev.on_frame(
                &CanFrame::new(0x400 | (5 << 3) | 4, &[1, 0x10, 5, 1, 12, em_wta]).unwrap(),
            )
            .unwrap();
            dev.tx_result(TxOutcome::Sent);
            // Set Poll (0x05/2) EPR = poll_epr_ms (transitions Poll Configuring -> Established).
            let epr = poll_epr_ms.to_le_bytes();
            dev.on_frame(
                &CanFrame::new(0x400 | (5 << 3) | 4, &[1, 0x10, 5, 2, 9, epr[0], epr[1]]).unwrap(),
            )
            .unwrap();
            dev.tx_result(TxOutcome::Sent);
            // Exchange one Poll command/response so Poll switches from 10 s pre-consumption to 4*EPR.
            dev.on_frame(&CanFrame::new(0x400 | (5 << 3) | 5, &[0x12, 0x34]).unwrap())
                .unwrap();
            dev.tx_result(TxOutcome::Sent);
        };

        let mut dev: Device<FaultyPollApp, NoStorage, 64, 16> = Device::new(
            DeviceConfig::group2_only(MacId::new(5).unwrap(), test_identity()),
            FaultyPollApp {
                app_status: 0,
                input: [1, 2],
                output: [0, 0],
            },
        );
        dev.select_poll(1, 2).unwrap();

        // T1 (Checking -> Online Not Connected)
        let mut t = 0u64;
        let st = dev.indicator_status();
        assert_eq!(st.net_state, NetworkState::Checking);
        assert!(!st.has_established_conn && !st.has_io_timed_out);
        bring_online(&mut dev, &mut t);
        let st = dev.indicator_status();
        assert_eq!(st.net_state, NetworkState::Online);
        assert!(!st.has_established_conn && !st.has_io_timed_out);

        // T2 (EM + Poll Established -> Solid Green)
        alloc_em_and_poll(&mut dev, connection::WTA_DEFERRED_DELETE, 500);
        let st = dev.indicator_status();
        assert!(st.has_established_conn && !st.has_io_timed_out);

        // T3b: Poll times out (4*500ms = 2000ms -> TimedOut) while EM has WTA=3 Deferred Delete;
        // also verify Major Fault (Abort 0x0400) NEVER masks has_io_timed_out!
        t += 2_000;
        dev.on_time(t);
        dev.dictionary_mut().app_status = identity_status::MAJOR_RECOVERABLE_FAULT;
        let st = dev.indicator_status();
        assert!(st.has_io_timed_out, "Poll TimedOut must be reported");
        assert!(st.mod_major_recoverable);
        assert!(!st.mod_unrecoverable);
        dev.dictionary_mut().app_status = 0;

        // Now EM expires (10_000ms pre-consumption): even with WTA=3, Poll is TimedOut (not Established),
        // so M/S is released and has_io_timed_out clears to false!
        t += 8_000;
        dev.on_time(t);
        let st = dev.indicator_status();
        assert!(!st.has_io_timed_out);
        assert!(!st.has_established_conn);

        // T4: EM + Poll -> Poll times out -> Release EM -> releases M/S, has_io_timed_out == false.
        alloc_em_and_poll(&mut dev, connection::WTA_AUTO_DELETE, 500);
        t += 2_000;
        dev.on_time(t);
        assert!(dev.indicator_status().has_io_timed_out);
        dev.on_frame(&CanFrame::new(0x400 | (5 << 3) | 6, &[1, 0x4c, 3, 1, 1]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);
        let st = dev.indicator_status();
        assert!(!st.has_io_timed_out && !st.has_established_conn);

        // T5: EM + Poll -> Close/Release Poll (stays Established via EM) -> EM times out -> Not Connected.
        alloc_em_and_poll(&mut dev, connection::WTA_AUTO_DELETE, 500);
        dev.on_frame(&CanFrame::new(0x400 | (5 << 3) | 6, &[1, 0x4c, 3, 1, 2]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);
        let st = dev.indicator_status();
        assert!(st.has_established_conn && !st.has_io_timed_out);
        t += 10_000;
        dev.on_time(t);
        let st = dev.indicator_status();
        assert!(!st.has_established_conn && !st.has_io_timed_out);

        // T6: EM (WTA=3) + Poll -> EM goes Deferred while Poll Established -> Close Poll -> Not Connected.
        alloc_em_and_poll(&mut dev, connection::WTA_DEFERRED_DELETE, 3_000);
        t += 10_000;
        dev.on_time(t);
        let st = dev.indicator_status();
        assert!(
            st.has_established_conn && !st.has_io_timed_out,
            "Deferred EM + Established Poll must stay Solid Green"
        );
        dev.on_frame(&CanFrame::new(0x400 | (5 << 3) | 6, &[1, 0x4c, 3, 1, 2]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);
        let st = dev.indicator_status();
        assert!(!st.has_established_conn && !st.has_io_timed_out);

        // Network-only CommunicationFault (Bus-Off with BOI=0) MUST NOT set mod_major_recoverable!
        dev.bus_off();
        let st = dev.indicator_status();
        assert_eq!(st.net_state, NetworkState::CommunicationFault);
        assert!(!st.has_established_conn && !st.has_io_timed_out);
        assert!(!st.mod_major_recoverable);
        assert!(!st.mod_minor_recoverable);
        assert!(!st.mod_unrecoverable);
        // CriticalFault (0x0800) maps strictly to mod_unrecoverable.
        dev.dictionary_mut().app_status = identity_status::MAJOR_UNRECOVERABLE_FAULT;
        let st = dev.indicator_status();
        assert!(st.mod_unrecoverable);
        assert!(!st.mod_major_recoverable);
    }

    #[cfg(feature = "group2-only")]
    #[test]
    fn fragmented_gt7f_after_2byte_frag0_suppresses_frag1_ack_and_keeps_valid_high_payload() {
        struct FragApp {
            last_set: [u8; 4],
        }
        impl ObjectDictionary for FragApp {
            fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
                match (
                    req.service,
                    req.path.class,
                    req.path.instance,
                    req.path.attribute,
                ) {
                    (SET, 0x64, 1, Some(3)) if req.data.len() == 4 => {
                        self.last_set.copy_from_slice(req.data);
                        Ok(0)
                    }
                    (GET, 0x64, 1, Some(3)) => {
                        out[..4].copy_from_slice(&self.last_set);
                        Ok(4)
                    }
                    _ => Err(CipError::PathDestinationUnknown),
                }
            }
        }

        let mut dev = Device::<FragApp, NoStorage, 64, 16>::new(
            test_config(DeviceMode::Group2Only),
            FragApp { last_set: [0; 4] },
        );
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(1_000);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(2_000);
        assert_eq!(dev.state(), NetworkState::Online);

        // Allocate Group 2 Explicit from MAC 1 (self.mac == 5 -> request 0x42C, alloc 0x42E).
        dev.on_frame(&CanFrame::new(0x42e, &[1, 0x4b, 3, 1, 1, 1]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);

        // 2-byte frag 0 ([0x81, 0x00]) -> ACK 0 sent (service byte unknown yet).
        dev.on_frame(&CanFrame::new(0x42c, &[0x81, 0x00]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x81, 0xc0, 0]);
        dev.tx_result(TxOutcome::Sent);

        // Frag 1 carries service 0x80 (> 0x7F): suppress ACK 1, reset engine, emit 0 frames.
        dev.on_frame(&CanFrame::new(0x42c, &[0x81, 0x41, 0x80, 0x01, 0x01]).unwrap())
            .unwrap();
        assert!(dev.pending_tx().is_none());
        dev.on_frame(&CanFrame::new(0x42c, &[0x81, 0x82, 0x01]).unwrap())
            .unwrap();
        assert!(dev.pending_tx().is_none());

        // Subsequent valid fragmented SET (0x10) with >= 0x80 payload bytes in frag 1 succeeds.
        dev.on_frame(&CanFrame::new(0x42c, &[0x81, 0x00, 0x10, 0x64, 1, 3, 0xa0, 0xa1]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x81, 0xc0, 0]);
        dev.tx_result(TxOutcome::Sent);
        dev.on_frame(&CanFrame::new(0x42c, &[0x81, 0x81, 0xa2, 0xa3]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_tx().unwrap().data(), &[0x81, 0xc1, 0]);
        dev.tx_result(TxOutcome::Sent);
        assert_eq!(dev.pending_tx().unwrap().data(), &[1, 0x90]);
        dev.tx_result(TxOutcome::Sent);
        assert_eq!(dev.dictionary().last_set, [0xa0, 0xa1, 0xa2, 0xa3]);
    }

    #[test]
    fn write_object_list_clamps_huge_class_ids_count_and_dedups_sorted() {
        struct HugeClassList;
        impl ObjectDictionary for HugeClassList {
            fn class_ids(&self, out: &mut [u16]) -> usize {
                out.fill(0x01);
                if out.len() >= 3 {
                    out[0] = 0x30;
                    out[1] = 0x04;
                    out[2] = 0x02;
                }
                usize::MAX
            }
            fn dispatch(&mut self, _req: Request<'_>, _out: &mut [u8]) -> Result<usize, CipError> {
                Err(CipError::ObjectDoesNotExist)
            }
        }

        let mut dev: Device<_> = Device::new(test_config(DeviceMode::Local), HugeClassList);
        let mut out = [0u8; 32];
        let len = dev.dispatch(get_req(2, 1, 1), &mut out).unwrap();
        let count = usize::from(u16::from_le_bytes([out[0], out[1]]));
        assert_eq!(len, 2 + count * 2);
        let expected = [0x01u16, 0x02, 0x03, 0x04, 0x05, 0x30];
        assert_eq!(count, expected.len());
        for (idx, &cls) in expected.iter().enumerate() {
            assert_eq!(
                u16::from_le_bytes([out[2 + idx * 2], out[3 + idx * 2]]),
                cls
            );
        }
    }

    #[cfg(all(feature = "group2-only", feature = "poll", feature = "cos"))]
    #[test]
    fn set_poll_connection_path_rejected_when_instance2_owned_by_event_companion() {
        struct PathApp;
        impl ObjectDictionary for PathApp {
            fn supports_io_path_config(&self) -> bool {
                true
            }
            fn resolve_io_assembly_size(
                &self,
                instance: u16,
                _direction: IoDirection,
            ) -> Result<usize, CipError> {
                if matches!(instance, 2 | 7 | 8) {
                    Ok(2)
                } else {
                    Err(CipError::InvalidAttributeValue)
                }
            }
            fn dispatch(&mut self, _req: Request<'_>, _out: &mut [u8]) -> Result<usize, CipError> {
                Err(CipError::ObjectDoesNotExist)
            }
        }

        let mut dev =
            Device::<PathApp, NoStorage, 64, 16>::new(test_config(DeviceMode::Group2Only), PathApp);
        let initial_poll = PollConfig {
            input_instance: 2,
            output_instance: 7,
            input_size: 2,
            output_size: 2,
        };
        dev.configure_poll(initial_poll).unwrap();
        dev.configure_predefined(PredefinedConnection::ChangeOfState, initial_poll)
            .unwrap();
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(1_000);
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(2_000);
        assert_eq!(dev.state(), NetworkState::Online);

        // Allocate Explicit + COS (0x11): Instance 2 is created as EventCompanion in Configuring.
        dev.on_frame(&CanFrame::new(0x42e, &[1, 0x4b, 3, 1, 0x11, 1]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);

        let epath_inst8 = [0x20, 0x04, 0x24, 0x08, 0x30, 0x03];
        for attr in [ATTR_PRODUCED_CONNECTION_PATH, ATTR_CONSUMED_CONNECTION_PATH] {
            let req = Request {
                service: SET,
                path: ObjectPath {
                    class: class_id::CONNECTION,
                    instance: CONNECTION_INSTANCE_POLL,
                    attribute: Some(attr),
                },
                data: &epath_inst8,
            };
            assert_eq!(
                dev.dispatch(req, &mut []),
                Err(CipError::AttributeNotSettable)
            );
        }

        // Release COS and allocate Poll (0x02): original poll_config (2 / 7) must be intact.
        dev.on_frame(&CanFrame::new(0x42c, &[1, 0x4c, 3, 1, 0x10]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);
        dev.on_frame(&CanFrame::new(0x42c, &[1, 0x4b, 3, 1, 0x02, 1]).unwrap())
            .unwrap();
        dev.tx_result(TxOutcome::Sent);
        let mut out = [0u8; 8];
        assert_eq!(dev.dispatch(get_req(5, 2, 14), &mut out), Ok(6));
        assert_eq!(&out[..6], &[0x20, 0x04, 0x24, 0x02, 0x30, 0x03]);
        assert_eq!(dev.dispatch(get_req(5, 2, 16), &mut out), Ok(6));
        assert_eq!(&out[..6], &[0x20, 0x04, 0x24, 0x07, 0x30, 0x03]);
    }

    #[test]
    fn reset_with_restore_defaults_clears_nv_and_boi_and_propagates_error() {
        struct ToggleStore {
            boi: Option<u8>,
            clears: u32,
            fail_clear: bool,
        }
        impl NonvolatileStore for ToggleStore {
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
                if self.fail_clear {
                    return Err(CipError::StoreOperationFailure);
                }
                self.boi = None;
                self.clears += 1;
                Ok(())
            }
        }

        let mut dev: Device<_, ToggleStore> =
            Device::new(test_config(DeviceMode::Local), StaticDictionary::new());
        dev.bind_storage(ToggleStore {
            boi: Some(1),
            clears: 0,
            fail_clear: true,
        })
        .unwrap();

        let mut out = [0u8; 4];
        assert_eq!(dev.dispatch(get_req(3, 1, 3), &mut out), Ok(1));
        assert_eq!(out[0], 1);

        // Failing clear_all() propagates error and leaves BOI intact.
        assert_eq!(
            dev.reset_with(ResetKind::RestoreDefaults),
            Err(CipError::StoreOperationFailure)
        );
        assert_eq!(dev.dispatch(get_req(3, 1, 3), &mut out), Ok(1));
        assert_eq!(out[0], 1);

        // Succeeding clear_all() clears NV and resets BOI to 0.
        dev.store.as_mut().unwrap().fail_clear = false;
        assert_eq!(dev.reset_with(ResetKind::RestoreDefaults), Ok(()));
        assert_eq!(dev.store.as_ref().unwrap().clears, 1);
        assert_eq!(dev.dispatch(get_req(3, 1, 3), &mut out), Ok(1));
        assert_eq!(out[0], 0);
    }
}
