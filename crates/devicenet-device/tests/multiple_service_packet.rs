//! Message Router (`0x02`) `Multiple_Service_Packet` (`0x0A`) and `Object_list` sorting tests.
//!
//! Covers CIP Vol. 1 Ed. 3.37 §5A-3, Appendix A-4.10 (Tables A-4.17 & A-4.18),
//! CIP PCTS §4.0 & §6.1.1–6.1.3, and `DeviceNet` Vol. 3 Ed. 1.16 §2-7.3.4 / §10-3.

use devicenet_core::protocol::class_id;
#[cfg(feature = "multiple-service-packet")]
use devicenet_core::protocol::service;
#[cfg(feature = "multiple-service-packet")]
use devicenet_core::{CipClass, ObjectPath, StaticDictionary};
use devicenet_core::{CipError, ExplicitError, MacId, ObjectDictionary, Request};
use devicenet_device::{Device, DeviceConfig, Identity};
#[cfg(feature = "multiple-service-packet")]
use devicenet_device::{DeviceMode, NoStorage};

#[cfg(feature = "multiple-service-packet")]
struct VendorEcho {
    value: u8,
    calls: u8,
}

#[cfg(feature = "multiple-service-packet")]
impl CipClass for VendorEcho {
    const CLASS_ID: u16 = 0x64;

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.calls = self.calls.saturating_add(1);
        match (
            request.service,
            request.path.instance,
            request.path.attribute,
        ) {
            (service::GET_ATTRIBUTE_SINGLE, 1, Some(1)) => {
                *output.first_mut().ok_or(CipError::ReplyDataTooLarge)? = self.value;
                Ok(1)
            }
            (service::SET_ATTRIBUTE_SINGLE, 1, Some(1)) => {
                let &[v] = request.data else {
                    return Err(CipError::InvalidAttributeValue.into());
                };
                self.value = v;
                Ok(0)
            }
            (0x60, 1, _) => {
                Err(ExplicitError::from_codes(0x1F, 0x47).expect("non-zero general status"))
            }
            _ => Err(CipError::ServiceNotSupported.into()),
        }
    }
}

#[cfg(feature = "multiple-service-packet")]
struct HighClass;
#[cfg(feature = "multiple-service-packet")]
impl CipClass for HighClass {
    const CLASS_ID: u16 = 0x0123;

    fn dispatch(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        if request.service == service::GET_ATTRIBUTE_SINGLE
            && request.path == ObjectPath::attribute(0x0123, 0x0456, 0x0007)
        {
            let dst = output.get_mut(..2).ok_or(CipError::ReplyDataTooLarge)?;
            dst.copy_from_slice(&0xBEEFu16.to_le_bytes());
            return Ok(2);
        }
        Err(CipError::ObjectDoesNotExist.into())
    }
}

fn test_identity() -> Identity {
    Identity {
        vendor_id: 0x1234,
        device_type: 0x0027,
        product_code: 0x0042,
        major_revision: 2,
        minor_revision: 5,
        serial_number: 0xCAFE_BABE,
    }
}

#[cfg(feature = "multiple-service-packet")]
fn make_local_device() -> Device<impl ObjectDictionary, NoStorage, 128, 16> {
    let dict = StaticDictionary::new()
        .with(HighClass)
        .expect("unique HighClass")
        .with(VendorEcho { value: 7, calls: 0 })
        .expect("unique VendorEcho");
    Device::new(
        DeviceConfig::new(MacId::new(2).expect("valid MAC ID"), test_identity())
            .with_mode(DeviceMode::Local),
        dict,
    )
}

#[cfg(feature = "multiple-service-packet")]
fn build_msp(subs: &[&[u8]]) -> ([u8; 256], usize) {
    let mut buf = [0u8; 256];
    let count = u16::try_from(subs.len()).expect("sub-request count fits in u16");
    buf.get_mut(0..2)
        .expect("header fits")
        .copy_from_slice(&count.to_le_bytes());
    let mut cursor = 2 + subs.len() * 2;
    for (i, sub) in subs.iter().enumerate() {
        let off = u16::try_from(cursor).expect("offset fits in u16");
        buf.get_mut(2 + i * 2..4 + i * 2)
            .expect("offset slot fits")
            .copy_from_slice(&off.to_le_bytes());
        buf.get_mut(cursor..cursor + sub.len())
            .expect("sub-request fits in 256-byte staging buffer")
            .copy_from_slice(sub);
        cursor += sub.len();
    }
    (buf, cursor)
}

