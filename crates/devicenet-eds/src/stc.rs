//! ODVA CT31.5-DN Statement of Conformance (`.stc`) baseline emitter.
//!
//! Matches `DNetCT.exe` (SHA-256 `292B98AB72CA007395309CE4D00B8CA9F337C9B9FFE4188F53943614E734C8E8`),
//! `dpo.dat` rev. `1.23` Profiles `026` (MFC) and `039` (EMFC), and `docs/ct31_5_emfc_catalog.json`.

use core::fmt;

use cip_semiconductor_objects::protocol::class_id;
use cip_semiconductor_objects::{DeviceCapabilities, ProfileKind};
use devicenet_core::classes;
use devicenet_core::protocol::{attr, service};
use devicenet_core::{BaudRate, IoDirection};

use crate::{DeviceDescriptor, Error, MIN_EXPLICIT_CAPACITY, TransportMode};

macro_rules! mark {
    ($flag:expr) => {
        if $flag { 'X' } else { ' ' }
    };
}

const STC_REV: &str = "1.26";
const TOOL_REV: &str = "CT31.5-DN";
const CIP_VOL1_ED: &str = "3.40";
const DNET_VOL3_ED: &str = "DeviceNet Vol 3, Ed 1.16";
const FRAG_ACK_TIMEOUT_MS: u16 = 1000;

pub(crate) fn write_stc_body<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    write_header_block(desc, out)?;
    write_identity_block(desc, out)?;
    write_message_router_block(desc, out)?;
    write_devicenet_block(desc, out)?;
    write_connection_blocks(desc, out)?;
    if desc.has_standard_class(classes::ACK_HANDLER.id) {
        write_ack_handler_block(out)?;
    }
    write_supervisor_block(desc, out)?;
    write_sensor_blocks(desc, out)?;
    if desc.has_standard_class(class_id::ACTUATOR) {
        write_actuator_block(desc, out)?;
    }
    write_controller_block(desc, out)?;
    if desc.has_standard_class(class_id::GAS_CALIBRATION) {
        write_gas_calibration_block(desc, out)?;
    }
    write_assembly_blocks(desc, out)?;
    writeln!(
        out,
        "[--------------------------------------------------------"
    )?;
    Ok(())
}

