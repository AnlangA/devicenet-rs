//! Single-source `#![no_std]` `DeviceNet` EDS (Vol. 3 Ch. 7) and CT31.5-DN `.stc` baseline generator.
//!
//! The [`DeviceDescriptor`] uses the same class codes, revisions and profile
//! capability rules as [`devicenet_core`] and [`cip_semiconductor_objects`].
//! Configure its transport options, vendor objects and capabilities to match
//! the target firmware. CT-specific test options remain part of the STC template.
//!
//! # References
//!
//! - CIP Vol. 1 Ed. 3.37 / Ed. 3.40 §5A-2, §5A-5, §5A-35..§5A-39, §6-29 (MFC `0x1A`), §6-39 (EMFC `0x27`),
//!   and Ch. 7 (`[Params]`, `[Assembly]`, Common Object Class sections).
//! - `DeviceNet` Vol. 3 Ed. 1.16 §3-5..§3-15, §5-4, and Ch. 7 (`[File]`, `[Device]`,
//!   `[Device Classification]`, `[IO_Info]`, `[DeviceNet Class]`).
//! - ODVA CT31.5-DN (`DNetCT.exe` SHA-256 `292B98AB72CA007395309CE4D00B8CA9F337C9B9FFE4188F53943614E734C8E8`,
//!   `dpo.dat` rev. `1.23`, `DeviceNet_PCTS.pdf` PUB00167 Rev. CT-31.5, `CIP_PCTS.pdf` PUB00166R28).
//!
//! # `no_std` and `alloc`
//!
//! The primary streaming APIs [`write_eds`] and [`write_stc_baseline`] accept any
//! [`core::fmt::Write`] sink with zero heap allocation and `#![forbid(unsafe_code)]`.
//! Enabling the default `alloc` feature additionally provides `generate_eds` and
//! `generate_stc_baseline` returning `alloc::string::String`.
//! Use `default-features = false` for a target without an allocator.
//! Both output formats run the same validation before touching their writer.
//! A sink error can leave a partial document, so publish output only on success.
//!
//! # Examples
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use cip_semiconductor_objects::DeviceCapabilities;
//! use devicenet_core::{BaudRate, Identity, MacId};
//! use devicenet_eds::{DeviceDescriptor, write_eds, write_stc_baseline};
//!
//! let identity = Identity {
//!     vendor_id: 1813,
//!     device_type: 0x27,
//!     product_code: 115,
//!     major_revision: 1,
//!     minor_revision: 1,
//!     serial_number: 0x0102_0304,
//! };
//! let desc = DeviceDescriptor::emfc(
//!     identity,
//!     "DP-6000-D",
//!     "Blue Dynamics",
//!     DeviceCapabilities::emfc().with_real(),
//! )
//! .with_default_mac(MacId::try_from(2)?)
//! .with_default_baud_rate(BaudRate::Baud500k)
//! .with_gas_calibration_slots(5);
//!
//! let mut eds = String::new();
//! let mut stc = String::new();
//! write_eds(&desc, &mut eds)?;
//! write_stc_baseline(&desc, &mut stc)?;
//! assert!(eds.contains("ProdType = 39;"));
//! assert!(stc.contains("DevProfile |39|Enhanced Mass Flow Controller|"));
//! # Ok(())
//! # }
//! ```

#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(feature = "alloc")]
use alloc::string::String;
use core::error::Error as CoreError;
use core::fmt;
use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign};

use cip_semiconductor_objects::protocol::{
    assembly as semi_assembly,
    attr::{actuator, controller, sensor},
    class_id, sensor_instance,
};
use cip_semiconductor_objects::{
    AssemblyLayout, DEFAULT_POLL_MAPPING, DataType, DeviceCapabilities, GasCalibrationEntry,
    ProfileKind, VendorAssemblySpec, visit_profile_classes,
};
use devicenet_core::classes;
use devicenet_core::protocol::{AllocationChoice, identity_status};
use devicenet_core::{BaudRate, Identity, InstanceStats, IoDirection, MacId};

mod eds;
mod stc;

/// CIP Device Type code for Mass Flow Controller (`0x1A` = `26`, CIP Vol. 1 §6-29).
pub const DEVICE_TYPE_MFC: u16 = ProfileKind::Mfc.device_type();

/// CIP Device Type code for Enhanced Mass Flow Controller (`0x27` = `39`, CIP Vol. 1 §6-39).
pub const DEVICE_TYPE_EMFC: u16 = ProfileKind::Emfc.device_type();

/// Minimum explicit message buffer capacity (`7` bytes, matching `Device` `EXP_CAP >= 7`).
pub const MIN_EXPLICIT_CAPACITY: u16 = 7;

/// Maximum product name byte length (`32` bytes, CIP Vol. 1 §5A-2.3.7).
pub const MAX_PRODUCT_NAME_LEN: usize = identity_status::MAX_PRODUCT_NAME_LEN;

// Keep the original EDS API while sharing the Vol. 1 Table 4-10.4 ranges with the server.
pub use devicenet_core::classes::{
    VENDOR_CLASS_EXT_MAX, VENDOR_CLASS_EXT_MIN, VENDOR_CLASS_MAX, VENDOR_CLASS_MIN,
    is_valid_vendor_class,
};

/// Parameter Object name length limit in bytes (CIP Vol. 1 Table 5A-14.7).
/// Longer EDS names are legal (CIP Vol. 1 §7-3.6.6.1.5).
pub const MAX_PARAM_NAME_LEN: usize = 16;

/// Error returned while validating a [`DeviceDescriptor`] or emitting EDS/STC output.
#[must_use]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Error {
    /// Underlying [`core::fmt::Write`] sink failed.
    Fmt,
    /// A required text metadata field was empty.
    EmptyField {
        /// Name of the invalid field.
        field: &'static str,
    },
    /// A text metadata field exceeded its CIP or EDS byte length limit.
    TextTooLong {
        /// Name of the invalid field.
        field: &'static str,
        /// Actual byte length.
        len: usize,
        /// Maximum permitted byte length.
        max: usize,
    },
    /// A text field contained a character rejected by CT31.5 `.stc` or ODVA `.eds` syntax
    /// (such as `'|'`, `'"'`, `'\\'`, `')'` in `product_name`, EDS delimiters in unquoted fields,
    /// or non-printable ASCII control characters).
    ForbiddenCharacter {
        /// Name of the invalid field.
        field: &'static str,
        /// First forbidden character encountered.
        ch: char,
    },
    /// A metadata field did not match the required CIP/EDS syntax or value range.
    InvalidFormat {
        /// Name of the invalid field.
        field: &'static str,
        /// Expected format description (e.g. `"MM-DD-YYYY"` or `"HH:MM:SS"`).
        expected: &'static str,
    },
    /// [`Identity::device_type`] does not match the selected [`ProfileKind`].
    DeviceTypeMismatch {
        /// Profile selected in [`DeviceDescriptor`].
        profile: ProfileKind,
        /// Actual [`Identity::device_type`] supplied.
        actual: u16,
        /// Expected CIP Device Type (`0x1A` for MFC, `0x27` for EMFC).
        expected: u16,
    },
    /// [`Identity::major_revision`] is outside CIP Vol. 1 Table 5A-2.4 (`1..=127`).
    InvalidMajorRevision(u8),
    /// The selected controller lacks required classes or Assembly formats.
    MissingProfileCapabilities {
        /// The controller profile advertised by the descriptor.
        profile: ProfileKind,
        /// Capabilities required by that profile but absent from the configuration.
        missing: DeviceCapabilities,
    },
    /// The factory MAC ID must be 63 (`DeviceNet` Vol. 3 §5-4.2.1).
    InvalidOutOfBoxMac(MacId),
    /// No supported CAN baud rates were enabled.
    NoSupportedBaudRates,
    /// The configured default baud rate is not enabled in [`SupportedBaudRates`].
    UnsupportedDefaultBaudRate(BaudRate),
    /// Configured explicit buffer capacity is below [`MIN_EXPLICIT_CAPACITY`] (`7`).
    InvalidExplicitCapacity(u16),
    /// Configured I/O buffer capacity is zero.
    InvalidIoCapacity(u8),
    /// Two [`VendorAssemblySpec`] entries declared the same CIP Assembly instance ID.
    DuplicateVendorAssembly(u16),
    /// An enabled standard or vendor Assembly exceeds the configured `io_capacity`.
    AssemblyExceedsIoCapacity {
        /// Assembly (`0x04`) instance ID.
        instance: u16,
        /// Canonical or declared assembly byte length.
        byte_len: u8,
        /// Configured maximum I/O payload capacity.
        io_capacity: u8,
    },
    /// Configured default Poll input or output assembly is not enabled by this descriptor.
    UnsupportedDefaultPollAssembly {
        /// Assembly direction (`Produced` input or `Consumed` output).
        direction: IoDirection,
        /// Requested Assembly (`0x04`) instance ID.
        instance: u16,
    },
    /// Configured default Poll input and output assemblies mix `INT` and `REAL` formats.
    MixedDefaultPollDataTypes {
        /// Default Poll input Assembly instance ID.
        input: u16,
        /// Default Poll output Assembly instance ID.
        output: u16,
    },
    /// Missing Explicit Messaging or I/O, or `ACK_SUPPRESS` used without COS/Cyclic.
    InvalidIoConnections(AllocationChoice),
    /// `gas_calibration_slots` is inconsistent with the `GAS_CALIBRATION` capability
    /// (zero when enabled, or non-zero when disabled).
    InvalidGasCalibrationSlots(u16),
    /// A gas table row has instance zero or specifies a sensor outside this profile.
    InvalidGasCalibration {
        /// S-Gas Calibration instance ID.
        instance: u16,
        /// Associated S-Analog Sensor ID (zero means no valid sensor).
        sensor: u16,
    },
    /// The same S-Gas Calibration instance ID occurred more than once.
    DuplicateGasCalibration(u16),
    /// A vendor-specific CIP Class ID was outside `0x64..=0xC7` and `0x300..=0x4FF`
    /// (CIP Vol. 1 Table 4-10.4).
    InvalidVendorClass(u16),
    /// Two vendor-specific CIP Class IDs had the same value.
    DuplicateVendorClass(u16),
    /// A [`VendorParam`] has an invalid path, access mode, type, size, or default value.
    InvalidVendorParam {
        /// Name of the invalid vendor parameter.
        name: &'static str,
    },
}

