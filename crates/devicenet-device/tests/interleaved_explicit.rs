//! Concurrent explicit messaging over predefined Instance 1 and dynamic UCMM Instance 6 ports.
#![cfg(feature = "ucmm")]

use devicenet_core::{
    CanFrame, CipError, ExplicitError, MacId, ObjectDictionary, Request, TxOutcome,
};
#[cfg(feature = "poll")]
use devicenet_device::{AssemblyEndpoint, IoMapping};
use devicenet_device::{Device, DeviceConfig, DeviceMode, Identity, NoStorage};

const N: usize = 34;
const N_U8: u8 = 34;
type Endpoint = Device<Application, NoStorage, N, 16>;

#[derive(Default)]
struct Application {
    writes: usize,
    value: [u8; 6],
    aux_writes: usize,
    aux_value: [u8; 6],
    poll_reads: usize,
}

impl ObjectDictionary for Application {
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        match (
            req.service,
            req.path.class,
            req.path.instance,
            req.path.attribute,
        ) {
            (0x10, 0x64, 1, Some(1)) => {
                self.value = req
                    .data
                    .try_into()
                    .map_err(|_err| CipError::InvalidParameter)?;
                self.writes += 1;
                Ok(0)
            }
            (0x10, 0x64, 1, Some(3)) => {
                self.aux_value = req
                    .data
                    .try_into()
                    .map_err(|_err| CipError::InvalidParameter)?;
                self.aux_writes += 1;
                Ok(0)
            }
            (0x0e, 0x64, 1, Some(2)) => {
                out.get_mut(..10)
                    .ok_or(CipError::ReplyDataTooLarge)?
                    .copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
                Ok(10)
            }
            (0x0e, 4, 8, Some(3)) => {
                self.poll_reads += 1;
                *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = self.value[0];
                Ok(1)
            }
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

#[derive(Clone, Copy)]
struct Route {
    request: u16,
    response: u16,
    header: u8,
    instance: u8,
}

const DYNAMIC: Route = Route {
    request: 0x701,
    response: 0x605,
    header: 5,
    instance: 6,
};
const PREDEFINED: Route = Route {
    request: 0x42c,
    response: 0x42b,
    header: 1,
    instance: 1,
};

fn frame(id: u16, bytes: &[u8]) -> CanFrame {
    CanFrame::from_raw(id, bytes).expect("valid test CAN frame")
}

fn expect_tx(node: &mut Endpoint, id: u16, bytes: &[u8]) {
    assert_eq!(
        node.pending_frame(),
        Some(&frame(id, bytes)),
        "expected pending CAN frame on 0x{id:03x}"
    );
    node.tx_result(TxOutcome::Sent);
}

fn exchange(node: &mut Endpoint, route: Route, bytes: &[u8], response: &[u8]) {
    node.on_frame(&frame(route.request, bytes))
        .expect("frame accepted");
    expect_tx(node, route.response, response);
}

fn connected() -> Endpoint {
    connected_on(DYNAMIC, 0x34, 0)
}

fn connected_on(dynamic: Route, selector: u8, negotiated_ids: u8) -> Endpoint {
    let mut node = Endpoint::new(
        DeviceConfig::new(
            MacId::new(5).expect("valid MAC ID"),
            Identity {
                vendor_id: 0x1234,
                device_type: 1,
                product_code: 2,
                major_revision: 1,
                minor_revision: 1,
                serial_number: 41,
            },
        )
        .with_mode(DeviceMode::Ucmm),
        Application::default(),
    );
    node.tx_result(TxOutcome::Sent);
    node.on_time(1000);
    node.tx_result(TxOutcome::Sent);
    node.on_time(2000);
    node.on_frame(&frame(0x781, &[5, 0x4b, 0, selector]))
        .expect("UCMM open accepted");
    expect_tx(
        &mut node,
        0x745,
        &[1, 0xcb, 0, negotiated_ids, dynamic.instance, 0],
    );
    exchange(
        &mut node,
        dynamic,
        &[dynamic.header, 0x4b, 3, 1, 1, 1],
        &[1, 0xcb, 0],
    );
    node
}

#[test]
fn negotiated_group_one_and_group_two_use_their_assigned_ids_alongside_predefined_ports() {
    // Vol. 3 Ed. 1.16 §§2-2, 2-7.2.3. The dynamic Group 2 consumes on
    // ID 1 and produces on ID 0. Predefined explicit messages use IDs 4/3.
    for (route, selector, ids) in [
        (
            Route {
                request: 0x101,
                response: 5,
                header: 5,
                instance: 6,
            },
            0x04,
            0,
        ),
        (
            Route {
                request: 0x429,
                response: 0x428,
                header: 1,
                instance: 6,
            },
            0x10,
            0x10,
        ),
    ] {
        let mut node = connected_on(route, selector, ids);
        exchange(
            &mut node,
            route,
            &[route.header, 0x0e, 0x64, 1, 2],
            &[0x81, 0, 0x8e, 1, 2, 3, 4, 5],
        );
        // Predefined port (Instance 1) owns an independent explicit fragmentation engine,
        // so it accepts a fragmented first request with ACK status 0 without waiting for Instance 6.
        exchange(
            &mut node,
            PREDEFINED,
            &[0x81, 0, 0x10, 0x64, 1, 1, 1, 2],
            &[0x81, 0xc0, 0],
        );
        exchange(
            &mut node,
            route,
            &[route.header | 0x80, 0xc0, 0],
            &[0x81, 0x81, 6, 7, 8, 9, 10],
        );
        node.on_frame(&frame(route.request, &[route.header | 0x80, 0xc1, 0]))
            .unwrap();
        assert!(node.pending_tx().is_none());
        node.on_frame(&frame(PREDEFINED.request, &[0x81, 0x81, 3, 4, 5, 6]))
            .unwrap();
        expect_tx(&mut node, PREDEFINED.response, &[0x81, 0xc1, 0]);
        expect_tx(&mut node, PREDEFINED.response, &[1, 0x90]);
        assert_eq!(node.dictionary().writes, 1);
        assert_eq!(node.dictionary().value, [1, 2, 3, 4, 5, 6]);
        exchange(
            &mut node,
            PREDEFINED,
            &[1, 0x0e, 5, 1, 7],
            &[1, 0x8e, N_U8, 0],
        );
    }
}

#[test]
fn both_explicit_connections_advertise_the_attached_message_body_capacity() {
    // Vol. 1 Ed. 3.37 §§3-4.5.7–3-4.5.8; Vol. 3 Ed. 1.16 §§2-7.2, 3-5.2.
    let mut node = connected();
    for route in [DYNAMIC, PREDEFINED] {
        for instance in [DYNAMIC.instance, PREDEFINED.instance] {
            for attr in [7, 8] {
                exchange(
                    &mut node,
                    route,
                    &[route.header, 0x0e, 5, instance, attr],
                    &[1, 0x8e, N_U8, 0],
                );
            }
        }
    }
}

#[test]
fn concurrent_multiframe_explicit_on_instance1_and_instance6_never_starve() {
    // Dual independent explicit ports (Instance 1 Predefined & Instance 6 UCMM):
    // concurrent multi-frame explicit transfers with identical XID 0 both succeed
    // without blocking, starving, or corrupting each other.
    for (first_port, second_port) in [(DYNAMIC, PREDEFINED), (PREDEFINED, DYNAMIC)] {
        let mut node = connected();
        exchange(
            &mut node,
            first_port,
            &[first_port.header | 0x80, 0, 0x10, 0x64, 1, 1, 1, 2],
            &[0x81, 0xc0, 0],
        );
        exchange(
            &mut node,
            second_port,
            &[second_port.header | 0x80, 0, 0x10, 0x64, 1, 3, 9, 8],
            &[0x81, 0xc0, 0],
        );
        // Single-frame exchange on Instance 1/6 cannot clobber the other port's partial write;
        // on the same port an unfragmented request resets only that port's partial buffer.
        assert_eq!(node.dictionary().writes, 0);
        assert_eq!(node.dictionary().aux_writes, 0);

        node.on_frame(&frame(
            first_port.request,
            &[first_port.header | 0x80, 0x81, 3, 4, 5, 6],
        ))
        .unwrap();
        expect_tx(&mut node, first_port.response, &[0x81, 0xc1, 0]);
        expect_tx(&mut node, first_port.response, &[1, 0x90]);

        node.on_frame(&frame(
            second_port.request,
            &[second_port.header | 0x80, 0x81, 7, 6, 5, 4],
        ))
        .unwrap();
        expect_tx(&mut node, second_port.response, &[0x81, 0xc1, 0]);
        expect_tx(&mut node, second_port.response, &[1, 0x90]);

        assert_eq!(node.dictionary().writes, 1);
        assert_eq!(node.dictionary().value, [1, 2, 3, 4, 5, 6]);
        assert_eq!(node.dictionary().aux_writes, 1);
        assert_eq!(node.dictionary().aux_value, [9, 8, 7, 6, 5, 4]);
    }
}

#[cfg(feature = "poll")]
#[test]
fn ucmm_device_natively_runs_predefined_poll_alongside_ucmm_explicit() {
    let mut node = Endpoint::new(
        DeviceConfig::new(
            MacId::new(5).unwrap(),
            Identity {
                vendor_id: 1,
                device_type: 1,
                product_code: 2,
                major_revision: 1,
                minor_revision: 1,
                serial_number: 41,
            },
        )
        .with_mode(DeviceMode::Ucmm),
        Application::default(),
    );
    node.configure_poll(IoMapping::new(AssemblyEndpoint::new(8, 1), None))
        .unwrap();
    node.tx_result(TxOutcome::Sent);
    node.on_time(1000);
    node.tx_result(TxOutcome::Sent);
    node.on_time(2000);
    node.on_frame(&frame(0x781, &[5, 0x4b, 0, 0x34])).unwrap();
    expect_tx(&mut node, 0x745, &[1, 0xcb, 0, 0, DYNAMIC.instance, 0]);
    exchange(
        &mut node,
        DYNAMIC,
        &[DYNAMIC.header, 0x4b, 3, 1, 2, 1],
        &[1, 0xcb, 0],
    );
    exchange(
        &mut node,
        DYNAMIC,
        &[DYNAMIC.header, 0x10, 5, 2, 9, 100, 0],
        &[1, 0x90, 100, 0],
    );
    // Multi-frame write over UCMM sets value[0] = 0x5A
    exchange(
        &mut node,
        DYNAMIC,
        &[DYNAMIC.header | 0x80, 0, 0x10, 0x64, 1, 1, 0x5a, 2],
        &[0x81, 0xc0, 0],
    );
    node.on_frame(&frame(
        DYNAMIC.request,
        &[DYNAMIC.header | 0x80, 0x81, 3, 4, 5, 6],
    ))
    .unwrap();
    expect_tx(&mut node, DYNAMIC.response, &[0x81, 0xc1, 0]);
    expect_tx(&mut node, DYNAMIC.response, &[1, 0x90]);
    // Predefined Poll runs natively on the same UCMM device
    node.on_frame(&frame(0x42d, &[])).unwrap();
    expect_tx(&mut node, 0x3c5, &[0x5a]);
    assert_eq!(node.dictionary().poll_reads, 1);
}

#[test]
fn producer_acks_on_one_port_remain_isolated_from_other_port_traffic() {
    // Vol. 3 Ed. 1.16 §2-9.3 tables 2-9.5/6.
    for (holder, other) in [(DYNAMIC, PREDEFINED), (PREDEFINED, DYNAMIC)] {
        let mut node = connected();
        exchange(
            &mut node,
            holder,
            &[holder.header, 0x0e, 0x64, 1, 2],
            &[0x81, 0, 0x8e, 1, 2, 3, 4, 5],
        );
        // Unrelated single-frame request on the other port finishes immediately without affecting holder's TX.
        exchange(
            &mut node,
            other,
            &[other.header, 0x0e, 1, 1, 1],
            &[1, 0x8e, 0x34, 0x12],
        );
        // Bogus fragment ACK on the other port does not advance holder's fragmented reply.
        node.on_frame(&frame(other.request, &[other.header | 0x80, 0xc0, 0]))
            .unwrap();
        assert!(node.pending_tx().is_none());
        exchange(
            &mut node,
            holder,
            &[holder.header | 0x80, 0xc0, 0],
            &[0x81, 0x81, 6, 7, 8, 9, 10],
        );
        node.on_frame(&frame(holder.request, &[holder.header | 0x80, 0xc1, 0]))
            .unwrap();
        assert!(node.pending_tx().is_none());
    }
}

#[test]
fn traffic_on_one_connection_does_not_restart_the_other_inactivity_timer() {
    // Vol. 1 Ed. 3.37 §3-4.6.2: an explicit connection is timed per validated receive event.
    for (expiring, live) in [(DYNAMIC, PREDEFINED), (PREDEFINED, DYNAMIC)] {
        let mut node = connected();
        exchange(
            &mut node,
            expiring,
            &[expiring.header, 0x10, 5, expiring.instance, 9, 100, 0],
            &[1, 0x90, 100, 0],
        );
        exchange(
            &mut node,
            live,
            &[live.header, 0x10, 5, live.instance, 9, 200, 0],
            &[1, 0x90, 200, 0],
        );
        node.on_time(2399);
        exchange(
            &mut node,
            live,
            &[live.header, 0x0e, 1, 1, 1],
            &[1, 0x8e, 0x34, 0x12],
        );
        node.on_time(2400);
        node.on_frame(&frame(expiring.request, &[expiring.header, 0x0e, 1, 1, 1]))
            .unwrap();
        assert!(node.pending_tx().is_none());
        exchange(
            &mut node,
            live,
            &[live.header, 0x0e, 1, 1, 1],
            &[1, 0x8e, 0x34, 0x12],
        );
    }
}

#[test]
fn expiring_owner_discards_its_partial_request_without_affecting_other_port() {
    // Vol. 3 Ed. 1.16 §2-9.3, Vol. 1 Ed. 3.37 §3-4.6.2.
    for (holder, other) in [(DYNAMIC, PREDEFINED), (PREDEFINED, DYNAMIC)] {
        let mut node = connected();
        exchange(
            &mut node,
            holder,
            &[holder.header, 0x10, 5, holder.instance, 9, 100, 0],
            &[1, 0x90, 100, 0],
        );
        exchange(
            &mut node,
            holder,
            &[holder.header | 0x80, 0, 0x10, 0x64, 1, 1, 1, 2],
            &[0x81, 0xc0, 0],
        );
        node.on_time(2_399);
        exchange(
            &mut node,
            other,
            &[other.header, 0x0e, 1, 1, 1],
            &[1, 0x8e, 0x34, 0x12],
        );
        node.on_time(2_400);
        node.on_frame(&frame(
            holder.request,
            &[holder.header | 0x80, 0x81, 3, 4, 5, 6],
        ))
        .unwrap();
        assert!(node.pending_tx().is_none());
        assert_eq!(node.dictionary().writes, 0);
        exchange(
            &mut node,
            other,
            &[other.header, 0x0e, 1, 1, 1],
            &[1, 0x8e, 0x34, 0x12],
        );
    }
}

#[test]
fn duplicate_final_is_reacknowledged_independently_per_port() {
    // Vol. 3 Ed. 1.16 table 2-9.6. Remember the previous final fragment on each
    // port independently even while the other port completes a multi-frame write.
    let mut node = connected();
    for route in [DYNAMIC, PREDEFINED] {
        exchange(
            &mut node,
            route,
            &[route.header | 0x80, 0, 0x10, 0x64, 1, 1, 1, 2],
            &[0x81, 0xc0, 0],
        );
        if route.instance == PREDEFINED.instance {
            exchange(
                &mut node,
                DYNAMIC,
                &[DYNAMIC.header | 0x80, 0, 0x10, 0x64, 1, 3, 1, 2],
                &[0x81, 0xc0, 0],
            );
            node.on_frame(&frame(
                DYNAMIC.request,
                &[DYNAMIC.header | 0x80, 0x81, 3, 4, 5, 6],
            ))
            .unwrap();
            expect_tx(&mut node, DYNAMIC.response, &[0x81, 0xc1, 0]);
            expect_tx(&mut node, DYNAMIC.response, &[1, 0x90]);
            assert_eq!(node.dictionary().aux_writes, 1);
        }
        node.on_frame(&frame(
            route.request,
            &[route.header | 0x80, 0x81, 3, 4, 5, 6],
        ))
        .unwrap();
        expect_tx(&mut node, route.response, &[0x81, 0xc1, 0]);
        // Duplicate final while unfragmented reply is still queued returns ReceiveBusy.
        assert_eq!(
            node.on_frame(&frame(
                route.request,
                &[route.header | 0x80, 0x81, 3, 4, 5, 6],
            )),
            Err(devicenet_device::ReceiveBusy)
        );
        expect_tx(&mut node, route.response, &[1, 0x90]);
        // Vol. 3 §2-10.2: once the unfragmented Explicit Response leaves CAN, a late stray
        // final fragment is ignored cleanly without re-ACKing or re-dispatching.
        node.on_frame(&frame(
            route.request,
            &[route.header | 0x80, 0x81, 3, 4, 5, 6],
        ))
        .unwrap();
        assert!(node.pending_tx().is_none());
    }
    assert_eq!(node.dictionary().writes, 2);

    // While a fragmented reply is awaiting peer ACK 0, duplicate final request fragment re-ACKs
    // independently per port without clobbering the other port.
    for route in [DYNAMIC, PREDEFINED] {
        exchange(
            &mut node,
            route,
            &[route.header | 0x80, 0, 0x0e, 0x64, 1],
            &[0x81, 0xc0, 0],
        );
        if route.instance == PREDEFINED.instance {
            exchange(
                &mut node,
                DYNAMIC,
                &[DYNAMIC.header | 0x80, 0, 0x10, 0x64, 1, 3, 1, 2],
                &[0x81, 0xc0, 0],
            );
            node.on_frame(&frame(
                DYNAMIC.request,
                &[DYNAMIC.header | 0x80, 0x81, 3, 4, 5, 6],
            ))
            .unwrap();
            expect_tx(&mut node, DYNAMIC.response, &[0x81, 0xc1, 0]);
            expect_tx(&mut node, DYNAMIC.response, &[1, 0x90]);
        }
        node.on_frame(&frame(route.request, &[route.header | 0x80, 0x81, 2]))
            .unwrap();
        expect_tx(&mut node, route.response, &[0x81, 0xc1, 0]);
        expect_tx(
            &mut node,
            route.response,
            &[0x81, 0x00, 0x8e, 1, 2, 3, 4, 5],
        );
        // Duplicate final re-ACK while fragmented response awaits peer ACK 0.
        node.on_frame(&frame(route.request, &[route.header | 0x80, 0x81, 2]))
            .unwrap();
        expect_tx(&mut node, route.response, &[0x81, 0xc1, 0]);
        // Complete fragmented response.
        node.on_frame(&frame(route.request, &[route.header | 0x80, 0xc0, 0]))
            .unwrap();
        expect_tx(&mut node, route.response, &[0x81, 0x81, 6, 7, 8, 9, 10]);
        node.on_frame(&frame(route.request, &[route.header | 0x80, 0xc1, 0]))
            .unwrap();
        assert!(node.pending_tx().is_none());
    }
}

#[test]
fn fragmented_empty_explicit_returns_not_enough_data() {
    for route in [PREDEFINED, DYNAMIC] {
        let mut node = connected();
        exchange(
            &mut node,
            route,
            &[route.header | 0x80, 0x00],
            &[0x81, 0xc0, 0],
        );
        node.on_frame(&frame(route.request, &[route.header | 0x80, 0x81]))
            .unwrap();
        expect_tx(&mut node, route.response, &[0x81, 0xc1, 0]);
        expect_tx(&mut node, route.response, &[1, 0x94, 0x13, 0xff]);
        assert!(node.pending_tx().is_none());
    }
}
