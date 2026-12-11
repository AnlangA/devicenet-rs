//! Integration tests for `devicenet-eds` (EDS Vol. 3 Ch. 7 & CT31.5-DN STC generation).
//!
//! Works under both `--no-default-features` (streaming via `core::fmt::Write`) and
//! `--all-features` (`alloc` convenience helpers `generate_eds` / `generate_stc_baseline`).

use cip_semiconductor_objects::protocol::assembly as semi_assembly;
use cip_semiconductor_objects::{DeviceCapabilities, ProfileKind, VendorAssemblySpec};
use devicenet_core::protocol::AllocationChoice;
use devicenet_core::{BaudRate, Identity, IoDirection, MacId};
use devicenet_eds::{
    BoiAccess, DEVICE_TYPE_EMFC, DEVICE_TYPE_MFC, DeviceDescriptor, Error, FileMetadata,
    MultipleServiceSupport, ParamAccess, SettingMechanism, SupportedBaudRates, TransportMode,
    VendorParam, write_eds, write_stc_baseline,
};

fn render_eds(desc: &DeviceDescriptor<'_>) -> Result<String, Error> {
    let mut out = String::new();
    write_eds(desc, &mut out)?;
    Ok(out)
}

fn render_stc(desc: &DeviceDescriptor<'_>) -> Result<String, Error> {
    let mut out = String::new();
    write_stc_baseline(desc, &mut out)?;
    Ok(out)
}

fn emfc_identity() -> Identity {
    Identity {
        vendor_id: 1813,
        device_type: DEVICE_TYPE_EMFC,
        product_code: 115,
        major_revision: 1,
        minor_revision: 1,
        serial_number: 1_796_000_000,
    }
}

fn mfc_identity() -> Identity {
    Identity {
        vendor_id: 1813,
        device_type: DEVICE_TYPE_MFC,
        product_code: 100,
        major_revision: 1,
        minor_revision: 1,
        serial_number: 1_793_973_136,
    }
}

/// Extracts `(direction, byte_len, compat_mask, instance)` tuples from EDS `[IO_Info]`.
fn parse_eds_io_entries(eds: &str) -> Vec<(IoDirection, u8, u16, u16)> {
    let mut in_io_info = false;
    let mut cur_dir: Option<IoDirection> = None;
    let mut fields: Vec<String> = Vec::new();
    let mut out = Vec::new();

    for raw_line in eds.lines() {
        let line = raw_line.split('$').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_io_info = line == "[IO_Info]";
            cur_dir = None;
            fields.clear();
            continue;
        }
        if !in_io_info {
            continue;
        }
        if let Some((lhs, _)) = line.split_once('=') {
            let key = lhs.trim();
            if let Some(rest) = key.strip_prefix("Input")
                && rest.chars().all(|c| c.is_ascii_digit())
            {
                cur_dir = Some(IoDirection::Produced);
                fields.clear();
            } else if let Some(rest) = key.strip_prefix("Output")
                && rest.chars().all(|c| c.is_ascii_digit())
            {
                cur_dir = Some(IoDirection::Consumed);
                fields.clear();
            } else {
                cur_dir = None;
                fields.clear();
            }
            continue;
        }
        if let Some(dir) = cur_dir {
            let ended = line.ends_with(';');
            let cleaned = line.trim_end_matches(';').trim_end_matches(',').trim();
            fields.push(cleaned.to_owned());
            if ended {
                let [len_s, _sig, mask_s, _name, path_len_s, path_s, ..] = fields.as_slice() else {
                    panic!("IO_Info entry must have at least 7 fields: {fields:?}");
                };
                let byte_len: u8 = len_s.parse().expect("valid byte length");
                let compat_hex = mask_s.strip_prefix("0x").expect("compat mask 0x-prefixed");
                let compat = u16::from_str_radix(compat_hex, 16).expect("valid hex mask");
                let path_len: usize = path_len_s.parse().expect("valid path length");
                let path = path_s.trim_matches('"');
                let bytes: Vec<u8> = path
                    .split_whitespace()
                    .map(|tok| u8::from_str_radix(tok, 16).expect("valid hex byte"))
                    .collect();
                assert_eq!(bytes.len(), path_len, "path byte count must match field 5");
                let [b0, b1, b2, inst, b4, b5] = bytes.as_slice() else {
                    panic!("expected 6-byte assembly EPATH, got {path}");
                };
                assert_eq!(
                    (*b0, *b1, *b2, *b4, *b5),
                    (0x20, 0x04, 0x24, 0x30, 0x03),
                    "assembly EPATH must target Class 0x04 Attr 3: {path}"
                );
                out.push((dir, byte_len, compat, u16::from(*inst)));
                cur_dir = None;
                fields.clear();
            }
        }
    }
    out
}

