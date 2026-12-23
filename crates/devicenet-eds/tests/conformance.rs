//! Cross-section consistency checks for CIP Vol. 1 Ed. 3.37 and `DeviceNet` Vol. 3 Ed. 1.16.

use cip_semiconductor_objects::{DataType, DeviceCapabilities, VendorAssemblySpec};
use devicenet_core::{Identity, IoDirection, protocol::AllocationChoice};
use devicenet_eds::{
    DEVICE_TYPE_EMFC, DeviceDescriptor, FileMetadata, ParamAccess, VendorParam, write_eds,
    write_stc_baseline,
};

const IDENTITY: Identity = Identity {
    vendor_id: 1,
    device_type: DEVICE_TYPE_EMFC,
    product_code: 2,
    major_revision: 1,
    minor_revision: 1,
    serial_number: 7,
};

fn emfc(id: Identity) -> DeviceDescriptor<'static> {
    DeviceDescriptor::emfc(id, "EMFC", "Vendor", DeviceCapabilities::emfc())
}

fn eds(desc: &DeviceDescriptor<'_>) -> String {
    let mut result = String::new();
    write_eds(desc, &mut result).expect("valid EDS metadata");
    result
}

fn rejected_before_emission(desc: &DeviceDescriptor<'_>) {
    let mut output = String::new();
    let error = desc
        .validate()
        .expect_err("invalid metadata must not be published");
    assert_eq!(write_eds(desc, &mut output), Err(error), "EDS validation");
    assert_eq!(
        write_stc_baseline(desc, &mut output),
        Err(error),
        "STC validation"
    );
    assert!(
        output.is_empty(),
        "rejected metadata must not emit a prefix"
    );
}

#[test]
fn identity_and_file_revision_are_distinct() {
    // §7-3.6.3 imports Identity instance 1 semantics; §7-3.5.3.4 uses two USINTs.
    for invalid in [
        Identity {
            vendor_id: 0,
            ..IDENTITY
        },
        Identity {
            vendor_id: 0xff00,
            ..IDENTITY
        },
        Identity {
            vendor_id: 0xfffb,
            ..IDENTITY
        },
        Identity {
            vendor_id: 0xffff,
            ..IDENTITY
        },
        Identity {
            product_code: 0,
            ..IDENTITY
        },
        Identity {
            minor_revision: 0,
            ..IDENTITY
        },
        Identity {
            serial_number: 0,
            ..IDENTITY
        },
    ] {
        rejected_before_emission(&emfc(invalid));
    }
    let desc = emfc(Identity {
        minor_revision: 255,
        ..IDENTITY
    })
    .with_file_metadata(FileMetadata {
        eds_major: 1,
        eds_minor: 0,
        ..FileMetadata::default()
    });
    let output = eds(&desc);
    assert!(output.contains("Revision = 1.0;"));
    assert!(output.contains("MinRev = 255;"));
    assert!(!output.contains("SerNum"));
    assert!(output.contains("[ParamClass]\n        MaxInst = 0;"));
}

#[test]
fn strobe_fallback_preserves_the_default_numeric_representation() {
    // A 14-byte or 13-byte REAL input cannot be strobed. Pick REAL 14
    // rather than INT 2 so the second connection can open (§6-39.8.1).
    let strobe = AllocationChoice::EXPLICIT | AllocationChoice::BIT_STROBE;
    for input in [18, 23] {
        for modes in [strobe, strobe | AllocationChoice::POLL] {
            let desc = emfc(IDENTITY)
                .with_default_poll(Some(input), Some(20))
                .with_io_connections(modes);
            let text = eds(&desc);
            let info = text
                .split_once("StrobeInfo =")
                .unwrap()
                .1
                .split_once(';')
                .unwrap()
                .0;
            let index = info.split(',').nth(1).unwrap().trim();
            let entry = text
                .split_once(&format!("Input{index} ="))
                .unwrap()
                .1
                .split_once(';')
                .unwrap()
                .0;
            assert!(entry.contains("\"20 04 24 0E 30 03\""), "{entry}");
            assert_eq!(desc.parameter_data_type(), DataType::Real);
            if modes == strobe {
                let mut stc = String::new();
                write_stc_baseline(&desc, &mut stc).unwrap();
                assert!(stc.contains("|4|14|3| | | |"));
            }
        }
    }
}

