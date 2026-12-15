//! ODVA `DeviceNet` Vol. 3 Ed. 1.16 Ch. 7 & CIP Vol. 1 Ed. 3.37 Ch. 7 `.eds` emitter.

use core::fmt;

use cip_semiconductor_objects::{AssemblyLayout, DeviceCapabilities, ProfileKind};
use devicenet_core::protocol::AllocationChoice;
use devicenet_core::{BaudRate, IoDirection};

use crate::{AssemblyDescriptor, DeviceDescriptor, Error, SettingMechanism, VendorParam};

/// EDS `[IO_Info]` I/O Type Mask bits (`DeviceNet` Vol. 3 Ed. 1.16 Table 7-6.3).
const EDS_IO_POLL: u16 = 0x0001;
const EDS_IO_STROBE: u16 = 0x0002;
const EDS_IO_COS: u16 = 0x0004;
const EDS_IO_CYCLIC: u16 = 0x0008;
const EDS_IO_MULTICAST_POLL: u16 = 0x0010;

/// Maximum Bit-Strobe produced payload size (8 bytes, Vol. 3 §3-8).
const BIT_STROBE_MAX_PRODUCED_BYTES: u8 = 8;
/// Maximum Bit-Strobe consumed payload size (1 byte, Vol. 3 §3-8).
const BIT_STROBE_MAX_CONSUMED_BYTES: u8 = 1;