/// Finds a specific key's pipe-delimited cells inside a named CT31.5 `.stc` block (`"03"`, `"51a"`, etc.).
fn stc_block_fields<'a>(stc: &'a str, block_id: &str, key: &str) -> Option<Vec<&'a str>> {
    let header_prefix = format!("[<{block_id}>]");
    let mut in_block = false;
    let mut last_match = None;
    for line in stc.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("[<") {
            in_block = trimmed.starts_with(&header_prefix);
            continue;
        }
        if trimmed.starts_with("[---") {
            in_block = false;
            continue;
        }
        if in_block
            && let Some((k, rest)) = trimmed.split_once('|')
            && k.trim() == key
        {
            let mut cells: Vec<&str> = rest.split('|').map(str::trim).collect();
            if cells.last() == Some(&"") {
                cells.pop();
            }
            last_match = Some(cells);
        }
    }
    last_match
}

fn full_emfc_descriptor() -> DeviceDescriptor<'static> {
    DeviceDescriptor::emfc(
        emfc_identity(),
        "DP-6000-D",
        "Shenzhen Blue Dynamics Precision Co., Ltd.",
        DeviceCapabilities::emfc().with_real(),
    )
    .with_catalog("DP-6004-NC-VS-DS")
    .with_stc_name("h06_emfc")
    .with_default_mac(MacId::new(2).expect("valid MAC"))
    .with_default_baud_rate(BaudRate::Baud500k)
    .with_explicit_capacity(64)
    .with_io_capacity(16)
    .with_gas_calibration_slots(5)
    .with_file_metadata(FileMetadata {
        desc_text: "BD_H06 Enhanced Mass Flow Controller EDS",
        create_date: "12-02-2026",
        create_time: "00:00:00",
        mod_date: "12-02-2026",
        mod_time: "00:00:00",
        eds_major: 1,
        eds_minor: 1,
        home_url: Some("https://example.com/dp6000"),
    })
}

#[test]
fn emfc_full_profile_eds_matches_vol3_ch7_and_canonical_sizes() {
    // CIP Vol. 1 Ed. 3.37 §6-39 & DeviceNet Vol. 3 Ed. 1.16 Ch. 7.
    let eds = render_eds(&full_emfc_descriptor()).expect("valid EMFC EDS");

    for section in [
        "[File]",
        "[Device]",
        "[Device Classification]",
        "[IO_Info]",
        "[DeviceNet Class]",
        "[ParamClass]",
        "[Params]",
        "[Assembly]",
    ] {
        assert!(eds.contains(section), "EDS missing section {section}");
    }
    assert!(eds.contains("VendCode = 1813;"), "EDS VendCode");
    assert!(eds.contains("ProdType = 39;"), "EDS ProdType");
    assert!(
        eds.contains("ProdTypeStr = \"Mass Flow Controller, Enhanced\";"),
        "EDS ProdTypeStr"
    );
    assert!(eds.contains("ProdCode = 115;"), "EDS ProdCode");
    assert!(eds.contains("MajRev = 1;"), "EDS MajRev");
    assert!(eds.contains("MinRev = 1;"), "EDS MinRev");
    assert!(eds.contains("ProdName = \"DP-6000-D\";"), "EDS ProdName");
    assert!(
        eds.contains("Catalog = \"DP-6004-NC-VS-DS\";"),
        "EDS Catalog"
    );
    assert!(
        eds.contains("HomeURL = \"https://example.com/dp6000\";"),
        "EDS HomeURL"
    );
    assert!(
        eds.contains("Instance_Attributes = 1, 2, 3, 4, 5, 6, 7, 8, 9;"),
        "EDS DeviceNet Class must include switch attrs 6..=9"
    );
    assert!(
        eds.contains("Number_Of_Static_Instances = 10;"),
        "EMFC + REAL has 10 standard assemblies"
    );
    assert!(eds.contains("MaxInst = 23;"), "EMFC + REAL MaxInst is 23");

    let io_entries = parse_eds_io_entries(&eds);
    let expected: &[(IoDirection, u16)] = &[
        (IoDirection::Produced, 2),
        (IoDirection::Produced, 6),
        (IoDirection::Produced, 14),
        (IoDirection::Produced, 18),
        (IoDirection::Produced, 21),
        (IoDirection::Produced, 23),
        (IoDirection::Consumed, 7),
        (IoDirection::Consumed, 8),
        (IoDirection::Consumed, 19),
        (IoDirection::Consumed, 20),
    ];
    assert_eq!(
        io_entries.len(),
        expected.len(),
        "EMFC + REAL must emit 10 IO_Info entries"
    );
    for (&(dir, byte_len, compat, inst), &(exp_dir, exp_inst)) in
        io_entries.iter().zip(expected.iter())
    {
        assert_eq!(dir, exp_dir, "direction mismatch for Assembly {inst}");
        assert_eq!(inst, exp_inst, "instance order mismatch");
        assert_eq!(
            Some(usize::from(byte_len)),
            semi_assembly::standard_size(inst),
            "byte length for Assembly {inst} must match cip-semiconductor-objects table"
        );
        assert_eq!(compat, 0x0001, "Poll-only compat mask");
    }
}