fn alias(path: (u16, u16, u16), cip_data_type: u8, byte_len: u8) -> VendorParam<'static> {
    VendorParam {
        name: "Alias",
        help: "",
        path,
        cip_data_type,
        byte_len,
        access: ParamAccess::ReadOnly,
        default_decimal: "0",
    }
}

#[test]
fn parameter_aliases_respect_online_instance_type_and_access() {
    // Table 7-3.26 fields 3..6 and Tables 5A-35.2, 5A-36.2.
    let desc = emfc(IDENTITY);
    for invalid in [
        VendorParam {
            access: ParamAccess::ReadWrite,
            ..alias((0x31, 1, 6), 0xc3, 2)
        },
        VendorParam {
            access: ParamAccess::ReadWrite,
            ..alias((0x30, 1, 11), 0xc6, 1)
        },
        alias((0x31, 4, 6), 0xc3, 2),
        alias((0x33, 2, 6), 0xc3, 2),
        alias((0x32, 1, 5), 0xc7, 2),
        alias((0x31, 1, 35), 0xc6, 1),
        alias((0x30, 1, 12), 0xc6, 1),
    ] {
        rejected_before_emission(&desc.with_vendor_params(&[invalid]));
    }
    let good = [alias((0x31, 1, 6), 0xc3, 2), alias((0x32, 1, 5), 0xc6, 1)];
    assert_eq!(desc.with_vendor_params(&good).validate(), Ok(()));
}

#[test]
fn assembly_descriptors_distinguish_raw_members_and_bound_outputs() {
    // Table 7-3.38 bit 0 allows a tool to describe an opaque image.
    // Bits 8..10 = 2 document a write lock on the associated active connection.
    let vendor = [
        VendorAssemblySpec::try_new(100, IoDirection::Produced, 3).unwrap(),
        VendorAssemblySpec::try_new(101, IoDirection::Consumed, 1).unwrap(),
    ];
    let text = eds(&emfc(IDENTITY).with_vendor_assemblies(&vendor));
    for (instance, expected) in [
        (2, "0x0000"),
        (7, "0x0200"),
        (100, "0x0001"),
        (101, "0x0201"),
    ] {
        let body = text
            .split_once(&format!("Assem{instance} ="))
            .unwrap()
            .1
            .split_once(';')
            .unwrap()
            .0;
        let fields: Vec<_> = body.split(',').map(str::trim).collect();
        assert_eq!(fields[3], expected);
        assert!(fields[4].is_empty() && fields[5].is_empty());
        assert_eq!(fields.len() % 2, 0);
        let bits: usize = fields[6..]
            .iter()
            .step_by(2)
            .map(|s| s.parse::<usize>().unwrap())
            .sum();
        assert_eq!(bits, 8 * fields[2].parse::<usize>().unwrap());
    }
}

#[test]
fn vendor_class_statistics_count_distinct_nonzero_linked_instances() {
    let links = [
        alias((0x300, 501, 1), 0xc6, 1),
        alias((0x300, 0, 1), 0xc7, 2),
        alias((0x300, 9, 1), 0xc6, 1),
        alias((0x300, 501, 2), 0xc6, 1),
    ];
    let desc = emfc(IDENTITY)
        .with_vendor_classes(&[0x300, 0x64])
        .with_vendor_params(&links);
    let output = eds(&desc);
    for (id, max, count) in [(768, 501, 2), (100, 1, 1)] {
        let block = output
            .split_once(&format!("[Class{id}_Vendor1]"))
            .unwrap()
            .1
            .split_once('[')
            .unwrap()
            .0;
        assert!(block.contains(&format!("MaxInst = {max};")), "{block}");
        assert!(
            block.contains(&format!("Number_Of_Static_Instances = {count};")),
            "{block}"
        );
    }
}