impl From<fmt::Error> for Error {
    fn from(_: fmt::Error) -> Self {
        Self::Fmt
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Fmt => f.write_str("formatting sink error while writing EDS/STC output"),
            Self::EmptyField { field } => write!(f, "metadata field `{field}` must not be empty"),
            Self::TextTooLong { field, len, max } => {
                write!(f, "`{field}` length {len} exceeds {max}")
            }
            Self::ForbiddenCharacter { field, ch } => {
                write!(f, "`{field}` contains forbidden {ch:?}")
            }
            Self::InvalidFormat { field, expected } => {
                write!(f, "`{field}` must match `{expected}`")
            }
            Self::DeviceTypeMismatch {
                profile,
                actual,
                expected,
            } => write!(
                f,
                "identity device_type 0x{actual:04X} does not match {profile:?} (expected 0x{expected:04X})"
            ),
            Self::InvalidMajorRevision(rev) => {
                write!(f, "major revision {rev} outside CIP range 1..=127")
            }
            Self::MissingProfileCapabilities { profile, missing } => write!(
                f,
                "{profile:?} requires additional capabilities 0x{:02X}",
                missing.bits()
            ),
            Self::InvalidOutOfBoxMac(mac) => {
                write!(f, "factory MAC ID must be 63, got {mac}")
            }
            Self::NoSupportedBaudRates => {
                f.write_str("at least one DeviceNet baud rate must be supported")
            }
            Self::UnsupportedDefaultBaudRate(rate) => {
                write!(
                    f,
                    "default baud rate {rate} is not enabled in supported baud rates"
                )
            }
            Self::InvalidExplicitCapacity(cap) => {
                write!(
                    f,
                    "explicit capacity {cap} is below minimum {MIN_EXPLICIT_CAPACITY}"
                )
            }
            Self::InvalidIoCapacity(cap) => {
                write!(f, "I/O capacity {cap} must be at least 1 byte")
            }
            Self::DuplicateVendorAssembly(inst) => {
                write!(f, "duplicate vendor Assembly instance {inst}")
            }
            Self::AssemblyExceedsIoCapacity {
                instance,
                byte_len,
                io_capacity,
            } => write!(
                f,
                "Assembly {instance} requires {byte_len} bytes, exceeding io_capacity {io_capacity}"
            ),
            Self::UnsupportedDefaultPollAssembly {
                direction,
                instance,
            } => write!(
                f,
                "default Poll {direction:?} Assembly {instance} is not enabled by this profile"
            ),
            Self::MixedDefaultPollDataTypes { input, output } => write!(
                f,
                "default Poll input Assembly {input} and output Assembly {output} mix INT and REAL"
            ),
            Self::InvalidIoConnections(choice) => write!(
                f,
                "invalid predefined I/O connection mask 0x{:02X}",
                choice.bits()
            ),
            Self::InvalidGasCalibrationSlots(count) => write!(
                f,
                "invalid S-Gas Calibration slot count {count} for GAS_CALIBRATION capability"
            ),
            Self::InvalidGasCalibration { instance, sensor } => write!(
                f,
                "invalid gas calibration instance {instance} or associated sensor {sensor}"
            ),
            Self::DuplicateGasCalibration(instance) => {
                write!(f, "duplicate S-Gas Calibration instance {instance}")
            }
            Self::InvalidVendorClass(class_id) => write!(
                f,
                "vendor CIP class 0x{class_id:04X} outside 0x{VENDOR_CLASS_MIN:02X}..=0x{VENDOR_CLASS_MAX:02X} or 0x{VENDOR_CLASS_EXT_MIN:03X}..=0x{VENDOR_CLASS_EXT_MAX:03X}"
            ),
            Self::DuplicateVendorClass(class_id) => {
                write!(f, "duplicate vendor CIP class 0x{class_id:04X}")
            }
            Self::InvalidVendorParam { name } => {
                write!(f, "invalid vendor parameter field `{name}`")
            }
        }
    }
}

impl CoreError for Error {}

/// Supported `DeviceNet` CAN bit-rate bitmask (`DeviceNet` Vol. 3 §5-4.2.2, Ch. 7).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SupportedBaudRates(u8);

impl SupportedBaudRates {
    /// No baud rates enabled (`0x00`).
    pub const EMPTY: Self = Self(0x00);
    /// 125 kbps supported (`0x01`).
    pub const BAUD_125K: Self = Self(1 << 0);
    /// 250 kbps supported (`0x02`).
    pub const BAUD_250K: Self = Self(1 << 1);
    /// 500 kbps supported (`0x04`).
    pub const BAUD_500K: Self = Self(1 << 2);
    /// All three standard `DeviceNet` bit rates supported (`125k | 250k | 500k`).
    pub const ALL: Self = Self(Self::BAUD_125K.0 | Self::BAUD_250K.0 | Self::BAUD_500K.0);

    /// Returns a bitmask containing only `rate`.
    #[must_use]
    pub const fn from_baud(rate: BaudRate) -> Self {
        match rate {
            BaudRate::Baud125k => Self::BAUD_125K,
            BaudRate::Baud250k => Self::BAUD_250K,
            BaudRate::Baud500k => Self::BAUD_500K,
        }
    }

    /// Returns the raw 3-bit mask.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns `true` when no baud rates are set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` when `rate` is supported.
    #[must_use]
    pub const fn supports(self, rate: BaudRate) -> bool {
        self.contains(Self::from_baud(rate))
    }

    /// Returns `true` when every bit in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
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

    /// Returns `self` with all bits in `other` cleared.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl Default for SupportedBaudRates {
    fn default() -> Self {
        Self::ALL
    }
}

impl From<SupportedBaudRates> for u8 {
    fn from(rates: SupportedBaudRates) -> Self {
        rates.bits()
    }
}

impl BitOr for SupportedBaudRates {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for SupportedBaudRates {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for SupportedBaudRates {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        self.intersection(rhs)
    }
}

impl BitAndAssign for SupportedBaudRates {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl fmt::LowerHex for SupportedBaudRates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, f)
    }
}

impl fmt::UpperHex for SupportedBaudRates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::UpperHex::fmt(&self.0, f)
    }
}

impl fmt::Binary for SupportedBaudRates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Binary::fmt(&self.0, f)
    }
}

/// How a `DeviceNet` MAC ID or baud rate can be configured (`DeviceNet` Vol. 3 §5-4.2).
///
/// Drives both CT31.5 `.stc` `MAC Set` / `CRate Set` / `[<03>]` Attributes `6..=9` and EDS
/// `[DeviceNet Class]` / `[Params]` read-only vs. read-write descriptors.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum SettingMechanism {
    /// Configurable exclusively via explicit messaging / non-volatile memory (no physical switches).
    SoftwareOnly,
    /// Fixed by physical rotary/DIP switches only (not writable over the network).
    HardwareSwitchOnly,
    /// Physical hardware switches with a software/PGM position (switches can differ from online
    /// values, requiring `0x03` Attributes `6..=9` per CT31.5 `CDNObjTest` `0x05042d..0x0504ae`).
    #[default]
    HardwareSwitchAndSoftware,
}

impl SettingMechanism {
    /// Returns `true` when physical hardware switches are fitted.
    #[must_use]
    pub const fn has_hardware_switch(self) -> bool {
        matches!(
            self,
            Self::HardwareSwitchOnly | Self::HardwareSwitchAndSoftware
        )
    }

    /// Returns `true` when the setting can be written over `DeviceNet` explicit messaging.
    #[must_use]
    pub const fn is_software_settable(self) -> bool {
        matches!(self, Self::SoftwareOnly | Self::HardwareSwitchAndSoftware)
    }
}

/// `DeviceNet` messaging personality declared in the CT31.5 `.stc` `Net Behavi` block.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum TransportMode {
    /// Group 2 Only Server using the Predefined Master/Slave Connection Set (Vol. 3 §3-5).
    #[default]
    Group2Only,
    /// UCMM-capable Group 2 Server supporting dynamic Group 3 Explicit and Predefined connections.
    Ucmm,
}

/// Access mode of `DeviceNet` (`0x03/1/3`) Bus-Off Interrupt (`BOI`, Vol. 3 §5-4.2.3).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum BoiAccess {
    /// Non-volatile store bound; `BOI` attribute supports `Get` and `Set`.
    #[default]
    ReadWrite,
    /// No writable non-volatile store bound; `BOI` attribute is read-only (`0x0E` on `Set`).
    ReadOnly,
}

impl BoiAccess {
    /// Returns `true` when `BOI` (`0x03/1/3`) can be modified over explicit messaging.
    #[must_use]
    pub const fn is_writable(self) -> bool {
        matches!(self, Self::ReadWrite)
    }
}