#[test]
fn emfc_full_profile_stc_matches_ct31_5_rules_and_dpo_profile_039() {
    // CT31.5-DN dpo.dat Profile 039 & docs/ct31_5_emfc_catalog.json.
    let stc = render_stc(&full_emfc_descriptor()).expect("valid EMFC STC");

    assert!(
        stc.starts_with(
            " StcRev Data |1.26|CT31.5-DN|h06_emfc|1796000000| DevData |2|0|0|500|15000|X||DNet|"
        ),
        "STC header mismatch"
    );
    assert!(
        stc.contains("General    |3.40|DeviceNet Vol 3, Ed 1.16|"),
        "STC General row must declare CIP Vol. 1 Ed. 3.40"
    );
    assert!(
        stc.contains("[<00>]-------|DP-6000-D||"),
        "STC [<00>] product name"
    );
    assert!(
        stc.contains("DevProfile |39|Enhanced Mass Flow Controller|"),
        "STC DevProfile 39"
    );
    assert!(
        stc.contains("Net Behavi | | | |X| | | | |"),
        "STC Group 2 Only Server bit"
    );
    assert!(
        stc.contains("Frag Impl  |0|1000|16|1|1|7|14|1|1|7|"),
        "STC Frag Impl enabled for explicit_capacity = 64"
    );
    assert!(
        stc.contains("IO On Data |00 00|"),
        "STC IO On Data matches Output 7 (2B)"
    );

    // Every dpo.dat Profile 039 + DeviceNet mandatory class block is present.
    for block in [
        "[<01>]", "[<02>]", "[<03>]", "[<04a>]", "[<04b>]", "[<05a>]", "[<05b>]", "[<48a>]",
        "[<49b>]", "[<49a>]", "[<50a>]", "[<51a>]", "[<52b>]",
    ] {
        assert!(stc.contains(block), "STC missing mandatory block {block}");
    }
    assert!(
        !stc.contains("[<43>]"),
        "Ack Handler omitted for Poll-only device"
    );

    // [<02>] Message Router declares Multiple_Service_Packet (0x0A, IS slot 2) and Object_list.
    let mr_services = stc_block_fields(&stc, "02", "IS").expect("[<02>] IS");
    assert_eq!(mr_services[1], "X", "0x02 Get_Attribute_Single");
    assert_eq!(mr_services[2], "X", "0x02 Multiple_Service_Packet (0x0A)");
    let mr_ial = stc_block_fields(&stc, "02", "IAL").expect("[<02>] IAL");
    assert_eq!(
        mr_ial[0], "=(1,2,3,4,5,48,49,50,51,52)",
        "0x02/1/1 Object_list matches EMFC classes"
    );

    // [<05a>] / [<05b>] IAL capacities align to explicit_capacity (64) and io_capacity (16).
    let explicit_conn_ial = stc_block_fields(&stc, "05a", "IAL").expect("[<05a>] IAL");
    assert_eq!(explicit_conn_ial[6], "=(64)", "[<05a>] Attr 7 = EXP_CAP");
    assert_eq!(explicit_conn_ial[7], "=(64)", "[<05a>] Attr 8 = EXP_CAP");
    let io_conn_ial = stc_block_fields(&stc, "05b", "IAL").expect("[<05b>] IAL");
    assert_eq!(io_conn_ial[6], "=(0..16)", "[<05b>] Attr 7 = IO_CAP bound");
    assert_eq!(io_conn_ial[7], "=(0..16)", "[<05b>] Attr 8 = IO_CAP bound");

    // [<03>] Attrs 6..=9 present when hardware switches exist.
    let dnet_get = stc_block_fields(&stc, "03", "IAG").expect("[<03>] IAG");
    assert!(
        dnet_get.iter().skip(5).take(4).all(|&cell| cell == "X"),
        "[<03>] IAG slots 6..=9 must be X"
    );

    // [<04a>] / [<04b>] exact assembly lists.
    assert_eq!(
        stc_block_fields(&stc, "04a", "OPT").expect("[<04a>] OPT")[0],
        "2,6,14,18,21,23"
    );
    assert_eq!(
        stc_block_fields(&stc, "04b", "OPT").expect("[<04b>] OPT")[0],
        "7,8,19,20"
    );

    // [<51a>] (0x33) Attr 8 (idx 7) and Attr 9 (idx 8) strictly blank (Vol. 1 §6-39.9.5).
    let ctrl_get = stc_block_fields(&stc, "51a", "IAG").expect("[<51a>] IAG");
    let ctrl_set = stc_block_fields(&stc, "51a", "IAS").expect("[<51a>] IAS");
    assert_eq!(ctrl_get[7], "", "0x33 Attr 8 must be blank in IAG");
    assert_eq!(ctrl_get[8], "", "0x33 Attr 9 must be blank in IAG");
    assert_eq!(ctrl_set[7], "", "0x33 Attr 8 must be blank in IAS");
    assert_eq!(ctrl_set[8], "", "0x33 Attr 9 must be blank in IAS");

    // [<49b>] Subclass 01 =(1), gas slots =(1,2,3,4,5), [<49a>] 2,3, [<52b>] 1,2,3,4,5.
    let flow_sensor_ial = stc_block_fields(&stc, "49b", "IAL").expect("[<49b>] IAL");
    assert_eq!(flow_sensor_ial[2], "=(195,202)", "REAL Data_Type range");
    assert_eq!(flow_sensor_ial[34], "=(1,2,3,4,5)", "Sensor 1 gas slots");
    assert_eq!(flow_sensor_ial[39], "=(1)", "Sensor 1 Subclass 01");
    assert_eq!(
        stc_block_fields(&stc, "49a", "OPT").expect("[<49a>] OPT")[0],
        "2,3"
    );
    assert_eq!(
        stc_block_fields(&stc, "52b", "OPT").expect("[<52b>] OPT")[0],
        "1,2,3,4,5"
    );
}

