//! Predefined Change-of-State and Cyclic I/O integration tests (`DeviceNet` Vol. 3 Ed. 1.16 §3-13).
#![cfg(all(feature = "group2-only", any(feature = "cos", feature = "cyclic")))]

use devicenet_core::{
    AssemblyEndpoint, CanFrame, CipError, ExplicitError, IoMapping, MacId, ObjectDictionary,
    Request, ResetKind, TxOutcome,
};
use devicenet_device::{
    Device, DeviceConfig, DeviceMode, Identity, NoStorage, PredefinedConnection,
};

#[derive(Default)]
struct Process {
    input: u8,
    received: usize,
    outputs: u16,
    writes: u16,
    last_output: u16,
}

impl ObjectDictionary for Process {
    fn io_data_received(&mut self) {
        self.received += 1;
    }

    fn dispatch(&mut self, request: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        match (
            request.service,
            request.path.class,
            request.path.instance,
            request.path.attribute,
        ) {
            (0x0e, 4, 42 | 44, Some(3)) => {
                out.fill(self.input);
                Ok(out.len())
            }
            (0x10, 4, 43 | 45, Some(3)) if matches!(request.data.len(), 2 | 12) => {
                self.writes += 1;
                self.last_output = request.path.instance;
                let [lo, hi, ..] = *request.data else {
                    return Err(CipError::NotEnoughData.into());
                };
                self.outputs = u16::from_le_bytes([lo, hi]);
                Ok(0)
            }
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

#[cfg(feature = "cyclic")]
#[test]
fn ack_payloads_route_in_both_directions_and_commit_only_on_complete_reassembly() {
    // Vol. 3 Ed. 1.16 §§3-13.3, 3-13.5 and §2-9.2; Vol. 1 Ed. 3.37 §5A-31.6.1.
    let mut node = setup(PredefinedConnection::Cyclic, 2, 2);
    node.configure_ack(IoMapping::new(
        AssemblyEndpoint::new(44, 12),
        AssemblyEndpoint::new(45, 12),
    ))
    .unwrap();
    // Configured forwarding paths survive a port reset. No connection survives it.
    node.reset();
    node.tx_result(TxOutcome::Sent);
    node.on_time(3000);
    node.tx_result(TxOutcome::Sent);
    node.on_time(4000);
    explicit(&mut node, 0x44e, &[1, 0x4b, 3, 1, 0x21, 1], &[1, 0xcb, 0]);
    explicit(&mut node, 0x44c, &[1, 0x0e, 5, 4, 8], &[1, 0x8e, 12, 0]);
    explicit(&mut node, 0x44c, &[1, 0x0e, 5, 2, 7], &[1, 0x8e, 12, 0]);
    explicit(
        &mut node,
        0x44c,
        &[1, 0x10, 5, 2, 9, 100, 0],
        &[1, 0x90, 100, 0],
    );
    explicit(
        &mut node,
        0x44c,
        &[1, 0x10, 5, 4, 9, 100, 0],
        &[1, 0x90, 100, 0],
    );
    deliver(&mut node, 0x349, &[0, 0]);
    let ack_start = frame(0x44a, &[0, 0x34, 0x12, 2, 3, 4, 5, 6]);
    node.on_frame(&ack_start).unwrap();
    assert_eq!(node.dictionary().writes, 0);
    // Oversized final invalidates the old series, leaving the producer's ACK pending.
    send(&mut node, 0x44a, &[0x81, 7, 8, 9, 10, 11, 12]);
    assert_eq!(node.dictionary().writes, 0);
    node.on_time(4016);
    deliver(&mut node, 0x349, &[0, 0]);
    node.on_frame(&ack_start).unwrap();
    send(&mut node, 0x44a, &[0x81, 7, 8, 9, 10, 11]);
    send(&mut node, 0x44a, &[0x81, 7, 8, 9, 10, 11]); // repeated final
    assert_eq!(
        (
            node.dictionary().outputs,
            node.dictionary().last_output,
            node.dictionary().writes
        ),
        (0x1234, 45, 1)
    );
    node.on_time(4032);
    assert!(node.pending_tx().is_none());
    // Valid short and idle productions acknowledge receipt without replacing a fixed output.
    node.on_time(4100);
    deliver(&mut node, 0x349, &[0, 0]);
    send(&mut node, 0x44a, &[0x3f, 1, 2]);
    node.on_time(4116);
    assert!(node.pending_tx().is_none());
    node.on_time(4200);
    deliver(&mut node, 0x349, &[0, 0]);
    send(&mut node, 0x44a, &[0x3f]);
    node.on_time(4216);
    assert!(node.pending_tx().is_none());
    assert_eq!(node.dictionary().writes, 1);
    node.dictionary_mut().input = 0x25;
    send(&mut node, 0x44d, &[0x56, 0x78]);
    deliver(
        &mut node,
        0x3c9,
        &[0, 0x25, 0x25, 0x25, 0x25, 0x25, 0x25, 0x25],
    );
    node.dictionary_mut().input = 0x88;
    deliver(&mut node, 0x3c9, &[0x81, 0x25, 0x25, 0x25, 0x25, 0x25]);
    assert_eq!(
        (
            node.dictionary().outputs,
            node.dictionary().last_output,
            node.dictionary().writes
        ),
        (0x7856, 43, 2)
    );
}

#[cfg(all(feature = "cos", feature = "poll"))]
#[test]
fn acknowledged_poll_remains_independent_of_ack_suppressed_cos() {
    // Vol. 3 Ed. 1.16 figure 3-13.2: Poll and suppressed COS use separate producers.
    let mut node = setup(PredefinedConnection::ChangeOfState, 2, 2);
    node.configure_predefined(
        PredefinedConnection::Poll,
        IoMapping::new(AssemblyEndpoint::new(44, 3), AssemblyEndpoint::new(43, 2)),
    )
    .unwrap();
    explicit(&mut node, 0x44e, &[1, 0x4b, 3, 1, 0x53, 1], &[1, 0xcb, 0]);
    explicit(
        &mut node,
        0x44c,
        &[1, 0x10, 5, 2, 9, 50, 0],
        &[1, 0x90, 50, 0],
    );
    explicit(
        &mut node,
        0x44c,
        &[1, 0x10, 5, 4, 9, 100, 0],
        &[1, 0x90, 100, 0],
    );
    deliver(&mut node, 0x349, &[0; 2]);
    send(&mut node, 0x44d, &[4, 5]);
    deliver(&mut node, 0x3c9, &[0; 3]);
    assert_eq!(node.dictionary().outputs, 0x0504);
    node.dictionary_mut().input = 7;
    node.on_time(2001);
    deliver(&mut node, 0x349, &[7; 2]);
}

#[cfg(all(feature = "cos", feature = "poll"))]
#[test]
fn poll_before_cos_keeps_instance_two_and_reverse_order_is_rejected() {
    // Vol. 3 §3-5.2 and figures 3-13.1/2, including input-only suppressed COS.
    for (output_cos, cos) in [(2, 0x10), (0, 0x50)] {
        let configure_both = || {
            let mut node = setup(PredefinedConnection::ChangeOfState, 2, output_cos);
            node.configure_predefined(
                PredefinedConnection::Poll,
                IoMapping::new(AssemblyEndpoint::new(44, 3), AssemblyEndpoint::new(43, 2)),
            )
            .unwrap();
            node
        };
        let mut poll_first = configure_both();
        explicit(
            &mut poll_first,
            0x44e,
            &[1, 0x4b, 3, 1, 0x03, 1],
            &[1, 0xcb, 0],
        );
        explicit(
            &mut poll_first,
            0x44e,
            &[1, 0x4b, 3, 1, cos, 1],
            &[1, 0xcb, 0],
        );
        explicit(
            &mut poll_first,
            0x44c,
            &[1, 0x0e, 5, 2, 7],
            &[1, 0x8e, 3, 0],
        );
        explicit(
            &mut poll_first,
            0x44c,
            &[1, 0x0e, 5, 4, 7],
            &[1, 0x8e, 2, 0],
        );

        let mut cos_first = configure_both();
        explicit(
            &mut cos_first,
            0x44e,
            &[1, 0x4b, 3, 1, 1 | cos, 1],
            &[1, 0xcb, 0],
        );
        explicit(
            &mut cos_first,
            0x44e,
            &[1, 0x4b, 3, 1, 0x02, 1],
            &[1, 0x94, 0x02, 0x04],
        );
        explicit(
            &mut cos_first,
            0x44c,
            &[1, 0x0e, 3, 1, 5],
            &[1, 0x8e, 1 | cos, 1],
        );
    }
}

#[cfg(feature = "cos")]
#[test]
fn continuous_cos_yields_to_duplicate_mac_defense_between_productions() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-3.1, 2-9.2, 3-13: defend the local MAC
    // without replacing a pending frame or splitting a frozen COS production.
    for size in [2, 12] {
        let mut node = setup(PredefinedConnection::ChangeOfState, size, 0);
        explicit(&mut node, 0x44e, &[1, 0x4b, 3, 1, 0x51, 1], &[1, 0xcb, 0]);
        explicit(
            &mut node,
            0x44c,
            &[1, 0x10, 5, 4, 9, 100, 0],
            &[1, 0x90, 100, 0],
        );
        let pending = node.pending_tx().unwrap();
        let (token, first) = (pending.token, *pending.frame);
        assert_eq!(first.id().raw(), 0x349);
        send(&mut node, 0x44f, &[0, 1, 0, 0x99, 0x88, 0x77, 0x66]);
        node.dictionary_mut().input = 1;
        node.on_time(2001);
        assert!(node.complete_tx(token, TxOutcome::Retry).is_applied());
        assert_eq!(node.pending_frame(), Some(&first));
        assert!(node.complete_tx(token, TxOutcome::Sent).is_applied());
        if size == 12 {
            deliver(&mut node, 0x349, &[0x81, 0, 0, 0, 0, 0]);
        }
        deliver(&mut node, 0x44f, &[0x80, 1, 0, 1, 0, 0, 0]);
        if size == 12 {
            deliver(&mut node, 0x349, &[0, 1, 1, 1, 1, 1, 1, 1]);
            deliver(&mut node, 0x349, &[0x81, 1, 1, 1, 1, 1]);
        } else {
            deliver(&mut node, 0x349, &[1, 1]);
        }
    }
}

#[cfg(feature = "cos")]
#[test]
fn cos_sample_period_zero_wakes_only_on_notify_or_heartbeat() {
    let config = DeviceConfig::new(
        MacId::new(9).unwrap(),
        Identity {
            vendor_id: 1,
            device_type: 1,
            product_code: 1,
            major_revision: 1,
            minor_revision: 1,
            serial_number: 1,
        },
    )
    .with_mode(DeviceMode::Group2Only)
    .with_cos_sample_period_ms(0);
    let mut node = Endpoint::new(config, Process::default());
    node.tx_result(TxOutcome::Sent);
    node.on_time(1000);
    node.tx_result(TxOutcome::Sent);
    node.on_time(2000);
    node.configure_predefined(
        PredefinedConnection::ChangeOfState,
        IoMapping::new(AssemblyEndpoint::new(42, 2), None),
    )
    .unwrap();
    explicit(&mut node, 0x44e, &[1, 0x4b, 3, 1, 0x51, 1], &[1, 0xcb, 0]);
    explicit(
        &mut node,
        0x44c,
        &[1, 0x10, 5, 4, 9, 100, 0],
        &[1, 0x90, 100, 0],
    );
    deliver(&mut node, 0x349, &[0, 0]);
    // With cos_sample_period_ms == 0, advancing time by 1..=50 ms does not sample or wake.
    node.dictionary_mut().input = 0x33;
    node.on_time(2050);
    assert!(node.pending_tx().is_none());
    // Explicit dirty notification immediately samples and transmits.
    node.notify_cos_dirty();
    deliver(&mut node, 0x349, &[0x33, 0x33]);
    // Heartbeat at EPR (100 ms) still emits without dirty notify.
    node.on_time(2150);
    deliver(&mut node, 0x349, &[0x33, 0x33]);
}

type Endpoint = Device<Process, NoStorage, 64, 16>;
fn setup(kind: PredefinedConnection, size: u8, output_size: u8) -> Endpoint {
    let config = DeviceConfig::new(
        MacId::new(9).expect("valid MAC ID"),
        Identity {
            vendor_id: 1,
            device_type: 1,
            product_code: 1,
            major_revision: 1,
            minor_revision: 1,
            serial_number: 1,
        },
    )
    .with_mode(DeviceMode::Group2Only);
    let mut device = Endpoint::new(config, Process::default());
    device.tx_result(TxOutcome::Sent);
    device.on_time(1000);
    device.tx_result(TxOutcome::Sent);
    device.on_time(2000);
    device
        .configure_predefined(
            kind,
            IoMapping::new(
                AssemblyEndpoint::new(42, u16::from(size)),
                AssemblyEndpoint::new(43, u16::from(output_size)),
            ),
        )
        .expect("predefined configuration succeeds");
    device
}
fn frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::from_raw(id, data).expect("valid test CAN frame")
}
fn send(device: &mut Endpoint, id: u16, data: &[u8]) {
    device
        .on_frame(&frame(id, data))
        .expect("test frame accepted");
}
fn deliver(device: &mut Endpoint, id: u16, data: &[u8]) {
    assert_eq!(
        device.pending_frame(),
        Some(&frame(id, data)),
        "expected pending CAN frame 0x{id:03x}"
    );
    device.tx_result(TxOutcome::Sent);
}
fn explicit(device: &mut Endpoint, id: u16, req: &[u8], response: &[u8]) {
    send(device, id, req);
    deliver(device, 0x44b, response);
}

fn assert_ack_settings(node: &mut Endpoint, timer: u16, limit: u8) {
    let mut value = [0; 2];
    assert_eq!(
        node.dispatch(Request::get_attribute(0x2b, 1, 1), &mut value),
        Ok(2),
        "Acknowledge Timer must be a UINT"
    );
    assert_eq!(u16::from_le_bytes(value), timer, "Acknowledge Timer");
    assert_eq!(
        node.dispatch(Request::get_attribute(0x2b, 1, 2), &mut value),
        Ok(1),
        "Retry Limit must be a USINT"
    );
    assert_eq!(value[0], limit, "Retry Limit");
}

#[test]
fn closing_a_producer_preserves_the_handler_until_device_reset() {
    // Vol. 1 §§5A-31.3, 5A-31.6 and Table 5A-31.7. A connection deletion
    // makes the handler inactive. Reopening must use its configured timer.
    for kind in [
        #[cfg(feature = "cos")]
        PredefinedConnection::ChangeOfState,
        #[cfg(feature = "cyclic")]
        PredefinedConnection::Cyclic,
    ] {
        let event = kind.as_u8();
        for (port, request, reply, reallocate) in [
            (0x44e, &[1, 0x4c, 3, 1, event][..], 0xcc, event),
            (0x44e, &[1, 0x4c, 3, 1, event | 1], 0xcc, event | 1),
            (0x44c, &[1, 0x09, 5, 4], 0x89, event),
        ] {
            let mut node = setup(kind, 2, 0);
            explicit(
                &mut node,
                0x44e,
                &[1, 0x4b, 3, 1, event | 1, 1],
                &[1, 0xcb, 0],
            );
            explicit(
                &mut node,
                0x44c,
                &[1, 0x10, 0x2b, 1, 1, 8, 0],
                &[1, 0x90, 8, 0],
            );
            explicit(&mut node, 0x44c, &[1, 0x10, 0x2b, 1, 2, 3], &[1, 0x90]);
            let activate = |node: &mut Endpoint| {
                explicit(node, 0x44c, &[1, 0x10, 5, 4, 9, 100, 0], &[1, 0x90, 100, 0]);
                deliver(node, 0x349, &[0; 2]);
            };
            activate(&mut node);
            for time in [2008, 2016, 2024] {
                node.on_time(time);
                deliver(&mut node, 0x349, &[0; 2]);
            }
            send(&mut node, 0x44a, &[]);
            explicit(&mut node, port, request, &[1, reply]);
            assert_ack_settings(&mut node, 8, 3);
            assert!(node.take_retry_limit_reached());
            assert!(!node.take_retry_limit_reached());
            explicit(
                &mut node,
                0x44e,
                &[1, 0x4b, 3, 1, reallocate, 1],
                &[1, 0xcb, 0],
            );
            activate(&mut node);
            node.on_time(2031);
            assert!(node.pending_tx().is_none());
            node.on_time(2032);
            deliver(&mut node, 0x349, &[0; 2]);
            assert!(!node.take_retry_limit_reached());
            node.reset();
            assert_ack_settings(&mut node, 16, 1);
        }
    }
}

#[test]
fn device_resets_restore_the_inactive_ack_handler_defaults() {
    for reset in [ResetKind::PowerCycle, ResetKind::RestoreDefaults] {
        let kind = if cfg!(feature = "cos") {
            PredefinedConnection::ChangeOfState
        } else {
            PredefinedConnection::Cyclic
        };
        let mut node = setup(kind, 2, 0);
        node.dispatch(Request::set_attribute(0x2b, 1, 1, &[20, 0]), &mut [0; 2])
            .unwrap();
        node.dispatch(Request::set_attribute(0x2b, 1, 2, &[0]), &mut [])
            .unwrap();
        assert_ack_settings(&mut node, 20, 0);
        node.reset_with(reset).unwrap();
        assert_ack_settings(&mut node, 16, 1);
    }
}

#[test]
fn only_consumed_data_notifies_the_supervisor() {
    // CIP Vol. 1 Table 5A-35.12. A production or retry is not the receipt
    // of valid I/O. Both #2 outputs and #4 ACK payloads can carry that event.
    for kind in [
        #[cfg(feature = "cos")]
        PredefinedConnection::ChangeOfState,
        #[cfg(feature = "cyclic")]
        PredefinedConnection::Cyclic,
    ] {
        let mut node = setup(kind, 9, 2);
        node.configure_ack(IoMapping::new(None, AssemblyEndpoint::new(45, 2)))
            .unwrap();
        explicit(
            &mut node,
            0x44e,
            &[1, 0x4b, 3, 1, 1 | kind.as_u8(), 1],
            &[1, 0xcb, 0],
        );
        for instance in [2, 4] {
            explicit(
                &mut node,
                0x44c,
                &[1, 0x10, 5, instance, 9, 100, 0],
                &[1, 0x90, 100, 0],
            );
        }
        for now in [2000, 2016] {
            node.on_time(now);
            deliver(&mut node, 0x349, &[0; 8]);
            deliver(&mut node, 0x349, &[0x81, 0, 0]);
            assert_eq!(node.dictionary().received, 0);
        }
        send(&mut node, 0x44a, &[]);
        send(&mut node, 0x44d, &[]);
        deliver(&mut node, 0x3c9, &[]);
        assert_eq!(node.dictionary().received, 0);
        send(&mut node, 0x44d, &[1, 2]);
        deliver(&mut node, 0x3c9, &[]);
        assert_eq!(node.dictionary().received, 1);
        node.on_time(2100);
        deliver(&mut node, 0x349, &[0; 8]);
        deliver(&mut node, 0x349, &[0x81, 0, 0]);
        assert_eq!(node.dictionary().received, 1);
        send(&mut node, 0x44a, &[3, 4]);
        assert_eq!(node.dictionary().received, 2);
        assert_eq!(node.dictionary().last_output, 45);
    }
}

#[cfg(feature = "cos")]
#[test]
fn acknowledged_cos_uses_independent_input_output_and_ack_ids() {
    // Volume 3 Ed. 1.16 §§3-5, 3-8 and figure 3-13.7; Volume 1 Ed. 3.37 §5A-31.
    let mut node = setup(PredefinedConnection::ChangeOfState, 2, 2);
    explicit(&mut node, 0x44e, &[1, 0x4b, 3, 1, 0x11, 1], &[1, 0xcb, 0]);
    explicit(
        &mut node,
        0x44c,
        &[1, 0x10, 0x2b, 1, 1, 8, 0],
        &[1, 0x90, 8, 0],
    );
    explicit(
        &mut node,
        0x44c,
        &[1, 0x10, 5, 2, 9, 100, 0],
        &[1, 0x90, 100, 0],
    );
    explicit(
        &mut node,
        0x44c,
        &[1, 0x10, 5, 4, 9, 100, 0],
        &[1, 0x90, 100, 0],
    );
    deliver(&mut node, 0x349, &[0, 0]);
    node.on_time(2008);
    deliver(&mut node, 0x349, &[0, 0]); // 8 ms ACK timeout produced one retry.
    assert!(node.take_retry_limit_reached());
    assert!(!node.take_retry_limit_reached());
    send(&mut node, 0x44a, &[]);
    send(&mut node, 0x44d, &[0x34, 0x12]);
    deliver(&mut node, 0x3c9, &[]); // Implicit conn2 ACK, without a Poll input payload.
    assert_eq!(node.dictionary().outputs, 0x1234);
    node.dictionary_mut().input = 0x5a;
    node.on_time(2009);
    deliver(&mut node, 0x349, &[0x5a, 0x5a]);
    send(&mut node, 0x44a, &[]);
    explicit(&mut node, 0x44e, &[1, 0x4c, 3, 1, 0x10], &[1, 0xcc]);
    node.on_time(2110);
    assert!(node.pending_tx().is_none());
}

#[cfg(feature = "cyclic")]
#[test]
fn unacknowledged_cyclic_reassembles_output_and_repeats_a_frozen_input_on_schedule() {
    // Volume 3 Ed. 1.16 §§2-9.2, 3-13; Volume 1 Ed. 3.37 §3-4.6.1.
    let mut node = setup(PredefinedConnection::Cyclic, 12, 12);
    explicit(&mut node, 0x44e, &[1, 0x4b, 3, 1, 0x61, 1], &[1, 0xcb, 0]);
    explicit(
        &mut node,
        0x44c,
        &[1, 0x10, 5, 2, 9, 100, 0],
        &[1, 0x90, 100, 0],
    );
    explicit(
        &mut node,
        0x44c,
        &[1, 0x10, 5, 4, 9, 10, 0],
        &[1, 0x90, 10, 0],
    );
    deliver(&mut node, 0x349, &[0, 0, 0, 0, 0, 0, 0, 0]);
    node.dictionary_mut().input = 7;
    deliver(&mut node, 0x349, &[0x81, 0, 0, 0, 0, 0]);
    send(&mut node, 0x44d, &[0, 1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(node.dictionary().writes, 0);
    send(&mut node, 0x44d, &[0x81, 8, 9, 10, 11, 12]);
    assert_eq!(node.dictionary().writes, 1);
    assert_eq!(node.dictionary().outputs, 0x0201);
    assert!(node.pending_tx().is_none());
    node.on_time(2009);
    assert!(node.pending_tx().is_none());
    node.on_time(2010);
    deliver(&mut node, 0x349, &[0, 7, 7, 7, 7, 7, 7, 7]);
    deliver(&mut node, 0x349, &[0x81, 7, 7, 7, 7, 7]);
}