/// Deterministic `[File]` section metadata for ODVA Electronic Data Sheets (Vol. 1 §7-3.6.2).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FileMetadata<'a> {
    /// Human-readable EDS file description (`DescText`).
    pub desc_text: &'a str,
    /// Creation date in ODVA `MM-DD-YYYY` format (`CreateDate`).
    pub create_date: &'a str,
    /// Creation time in ODVA `HH:MM:SS` format (`CreateTime`).
    pub create_time: &'a str,
    /// Modification date in ODVA `MM-DD-YYYY` format (`ModDate`).
    pub mod_date: &'a str,
    /// Modification time in ODVA `HH:MM:SS` format (`ModTime`).
    pub mod_time: &'a str,
    /// EDS file major revision (`Revision = <eds_major>.<eds_minor>`).
    pub eds_major: u8,
    /// EDS file minor revision (`Revision = <eds_major>.<eds_minor>`).
    pub eds_minor: u8,
    /// Optional URL of the master EDS. CIP Vol. 1 §7-3.5.3.3 limits the
    /// `EDS_URL` scheme to `http`, `ftp` or `file`.
    pub home_url: Option<&'a str>,
}

impl Default for FileMetadata<'static> {
    fn default() -> Self {
        Self {
            desc_text: "DeviceNet Flow Controller EDS",
            create_date: "01-01-2026",
            create_time: "00:00:00",
            mod_date: "01-01-2026",
            mod_time: "00:00:00",
            eds_major: 1,
            eds_minor: 0,
            home_url: None,
        }
    }
}

/// Access mode of an EDS `[Params]` entry (CIP Vol. 1 Ed. 3.37 §7-3.6.6).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ParamAccess {
    /// Parameter is read-only (`Descriptor = 0x0010`).
    #[default]
    ReadOnly,
    /// Parameter is read-write (`Descriptor = 0x0000`).
    ReadWrite,
}

impl ParamAccess {
    /// Returns `true` when the parameter can be modified over explicit messaging.
    #[must_use]
    pub const fn is_writable(self) -> bool {
        matches!(self, Self::ReadWrite)
    }
}

/// Whether Message Router (`0x02/1`) implements `Multiple_Service_Packet` (`0x0A`, CIP Vol. 1 §A-4.10).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum MultipleServiceSupport {
    /// Device implements `Multiple_Service_Packet` (`0x0A`).
    #[default]
    Supported,
    /// `Multiple_Service_Packet` (`0x0A`) is omitted from the build.
    Unsupported,
}

impl MultipleServiceSupport {
    /// Returns `true` when `Multiple_Service_Packet` (`0x0A`) is supported.
    #[must_use]
    pub const fn is_supported(self) -> bool {
        matches!(self, Self::Supported)
    }
}

/// Descriptor for an application-defined vendor parameter emitted in EDS `[Params]`
/// (CIP Vol. 1 Ed. 3.37 §7-3.6.6).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct VendorParam<'a> {
    /// Nonempty parameter name. Tools may truncate names longer than [`MAX_PARAM_NAME_LEN`].
    pub name: &'a str,
    /// Optional human-readable help string (printable ASCII, no `'|'` or `'"'`).
    pub help: &'a str,
    /// Target CIP object `(class, instance, attribute)` encoded as an EDS packed EPATH.
    pub path: (u16, u16, u16),
    /// CIP elementary data type code (e.g. `0xC1` `BOOL`, `0xC6` `USINT`, `0xC7` `UINT`, `0xCA` `REAL`).
    pub cip_data_type: u8,
    /// Encoded parameter byte length (`1..=255`).
    pub byte_len: u8,
    /// Read-only (`0x0010`) vs. read-write (`0x0000`) EDS parameter descriptor.
    pub access: ParamAccess,
    /// Default value formatted as an EDS decimal literal (e.g. `"0"`, `"100"`, `"1.0"`).
    pub default_decimal: &'a str,
}

/// Resolved descriptor of a single enabled CIP Assembly (`0x04`) instance.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct AssemblyDescriptor {
    /// CIP Assembly (`0x04`) instance ID (`1..=25` standard or `100..=199` vendor).
    pub instance: u16,
    /// Wire direction (`Produced` = device input, `Consumed` = device output).
    pub direction: IoDirection,
    /// Exact payload length in bytes derived from [`cip_semiconductor_objects`].
    pub byte_len: u8,
    /// Canonical standard layout, or `None` for vendor-specific assemblies (`100..=199`).
    pub standard: Option<AssemblyLayout>,
}

// The compact form is a flow-only table with sequential IDs. An explicit
// table is authoritative, including disabled rows (Valid_Sensor_Instance = 0).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum GasCalibrations<'a> {
    Flow(u16),
    Entries(&'a [GasCalibrationEntry]),
}

impl GasCalibrations<'_> {
    fn validate(self, sensors: u16) -> Result<(), Error> {
        let Self::Entries(entries) = self else {
            return Ok(());
        };
        // The common case is a sorted table in flash. Validate it in linear
        // time, falling back to a prefix scan only for unsorted input.
        let sorted = entries.is_sorted_by_key(|entry| entry.instance);
        let mut previous = None;
        for (index, entry) in entries.iter().enumerate() {
            if entry.instance == 0 || entry.valid_sensor_instance > sensors {
                return Err(Error::InvalidGasCalibration {
                    instance: entry.instance,
                    sensor: entry.valid_sensor_instance,
                });
            }
            if previous == Some(entry.instance)
                || (!sorted
                    && entries
                        .iter()
                        .take(index)
                        .any(|row| row.instance == entry.instance))
            {
                return Err(Error::DuplicateGasCalibration(entry.instance));
            }
            previous = Some(entry.instance);
        }
        Ok(())
    }

    fn ids(self, sensor: Option<u16>) -> impl Iterator<Item = u16> {
        let (flow, explicit): (u16, &[_]) = match self {
            Self::Flow(count) if sensor.is_none_or(|id| id == sensor_instance::MASSFLOW) => {
                (count, &[])
            }
            Self::Flow(_) => (0, &[]),
            Self::Entries(entries) => (0, entries),
        };
        (1..=flow).chain(
            ordered_unique(explicit, |entry| entry.instance)
                .filter(move |entry| sensor.is_none_or(|id| id == entry.valid_sensor_instance))
                .map(|entry| entry.instance),
        )
    }
}

/// Device profile metadata used to emit both `.eds` and CT31.5 `.stc` baselines.
///
/// Use [`DeviceCapabilities::mfc`] or [`DeviceCapabilities::emfc`] for the standard
/// controller class sets. Both controllers require the actuator and the INT and
/// REAL assemblies. EMFC also requires at least one S-Gas Calibration instance
/// (CIP Vol. 1 Ed. 3.37 Tables 6-29.1, 6-29.6, 6-39.1 and 6-39.6).
/// [`Self::validate`] checks the declared capabilities. It cannot verify
/// the firmware or its process data callbacks.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DeviceDescriptor<'a> {
    profile: ProfileKind,
    capabilities: DeviceCapabilities,
    identity: Identity,
    product_name: &'a str,
    vendor_name: &'a str,
    catalog: Option<&'a str>,
    stc_name: Option<&'a str>,
    file: FileMetadata<'a>,
    default_mac: MacId,
    out_of_box_mac: MacId,
    default_baud_rate: BaudRate,
    supported_baud_rates: SupportedBaudRates,
    mac_setting: SettingMechanism,
    baud_setting: SettingMechanism,
    transport: TransportMode,
    io_connections: AllocationChoice,
    explicit_capacity: u16,
    io_capacity: u8,
    default_poll_input: Option<u16>,
    default_poll_output: Option<u16>,
    vendor_assemblies: &'a [VendorAssemblySpec],
    vendor_classes: &'a [u16],
    vendor_params: &'a [VendorParam<'a>],
    gas_calibrations: GasCalibrations<'a>,
    reset_wait_ms: u32,
    boi_access: BoiAccess,
    multiple_service_packet: MultipleServiceSupport,
}

impl<'a> DeviceDescriptor<'a> {
    /// Creates a descriptor for an MFC (`0x1A`) or EMFC (`0x27`) profile.
    ///
    /// The initial configuration uses a Group 2 Only device, Explicit and Poll
    /// connections, input assembly 2, output assembly 7, 125 kbit/s and a
    /// 64-byte explicit buffer. `Multiple_Service_Packet` is advertised by
    /// default. Use [`Self::with_multiple_service_packet`] to match the firmware.
    ///
    /// The descriptor borrows its names and extension tables. Construction and
    /// the `with_*` methods are const and defer validation to [`Self::validate`]
    /// or the writer. No hardware access is performed.
    #[must_use]
    pub const fn new(
        profile: ProfileKind,
        identity: Identity,
        product_name: &'a str,
        vendor_name: &'a str,
        capabilities: DeviceCapabilities,
    ) -> Self {
        let Some(default_mac) = MacId::new(2) else {
            unreachable!()
        };
        let default_poll_in = match DEFAULT_POLL_MAPPING.produced {
            Some(ep) => Some(ep.instance()),
            None => None,
        };
        let default_poll_out = match DEFAULT_POLL_MAPPING.consumed {
            Some(ep) => Some(ep.instance()),
            None => None,
        };
        let gas_slots = if capabilities.supports_gas_calibration() {
            1
        } else {
            0
        };
        let desc_text = match profile {
            ProfileKind::Mfc => "DeviceNet Mass Flow Controller EDS",
            ProfileKind::Emfc => "DeviceNet Enhanced Mass Flow Controller EDS",
        };
        Self {
            profile,
            capabilities,
            identity,
            product_name,
            vendor_name,
            catalog: None,
            stc_name: None,
            file: FileMetadata {
                desc_text,
                create_date: "01-01-2026",
                create_time: "00:00:00",
                mod_date: "01-01-2026",
                mod_time: "00:00:00",
                eds_major: 1,
                eds_minor: 0,
                home_url: None,
            },
            default_mac,
            out_of_box_mac: MacId::OUT_OF_BOX,
            default_baud_rate: BaudRate::Baud125k,
            supported_baud_rates: SupportedBaudRates::ALL,
            mac_setting: SettingMechanism::HardwareSwitchAndSoftware,
            baud_setting: SettingMechanism::HardwareSwitchAndSoftware,
            transport: TransportMode::Group2Only,
            io_connections: AllocationChoice::EXPLICIT.union(AllocationChoice::POLL),
            explicit_capacity: 64,
            io_capacity: 32,
            default_poll_input: default_poll_in,
            default_poll_output: default_poll_out,
            vendor_assemblies: &[],
            vendor_classes: &[],
            vendor_params: &[],
            gas_calibrations: GasCalibrations::Flow(gas_slots),
            reset_wait_ms: 15_000,
            boi_access: BoiAccess::ReadWrite,
            multiple_service_packet: MultipleServiceSupport::Supported,
        }
    }

