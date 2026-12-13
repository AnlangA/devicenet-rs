//! Explicit general/additional CIP error status preservation across local, connected, and fragmented dispatch.
#![cfg(feature = "group2-only")]

use core::cell::Cell;
use devicenet_core::{
    CanFrame, CipClass, CipError, DeclaredDictionary, ExplicitError, ExtendedDictionary, MacId,
    Node, ObjectDictionary, ObjectPath, Request, StaticDictionary, TxOutcome,
};
use devicenet_device::{Device, DeviceConfig, Identity, NoStorage};

struct VendorClass<'a>(&'a Cell<u8>);

impl CipClass for VendorClass<'_> {
    const CLASS_ID: u16 = 0x64;

    fn dispatch(&mut self, request: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
        match request.service {
            0x60 => {
                self.0.set(self.0.get() + 1);
                // Both codes are defined by this vendor's service, not by the transport.
                let general = if request.data.is_empty() { 0x1f } else { 0xd2 };
                Err(ExplicitError::from_codes(general, 0x47).expect("non-zero general status"))
            }
            0x61 => Ok(usize::MAX), // Exercise the outer response capacity guard.
            _ => Err(CipError::ServiceNotSupported.into()),
        }
    }
}

fn device<const EXP_CAP: usize>(
    calls: &Cell<u8>,
) -> Device<impl ObjectDictionary + '_, NoStorage, EXP_CAP> {
    let classes = StaticDictionary::new()
        .with(VendorClass(calls))
        .expect("unique vendor class");
    let extension = DeclaredDictionary::new(classes, |path: ObjectPath, _| {
        matches!(path.class, 0x01 | 0x64)
    });
    Device::new(
        DeviceConfig::group2_only(
            MacId::new(2).expect("valid MAC ID"),
            Identity {
                vendor_id: 1,
                device_type: 0,
                product_code: 1,
                major_revision: 1,
                minor_revision: 0,
                serial_number: 42,
            },
        ),
        ExtendedDictionary::new(StaticDictionary::new(), extension),
    )
}

fn receive(node: &mut impl Node, id: u16, data: &[u8]) {
    node.on_frame(&CanFrame::from_raw(id, data).expect("valid CAN frame"))
        .expect("frame accepted");
}

fn sent(node: &mut impl Node, data: &[u8]) {
    assert_eq!(
        node.pending_frame(),
        Some(&CanFrame::from_raw(0x413, data).expect("valid CAN frame")),
        "expected explicit response frame on 0x413"
    );
    node.tx_result(TxOutcome::Sent);
}

fn allocate(node: &mut impl Node) {
    node.tx_result(TxOutcome::Sent);
    node.on_time(1_000);
    node.tx_result(TxOutcome::Sent);
    node.on_time(2_000);
    receive(node, 0x416, &[1, 0x4b, 3, 1, 1, 1]);
    sent(node, &[1, 0xcb, 0]);
}

#[test]
fn class_status_survives_connected_and_fragmented_dispatch() {
    // CIP Vol. 1 Ed. 3.37, Table B-1.1. DeviceNet Vol. 3 Ed. 1.16 §§2-7.3.4, 2-9.3.
    assert_eq!(ExplicitError::from_codes(0, 0x47), None);
    let calls = Cell::new(0);
    let mut simple = device::<7>(&calls);
    // Local Device::dispatch shares the exact same ExplicitError representation as wire dispatch.
    assert_eq!(
        simple.dispatch(
            Request {
                service: 0x60,
                path: ObjectPath {
                    class: 0x64,
                    instance: 1,
                    attribute: None,
                },
                data: &[],
            },
            &mut [],
        ),
        Err(ExplicitError::from_codes(0x1f, 0x47).unwrap())
    );
    assert_eq!(calls.get(), 1);
    calls.set(0);

    allocate(&mut simple);
    receive(&mut simple, 0x414, &[1, 0x60, 0x64, 1]);
    sent(&mut simple, &[1, 0x94, 0x1f, 0x47]);
    receive(&mut simple, 0x414, &[1, 0x61, 0x64, 1]);
    sent(&mut simple, &[1, 0x94, 0x11, 0xff]);
    receive(&mut simple, 0x414, &[1, 0x10, 1, 1, 1, 4, 0]);
    sent(&mut simple, &[1, 0x94, 0x08, 0xff]);
    receive(&mut simple, 0x414, &[1, 0x10, 3, 1, 6, 0]);
    sent(&mut simple, &[1, 0x94, 0x0e, 0xff]);
    assert_eq!(calls.get(), 1);

    let mut fragmented = device::<32>(&calls);
    allocate(&mut fragmented);
    receive(&mut fragmented, 0x414, &[0xc1, 0, 0x60, 0x64, 1, 1, 2, 3]);
    sent(&mut fragmented, &[0xc1, 0xc0, 0]);
    let last = [0xc1, 0x81, 4, 5];
    receive(&mut fragmented, 0x414, &last);
    assert_eq!(calls.get(), 1);
    sent(&mut fragmented, &[0xc1, 0xc1, 0]);
    assert_eq!(
        fragmented.on_frame(&CanFrame::from_raw(0x414, &last).expect("valid CAN frame")),
        Err(devicenet_device::ReceiveBusy)
    );
    sent(&mut fragmented, &[0x41, 0x94, 0xd2, 0x47]);
    // Vol. 3 §2-10.2: once the unfragmented Explicit Response leaves CAN, reception is retired.
    receive(&mut fragmented, 0x414, &last);
    assert_eq!(calls.get(), 2);
    assert!(fragmented.pending_tx().is_none());
}