#[cfg(feature = "multiple-service-packet")]
fn msp_req(data: &[u8]) -> Request<'_> {
    Request::service(
        service::MULTIPLE_SERVICE_PACKET,
        class_id::MESSAGE_ROUTER,
        1,
        data,
    )
}

#[cfg(not(feature = "multiple-service-packet"))]
#[test]
fn msp_returns_service_not_supported_when_feature_disabled() {
    // CIP Vol. 1 Ed. 3.37 §5A-3, Appendix A-4.10: optional Multiple_Service_Packet (0x0A)
    // is stripped when the `multiple-service-packet` Cargo feature is disabled.
    use devicenet_core::StaticDictionary;
    use devicenet_core::protocol::service;

    let mut dev: Device<_> = Device::new(
        DeviceConfig::new(MacId::new(2).expect("valid MAC"), test_identity()),
        StaticDictionary::new(),
    );
    let mut out = [0u8; 32];
    let payload = [1, 0, 4, 0, 0x0E, 0x03, 0x20, 0x01, 0x24, 0x01, 0x30, 0x01];
    assert_eq!(
        dev.dispatch(
            Request::service(
                service::MULTIPLE_SERVICE_PACKET,
                class_id::MESSAGE_ROUTER,
                1,
                &payload,
            ),
            &mut out,
        ),
        Err(CipError::ServiceNotSupported.into()),
        "0x0A must return ServiceNotSupported when multiple-service-packet is disabled"
    );
}

#[cfg(feature = "multiple-service-packet")]
#[test]
fn msp_single_and_multiple_services_execute_in_order() {
    // CIP Vol. 1 Ed. 3.37 §5A-3, Appendix A-4.10; CIP PCTS §6.1.1 & §6.1.2.
    let mut dev = make_local_device();
    let mut out = [0u8; 128];

    // 6.1.1: Single GET Identity Vendor ID (0x01/1/1).
    let sub_vendor = [0x0E, 0x03, 0x20, 0x01, 0x24, 0x01, 0x30, 0x01];
    let (pkt, pkt_len) = build_msp(&[&sub_vendor]);
    let n = dev
        .dispatch(msp_req(&pkt[..pkt_len]), &mut out)
        .expect("single MSP must succeed");
    assert_eq!(
        &out[..n],
        &[1, 0, 4, 0, 0x8E, 0, 0, 0, 0x34, 0x12],
        "single MSP reply must carry count, offset 4, MR header, and Vendor ID"
    );

    // 6.1.2: Four GETs on Identity attributes 1..=4 + 16-bit EPATH on 0x0123/0x0456/7
    // + synchronous SET then GET on VendorEcho (0x64/1/1) proving sequential execution.
    let sub_type = [0x0E, 0x03, 0x20, 0x01, 0x24, 0x01, 0x30, 0x02];
    let sub_prod = [0x0E, 0x03, 0x20, 0x01, 0x24, 0x01, 0x30, 0x03];
    let sub_rev = [0x0E, 0x03, 0x20, 0x01, 0x24, 0x01, 0x30, 0x04];
    let sub_wide = [
        0x0E, 0x05, 0x21, 0x00, 0x23, 0x01, 0x25, 0x00, 0x56, 0x04, 0x30, 0x07,
    ];
    let sub_set = [0x10, 0x03, 0x20, 0x64, 0x24, 0x01, 0x30, 0x01, 0x5A];
    let sub_get = [0x0E, 0x03, 0x20, 0x64, 0x24, 0x01, 0x30, 0x01];

    let (pkt, pkt_len) = build_msp(&[
        &sub_vendor,
        &sub_type,
        &sub_prod,
        &sub_rev,
        &sub_wide,
        &sub_set,
        &sub_get,
    ]);
    let n = dev
        .dispatch(msp_req(&pkt[..pkt_len]), &mut out)
        .expect("7-service MSP must succeed");
    assert_eq!(
        u16::from_le_bytes([out[0], out[1]]),
        7,
        "response count must equal 7"
    );
    let expected_offsets: [u16; 7] = [16, 22, 28, 34, 40, 46, 50];
    for (i, &exp_off) in expected_offsets.iter().enumerate() {
        assert_eq!(
            u16::from_le_bytes([out[2 + i * 2], out[3 + i * 2]]),
            exp_off,
            "response offset {i} mismatch"
        );
    }
    assert_eq!(n, 55, "total encoded reply length mismatch");
    assert_eq!(
        &out[16..22],
        &[0x8E, 0, 0, 0, 0x34, 0x12],
        "sub 0 Vendor ID reply mismatch"
    );
    assert_eq!(
        &out[22..28],
        &[0x8E, 0, 0, 0, 0x27, 0x00],
        "sub 1 Device Type reply mismatch"
    );
    assert_eq!(
        &out[28..34],
        &[0x8E, 0, 0, 0, 0x42, 0x00],
        "sub 2 Product Code reply mismatch"
    );
    assert_eq!(
        &out[34..40],
        &[0x8E, 0, 0, 0, 2, 5],
        "sub 3 Revision reply mismatch"
    );
    assert_eq!(
        &out[40..46],
        &[0x8E, 0, 0, 0, 0xEF, 0xBE],
        "sub 4 16-bit EPATH reply mismatch"
    );
    assert_eq!(&out[46..50], &[0x90, 0, 0, 0], "sub 5 SET reply mismatch");
    assert_eq!(
        &out[50..55],
        &[0x8E, 0, 0, 0, 0x5A],
        "sub 6 GET must observe value written by sub 5"
    );
}