pub(crate) fn write_eds_body<W: fmt::Write>(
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

fn write_header<W: fmt::Write>(desc: &DeviceDescriptor<'_>, out: &mut W) -> Result<(), Error> {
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

fn write_file_section<W: fmt::Write>(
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

fn write_device_section<W: fmt::Write>(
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

fn write_device_classification_section<W: fmt::Write>(out: &mut W) -> Result<(), Error> {
    writeln!(out, "[Device Classification]")?;
    writeln!(out, "        Class1 = DeviceNet;")?;
    writeln!(out)?;
    Ok(())
}

struct DefaultIoIndices {
    poll_in: u16,
    poll_out: u16,
    strobe_in: u16,
    strobe_out: u16,
    effective_in: u16,
    effective_out: u16,
}

fn resolve_default_io_indices(desc: &DeviceDescriptor<'_>) -> DefaultIoIndices {
    let mut poll_in = 0u16;
    let mut poll_out = 0u16;
    let mut strobe_in = 0u16;
    let mut strobe_out = 0u16;
    let mut first_in = 0u16;
    let mut first_out = 0u16;
    let mut in_count = 0u16;
    let mut out_count = 0u16;

    desc.for_each_assembly(|asm| match asm.direction {
        IoDirection::Produced => {
            in_count = in_count.saturating_add(1);
            if first_in == 0 {
                first_in = in_count;
            }
            if desc.default_poll_input == Some(asm.instance) {
                poll_in = in_count;
            }
            if asm.byte_len <= BIT_STROBE_MAX_PRODUCED_BYTES
                && (strobe_in == 0 || desc.default_poll_input == Some(asm.instance))
            {
                strobe_in = in_count;
            }
        }
        IoDirection::Consumed => {
            out_count = out_count.saturating_add(1);
            if first_out == 0 {
                first_out = out_count;
            }
            if desc.default_poll_output == Some(asm.instance) {
                poll_out = out_count;
            }
            if asm.byte_len <= BIT_STROBE_MAX_CONSUMED_BYTES && strobe_out == 0 {
                strobe_out = out_count;
            }
        }
    });

    DefaultIoIndices {
        poll_in,
        poll_out,
        strobe_in,
        strobe_out,
        effective_in: if poll_in != 0 { poll_in } else { first_in },
        effective_out: if poll_out != 0 { poll_out } else { first_out },
    }
}

#[derive(Clone, Copy)]
enum EventAckMode {
    Acknowledged,
    Suppressed,
}

fn non_event_compatible_io_mask(mask: u16, ack_mode: EventAckMode) -> u16 {
    let mut compat = mask & (EDS_IO_POLL | EDS_IO_STROBE | EDS_IO_MULTICAST_POLL);
    let event = mask & (EDS_IO_COS | EDS_IO_CYCLIC);
    if matches!(ack_mode, EventAckMode::Suppressed) && event.count_ones() <= 1 {
        compat |= event;
    }
    compat
}

fn write_io_mode_headers<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    mask: u16,
    idx: &DefaultIoIndices,
    out: &mut W,
) -> Result<(), Error> {
    let default_mask = default_io_mask(mask);
    let ack_suppressed = desc.io_connections.contains(AllocationChoice::ACK_SUPPRESS);
    let ack_mode = if ack_suppressed {
        EventAckMode::Suppressed
    } else {
        EventAckMode::Acknowledged
    };
    let non_event_compat = non_event_compatible_io_mask(mask, ack_mode);

    writeln!(out, "[IO_Info]")?;
    writeln!(out, "        Default = 0x{default_mask:04X};")?;

    if mask & EDS_IO_POLL != 0 {
        writeln!(out, "        PollInfo =")?;
        writeln!(out, "                0x{non_event_compat:04X},")?;
        writeln!(out, "                {},", idx.poll_in)?;
        writeln!(out, "                {};", idx.poll_out)?;
    }

    if mask & EDS_IO_STROBE != 0 {
        writeln!(out, "        StrobeInfo =")?;
        writeln!(out, "                0x{non_event_compat:04X},")?;
        writeln!(out, "                {},", idx.strobe_in)?;
        writeln!(out, "                {};", idx.strobe_out)?;
    }

    if mask & EDS_IO_MULTICAST_POLL != 0 {
        writeln!(out, "        MulticastPollInfo =")?;
        writeln!(out, "                0x{non_event_compat:04X},")?;
        writeln!(out, "                {},", idx.effective_in)?;
        writeln!(out, "                {};", idx.effective_out)?;
    }

    if mask & EDS_IO_COS != 0 {
        let mut compat = mask & !EDS_IO_CYCLIC;
        if !ack_suppressed {
            compat &= !EDS_IO_POLL;
        }
        writeln!(out, "        COSInfo =")?;
        writeln!(out, "                0x{compat:04X},")?;
        writeln!(out, "                {},", idx.effective_in)?;
        writeln!(out, "                {};", idx.effective_out)?;
    }

    if mask & EDS_IO_CYCLIC != 0 {
        let mut compat = mask & !EDS_IO_COS;
        if !ack_suppressed {
            compat &= !EDS_IO_POLL;
        }
        writeln!(out, "        CyclicInfo =")?;
        writeln!(out, "                0x{compat:04X},")?;
        writeln!(out, "                {},", idx.effective_in)?;
        writeln!(out, "                {};", idx.effective_out)?;
    }
    Ok(())
}

fn write_io_info_section<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let mask = eds_io_mask(desc.io_connections);
    if mask == 0 {
        // Vol. 3 Ed. 1.16 §7-6: [IO_Info] is only emitted when at least one I/O connection exists.
        return Ok(());
    }
    let idx = resolve_default_io_indices(desc);
    write_io_mode_headers(desc, mask, &idx, out)?;

    let mut input_idx = 0u16;
    let mut write_err: Option<Error> = None;
    desc.for_each_assembly(|asm| {
        if write_err.is_some() || asm.direction != IoDirection::Produced {
            return;
        }
        input_idx = input_idx.saturating_add(1);
        let mut compat = mask;
        if asm.byte_len > BIT_STROBE_MAX_PRODUCED_BYTES {
            compat &= !EDS_IO_STROBE;
        }
        if let Err(err) = write_io_entry(out, "Input", input_idx, asm, compat) {
            write_err = Some(err);
        }
    });
    if let Some(err) = write_err {
        return Err(err);
    }

    let mut output_idx = 0u16;
    desc.for_each_assembly(|asm| {
        if write_err.is_some() || asm.direction != IoDirection::Consumed {
            return;
        }
        output_idx = output_idx.saturating_add(1);
        let mut compat = mask;
        if asm.byte_len > BIT_STROBE_MAX_CONSUMED_BYTES {
            compat &= !EDS_IO_STROBE;
        }
        if let Err(err) = write_io_entry(out, "Output", output_idx, asm, compat) {
            write_err = Some(err);
        }
    });
    if let Some(err) = write_err {
        return Err(err);
    }

    writeln!(out)?;
    Ok(())
}

fn write_io_entry<W: fmt::Write>(
    out: &mut W,
    prefix: &str,
    index: u16,
    asm: AssemblyDescriptor,
    compat_mask: u16,
) -> Result<(), Error> {
    writeln!(out)?;
    writeln!(out, "        {prefix}{index} =")?;
    writeln!(out, "                {},", asm.byte_len)?;
    writeln!(out, "                0,")?;
    writeln!(out, "                0x{compat_mask:04X},")?;
    write!(out, "                \"")?;
    write_assembly_name(out, asm)?;
    writeln!(out, "\",")?;
    writeln!(out, "                6,")?;
    writeln!(
        out,
        "                \"20 04 24 {:02X} 30 03\",",
        asm.instance
    )?;
    write!(out, "                \"")?;
    write_assembly_help(out, asm)?;
    writeln!(out, "\";")?;
    Ok(())
}

fn write_devicenet_class_section<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let yes_no = |flag: bool| if flag { "Yes" } else { "No" };
    writeln!(out, "[DeviceNet Class]")?;
    writeln!(out, "        Revision = 2;")?;
    writeln!(out, "        MaxInst = 1;")?;
    writeln!(out, "        Number_Of_Static_Instances = 1;")?;
    writeln!(out, "        Max_Number_Of_Dynamic_Instances = 0;")?;
    writeln!(out, "        Object_Name = \"DeviceNet Object\";")?;
    writeln!(out, "        Object_Class_Code = 0x03;")?;
    writeln!(out, "        Class_Attributes = 1, 2, 3;")?;
    if desc.exposes_switch_attributes() {
        writeln!(
            out,
            "        Instance_Attributes = 1, 2, 3, 4, 5, 6, 7, 8, 9;"
        )?;
    } else {
        writeln!(out, "        Instance_Attributes = 1, 2, 3, 4, 5;")?;
    }
    writeln!(out, "        Class_Services = 0x0E;")?;
    writeln!(out, "        Instance_Services = 0x0E, 0x10, 0x4B, 0x4C;")?;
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

fn write_vendor_class_sections<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let mut write_err: Option<Error> = None;
    desc.for_each_vendor_class(|class_id| {
        if write_err.is_some() {
            return;
        }
        let res = (|| -> Result<(), Error> {
            // CIP Vol. 1 Ed. 3.37 §7-3.6.1.2 Vendor Specific Object Class Section.
            writeln!(out, "[Class{class_id}_Vendor{}]", desc.identity.vendor_id)?;
            writeln!(out, "        Revision = 1;")?;
            writeln!(out, "        MaxInst = 1;")?;
            writeln!(out, "        Number_Of_Static_Instances = 1;")?;
            writeln!(out, "        Max_Number_Of_Dynamic_Instances = 0;")?;
            writeln!(
                out,
                "        Object_Name = \"Vendor Object 0x{class_id:02X}\";"
            )?;
            writeln!(out, "        Object_Class_Code = 0x{class_id:02X};")?;
            writeln!(out)?;
            Ok(())
        })();
        if let Err(err) = res {
            write_err = Some(err);
        }
    });
    if let Some(err) = write_err {
        return Err(err);
    }
    Ok(())
}

fn write_params_section<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    writeln!(out, "[ParamClass]")?;
    writeln!(out, "        Descriptor = 0x0000;")?;
    writeln!(out, "        CfgAssembly = 0;")?;
    writeln!(out)?;

    writeln!(out, "[Params]")?;
    let mut param_id = 1u16;
    write_devicenet_params(desc, &mut param_id, out)?;
    write_switch_params(desc, &mut param_id, out)?;
    write_supervisor_and_sensor_params(desc, &mut param_id, out)?;
    write_actuator_and_controller_params(desc, &mut param_id, out)?;
    write_vendor_params(desc, &mut param_id, out)?;
    writeln!(out)?;
    Ok(())
}