fn write_header_block<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let stc_name = desc.stc_name.unwrap_or(desc.product_name);
    let baud_kbps = match desc.default_baud_rate {
        BaudRate::Baud125k => 125u16,
        BaudRate::Baud250k => 250,
        BaudRate::Baud500k => 500,
    };
    writeln!(
        out,
        " StcRev Data |{STC_REV}|{TOOL_REV}|{stc_name}|{}| DevData |{}|0|0|{baud_kbps}|{}|X||DNet|",
        desc.identity.serial_number,
        desc.default_mac.get(),
        desc.reset_wait_ms,
    )?;
    writeln!(out, "[<00>]-------|{}||", desc.product_name)?;
    writeln!(
        out,
        "  General    |{CIP_VOL1_ED}|{DNET_VOL3_ED}||{}.{:03}|{}|{}|{}|",
        desc.identity.major_revision,
        desc.identity.minor_revision,
        desc.vendor_name,
        desc.identity.vendor_id,
        desc.identity.product_code,
    )?;

    let profile_code = desc.identity.device_type;
    let profile_name = match desc.profile {
        ProfileKind::Mfc => "Mass Flow Controller",
        ProfileKind::Emfc => "Enhanced Mass Flow Controller",
    };
    // dpo.dat's DevProfile lists possible CT test modules, even those disabled
    // for this product. Only the Message Router IAL lists active classes.
    write!(
        out,
        "  DevProfile |{profile_code}|{profile_name}|,04,05,06,15,16,43,48,49,50,51,52,55,243,244"
    )?;
    for class_id in desc.ordered_vendor_classes() {
        write!(out, ",{class_id}")?;
    }
    writeln!(out, "|")?;
    writeln!(out, "  PhysConf   || | | | |0|")?;
    writeln!(out, "  LEDs       |X|X| | | |")?;
    writeln!(
        out,
        "  MAC Set    |{}|{}| |{}|",
        mark!(desc.mac_setting.has_hardware_switch()),
        mark!(desc.mac_setting.is_software_settable()),
        desc.out_of_box_mac.get(),
    )?;
    writeln!(
        out,
        "  CRate Set  |{}|{}| |",
        mark!(desc.baud_setting.has_hardware_switch()),
        mark!(desc.baud_setting.is_software_settable()),
    )?;
    writeln!(
        out,
        "  CRate Sup  |{}|{}|{}|",
        mark!(desc.supported_baud_rates.supports(BaudRate::Baud125k)),
        mark!(desc.supported_baud_rates.supports(BaudRate::Baud250k)),
        mark!(desc.supported_baud_rates.supports(BaudRate::Baud500k)),
    )?;

    let (g2_server, g2_only_server, ucmm_grp3) = match desc.transport {
        TransportMode::Group2Only => (' ', 'X', ' '),
        TransportMode::Ucmm => ('X', ' ', 'X'),
    };
    writeln!(
        out,
        "  Net Behavi | |{g2_server}| |{g2_only_server}| | | | |"
    )?;

    let poll_in_id = desc.default_poll_input.unwrap_or(2);
    let poll_out_id = desc.default_poll_output.unwrap_or(7);
    writeln!(
        out,
        "  MsgGrp Imp | | |{ucmm_grp3}| | | |{class}|{poll_in_id}|{data}|{class}|{poll_out_id}|{data}|",
        class = classes::ASSEMBLY.id,
        data = attr::assembly::DATA,
    )?;

    write_header_frag_and_safety(desc, out)
}

fn write_header_frag_and_safety<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    // DNetCT.exe (VA 0x004efd25 / 0x00501011):
    //   slot 0: 0 = Fragmented Explicit Implemented (explicit_capacity > 7), 1 = Not Implemented
    //   slot 1: Fragmentation ACK timeout in ms (1000 when fragmented, 0 otherwise)
    //   slots 2..=5: Consumption target (16=0x10 Set_Attribute_Single, 1=Identity, 1=Inst 1, 7=ProdName)
    //   slots 6..=9: Production target  (14=0x0E Get_Attribute_Single, 1=Identity, 1=Inst 1, 7=ProdName)
    let explicit_fragmented = desc.explicit_capacity > MIN_EXPLICIT_CAPACITY;
    let frag_flag = u8::from(!explicit_fragmented);
    let ack_timeout = if explicit_fragmented {
        FRAG_ACK_TIMEOUT_MS
    } else {
        0
    };
    writeln!(
        out,
        "  Frag Impl  |{frag_flag}|{ack_timeout}|{}|{class}|1|{name}|{}|{class}|1|{name}|",
        service::SET_ATTRIBUTE_SINGLE,
        service::GET_ATTRIBUTE_SINGLE,
        class = classes::IDENTITY.id,
        name = attr::identity::PRODUCT_NAME,
    )?;

    let out_len = desc
        .default_poll_output
        .and_then(|id| desc.find_assembly(id, IoDirection::Consumed))
        .map_or(0u8, |asm| asm.byte_len);
    write!(out, "  IO On Data |")?;
    write_zero_hex_bytes(out, out_len)?;
    writeln!(out, "|")?;
    write!(out, "  IO Off Dat |")?;
    write_zero_hex_bytes(out, out_len)?;
    writeln!(out, "|")?;
    writeln!(
        out,
        "  Safety Data| | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | |"
    )?;
    writeln!(out, "  Reserved   | |")?;
    writeln!(out, "  Safety IO  |||||||||||||||||||||||||||||||||||")?;
    writeln!(out, "  Safety Cfg |||||||||||| | | | |||2|")?;
    writeln!(
        out,
        "  Password   |00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00|"
    )?;
    writeln!(out, "  Reserved   | |")?;
    Ok(())
}

