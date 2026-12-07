//! UCMM short message-body format negotiation (`DeviceNet` Vol. 3 Ed. 1.16, Table 2-7.4 and §§2-7.2, 2-7.3, 2-9.3, 3-5.1).
#![cfg(feature = "ucmm")]

use devicenet_core::{
    CanFrame, CipClass, CipError, ExplicitError, MacId, Node, Request, StaticDictionary, TxOutcome,
};
use devicenet_device::{Device, DeviceConfig, DeviceMode, Identity, NoStorage, UcmmBodyFormats};

#[derive(Default)]
struct Register<const CLASS: u16> {
    values: [[u8; 4]; 2],
}

impl<const CLASS: u16> CipClass for Register<CLASS> {
    const CLASS_ID: u16 = CLASS;

    fn dispatch(&mut self, request: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        let index = match request.path.instance {
            0x33 => 0,
            0x7833 => 1,
            _ => return Err(CipError::ObjectDoesNotExist.into()),
        };
        let class_hi = CLASS.to_le_bytes()[1];
        let inst_hi = request.path.instance.to_le_bytes()[1];
        match (request.service, request.path.attribute) {
            (0x0e, Some(1)) => {
                out.get_mut(..2)
                    .ok_or(CipError::ReplyDataTooLarge)?
                    .copy_from_slice(&[class_hi, inst_hi]);
                Ok(2)
            }
            (0x10, Some(2)) => {
                let slot = self
                    .values
                    .get_mut(index)
                    .ok_or(CipError::ObjectDoesNotExist)?;
                *slot = request
                    .data
                    .try_into()
                    .map_err(|_err| CipError::InvalidParameter)?;
                Ok(0)
            }
            (0x0e, Some(2)) => {
                let slot = self.values.get(index).ok_or(CipError::ObjectDoesNotExist)?;
                out.get_mut(..4)
                    .ok_or(CipError::ReplyDataTooLarge)?
                    .copy_from_slice(slot);
                Ok(4)
            }
            (0x0e, Some(3)) => {
                let mut data = [0u8, 0, 3, 4, 5, 6, 7, 8];
                data[0] = class_hi;
                data[1] = inst_hi;
                out.get_mut(..8)
                    .ok_or(CipError::ReplyDataTooLarge)?
                    .copy_from_slice(&data);
                Ok(8)
            }
            _ => Err(CipError::AttributeNotSupported.into()),
        }
    }
}

type Dictionary = StaticDictionary<(Register<0x1264>, (Register<0x64>, ()))>;
const CAPACITY: usize = 34;
const CAPACITY_U8: u8 = 34;
type Server = Device<Dictionary, NoStorage, CAPACITY, 16>;

fn identity() -> Identity {
    Identity {
        vendor_id: 1,
        device_type: 1,
        product_code: 1,
        major_revision: 1,
        minor_revision: 0,
        serial_number: 1,
    }
}

fn server() -> Server {
    let dictionary = StaticDictionary::new()
        .with(Register::<0x64>::default())
        .expect("unique register class 0x64")
        .with(Register::<0x1264>::default())
        .expect("unique register class 0x1264");
    let mut server = Server::new(
        DeviceConfig::new(MacId::new(5).expect("valid MAC ID"), identity())
            .with_mode(DeviceMode::Ucmm),
        dictionary,
    );
    server.tx_result(TxOutcome::Sent);
    server.on_time(1000);
    server.tx_result(TxOutcome::Sent);
    server.on_time(2000);
    server
}

#[derive(Clone, Copy)]
struct Route {
    selector: u8,
    assigned: u8,
    request: u16,
    response: u16,
    header: u8,
}

