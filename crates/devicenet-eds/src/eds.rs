//! ODVA `DeviceNet` Vol. 3 Ed. 1.16 Ch. 7 & CIP Vol. 1 Ed. 3.37 Ch. 7 `.eds` emitter.

use core::fmt;

use cip_semiconductor_objects::protocol::{
    attr::{actuator, controller, sensor, supervisor},
    class_id, sensor_instance,
};
use cip_semiconductor_objects::{AssemblyLayout, DataType, ProfileKind};
use devicenet_core::protocol::{
    AllocationChoice, CipDataType,
    attr::{self, devicenet},
    can_id, service,
};
use devicenet_core::{BaudRate, ClassDescriptor, InstanceStats, IoDirection, ObjectPath, classes};

use crate::{AssemblyDescriptor, DeviceDescriptor, Error, SettingMechanism, VendorParam};

/// EDS `[IO_Info]` I/O Type Mask bits (`DeviceNet` Vol. 3 Ed. 1.16 Table 7-6.3).
const EDS_IO_POLL: u16 = 0x0001;
const EDS_IO_STROBE: u16 = 0x0002;
const EDS_IO_COS: u16 = 0x0004;
const EDS_IO_CYCLIC: u16 = 0x0008;
const EDS_IO_MULTICAST_POLL: u16 = 0x0010;

pub(crate) fn write_eds_body<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    write_header(desc, out)?;
    write_file_section(desc, out)?;
    write_device_section(desc, out)?;
    write_device_classification_section(out)?;
    write_io_info_section(desc, out)?;
    write_devicenet_class_section(desc, out)?;
    write_vendor_class_sections(desc, out)?;
    write_params_section(desc, out)?;
    write_assembly_section(desc, out)?;
    Ok(())
}

fn write_header<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let profile_label = match desc.profile {
        ProfileKind::Mfc => "Mass Flow Controller (MFC, 0x1A / 26)",
        ProfileKind::Emfc => "Enhanced Mass Flow Controller (EMFC, 0x27 / 39)",
    };
    writeln!(out, "$ Electronic Data Sheet for {}", desc.product_name)?;
    writeln!(
        out,
        "$ Profile: {profile_label} | CIP Vol. 1 Ed. 3.37 Ch. 7 & DeviceNet Vol. 3 Ed. 1.16 Ch. 7"
    )?;
    writeln!(out)?;
    Ok(())
}

fn write_file_section<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    writeln!(out, "[File]")?;
    writeln!(out, "        DescText = \"{}\";", desc.file.desc_text)?;
    writeln!(out, "        CreateDate = {};", desc.file.create_date)?;
    writeln!(out, "        CreateTime = {};", desc.file.create_time)?;
    writeln!(out, "        ModDate = {};", desc.file.mod_date)?;
    writeln!(out, "        ModTime = {};", desc.file.mod_time)?;
    writeln!(
        out,
        "        Revision = {}.{};",
        desc.file.eds_major, desc.file.eds_minor
    )?;
    if let Some(url) = desc.file.home_url {
        writeln!(out, "        HomeURL = \"{url}\";")?;
    }
    writeln!(out)?;
    Ok(())
}

fn write_device_section<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let prod_type_str = match desc.profile {
        ProfileKind::Mfc => "Mass Flow Controller",
        ProfileKind::Emfc => "Mass Flow Controller, Enhanced",
    };
    let catalog = desc.catalog.unwrap_or(desc.product_name);
    writeln!(out, "[Device]")?;
    writeln!(out, "        VendCode = {};", desc.identity.vendor_id)?;
    writeln!(out, "        VendName = \"{}\";", desc.vendor_name)?;
    writeln!(out, "        ProdType = {};", desc.identity.device_type)?;
    writeln!(out, "        ProdTypeStr = \"{prod_type_str}\";")?;
    writeln!(out, "        ProdCode = {};", desc.identity.product_code)?;
    writeln!(out, "        MajRev = {};", desc.identity.major_revision)?;
    writeln!(out, "        MinRev = {};", desc.identity.minor_revision)?;
    writeln!(out, "        ProdName = \"{}\";", desc.product_name)?;
    writeln!(out, "        Catalog = \"{catalog}\";")?;
    writeln!(out)?;
    Ok(())
}

fn write_device_classification_section<W: fmt::Write + ?Sized>(out: &mut W) -> Result<(), Error> {
    writeln!(out, "[Device Classification]")?;
    writeln!(out, "        Class1 = DeviceNet;")?;
    writeln!(out)?;
    Ok(())
}

#[derive(Clone, Copy)]
struct IoEntry {
    assembly: AssemblyDescriptor,
    mask: u16,
}

// Vol. 3 §§3-10, 7-6.7–8 and example 7-6.9.1. Only one bit of a strobe
// output is meaningful. Other modes can consume the whole byte at the same
// path, so they need a separate OutputN with a different significant bit count.
// Number the filtered entries once, using the same stream for defaults and data.
fn io_entries(
    desc: &DeviceDescriptor<'_>,
    direction: IoDirection,
    mask: u16,
) -> impl Iterator<Item = (u16, IoEntry)> {
    let entries = desc
        .assemblies()
        .filter(move |asm| asm.direction == direction);
    let entries = entries.flat_map(move |assembly| {
        let other = mask & !EDS_IO_STROBE;
        let masks = match direction {
            IoDirection::Produced if usize::from(assembly.byte_len) <= can_id::MAX_DLC => [mask, 0],
            IoDirection::Consumed if assembly.byte_len == 1 => [other, mask & EDS_IO_STROBE],
            _ => [other, 0],
        };
        masks
            .into_iter()
            .filter(|&m| m != 0)
            .map(move |mask| IoEntry { assembly, mask })
    });
    (1u16..).zip(entries)
}

#[derive(Default)]
struct IoDefaults {
    regular: Option<(u16, AssemblyDescriptor)>,
    strobe: Option<(u16, AssemblyDescriptor)>,
}