#[cfg(feature = "multiple-service-packet")]
#[test]
fn msp_embedded_errors_return_0x1e_and_encode_every_reply() {
    // CIP Vol. 1 Ed. 3.37 §A-4.10.1 req 4 & 7; CIP PCTS §6.1.3; Vol. 3 §10-3.
    let mut dev = make_local_device();
    let mut out = [0xAAu8; 128];

    // 3 successful Identity GETs + failing Message Router attr 5 (0x14)
    // + vendor additional status (0x1F, 0x47) + nested 0x0A (0x08) + service > 0x7F (0x08)
    // + bad EPATH segment (0x04) + final successful GET proving execution continues to the end.
    let sub_vendor = [0x0E, 0x03, 0x20, 0x01, 0x24, 0x01, 0x30, 0x01];
    let sub_mr_bad_attr = [0x0E, 0x03, 0x20, 0x02, 0x24, 0x01, 0x30, 0x05];
    let sub_vendor_add = [0x60, 0x02, 0x20, 0x64, 0x24, 0x01];
    let sub_nested_msp = [
        service::MULTIPLE_SERVICE_PACKET,
        0x02,
        0x20,
        0x02,
        0x24,
        0x01,
        0x01,
        0x00,
        0x04,
        0x00,
        0x0E,
        0x03,
        0x20,
        0x01,
        0x24,
        0x01,
        0x30,
        0x01,
    ];
    let sub_reply_bit = [0x8E, 0x03, 0x20, 0x64, 0x24, 0x01, 0x30, 0x01];
    let sub_bad_epath = [0x0E, 0x02, 0xFF, 0x01, 0x24, 0x01];
    let sub_final_get = [0x0E, 0x03, 0x20, 0x64, 0x24, 0x01, 0x30, 0x01];

    let (pkt, pkt_len) = build_msp(&[
        &sub_vendor,
        &sub_mr_bad_attr,
        &sub_vendor_add,
        &sub_nested_msp,
        &sub_reply_bit,
        &sub_bad_epath,
        &sub_final_get,
    ]);
    let res = dev.dispatch(msp_req(&pkt[..pkt_len]), &mut out);
    assert_eq!(
        res,
        Err(CipError::EmbeddedServiceError.into()),
        "any embedded failure must return 0x1E EmbeddedServiceError"
    );

    assert_eq!(
        u16::from_le_bytes([out[0], out[1]]),
        7,
        "all 7 replies must still be encoded on 0x1E"
    );
    let expected_offsets: [u16; 7] = [16, 22, 26, 32, 36, 40, 44];
    for (i, &exp_off) in expected_offsets.iter().enumerate() {
        assert_eq!(
            u16::from_le_bytes([out[2 + i * 2], out[3 + i * 2]]),
            exp_off,
            "offset {i} mismatch on 0x1E response"
        );
    }
    assert_eq!(
        &out[16..22],
        &[0x8E, 0, 0x00, 0, 0x34, 0x12],
        "sub 0 success reply mismatch"
    );
    assert_eq!(
        &out[22..26],
        &[0x8E, 0, 0x14, 0],
        "sub 1 AttributeNotSupported reply mismatch"
    );
    assert_eq!(
        &out[26..32],
        &[0xE0, 0, 0x1F, 1, 0x47, 0x00],
        "sub 2 vendor error with additional status must encode 1 UINT word"
    );
    assert_eq!(
        &out[32..36],
        &[0x8A, 0, 0x08, 0],
        "sub 3 nested Multiple_Service_Packet must be rejected with 0x08 ServiceNotSupported"
    );
    assert_eq!(
        &out[36..40],
        &[0x8E, 0, 0x08, 0],
        "sub 4 service > 0x7F must be rejected cleanly with 0x08"
    );
    assert_eq!(
        &out[40..44],
        &[0x8E, 0, 0x04, 0],
        "sub 5 bad EPATH must encode 0x04 PathSegmentError"
    );
    assert_eq!(
        &out[44..49],
        &[0x8E, 0, 0x00, 0, 7],
        "sub 6 final valid GET must still execute and encode its reply"
    );
}