// Client MAC 1, server MAC 5. Start a new server per row for predictable free IDs.
const GROUPS: [Route; 3] = [
    Route {
        selector: 0x04,
        assigned: 0,
        request: 0x101,
        response: 0x005,
        header: 5,
    },
    Route {
        selector: 0x10,
        assigned: 0x10,
        request: 0x429,
        response: 0x428,
        header: 1,
    },
    Route {
        selector: 0x34,
        assigned: 0,
        request: 0x701,
        response: 0x605,
        header: 5,
    },
];

fn receive(node: &mut impl Node, id: u16, bytes: &[u8]) {
    node.on_frame(&CanFrame::from_raw(id, bytes).expect("valid CAN frame"))
        .expect("frame accepted");
}

fn expect(node: &mut impl Node, id: u16, bytes: &[u8]) {
    assert_eq!(
        node.pending_frame(),
        Some(&CanFrame::from_raw(id, bytes).expect("valid CAN frame")),
        "expected pending CAN frame on 0x{id:03x}"
    );
    node.tx_result(TxOutcome::Sent);
}

fn open(node: &mut impl Node, route: Route, requested: u8, selected: u8) {
    receive(node, 0x781, &[5, 0x4b, requested, route.selector]);
    expect(node, 0x745, &[1, 0xcb, selected, route.assigned, 6, 0]);
}

#[test]
fn configure_and_negotiate_a_short_format_while_no_connection_is_active() {
    let mut local: Device<_, NoStorage> = Device::new(
        DeviceConfig::new(MacId::new(5).unwrap(), identity()).with_mode(DeviceMode::Local),
        StaticDictionary::new(),
    );
    assert_eq!(local.ucmm_body_formats(), None);
    assert_eq!(
        local.set_ucmm_body_formats(UcmmBodyFormats::EIGHT_EIGHT),
        Err(CipError::ServiceNotSupported)
    );
    let mut node = server();
    assert_eq!(node.ucmm_body_formats(), Some(UcmmBodyFormats::EIGHT_EIGHT));
    let route = GROUPS[2];
    // Default accepts the preferred short format if supported, otherwise returns its 8/8 alternative.
    open(&mut node, route, 2, 0);
    assert_eq!(
        node.set_ucmm_body_formats(UcmmBodyFormats::ALL),
        Err(CipError::ObjectStateConflict)
    );
    receive(&mut node, 0x781, &[5, 0x4c, 6, 0]);
    expect(&mut node, 0x745, &[1, 0xcc]);
    for invalid in [0, 0x10, 0x81] {
        assert_eq!(UcmmBodyFormats::from_bits(invalid), None);
    }
    let formats = UcmmBodyFormats::EIGHT_SIXTEEN.union(UcmmBodyFormats::SIXTEEN_EIGHT);
    assert_eq!(formats.bits(), 0b1010);
    node.set_ucmm_body_formats(formats).unwrap();
    assert_eq!(node.ucmm_body_formats(), Some(formats));
    // Source ID 0 is cooling down after Close, so the second connection produces on ID 1.
    let reopened = Route {
        assigned: 1,
        response: 0x645,
        ..route
    };
    open(&mut node, reopened, 4, 1);
    receive(&mut node, reopened.request, &[5, 0x0e, 0x64, 0x33, 0x78, 1]);
    expect(&mut node, reopened.response, &[1, 0x8e, 0, 0x78]);
}