fn write_vendor_params<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    param_id: &mut u16,
    out: &mut W,
) -> Result<(), Error> {
    for param in desc.vendor_params {
        write_vendor_param(out, *param_id, param)?;
        *param_id = param_id
            .checked_add(1)
            .ok_or(Error::InvalidVendorParam { name: "param_id" })?;
    }
    Ok(())
}

fn write_vendor_param<W: fmt::Write>(
    out: &mut W,
    id: u16,
    param: &VendorParam<'_>,
) -> Result<(), Error> {
    let descriptor: u16 = if param.access.is_writable() {
        0x0000
    } else {
        0x0010
    };
    let (class, instance, attribute) = param.path;
    let path_bytes =
        epath_segment_len(class) + epath_segment_len(instance) + epath_segment_len(attribute);

    writeln!(out)?;
    writeln!(out, "        Param{id} =")?;
    writeln!(out, "                0,")?;
    write!(out, "                {path_bytes}, \"")?;
    write_epath_segment(out, 0x20, 0x21, class)?;
    out.write_char(' ')?;
    write_epath_segment(out, 0x24, 0x25, instance)?;
    out.write_char(' ')?;
    write_epath_segment(out, 0x30, 0x31, attribute)?;
    writeln!(out, "\",")?;
    writeln!(out, "                0x{descriptor:04X},")?;
    writeln!(out, "                0x{:02X},", param.cip_data_type)?;
    writeln!(out, "                {},", param.byte_len)?;
    writeln!(out, "                \"{}\",", param.name)?;
    writeln!(out, "                \"\",")?;
    writeln!(out, "                \"{}\",", param.help)?;
    writeln!(out, "                ,, {},", param.default_decimal)?;
    writeln!(out, "                ,,,,")?;
    writeln!(out, "                ,,,,")?;
    writeln!(out, "                ;")?;
    Ok(())
}