impl IoDefaults {
    fn resolve(desc: &DeviceDescriptor<'_>, direction: IoDirection, mask: u16) -> Self {
        let selected = match direction {
            IoDirection::Produced => desc.default_poll_input,
            IoDirection::Consumed => desc.default_poll_output,
        };
        let mut defaults = Self::default();
        let Some(selected) = selected else {
            return defaults;
        };
        // Vol. 1 §§6-29.6 and 6-39.8.1: all simultaneous standard
        // connections must use one representation. A large REAL input
        // (18 or 23) falls back to input 14 for the eight-byte strobe.
        let representation = [IoDirection::Produced, IoDirection::Consumed]
            .into_iter()
            .find_map(|dir| {
                let id = match dir {
                    IoDirection::Produced => desc.default_poll_input,
                    IoDirection::Consumed => desc.default_poll_output,
                }?;
                desc.find_assembly(id, dir)?
                    .standard
                    .map(AssemblyLayout::data_type)
            });
        for (index, entry) in io_entries(desc, direction, mask) {
            let preferred = selected == entry.assembly.instance;
            if entry.mask & EDS_IO_STROBE != 0
                && (defaults.strobe.is_none() || preferred)
                && entry.assembly.standard.is_none_or(|layout| {
                    representation.is_none_or(|format| layout.data_type() == format)
                })
            {
                defaults.strobe = Some((index, entry.assembly));
            }
            if preferred && entry.mask & !EDS_IO_STROBE != 0 {
                defaults.regular = Some((index, entry.assembly));
            }
        }
        defaults
    }

    fn selected(&self, mode: u16) -> Option<(u16, AssemblyDescriptor)> {
        if mode == EDS_IO_STROBE {
            self.strobe
        } else {
            self.regular
        }
    }

    fn index(&self, mode: u16) -> u16 {
        self.selected(mode).map_or(0, |(index, _)| index)
    }
}

// STC must refer to the same default paths as the selected EDS trigger.
pub(super) fn default_assembly(
    desc: &DeviceDescriptor<'_>,
    direction: IoDirection,
) -> Option<AssemblyDescriptor> {
    let mask = eds_io_mask(desc.io_connections);
    IoDefaults::resolve(desc, direction, mask)
        .selected(default_io_mask(mask))
        .map(|(_, assembly)| assembly)
}

fn write_io_info_section<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let mask = eds_io_mask(desc.io_connections);
    let input = IoDefaults::resolve(desc, IoDirection::Produced, mask);
    let output = IoDefaults::resolve(desc, IoDirection::Consumed, mask);

    writeln!(out, "[IO_Info]")?;
    writeln!(out, "        Default = 0x{:04X};", default_io_mask(mask))?;

    // Vol. 3 §§3-5.2, 3-13 and 7-6.2–6. A compatibility bit describes a
    // pair of modes. Poll and strobe can each coexist with either event
    // trigger, including acknowledged allocations. COS and cyclic cannot
    // coexist with each other.
    for (mode, name, compatible) in [
        (EDS_IO_POLL, "Poll", mask),
        (EDS_IO_STROBE, "Strobe", mask),
        (EDS_IO_MULTICAST_POLL, "MulticastPoll", mask),
        (EDS_IO_COS, "COS", mask & !EDS_IO_CYCLIC),
        (EDS_IO_CYCLIC, "Cyclic", mask & !EDS_IO_COS),
    ] {
        if mask & mode != 0 {
            writeln!(out, "        {name}Info =")?;
            writeln!(out, "                0x{compatible:04X},")?;
            writeln!(out, "                {},", input.index(mode))?;
            writeln!(out, "                {};", output.index(mode))?;
        }
    }

    for (direction, prefix) in [
        (IoDirection::Produced, "Input"),
        (IoDirection::Consumed, "Output"),
    ] {
        for (index, entry) in io_entries(desc, direction, mask) {
            write_io_entry(out, prefix, index, entry)?;
        }
    }
    writeln!(out)?;
    Ok(())
}

fn write_io_entry<W: fmt::Write + ?Sized>(
    out: &mut W,
    prefix: &str,
    index: u16,
    entry: IoEntry,
) -> Result<(), Error> {
    let IoEntry {
        assembly: asm,
        mask,
    } = entry;
    let strobe_bit = asm.direction == IoDirection::Consumed && mask == EDS_IO_STROBE;
    writeln!(out)?;
    writeln!(out, "        {prefix}{index} =")?;
    writeln!(out, "                {},", asm.byte_len)?;
    writeln!(out, "                {},", u8::from(strobe_bit))?;
    writeln!(out, "                0x{mask:04X},")?;
    write!(out, "                \"")?;
    write_assembly_name(out, asm)?;
    if strobe_bit {
        out.write_str(" (Strobe)")?;
    }
    writeln!(out, "\",")?;
    let path = Link::assembly(asm.instance).packed()?;
    writeln!(out, "                {},", path.len)?;
    writeln!(out, "                \"{path}\",")?;
    write!(out, "                \"")?;
    write_assembly_help(out, asm)?;
    writeln!(out, "\";")?;
    Ok(())
}

// Vol. 1 Ed. 3.37 Table 7-3.5. The EDS public revision and maximum
// instance number correspond to class attributes 1 and 2. In these three
// sections all instances are static, including sparse Assembly IDs.
fn write_static_class<W: fmt::Write + ?Sized>(
    out: &mut W,
    class: ClassDescriptor,
    instances: InstanceStats,
    name: fmt::Arguments<'_>,
) -> Result<(), Error> {
    writeln!(out, "        Revision = {};", class.revision)?;
    writeln!(out, "        MaxInst = {};", instances.max)?;
    writeln!(
        out,
        "        Number_Of_Static_Instances = {};",
        instances.count
    )?;
    writeln!(out, "        Max_Number_Of_Dynamic_Instances = 0;")?;
    writeln!(out, "        Object_Name = \"{name}\";")?;
    writeln!(out, "        Object_Class_Code = 0x{:02X};", class.id)?;
    Ok(())
}

