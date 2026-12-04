//! `DeviceNet` Vol. 3 Ed. 1.16 §§2-7.3, 2-9.3 and 3-5, with the EMFC
//! assemblies in CIP Vol. 1 Ed. 3.37, Tables 6-39.7/8.

use core::cell::Cell;
use devicenet_core::{CanFrame, CipError, MacId, Node, ReceiveBusy, TxOutcome};
use devicenet_emfc::{
    Device, DeviceCapabilities, DeviceConfig, Emfc, IntInputs, IntUpstream, NoStorage,
    OutputUpdate, SemiconductorDevice, ValveOverride,
};

#[derive(Default)]
struct Plant {
    temperature: Cell<i16>,
    samples: Cell<usize>,
    writes: Cell<usize>,
    last_output: Cell<Option<OutputUpdate>>,
}

struct Application<'a>(&'a Plant);

impl SemiconductorDevice for Application<'_> {
    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities::emfc()
    }

    fn int_inputs(&self) -> IntInputs {
        let plant = self.0;
        plant.samples.set(plant.samples.get() + 1);
        IntInputs {
            status: 0xaa,
            flow: 0x2211,
            setpoint: 0,
            valve: 0,
            override_mode: ValveOverride::Normal,
            upstream: Some(IntUpstream {
                pressure: 0x4433,
                temperature: plant.temperature.get(),
            }),
        }
    }

    fn apply_int_outputs(&mut self, update: OutputUpdate) -> Result<(), CipError> {
        self.0.writes.set(self.0.writes.get() + 1);
        self.0.last_output.set(Some(update));
        Ok(())
    }
}

fn receive(node: &mut impl Node, id: u16, data: &[u8]) {
    node.on_frame(&CanFrame::new(id, data).unwrap()).unwrap();
}

fn sent(node: &mut impl Node, expected: &[u8]) {
    assert_eq!(
        node.pending_tx(),
        Some(&CanFrame::new(0x413, expected).unwrap())
    );
    node.tx_result(TxOutcome::Sent);
}

fn online(plant: &Plant) -> Device<Emfc<Application<'_>>, NoStorage, 34, 16> {
    let mut node = Device::new(
        DeviceConfig::group2_only(
            MacId::new(2).unwrap(),
            devicenet_emfc::identity(1, 1, 1, 0, 1),
        ),
        Emfc::new(Application(plant)),
    );
    node.tx_result(TxOutcome::Sent);
    node.on_time(1_000);
    node.tx_result(TxOutcome::Sent);
    node.on_time(2_000);
    receive(&mut node, 0x416, &[1, 0x4b, 3, 1, 1, 1]);
    sent(&mut node, &[1, 0xcb, 0]);
    receive(&mut node, 0x414, &[1, 0x10, 5, 1, 9, 0, 0]);
    sent(&mut node, &[1, 0x90, 0, 0]);
    node
}

#[test]
fn a_lost_ack_retransmits_the_original_emfc_sample() {
    let plant = Plant::default();
    plant.temperature.set(0x6655);
    let mut node = online(&plant);
    receive(&mut node, 0x414, &[1, 0x0e, 4, 21, 3]);
    let first = [0x81, 0, 0x8e, 0xaa, 0x11, 0x22, 0x33, 0x44];
    sent(&mut node, &first);
    assert_eq!(plant.samples.get(), 1);
    plant.temperature.set(0x4321);
    // CT31.4 GT-2000-D.log records 55–63: ACK count 3 cannot advance a sender at count 0.
    receive(&mut node, 0x414, &[0x81, 0xc3, 0]);
    assert!(node.pending_tx().is_none());
    let retry = node.next_deadline().unwrap();
    node.on_time(retry - 1);
    assert!(node.pending_tx().is_none());
    node.on_time(retry);
    sent(&mut node, &first);
    receive(&mut node, 0x414, &[0x81, 0xc0, 0]);
    sent(&mut node, &[0x81, 0x81, 0x55, 0x66]);
    receive(&mut node, 0x414, &[0x81, 0xc1, 0]);
    assert!(node.pending_tx().is_none());
    assert_eq!(plant.samples.get(), 1);
}