fn write_block_id<W: fmt::Write>(out: &mut W, id: u16, suffix: &str) -> Result<(), Error> {
    writeln!(
        out,
        "[<{id:02}{suffix}>]--------------------------------------------------"
    )?;
    Ok(())
}

fn write_identity_block<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    write_block_id(out, classes::IDENTITY.id, "")?;
    writeln!(out, "  CAG        |X|X|X| | | | | | |")?;
    writeln!(out, "  CAS        | | | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | | | |")?;
    writeln!(out, "  CS         | | |X| | | | | | | | | |")?;
    writeln!(out, "  CSP        | | | | | | | | | | | | |")?;
    writeln!(
        out,
        "  IAG        |X|X|X|X|X|X|X| | | | | | | | | | | | | | | | | |"
    )?;
    writeln!(
        out,
        "  IAS        | | | | | | | | | | | | | | | | | | | | | | | | |"
    )?;
    writeln!(
        out,
        "  IAL        | =({})| =({})| =({})| =({}.{:03})| | | =({})| | | | | | | | | | | | | | | | | |",
        desc.identity.vendor_id,
        desc.identity.device_type,
        desc.identity.product_code,
        desc.identity.major_revision,
        desc.identity.minor_revision,
        desc.product_name,
    )?;
    writeln!(out, "  IS         |X|X|X| | | | | | | | | |")?;
    writeln!(out, "  ISP        | |0,1| | | | | | | | | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    Ok(())
}

fn write_message_router_block<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    // DNetCT.exe .data 0x86a188..0x86a1c4:
    //   IS slot 0 = Get_Attributes_All (0x01)
    //   IS slot 1 = Get_Attribute_Single (0x0E)
    //   IS slot 2 = Multiple_Service_Packet (0x0A)
    //   IS slot 3 = Send_Receive_Fragment (0x0B)
    write_block_id(out, classes::MESSAGE_ROUTER.id, "")?;
    writeln!(out, "  CAG        |X|X|X| | | | | | |")?;
    writeln!(out, "  CAS        | | | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | | | |")?;
    writeln!(out, "  CS         | |X| | | | | | | | | | |")?;
    writeln!(out, "  CSP        | | | | | | | | | | | | |")?;
    writeln!(out, "  IAG        |X|X| | |")?;
    writeln!(out, "  IAS        | | | | |")?;
    write!(out, "  IAL        | =(")?;
    for (index, id) in desc.class_ids().enumerate() {
        if index != 0 {
            out.write_char(',')?;
        }
        write!(out, "{id}")?;
    }
    writeln!(out, ")| | | |")?;
    let msp_mark = mark!(desc.multiple_service_packet.is_supported());
    writeln!(out, "  IS         | |X|{msp_mark}| | | | | | | | | |")?;
    writeln!(out, "  ISP        | | | | | | | | | | | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    Ok(())
}

fn write_devicenet_block<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let sw = desc.exposes_switch_attributes();
    let sw_mark = mark!(sw);
    write_block_id(out, classes::DEVICENET.id, "")?;
    writeln!(out, "  CAG        |X|X|X| | | | |")?;
    writeln!(out, "  CAS        | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | |")?;
    writeln!(out, "  CS         |X|")?;
    writeln!(out, "  CSP        | |")?;
    // Attrs 1..=5 always supported; Attrs 6..=9 required when hardware switches can differ
    // from online address/baud (CT31.5 CDNObjTest 0x05042d..0x0504ae).
    writeln!(
        out,
        "  IAG        |X|X|X|X|X|{sw_mark}|{sw_mark}|{sw_mark}|{sw_mark}| | | | |"
    )?;
    writeln!(
        out,
        "  IAS        |{}|{}|{}|X| | | | | | | | | |",
        mark!(desc.mac_setting.is_software_settable()),
        mark!(desc.baud_setting.is_software_settable()),
        mark!(desc.boi_access.is_writable()),
    )?;
    if sw {
        writeln!(
            out,
            "  IAL        | | | | | | | | =(0..99)| =(0..9)| | | | |"
        )?;
    } else {
        writeln!(out, "  IAL        | | | | | | | | | | | | | |")?;
    }
    writeln!(out, "  IS         |X|X|X|X| | |")?;
    writeln!(out, "  ISP        | | | | | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    Ok(())
}