#[cfg(feature = "multiple-service-packet")]
#[test]
fn msp_validates_instances_headers_and_offsets() {
    // CIP Vol. 1 Ed. 3.37 Table 5A-3.3, Table A-4.17; CIP PCTS §4.0.
    let mut dev = make_local_device();
    let mut out = [0u8; 64];

    // Instance 0 rejects 0x0A with ServiceNotSupported; Instance 2 rejects with ObjectDoesNotExist.
    assert_eq!(
        dev.dispatch(
            Request::service(
                service::MULTIPLE_SERVICE_PACKET,
                class_id::MESSAGE_ROUTER,
                0,
                &[]
            ),
            &mut out,
        ),
        Err(CipError::ServiceNotSupported.into()),
        "Message Router Class 0 must not support 0x0A"
    );
    assert_eq!(
        dev.dispatch(
            Request::service(
                service::MULTIPLE_SERVICE_PACKET,
                class_id::MESSAGE_ROUTER,
                2,
                &[]
            ),
            &mut out,
        ),
        Err(CipError::ObjectDoesNotExist.into()),
        "Message Router Instance 2 does not exist"
    );

    // Header / offset table validation errors.
    for (payload, expected, label) in [
        (
            &[][..],
            CipError::NotEnoughData,
            "empty payload (CIP PCTS §4.0)",
        ),
        (&[1], CipError::NotEnoughData, "1-byte truncated count"),
        (&[0, 0], CipError::InvalidParameter, "zero service count"),
        (
            &[0, 0, 1],
            CipError::InvalidParameter,
            "zero count with trailing data",
        ),
        (
            &[2, 0, 6, 0],
            CipError::NotEnoughData,
            "truncated offset table",
        ),
        (
            &[1, 0, 3, 0, 0x0E],
            CipError::InvalidParameter,
            "first offset overlaps header",
        ),
        (
            &[1, 0, 5, 0, 0x0E, 0x00],
            CipError::InvalidParameter,
            "first offset skips bytes",
        ),
        (
            &[1, 0, 4, 0],
            CipError::NotEnoughData,
            "first offset points to end (empty sub-request)",
        ),
        (
            &[2, 0, 6, 0, 6, 0, 0x0E],
            CipError::InvalidParameter,
            "duplicate offset (empty sub 0)",
        ),
        (
            &[2, 0, 6, 0, 5, 0, 0x0E],
            CipError::InvalidParameter,
            "non-monotonic offset",
        ),
        (
            &[2, 0, 6, 0, 7, 0, 0x0E],
            CipError::InvalidParameter,
            "last offset points to end (empty sub 1)",
        ),
        (
            &[2, 0, 6, 0, 99, 0, 0x0E],
            CipError::InvalidParameter,
            "offset out of bounds",
        ),
    ] {
        assert_eq!(
            dev.dispatch(msp_req(payload), &mut out),
            Err(expected.into()),
            "header check failed for case: {label}"
        );
    }
}