#[test]
fn all_short_formats_route_single_and_multiframe_reads_without_address_aliasing() {
    // Explicit literal paths express Table 2-7.4 independently from the implementation encoder.
    let formats: &[(u8, &[u8], [u8; 2])] = &[
        (0, &[0x64, 0x33], [0, 0]),
        (1, &[0x64, 0x33, 0x78], [0, 0x78]),
        (2, &[0x64, 0x12, 0x33, 0x78], [0x12, 0x78]),
        (3, &[0x64, 0x12, 0x33], [0x12, 0]),
    ];
    for route in GROUPS {
        for &(format, path, marker) in formats {
            let mut node = server();
            node.set_ucmm_body_formats(UcmmBodyFormats::ALL).unwrap();
            open(&mut node, route, format, format);
            let mut get = vec![route.header, 0x0e];
            get.extend_from_slice(path);
            get.push(1);
            receive(&mut node, route.request, &get);
            expect(&mut node, route.response, &[1, 0x8e, marker[0], marker[1]]);
            // A truncated path must not be interpreted as a narrower negotiated format.
            receive(&mut node, route.request, &get[..get.len() - 2]);
            expect(&mut node, route.response, &[1, 0x94, 0x13, 0xff]);
            *get.last_mut().unwrap() = 3;
            receive(&mut node, route.request, &get);
            expect(
                &mut node,
                route.response,
                &[0x81, 0, 0x8e, marker[0], marker[1], 3, 4, 5],
            );
            receive(&mut node, route.request, &[route.header | 0x80, 0xc0, 0]);
            expect(&mut node, route.response, &[0x81, 0x81, 6, 7, 8]);
            receive(&mut node, route.request, &[route.header | 0x80, 0xc1, 0]);
            assert!(node.pending_tx().is_none());
        }
    }
}

#[test]
fn dynamic_wide_fragments_and_predefined_narrow_frames_reach_distinct_registers() {
    for route in GROUPS {
        let mut node = server();
        node.set_ucmm_body_formats(UcmmBodyFormats::ALL).unwrap();
        open(&mut node, route, 2, 2);
        // Allocate over the wide dynamic connection. Its reply reports the dynamic format.
        receive(
            &mut node,
            route.request,
            &[route.header, 0x4b, 3, 0, 1, 0, 1, 1],
        );
        expect(&mut node, route.response, &[1, 0xcb, 2]);
        for attribute in [7, 8] {
            for instance in [1, 6] {
                receive(
                    &mut node,
                    route.request,
                    &[route.header, 0x0e, 5, 0, instance, 0, attribute],
                );
                expect(&mut node, route.response, &[1, 0x8e, CAPACITY_U8, 0]);
                receive(&mut node, 0x42c, &[1, 0x0e, 5, instance, attribute]);
                expect(&mut node, 0x42b, &[1, 0x8e, CAPACITY_U8, 0]);
            }
        }
        // Reassembly remembers each port's format independently through final-ACK completion.
        let header = route.header | 0x80;
        receive(
            &mut node,
            route.request,
            &[header, 0, 0x10, 0x64, 0x12, 0x33, 0x78, 2],
        );
        expect(&mut node, route.response, &[0x81, 0xc0, 0]);
        // Predefined port has its own fragmentation engine and writes to 8/8 Register<0x64>/0x33.
        receive(
            &mut node,
            0x42c,
            &[0x81, 0, 0x10, 0x64, 0x33, 2, 0x11, 0x22],
        );
        expect(&mut node, 0x42b, &[0x81, 0xc0, 0]);
        receive(&mut node, 0x42c, &[0x81, 0x81, 0x33, 0x44]);
        expect(&mut node, 0x42b, &[0x81, 0xc1, 0]);
        expect(&mut node, 0x42b, &[1, 0x90]);

        receive(
            &mut node,
            route.request,
            &[header, 0x81, 0xaa, 0xbb, 0xcc, 0xdd],
        );
        expect(&mut node, route.response, &[0x81, 0xc1, 0]);
        expect(&mut node, route.response, &[1, 0x90]);
        receive(
            &mut node,
            route.request,
            &[route.header, 0x0e, 0x64, 0x12, 0x33, 0x78, 2],
        );
        expect(
            &mut node,
            route.response,
            &[1, 0x8e, 0xaa, 0xbb, 0xcc, 0xdd],
        );
        receive(&mut node, 0x42c, &[1, 0x0e, 0x64, 0x33, 2]);
        expect(&mut node, 0x42b, &[1, 0x8e, 0x11, 0x22, 0x33, 0x44]);
    }
}