#[test]
fn mfc_baseline_omits_optional_actuator_real_gas_and_switch_attrs() {
    // CIP Vol. 1 Ed. 3.37 §6-29 baseline INT-only MFC without switches or optional S-series.
    let desc = DeviceDescriptor::mfc(
        mfc_identity(),
        "GT-1000-D",
        "Blue Dynamics",
        DeviceCapabilities::mfc(),
    )
    .with_mac_setting(SettingMechanism::SoftwareOnly)
    .with_baud_setting(SettingMechanism::SoftwareOnly)
    .with_supported_baud_rates(SupportedBaudRates::BAUD_125K | SupportedBaudRates::BAUD_250K)
    .with_default_baud_rate(BaudRate::Baud250k)
    .with_explicit_capacity(7)
    .with_io_capacity(16)
    .with_boi_access(BoiAccess::ReadOnly);

    let eds = render_eds(&desc).expect("valid MFC EDS");
    let stc = render_stc(&desc).expect("valid MFC STC");

    assert!(eds.contains("ProdType = 26;"), "MFC ProdType 26");
    assert!(
        eds.contains("ProdTypeStr = \"Mass Flow Controller\";"),
        "MFC ProdTypeStr"
    );
    assert!(
        eds.contains("Instance_Attributes = 1, 2, 3, 4, 5;"),
        "SoftwareOnly omits switch attrs 6..=9"
    );
    assert!(
        eds.contains("BaudRate125K = Yes, BaudRate250K = Yes, BaudRate500K = No"),
        "Baud rate flags match SupportedBaudRates"
    );
    assert!(!eds.contains("500 kbps"), "500 kbps excluded from Enum2");
    assert!(
        !eds.contains("202, \"REAL\""),
        "REAL omitted when capability is disabled"
    );
    assert!(
        !eds.contains("Valve Override"),
        "Actuator params omitted when ACTUATOR disabled"
    );
    assert!(
        !eds.contains("Active Gas Inst"),
        "Gas param omitted when GAS_CALIBRATION disabled"
    );

    let io_entries = parse_eds_io_entries(&eds);
    assert_eq!(
        io_entries,
        vec![
            (IoDirection::Produced, 3, 0x0001, 2),
            (IoDirection::Consumed, 2, 0x0001, 7),
        ],
        "Baseline MFC only exposes Input 2 (3B) and Output 7 (2B)"
    );

    assert!(
        stc.contains("DevProfile |26|Mass Flow Controller|"),
        "STC DevProfile 26"
    );
    assert!(
        stc.contains("MAC Set    | |X| |63|"),
        "SoftwareOnly MAC Set"
    );
    assert!(stc.contains("CRate Set  | |X| |"), "SoftwareOnly CRate Set");
    assert!(stc.contains("CRate Sup  |X|X| |"), "125k + 250k only");
    assert!(
        stc.contains("Frag Impl  |1|0|16|1|1|7|14|1|1|7|"),
        "explicit_capacity == 7 marks fragmented explicit as not implemented"
    );

    let dnet_get = stc_block_fields(&stc, "03", "IAG").expect("[<03>] IAG");
    assert!(
        dnet_get.iter().skip(5).take(4).all(|&cell| cell.is_empty()),
        "No switch attrs when SoftwareOnly"
    );
    let dnet_set = stc_block_fields(&stc, "03", "IAS").expect("[<03>] IAS");
    assert_eq!(dnet_set[0], "X", "MAC writable in SoftwareOnly");
    assert_eq!(dnet_set[1], "X", "Baud writable in SoftwareOnly");
    assert_eq!(dnet_set[2], "", "BOI read-only when BoiAccess::ReadOnly");

    assert_eq!(
        stc_block_fields(&stc, "04a", "OPT").expect("[<04a>] OPT")[0],
        "2"
    );
    assert_eq!(
        stc_block_fields(&stc, "04b", "OPT").expect("[<04b>] OPT")[0],
        "7"
    );
    assert!(
        !stc.contains("[<49a>]"),
        "MFC has only 1 sensor (no [<49a>])"
    );
    assert!(!stc.contains("[<50a>]"), "No actuator block");
    assert!(!stc.contains("[<52b>]"), "No gas calibration block");

    let flow_ial = stc_block_fields(&stc, "49b", "IAL").expect("[<49b>] IAL");
    assert_eq!(flow_ial[2], "=(195)", "INT-only Data_Type");
    assert_eq!(flow_ial[34], "", "Attr 35 blank when gas cal disabled");

    let sup_get = stc_block_fields(&stc, "48a", "IAG").expect("[<48a>] IAG");
    assert_eq!(sup_get[12], "", "Attr 13 blank without EXTENDED_EXCEPTION");
    assert_eq!(sup_get[13], "", "Attr 14 blank without EXTENDED_EXCEPTION");
}

