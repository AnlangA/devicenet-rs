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
        home_url: Some("file:///eds/dp6000.eds"),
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
        eds.contains("HomeURL = \"file:///eds/dp6000.eds\";"),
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
    // Vol. 3 Ed. 1.16 Tables 5-4.2/3. The rotary selector range includes PGM.
    assert!(eds.contains("[DeviceNet Class]\n        Revision = 2;"));
    let (_, baud) = eds
        .split_once("\"Baud Switch Value\"")
        .expect("baud switch");
    assert!(baud.split_once(';').expect("ParamN").0.contains("0, 9, 0,"));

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

    // [<51a>] (0x33): Attrs 3..=7, 10..=16, 19 gettable; Attrs 3..=6, 11..=16, 19 settable;
    // Attrs 8..=9 (CV Data Type / Control Variable) and 17..=18 (Safe_State / Safe_Value) blank.
    let ctrl_get = stc_block_fields(&stc, "51a", "IAG").expect("[<51a>] IAG");
    let ctrl_set = stc_block_fields(&stc, "51a", "IAS").expect("[<51a>] IAS");
    assert_eq!(ctrl_get.len(), 20, "[<51a>] IAG must have 20 columns");
    assert_eq!(ctrl_set.len(), 20, "[<51a>] IAS must have 20 columns");
    for attr in 1usize..=20 {
        let idx = attr - 1;
        let expect_get = if matches!(attr, 3..=7 | 10..=16 | 19) {
            "X"
        } else {
            ""
        };
        let expect_set = if matches!(attr, 3..=6 | 11..=16 | 19) {
            "X"
        } else {
            ""
        };
        assert_eq!(ctrl_get[idx], expect_get, "0x33 Attr {attr} IAG mismatch");
        assert_eq!(ctrl_set[idx], expect_set, "0x33 Attr {attr} IAS mismatch");
    }
}