const fn epath_segment_len(value: u16) -> u8 {
    if value <= 0xFF { 2 } else { 3 }
}

fn write_epath_segment<W: fmt::Write>(
    out: &mut W,
    seg_8: u8,
    seg_16: u8,
    value: u16,
) -> Result<(), Error> {
    if let Ok(byte) = u8::try_from(value) {
        write!(out, "{seg_8:02X} {byte:02X}")?;
    } else {
        let [lo, hi] = value.to_le_bytes();
        write!(out, "{seg_16:02X} {lo:02X} {hi:02X}")?;
    }
    Ok(())
}

fn write_devicenet_params<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    param_id: &mut u16,
    out: &mut W,
) -> Result<(), Error> {
    write_scalar_param(
        out,
        *param_id,
        "20 03 24 01 30 01",
        setting_descriptor(desc.mac_setting),
        0xC6,
        1,
        "MAC ID",
        "DeviceNet node address (0..63)",
        "0",
        "63",
        desc.out_of_box_mac.get(),
    )?;
    *param_id += 1;

    let (min_baud, max_baud) = supported_baud_bounds(desc.supported_baud_rates);
    let baud_param_id = *param_id;
    write_scalar_param(
        out,
        baud_param_id,
        "20 03 24 01 30 02",
        setting_descriptor(desc.baud_setting),
        0xC6,
        1,
        "Baud Rate",
        "DeviceNet CAN bit rate",
        baud_code_str(min_baud),
        baud_code_str(max_baud),
        desc.default_baud_rate.as_u8(),
    )?;
    write_baud_enum(out, baud_param_id, desc.supported_baud_rates)?;
    *param_id += 1;

    let boi_desc = if desc.boi_access.is_writable() {
        0x0000
    } else {
        0x0010
    };
    let boi_param_id = *param_id;
    write_scalar_param(
        out,
        boi_param_id,
        "20 03 24 01 30 03",
        boi_desc,
        0xC1,
        1,
        "Bus-Off Interrupt",
        "Bus-Off behavior: 0=Hold, 1=Auto Reset",
        "0",
        "1",
        0,
    )?;
    writeln!(out, "        Enum{boi_param_id} =")?;
    writeln!(out, "                0, \"Hold\",")?;
    writeln!(out, "                1, \"Auto Reset\";")?;
    *param_id += 1;

    write_scalar_param(
        out,
        *param_id,
        "20 03 24 01 30 04",
        0x0000,
        0xC6,
        1,
        "Bus-Off Counter",
        "Bus-Off event counter (write resets to 0)",
        "0",
        "255",
        0,
    )?;
    *param_id += 1;
    Ok(())
}