#[test]
fn emfc_variants_vendor_assemblies_ucmm_and_multi_io_modes() {
    let vendor_specs = [
        VendorAssemblySpec::try_new(152, IoDirection::Consumed, 6).expect("valid vendor out"),
        VendorAssemblySpec::try_new(100, IoDirection::Produced, 12).expect("valid vendor in 100"),
        VendorAssemblySpec::try_new(101, IoDirection::Consumed, 1).expect("valid 1B vendor out"),
    ];

    let caps = DeviceCapabilities::REAL;
    let io_modes = AllocationChoice::EXPLICIT
        | AllocationChoice::POLL
        | AllocationChoice::BIT_STROBE
        | AllocationChoice::MULTICAST_POLL
        | AllocationChoice::COS
        | AllocationChoice::CYCLIC;

    let desc = DeviceDescriptor::emfc(emfc_identity(), "EMFC-MIN", "Acme Corp", caps)
        .with_transport(TransportMode::Ucmm)
        .with_io_connections(io_modes)
        .with_vendor_assemblies(&vendor_specs)
        .with_io_capacity(64)
        .with_default_poll(Some(14), Some(19));

    let eds = render_eds(&desc).expect("valid EMFC variant EDS");
    let stc = render_stc(&desc).expect("valid EMFC variant STC");

    for key in [
        "PollInfo =",
        "StrobeInfo =",
        "MulticastPollInfo =",
        "COSInfo =",
        "CyclicInfo =",
    ] {
        assert!(eds.contains(key), "EDS missing {key}");
    }

    let io_entries = parse_eds_io_entries(&eds);
    let expected = vec![
        (IoDirection::Produced, 3u8, 0x001Fu16, 2u16),
        (IoDirection::Produced, 5, 0x001F, 14),
        (IoDirection::Produced, 7, 0x001F, 21),
        (IoDirection::Produced, 13, 0x001D, 23),
        (IoDirection::Produced, 12, 0x001D, 100),
        (IoDirection::Consumed, 2, 0x001D, 7),
        (IoDirection::Consumed, 4, 0x001D, 19),
        (IoDirection::Consumed, 1, 0x001F, 101),
        (IoDirection::Consumed, 6, 0x001D, 152),
    ];
    assert_eq!(
        io_entries, expected,
        "IO_Info entries must sort vendor assemblies and mask Bit-Strobe by Vol. 3 §3-8 limits"
    );

    assert!(
        eds.contains("MaxInst = 152;"),
        "MaxInst includes vendor 152"
    );
    assert!(
        eds.contains("Number_Of_Static_Instances = 9;"),
        "6 standard + 3 vendor assemblies"
    );
    assert!(eds.contains("Assem100 ="), "Vendor Assem100 present");
    assert!(eds.contains("Assem152 ="), "Vendor Assem152 present");

    assert!(
        stc.contains("Net Behavi | |X| | | | | | |"),
        "UCMM Group 2 Server bit"
    );
    assert!(
        stc.contains("MsgGrp Imp | | |X| | | |4|14|3|4|19|3|"),
        "UCMM Group 3 + default Poll Input 14 / Output 19"
    );
    assert!(
        stc.contains("IO On Data |00 00 00 00|"),
        "Output 19 is 4 zero bytes"
    );
    assert!(
        stc.contains("[<43>]"),
        "Ack Handler included for acknowledged COS/Cyclic"
    );
    assert!(
        !stc.contains("[<50a>]"),
        "Actuator omitted when ACTUATOR disabled"
    );
    assert!(
        !stc.contains("[<52b>]"),
        "Gas Calibration omitted when GAS_CALIBRATION disabled"
    );
    assert_eq!(
        stc_block_fields(&stc, "04a", "OPT").expect("[<04a>] OPT")[0],
        "2,14,21,23,100"
    );
    assert_eq!(
        stc_block_fields(&stc, "04b", "OPT").expect("[<04b>] OPT")[0],
        "7,19,101,152"
    );
    assert_eq!(
        stc_block_fields(&stc, "05a", "OPT").expect("[<05a>] OPT"),
        vec!["2", "0", "2"],
        "UCMM exposes 2 explicit connections (Inst 1 + Inst 6)"
    );
}