fn write_devicenet_class_section<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let yes_no = |flag: bool| if flag { "Yes" } else { "No" };
    writeln!(out, "[DeviceNet Class]")?;
    write_static_class(
        out,
        classes::DEVICENET,
        InstanceStats::contiguous(1),
        format_args!("DeviceNet Object"),
    )?;
    writeln!(out, "        Class_Attributes = 1, 2, 3;")?;
    if desc.exposes_switch_attributes() {
        writeln!(
            out,
            "        Instance_Attributes = 1, 2, 3, 4, 5, 6, 7, 8, 9;"
        )?;
    } else {
        writeln!(out, "        Instance_Attributes = 1, 2, 3, 4, 5;")?;
    }
    writeln!(
        out,
        "        Class_Services = 0x{:02X};",
        service::GET_ATTRIBUTE_SINGLE
    )?;
    writeln!(
        out,
        "        Instance_Services = 0x{:02X}, 0x{:02X}, 0x{:02X}, 0x{:02X};",
        service::GET_ATTRIBUTE_SINGLE,
        service::SET_ATTRIBUTE_SINGLE,
        service::ALLOCATE_MASTER_SLAVE,
        service::RELEASE_MASTER_SLAVE
    )?;
    writeln!(
        out,
        "        $ BaudRate125K = {}, BaudRate250K = {}, BaudRate500K = {}",
        yes_no(desc.supported_baud_rates.supports(BaudRate::Baud125k)),
        yes_no(desc.supported_baud_rates.supports(BaudRate::Baud250k)),
        yes_no(desc.supported_baud_rates.supports(BaudRate::Baud500k)),
    )?;
    writeln!(
        out,
        "        $ MacSwitch = {}, MacSoftwareSettable = {}, BaudSwitch = {}, BaudSoftwareSettable = {}",
        yes_no(desc.mac_setting.has_hardware_switch()),
        yes_no(desc.mac_setting.is_software_settable()),
        yes_no(desc.baud_setting.has_hardware_switch()),
        yes_no(desc.baud_setting.is_software_settable()),
    )?;
    writeln!(out)?;
    Ok(())
}

fn write_vendor_class_sections<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    for class_id in desc.ordered_vendor_classes() {
        // CIP Vol. 1 Ed. 3.37 §7-3.6.1.2 Vendor Specific Object Class Section.
        writeln!(out, "[Class{class_id}_Vendor{}]", desc.identity.vendor_id)?;
        write_static_class(
            out,
            ClassDescriptor::new(class_id, 1),
            desc.vendor_stats(class_id),
            format_args!("Vendor Object 0x{class_id:02X}"),
        )?;
        writeln!(out)?;
    }
    Ok(())
}

fn write_params_section<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    writeln!(out, "[ParamClass]")?;
    // Tables 7-3.5 and 7-3.21. All ParamN entries use direct attribute
    // links. No Parameter Object instances are implemented on the device.
    writeln!(out, "        MaxInst = 0;")?;
    writeln!(out, "        Descriptor = 0x0000;")?;
    writeln!(out, "        CfgAssembly = 0;")?;
    writeln!(out)?;

    writeln!(out, "[Params]")?;
    let mut ids = 1..=u32::MAX;
    let process_type = desc.parameter_data_type();
    for (param, id) in standard_params(desc).zip(&mut ids) {
        write_standard_param(desc, out, id, param, process_type)?;
    }
    // Advance IDs only after an entry is available, including at the section boundary.
    for (param, id) in desc.vendor_params.iter().zip(ids) {
        write_vendor_param(out, id, param)?;
    }
    writeln!(out)?;
    Ok(())
}

fn write_vendor_param<W: fmt::Write + ?Sized>(
    out: &mut W,
    id: u32,
    param: &VendorParam<'_>,
) -> Result<(), Error> {
    let descriptor: u16 = if param.access.is_writable() {
        0x0000
    } else {
        0x0010
    };
    let (class, instance, attribute) = param.path;
    write_param_header(out, id, Link(class, instance, attribute))?;
    writeln!(out, "                0x{descriptor:04X},")?;
    writeln!(out, "                0x{:02X},", param.cip_data_type)?;
    writeln!(out, "                {},", param.byte_len)?;
    writeln!(out, "                \"{}\",", param.name)?;
    writeln!(out, "                \"\",")?;
    writeln!(out, "                \"{}\",", param.help)?;
    if let Some((mantissa, exponent)) = param.default_decimal.split_once(['e', 'E']) {
        // §7-3.5.1.5 requires a decimal mantissa and a signed power of ten.
        // Keep the supplied decimal digits without a float round trip.
        let fraction = if mantissa.contains('.') { "" } else { ".0" };
        let sign = if exponent.starts_with(['+', '-']) {
            ""
        } else {
            "+"
        };
        writeln!(
            out,
            "                ,, {mantissa}{fraction}E{sign}{exponent},"
        )?;
    } else {
        writeln!(out, "                ,, {},", param.default_decimal)?;
    }
    writeln!(out, "                ,,,,")?;
    writeln!(out, "                ,,,,")?;
    writeln!(out, "                ;")?;
    Ok(())
}

// Packed logical EPATH (Vol. 1 §7-3.6.6.1.3). Each 16-bit segment uses three
// bytes in EDS, without the pad byte required by a padded wire path.
#[derive(Clone, Copy, Eq, PartialEq)]
struct Link(u16, u16, u16);

impl Link {
    fn packed(self) -> Result<EncodedPath<9>, fmt::Error> {
        // Three 16-bit logical segments each need one tag and two value bytes.
        let mut bytes = [0; 9];
        let len = ObjectPath::attribute(self.0, self.1, self.2)
            .encode_packed_epath(&mut bytes)
            .map_err(|_capacity| fmt::Error)?;
        Ok(EncodedPath { bytes, len })
    }