    /// Creates a descriptor for an MFC (CIP Device Type `0x1A` / `26`, Vol. 1 §6-29).
    #[must_use]
    pub const fn mfc(
        identity: Identity,
        product_name: &'a str,
        vendor_name: &'a str,
        capabilities: DeviceCapabilities,
    ) -> Self {
        Self::new(
            ProfileKind::Mfc,
            identity,
            product_name,
            vendor_name,
            capabilities,
        )
    }

    /// Creates a descriptor for an EMFC (CIP Device Type `0x27` / `39`, Vol. 1 §6-39).
    #[must_use]
    pub const fn emfc(
        identity: Identity,
        product_name: &'a str,
        vendor_name: &'a str,
        capabilities: DeviceCapabilities,
    ) -> Self {
        Self::new(
            ProfileKind::Emfc,
            identity,
            product_name,
            vendor_name,
            capabilities,
        )
    }

    /// Sets the optional EDS `[Device]` `Catalog` string.
    #[must_use]
    pub const fn with_catalog(mut self, catalog: &'a str) -> Self {
        self.catalog = Some(catalog);
        self
    }

    /// Overrides the `.stc` configuration name written in the `StcRev Data` header.
    #[must_use]
    pub const fn with_stc_name(mut self, stc_name: &'a str) -> Self {
        self.stc_name = Some(stc_name);
        self
    }

    /// Overrides the `[File]` section metadata for EDS generation.
    #[must_use]
    pub const fn with_file_metadata(mut self, file: FileMetadata<'a>) -> Self {
        self.file = file;
        self
    }

    /// Sets the test/active MAC ID written in STC `DevData` (defaults to `2`, avoiding `63`).
    #[must_use]
    pub const fn with_default_mac(mut self, mac: MacId) -> Self {
        self.default_mac = mac;
        self
    }

    /// Supplies the reported factory MAC ID for STC `MAC Set` and EDS `Param1`.
    /// Validation requires 63 per Vol. 3 §5-4.2.1. Use [`Self::with_default_mac`]
    /// for the address of the device under test.
    #[must_use]
    pub const fn with_out_of_box_mac(mut self, mac: MacId) -> Self {
        self.out_of_box_mac = mac;
        self
    }

    /// Sets the active CAN bit rate for the STC test session. The factory
    /// rate in EDS remains 125 kbit/s per Vol. 3 §5-4.2.2.
    #[must_use]
    pub const fn with_default_baud_rate(mut self, baud: BaudRate) -> Self {
        self.default_baud_rate = baud;
        self
    }

    /// Sets the supported CAN bit rates bitmask.
    #[must_use]
    pub const fn with_supported_baud_rates(mut self, rates: SupportedBaudRates) -> Self {
        self.supported_baud_rates = rates;
        self
    }

    /// Sets the MAC ID hardware/software configuration mechanism.
    #[must_use]
    pub const fn with_mac_setting(mut self, setting: SettingMechanism) -> Self {
        self.mac_setting = setting;
        self
    }

    /// Sets the baud rate hardware/software configuration mechanism.
    #[must_use]
    pub const fn with_baud_setting(mut self, setting: SettingMechanism) -> Self {
        self.baud_setting = setting;
        self
    }

    /// Sets the `DeviceNet` transport personality (`Group2Only` or `Ucmm`).
    #[must_use]
    pub const fn with_transport(mut self, transport: TransportMode) -> Self {
        self.transport = transport;
        self
    }

    /// Sets the supported predefined connection bitmask ([`AllocationChoice`]).
    ///
    /// Both supported transport modes require the predefined Explicit Messaging
    /// connection and at least one I/O mode. COS or cyclic support includes both acknowledged and unacknowledged
    /// allocation (Vol. 3 §3-5.2). The optional [`AllocationChoice::ACK_SUPPRESS`]
    /// allocation modifier has no effect on EDS compatibility masks or `Object_list`.
    #[must_use]
    pub const fn with_io_connections(mut self, connections: AllocationChoice) -> Self {
        self.io_connections = if connections.intersects(AllocationChoice::EVENT_MASK) {
            connections.union(AllocationChoice::ACK_SUPPRESS)
        } else {
            connections
        };
        self
    }

    /// Sets the explicit message buffer capacity (`EXP_CAP`, minimum `7`, default `64`).
    #[must_use]
    pub const fn with_explicit_capacity(mut self, capacity: u16) -> Self {
        self.explicit_capacity = capacity;
        self
    }

    /// Sets the maximum I/O assembly payload capacity (`IO_CAP`, `1..=255`, default `32`).
    #[must_use]
    pub const fn with_io_capacity(mut self, capacity: u8) -> Self {
        self.io_capacity = capacity;
        self
    }

    /// Selects the default `(input, output)` Assembly IDs for EDS and STC.
    /// An absent direction has no default data. Bit-Strobe falls back to
    /// the first compatible Assembly if the selected image exceeds its limit.
    /// This also selects the scalar EDS parameter widths. Regenerate the EDS
    /// after changing the mapping. See [`Self::parameter_data_type`].
    #[must_use]
    pub const fn with_default_poll(mut self, input: Option<u16>, output: Option<u16>) -> Self {
        self.default_poll_input = input;
        self.default_poll_output = output;
        self
    }

    /// Attaches vendor-specific Assembly (`0x04`, `100..=199`) descriptors.
    ///
    /// Individual specs are checked by [`VendorAssemblySpec::try_new`].
    /// [`Self::validate`] rejects duplicate IDs across input and output directions
    /// and checks each payload against [`Self::io_capacity`].
    #[must_use]
    pub const fn with_vendor_assemblies(mut self, specs: &'a [VendorAssemblySpec]) -> Self {
        self.vendor_assemblies = specs;
        self
    }

    /// Declares vendor-specific CIP object Class IDs (`0x64..=0xC7` or `0x300..=0x4FF`, CIP Vol. 1 Table 4-10.4)
    /// exposed via Message Router (`0x02/1/1`) `Object_list` and EDS vendor class sections.
    ///
    /// The ID-only API assumes revision 1 with one static instance (ID 1) and no
    /// dynamic instances, per the EDS fields in Vol. 1 Ed. 3.37 §7-3.6.1.3.
    #[must_use]
    pub const fn with_vendor_classes(mut self, class_ids: &'a [u16]) -> Self {
        self.vendor_classes = class_ids;
        self
    }