#[test]
fn rejects_pipe_quotes_and_control_characters_in_every_text_field() {
    let base = DeviceDescriptor::emfc(
        emfc_identity(),
        "DP-6000-D",
        "Blue Dynamics",
        DeviceCapabilities::emfc(),
    );

    assert_eq!(
        DeviceDescriptor::emfc(
            emfc_identity(),
            "DP|6000",
            "Blue Dynamics",
            DeviceCapabilities::emfc()
        )
        .validate(),
        Err(Error::ForbiddenCharacter {
            field: "product_name",
            ch: '|'
        })
    );
    assert_eq!(
        DeviceDescriptor::emfc(
            emfc_identity(),
            "DP-6000",
            "Blue|Dynamics",
            DeviceCapabilities::emfc()
        )
        .validate(),
        Err(Error::ForbiddenCharacter {
            field: "vendor_name",
            ch: '|'
        })
    );
    assert_eq!(
        base.with_catalog("CAT|01").validate(),
        Err(Error::ForbiddenCharacter {
            field: "catalog",
            ch: '|'
        })
    );
    assert_eq!(
        base.with_stc_name("bad|name").validate(),
        Err(Error::ForbiddenCharacter {
            field: "stc_name",
            ch: '|'
        })
    );
    assert_eq!(
        base.with_file_metadata(FileMetadata {
            desc_text: "bad|desc",
            ..FileMetadata::default()
        })
        .validate(),
        Err(Error::ForbiddenCharacter {
            field: "file.desc_text",
            ch: '|'
        })
    );
    assert_eq!(
        base.with_file_metadata(FileMetadata {
            home_url: Some("https://example.com/a|b"),
            ..FileMetadata::default()
        })
        .validate(),
        Err(Error::ForbiddenCharacter {
            field: "file.home_url",
            ch: '|'
        })
    );

    assert_eq!(
        render_eds(&base.with_catalog("CAT\"1")),
        Err(Error::ForbiddenCharacter {
            field: "catalog",
            ch: '"'
        })
    );
    assert_eq!(
        render_stc(&base.with_stc_name("line1\nline2")),
        Err(Error::ForbiddenCharacter {
            field: "stc_name",
            ch: '\n'
        })
    );
    assert_eq!(
        DeviceDescriptor::emfc(
            emfc_identity(),
            "DP-6000-\u{00E9}",
            "Blue Dynamics",
            DeviceCapabilities::emfc()
        )
        .validate(),
        Err(Error::ForbiddenCharacter {
            field: "product_name",
            ch: '\u{00E9}'
        })
    );
}

#[test]
fn validates_identity_revisions_and_baud_rate_bounds() {
    assert_eq!(
        DeviceDescriptor::emfc(mfc_identity(), "Bad", "Vendor", DeviceCapabilities::emfc())
            .validate(),
        Err(Error::DeviceTypeMismatch {
            profile: ProfileKind::Emfc,
            actual: DEVICE_TYPE_MFC,
            expected: DEVICE_TYPE_EMFC,
        })
    );
    assert_eq!(
        DeviceDescriptor::mfc(mfc_identity(), "", "Vendor", DeviceCapabilities::mfc()).validate(),
        Err(Error::EmptyField {
            field: "product_name"
        })
    );
    assert_eq!(
        DeviceDescriptor::mfc(
            mfc_identity(),
            "123456789012345678901234567890123",
            "Vendor",
            DeviceCapabilities::mfc()
        )
        .validate(),
        Err(Error::TextTooLong {
            field: "product_name",
            len: 33,
            max: 32,
        })
    );

    let mut bad_rev = mfc_identity();
    bad_rev.major_revision = 0;
    assert_eq!(
        DeviceDescriptor::mfc(bad_rev, "MFC", "Vendor", DeviceCapabilities::mfc()).validate(),
        Err(Error::InvalidMajorRevision(0))
    );
    bad_rev.major_revision = 128;
    assert_eq!(
        DeviceDescriptor::mfc(bad_rev, "MFC", "Vendor", DeviceCapabilities::mfc()).validate(),
        Err(Error::InvalidMajorRevision(128))
    );

    let valid = DeviceDescriptor::emfc(
        emfc_identity(),
        "DP-6000-D",
        "Vendor",
        DeviceCapabilities::emfc().with_real(),
    );
    assert_eq!(
        valid
            .with_supported_baud_rates(SupportedBaudRates::EMPTY)
            .validate(),
        Err(Error::NoSupportedBaudRates)
    );
    assert_eq!(
        valid
            .with_supported_baud_rates(SupportedBaudRates::BAUD_125K)
            .with_default_baud_rate(BaudRate::Baud500k)
            .validate(),
        Err(Error::UnsupportedDefaultBaudRate(BaudRate::Baud500k))
    );
}