fn write_switch_params<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    param_id: &mut u16,
    out: &mut W,
) -> Result<(), Error> {
    if !desc.exposes_switch_attributes() {
        return Ok(());
    }
    write_scalar_param(
        out,
        *param_id,
        "20 03 24 01 30 06",
        0x0030,
        0xC1,
        1,
        "MAC Switch Changed",
        "Latches 1 when MAC switch changes after power-up",
        "0",
        "1",
        0,
    )?;
    *param_id += 1;
    write_scalar_param(
        out,
        *param_id,
        "20 03 24 01 30 07",
        0x0030,
        0xC1,
        1,
        "Baud Switch Changed",
        "Latches 1 when Baud switch changes after power-up",
        "0",
        "1",
        0,
    )?;
    *param_id += 1;
    write_scalar_param(
        out,
        *param_id,
        "20 03 24 01 30 08",
        0x0030,
        0xC6,
        1,
        "MAC Switch Value",
        "Live rotary MAC switch reading",
        "0",
        "99",
        desc.out_of_box_mac.get(),
    )?;
    *param_id += 1;
    write_scalar_param(
        out,
        *param_id,
        "20 03 24 01 30 09",
        0x0030,
        0xC6,
        1,
        "Baud Switch Value",
        "Live rotary Baud switch reading",
        "0",
        "255",
        desc.default_baud_rate.as_u8(),
    )?;
    *param_id += 1;
    Ok(())
}

fn write_supervisor_and_sensor_params<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    param_id: &mut u16,
    out: &mut W,
) -> Result<(), Error> {
    write_scalar_param(
        out,
        *param_id,
        "20 30 24 01 30 0B",
        0x0030,
        0xC6,
        1,
        "Device Status",
        "S-Device Supervisor state (1..6)",
        "1",
        "6",
        2,
    )?;
    *param_id += 1;
    write_scalar_param(
        out,
        *param_id,
        "20 30 24 01 30 0C",
        0x0030,
        0xD1,
        1,
        "Exception Status",
        "S-Device Supervisor exception status bitmask",
        "0",
        "255",
        0,
    )?;
    *param_id += 1;

    for inst in 1..=desc.profile.sensors() {
        let (dt_name, val_name, path_dt, path_val) = match inst {
            1 => (
                "Flow Data Type",
                "Flow Value",
                "20 31 24 01 30 03",
                "20 31 24 01 30 06",
            ),
            2 => (
                "Press Data Type",
                "Press Value",
                "20 31 24 02 30 03",
                "20 31 24 02 30 06",
            ),
            _ => (
                "Temp Data Type",
                "Temp Value",
                "20 31 24 03 30 03",
                "20 31 24 03 30 06",
            ),
        };
        write_data_type_param(out, *param_id, path_dt, dt_name, desc.capabilities)?;
        *param_id += 1;
        write_scalar_param(
            out,
            *param_id,
            path_val,
            0x0030,
            0xC3,
            2,
            val_name,
            "Sensor measurement reading",
            "-32768",
            "32767",
            0,
        )?;
        *param_id += 1;
    }

    if desc.capabilities.supports_gas_calibration() {
        writeln!(out)?;
        writeln!(out, "        Param{} =", *param_id)?;
        writeln!(out, "                0,")?;
        writeln!(out, "                6, \"20 31 24 01 30 23\",")?;
        writeln!(out, "                0x0000,")?;
        writeln!(out, "                0xC7,")?;
        writeln!(out, "                2,")?;
        writeln!(out, "                \"Active Gas Inst\",")?;
        writeln!(out, "                \"\",")?;
        writeln!(
            out,
            "                \"Active S-Gas Calibration instance (1..{})\",",
            desc.gas_calibration_slots
        )?;
        writeln!(out, "                1, {}, 1,", desc.gas_calibration_slots)?;
        writeln!(out, "                ,,,,")?;
        writeln!(out, "                ,,,,")?;
        writeln!(out, "                ;")?;
        *param_id += 1;
    }
    Ok(())
}