    /// Attaches vendor-specific parameters appended to EDS `[Params]` (CIP Vol. 1 §7-3.6.6).
    /// Controller paths must respect Tables 6-29.13 and 6-39.14, including this
    /// implementation's read-only Process Variable on EMFC.
    ///
    /// Entries retain their slice order and follow the standard parameters.
    /// Each entry is assigned a nonzero `UDINT` identifier. The link path in
    /// [`VendorParam::path`] is independent of this EDS identifier.
    #[must_use]
    pub const fn with_vendor_params(mut self, params: &'a [VendorParam<'a>]) -> Self {
        self.vendor_params = params;
        self
    }

    /// Declares contiguous flow sensor calibration IDs `1..=slots`.
    ///
    /// Replaces any explicit table. Zero is valid only without gas calibration.
    #[must_use]
    pub const fn with_gas_calibration_slots(mut self, slots: u16) -> Self {
        self.gas_calibrations = GasCalibrations::Flow(slots);
        self
    }

    /// Shares the gas table used by
    /// [`SemiconductorDevice::visit_gas_calibrations`](cip_semiconductor_objects::SemiconductorDevice::visit_gas_calibrations).
    ///
    /// IDs can be sparse and in any order. A zero `valid_sensor_instance` leaves
    /// a gas instance available to the class but unavailable to every sensor
    /// (CIP Vol. 1 §§5A-36.3.11, 5A-39.3.2). The EDS lists each sensor's valid
    /// IDs plus zero to disable calibration. CT31.5 groups both upstream sensors
    /// in one subclass, so its shared selector lists only their common value 0.
    #[must_use]
    pub const fn with_gas_calibrations(mut self, entries: &'a [GasCalibrationEntry]) -> Self {
        self.gas_calibrations = GasCalibrations::Entries(entries);
        self
    }

    /// Sets the CT31.5 `.stc` reset recovery delay in milliseconds (default `15_000`).
    #[must_use]
    pub const fn with_reset_wait_ms(mut self, reset_wait_ms: u32) -> Self {
        self.reset_wait_ms = reset_wait_ms;
        self
    }

    /// Declares whether `DeviceNet` (`0x03/1/3`) Bus-Off Interrupt (`BOI`) is read-write or read-only.
    #[must_use]
    pub const fn with_boi_access(mut self, access: BoiAccess) -> Self {
        self.boi_access = access;
        self
    }

    /// Declares whether Message Router (`0x02/1`) implements `Multiple_Service_Packet` (`0x0A`).
    #[must_use]
    pub const fn with_multiple_service_packet(mut self, support: MultipleServiceSupport) -> Self {
        self.multiple_service_packet = support;
        self
    }

    /// Returns whether Message Router (`0x02/1`) declares `Multiple_Service_Packet` (`0x0A`).
    #[must_use]
    pub const fn multiple_service_packet(&self) -> MultipleServiceSupport {
        self.multiple_service_packet
    }

    /// Returns the configured [`ProfileKind`].
    #[must_use]
    pub const fn profile(&self) -> ProfileKind {
        self.profile
    }

    /// Returns the configured [`DeviceCapabilities`].
    #[must_use]
    pub const fn capabilities(&self) -> DeviceCapabilities {
        self.capabilities
    }

    /// Returns the configured [`Identity`].
    #[must_use]
    pub const fn identity(&self) -> Identity {
        self.identity
    }

    /// Returns the product name (`0x01/1/7`).
    #[must_use]
    pub const fn product_name(&self) -> &'a str {
        self.product_name
    }

    /// Returns the manufacturer / vendor name.
    #[must_use]
    pub const fn vendor_name(&self) -> &'a str {
        self.vendor_name
    }

    /// Returns the optional catalog string.
    #[must_use]
    pub const fn catalog(&self) -> Option<&'a str> {
        self.catalog
    }

    /// Returns the optional `.stc` configuration name override.
    #[must_use]
    pub const fn stc_name(&self) -> Option<&'a str> {
        self.stc_name
    }

    /// Returns the EDS `[File]` section metadata.
    #[must_use]
    pub const fn file_metadata(&self) -> FileMetadata<'a> {
        self.file
    }

    /// Returns the active/test MAC ID written in `.stc` `DevData`.
    #[must_use]
    pub const fn default_mac(&self) -> MacId {
        self.default_mac
    }

    /// Returns the factory out-of-box MAC ID written in `.stc` `MAC Set` and EDS `Param1`.
    #[must_use]
    pub const fn out_of_box_mac(&self) -> MacId {
        self.out_of_box_mac
    }

    /// Returns the active CAN bit rate used in STC `DevData`.
    #[must_use]
    pub const fn default_baud_rate(&self) -> BaudRate {
        self.default_baud_rate
    }

    /// Returns the supported CAN bit-rate bitmask.
    #[must_use]
    pub const fn supported_baud_rates(&self) -> SupportedBaudRates {
        self.supported_baud_rates
    }

    /// Returns the MAC ID hardware/software setting mechanism.
    #[must_use]
    pub const fn mac_setting(&self) -> SettingMechanism {
        self.mac_setting
    }

    /// Returns the CAN bit-rate hardware/software setting mechanism.
    #[must_use]
    pub const fn baud_setting(&self) -> SettingMechanism {
        self.baud_setting
    }

    /// Returns the `DeviceNet` transport personality (`Group2Only` or `Ucmm`).
    #[must_use]
    pub const fn transport(&self) -> TransportMode {
        self.transport
    }

    /// Returns the supported predefined connection bitmask.
    #[must_use]
    pub const fn io_connections(&self) -> AllocationChoice {
        self.io_connections
    }

    /// Returns the explicit buffer capacity (`EXP_CAP`).
    #[must_use]
    pub const fn explicit_capacity(&self) -> u16 {
        self.explicit_capacity
    }

    /// Returns the maximum I/O payload capacity (`IO_CAP`).
    #[must_use]
    pub const fn io_capacity(&self) -> u8 {
        self.io_capacity
    }

    /// Returns the default Poll input Assembly (`0x04`) instance ID, if configured.
    #[must_use]
    pub const fn default_poll_input(&self) -> Option<u16> {
        self.default_poll_input
    }

    /// Returns the default Poll output Assembly (`0x04`) instance ID, if configured.
    #[must_use]
    pub const fn default_poll_output(&self) -> Option<u16> {
        self.default_poll_output
    }

    /// Returns the numeric type of EDS measurement and setpoint parameters.
    ///
    /// A static EDS describes the selected default I/O mapping. Its first
    /// standard Assembly determines the numeric format (CIP Vol. 1 §§6-29.6,
    /// 6-39.8.1). Untyped vendor mappings alone use the factory `INT` format.
    /// A client switching formats at runtime must check the object's `Data_Type`
    /// attribute before interpreting scalar values. Each Assembly definition
    /// retains its own fixed member widths.
    #[must_use]
    pub fn parameter_data_type(&self) -> DataType {
        [IoDirection::Produced, IoDirection::Consumed]
            .into_iter()
            .find_map(|direction| eds::default_assembly(self, direction)?.standard)
            .map_or(DataType::Int, AssemblyLayout::data_type)
    }

    /// Returns the attached vendor-specific Assembly (`0x04`) descriptors.
    #[must_use]
    pub const fn vendor_assemblies(&self) -> &'a [VendorAssemblySpec] {
        self.vendor_assemblies
    }

    /// Returns the declared vendor-specific CIP Class IDs (`0x64..=0xC7` or `0x300..=0x4FF`).
    #[must_use]
    pub const fn vendor_classes(&self) -> &'a [u16] {
        self.vendor_classes
    }

    /// Returns the attached vendor-specific EDS `[Params]` descriptors.
    #[must_use]
    pub const fn vendor_params(&self) -> &'a [VendorParam<'a>] {
        self.vendor_params
    }

    /// Returns the configured S-Gas Calibration (`0x34`) instance count.
    /// The count saturates for an invalid table larger than the UINT ID space.
    /// Call [`Self::validate`] to detect invalid or duplicate IDs.
    #[must_use]
    pub const fn gas_calibration_slots(&self) -> u16 {
        match self.gas_calibrations {
            GasCalibrations::Flow(count) => count,
            // Validated tables have unique nonzero UINT instance IDs.
            GasCalibrations::Entries(entries) => {
                if entries.len() > u16::MAX as usize {
                    u16::MAX
                } else {
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "bounded by u16::MAX above"
                    )]
                    {
                        entries.len() as u16
                    }
                }
            }
        }
    }

    /// Returns the CT31.5 `.stc` reset recovery delay in milliseconds.
    #[must_use]
    pub const fn reset_wait_ms(&self) -> u32 {
        self.reset_wait_ms
    }

    /// Returns the `DeviceNet` (`0x03/1/3`) Bus-Off Interrupt (`BOI`) access mode.
    #[must_use]
    pub const fn boi_access(&self) -> BoiAccess {
        self.boi_access
    }

    /// Returns `true` when hardware switches can differ from online MAC/baud values, requiring
    /// `DeviceNet` (`0x03`) Attributes `6..=9` (CT31.5 `CDNObjTest` `0x05042d..0x0504ae`).
    #[must_use]
    pub const fn exposes_switch_attributes(&self) -> bool {
        self.mac_setting.has_hardware_switch() || self.baud_setting.has_hardware_switch()
    }

    /// Whether the device exposes the Acknowledge Handler (`0x2B`).
    ///
    /// `DeviceNet` Vol. 3 Ed. 1.16 §3-13, Figures 3-13.1 and 3-13.2. Suppression
    /// selects the behavior of an individual connection. The class remains
    /// available for acknowledged allocations.
    #[must_use]
    pub const fn uses_ack_handler(&self) -> bool {
        self.io_connections.intersects(AllocationChoice::EVENT_MASK)
    }

    /// Returns the supported class codes in ascending order for Message Router
    /// `Object_list` (CIP Vol. 1 Ed. 3.37 Table 5A-3.2), including vendor classes.
    ///
    /// This is an offline view of the configured capabilities. Call [`Self::validate`]
    /// first to check the vendor ranges and reject duplicate vendor IDs.
    /// The two standard registries overlap in order (Assembly precedes Connection).
    /// The supported standard objects all precede both vendor ranges.
    pub fn class_ids(&self) -> impl Iterator<Item = u16> + '_ {
        ordered_ids(|visit| self.visit_standard_classes(visit)).chain(self.ordered_vendor_classes())
    }

    fn ordered_vendor_classes(&self) -> impl Iterator<Item = u16> + '_ {
        ordered_unique(self.vendor_classes, core::convert::identity)
    }

    fn visit_standard_classes(&self, visit: &mut dyn FnMut(u16)) {
        classes::visit_device_classes(visit);
        if self.uses_ack_handler() {
            visit(classes::ACK_HANDLER.id);
        }
        visit_profile_classes(self.capabilities, visit);
    }

    fn has_standard_class(&self, class: u16) -> bool {
        let mut found = false;
        self.visit_standard_classes(&mut |id| found |= id == class);
        found
    }

    /// Iterates over supported assemblies in ascending instance order without
    /// allocating, modifying the vendor table or reading live process data.
    ///
    /// The standard layouts precede all vendor instances. Vendor descriptors
    /// sorted by ID are streamed in linear time. For an unsorted table,
    /// the iterator selects successive minima to trade time for constant space.
    /// Call [`Self::validate`] to reject duplicates before publishing a descriptor.
    ///
    /// # Examples
    ///
    /// ```
    /// use cip_semiconductor_objects::DeviceCapabilities;
    /// use devicenet_core::{Identity, IoDirection};
    /// use devicenet_eds::{DeviceDescriptor, DEVICE_TYPE_MFC};
    ///
    /// let identity = Identity {
    ///     vendor_id: 1, device_type: DEVICE_TYPE_MFC, product_code: 7,
    ///     major_revision: 1, minor_revision: 0, serial_number: 42,
    /// };
    /// let desc = DeviceDescriptor::mfc(identity, "Flow", "Vendor", DeviceCapabilities::mfc());
    /// let outputs = desc.assemblies().filter(|a| a.direction == IoDirection::Consumed);
    /// assert!(outputs.map(|a| a.instance).eq([7, 8, 19, 20]));
    /// ```
    pub fn assemblies(&self) -> impl Iterator<Item = AssemblyDescriptor> + '_ {
        let standard = AssemblyLayout::supported(self.capabilities, self.profile);
        let vendor = ordered_unique(self.vendor_assemblies, VendorAssemblySpec::instance);
        standard
            .map(AssemblyDescriptor::from)
            .chain(vendor.map(AssemblyDescriptor::from))
    }

    /// Visits each descriptor in [`Self::assemblies`] order.
    ///
    /// Use the iterator directly to stop early or propagate a fallible visitor's error.
    pub fn for_each_assembly(&self, visit: impl FnMut(AssemblyDescriptor)) {
        self.assemblies().for_each(visit);
    }

    /// Validates all cross-field CIP, `DeviceNet`, EDS, and CT31.5 `.stc` invariants.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] describing the first violated invariant (including forbidden `'|'` or
    /// `'"'` characters, mismatched `Identity::device_type`, out-of-range capacities, duplicate
    /// vendor assemblies, or invalid default Poll assembly pairs).
    ///
    /// # Examples
    ///
    /// ```
    /// use cip_semiconductor_objects::DeviceCapabilities;
    /// use devicenet_core::Identity;
    /// use devicenet_eds::{DeviceDescriptor, Error, DEVICE_TYPE_EMFC};
    ///
    /// let id = Identity {
    ///     vendor_id: 1, device_type: DEVICE_TYPE_EMFC, product_code: 7,
    ///     major_revision: 1, minor_revision: 0, serial_number: 42,
    /// };
    /// let desc = DeviceDescriptor::emfc(id, "Flow", "Vendor", DeviceCapabilities::emfc());
    /// assert_eq!(desc.validate(), Ok(()));
    /// let invalid = desc.with_vendor_classes(&[0x64, 0x64]);
    /// assert_eq!(invalid.validate(), Err(Error::DuplicateVendorClass(0x64)));
    /// ```
    pub fn validate(&self) -> Result<(), Error> {
        self.validate_identity_and_text()?;
        self.validate_network_and_capacities()?;
        self.validate_assemblies_and_poll()?;
        self.validate_vendor_extensions()
    }

    fn validate_identity_and_text(&self) -> Result<(), Error> {
        let expected_type = self.profile.device_type();
        if self.identity.device_type != expected_type {
            return Err(Error::DeviceTypeMismatch {
                profile: self.profile,
                actual: self.identity.device_type,
                expected: expected_type,
            });
        }
        if self.identity.major_revision == 0 || self.identity.major_revision > 127 {
            return Err(Error::InvalidMajorRevision(self.identity.major_revision));
        }
        let required = match self.profile {
            ProfileKind::Mfc => DeviceCapabilities::mfc(),
            ProfileKind::Emfc => DeviceCapabilities::mfc().with_gas_calibration(),
        };
        let missing = required.difference(self.capabilities);
        if !missing.is_empty() {
            return Err(Error::MissingProfileCapabilities {
                profile: self.profile,
                missing,
            });
        }

        validate_text(
            "product_name",
            self.product_name,
            Some(MAX_PRODUCT_NAME_LEN),
        )?;
        // CT31.5 STC [<01>] emits `IAL | ... | =(<product_name>)|`; ')' closes the value prematurely.
        if self.product_name.contains(')') {
            return Err(Error::ForbiddenCharacter {
                field: "product_name",
                ch: ')',
            });
        }
        validate_text("vendor_name", self.vendor_name, None)?;
        if let Some(cat) = self.catalog {
            validate_text("catalog", cat, None)?;
        }
        if let Some(name) = self.stc_name {
            validate_text("stc_name", name, None)?;
        }
        validate_text("file.desc_text", self.file.desc_text, None)?;
        validate_eds_date("file.create_date", self.file.create_date)?;
        validate_eds_time("file.create_time", self.file.create_time)?;
        validate_eds_date("file.mod_date", self.file.mod_date)?;
        validate_eds_time("file.mod_time", self.file.mod_time)?;
        if let Some(url) = self.file.home_url {
            validate_eds_url(url)?;
        }
        Ok(())
    }

    fn validate_network_and_capacities(&self) -> Result<(), Error> {
        if self.out_of_box_mac != MacId::OUT_OF_BOX {
            return Err(Error::InvalidOutOfBoxMac(self.out_of_box_mac));
        }
        if self.supported_baud_rates.is_empty() {
            return Err(Error::NoSupportedBaudRates);
        }
        // Vol. 3 §5-4.2.2. Both the active rate and the factory rate must work.
        for rate in [self.default_baud_rate, BaudRate::Baud125k] {
            if !self.supported_baud_rates.supports(rate) {
                return Err(Error::UnsupportedDefaultBaudRate(rate));
            }
        }
        if self.explicit_capacity < MIN_EXPLICIT_CAPACITY {
            return Err(Error::InvalidExplicitCapacity(self.explicit_capacity));
        }
        if self.io_capacity == 0 {
            return Err(Error::InvalidIoCapacity(self.io_capacity));
        }

        // Vol. 3 §§3-5.2 and 3-6, Table 6-2.1. A complete device requires
        // both explicit messaging and I/O. A single Allocate request need
        // not request both.
        if !self.io_connections.contains(AllocationChoice::EXPLICIT)
            || self.io_connections == AllocationChoice::EXPLICIT
            || (self.io_connections.contains(AllocationChoice::ACK_SUPPRESS)
                && !self.io_connections.intersects(AllocationChoice::EVENT_MASK))
        {
            return Err(Error::InvalidIoConnections(self.io_connections));
        }
        let count = self.gas_calibration_slots();
        if self.capabilities.supports_gas_calibration() != (count > 0) {
            return Err(Error::InvalidGasCalibrationSlots(count));
        }
        self.gas_calibrations.validate(self.profile.sensors())
    }

    fn validate_assemblies_and_poll(&self) -> Result<(), Error> {
        // Duplicate vendor assembly check.
        for (i, spec) in self.vendor_assemblies.iter().enumerate() {
            for other in self.vendor_assemblies.get(i + 1..).unwrap_or(&[]) {
                if spec.instance() == other.instance() {
                    return Err(Error::DuplicateVendorAssembly(spec.instance()));
                }
            }
        }

        if let Some(asm) = self
            .assemblies()
            .find(|asm| asm.byte_len > self.io_capacity)
        {
            return Err(Error::AssemblyExceedsIoCapacity {
                instance: asm.instance,
                byte_len: asm.byte_len,
                io_capacity: self.io_capacity,
            });
        }

        let resolve = |instance, direction| {
            self.find_assembly(instance, direction)
                .ok_or(Error::UnsupportedDefaultPollAssembly {
                    direction,
                    instance,
                })
        };
        let poll_in = self
            .default_poll_input
            .map(|id| resolve(id, IoDirection::Produced))
            .transpose()?;
        let poll_out = self
            .default_poll_output
            .map(|id| resolve(id, IoDirection::Consumed))
            .transpose()?;
        if let (Some(in_asm), Some(out_asm)) = (poll_in, poll_out)
            && let (Some(in_std), Some(out_std)) = (in_asm.standard, out_asm.standard)
            && in_std.is_real() != out_std.is_real()
        {
            return Err(Error::MixedDefaultPollDataTypes {
                input: in_asm.instance,
                output: out_asm.instance,
            });
        }

        Ok(())
    }

    fn validate_vendor_extensions(&self) -> Result<(), Error> {
        for (i, &class_id) in self.vendor_classes.iter().enumerate() {
            if !is_valid_vendor_class(class_id) {
                return Err(Error::InvalidVendorClass(class_id));
            }
            if self
                .vendor_classes
                .get(i + 1..)
                .unwrap_or(&[])
                .contains(&class_id)
            {
                return Err(Error::DuplicateVendorClass(class_id));
            }
        }
        eds::validate_param_count(self)?;
        if self.vendor_params.is_empty() {
            return Ok(());
        }
        let process_type = self.parameter_data_type().as_u8();
        for param in self.vendor_params {
            validate_text("vendor_param.name", param.name, None)?;
            validate_printable_chars("vendor_param.help", param.help)?;
            validate_text("vendor_param.default_decimal", param.default_decimal, None)?;
            validate_unquoted_delimiters("vendor_param.default_decimal", param.default_decimal)?;
            if param.byte_len == 0 {
                return Err(Error::InvalidVendorParam { name: "byte_len" });
            }
            // The same restrictions apply when a ParamN is supplied manually
            // (Vol. 1 Ed. 3.37 Tables 6-29.13 and 6-39.14).
            match param.path {
                (0, _, _)
                | (_, _, 0)
                | (
                    class_id::CONTROLLER,
                    1,
                    controller::CV_DATA_TYPE | controller::CONTROL_VARIABLE,
                ) => {
                    return Err(Error::InvalidVendorParam { name: "path" });
                }
                (class_id::CONTROLLER, 1, controller::PROCESS_VARIABLE) => {
                    if !self.profile.supports_process_variable() {
                        return Err(Error::InvalidVendorParam { name: "path" });
                    }
                    if param.access.is_writable() {
                        return Err(Error::InvalidVendorParam { name: "access" });
                    }
                }
                _ => {}
            }
            // An alias cannot change the wire type of a standard numeric path.
            if matches!(
                param.path,
                (class_id::SENSOR, 1.., sensor::VALUE)
                    | (class_id::ACTUATOR, 1, actuator::VALUE)
                    | (
                        class_id::CONTROLLER,
                        1,
                        controller::SETPOINT | controller::PROCESS_VARIABLE
                    )
            ) && param.cip_data_type != process_type
            {
                return Err(Error::InvalidVendorParam {
                    name: "cip_data_type",
                });
            }
            validate_vendor_param_type_and_default(param)?;
        }
        Ok(())
    }

    pub(crate) fn find_assembly(
        &self,
        instance: u16,
        direction: IoDirection,
    ) -> Option<AssemblyDescriptor> {
        // A lookup never needs to sort the entire vendor table.
        if instance >= VendorAssemblySpec::MIN_INSTANCE {
            self.vendor_assemblies
                .iter()
                .copied()
                .find(|spec| spec.instance() == instance && spec.direction() == direction)
                .map(AssemblyDescriptor::from)
        } else {
            AssemblyLayout::supported(self.capabilities, self.profile)
                .find(|layout| layout.instance() == instance && layout.direction() == direction)
                .map(AssemblyDescriptor::from)
        }
    }

    fn assembly_stats(&self) -> InstanceStats {
        self.assemblies()
            .fold(InstanceStats::default(), |stats, asm| InstanceStats {
                max: asm.instance,
                count: stats.count + 1,
            })
    }
}