#[test]
fn validates_capacities_vendor_uniqueness_poll_pairs_and_io_masks() {
    let valid = DeviceDescriptor::emfc(
        emfc_identity(),
        "DP-6000-D",
        "Vendor",
        DeviceCapabilities::emfc().with_real(),
    );

    assert_eq!(
        valid.with_explicit_capacity(6).validate(),
        Err(Error::InvalidExplicitCapacity(6))
    );
    assert_eq!(
        valid.with_io_capacity(0).validate(),
        Err(Error::InvalidIoCapacity(0))
    );
    assert_eq!(
        valid.with_io_capacity(10).validate(),
        Err(Error::AssemblyExceedsIoCapacity {
            instance: 18,
            byte_len: 14,
            io_capacity: 10,
        })
    );

    let dup = [
        VendorAssemblySpec::try_new(110, IoDirection::Produced, 4).expect("valid"),
        VendorAssemblySpec::try_new(110, IoDirection::Consumed, 2).expect("valid"),
    ];
    assert_eq!(
        valid.with_vendor_assemblies(&dup).validate(),
        Err(Error::DuplicateVendorAssembly(110))
    );

    assert_eq!(
        valid.with_default_poll(Some(99), Some(7)).validate(),
        Err(Error::UnsupportedDefaultPollAssembly {
            direction: IoDirection::Produced,
            instance: 99,
        })
    );
    assert_eq!(
        valid.with_default_poll(Some(2), Some(19)).validate(),
        Err(Error::MixedDefaultPollDataTypes {
            input: 2,
            output: 19,
        })
    );

    assert_eq!(
        valid
            .with_io_connections(AllocationChoice::EXPLICIT)
            .validate(),
        Err(Error::InvalidIoConnections(AllocationChoice::EXPLICIT))
    );
    assert_eq!(
        valid
            .with_io_connections(AllocationChoice::POLL | AllocationChoice::ACK_SUPPRESS)
            .validate(),
        Err(Error::InvalidIoConnections(
            AllocationChoice::POLL | AllocationChoice::ACK_SUPPRESS
        ))
    );
    assert_eq!(
        valid.with_gas_calibration_slots(0).validate(),
        Err(Error::InvalidGasCalibrationSlots(0))
    );
}

#[cfg(feature = "alloc")]
#[test]
fn alloc_convenience_helpers_match_streaming_writers_byte_for_byte() {
    use devicenet_eds::{generate_eds, generate_stc_baseline};

    let desc = full_emfc_descriptor();
    assert_eq!(
        generate_eds(&desc).expect("generate_eds"),
        render_eds(&desc).expect("write_eds"),
        "generate_eds must match write_eds identically"
    );
    assert_eq!(
        generate_stc_baseline(&desc).expect("generate_stc_baseline"),
        render_stc(&desc).expect("write_stc_baseline"),
        "generate_stc_baseline must match write_stc_baseline identically"
    );
}

#[test]
fn vendor_classes_params_and_assemblies_integrate_cleanly_in_eds_and_stc() {
    // CIP Vol. 1 §4-3 Table 4-3.1 (vendor classes 0x64..=0xC7) & §7-3.6.6 ([Params]).
    let vendor_classes = [0x65u16, 0x64];
    let vendor_assemblies = [
        VendorAssemblySpec::try_new(100, IoDirection::Produced, 8).expect("vendor in"),
        VendorAssemblySpec::try_new(152, IoDirection::Consumed, 4).expect("vendor out"),
    ];
    let vendor_params = [
        VendorParam {
            name: "Vendor Mode",
            help: "Operating mode on class 0x64",
            path: (0x64, 1, 1),
            cip_data_type: 0xC6,
            byte_len: 1,
            access: ParamAccess::ReadWrite,
            default_decimal: "0",
        },
        VendorParam {
            name: "Vendor Gain",
            help: "Extended 16-bit attribute readback",
            path: (0x65, 1, 0x0102),
            cip_data_type: 0xCA,
            byte_len: 4,
            access: ParamAccess::ReadOnly,
            default_decimal: "1.0",
        },
    ];

    let desc = full_emfc_descriptor()
        .with_vendor_classes(&vendor_classes)
        .with_vendor_assemblies(&vendor_assemblies)
        .with_vendor_params(&vendor_params);

    let eds = render_eds(&desc).expect("EDS with vendor extensions");
    let stc = render_stc(&desc).expect("STC with vendor extensions");

    // EDS declares sorted vendor object class sections.
    let pos_100 = eds
        .find("[1813_VendorClass_100]")
        .expect("VendorClass 100 section");
    let pos_101 = eds
        .find("[1813_VendorClass_101]")
        .expect("VendorClass 101 section");
    assert!(pos_100 < pos_101, "vendor classes must be sorted ascending");
    assert!(eds.contains("Object_Class_Code = 0x64;"), "class 0x64 code");
    assert!(eds.contains("Object_Class_Code = 0x65;"), "class 0x65 code");

    // EDS appends VendorParam entries at the end of [Params] with exact EPATH lengths.
    assert!(
        eds.contains("6, \"20 64 24 01 30 01\""),
        "8-bit EPATH for class 0x64"
    );
    assert!(
        eds.contains("8, \"20 65 24 01 31 00 02 01\""),
        "16-bit attribute EPATH for class 0x65 attr 0x0102"
    );
    assert!(eds.contains("\"Vendor Mode\""), "Vendor Mode param name");
    assert!(eds.contains("\"Vendor Gain\""), "Vendor Gain param name");
    assert!(eds.contains(",, 1.0,"), "Vendor Gain default literal");

    // Vendor assemblies still appear in EDS [Assembly] and STC [<04a>]/[<04b>].
    assert!(eds.contains("Assem100 ="), "Vendor Assem100");
    assert!(eds.contains("Assem152 ="), "Vendor Assem152");
    assert_eq!(
        stc_block_fields(&stc, "04a", "OPT").expect("[<04a>] OPT")[0],
        "2,6,14,18,21,23,100"
    );
    assert_eq!(
        stc_block_fields(&stc, "04b", "OPT").expect("[<04b>] OPT")[0],
        "7,8,19,20,152"
    );

    // STC DevProfile and [<02>] Message Router Object_list include sorted vendor classes 100,101.
    assert!(
        stc.contains(",246,100,101|"),
        "DevProfile appends sorted vendor class IDs"
    );
    let mr_ial = stc_block_fields(&stc, "02", "IAL").expect("[<02>] IAL");
    assert_eq!(
        mr_ial[0], "=(1,2,3,4,5,48,49,50,51,52,100,101)",
        "0x02/1/1 Object_list includes vendor classes 100,101"
    );
}