    // Table 7-3.36 uses Padded EPATH for AssemN field 2, but packed
    // paths for member references and the corresponding InputN/OutputN.
    fn padded(self) -> Result<EncodedPath<12>, fmt::Error> {
        let mut bytes = [0; 12];
        let len = ObjectPath::attribute(self.0, self.1, self.2)
            .encode_padded_epath(&mut bytes)
            .map_err(|_capacity| fmt::Error)?;
        Ok(EncodedPath { bytes, len })
    }

    const fn assembly(instance: u16) -> Self {
        Self(classes::ASSEMBLY.id, instance, attr::assembly::DATA)
    }

    const fn device(attribute: u16) -> Self {
        Self(classes::DEVICENET.id, 1, attribute)
    }

    const fn measurement(instance: u16) -> Self {
        Self(class_id::SENSOR, instance, sensor::VALUE)
    }

    const STATUS: Self = Self(class_id::SUPERVISOR, 1, supervisor::EXCEPTION_STATUS);
    const SETPOINT: Self = Self(class_id::CONTROLLER, 1, controller::SETPOINT);
    const OVERRIDE: Self = Self(class_id::ACTUATOR, 1, actuator::OVERRIDE);
}

struct EncodedPath<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> fmt::Display for EncodedPath<N> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, byte) in self.bytes.iter().take(self.len).enumerate() {
            if i != 0 {
                out.write_str(" ")?;
            }
            write!(out, "{byte:02X}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Link {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.packed()?.fmt(out)
    }
}

fn write_param_header<W: fmt::Write + ?Sized>(
    out: &mut W,
    id: u32,
    link: Link,
) -> Result<(), Error> {
    writeln!(out)?;
    writeln!(out, "        Param{id} =")?;
    writeln!(out, "                0,")?;
    let link = link.packed()?;
    writeln!(out, "                {}, \"{link}\",", link.len)?;
    Ok(())
}

// CIP Vol. 1 Ed. 3.37 §7-3.6.6.1. No Parameter object instances are
// advertised here. ParamN therefore uses the full nonzero UDINT range.
#[derive(Clone, Copy)]
enum NetworkParam {
    MacId,
    BaudRate,
    BusOffInterrupt,
    BusOffCounter,
    MacSwitchChanged,
    BaudSwitchChanged,
    MacSwitchValue,
    BaudSwitchValue,
}

#[derive(Clone, Copy)]
enum StandardParam {
    Network(NetworkParam),
    DeviceStatus,
    ExceptionStatus,
    SensorType(u16),
    SensorValue(u16),
    ActiveGas(u16),
    ActuatorType,
    Override,
    ControllerType,
    Setpoint,
    ProcessVariable,
}

// The same stream determines the number of IDs reserved for standard entries
// during validation and the order in which the writer assigns those IDs.
fn standard_params(desc: &DeviceDescriptor<'_>) -> impl Iterator<Item = StandardParam> {
    use NetworkParam as N;
    use StandardParam as P;
    let switches = desc.exposes_switch_attributes().then_some([
        N::MacSwitchChanged,
        N::BaudSwitchChanged,
        N::MacSwitchValue,
        N::BaudSwitchValue,
    ]);
    let sensors =
        (1..=desc.profile.sensors()).flat_map(|id| [P::SensorType(id), P::SensorValue(id)]);
    let gas = desc
        .has_standard_class(class_id::GAS_CALIBRATION)
        .then_some(1..=desc.profile.sensors())
        .into_iter()
        .flatten()
        .map(P::ActiveGas);
    // Tables 6-29.13 and 6-39.14 allow Process Variable on EMFC only.
    let process = desc
        .profile
        .supports_process_variable()
        .then_some(P::ProcessVariable);
    [N::MacId, N::BaudRate, N::BusOffInterrupt, N::BusOffCounter]
        .into_iter()
        .chain(switches.into_iter().flatten())
        .map(P::Network)
        .chain([P::DeviceStatus, P::ExceptionStatus])
        .chain(sensors)
        .chain(gas)
        .chain([P::ActuatorType, P::Override, P::ControllerType, P::Setpoint])
        .chain(process)
}

pub(super) fn validate_param_count(desc: &DeviceDescriptor<'_>) -> Result<(), Error> {
    let invalid = Error::InvalidVendorParam { name: "param_id" };
    let count = standard_params(desc)
        .count()
        .checked_add(desc.vendor_params.len())
        .ok_or(invalid)?;
    u32::try_from(count)
        .map(|_| ())
        .map_err(|_overflow| invalid)
}

fn sensor_names(instance: u16) -> (&'static str, &'static str) {
    match instance {
        sensor_instance::MASSFLOW => ("Flow Data Type", "Flow Value"),
        sensor_instance::PRESSURE => ("Press Data Type", "Press Value"),
        _ => ("Temp Data Type", "Temp Value"),
    }
}

#[derive(Clone, Copy)]
struct ScalarParam {
    path: Link,
    descriptor: u16,
    data_type: CipDataType,
    name: &'static str,
    help: &'static str,
    bounds: (&'static str, &'static str),
    default: u8,
}

impl ScalarParam {
    // ParamN fields 5, 6 and 10–12 describe one scalar in the selected
    // I/O representation. Default Data_Type itself remains factory INT
    // (Tables 6-29.11–13, 6-39.11–14), independent of this mapping.
    fn process(path: Link, name: &'static str, format: DataType) -> Self {
        let (data_type, bounds) = match format {
            DataType::Int => (CipDataType::Int, ("-32768", "32767")),
            DataType::Real => (CipDataType::Real, ("-3.4028235E+38", "3.4028235E+38")),
        };
        Self {
            path,
            name,
            descriptor: if path == Link::SETPOINT { 0 } else { 0x0030 },
            data_type,
            bounds,
            help: "Check Data Type after changing I/O assemblies",
            default: 0,
        }
    }