/// Writes an ODVA `DeviceNet` Vol. 3 Ch. 7 Electronic Data Sheet (`.eds`) to `out`.
///
/// This streaming API accepts concrete writers and `&mut dyn core::fmt::Write`
/// without the `alloc` feature.
///
/// # Errors
///
/// [`DeviceDescriptor::validate`] errors leave `out` untouched. A sink failure
/// returns [`Error::Fmt`] immediately and may leave a prefix in `out`.
///
/// # Examples
///
/// Measure the exact output size without storing the document.
///
/// ```
/// use core::fmt;
/// use cip_semiconductor_objects::DeviceCapabilities;
/// use devicenet_core::Identity;
/// use devicenet_eds::{DeviceDescriptor, write_eds, DEVICE_TYPE_MFC};
///
/// #[derive(Default)]
/// struct ByteCount(usize);
///
/// impl fmt::Write for ByteCount {
///     fn write_str(&mut self, s: &str) -> fmt::Result {
///         self.0 += s.len();
///         Ok(())
///     }
/// }
///
/// # fn main() -> Result<(), devicenet_eds::Error> {
/// let id = Identity {
///     vendor_id: 1, device_type: DEVICE_TYPE_MFC, product_code: 7,
///     major_revision: 1, minor_revision: 0, serial_number: 42,
/// };
/// let desc = DeviceDescriptor::mfc(id, "Flow", "Vendor", DeviceCapabilities::mfc());
/// let mut bytes = ByteCount::default();
/// write_eds(&desc, &mut bytes)?;
/// assert!(bytes.0 > 0);
/// # Ok(())
/// # }
/// ```
pub fn write_eds<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    desc.validate()?;
    eds::write_eds_body(desc, out)
}