#[test]
fn validates_vendor_classes_and_vendor_params() {
    let base = full_emfc_descriptor();

    assert_eq!(
        base.with_vendor_classes(&[0x63]).validate(),
        Err(Error::InvalidVendorClass(0x63))
    );
    assert_eq!(
        base.with_vendor_classes(&[0xC8]).validate(),
        Err(Error::InvalidVendorClass(0xC8))
    );
    assert_eq!(
        base.with_vendor_classes(&[0x64, 0x64]).validate(),
        Err(Error::DuplicateVendorClass(0x64))
    );

    let bad_pipe = [VendorParam {
        name: "Bad|Param",
        help: "",
        path: (0x64, 1, 1),
        cip_data_type: 0xC6,
        byte_len: 1,
        access: ParamAccess::ReadOnly,
        default_decimal: "0",
    }];
    assert_eq!(
        base.with_vendor_params(&bad_pipe).validate(),
        Err(Error::ForbiddenCharacter {
            field: "vendor_param.name",
            ch: '|',
        })
    );

    let zero_len = [VendorParam {
        name: "Zero",
        help: "",
        path: (0x64, 1, 1),
        cip_data_type: 0xC6,
        byte_len: 0,
        access: ParamAccess::ReadOnly,
        default_decimal: "0",
    }];
    assert_eq!(
        base.with_vendor_params(&zero_len).validate(),
        Err(Error::InvalidVendorParam { name: "byte_len" })
    );

    let bad_path = [VendorParam {
        name: "BadPath",
        help: "",
        path: (0, 1, 1),
        cip_data_type: 0xC6,
        byte_len: 1,
        access: ParamAccess::ReadOnly,
        default_decimal: "0",
    }];
    assert_eq!(
        base.with_vendor_params(&bad_path).validate(),
        Err(Error::InvalidVendorParam { name: "path" })
    );

    for (literal, bad_ch) in [("1, 2", ','), ("0;", ';'), ("0$comment", '$')] {
        let bad_default = [VendorParam {
            name: "BadDefault",
            help: "",
            path: (0x64, 1, 1),
            cip_data_type: 0xC6,
            byte_len: 1,
            access: ParamAccess::ReadOnly,
            default_decimal: literal,
        }];
        assert_eq!(
            base.with_vendor_params(&bad_default).validate(),
            Err(Error::ForbiddenCharacter {
                field: "vendor_param.default_decimal",
                ch: bad_ch,
            }),
            "EDS delimiter {bad_ch:?} in default_decimal must be rejected"
        );
    }

    // Disabling Multiple_Service_Packet clears [<02>] Message Router IS slot 2.
    let no_msp = base.with_multiple_service_packet(MultipleServiceSupport::Unsupported);
    let stc = render_stc(&no_msp).expect("valid STC without MSP");
    let mr_services = stc_block_fields(&stc, "02", "IS").expect("[<02>] IS");
    assert_eq!(mr_services[1], "X", "0x02 Get_Attribute_Single");
    assert_eq!(
        mr_services[2], "",
        "0x02 Multiple_Service_Packet must be blank when unsupported"
    );
}