fn write_actuator_and_controller_params<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    param_id: &mut u16,
    out: &mut W,
) -> Result<(), Error> {
    if desc.capabilities.supports_actuator() {
        write_data_type_param(
            out,
            *param_id,
            "20 32 24 01 30 03",
            "Actuator Data Type",
            desc.capabilities,
        )?;
        *param_id += 1;
        write_scalar_param(
            out,
            *param_id,
            "20 32 24 01 30 05",
            0x0000,
            0xC6,
            1,
            "Valve Override",
            "Actuator override mode (0..4)",
            "0",
            "4",
            0,
        )?;
        *param_id += 1;
    }

    // S-Single-Stage Controller (0x33/1) summary parameters (Attrs 8 & 9 prohibited).
    write_data_type_param(
        out,
        *param_id,
        "20 33 24 01 30 03",
        "Ctrl Data Type",
        desc.capabilities,
    )?;
    *param_id += 1;
    write_scalar_param(
        out,
        *param_id,
        "20 33 24 01 30 06",
        0x0000,
        0xC3,
        2,
        "Flow Setpoint",
        "Controller flow setpoint",
        "-32768",
        "32767",
        0,
    )?;
    *param_id += 1;
    write_scalar_param(
        out,
        *param_id,
        "20 33 24 01 30 07",
        0x0030,
        0xC3,
        2,
        "Process Variable",
        "Controller process variable readback",
        "-32768",
        "32767",
        0,
    )?;
    *param_id += 1;
    Ok(())
}

fn write_assembly_section<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let (max_inst, count) = desc.assembly_stats();
    writeln!(out, "[Assembly]")?;
    writeln!(out, "        Object_Name = \"Assembly Object\";")?;
    writeln!(out, "        Object_Class_Code = 0x04;")?;
    writeln!(out, "        Revision = 2;")?;
    writeln!(out, "        MaxInst = {max_inst};")?;
    writeln!(out, "        Number_Of_Static_Instances = {count};")?;
    writeln!(out, "        Max_Number_Of_Dynamic_Instances = 0;")?;

    let mut write_err: Option<Error> = None;
    desc.for_each_assembly(|asm| {
        if write_err.is_some() {
            return;
        }
        if let Err(err) = write_assembly_entry(out, asm) {
            write_err = Some(err);
        }
    });
    if let Some(err) = write_err {
        return Err(err);
    }
    Ok(())
}