    fn numeric_format(path: Link, name: &'static str) -> Self {
        Self {
            path,
            name,
            descriptor: 0,
            data_type: CipDataType::Usint,
            help: "Numeric format (195=INT, 202=REAL)",
            bounds: ("", ""),
            default: CipDataType::Int.as_u8(),
        }
    }
}

impl NetworkParam {
    fn scalar(self, desc: &DeviceDescriptor<'_>) -> ScalarParam {
        match self {
            Self::MacId => ScalarParam {
                path: Link::device(devicenet::MAC_ID),
                descriptor: setting_descriptor(desc.mac_setting),
                data_type: CipDataType::Usint,
                name: "MAC ID",
                help: "DeviceNet node address (0..63)",
                bounds: ("0", "63"),
                default: desc.out_of_box_mac.get(),
            },
            Self::BaudRate => ScalarParam {
                path: Link::device(devicenet::BAUD_RATE),
                descriptor: setting_descriptor(desc.baud_setting),
                data_type: CipDataType::Usint,
                name: "Baud Rate",
                help: "DeviceNet CAN bit rate",
                bounds: {
                    let (min, max) = supported_baud_bounds(desc.supported_baud_rates);
                    (baud_code_str(min), baud_code_str(max))
                },
                default: BaudRate::Baud125k.as_u8(),
            },
            Self::BusOffInterrupt => ScalarParam {
                path: Link::device(devicenet::BOI),
                descriptor: if desc.boi_access.is_writable() {
                    0x0000
                } else {
                    0x0010
                },
                data_type: CipDataType::Bool,
                name: "Bus-Off Interrupt",
                help: "Bus-Off behavior: 0=Hold, 1=Auto Reset",
                bounds: ("0", "1"),
                default: 0,
            },
            Self::BusOffCounter => ScalarParam {
                path: Link::device(devicenet::BUS_OFF_COUNTER),
                descriptor: 0x0000,
                data_type: CipDataType::Usint,
                name: "Bus-Off Counter",
                help: "Bus-Off event counter (write resets to 0)",
                bounds: ("0", "255"),
                default: 0,
            },
            Self::MacSwitchChanged => ScalarParam {
                path: Link::device(devicenet::MAC_SWITCH_CHANGED),
                descriptor: 0x0030,
                data_type: CipDataType::Bool,
                name: "MAC Switch Changed",
                help: "Latches 1 when MAC switch changes after power-up",
                bounds: ("0", "1"),
                default: 0,
            },
            Self::BaudSwitchChanged => ScalarParam {
                path: Link::device(devicenet::BAUD_SWITCH_CHANGED),
                descriptor: 0x0030,
                data_type: CipDataType::Bool,
                name: "Baud Switch Changed",
                help: "Latches 1 when Baud switch changes after power-up",
                bounds: ("0", "1"),
                default: 0,
            },
            Self::MacSwitchValue => ScalarParam {
                path: Link::device(devicenet::MAC_SWITCH_VALUE),
                descriptor: 0x0030,
                data_type: CipDataType::Usint,
                name: "MAC Switch Value",
                help: "Live rotary MAC switch reading",
                bounds: ("0", "99"),
                default: desc.out_of_box_mac.get(),
            },
            // Vol. 3 Ed. 1.16 Table 5-4.3.
            Self::BaudSwitchValue => ScalarParam {
                path: Link::device(devicenet::BAUD_SWITCH_VALUE),
                descriptor: 0x0030,
                data_type: CipDataType::Usint,
                name: "Baud Switch Value",
                help: "Live rotary Baud switch reading",
                bounds: ("0", "9"),
                default: BaudRate::Baud125k.as_u8(),
            },
        }
    }
}

enum ParamSpec {
    Scalar(ScalarParam),
    Gas(u16),
}

fn parameter_spec(
    desc: &DeviceDescriptor<'_>,
    parameter: StandardParam,
    process_type: DataType,
) -> ParamSpec {
    ParamSpec::Scalar(match parameter {
        StandardParam::SensorType(inst) => ScalarParam::numeric_format(
            Link(class_id::SENSOR, inst, sensor::DATA_TYPE),
            sensor_names(inst).0,
        ),
        StandardParam::ActuatorType => ScalarParam::numeric_format(
            Link(class_id::ACTUATOR, 1, actuator::DATA_TYPE),
            "Actuator Data Type",
        ),
        StandardParam::ControllerType => ScalarParam::numeric_format(
            Link(class_id::CONTROLLER, 1, controller::DATA_TYPE),
            "Ctrl Data Type",
        ),
        StandardParam::ActiveGas(inst) => return ParamSpec::Gas(inst),
        StandardParam::Network(param) => param.scalar(desc),
        StandardParam::DeviceStatus => ScalarParam {
            path: Link(class_id::SUPERVISOR, 1, supervisor::DEVICE_STATUS),
            descriptor: 0x0030,
            data_type: CipDataType::Usint,
            name: "Device Status",
            help: "S-Device Supervisor state (1..6)",
            bounds: ("1", "6"),
            default: 2,
        },
        StandardParam::ExceptionStatus => ScalarParam {
            path: Link::STATUS,
            descriptor: 0x0030,
            data_type: CipDataType::Byte,
            name: "Exception Status",
            help: "S-Device Supervisor exception status bitmask",
            bounds: ("0", "255"),
            default: 0,
        },
        StandardParam::SensorValue(inst) => {
            ScalarParam::process(Link::measurement(inst), sensor_names(inst).1, process_type)
        }
        StandardParam::Override => ScalarParam {
            path: Link::OVERRIDE,
            descriptor: 0x0000,
            data_type: CipDataType::Usint,
            name: "Valve Override",
            help: "Actuator override mode (0..4)",
            bounds: ("0", "4"),
            default: 0,
        },
        StandardParam::Setpoint => {
            ScalarParam::process(Link::SETPOINT, "Flow Setpoint", process_type)
        }
        StandardParam::ProcessVariable => ScalarParam::process(
            Link(class_id::CONTROLLER, 1, controller::PROCESS_VARIABLE),
            "Process Variable",
            process_type,
        ),
    })
}