#[test]
fn duplicate_output_fragments_apply_one_complete_emfc_command() {
    let plant = Plant::default();
    let mut node = online(&plant);
    // Assembly 8 writes Override and Setpoint together. Preserve the XID in both ACKs.
    let first = [0xc1, 0, 0x10, 4, 8, 3, 1, 0x34];
    let last = [0xc1, 0x81, 0x12];
    receive(&mut node, 0x414, &first);
    sent(&mut node, &[0xc1, 0xc0, 0]);
    assert_eq!(plant.writes.get(), 0);
    receive(&mut node, 0x414, &first);
    sent(&mut node, &[0xc1, 0xc0, 0]);
    assert_eq!(plant.writes.get(), 0);
    receive(&mut node, 0x414, &last);
    assert_eq!(plant.writes.get(), 0);
    node.tx_result(TxOutcome::Retry);
    assert_eq!(
        node.pending_tx(),
        Some(&CanFrame::new(0x413, &[0xc1, 0xc1, 0]).unwrap())
    );
    // A receiver may signal RX backpressure while its acknowledgment is in the CAN mailbox.
    let _ = node.on_frame(&CanFrame::new(0x414, &last).unwrap());
    assert_eq!(plant.writes.get(), 0);
    sent(&mut node, &[0xc1, 0xc1, 0]);
    assert_eq!(plant.writes.get(), 1);
    sent(&mut node, &[0x41, 0x90]);
    receive(&mut node, 0x414, &last);
    sent(&mut node, &[0xc1, 0xc1, 0]);
    assert!(node.pending_tx().is_none());
    assert_eq!(plant.writes.get(), 1);
    assert_eq!(
        plant.last_output.get(),
        Some(OutputUpdate {
            override_mode: Some(ValveOverride::Closed),
            setpoint: Some(0x1234),
            valve: None,
        })
    );
}

#[test]
fn advertised_connection_capacity_is_enforced_before_dispatch() {
    let plant = Plant::default();
    let mut node = online(&plant);
    for attribute in [7, 8] {
        receive(&mut node, 0x414, &[1, 0x0e, 5, 1, attribute]);
        sent(&mut node, &[1, 0x8e, 34, 0]);
    }
    // CT31.4 GT-2000-D.log records 244–286. The 34-byte body reaches the CIP object
    // (which rejects the wrong Assembly length); 35 bytes fail at the fragment layer.
    let last = [0x81, 0x85, 0, 0, 0, 0, 0];
    for (tail, ack) in [(&last[..6], 0), (&last[..7], 1)] {
        receive(&mut node, 0x414, &[0x81, 0, 0x10, 4, 8, 3, 1, 0]);
        sent(&mut node, &[0x81, 0xc0, 0]);
        for count in 1..=4 {
            receive(&mut node, 0x414, &[0x81, 0x40 | count, 0, 0, 0, 0, 0, 0]);
            sent(&mut node, &[0x81, 0xc0 | count, 0]);
        }
        receive(&mut node, 0x414, tail);
        sent(&mut node, &[0x81, 0xc5, ack]);
        if ack == 0 {
            sent(&mut node, &[1, 0x94, 0x15, 0xff]);
        }
    }
    assert_eq!(plant.writes.get(), 0);
    assert!(node.pending_tx().is_none());
}