fn write_assembly_entry<W: fmt::Write>(out: &mut W, asm: AssemblyDescriptor) -> Result<(), Error> {
    writeln!(out)?;
    writeln!(out, "        Assem{} =", asm.instance)?;
    write!(out, "                \"")?;
    write_assembly_name(out, asm)?;
    writeln!(out, "\",")?;
    writeln!(
        out,
        "                \"20 04 24 {:02X} 30 03\",",
        asm.instance
    )?;
    writeln!(out, "                {},", asm.byte_len)?;
    writeln!(out, "                0x0000,")?;
    writeln!(out, "                ,,")?;
    match asm.standard {
        Some(AssemblyLayout::Input2) => {
            writeln!(out, "                8, \"20 30 24 01 30 0C\",")?;
            writeln!(out, "                16, \"20 31 24 01 30 06\";")?;
        }
        Some(AssemblyLayout::Input6) => {
            writeln!(out, "                8, \"20 30 24 01 30 0C\",")?;
            writeln!(out, "                16, \"20 31 24 01 30 06\",")?;
            writeln!(out, "                16, \"20 33 24 01 30 06\",")?;
            writeln!(out, "                8, \"20 32 24 01 30 05\",")?;
            writeln!(out, "                16, \"20 32 24 01 30 06\";")?;
        }
        Some(AssemblyLayout::Input14) => {
            writeln!(out, "                8, \"20 30 24 01 30 0C\",")?;
            writeln!(out, "                32, \"20 31 24 01 30 06\";")?;
        }
        Some(AssemblyLayout::Input18) => {
            writeln!(out, "                8, \"20 30 24 01 30 0C\",")?;
            writeln!(out, "                32, \"20 31 24 01 30 06\",")?;
            writeln!(out, "                32, \"20 33 24 01 30 06\",")?;
            writeln!(out, "                8, \"20 32 24 01 30 05\",")?;
            writeln!(out, "                32, \"20 32 24 01 30 06\";")?;
        }
        Some(AssemblyLayout::Input21) => {
            writeln!(out, "                8, \"20 30 24 01 30 0C\",")?;
            writeln!(out, "                16, \"20 31 24 01 30 06\",")?;
            writeln!(out, "                16, \"20 31 24 02 30 06\",")?;
            writeln!(out, "                16, \"20 31 24 03 30 06\";")?;
        }
        Some(AssemblyLayout::Input23) => {
            writeln!(out, "                8, \"20 30 24 01 30 0C\",")?;
            writeln!(out, "                32, \"20 31 24 01 30 06\",")?;
            writeln!(out, "                32, \"20 31 24 02 30 06\",")?;
            writeln!(out, "                32, \"20 31 24 03 30 06\";")?;
        }
        Some(AssemblyLayout::Output7) => {
            writeln!(out, "                16, \"20 33 24 01 30 06\";")?;
        }
        Some(AssemblyLayout::Output8) => {
            writeln!(out, "                8, \"20 32 24 01 30 05\",")?;
            writeln!(out, "                16, \"20 33 24 01 30 06\";")?;
        }
        Some(AssemblyLayout::Output19) => {
            writeln!(out, "                32, \"20 33 24 01 30 06\";")?;
        }
        Some(AssemblyLayout::Output20) => {
            writeln!(out, "                8, \"20 32 24 01 30 05\",")?;
            writeln!(out, "                32, \"20 33 24 01 30 06\";")?;
        }
        _ => {
            let bits = u16::from(asm.byte_len) * 8;
            writeln!(out, "                {bits}, ;")?;
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "EDS ParamN entry format has fixed CIP Vol. 1 §7-3.6.6 fields"
)]
fn write_scalar_param<W: fmt::Write>(
    out: &mut W,
    id: u16,
    epath: &str,
    descriptor: u16,
    data_type: u8,
    byte_len: u8,
    name: &str,
    help: &str,
    min: &str,
    max: &str,
    default: u8,
) -> Result<(), Error> {
    writeln!(out)?;
    writeln!(out, "        Param{id} =")?;
    writeln!(out, "                0,")?;
    writeln!(out, "                6, \"{epath}\",")?;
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

fn write_data_type_param<W: fmt::Write>(
    out: &mut W,
    id: u16,
    epath: &str,
    name: &str,
    capabilities: DeviceCapabilities,
) -> Result<(), Error> {
    let supports_real = capabilities.supports_real();
    let descriptor = if supports_real { 0x0000 } else { 0x0010 };
    writeln!(out)?;
    writeln!(out, "        Param{id} =")?;
    writeln!(out, "                0,")?;
    writeln!(out, "                6, \"{epath}\",")?;
    writeln!(out, "                0x{descriptor:04X},")?;
    writeln!(out, "                0xC6,")?;
    writeln!(out, "                1,")?;
    writeln!(out, "                \"{name}\",")?;
    writeln!(out, "                \"\",")?;
    if supports_real {
        writeln!(
            out,
            "                \"Numeric format (195=INT, 202=REAL)\","
        )?;
    } else {
        writeln!(out, "                \"Numeric format (195=INT only)\",")?;
    }
    writeln!(out, "                ,, 195,")?;
    writeln!(out, "                ,,,,")?;
    writeln!(out, "                ,,,,")?;
    writeln!(out, "                ;")?;
    writeln!(out, "        Enum{id} =")?;
    if supports_real {
        writeln!(out, "                195, \"INT\",")?;
        writeln!(out, "                202, \"REAL\";")?;
    } else {
        writeln!(out, "                195, \"INT\";")?;
    }
    Ok(())
}

fn write_baud_enum<W: fmt::Write>(
    out: &mut W,
    param_id: u16,
    rates: crate::SupportedBaudRates,
) -> Result<(), Error> {
    let entries = [
        (BaudRate::Baud125k, "0, \"125 kbps\""),
        (BaudRate::Baud250k, "1, \"250 kbps\""),
        (BaudRate::Baud500k, "2, \"500 kbps\""),
    ];
    let mut total = 0usize;
    for (rate, _) in entries {
        if rates.supports(rate) {
            total += 1;
        }
    }
    writeln!(out, "        Enum{param_id} =")?;
    let mut emitted = 0usize;
    for (rate, line) in entries {
        if rates.supports(rate) {
            emitted += 1;
            let term = if emitted == total { ';' } else { ',' };
            writeln!(out, "                {line}{term}")?;
        }
    }
    Ok(())
}

fn write_assembly_name<W: fmt::Write>(out: &mut W, asm: AssemblyDescriptor) -> Result<(), Error> {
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

fn write_assembly_help<W: fmt::Write>(out: &mut W, asm: AssemblyDescriptor) -> Result<(), Error> {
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