/// A vendor alias cannot change the type or make a read-only parameter
/// writable. Share the definitions used for `ParamN` fields 3 through 6.
pub(super) fn validate_parameter_alias(
    desc: &DeviceDescriptor<'_>,
    param: &VendorParam<'_>,
    process_type: DataType,
) -> Result<(), Error> {
    const INVALID_PATH: Error = Error::InvalidVendorParam { name: "path" };
    let (class, instance, attribute) = param.path;
    if class == 0 || attribute == 0 {
        return Err(INVALID_PATH);
    }
    if instance == 0 || classes::is_valid_vendor_class(class) {
        return Ok(());
    }
    match class {
        class_id::SENSOR if instance > desc.profile.sensors() => return Err(INVALID_PATH),
        class_id::SUPERVISOR | class_id::ACTUATOR | class_id::CONTROLLER if instance != 1 => {
            return Err(INVALID_PATH);
        }
        class_id::CONTROLLER
            if matches!(
                attribute,
                controller::CV_DATA_TYPE | controller::CONTROL_VARIABLE
            ) || (attribute == controller::PROCESS_VARIABLE
                && !desc.profile.supports_process_variable()) =>
        {
            return Err(INVALID_PATH);
        }
        class_id::SENSOR
            if attribute == sensor::ACTIVE_GAS_CAL_INSTANCE
                && !desc.capabilities.supports_gas_calibration() =>
        {
            return Err(INVALID_PATH);
        }
        _ => {}
    }
    let link = Link(class, instance, attribute);
    let metadata = if link == Link(class_id::ACTUATOR, 1, actuator::VALUE) {
        // The valve is part of the standard assemblies, even when the EDS
        // does not publish a separate scalar for it (Tables 6-29.8, 6-39.8).
        Some((process_type.as_u8(), 0))
    } else {
        standard_params(desc).find_map(|entry| match parameter_spec(desc, entry, process_type) {
            ParamSpec::Scalar(spec) if spec.path == link => {
                Some((spec.data_type.as_u8(), spec.descriptor))
            }
            ParamSpec::Gas(id)
                if link == Link(class_id::SENSOR, id, sensor::ACTIVE_GAS_CAL_INSTANCE) =>
            {
                Some((CipDataType::Uint.as_u8(), 0))
            }
            _ => None,
        })
    };
    if let Some((ty, descriptor)) = metadata {
        if param.access.is_writable() && descriptor & 0x0010 != 0 {
            return Err(Error::InvalidVendorParam { name: "access" });
        }
        if ty != param.cip_data_type {
            return Err(Error::InvalidVendorParam {
                name: "cip_data_type",
            });
        }
    }
    Ok(())
}

fn write_standard_param<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
    id: u32,
    parameter: StandardParam,
    process_type: DataType,
) -> Result<(), Error> {
    match parameter_spec(desc, parameter, process_type) {
        ParamSpec::Gas(inst) => return write_active_gas(desc, out, id, inst),
        ParamSpec::Scalar(spec) => write_scalar_param(out, id, spec)?,
    }
    match parameter {
        StandardParam::SensorType(_)
        | StandardParam::ActuatorType
        | StandardParam::ControllerType => {
            writeln!(out, "        Enum{id} =")?;
            writeln!(
                out,
                "                {}, \"INT\",",
                CipDataType::Int.as_u8()
            )?;
            writeln!(
                out,
                "                {}, \"REAL\";",
                CipDataType::Real.as_u8()
            )?;
        }
        StandardParam::Network(NetworkParam::BaudRate) => {
            write_baud_enum(out, id, desc.supported_baud_rates)?;
        }
        StandardParam::Network(NetworkParam::BusOffInterrupt) => {
            writeln!(out, "        Enum{id} =")?;
            writeln!(out, "                0, \"Hold\",")?;
            writeln!(out, "                1, \"Auto Reset\";")?;
        }
        _ => {}
    }
    Ok(())
}

fn write_active_gas<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
    id: u32,
    sensor_id: u16,
) -> Result<(), Error> {
    // Vol. 1 Table 5A-36.2, attribute 35. Disabled (0) is always legal.
    // A sparse set is an EnumN with Descriptor bit 8 clear (§7-3.6.6.2):
    // values in gaps must not become legal through a min/max range.
    let name = match sensor_id {
        sensor_instance::MASSFLOW => "Active Gas Inst",
        sensor_instance::PRESSURE => "Press Gas Inst",
        _ => "Temp Gas Inst",
    };
    write_param_header(
        out,
        id,
        Link(class_id::SENSOR, sensor_id, sensor::ACTIVE_GAS_CAL_INSTANCE),
    )?;
    writeln!(out, "                0x0000,")?;
    writeln!(out, "                0xC7,")?;
    writeln!(out, "                2,")?;
    writeln!(out, "                \"{name}\",")?;
    writeln!(out, "                \"\",")?;
    writeln!(out, "                \"S-Gas Calibration (0=Disabled)\",")?;
    let range = match desc.gas_calibrations {
        crate::GasCalibrations::Flow(count) if sensor_id == sensor_instance::MASSFLOW => {
            Some(count)
        }
        crate::GasCalibrations::Flow(_) => Some(0),
        crate::GasCalibrations::Entries(_) => None,
    };
    if let Some(last) = range {
        writeln!(out, "                0, {last}, 0,")?;
    } else {
        writeln!(out, "                , , 0,")?;
    }
    writeln!(out, "                ,,,,")?;
    writeln!(out, "                ,,,,")?;
    writeln!(out, "                ;")?;
    if range.is_none() {
        writeln!(out, "        Enum{id} =")?;
        write!(out, "                0, \"Disabled\"")?;
        for gas in desc.gas_calibrations.ids(Some(sensor_id)) {
            write!(out, ",\n                {gas}, \"Gas {gas}\"")?;
        }
        writeln!(out, ";")?;
    }
    Ok(())
}