#[cfg(feature = "multiple-service-packet")]
#[test]
fn msp_checks_reply_buffer_capacity() {
    // CIP Vol. 1 Ed. 3.37 Appendix A-4.10; DeviceNet Vol. 3 Ed. 1.16 §10-3.
    let mut dev = make_local_device();
    let mut out = [0u8; 64];

    // Buffer overflow check: every output slice shorter than full reply must return 0x11 ReplyDataTooLarge.
    let sub_vendor = [0x0E, 0x03, 0x20, 0x01, 0x24, 0x01, 0x30, 0x01];
    let sub_type = [0x0E, 0x03, 0x20, 0x01, 0x24, 0x01, 0x30, 0x02];
    let (pkt, pkt_len) = build_msp(&[&sub_vendor, &sub_type]);
    let full_len = dev
        .dispatch(msp_req(&pkt[..pkt_len]), &mut out)
        .expect("full buffer succeeds");
    assert_eq!(
        full_len, 18,
        "2x 2-byte GET replies need 6 + 6 + 6 = 18 bytes"
    );
    for cap in 0..full_len {
        assert_eq!(
            dev.dispatch(msp_req(&pkt[..pkt_len]), &mut out[..cap]),
            Err(CipError::ReplyDataTooLarge.into()),
            "buffer size {cap} < {full_len} must return ReplyDataTooLarge"
        );
    }

    // Buffer overflow check for embedded error carrying 1 UINT additional status (needs 6 bytes, not 4).
    let sub_vendor_add = [0x60, 0x02, 0x20, 0x64, 0x24, 0x01];
    let (err_pkt, err_len) = build_msp(&[&sub_vendor_add]);
    for cap in 0..10 {
        assert_eq!(
            dev.dispatch(msp_req(&err_pkt[..err_len]), &mut out[..cap]),
            Err(CipError::ReplyDataTooLarge.into()),
            "additional-status embedded error needs 10 bytes; cap={cap} must return ReplyDataTooLarge"
        );
    }
    assert_eq!(
        dev.dispatch(msp_req(&err_pkt[..err_len]), &mut out[..10]),
        Err(CipError::EmbeddedServiceError.into()),
        "exact 10-byte buffer fits embedded error with additional status"
    );
}

#[test]
fn message_router_object_list_sorts_unsorted_and_duplicate_classes_without_core_sort() {
    struct UnsortedDict;
    impl ObjectDictionary for UnsortedDict {
        fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
            for cls in [
                0x0300, 0x0064, 0x0001, 0x0030, 0x0064, 0x0004, 0x0034, 0x0031,
            ] {
                visit(cls);
            }
        }
        fn dispatch(&mut self, _: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
            Err(CipError::PathDestinationUnknown.into())
        }
    }
    let mut dev: Device<_> = Device::new(
        DeviceConfig::new(MacId::new(2).expect("valid MAC"), test_identity()),
        UnsortedDict,
    );
    let mut out = [0u8; 64];
    let n = dev
        .dispatch(
            Request::get_attribute(class_id::MESSAGE_ROUTER, 1, 1),
            &mut out,
        )
        .expect("Object_list GET must succeed");
    let count = usize::from(u16::from_le_bytes([out[0], out[1]]));
    assert_eq!(
        n,
        2 + count * 2,
        "Object_list length must match 2 + 2*count"
    );
    let expected: [u16; 10] = [0x01, 0x02, 0x03, 0x04, 0x05, 0x30, 0x31, 0x34, 0x64, 0x0300];
    assert_eq!(
        count,
        expected.len(),
        "Object_list must deduplicate built-in and vendor classes"
    );
    for (i, &cls) in expected.iter().enumerate() {
        assert_eq!(
            u16::from_le_bytes([out[2 + i * 2], out[3 + i * 2]]),
            cls,
            "sorted Object_list entry {i} mismatch"
        );
    }
}

#[cfg(all(feature = "group2-only", feature = "multiple-service-packet"))]
fn send_fragmented_g2_request<D: ObjectDictionary>(
    dev: &mut Device<D, NoStorage, 64, 16>,
    wire_req: &[u8],
) {
    use devicenet_core::{CanFrame, TxOutcome};

    let mut off = 0usize;
    let mut frag_idx = 0u8;
    while off < wire_req.len() {
        let end = (off + 6).min(wire_req.len());
        let kind = if off == 0 {
            0x00
        } else if end == wire_req.len() {
            0x80
        } else {
            0x40
        };
        let mut fb = [0u8; 8];
        fb[0] = 0x81; // Frag=1, XID=0, Master MAC=1
        fb[1] = kind | frag_idx;
        let chunk = wire_req.get(off..end).expect("valid chunk range");
        fb.get_mut(2..2 + chunk.len())
            .expect("chunk <= 6 bytes")
            .copy_from_slice(chunk);
        dev.on_frame(
            &CanFrame::from_raw(0x414, fb.get(..2 + chunk.len()).expect("frame <= 8 bytes"))
                .expect("frag"),
        )
        .expect("frag accepted");
        if end < wire_req.len() {
            assert_eq!(
                dev.pending_frame().expect("frag ACK").data(),
                &[0x81, 0xC0 | frag_idx, 0],
                "device must ACK each non-final request fragment"
            );
            dev.tx_result(TxOutcome::Sent);
        } else {
            assert_eq!(
                dev.pending_frame().expect("final frag ACK").data(),
                &[0x81, 0xC0 | frag_idx, 0],
                "device must ACK final request fragment before response"
            );
            dev.tx_result(TxOutcome::Sent);
        }
        off = end;
        frag_idx += 1;
    }
}