#[test]
fn release_and_reallocation_discard_partial_output() {
    let plant = Plant::default();
    let mut node = online(&plant);
    receive(&mut node, 0x414, &[0x81, 0, 0x10, 4, 8, 3, 1, 0x34]);
    sent(&mut node, &[0x81, 0xc0, 0]);
    receive(&mut node, 0x416, &[1, 0x4c, 3, 1, 1]);
    sent(&mut node, &[1, 0xcc]);
    receive(&mut node, 0x416, &[1, 0x4b, 3, 1, 1, 1]);
    sent(&mut node, &[1, 0xcb, 0]);
    receive(&mut node, 0x414, &[0x81, 0x81, 0x12]);
    assert!(node.pending_tx().is_none());
    assert_eq!(plant.writes.get(), 0);
}

#[test]
fn reset_and_bus_off_invalidate_an_unacknowledged_transmit() {
    let plant = Plant::default();
    for inject_bus_off in [false, true] {
        let mut node = online(&plant);
        receive(&mut node, 0x414, &[1, 0x0e, 4, 21, 3]);
        sent(&mut node, &[0x81, 0, 0x8e, 0xaa, 0x11, 0x22, 0x33, 0x44]);
        if inject_bus_off {
            node.bus_off();
            assert!(node.pending_tx().is_none());
            assert!(node.next_deadline().is_none());
        }
        node.reset();
        assert_eq!(node.pending_tx().unwrap().id(), 0x417);
        node.tx_result(TxOutcome::Sent);
        node.on_time(3_000);
        node.tx_result(TxOutcome::Sent);
        node.on_time(4_000);
        receive(&mut node, 0x416, &[1, 0x4b, 3, 1, 1, 1]);
        sent(&mut node, &[1, 0xcb, 0]);
        // An ACK from before network readmission cannot release stale data onto this connection.
        receive(&mut node, 0x414, &[0x81, 0xc0, 0]);
        assert!(node.pending_tx().is_none());
    }
}

#[test]
fn identical_first_fragments_across_reset_have_distinct_driver_tokens() {
    let plant = Plant::default();
    let mut node = online(&plant);
    let read = [1, 0x0e, 4, 21, 3];
    receive(&mut node, 0x414, &read);
    let (stale, &old_frame) = node.pending_transmission().unwrap();
    node.reset();
    node.tx_result(TxOutcome::Sent);
    node.on_time(3_000);
    node.tx_result(TxOutcome::Sent);
    node.on_time(4_000);
    receive(&mut node, 0x416, &[1, 0x4b, 3, 1, 1, 1]);
    sent(&mut node, &[1, 0xcb, 0]);
    receive(&mut node, 0x414, &read);
    let (current, &new_frame) = node.pending_transmission().unwrap();
    assert_eq!(new_frame, old_frame);
    assert_ne!(current, stale);
    assert!(!node.complete_transmission(stale, TxOutcome::Sent));
    assert_eq!(node.pending_transmission(), Some((current, &new_frame)));
    assert!(node.complete_transmission(current, TxOutcome::Sent));
    assert!(!node.complete_transmission(current, TxOutcome::Sent));
}

#[test]
fn ack_arriving_during_a_retry_waits_for_the_driver_completion() {
    let plant = Plant::default();
    let mut node = online(&plant);
    receive(&mut node, 0x414, &[1, 0x0e, 4, 21, 3]);
    let (original, &first) = node.pending_transmission().unwrap();
    assert!(node.complete_transmission(original, TxOutcome::Sent));
    node.on_time(node.next_deadline().unwrap());
    let (retry, &in_flight) = node.pending_transmission().unwrap();
    assert_eq!(first, in_flight);
    assert_ne!(retry, original);
    let ack = CanFrame::new(0x414, &[0x81, 0xc0, 0]).unwrap();
    assert_eq!(node.on_frame(&ack), Err(ReceiveBusy));
    assert_eq!(node.pending_transmission(), Some((retry, &in_flight)));
    assert!(node.complete_transmission(retry, TxOutcome::Sent));
    node.on_frame(&ack).unwrap();
    sent(&mut node, &[0x81, 0x81, 0, 0]);
    assert_eq!(plant.samples.get(), 1);
}