/// Writes a CT31.5-DN Statement of Conformance baseline (`.stc`) to `out`.
///
/// This streaming API accepts concrete writers and `&mut dyn core::fmt::Write`
/// without the `alloc` feature.
///
/// # Errors
///
/// [`DeviceDescriptor::validate`] errors leave `out` untouched. A sink failure
/// returns [`Error::Fmt`] immediately and may leave a prefix in `out`.
pub fn write_stc_baseline<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    desc.validate()?;
    stc::write_stc_body(desc, out)
}

/// Generates an ODVA `DeviceNet` Vol. 3 Ch. 7 Electronic Data Sheet (`.eds`) as a [`String`].
///
/// Available with the default `alloc` feature.
///
/// # Errors
///
/// Propagates [`DeviceDescriptor::validate`] errors.
#[cfg(feature = "alloc")]
pub fn generate_eds(desc: &DeviceDescriptor<'_>) -> Result<String, Error> {
    let mut out = String::new();
    write_eds(desc, &mut out)?;
    Ok(out)
}

/// Generates a CT31.5-DN Statement of Conformance baseline (`.stc`) as a [`String`].
///
/// Available with the default `alloc` feature.
///
/// # Errors
///
/// Propagates [`DeviceDescriptor::validate`] errors.
#[cfg(feature = "alloc")]
pub fn generate_stc_baseline(desc: &DeviceDescriptor<'_>) -> Result<String, Error> {
    let mut out = String::new();
    write_stc_baseline(desc, &mut out)?;
    Ok(out)
}

impl From<AssemblyLayout> for AssemblyDescriptor {
    fn from(layout: AssemblyLayout) -> Self {
        Self {
            instance: layout.instance(),
            direction: layout.direction(),
            byte_len: standard_byte_len(layout),
            standard: Some(layout),
        }
    }
}

impl From<VendorAssemblySpec> for AssemblyDescriptor {
    fn from(spec: VendorAssemblySpec) -> Self {
        Self {
            instance: spec.instance(),
            direction: spec.direction(),
            byte_len: spec.byte_len(),
            standard: None,
        }
    }
}

// The user may supply a table in read-only flash. Keep the sorted fast path
// linear and preserve the first entry for a duplicate key before validation.
fn ordered_unique<'a, T: Copy>(
    items: &'a [T],
    key: impl Fn(T) -> u16 + 'a,
) -> impl Iterator<Item = T> + 'a {
    let mut sorted = items
        .is_sorted_by_key(|&item| key(item))
        .then(|| items.iter().copied());
    let mut previous = None;
    core::iter::from_fn(move || {
        let after_previous = |&item: &T| previous.is_none_or(|prev| key(item) > prev);
        let next = if let Some(iter) = &mut sorted {
            iter.find(after_previous)
        } else {
            items
                .iter()
                .copied()
                .filter(after_previous)
                .min_by_key(|&item| key(item))
        }?;
        previous = Some(key(next));
        Some(next)
    })
}

// Selection by successive minima keeps streaming independent of the object count,
// even when the vendor class table resides in immutable flash.
fn ordered_ids(mut enumerate: impl FnMut(&mut dyn FnMut(u16))) -> impl Iterator<Item = u16> {
    let mut previous = None;
    core::iter::from_fn(move || {
        let mut next = None;
        enumerate(&mut |id| {
            if previous.is_none_or(|prev| id > prev) && next.is_none_or(|best| id < best) {
                next = Some(id);
            }
        });
        let id = next?;
        previous = Some(id);
        Some(id)
    })
}

pub(crate) const fn standard_byte_len(layout: AssemblyLayout) -> u8 {
    match semi_assembly::standard_size_u8(layout.instance()) {
        Some(len) => len,
        None => unreachable!(),
    }
}

fn validate_text(field: &'static str, text: &str, max_len: Option<usize>) -> Result<(), Error> {
    if text.is_empty() {
        return Err(Error::EmptyField { field });
    }
    if let Some(max) = max_len
        && text.len() > max
    {
        return Err(Error::TextTooLong {
            field,
            len: text.len(),
            max,
        });
    }
    validate_printable_chars(field, text)
}

fn validate_printable_chars(field: &'static str, text: &str) -> Result<(), Error> {
    for ch in text.chars() {
        // CT31.5 CStcData (0x0e4650..0x0e4687) forbids '|' in STC text fields;
        // '"', '\\' (Vol. 1 §7-3.5.1.1.8 escape introducer), and non-printable ASCII
        // break verbatim EDS quoted strings or cause EDS/STC divergence.
        if ch == '|'
            || ch == '"'
            || ch == '\\'
            || !ch.is_ascii()
            || (ch as u8) < 0x20
            || (ch as u8) > 0x7E
        {
            return Err(Error::ForbiddenCharacter { field, ch });
        }
    }
    Ok(())
}

fn validate_unquoted_delimiters(field: &'static str, text: &str) -> Result<(), Error> {
    for ch in text.chars() {
        if matches!(ch, ',' | ';' | '$') || ch.is_ascii_whitespace() {
            return Err(Error::ForbiddenCharacter { field, ch });
        }
    }
    Ok(())
}

// CIP Vol. 1 §§7-3.5.3.3 and 7-3.6.2. HomeURL points to the master EDS,
// not just its containing directory. Validate locally without resolving
// names, fetching the resource or rewriting a scheme supplied by the user.
fn validate_eds_url(text: &str) -> Result<(), Error> {
    const FIELD: &str = "file.home_url";
    const INVALID: Error = Error::InvalidFormat {
        field: FIELD,
        expected: "absolute http, ftp or file URL of the master EDS",
    };
    validate_text(FIELD, text, None)?;
    let (scheme, location) = text.split_once("://").ok_or(INVALID)?;
    let (authority, path) = location.split_once('/').ok_or(INVALID)?;
    let file = scheme.eq_ignore_ascii_case("file");
    if !(file || scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("ftp"))
        || (!file && authority.is_empty())
        || authority.contains('?')
        || path
            .split('?')
            .next()
            .is_none_or(|p| p.is_empty() || p.ends_with('/'))
    {
        return Err(INVALID);
    }
    let mut bytes = location.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'%' => {
                for _ in 0..2 {
                    if !bytes.next().is_some_and(|b| b.is_ascii_hexdigit()) {
                        return Err(INVALID);
                    }
                }
            }
            b' ' | b'<' | b'>' | b'#' | b'{' | b'}' | b'^' | b'`' => return Err(INVALID),
            _ => {}
        }
    }
    Ok(())
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<u16> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut acc = 0u16;
    for &b in bytes {
        acc = acc.checked_mul(10)?.checked_add(u16::from(b - b'0'))?;
    }
    Some(acc)
}