#[cfg(all(feature = "group2-only", feature = "multiple-service-packet"))]
#[test]
fn msp_over_group2_explicit_wire_fragments_and_reports_0x1e_and_0x11() {
    // CIP Vol. 1 Ed. 3.37 Appendix A-4.10 & DeviceNet Vol. 3 Ed. 1.16 §§2-7.3.4, 2-9.3.
    use devicenet_core::{CanFrame, TxOutcome};

    let dict = StaticDictionary::new()
        .with(VendorEcho { value: 9, calls: 0 })
        .expect("unique VendorEcho");
    let mut dev: Device<_, NoStorage, 64, 16> = Device::new(
        DeviceConfig::group2_only(MacId::new(2).expect("valid MAC"), test_identity()),
        dict,
    );
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    // Allocate Group 2 Explicit from master MAC 1.
    dev.on_frame(&CanFrame::from_raw(0x416, &[1, 0x4B, 3, 1, 1, 1]).expect("valid alloc"))
        .expect("alloc accepted");
    assert_eq!(
        dev.pending_frame().expect("alloc reply").data(),
        &[1, 0xCB, 0],
        "alloc reply must succeed"
    );
    dev.tx_result(TxOutcome::Sent);

    // Send a 2-subrequest MSP over fragmented Group 2 Explicit (0x414 -> 0x413).
    let sub1 = [0x0E, 0x03, 0x20, 0x01, 0x24, 0x01, 0x30, 0x01]; // Identity Vendor ID
    let sub2 = [0x0E, 0x03, 0x20, 0x01, 0x24, 0x01, 0x30, 0x03]; // Identity Product Code
    let (msp_body, msp_len) = build_msp(&[&sub1, &sub2]);
    let mut wire_req = [0u8; 64];
    wire_req[0] = service::MULTIPLE_SERVICE_PACKET;
    wire_req[1] = 0x02;
    wire_req[2] = 0x01;
    wire_req[3..3 + msp_len].copy_from_slice(&msp_body[..msp_len]);
    send_fragmented_g2_request(&mut dev, &wire_req[..3 + msp_len]);

    // Collect fragmented 0x8A response.
    let mut rsp = [0u8; 64];
    let mut rsp_len = 0usize;
    loop {
        let f = *dev.pending_frame().expect("response fragment pending");
        let d = f.data();
        assert_eq!(d[0], 0x81, "fragmented response header mismatch");
        let ctrl = d[1];
        rsp[rsp_len..rsp_len + d.len() - 2].copy_from_slice(&d[2..]);
        rsp_len += d.len() - 2;
        dev.tx_result(TxOutcome::Sent);
        dev.on_frame(&CanFrame::from_raw(0x414, &[0x81, 0xC0 | (ctrl & 0x3F), 0]).expect("ack"))
            .expect("ack accepted");
        if ctrl >> 6 == 2 {
            break;
        }
    }
    assert_eq!(rsp[0], 0x8A, "positive MSP reply service byte must be 0x8A");
    assert_eq!(
        &rsp[1..rsp_len],
        &[
            2, 0, 6, 0, 12, 0, 0x8E, 0, 0, 0, 0x34, 0x12, 0x8E, 0, 0, 0, 0x42, 0x00
        ],
        "reassembled wire MSP reply payload mismatch"
    );

    // Now send an MSP with 1 valid SET (sets VendorEcho=0x33) and 1 invalid GET (0x02/1/99).
    let sub_set = [0x10, 0x03, 0x20, 0x64, 0x24, 0x01, 0x30, 0x01, 0x33];
    let sub_bad = [0x0E, 0x03, 0x20, 0x02, 0x24, 0x01, 0x30, 0x63];
    let (err_body, err_len) = build_msp(&[&sub_set, &sub_bad]);
    wire_req[3..3 + err_len].copy_from_slice(&err_body[..err_len]);
    send_fragmented_g2_request(&mut dev, &wire_req[..3 + err_len]);
    assert_eq!(
        dev.pending_frame().expect("0x1E error frame").data(),
        &[1, 0x94, 0x1E, 0xFF],
        "wire MSP with failing sub-service must return DeviceNet Error Response 0x94 0x1E 0xFF"
    );
    dev.tx_result(TxOutcome::Sent);

    // Verify sub_set executed even though sub_bad failed.
    let mut check = [0u8; 4];
    assert_eq!(
        dev.dispatch(Request::get_attribute(0x64, 1, 1), &mut check),
        Ok(1),
        "GET VendorEcho must succeed"
    );
    assert_eq!(
        check[0], 0x33,
        "valid sub-service before failing sub-service must have committed"
    );
}