fn write_assembly_section<W: fmt::Write + ?Sized>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    writeln!(out, "[Assembly]")?;
    write_static_class(
        out,
        classes::ASSEMBLY,
        desc.assembly_stats(),
        format_args!("Assembly Object"),
    )?;

    desc.assemblies()
        .try_for_each(|asm| write_assembly_entry(out, asm))
}

fn write_assembly_entry<W: fmt::Write + ?Sized>(
    out: &mut W,
    asm: AssemblyDescriptor,
) -> Result<(), Error> {
    writeln!(out)?;
    writeln!(out, "        Assem{} =", asm.instance)?;
    write!(out, "                \"")?;
    write_assembly_name(out, asm)?;
    writeln!(out, "\",")?;
    writeln!(
        out,
        "                \"{}\",",
        Link::assembly(asm.instance).padded()?
    )?;
    writeln!(out, "                {},", asm.byte_len)?;
    // Table 7-3.38. An active consumed image rejects explicit writes.
    // For opaque vendor blocks, bit 0 tells the tool it may describe the
    // untyped member as raw octets rather than immutable padding.
    let write_lock = if asm.direction == IoDirection::Consumed {
        0x0200
    } else {
        0
    };
    let descriptor = write_lock | u16::from(asm.standard.is_none());
    writeln!(out, "                0x{descriptor:04X},")?;
    writeln!(out, "                ,,")?;
    if let Some(layout) = asm.standard {
        write_standard_members(out, layout)?;
    } else {
        let bits = u16::from(asm.byte_len) * 8;
        writeln!(out, "                {bits}, ;")?;
    }
    Ok(())
}

// CIP Vol. 1 Ed. 3.37 §§6-29.5–6 and 6-39.8. INT and REAL variants differ
// in numeric width, but refer to the same CIP attributes in the same order.
fn write_standard_members<W: fmt::Write + ?Sized>(
    out: &mut W,
    layout: AssemblyLayout,
) -> Result<(), Error> {
    let width = if layout.is_real() { 32 } else { 16 };
    let flow = Link::measurement(sensor_instance::MASSFLOW);
    let members: &[(u8, Link)] = match layout {
        AssemblyLayout::Input2 | AssemblyLayout::Input14 => &[(8, Link::STATUS), (width, flow)],
        AssemblyLayout::Input6 | AssemblyLayout::Input18 => &[
            (8, Link::STATUS),
            (width, flow),
            (width, Link::SETPOINT),
            (8, Link::OVERRIDE),
            (width, Link(class_id::ACTUATOR, 1, actuator::VALUE)),
        ],
        AssemblyLayout::Input21 | AssemblyLayout::Input23 => &[
            (8, Link::STATUS),
            (width, flow),
            (width, Link::measurement(sensor_instance::PRESSURE)),
            (width, Link::measurement(sensor_instance::TEMPERATURE)),
        ],
        AssemblyLayout::Output7 | AssemblyLayout::Output19 => &[(width, Link::SETPOINT)],
        AssemblyLayout::Output8 | AssemblyLayout::Output20 => {
            &[(8, Link::OVERRIDE), (width, Link::SETPOINT)]
        }
        // New layouts may be supported by a newer object library.
        _ => {
            writeln!(out, "                {}, ;", layout.byte_len() * 8)?;
            return Ok(());
        }
    };
    for (index, (bits, path)) in members.iter().enumerate() {
        let end = if index + 1 == members.len() { ';' } else { ',' };
        writeln!(out, "                {bits}, \"{path}\"{end}")?;
    }
    Ok(())
}

fn write_scalar_param<W: fmt::Write + ?Sized>(
    out: &mut W,
    id: u32,
    param: ScalarParam,
) -> Result<(), Error> {
    let ScalarParam {
        path,
        descriptor,
        data_type,
        name,
        help,
        bounds: (min, max),
        default,
    } = param;
    let data_type = data_type.as_u8();
    let byte_len =
        crate::expected_cip_type_byte_len(data_type).ok_or(Error::InvalidVendorParam {
            name: "cip_data_type",
        })?;
    write_param_header(out, id, path)?;
    writeln!(out, "                0x{descriptor:04X},")?;
    writeln!(out, "                0x{data_type:02X},")?;
    writeln!(out, "                {byte_len},")?;
    writeln!(out, "                \"{name}\",")?;
    writeln!(out, "                \"\",")?;
    writeln!(out, "                \"{help}\",")?;
    writeln!(out, "                {min}, {max}, {default},")?;
    writeln!(out, "                ,,,,")?;
    writeln!(out, "                ,,,,")?;
    writeln!(out, "                ;")?;
    Ok(())
}

fn write_baud_enum<W: fmt::Write + ?Sized>(
    out: &mut W,
    param_id: u32,
    rates: crate::SupportedBaudRates,
) -> Result<(), Error> {
    let entries = [
        (BaudRate::Baud125k, "0, \"125 kbps\""),
        (BaudRate::Baud250k, "1, \"250 kbps\""),
        (BaudRate::Baud500k, "2, \"500 kbps\""),
    ];
    writeln!(out, "        Enum{param_id} =")?;
    let mut active = entries
        .into_iter()
        .filter(|(rate, _)| rates.supports(*rate))
        .peekable();
    while let Some((_, line)) = active.next() {
        let term = if active.peek().is_some() { ',' } else { ';' };
        writeln!(out, "                {line}{term}")?;
    }
    Ok(())
}