fn validate_eds_date(field: &'static str, text: &str) -> Result<(), Error> {
    validate_text(field, text, None)?;
    validate_unquoted_delimiters(field, text)?;
    let &[m0, m1, b'-', d0, d1, b'-', y0, y1, y2, y3] = text.as_bytes() else {
        return Err(Error::InvalidFormat {
            field,
            expected: "MM-DD-YYYY",
        });
    };
    let (Some(month), Some(day), Some(year)) = (
        parse_ascii_digits(&[m0, m1]),
        parse_ascii_digits(&[d0, d1]),
        parse_ascii_digits(&[y0, y1, y2, y3]),
    ) else {
        return Err(Error::InvalidFormat {
            field,
            expected: "MM-DD-YYYY",
        });
    };
    // CIP Vol. 1 §7-3.5.3.1: mm 01..=12, yyyy 1994..=9999, dd valid for month/year.
    if !(1..=12).contains(&month) || !(1994..=9999).contains(&year) {
        return Err(Error::InvalidFormat {
            field,
            expected: "MM-DD-YYYY",
        });
    }
    let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap => 29,
        2 => 28,
        _ => unreachable!(),
    };
    if !(1..=max_day).contains(&day) {
        return Err(Error::InvalidFormat {
            field,
            expected: "MM-DD-YYYY",
        });
    }
    Ok(())
}

fn validate_eds_time(field: &'static str, text: &str) -> Result<(), Error> {
    validate_text(field, text, None)?;
    validate_unquoted_delimiters(field, text)?;
    let &[h0, h1, b':', m0, m1, b':', s0, s1] = text.as_bytes() else {
        return Err(Error::InvalidFormat {
            field,
            expected: "HH:MM:SS",
        });
    };
    let (Some(hour), Some(minute), Some(second)) = (
        parse_ascii_digits(&[h0, h1]),
        parse_ascii_digits(&[m0, m1]),
        parse_ascii_digits(&[s0, s1]),
    ) else {
        return Err(Error::InvalidFormat {
            field,
            expected: "HH:MM:SS",
        });
    };
    // CIP Vol. 1 §7-3.5.3.2: hh 00..=23, mm 00..=59, ss 00..=59.
    if hour > 23 || minute > 59 || second > 59 {
        return Err(Error::InvalidFormat {
            field,
            expected: "HH:MM:SS",
        });
    }
    Ok(())
}

const fn expected_cip_type_byte_len(cip_data_type: u8) -> Option<u8> {
    // CIP Vol. 1 Appendix C Table C-6.1 & §C-5.2 compact sizes for fixed-size scalar types
    // representable as unquoted decimal literals in EDS [Params].
    match cip_data_type {
        0xC1 | 0xC2 | 0xC6 | 0xD1 => Some(1),
        0xC3 | 0xC7 | 0xCD | 0xD2 | 0xD8 | 0xDD => Some(2),
        0xC4 | 0xC8 | 0xCA | 0xCE | 0xD3 | 0xD6 | 0xDB => Some(4),
        0xC0 | 0xC5 | 0xC9 | 0xCB | 0xCC | 0xD4 | 0xD7 | 0xDF => Some(8),
        _ => None,
    }
}

fn is_unsigned_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_signed_digits(s: &str) -> bool {
    let rest = s.strip_prefix(['+', '-']).unwrap_or(s);
    is_unsigned_digits(rest)
}

// Vol. 1 §7-3.5.1.5 sets different limits for integer, decimal and
// scientific notation. Check decimal magnitudes before conversion to IEEE
// 754, which could round an out-of-range input to a valid endpoint or zero.
fn valid_eds_float(text: &str, data_type: u8) -> bool {
    let (max_integer, max_digits, max_exp_digits, min, max) = match data_type {
        // Range endpoints as (base-10 exponent, 18-digit significand).
        0xCA => (
            1_u64 << 24,
            11,
            2,
            (-45, 140_129_850_000_000_000),
            (38, 340_282_350_000_000_000),
        ),
        0xCB => (
            1_u64 << 53,
            18,
            3,
            (-324, 494_065_645_841_246_544),
            (308, 179_769_313_486_231_570),
        ),
        _ => return false,
    };
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let Some((mantissa, exponent)) = unsigned.split_once(['e', 'E']) else {
        if let Some((whole, fraction)) = unsigned.split_once('.') {
            return whole.len() + fraction.len() <= 16
                && is_unsigned_digits(whole)
                && is_unsigned_digits(fraction);
        }
        return is_unsigned_digits(unsigned)
            && unsigned.parse::<u64>().is_ok_and(|n| n <= max_integer);
    };

    // The writer expands an integer mantissa to a decimal, e.g. 1e5 to 1.0E+5.
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, "0"));
    let exp_digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
    if whole.len() + fraction.len() > max_digits
        || exp_digits.len() > max_exp_digits
        || !is_unsigned_digits(whole)
        || !is_unsigned_digits(fraction)
        || !is_unsigned_digits(exp_digits)
    {
        return false;
    }
    let (Ok(exp), Ok(decimal_places)) = (exponent.parse::<i16>(), i16::try_from(fraction.len()))
    else {
        return false;
    };
    let mut digits = whole
        .bytes()
        .chain(fraction.bytes())
        .fold(0_u64, |value, digit| value * 10 + u64::from(digit - b'0'));
    if digits == 0 {
        return true;
    }
    let mut power = exp - decimal_places + 17;
    while digits < 100_000_000_000_000_000 {
        digits *= 10;
        power -= 1;
    }
    (min..=max).contains(&(power, digits))
}

fn validate_vendor_param_type_and_default(param: &VendorParam<'_>) -> Result<(), Error> {
    let Some(expected_len) = expected_cip_type_byte_len(param.cip_data_type) else {
        return Err(Error::InvalidVendorParam {
            name: "cip_data_type",
        });
    };
    if param.byte_len != expected_len {
        return Err(Error::InvalidVendorParam { name: "byte_len" });
    }
    let raw = param.default_decimal;
    let valid_default = match param.cip_data_type {
        // BOOL: 0 or 1.
        0xC1 => is_unsigned_digits(raw) && matches!(raw.parse::<u8>(), Ok(0 | 1)),
        // 8-bit unsigned (USINT, BYTE).
        0xC6 | 0xD1 => is_unsigned_digits(raw) && raw.parse::<u8>().is_ok(),
        // 16-bit unsigned (UINT, DATE, WORD, ENGUNIT).
        0xC7 | 0xCD | 0xD2 | 0xDD => is_unsigned_digits(raw) && raw.parse::<u16>().is_ok(),
        // 32-bit unsigned (UDINT, DWORD).
        0xC8 | 0xD3 => is_unsigned_digits(raw) && raw.parse::<u32>().is_ok(),
        // TIME_OF_DAY: 0..=86_399_999 ms (Vol. 1 §7-3.5.1.7).
        0xCE => is_unsigned_digits(raw) && raw.parse::<u32>().is_ok_and(|v| v <= 86_399_999),
        // 64-bit unsigned (UTIME, ULINT, STIME, LWORD).
        0xC0 | 0xC9 | 0xCC | 0xD4 => is_unsigned_digits(raw) && raw.parse::<u64>().is_ok(),
        // 8-bit signed (SINT).
        0xC2 => is_signed_digits(raw) && raw.parse::<i8>().is_ok(),
        // 16-bit signed (INT, ITIME).
        0xC3 | 0xD8 => is_signed_digits(raw) && raw.parse::<i16>().is_ok(),
        // 32-bit signed (DINT, FTIME, TIME).
        0xC4 | 0xD6 | 0xDB => is_signed_digits(raw) && raw.parse::<i32>().is_ok(),
        // 64-bit signed (LINT, LTIME, NTIME).
        0xC5 | 0xD7 | 0xDF => is_signed_digits(raw) && raw.parse::<i64>().is_ok(),
        0xCA | 0xCB => valid_eds_float(raw, param.cip_data_type),
        _ => false,
    };
    if !valid_default {
        return Err(Error::InvalidVendorParam {
            name: "default_decimal",
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Error>();
        assert_send_sync::<SupportedBaudRates>();
        assert_send_sync::<SettingMechanism>();
        assert_send_sync::<TransportMode>();
        assert_send_sync::<BoiAccess>();
        assert_send_sync::<ParamAccess>();
        assert_send_sync::<MultipleServiceSupport>();
        assert_send_sync::<FileMetadata<'static>>();
        assert_send_sync::<VendorParam<'static>>();
        assert_send_sync::<AssemblyDescriptor>();
        assert_send_sync::<DeviceDescriptor<'static>>();
    };

    #[test]
    fn canonical_standard_sizes_match_assembly_layout_table() {
        let mut count = 0;
        cip_semiconductor_objects::visit_standard_assemblies(
            DeviceCapabilities::emfc(),
            ProfileKind::Emfc,
            &mut |layout| {
                count += 1;

                assert_eq!(
                    usize::from(standard_byte_len(layout)),
                    layout.byte_len(),
                    "canonical assembly byte_len mismatch for {layout:?}"
                );
                assert_eq!(
                    semi_assembly::standard_size(layout.instance()),
                    Some(layout.byte_len()),
                    "protocol::assembly::standard_size mismatch for {layout:?}"
                );
            },
        );
        assert_eq!(count, 10, "all standard layouts included");
    }

    #[test]
    fn counting_writer_supports_strict_no_std_streaming() {
        struct CountingSink {
            bytes: usize,
        }

        impl fmt::Write for CountingSink {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                self.bytes += s.len();
                Ok(())
            }
        }

        let id = Identity {
            vendor_id: 1813,
            device_type: DEVICE_TYPE_EMFC,
            product_code: 115,
            major_revision: 1,
            minor_revision: 1,
            serial_number: 1,
        };
        let desc = DeviceDescriptor::emfc(
            id,
            "DP-6000-D",
            "Blue Dynamics",
            DeviceCapabilities::emfc().with_real(),
        );

        let mut eds_sink = CountingSink { bytes: 0 };
        write_eds(&desc, &mut eds_sink).expect("EDS write succeeds");
        assert!(eds_sink.bytes > 500, "EDS output should be non-trivial");

        let mut stc_sink = CountingSink { bytes: 0 };
        write_stc_baseline(&desc, &mut stc_sink).expect("STC write succeeds");
        assert!(stc_sink.bytes > 500, "STC output should be non-trivial");
    }
}