#[cfg(all(feature = "group2-only", feature = "multiple-service-packet"))]
fn make_allocated_g2_device() -> Device<StaticDictionary, NoStorage, 64, 16> {
    use devicenet_core::{CanFrame, TxOutcome};
    use devicenet_device::SwitchConfig;

    let mut dev: Device<StaticDictionary, NoStorage, 64, 16> = Device::new(
        DeviceConfig::group2_only(MacId::new(2).expect("valid MAC"), test_identity())
            .with_switches(SwitchConfig::software(99, 9)),
        StaticDictionary::new(),
    );
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    dev.on_frame(&CanFrame::from_raw(0x416, &[1, 0x4B, 3, 1, 1, 1]).expect("valid alloc"))
        .expect("alloc accepted");
    dev.tx_result(TxOutcome::Sent);
    dev
}

#[cfg(all(feature = "group2-only", feature = "multiple-service-packet"))]
fn send_wire_msp_subs<D: ObjectDictionary>(dev: &mut Device<D, NoStorage, 64, 16>, subs: &[&[u8]]) {
    let (body, len) = build_msp(subs);
    let mut wire_req = [0u8; 64];
    wire_req[0] = service::MULTIPLE_SERVICE_PACKET;
    wire_req[1] = 0x02;
    wire_req[2] = 0x01;
    wire_req
        .get_mut(3..3 + len)
        .expect("wire MSP request fits in 64 bytes")
        .copy_from_slice(body.get(..len).expect("valid body slice"));
    send_fragmented_g2_request(
        dev,
        wire_req.get(..3 + len).expect("valid wire request slice"),
    );
}

#[cfg(all(feature = "group2-only", feature = "multiple-service-packet"))]
#[test]
fn msp_over_wire_executes_identity_reset_after_final_fragment_and_on_0x1e() {
    // CIP Vol. 1 Ed. 3.37 §5A-2.4, App. A-4.10; DeviceNet Vol. 3 Ed. 1.16 §§2-7.3.4, 2-9.3.
    use devicenet_core::{CanFrame, NetworkState, TxOutcome};

    // 1. Positive fragmented 0x8A MSP containing Identity GET + Identity Reset (0x01/1 svc 0x05).
    let mut dev = make_allocated_g2_device();
    let sub_vendor = [0x0E, 0x03, 0x20, 0x01, 0x24, 0x01, 0x30, 0x01];
    let sub_reset = [0x05, 0x02, 0x20, 0x01, 0x24, 0x01, 0x00];
    send_wire_msp_subs(&mut dev, &[&sub_vendor, &sub_reset]);

    let mut rsp = [0u8; 64];
    let mut rsp_len = 0usize;
    let mut fragments = 0u8;
    loop {
        let f = *dev.pending_frame().expect("response fragment pending");
        let d = f.data();
        assert_eq!(d[0], 0x81, "fragmented response header mismatch");
        let ctrl = d[1];
        let is_last = ctrl >> 6 == 2;
        rsp[rsp_len..rsp_len + d.len() - 2].copy_from_slice(&d[2..]);
        rsp_len += d.len() - 2;
        fragments += 1;
        assert_eq!(
            dev.state(),
            NetworkState::Online,
            "device must stay Online before final 0x8A fragment TX confirmation"
        );
        dev.tx_result(TxOutcome::Sent);
        if is_last {
            break;
        }
        assert_eq!(
            dev.state(),
            NetworkState::Online,
            "non-final 0x8A fragment must not trigger Reset early"
        );
        dev.on_frame(&CanFrame::from_raw(0x414, &[0x81, 0xC0 | (ctrl & 0x3F), 0]).expect("ack"))
            .expect("ack accepted");
    }
    assert!(
        fragments >= 2,
        "positive MSP reply must span multiple CAN fragments"
    );
    assert_eq!(
        &rsp[..rsp_len],
        &[
            0x8A, 2, 0, 6, 0, 12, 0, 0x8E, 0, 0, 0, 0x34, 0x12, 0x85, 0, 0, 0
        ],
        "full 0x8A reply must transmit before reset"
    );
    assert_eq!(
        dev.state(),
        NetworkState::Checking,
        "Identity Reset inside wire MSP must execute once final 0x8A fragment is confirmed sent"
    );
    assert_eq!(
        dev.pending_frame().expect("DupMAC probe queued").id().raw(),
        0x417,
        "post-reset DupMAC probe must be queued on MAC 2"
    );

    // 2. Mixed-failure 0x1E MSP containing Identity Reset + invalid attribute GET.
    let mut dev_err = make_allocated_g2_device();
    let sub_bad = [0x0E, 0x03, 0x20, 0x02, 0x24, 0x01, 0x30, 0x63];
    send_wire_msp_subs(&mut dev_err, &[&sub_reset, &sub_bad]);
    assert_eq!(
        dev_err.pending_frame().expect("0x1E error reply").data(),
        &[1, 0x94, 0x1E, 0xFF],
        "mixed-failure MSP must queue unfragmented 0x1E error reply"
    );
    assert_eq!(
        dev_err.state(),
        NetworkState::Online,
        "device must stay Online before 0x1E frame is sent"
    );
    dev_err.tx_result(TxOutcome::Sent);
    assert_eq!(
        dev_err.state(),
        NetworkState::Checking,
        "Identity Reset inside 0x1E MSP must execute once error frame is confirmed sent"
    );
}