#[test]
fn calibration_selector_includes_disabled_without_creating_instance_zero() {
    // Vol. 1 Table 5A-36.2. [<49b>] supports disabled (0) and gas slots 1..=5.
    // [<52b>] lists actual instances only.
    let desc = full_emfc_descriptor();
    let eds = render_eds(&desc).expect("calibration EDS");
    let stc = render_stc(&desc).expect("calibration STC");
    let (_, gas) = eds
        .split_once("\"Active Gas Inst\"")
        .expect("calibration selector");
    assert!(gas.split_once(';').expect("ParamN").0.contains("0, 5, 0,"));
    let flow_sensor_ial = stc_block_fields(&stc, "49b", "IAL").expect("[<49b>] IAL");
    assert_eq!(flow_sensor_ial[2], "=(195,202)", "REAL Data_Type range");
    assert_eq!(
        flow_sensor_ial[34], "=(0,1,2,3,4,5)",
        "Sensor 1 gas selector"
    );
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
fn mfc_includes_required_assemblies_without_optional_gas_or_switch_attrs() {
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
    assert!(eds.contains("202, \"REAL\""));
    assert!(eds.contains("Valve Override"));
    assert!(
        !eds.contains("Active Gas Inst"),
        "Gas param omitted when GAS_CALIBRATION disabled"
    );

    let io_entries = parse_eds_io_entries(&eds);
    assert_eq!(
        io_entries,
        vec![
            (IoDirection::Produced, 3, 0x0001, 2),
            (IoDirection::Produced, 8, 0x0001, 6),
            (IoDirection::Produced, 5, 0x0001, 14),
            (IoDirection::Produced, 14, 0x0001, 18),
            (IoDirection::Consumed, 2, 0x0001, 7),
            (IoDirection::Consumed, 3, 0x0001, 8),
            (IoDirection::Consumed, 4, 0x0001, 19),
            (IoDirection::Consumed, 5, 0x0001, 20),
        ],
        "MFC required assemblies per Table 6-29.6"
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
        "2,6,14,18"
    );
    assert_eq!(
        stc_block_fields(&stc, "04b", "OPT").expect("[<04b>] OPT")[0],
        "7,8,19,20"
    );
    assert!(
        !stc.contains("[<49a>]"),
        "MFC has only 1 sensor (no [<49a>])"
    );
    assert!(stc.contains("[<50a>]"), "Required actuator block");
    assert!(!stc.contains("[<52b>]"), "No gas calibration block");

    let flow_ial = stc_block_fields(&stc, "49b", "IAL").expect("[<49b>] IAL");
    assert_eq!(flow_ial[2], "=(195,202)", "INT/REAL Data_Type");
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

    let caps = DeviceCapabilities::emfc().without_extended_exception();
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
        (IoDirection::Produced, 8, 0x001F, 6),
        (IoDirection::Produced, 5, 0x001F, 14),
        (IoDirection::Produced, 14, 0x001D, 18),
        (IoDirection::Produced, 7, 0x001F, 21),
        (IoDirection::Produced, 13, 0x001D, 23),
        (IoDirection::Produced, 12, 0x001D, 100),
        (IoDirection::Consumed, 2, 0x001D, 7),
        (IoDirection::Consumed, 3, 0x001D, 8),
        (IoDirection::Consumed, 4, 0x001D, 19),
        (IoDirection::Consumed, 5, 0x001D, 20),
        (IoDirection::Consumed, 1, 0x001D, 101),
        (IoDirection::Consumed, 1, 0x0002, 101),
        (IoDirection::Consumed, 6, 0x001D, 152),
    ];
    assert_eq!(
        io_entries, expected,
        "IO_Info entries must sort vendor assemblies and mask Bit-Strobe by Vol. 3 §3-10 limits"
    );

    assert!(
        eds.contains("MaxInst = 152;"),
        "MaxInst includes vendor 152"
    );
    assert!(
        eds.contains("Number_Of_Static_Instances = 13;"),
        "10 standard + 3 vendor assemblies"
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
    assert!(stc.contains("[<50a>]"));
    assert!(stc.contains("[<52b>]"));
    assert_eq!(
        stc_block_fields(&stc, "04a", "OPT").expect("[<04a>] OPT")[0],
        "2,6,14,18,21,23,100"
    );
    assert_eq!(
        stc_block_fields(&stc, "04b", "OPT").expect("[<04b>] OPT")[0],
        "7,8,19,20,101,152"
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
fn factory_network_defaults_are_independent_of_the_test_session() {
    // Vol. 3 §§5-4.2.1–2. Device under test at 2 / 500 kbit/s, factory 63 / 125.
    let desc = full_emfc_descriptor();
    let eds = render_eds(&desc).expect("factory settings");
    let stc = render_stc(&desc).expect("test session");
    let param = |name| {
        eds.split_once(name)
            .expect("parameter")
            .1
            .split_once(';')
            .expect("end")
            .0
    };
    assert!(param("\"MAC ID\"").contains("0, 63, 63,"));
    assert!(param("\"Baud Rate\"").contains("0, 2, 0,"));
    assert!(stc.contains("DevData |2|0|0|500|"));
    assert!(stc.contains("MAC Set    |X|X| |63|"));
    assert_eq!(
        desc.with_supported_baud_rates(SupportedBaudRates::BAUD_500K)
            .validate(),
        Err(Error::UnsupportedDefaultBaudRate(BaudRate::Baud125k))
    );
    let active = desc.default_mac();
    assert_eq!(
        desc.with_out_of_box_mac(active).validate(),
        Err(Error::InvalidOutOfBoxMac(active))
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

    // Vol. 3 Table 6-2.1. Each controller requires Explicit and I/O.
    for mode in [TransportMode::Group2Only, TransportMode::Ucmm] {
        for invalid in [
            AllocationChoice::EMPTY,
            AllocationChoice::EXPLICIT,
            AllocationChoice::POLL,
            AllocationChoice::EXPLICIT | AllocationChoice::POLL | AllocationChoice::ACK_SUPPRESS,
        ] {
            let desc = valid.with_transport(mode).with_io_connections(invalid);
            assert_eq!(desc.validate(), Err(Error::InvalidIoConnections(invalid)));
        }
    }
    assert_eq!(
        valid.with_gas_calibration_slots(0).validate(),
        Err(Error::InvalidGasCalibrationSlots(0))
    );
    let no_gas = DeviceDescriptor::mfc(
        mfc_identity(),
        "GT-1000-D",
        "Vendor",
        DeviceCapabilities::mfc(),
    );
    assert_eq!(
        no_gas.with_gas_calibration_slots(3).validate(),
        Err(Error::InvalidGasCalibrationSlots(3))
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
    // CIP Vol. 1 Table 4-10.4 (vendor classes 0x64..=0xC7 and 0x300..=0x4FF) & §7-3.6.6 ([Params]).
    let vendor_classes = [0x0300u16, 0x65u16, 0x64];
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
        VendorParam {
            name: "Ext Vendor Class",
            help: "16-bit vendor class 0x0300 attr 1",
            path: (0x0300, 1, 1),
            cip_data_type: 0xC7,
            byte_len: 2,
            access: ParamAccess::ReadWrite,
            default_decimal: "42",
        },
    ];
    let desc = full_emfc_descriptor()
        .with_vendor_classes(&vendor_classes)
        .with_vendor_assemblies(&vendor_assemblies)
        .with_vendor_params(&vendor_params);
    let eds = render_eds(&desc).expect("EDS with vendor extensions");
    let stc = render_stc(&desc).expect("STC with vendor extensions");

    let pos_100 = eds
        .find("[Class100_Vendor1813]")
        .expect("Class100_Vendor1813 section");
    let pos_101 = eds
        .find("[Class101_Vendor1813]")
        .expect("Class101_Vendor1813 section");
    let pos_768 = eds
        .find("[Class768_Vendor1813]")
        .expect("Class768_Vendor1813 section");
    assert!(
        pos_100 < pos_101 && pos_101 < pos_768,
        "vendor classes must be sorted ascending"
    );
    assert!(eds.contains("Object_Class_Code = 0x64;"));
    assert!(eds.contains("Object_Class_Code = 0x65;"));
    assert!(eds.contains("Object_Class_Code = 0x300;"));
    assert!(eds.contains("6, \"20 64 24 01 30 01\""));
    assert!(eds.contains("7, \"20 65 24 01 31 02 01\""));
    assert!(eds.contains("7, \"21 00 03 24 01 30 01\""));
    assert!(eds.contains("\"Vendor Mode\"") && eds.contains("\"Vendor Gain\""));
    assert!(eds.contains("\"Ext Vendor Class\"") && eds.contains(",, 1.0,"));
    assert!(eds.contains("Assem100 =") && eds.contains("Assem152 ="));
    assert_eq!(
        stc_block_fields(&stc, "04a", "OPT").expect("[<04a>] OPT")[0],
        "2,6,14,18,21,23,100"
    );
    assert_eq!(
        stc_block_fields(&stc, "04b", "OPT").expect("[<04b>] OPT")[0],
        "7,8,19,20,152"
    );
    assert!(
        !stc.contains(",241,")
            && !stc.contains(",242,")
            && !stc.contains(",245,")
            && !stc.contains(",246,"),
        "DevProfile must omit unused 241,242,245,246 tokens"
    );
    assert!(
        stc.contains(",243,244,100,101,768|"),
        "DevProfile appends sorted vendor class IDs after 243,244"
    );
    let mr_ial = stc_block_fields(&stc, "02", "IAL").expect("[<02>] IAL");
    assert_eq!(
        mr_ial[0], "=(1,2,3,4,5,48,49,50,51,52,100,101,768)",
        "0x02/1/1 Object_list includes vendor classes 100,101,768"
    );
}

#[test]
fn validates_vendor_classes_and_vendor_params() {
    let base = full_emfc_descriptor();

    for accepted in [0x64u16, 0xC7, 0x300, 0x4FF] {
        assert_eq!(
            base.with_vendor_classes(&[accepted]).validate(),
            Ok(()),
            "vendor class 0x{accepted:04X} must be accepted"
        );
    }
    for rejected in [
        0x00u16, 0x01, 0x30, 0x63, 0xC8, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0x2FF, 0x500, 0xFFFF,
    ] {
        assert_eq!(
            base.with_vendor_classes(&[rejected]).validate(),
            Err(Error::InvalidVendorClass(rejected)),
            "non-vendor class 0x{rejected:04X} must be rejected"
        );
    }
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

#[test]
fn rejects_backslash_escapes_and_stc_closing_paren_in_product_name() {
    let base = full_emfc_descriptor();

    for (desc, field) in [
        (
            DeviceDescriptor::emfc(
                emfc_identity(),
                r"DP\6000",
                "Vendor",
                DeviceCapabilities::emfc(),
            ),
            "product_name",
        ),
        (
            DeviceDescriptor::emfc(
                emfc_identity(),
                "DP-6000",
                r"Ven\dor",
                DeviceCapabilities::emfc(),
            ),
            "vendor_name",
        ),
        (base.with_catalog(r"CAT\01"), "catalog"),
        (base.with_stc_name(r"stc\bad"), "stc_name"),
        (
            base.with_file_metadata(FileMetadata {
                desc_text: r"desc\n",
                ..FileMetadata::default()
            }),
            "file.desc_text",
        ),
        (
            base.with_file_metadata(FileMetadata {
                home_url: Some(r"https://example.com/a\b"),
                ..FileMetadata::default()
            }),
            "file.home_url",
        ),
    ] {
        assert_eq!(
            desc.validate(),
            Err(Error::ForbiddenCharacter { field, ch: '\\' }),
            "backslash in {field} must be rejected"
        );
    }

    let param_name_bs = [VendorParam {
        name: r"Gain\1",
        help: "",
        path: (0x64, 1, 1),
        cip_data_type: 0xC6,
        byte_len: 1,
        access: ParamAccess::ReadOnly,
        default_decimal: "0",
    }];
    assert_eq!(
        base.with_vendor_params(&param_name_bs).validate(),
        Err(Error::ForbiddenCharacter {
            field: "vendor_param.name",
            ch: '\\',
        })
    );

    let param_help_bs = [VendorParam {
        name: "Gain",
        help: r"Line\nBreak",
        path: (0x64, 1, 1),
        cip_data_type: 0xC6,
        byte_len: 1,
        access: ParamAccess::ReadOnly,
        default_decimal: "0",
    }];
    assert_eq!(
        base.with_vendor_params(&param_help_bs).validate(),
        Err(Error::ForbiddenCharacter {
            field: "vendor_param.help",
            ch: '\\',
        })
    );

    // ')' breaks STC `[<01>]` `IAL | ... | =(product_name)|` record syntax, while other fields allow ')'.
    assert_eq!(
        DeviceDescriptor::emfc(
            emfc_identity(),
            "DP-(6000)",
            "Vendor",
            DeviceCapabilities::emfc()
        )
        .validate(),
        Err(Error::ForbiddenCharacter {
            field: "product_name",
            ch: ')',
        })
    );
    let paren_in_other_fields = DeviceDescriptor::emfc(
        emfc_identity(),
        "DP-6000-D",
        "Acme (USA)",
        DeviceCapabilities::emfc(),
    )
    .with_catalog("CAT (Rev 2)")
    .with_file_metadata(FileMetadata {
        desc_text: "Controller (EMFC)",
        ..FileMetadata::default()
    });
    assert_eq!(paren_in_other_fields.validate(), Ok(()));
}

#[test]
fn validates_file_metadata_delimiters() {
    let base = full_emfc_descriptor();

    // EDS syntax delimiters and whitespace in unquoted date/time fields must be rejected.
    for (bad, ch) in [
        ("01-01-2026;foo", ';'),
        ("01-01-2026,1", ','),
        ("01-01-2026$c", '$'),
        ("01-01-2026 ", ' '),
        ("01-01-2026\"", '"'),
    ] {
        assert_eq!(
            base.with_file_metadata(FileMetadata {
                create_date: bad,
                ..FileMetadata::default()
            })
            .validate(),
            Err(Error::ForbiddenCharacter {
                field: "file.create_date",
                ch,
            })
        );
        assert_eq!(
            base.with_file_metadata(FileMetadata {
                mod_date: bad,
                ..FileMetadata::default()
            })
            .validate(),
            Err(Error::ForbiddenCharacter {
                field: "file.mod_date",
                ch,
            })
        );
    }
    for (bad, ch) in [
        ("00:00:00;foo", ';'),
        ("00:00:00,1", ','),
        ("00:00:00$c", '$'),
        (" 00:00:00", ' '),
        ("00:00:00\"", '"'),
    ] {
        assert_eq!(
            base.with_file_metadata(FileMetadata {
                create_time: bad,
                ..FileMetadata::default()
            })
            .validate(),
            Err(Error::ForbiddenCharacter {
                field: "file.create_time",
                ch,
            })
        );
        assert_eq!(
            base.with_file_metadata(FileMetadata {
                mod_time: bad,
                ..FileMetadata::default()
            })
            .validate(),
            Err(Error::ForbiddenCharacter {
                field: "file.mod_time",
                ch,
            })
        );
    }
}

#[test]
fn home_url_requires_a_supported_scheme_and_a_master_file_path() {
    let desc = full_emfc_descriptor();
    let with_url = |url| {
        desc.with_file_metadata(FileMetadata {
            home_url: Some(url),
            ..desc.file_metadata()
        })
    };
    for url in [
        "http://example.com/product.eds",
        "ftp://example.com/files/a.eds",
        "file:///C:/Data%20Sheets/product.eds",
    ] {
        let eds = render_eds(&with_url(url)).expect("CIP Vol. 1 §7-3.5.3.3 EDS_URL");
        assert!(eds.contains(&format!("HomeURL = \"{url}\";")));
    }
    for url in [
        "https://example.com/product.eds",
        "http:///product.eds",
        "ftp://example.com/",
        "file:///Data Sheets/product.eds",
        "file:///bad%0.eds",
        "file:///bad%ZZ.eds",
        "http://example.com",
        "product.eds",
    ] {
        let mut sink = String::new();
        assert!(
            matches!(
                write_eds(&with_url(url), &mut sink),
                Err(Error::InvalidFormat {
                    field: "file.home_url",
                    ..
                })
            ),
            "{url} should be rejected before writing"
        );
        assert!(sink.is_empty());
    }
}

#[test]
fn validates_file_metadata_date_time_ranges() {
    let base = full_emfc_descriptor();

    // Invalid MM-DD-YYYY formats and calendar ranges.
    for bad_date in [
        "2026-01-01",
        "1-01-2026",
        "00-01-2026",
        "13-01-2026",
        "01-00-2026",
        "04-31-2026",
        "02-29-2025",
        "02-29-2100",
        "12-31-1993",
        "12-31-93",
        "01-01-00",
        "02-29-95",
        "01/01/2026",
    ] {
        assert_eq!(
            base.with_file_metadata(FileMetadata {
                create_date: bad_date,
                ..FileMetadata::default()
            })
            .validate(),
            Err(Error::InvalidFormat {
                field: "file.create_date",
                expected: "MM-DD-YYYY or MM-DD-YY (94..99)",
            }),
            "invalid date {bad_date:?} must be rejected"
        );
    }

    // Invalid HH:MM:SS formats and time ranges.
    for bad_time in [
        "24:00:00", "12:60:00", "12:00:60", "1:00:00", "12-00-00", "aa:00:00",
    ] {
        assert_eq!(
            base.with_file_metadata(FileMetadata {
                mod_time: bad_time,
                ..FileMetadata::default()
            })
            .validate(),
            Err(Error::InvalidFormat {
                field: "file.mod_time",
                expected: "HH:MM:SS",
            }),
            "invalid time {bad_time:?} must be rejected"
        );
    }

    // Valid leap-year and boundary dates/times.
    for (date, time) in [
        ("04-03-1994", "00:00:00"),
        ("01-01-94", "00:00:00"),
        ("02-29-96", "00:00:00"),
        ("12-31-99", "23:59:59"),
        ("02-29-2024", "23:59:59"),
        ("02-29-2000", "12:34:56"),
    ] {
        assert_eq!(
            base.with_file_metadata(FileMetadata {
                create_date: date,
                create_time: time,
                mod_date: date,
                mod_time: time,
                ..FileMetadata::default()
            })
            .validate(),
            Ok(()),
            "valid date {date} and time {time} must succeed"
        );
    }
}

#[test]
fn validates_vendor_param_type_and_byte_len() {
    let base = full_emfc_descriptor();

    // Type vs byte_len mismatches.
    for (cip_data_type, bad_len) in [
        (0xC1, 2), // BOOL != 2
        (0xC6, 2), // USINT != 2
        (0xC7, 1), // UINT != 1
        (0xC3, 4), // INT != 4
        (0xCA, 2), // REAL != 2
        (0xCB, 4), // LREAL != 4
    ] {
        let params = [VendorParam {
            name: "BadLen",
            help: "",
            path: (0x64, 1, 1),
            cip_data_type,
            byte_len: bad_len,
            access: ParamAccess::ReadOnly,
            default_decimal: "0",
        }];
        assert_eq!(
            base.with_vendor_params(&params).validate(),
            Err(Error::InvalidVendorParam { name: "byte_len" }),
            "mismatch type 0x{cip_data_type:02X} / len {bad_len} must be rejected"
        );
    }

    // Unsupported/non-scalar CIP data type codes.
    for bad_type in [0x00u8, 0xD0, 0xFF] {
        let params = [VendorParam {
            name: "BadType",
            help: "",
            path: (0x64, 1, 1),
            cip_data_type: bad_type,
            byte_len: 1,
            access: ParamAccess::ReadOnly,
            default_decimal: "0",
        }];
        assert_eq!(
            base.with_vendor_params(&params).validate(),
            Err(Error::InvalidVendorParam {
                name: "cip_data_type",
            })
        );
    }
}

fn scalar_param(
    name: &'static str,
    cip_data_type: u8,
    byte_len: u8,
    default_decimal: &'static str,
) -> VendorParam<'static> {
    VendorParam {
        name,
        help: "",
        path: (0x64, 1, 1),
        cip_data_type,
        byte_len,
        access: ParamAccess::ReadOnly,
        default_decimal,
    }
}

#[test]
fn validates_vendor_param_default_decimal_syntax() {
    let base = full_emfc_descriptor();

    // Whitespace in default_decimal is a forbidden delimiter.
    let space_default = [scalar_param("Space", 0xC6, 1, " 1")];
    assert_eq!(
        base.with_vendor_params(&space_default).validate(),
        Err(Error::ForbiddenCharacter {
            field: "vendor_param.default_decimal",
            ch: ' ',
        })
    );

    // Invalid default_decimal literals lacking ','/';'/'$'.
    for (cip_data_type, byte_len, bad_default) in [
        (0xC1, 1, "2"),
        (0xC6, 1, "-1"),
        (0xC6, 1, "256"),
        (0xC6, 1, "1.0"),
        (0xC6, 1, "abc"),
        (0xC2, 1, "-129"),
        (0xC2, 1, "128"),
        (0xC3, 2, "1e2"),
        (0xCE, 4, "86400000"),
        (0xCA, 4, "NaN"),
        (0xCA, 4, "inf"),
        (0xCA, 4, ".5"),
        (0xCA, 4, "5."),
        (0xCA, 4, "1e"),
        (0xCA, 4, "1.2.3"),
        (0xCA, 4, "1e999"),
        (0xCB, 8, "Infinity"),
    ] {
        let params = [scalar_param("BadLit", cip_data_type, byte_len, bad_default)];
        assert_eq!(
            base.with_vendor_params(&params).validate(),
            Err(Error::InvalidVendorParam {
                name: "default_decimal",
            }),
            "invalid literal {bad_default:?} for CIP type 0x{cip_data_type:02X} must be rejected"
        );
    }

    // Valid literals across CIP scalar types.
    let valid_params = [
        scalar_param("BoolFlag", 0xC1, 1, "1"),
        scalar_param("SignedByte", 0xC2, 1, "-128"),
        scalar_param("SignedWord", 0xC3, 2, "+42"),
        scalar_param("FloatSci", 0xCA, 4, "-2.5E-3"),
        scalar_param("DoubleExp", 0xCB, 8, "1e5"),
    ];
    assert_eq!(base.with_vendor_params(&valid_params).validate(), Ok(()));
}

#[test]
fn float_defaults_follow_eds_limits_before_binary_rounding() {
    let desc = full_emfc_descriptor();
    for (ty, len, accepted, rejected) in [
        (0xCA, 4, "16777216", "16777217"),
        (0xCB, 8, "-9007199254740992", "-9007199254740993"),
        (0xCA, 4, "999999999999999.9", "9999999999999999.9"),
        (0xCA, 4, "1.0000000000E+00", "1.00000000000E+00"),
        (
            0xCB,
            8,
            "1.00000000000000000E+000",
            "1.000000000000000000E+000",
        ),
        (0xCA, 4, "-3.4028235E+38", "-3.40282351E+38"),
        (0xCA, 4, "1.4012985E-45", "1.4012984E-45"),
        (0xCA, 4, "0.0E-99", "1.0E+001"),
        (
            0xCB,
            8,
            "1.79769313486231570E+308",
            "1.79769313486231571E+308",
        ),
        (
            0xCB,
            8,
            "4.94065645841246544E-324",
            "4.94065645841246543E-324",
        ),
        (0xCB, 8, "0.0E-999", "1.0E-0324"),
    ] {
        let good = [scalar_param("Test", ty, len, accepted)];
        assert_eq!(
            desc.with_vendor_params(&good).validate(),
            Ok(()),
            "{accepted}"
        );
        let bad = [scalar_param("Test", ty, len, rejected)];
        assert_eq!(
            desc.with_vendor_params(&bad).validate(),
            Err(Error::InvalidVendorParam {
                name: "default_decimal"
            }),
            "{rejected}"
        );
    }
    // Vol. 1 §7-3.6.6.1.5 permits names longer than the Parameter Object limit.
    let long_name = "Measurement in engineering units, channel 1";
    let params = [scalar_param(long_name, 0xCB, 8, "1e5")];
    let eds = render_eds(&desc.with_vendor_params(&params)).expect("valid named parameter");
    assert!(eds.contains(long_name));
    assert!(eds.contains(",, 1.0E+5,"));
}

#[test]
fn device_descriptor_getters_expose_configured_properties() {
    let vendor_assemblies =
        [VendorAssemblySpec::try_new(100, IoDirection::Produced, 8).expect("valid")];
    let vendor_classes = [0x64u16];
    let vendor_params = [VendorParam {
        name: "Gain",
        help: "Filter gain",
        path: (0x64, 1, 1),
        cip_data_type: 0xCA,
        byte_len: 4,
        access: ParamAccess::ReadWrite,
        default_decimal: "1.0",
    }];
    let file = FileMetadata {
        desc_text: "Custom EDS",
        create_date: "04-03-1994",
        create_time: "08:30:00",
        mod_date: "02-29-2024",
        mod_time: "17:45:59",
        eds_major: 2,
        eds_minor: 3,
        home_url: Some("file:///eds/device.eds"),
    };

    let desc = full_emfc_descriptor()
        .with_out_of_box_mac(MacId::new(10).expect("mac 10"))
        .with_supported_baud_rates(SupportedBaudRates::BAUD_250K | SupportedBaudRates::BAUD_500K)
        .with_mac_setting(SettingMechanism::SoftwareOnly)
        .with_baud_setting(SettingMechanism::HardwareSwitchOnly)
        .with_transport(TransportMode::Ucmm)
        .with_io_connections(AllocationChoice::EXPLICIT | AllocationChoice::COS)
        .with_default_poll(Some(14), Some(19))
        .with_vendor_assemblies(&vendor_assemblies)
        .with_vendor_classes(&vendor_classes)
        .with_vendor_params(&vendor_params)
        .with_reset_wait_ms(20_000)
        .with_boi_access(BoiAccess::ReadOnly)
        .with_multiple_service_packet(MultipleServiceSupport::Unsupported)
        .with_file_metadata(file);

    assert_eq!(desc.profile(), ProfileKind::Emfc);
    assert_eq!(desc.capabilities(), DeviceCapabilities::emfc().with_real());
    assert_eq!(desc.identity(), emfc_identity());
    assert_eq!(desc.product_name(), "DP-6000-D");
    assert_eq!(
        desc.vendor_name(),
        "Shenzhen Blue Dynamics Precision Co., Ltd."
    );
    assert_eq!(desc.catalog(), Some("DP-6004-NC-VS-DS"));
    assert_eq!(desc.stc_name(), Some("h06_emfc"));
    assert_eq!(desc.file_metadata(), file);
    assert_eq!(desc.default_mac().get(), 2);
    assert_eq!(desc.out_of_box_mac().get(), 10);
    assert_eq!(desc.default_baud_rate(), BaudRate::Baud500k);
    assert_eq!(
        desc.supported_baud_rates(),
        SupportedBaudRates::BAUD_250K | SupportedBaudRates::BAUD_500K
    );
    assert_eq!(desc.mac_setting(), SettingMechanism::SoftwareOnly);
    assert_eq!(desc.baud_setting(), SettingMechanism::HardwareSwitchOnly);
    assert_eq!(desc.transport(), TransportMode::Ucmm);
    assert_eq!(
        desc.io_connections(),
        AllocationChoice::EXPLICIT | AllocationChoice::COS | AllocationChoice::ACK_SUPPRESS
    );
    assert_eq!(desc.explicit_capacity(), 64);
    assert_eq!(desc.io_capacity(), 16);
    assert_eq!(desc.default_poll_input(), Some(14));
    assert_eq!(desc.default_poll_output(), Some(19));
    assert_eq!(desc.vendor_assemblies(), &vendor_assemblies);
    assert_eq!(desc.vendor_classes(), &vendor_classes);
    assert_eq!(desc.vendor_params(), &vendor_params);
    assert_eq!(desc.gas_calibration_slots(), 5);
    assert_eq!(desc.reset_wait_ms(), 20_000);
    assert_eq!(desc.boi_access(), BoiAccess::ReadOnly);
    assert_eq!(
        desc.multiple_service_packet(),
        MultipleServiceSupport::Unsupported
    );
}

#[test]
fn ack_handler_is_advertised_for_event_support_even_with_optional_suppression() {
    // Vol. 3 Ed. 1.16 §3-13. An acknowledged allocation targets 0x2B/1.
    // §3-5.2 requires support for unacknowledged allocation as well.
    let base = full_emfc_descriptor();
    assert!(!base.uses_ack_handler());
    assert!(!render_stc(&base).expect("Poll only").contains("[<43>]"));

    for events in [
        AllocationChoice::COS,
        AllocationChoice::CYCLIC,
        AllocationChoice::EVENT_MASK,
    ] {
        for option in [AllocationChoice::EMPTY, AllocationChoice::ACK_SUPPRESS] {
            let desc = base.with_io_connections(base.io_connections() | events | option);
            assert!(desc.uses_ack_handler());
            assert!(
                desc.io_connections()
                    .contains(AllocationChoice::ACK_SUPPRESS)
            );
            assert_eq!(desc.class_ids().filter(|&id| id == 0x2b).count(), 1);
            let stc = render_stc(&desc).expect("event-capable STC");
            assert_eq!(stc.matches("[<43>]").count(), 1);
            assert_eq!(
                stc_block_fields(&stc, "02", "IAL").expect("[<02>] IAL")[0],
                "=(1,2,3,4,5,43,48,49,50,51,52)",
                "0x02/1/1 Object_list, supported choices {:?}",
                desc.io_connections()
            );
        }
    }
}

#[test]
fn stc_distinguishes_io_configuration_from_explicit_and_ack_access() {
    // Vol. 3 Table 3-8.10 and Vol. 1 Table 5A-31.3.
    let base = full_emfc_descriptor();
    for (extra, cid) in [
        (AllocationChoice::EMPTY, ""),
        (AllocationChoice::MULTICAST_POLL, "X"),
    ] {
        let desc = base.with_io_connections(base.io_connections() | extra | AllocationChoice::COS);
        let stc = render_stc(&desc).expect("Poll and COS");
        let explicit = stc_block_fields(&stc, "05a", "IAS").expect("explicit");
        let io = stc_block_fields(&stc, "05b", "IAS").expect("I/O");
        for attr in [3, 7] {
            assert_eq!(explicit[attr - 1], "");
            assert_eq!(io[attr - 1], "X");
        }
        assert_eq!(io[4], cid);
        assert_eq!(
            stc_block_fields(&stc, "43", "IAS").expect("Ack access")[2],
            "X"
        );
        assert_eq!(
            stc_block_fields(&stc, "43", "IAL").expect("Ack instance")[2],
            "=(4)"
        );
    }
}

#[test]
fn io_info_compatibility_is_pairwise_and_independent_of_ack_suppression() {
    // Vol. 3 §§3-5.2 and 3-13, Figures 3-13.1/2 and §7-6.9.3.
    let modes = [
        ("Poll", AllocationChoice::POLL, 0x01, 0),
        ("Strobe", AllocationChoice::BIT_STROBE, 0x02, 0),
        ("COS", AllocationChoice::COS, 0x04, 0x08),
        ("Cyclic", AllocationChoice::CYCLIC, 0x08, 0x04),
        ("MulticastPoll", AllocationChoice::MULTICAST_POLL, 0x10, 0),
    ];
    for mask in 1_u16..=0x1f {
        let connections = modes
            .iter()
            .filter(|&&(_, _, bit, _)| mask & bit != 0)
            .fold(AllocationChoice::EXPLICIT, |choice, &(_, flag, _, _)| {
                choice | flag
            });
        let desc = full_emfc_descriptor().with_io_connections(connections);
        let eds = render_eds(&desc).expect("valid combination of supported I/O modes");
        for (name, _, bit, excluded) in modes {
            let key = format!("{name}Info =");
            // Require the indentation to distinguish PollInfo from MulticastPollInfo.
            let header = format!("\n        {key}\n");
            assert_eq!(
                eds.contains(&header),
                mask & bit != 0,
                "{key} for {mask:#06x}"
            );
            if mask & bit != 0 {
                let expected = mask & !excluded;
                assert!(
                    eds.contains(&format!("{header}                0x{expected:04X},")),
                    "{key} compatibility for {mask:#06x}"
                );
            }
        }
        if connections.intersects(AllocationChoice::EVENT_MASK) {
            let suppressed = desc.with_io_connections(connections | AllocationChoice::ACK_SUPPRESS);
            assert_eq!(render_eds(&suppressed).expect("suppressed"), eds);
        }
    }
}

#[test]
fn default_paths_match_the_selected_trigger_and_preserve_absent_directions() {
    let desc = full_emfc_descriptor()
        .with_io_connections(AllocationChoice::EXPLICIT | AllocationChoice::BIT_STROBE);
    let stc = render_stc(&desc).expect("strobe only");
    assert!(stc.contains("MsgGrp Imp | | | | | | |4|2|3| | | |"));
    assert!(stc.contains("IO On Data | |"));
    assert!(stc.contains("IO Off Dat | |"));

    let desc = desc
        .with_io_connections(AllocationChoice::EXPLICIT | AllocationChoice::COS)
        .with_default_poll(Some(14), None);
    let eds = render_eds(&desc).expect("input only");
    assert!(
        eds.contains("COSInfo =\n                0x0004,\n                3,\n                0;")
    );
    let stc = render_stc(&desc).expect("input only");
    assert!(stc.contains("MsgGrp Imp | | | | | | |4|14|3| | | |"));
}

#[test]
fn strobe_mappings_use_one_bit_and_keep_default_references_contiguous() {
    // Vol. 3 §§7-6.7–8 and §7-6.9.1, Output4 and Output5.
    let vendor = [VendorAssemblySpec::try_new(101, IoDirection::Consumed, 1).expect("vendor")];
    let modes = AllocationChoice::EXPLICIT | AllocationChoice::BIT_STROBE;
    let desc = full_emfc_descriptor()
        .with_io_connections(modes)
        .with_vendor_assemblies(&vendor)
        .with_default_poll(Some(21), Some(101));
    let eds = render_eds(&desc).expect("strobe only");
    assert!(
        eds.contains(
            "StrobeInfo =\n                0x0002,\n                4,\n                1;"
        )
    );
    assert!(
        eds.contains("Output1 =\n                1,\n                1,\n                0x0002,")
    );
    assert_eq!(
        parse_eds_io_entries(&eds),
        [
            (IoDirection::Produced, 3, 2, 2),
            (IoDirection::Produced, 8, 2, 6),
            (IoDirection::Produced, 5, 2, 14),
            (IoDirection::Produced, 7, 2, 21),
            (IoDirection::Consumed, 1, 2, 101),
        ]
    );

    // The same path can take a full byte when polled and a bit when strobed.
    let mixed = render_eds(&desc.with_io_connections(modes | AllocationChoice::POLL))
        .expect("strobe and poll");
    assert!(
        mixed.contains(
            "PollInfo =\n                0x0003,\n                5,\n                5;"
        )
    );
    assert!(
        mixed.contains(
            "StrobeInfo =\n                0x0003,\n                5,\n                6;"
        )
    );
    assert!(
        mixed
            .contains("Output5 =\n                1,\n                0,\n                0x0001,")
    );
    assert!(
        mixed
            .contains("Output6 =\n                1,\n                1,\n                0x0002,")
    );
}

#[test]
fn mixed_switch_setting_mechanisms_and_rs01_assemblies() {
    let mixed_switches = full_emfc_descriptor()
        .with_mac_setting(SettingMechanism::SoftwareOnly)
        .with_baud_setting(SettingMechanism::HardwareSwitchOnly);
    let eds_mixed = render_eds(&mixed_switches).expect("mixed switch EDS");
    let stc_mixed = render_stc(&mixed_switches).expect("mixed switch STC");
    assert!(mixed_switches.exposes_switch_attributes());
    assert!(eds_mixed.contains("Instance_Attributes = 1, 2, 3, 4, 5, 6, 7, 8, 9;"));
    assert!(stc_mixed.contains("MAC Set    | |X| |63|"));
    assert!(stc_mixed.contains("CRate Set  |X| | |"));
    let mixed_get = stc_block_fields(&stc_mixed, "03", "IAG").expect("[<03>] IAG");
    assert!(mixed_get.iter().skip(5).take(4).all(|&cell| cell == "X"));
    let mixed_set = stc_block_fields(&stc_mixed, "03", "IAS").expect("[<03>] IAS");
    assert_eq!((mixed_set[0], mixed_set[1]), ("X", ""));

    // RS-01: Assembly 6 and Assembly 18 order Override (0x32/1/5) before Valve (0x32/1/6).
    let assem6_start = eds_mixed.find("Assem6 =").expect("Assem6 present");
    let assem6_block =
        &eds_mixed[assem6_start..eds_mixed.find("Assem7 =").expect("Assem7 after 6")];
    let pos6_ovr = assem6_block
        .find("8, \"20 32 24 01 30 05\"")
        .expect("Assem6 Override");
    let pos6_val = assem6_block
        .find("16, \"20 32 24 01 30 06\"")
        .expect("Assem6 Valve");
    assert!(
        pos6_ovr < pos6_val,
        "Assem6 must encode Override before Valve"
    );

    let assem18_start = eds_mixed.find("Assem18 =").expect("Assem18 present");
    let assem18_block =
        &eds_mixed[assem18_start..eds_mixed.find("Assem19 =").expect("Assem19 after 18")];
    let pos18_ovr = assem18_block
        .find("8, \"20 32 24 01 30 05\"")
        .expect("Assem18 Override");
    let pos18_val = assem18_block
        .find("32, \"20 32 24 01 30 06\"")
        .expect("Assem18 Valve");
    assert!(
        pos18_ovr < pos18_val,
        "Assem18 must encode Override before Valve"
    );
}

#[test]
fn eds_class_attributes_and_stc_object_list_follow_online_profile() {
    use cip_semiconductor_objects::{
        FlowControllerProfile, IntInputs, IntOutputCommand, SemiconductorDevice,
    };
    use devicenet_core::{CipError, ObjectDictionary, Request};

    struct Backend(VendorAssemblySpec);

    impl SemiconductorDevice for Backend {
        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            Ok(IntInputs::default())
        }

        fn apply_int_outputs(&mut self, _: IntOutputCommand) -> Result<(), CipError> {
            Ok(())
        }

        fn vendor_assemblies(&self) -> &[VendorAssemblySpec] {
            core::slice::from_ref(&self.0)
        }
    }

    // CIP Vol. 1 Ed. 3.37 Tables 5A-3.2, 5A-5.3, 6-29.1, 6-39.1, 7-3.5.
    fn compare<const SENSORS: u16>(desc: &DeviceDescriptor<'_>) {
        let app =
            Backend(VendorAssemblySpec::try_new(157, IoDirection::Produced, 4).expect("vendor"));
        let desc = desc
            .with_vendor_assemblies(app.vendor_assemblies())
            .with_vendor_classes(&[0x300, 100]);
        let mut online =
            FlowControllerProfile::<_, SENSORS>::new(Backend(app.0), desc.capabilities());
        let mut classes = vec![1, 2, 3, 5, 100, 0x300];
        online.for_each_class_id(&mut |class| classes.push(class));
        classes.sort_unstable();
        assert_eq!(desc.class_ids().collect::<Vec<_>>(), classes);
        let stc = render_stc(&desc).expect("STC");
        let expected = classes
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let values = stc_block_fields(&stc, "02", "IAL").expect("Message Router IAL");
        assert_eq!(values[0], format!("=({expected})"));

        let eds = render_eds(&desc).expect("EDS");
        let assembly = eds.split_once("[Assembly]\n").expect("Assembly section").1;
        for (id, keyword) in [
            (1, "Revision"),
            (2, "MaxInst"),
            (3, "Number_Of_Static_Instances"),
        ] {
            let mut data = [0; 2];
            assert_eq!(
                online.dispatch(Request::get_attribute(4, 0, id), &mut data),
                Ok(2)
            );
            let value = u16::from_le_bytes(data);
            assert!(
                assembly.contains(&format!("{keyword} = {value};")),
                "{keyword}"
            );
        }
        assert!(assembly.contains("Revision = 3;"));
        assert!(assembly.contains("MaxInst = 157;"));
        for (_, size, _, id) in parse_eds_io_entries(&eds) {
            let mut data = [0; 2];
            assert_eq!(
                online.dispatch(Request::get_attribute(4, id, 4), &mut data),
                Ok(2)
            );
            assert_eq!(u16::from_le_bytes(data), u16::from(size));
        }
        // Vol. 1 Ed. 3.37 Tables 6-29.13 / 6-39.14. The network restriction
        // is determined by the profile regardless of the installed backend.
        let emfc = SENSORS == 3;
        assert_eq!(eds.contains("20 33 24 01 30 07"), emfc);
        let read = stc_block_fields(&stc, "51a", "IAG").expect("Controller IAG");
        let write = stc_block_fields(&stc, "51a", "IAS").expect("Controller IAS");
        assert_eq!(read[6], if emfc { "X" } else { "" });
        assert_eq!(write[6], "");
        let expected = if emfc {
            Ok(2)
        } else {
            Err(CipError::AttributeNotSupported.into())
        };
        assert_eq!(
            online.dispatch(Request::get_attribute(0x33, 1, 7), &mut [0; 4]),
            expected
        );
    }

    for caps in [
        DeviceCapabilities::mfc(),
        DeviceCapabilities::mfc().with_gas_calibration(),
    ] {
        compare::<1>(&DeviceDescriptor::mfc(mfc_identity(), "MFC", "Test", caps));
    }
    for caps in [
        DeviceCapabilities::emfc(),
        DeviceCapabilities::emfc().without_extended_exception(),
    ] {
        compare::<3>(&DeviceDescriptor::emfc(
            emfc_identity(),
            "EMFC",
            "Test",
            caps,
        ));
    }
}

#[test]
fn both_writers_enforce_mandatory_controller_capabilities() {
    for bits in 0..=15 {
        let caps = DeviceCapabilities::from_bits_truncate(bits);
        for desc in [
            DeviceDescriptor::mfc(mfc_identity(), "MFC", "Test", caps),
            DeviceDescriptor::emfc(emfc_identity(), "EMFC", "Test", caps),
        ] {
            // Tables 6-29.1/.6 and 6-39.1/.6. Neither controller profile
            // permits omitting the valve or the floating-point assemblies.
            let required = match desc.profile() {
                ProfileKind::Mfc => DeviceCapabilities::ACTUATOR | DeviceCapabilities::REAL,
                ProfileKind::Emfc => {
                    DeviceCapabilities::ACTUATOR
                        | DeviceCapabilities::REAL
                        | DeviceCapabilities::GAS_CALIBRATION
                }
            };
            if caps.contains(required) {
                assert!(render_stc(&desc).is_ok());
                assert!(render_eds(&desc).is_ok());
            } else {
                let error = Error::MissingProfileCapabilities {
                    profile: desc.profile(),
                    missing: required.difference(caps),
                };
                assert_eq!(render_stc(&desc), Err(error));
                assert_eq!(render_eds(&desc), Err(error));
            }
        }
    }
}

#[test]
fn vendor_parameters_respect_controller_profile_network_access() {
    // Vol. 1 Ed. 3.37 Tables 6-29.13 and 6-39.14.
    let mfc = DeviceDescriptor::mfc(mfc_identity(), "MFC", "Test", DeviceCapabilities::mfc());
    let emfc = full_emfc_descriptor();
    let mut alias = scalar_param("Alias", 0xC3, 2, "0");

    for id in [7, 8, 9] {
        alias.path = (0x33, 1, id);
        let invalid = Err(Error::InvalidVendorParam { name: "path" });
        assert_eq!(mfc.with_vendor_params(&[alias]).validate(), invalid);
        assert_eq!(
            emfc.with_vendor_params(&[alias]).validate(),
            if id == 7 { Ok(()) } else { invalid }
        );
    }
    alias.access = ParamAccess::ReadWrite;
    alias.path = (0x33, 1, 7);
    assert_eq!(
        emfc.with_vendor_params(&[alias]).validate(),
        Err(Error::InvalidVendorParam { name: "access" })
    );
    for path in [(0x33, 1, 6), (0x33, 1, 100), (0x64, 1, 7)] {
        alias.path = path;
        assert_eq!(mfc.with_vendor_params(&[alias]).validate(), Ok(()));
    }
}

#[test]
fn standard_and_vendor_entries_share_contiguous_udint_parameter_ids() {
    // Vol. 1 Ed. 3.37 §7-3.6.6.1. ParamN need not fit a UINT when the
    // device does not implement Parameter object instances.
    let desc = full_emfc_descriptor();
    let base = render_eds(&desc).unwrap();
    let standard_count = base.matches("        Param").count();
    let vendor_count = 65_536 - standard_count;
    let entries = vec![scalar_param("Vendor", 0xc6, 1, "0"); vendor_count];
    let output = render_eds(&desc.with_vendor_params(&entries)).unwrap();
    let ids = output.lines().filter_map(|line| {
        line.trim()
            .strip_prefix("Param")?
            .strip_suffix(" =")?
            .parse::<u32>()
            .ok()
    });
    assert!(ids.eq(1..=65_536));
}

#[test]
fn packed_link_size_and_bytes_share_the_online_epath_codec() {
    // Vol. 1 Ed. 3.37 Table 7-3.26 and Vol. 3 §§7-6.7 and 7-6.8.
    let mut param = scalar_param("Test", 0xc7, 2, "42");
    param.path = (0x04ff, 0xabcd, 0x0cff);
    let entries = [param];
    let desc = full_emfc_descriptor()
        .with_vendor_classes(&[0x04ff])
        .with_vendor_params(&entries);
    let output = render_eds(&desc).unwrap();
    assert!(output.contains(r#"9, "21 FF 04 25 CD AB 31 FF 0C","#));
}

#[test]
fn ordered_and_unsorted_tables_generate_the_same_document_without_mutation() {
    let a = VendorAssemblySpec::try_new(100, IoDirection::Produced, 5).unwrap();
    let b = VendorAssemblySpec::try_new(117, IoDirection::Consumed, 2).unwrap();
    let c = VendorAssemblySpec::try_new(199, IoDirection::Produced, 8).unwrap();
    let sorted = [a, b, c];
    let unordered = [c, a, b];
    let desc = full_emfc_descriptor().with_default_poll(Some(199), Some(117));
    let first = desc
        .with_vendor_classes(&[0x64, 0x300, 0x4ff])
        .with_vendor_assemblies(&sorted);
    let second = desc
        .with_vendor_classes(&[0x300, 0x4ff, 0x64])
        .with_vendor_assemblies(&unordered);
    assert!(first.assemblies().eq(second.assemblies()));
    assert_eq!(render_eds(&first).unwrap(), render_eds(&second).unwrap());
    assert_eq!(render_stc(&first).unwrap(), render_stc(&second).unwrap());
    assert_eq!(second.vendor_assemblies(), &[c, a, b]);
}

#[test]
fn validation_precedes_streaming_and_sink_errors_stop_both_writers() {
    use core::fmt;
    #[derive(Default)]
    struct RejectFirstWrite(usize);
    impl fmt::Write for RejectFirstWrite {
        fn write_str(&mut self, _: &str) -> fmt::Result {
            self.0 += 1;
            Err(fmt::Error)
        }
    }
    let desc = full_emfc_descriptor();
    let invalid = desc.with_vendor_classes(&[0x300, 0x300]);
    let mut sink = RejectFirstWrite::default();
    let duplicate = Err(Error::DuplicateVendorClass(0x300));
    assert_eq!(write_eds(&invalid, &mut sink), duplicate);
    assert_eq!(write_stc_baseline(&invalid, &mut sink), duplicate);
    assert_eq!(sink.0, 0);
    assert_eq!(
        write_eds(&desc, &mut sink as &mut dyn fmt::Write),
        Err(Error::Fmt)
    );
    assert_eq!(sink.0, 1);
    assert_eq!(
        write_stc_baseline(&desc, &mut sink as &mut dyn fmt::Write),
        Err(Error::Fmt)
    );
    assert_eq!(sink.0, 2);
}