fn write_assembly_name<W: fmt::Write + ?Sized>(
    out: &mut W,
    asm: AssemblyDescriptor,
) -> Result<(), Error> {
    match asm.standard {
        Some(AssemblyLayout::Input2) => out.write_str("Status + Flow")?,
        Some(AssemblyLayout::Input6) => out.write_str("Status+Flow+SP+Override+Valve")?,
        Some(AssemblyLayout::Input14) => out.write_str("Status + FP-Flow")?,
        Some(AssemblyLayout::Input18) => out.write_str("Status+FPFlow+FPSP+Ovr+FPValv")?,
        Some(AssemblyLayout::Input21) => out.write_str("Status+Flow+Pressure+Temp")?,
        Some(AssemblyLayout::Input23) => out.write_str("Status+FPFlow+FPPress+FPTemp")?,
        Some(AssemblyLayout::Output7) => out.write_str("Setpoint")?,
        Some(AssemblyLayout::Output8) => out.write_str("Override + Setpoint")?,
        Some(AssemblyLayout::Output19) => out.write_str("FP-Setpoint")?,
        Some(AssemblyLayout::Output20) => out.write_str("Override + FP-Setpoint")?,
        _ => match asm.direction {
            IoDirection::Produced => write!(out, "Vendor Input {}", asm.instance)?,
            IoDirection::Consumed => write!(out, "Vendor Output {}", asm.instance)?,
        },
    }
    Ok(())
}

fn write_assembly_help<W: fmt::Write + ?Sized>(
    out: &mut W,
    asm: AssemblyDescriptor,
) -> Result<(), Error> {
    match asm.standard {
        Some(AssemblyLayout::Input2) => out.write_str("Asm 2: Status(1B) + INT Flow(2B)")?,
        Some(AssemblyLayout::Input6) => {
            out.write_str("Asm 6: Status(1B) + INT Flow/SP + Override + Valve")?;
        }
        Some(AssemblyLayout::Input14) => out.write_str("Asm 14: Status(1B) + REAL Flow(4B)")?,
        Some(AssemblyLayout::Input18) => {
            out.write_str("Asm 18: Status(1B) + REAL Flow/SP + Override + Valve")?;
        }
        Some(AssemblyLayout::Input21) => {
            out.write_str("Asm 21: Status(1B) + INT Flow/Pressure/Temp")?;
        }
        Some(AssemblyLayout::Input23) => {
            out.write_str("Asm 23: Status(1B) + REAL Flow/Pressure/Temp")?;
        }
        Some(AssemblyLayout::Output7) => out.write_str("Asm 7: INT Setpoint(2B)")?,
        Some(AssemblyLayout::Output8) => {
            out.write_str("Asm 8: Override(1B) + INT Setpoint(2B)")?;
        }
        Some(AssemblyLayout::Output19) => out.write_str("Asm 19: REAL Setpoint(4B)")?,
        Some(AssemblyLayout::Output20) => {
            out.write_str("Asm 20: Override(1B) + REAL Setpoint(4B)")?;
        }
        _ => match asm.direction {
            IoDirection::Produced => {
                write!(out, "Vendor Input Asm {} ({}B)", asm.instance, asm.byte_len)?;
            }
            IoDirection::Consumed => {
                write!(
                    out,
                    "Vendor Output Asm {} ({}B)",
                    asm.instance, asm.byte_len
                )?;
            }
        },
    }
    Ok(())
}

const fn eds_io_mask(choice: AllocationChoice) -> u16 {
    let mut mask = 0u16;
    if choice.contains(AllocationChoice::POLL) {
        mask |= EDS_IO_POLL;
    }
    if choice.contains(AllocationChoice::BIT_STROBE) {
        mask |= EDS_IO_STROBE;
    }
    if choice.contains(AllocationChoice::COS) {
        mask |= EDS_IO_COS;
    }
    if choice.contains(AllocationChoice::CYCLIC) {
        mask |= EDS_IO_CYCLIC;
    }
    if choice.contains(AllocationChoice::MULTICAST_POLL) {
        mask |= EDS_IO_MULTICAST_POLL;
    }
    mask
}

const fn default_io_mask(mask: u16) -> u16 {
    if mask & EDS_IO_POLL != 0 {
        EDS_IO_POLL
    } else if mask & EDS_IO_STROBE != 0 {
        EDS_IO_STROBE
    } else if mask & EDS_IO_COS != 0 {
        EDS_IO_COS
    } else if mask & EDS_IO_CYCLIC != 0 {
        EDS_IO_CYCLIC
    } else if mask & EDS_IO_MULTICAST_POLL != 0 {
        EDS_IO_MULTICAST_POLL
    } else {
        0
    }
}

const fn setting_descriptor(setting: SettingMechanism) -> u16 {
    if setting.is_software_settable() {
        0x0000
    } else {
        0x0010
    }
}

const fn supported_baud_bounds(rates: crate::SupportedBaudRates) -> (BaudRate, BaudRate) {
    let min = if rates.supports(BaudRate::Baud125k) {
        BaudRate::Baud125k
    } else if rates.supports(BaudRate::Baud250k) {
        BaudRate::Baud250k
    } else {
        BaudRate::Baud500k
    };
    let max = if rates.supports(BaudRate::Baud500k) {
        BaudRate::Baud500k
    } else if rates.supports(BaudRate::Baud250k) {
        BaudRate::Baud250k
    } else {
        BaudRate::Baud125k
    };
    (min, max)
}

const fn baud_code_str(rate: BaudRate) -> &'static str {
    match rate {
        BaudRate::Baud125k => "0",
        BaudRate::Baud250k => "1",
        BaudRate::Baud500k => "2",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembly_link_path_formats_differ_only_for_wide_segments() {
        for (instance, packed_len, padded_len) in [(0xff, 6, 6), (0x1234, 7, 8)] {
            let link = Link::assembly(instance);
            let expected = ObjectPath::attribute(4, instance, 3);
            let packed = link.packed().unwrap();
            let padded = link.padded().unwrap();
            assert_eq!(packed.len, packed_len);
            assert_eq!(padded.len, padded_len);
            assert_eq!(
                ObjectPath::decode_packed_epath(&packed.bytes[..packed.len]),
                Ok(expected)
            );
            assert_eq!(
                ObjectPath::decode_padded_epath(&padded.bytes[..padded.len]),
                Ok(expected)
            );
        }
    }
}