#[cfg(all(feature = "group2-only", feature = "multiple-service-packet"))]
#[test]
fn msp_over_wire_executes_mac_change_and_preserves_reset_priority() {
    // DeviceNet Vol. 3 Ed. 1.16 §5-4.2.1; CIP Vol. 1 Ed. 3.37 App. A-4.10.
    use devicenet_core::{CanFrame, NetworkState, TxOutcome};

    // 1. Set MAC_ID (0x03/1/1 -> 7) inside wire MSP applies after final 0x8A fragment.
    let mut dev = make_allocated_g2_device();
    let sub_set_mac = [0x10, 0x03, 0x20, 0x03, 0x24, 0x01, 0x30, 0x01, 7];
    send_wire_msp_subs(&mut dev, &[&sub_set_mac]);
    loop {
        let f = *dev.pending_frame().expect("0x8A fragment");
        let d = f.data();
        assert_eq!(d[0], 0x81, "positive 0x8A reply must be fragmented");
        let ctrl = d[1];
        let is_last = ctrl >> 6 == 2;
        dev.tx_result(TxOutcome::Sent);
        if is_last {
            break;
        }
        dev.on_frame(&CanFrame::from_raw(0x414, &[0x81, 0xC0 | (ctrl & 0x3F), 0]).expect("ack"))
            .expect("ack accepted");
    }
    assert_eq!(
        dev.mac().get(),
        7,
        "Set MAC_ID inside wire MSP must switch active MAC after final 0x8A fragment"
    );
    assert_eq!(
        dev.state(),
        NetworkState::Checking,
        "Set MAC_ID must re-enter DupMAC Checking"
    );

    // 2. Identity Reset followed by Set MAC_ID in the same wire MSP must NOT overwrite Reset.
    let mut dev2 = make_allocated_g2_device();
    let sub_reset = [0x05, 0x02, 0x20, 0x01, 0x24, 0x01, 0x00];
    send_wire_msp_subs(&mut dev2, &[&sub_reset, &sub_set_mac]);
    loop {
        let f = *dev2.pending_frame().expect("0x8A fragment");
        let d = f.data();
        assert_eq!(d[0], 0x81, "positive 0x8A reply must be fragmented");
        let ctrl = d[1];
        let is_last = ctrl >> 6 == 2;
        dev2.tx_result(TxOutcome::Sent);
        if is_last {
            break;
        }
        dev2.on_frame(&CanFrame::from_raw(0x414, &[0x81, 0xC0 | (ctrl & 0x3F), 0]).expect("ack"))
            .expect("ack accepted");
    }
    assert_eq!(
        dev2.state(),
        NetworkState::Checking,
        "Reset must execute after final 0x8A fragment"
    );
    assert_eq!(
        dev2.mac().get(),
        2,
        "Set MAC_ID following Identity Reset in the same MSP must not clobber pending Reset"
    );
}