fn write_connection_blocks<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let explicit_conns = match desc.transport {
        TransportMode::Group2Only => 1u8,
        TransportMode::Ucmm => 2,
    };

    // [<05a>]: Explicit Messaging Connection (Instance 1, plus Instance 6 under UCMM).
    // CSP/ISP Reset (0x05) & Apply_Attributes (0x0D) left unchecked per CT31.5 0x046576.
    write_block_id(out, classes::CONNECTION.id, "a")?;
    writeln!(out, "  CAG        |X|X|X| | | | | | |")?;
    writeln!(out, "  CAS        | | | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | | | |")?;
    writeln!(out, "  CS         | | | | | | | | | | | | |")?;
    writeln!(out, "  CSP        | | | | | | | | | | | | |")?;
    writeln!(out, "  IAG        |X|X|X|X|X|X|X|X|X|X|X|X|X|X|X| | |")?;
    writeln!(out, "  IAS        | | | | | | | | |X|X| | | | | | | |")?;
    writeln!(
        out,
        "  IAL        | | | | | | | =({})| =({})| | | | | | | | | |",
        desc.explicit_capacity, desc.explicit_capacity
    )?;
    writeln!(out, "  IS         | |X| |X|X|")?;
    writeln!(out, "  ISP        | | | | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    writeln!(out, "  OPT        |X| | |X| | | |X|")?;
    writeln!(out, "  OPT        |{explicit_conns}|0|{explicit_conns}|")?;

    // [<05b>]: Predefined I/O Connection (Instance 2..=5).
    write_block_id(out, classes::CONNECTION.id, "b")?;
    writeln!(out, "  CAG        |X|X|X| | | | | | |")?;
    writeln!(out, "  CAS        | | | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | | | |")?;
    writeln!(out, "  CS         | | | | | | | | | | | | |")?;
    writeln!(out, "  CSP        | | | | | | | | | | | | |")?;
    writeln!(out, "  IAG        |X|X|X|X|X|X|X|X|X|X|X|X|X|X|X| | |")?;
    writeln!(out, "  IAS        | | | | | | | | |X|X| |X| |X|X| | |")?;
    writeln!(
        out,
        "  IAL        | | | | | | | =(0..{})| =(0..{})| | | | | | | | | |",
        desc.io_capacity, desc.io_capacity
    )?;
    writeln!(out, "  IS         | |X| |X|X|")?;
    writeln!(out, "  ISP        | | | | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    writeln!(out, "  OPT        |X| | |X| | |X| |")?;
    writeln!(out, "  OPT        |1|0|1|")?;
    Ok(())
}

fn write_ack_handler_block<W: fmt::Write>(out: &mut W) -> Result<(), Error> {
    // Class 0x2B (43) Acknowledge Handler (CIP Vol. 1 §5A-31, CT31.5 CAckObjTest 0x009e80).
    write_block_id(out, classes::ACK_HANDLER.id, "")?;
    writeln!(out, "  CAG        |X|X|X| | | | | | |")?;
    writeln!(out, "  CAS        | | | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | | | |")?;
    writeln!(out, "  CS         |X|")?;
    writeln!(out, "  CSP        | |")?;
    writeln!(out, "  IAG        |X|X|X| | |X|X|")?;
    writeln!(out, "  IAS        |X|X| | | | | |")?;
    writeln!(out, "  IAL        | =(16)| | | | | | |")?;
    writeln!(out, "  IS         |X|X|")?;
    writeln!(out, "  ISP        | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    writeln!(out, "  OPT        |1|")?;
    Ok(())
}

fn write_supervisor_block<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let ext = mark!(desc.capabilities.supports_extended_exception());
    write_block_id(out, class_id::SUPERVISOR, "a")?;
    writeln!(out, "  CAG        |X|X|X| | | | | |")?;
    writeln!(out, "  CAS        | | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | | |")?;
    writeln!(out, "  CS         |X|")?;
    writeln!(out, "  CSP        | |")?;
    // Attrs 3..12 mandatory; Attrs 13 & 14 gated on EXTENDED_EXCEPTION; Attrs 15 & 16 enable flags.
    writeln!(
        out,
        "  IAG        | | |X|X|X|X|X|X|X|X|X|X|{ext}|{ext}|X|X| | | | | | | | | | |"
    )?;
    writeln!(
        out,
        "  IAS        | | | | | | | | | | | | | | |X|X| | | | | | | | | | |"
    )?;
    writeln!(
        out,
        "  IAL        | | | | | | | | | | | | | | | | | | | | | | | | | | |"
    )?;
    writeln!(out, "  IS         |X|X|X|X|X|X|X|X|")?;
    writeln!(out, "  ISP        | | | | | | | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    writeln!(out, "  OPT        |1|")?;
    Ok(())
}

fn write_sensor_blocks<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let dt_range = data_type_range(desc.capabilities);
    let has_gas = desc.has_standard_class(class_id::GAS_CALIBRATION);
    let gas_mark = mark!(has_gas);

    // [<49b>]: S-Analog Sensor Instance 1 (Flow, Subclass 01 = FlowDiagnostics).
    write_block_id(out, class_id::SENSOR, "b")?;
    writeln!(out, "  CAG        |X|X|X| | | | | | |")?;
    writeln!(out, "  CAS        | | | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | | | |")?;
    writeln!(out, "  CS         |X|")?;
    writeln!(out, "  CSP        | |")?;
    writeln!(
        out,
        "  IAG        | | |X|X|X|X|X|X|X|X| | | | | | | | | | | | | | | | | | | | | | | | |{gas_mark}| | | | |X|"
    )?;
    writeln!(
        out,
        "  IAS        | | |X|X| | | |X|X| | | | | | | | | | | | | | | | | | | | | | | | | |{gas_mark}| | | | | |"
    )?;
    write!(
        out,
        "  IAL        | | | {dt_range}| | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | |"
    )?;
    if has_gas {
        write!(out, " =(")?;
        write_sequence_1_to(out, desc.gas_calibration_slots)?;
        write!(out, ")|")?;
    } else {
        write!(out, " |")?;
    }
    writeln!(out, " | | | | =(1)|")?;
    writeln!(out, "  IS         |X|X|X|X|")?;
    writeln!(out, "  ISP        | | | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    writeln!(out, "  OPT        |1|")?;

    // [<49a>]: EMFC upstream Pressure (2) & Temperature (3) sensors (no FlowDiagnostics subclass).
    if matches!(desc.profile, ProfileKind::Emfc) {
        write_block_id(out, class_id::SENSOR, "a")?;
        writeln!(out, "  CAG        |X|X|X| | | | | | |")?;
        writeln!(out, "  CAS        | | | | | | | | | |")?;
        writeln!(out, "  CAL        | | | | | | | | | |")?;
        writeln!(out, "  CS         |X|")?;
        writeln!(out, "  CSP        | |")?;
        writeln!(
            out,
            "  IAG        | | |X|X|X|X|X|X|X|X| | | | | | | | | | | | | | | | | | | | | | | | |{gas_mark}| | | |"
        )?;
        writeln!(
            out,
            "  IAS        | | |X|X| | | |X|X| | | | | | | | | | | | | | | | | | | | | | | | | |{gas_mark}| | | |"
        )?;
        write!(
            out,
            "  IAL        | | | {dt_range}| | | | | | | | | | | | | | | | | | | | | | | | | | | | | | | |"
        )?;
        if has_gas {
            write!(out, " =(0)|")?;
        } else {
            write!(out, " |")?;
        }
        writeln!(out, " | | |")?;
        writeln!(out, "  IS         |X|X|X|X|")?;
        writeln!(out, "  ISP        | | | | |")?;
        writeln!(out, "  VSA        | |")?;
        writeln!(out, "  OPT        | | |")?;
        writeln!(out, "  OPT        |2,3|")?;
    }
    Ok(())
}

fn write_actuator_block<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let dt_range = data_type_range(desc.capabilities);
    write_block_id(out, class_id::ACTUATOR, "a")?;
    writeln!(out, "  CAG        |X|X|X| | | | | |")?;
    writeln!(out, "  CAS        | | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | | |")?;
    writeln!(out, "  CS         |X|")?;
    writeln!(out, "  CSP        | |")?;
    writeln!(
        out,
        "  IAG        | | |X|X|X|X|X|X|X| | | | | | | | | | | |X| | |"
    )?;
    writeln!(
        out,
        "  IAS        | | |X|X|X|X| |X|X| | | | | | | | | | | |X| | |"
    )?;
    writeln!(
        out,
        "  IAL        | | | {dt_range}| | | | | | | | | | | | | | | | | | | | |"
    )?;
    writeln!(out, "  IS         |X|X|")?;
    writeln!(out, "  ISP        | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    writeln!(out, "  OPT        |1|")?;
    Ok(())
}

fn write_controller_block<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    let dt_range = data_type_range(desc.capabilities);
    write_block_id(out, class_id::CONTROLLER, "a")?;
    writeln!(out, "  CAG        |X|X|X| | | | | |")?;
    writeln!(out, "  CAS        | | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | | |")?;
    writeln!(out, "  CS         |X|")?;
    writeln!(out, "  CSP        | |")?;
    // CIP Vol. 1 Ed. 3.37 Tables 6-29.13 and 6-39.14: Process Variable
    // is inaccessible over the network on MFC and implemented read-only on EMFC.
    let pv = mark!(desc.profile.supports_process_variable());
    // Vol. 1 §6-39.9.5 Table 6-39.14 / CT31.5 0x3ba6d8:
    // Attr 8 (CV Data Type, index 7), Attr 9 (Control Variable, index 8),
    // Attr 17 (Safe State, index 16), and Attr 18 (Safe Value, index 17) remain blank;
    // Attrs 13..=16 (tracking alarm/warning) and Attr 19 (Ramp_Rate) are gettable/settable.
    writeln!(
        out,
        "  IAG        | | |X|X|X|X|{pv}| | |X|X|X|X|X|X|X| | |X| |"
    )?;
    writeln!(
        out,
        "  IAS        | | |X|X|X|X| | | | |X|X|X|X|X|X| | |X| |"
    )?;
    writeln!(
        out,
        "  IAL        | | | {dt_range}| | | | | | | | | | | | | | | | | |"
    )?;
    writeln!(out, "  IS         |X|X|")?;
    writeln!(out, "  ISP        | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    writeln!(out, "  OPT        |1|")?;
    Ok(())
}

fn write_gas_calibration_block<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    write_block_id(out, class_id::GAS_CALIBRATION, "b")?;
    writeln!(out, "  CAG        |X|X|X| | | | | |")?;
    writeln!(out, "  CAS        | | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | | |")?;
    // Class services: Get_Attribute_Single + Get_All_Instances (0x4B).
    writeln!(out, "  CS         |X|X|")?;
    writeln!(out, "  CSP        | | |")?;
    writeln!(out, "  IAG        | | |X|X|X|X|X|X|X|X|X|X|X|")?;
    writeln!(out, "  IAS        | | | | |X|X|X| | | | | | |")?;
    writeln!(out, "  IAL        | | | | | | | | | | | | | =(1)|")?;
    writeln!(out, "  IS         |X|X|")?;
    writeln!(out, "  ISP        | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    write!(out, "  OPT        |")?;
    write_sequence_1_to(out, desc.gas_calibration_slots)?;
    writeln!(out, "|")?;
    Ok(())
}

fn write_assembly_blocks<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    out: &mut W,
) -> Result<(), Error> {
    // [<04a>]: Input (device-produced) assemblies.
    write_block_id(out, classes::ASSEMBLY.id, "a")?;
    writeln!(out, "  CAG        |X|X|X| | | | | | |")?;
    writeln!(out, "  CAS        | | | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | | | |")?;
    writeln!(out, "  CS         | | |X| | | | | | | | | |")?;
    writeln!(out, "  CSP        | | | | | | | | | | | | |")?;
    writeln!(out, "  IAG        | | |X|X| |")?;
    writeln!(out, "  IAS        | | | | | |")?;
    writeln!(out, "  IAL        | | | | | |")?;
    writeln!(out, "  IS         | |X| | | | | | | | |")?;
    writeln!(out, "  ISP        | | | | | | | | | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    write!(out, "  OPT        |")?;
    write_assembly_id_list(desc, IoDirection::Produced, out)?;
    writeln!(out, "|")?;

    // [<04b>]: Output (device-consumed) assemblies.
    write_block_id(out, classes::ASSEMBLY.id, "b")?;
    writeln!(out, "  CAG        |X|X|X| | | | | | |")?;
    writeln!(out, "  CAS        | | | | | | | | | |")?;
    writeln!(out, "  CAL        | | | | | | | | | |")?;
    writeln!(out, "  CS         | | |X| | | | | | | | | |")?;
    writeln!(out, "  CSP        | | | | | | | | | | | | |")?;
    writeln!(out, "  IAG        | | |X|X| |")?;
    writeln!(out, "  IAS        | | |X| | |")?;
    writeln!(out, "  IAL        | | | | | |")?;
    writeln!(out, "  IS         | |X|X| | | | | | | |")?;
    writeln!(out, "  ISP        | | | | | | | | | | |")?;
    writeln!(out, "  VSA        | |")?;
    writeln!(out, "  OPT        | | |")?;
    write!(out, "  OPT        |")?;
    write_assembly_id_list(desc, IoDirection::Consumed, out)?;
    writeln!(out, "|")?;
    Ok(())
}

fn write_assembly_id_list<W: fmt::Write>(
    desc: &DeviceDescriptor<'_>,
    direction: IoDirection,
    out: &mut W,
) -> Result<(), Error> {
    let mut first = true;
    let mut write_err: Option<Error> = None;
    desc.for_each_assembly(|asm| {
        if write_err.is_some() || asm.direction != direction {
            return;
        }
        if !first && let Err(err) = out.write_char(',') {
            write_err = Some(err.into());
            return;
        }
        first = false;
        if let Err(err) = write!(out, "{}", asm.instance) {
            write_err = Some(err.into());
        }
    });
    if let Some(err) = write_err {
        return Err(err);
    }
    Ok(())
}

fn write_sequence_1_to<W: fmt::Write>(out: &mut W, count: u16) -> Result<(), Error> {
    for i in 1..=count {
        if i > 1 {
            out.write_char(',')?;
        }
        write!(out, "{i}")?;
    }
    Ok(())
}

fn write_zero_hex_bytes<W: fmt::Write>(out: &mut W, count: u8) -> Result<(), Error> {
    if count == 0 {
        out.write_char(' ')?;
        return Ok(());
    }
    for i in 0..count {
        if i > 0 {
            out.write_char(' ')?;
        }
        out.write_str("00")?;
    }
    Ok(())
}

const fn data_type_range(capabilities: DeviceCapabilities) -> &'static str {
    if capabilities.supports_real() {
        "=(195,202)"
    } else {
        "=(195)"
    }
}
