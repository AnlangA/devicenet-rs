//! Integration tests for `DeviceDiagnostics` counters and `Device::reset_diagnostics`.

#![cfg(feature = "diagnostics")]

use devicenet_core::{CanFrame, MacId, StaticDictionary};
#[cfg(feature = "group2-only")]
use devicenet_core::{CipError, ExplicitError, ObjectDictionary, Request, TxCompletion, TxOutcome};
use devicenet_device::{Device, DeviceConfig, DeviceDiagnostics, DeviceMode, Identity};
#[cfg(feature = "group2-only")]
use devicenet_device::{NetworkState, NoStorage, ReceiveBusy};

fn test_identity() -> Identity {
    Identity {
        vendor_id: 0x1234,
        device_type: 0x1A,
        product_code: 0x0001,
        major_revision: 1,
        minor_revision: 0,
        serial_number: 0x0102_0304,
    }
}

fn frame(id: u16, data: &[u8]) -> CanFrame {
    CanFrame::from_raw(id, data).expect("valid classic CAN frame")
}

#[test]
fn diagnostics_tracks_inactive_state_drops_bus_off_and_reset_persistence() {
    // DeviceNet Vol. 3 Ed. 1.16 §2-3, §5-4.2.4.
    let mut dev: Device<_> = Device::new(
        DeviceConfig::new(MacId::new(2).expect("valid MAC"), test_identity())
            .with_mode(DeviceMode::Local),
        StaticDictionary::new(),
    );
    assert_eq!(
        dev.diagnostics(),
        DeviceDiagnostics::default(),
        "diagnostics must start at zero"
    );

    // Local mode stays AwaitingIdentity -> incoming non-DupMAC frames hit inactive-state drop.
    dev.on_frame(&frame(0x414, &[1, 0x0E, 1, 1, 1]))
        .expect("inactive-state drop returns Ok");
    dev.on_frame(&frame(0x415, &[0x11, 0x22]))
        .expect("inactive-state drop returns Ok");
    assert_eq!(
        dev.diagnostics().rx_frames,
        2,
        "rx_frames must count received frames"
    );
    assert_eq!(
        dev.diagnostics().silent_drop_inactive_state,
        2,
        "non-Online frames must increment silent_drop_inactive_state"
    );

    // bus_off increments both bus_off_counter (0x03/1/4) and diagnostics.bus_off_events.
    dev.bus_off();
    dev.bus_off();
    assert_eq!(dev.bus_off_counter(), 2, "0x03/1/4 counter must be 2");
    assert_eq!(
        dev.diagnostics().bus_off_events,
        2,
        "bus_off_events must track bus_off calls"
    );

    // Device::reset clears bus_off_counter (0x03/1/4) but preserves DeviceDiagnostics.
    dev.reset();
    assert_eq!(dev.bus_off_counter(), 0, "reset clears 0x03/1/4 counter");
    assert_eq!(
        dev.diagnostics().bus_off_events,
        2,
        "diagnostics must survive Device::reset"
    );
    assert_eq!(
        dev.diagnostics().rx_frames,
        2,
        "rx_frames must survive Device::reset"
    );

    dev.reset_diagnostics();
    assert_eq!(
        dev.diagnostics(),
        DeviceDiagnostics::default(),
        "reset_diagnostics must zero every counter"
    );
}

#[cfg(feature = "group2-only")]
struct LongReplyDict;

#[cfg(feature = "group2-only")]
impl ObjectDictionary for LongReplyDict {
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        if req.service == 0x0E && req.path.class == 0x64 && req.path.instance == 1 {
            let dst = out.get_mut(..10).ok_or(CipError::ReplyDataTooLarge)?;
            dst.copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
            return Ok(10);
        }
        Err(CipError::PathDestinationUnknown.into())
    }
}

#[cfg(feature = "group2-only")]
#[test]
fn diagnostics_tracks_waiting_tx_busy_and_bus_off() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-3, 2-7.3.
    let mut dev: Device<LongReplyDict, NoStorage, 32, 16> = Device::new(
        DeviceConfig::group2_only(MacId::new(2).expect("valid MAC"), test_identity()),
        LongReplyDict,
    );
    assert_eq!(
        dev.state(),
        NetworkState::Checking,
        "group2 device starts in Checking"
    );

    // Frame arriving while Checking (waiting for DupMAC) increments silent_drop_inactive_state.
    dev.on_frame(&frame(0x416, &[1, 0x4B, 3, 1, 1, 1]))
        .expect("dropped while Checking");
    assert_eq!(
        dev.diagnostics().silent_drop_inactive_state,
        1,
        "frame during Checking must increment silent_drop_inactive_state"
    );

    // Retry and stale TX completion must NOT increment tx_frames; Sent MUST increment tx_frames.
    let tx1_token = dev.pending_tx().expect("first DupMAC probe").token;
    assert_eq!(
        dev.complete_tx(tx1_token, TxOutcome::Retry),
        TxCompletion::Applied,
        "retry applies"
    );
    assert_eq!(
        dev.diagnostics().tx_frames,
        0,
        "TxOutcome::Retry must not increment tx_frames"
    );
    assert_eq!(
        dev.complete_tx(tx1_token, TxOutcome::Sent),
        TxCompletion::Applied,
        "first probe sent"
    );
    assert_eq!(
        dev.complete_tx(tx1_token, TxOutcome::Sent),
        TxCompletion::Stale,
        "duplicate completion is stale"
    );
    assert_eq!(
        dev.diagnostics().tx_frames,
        1,
        "only confirmed Sent increments tx_frames"
    );

    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);
    assert_eq!(dev.state(), NetworkState::Online, "device is now Online");
    assert_eq!(dev.diagnostics().tx_frames, 2, "two DupMAC probes sent");

    // Allocate Group 2 Explicit from master MAC 1; while reply is pending, another frame hits ReceiveBusy.
    dev.on_frame(&frame(0x416, &[1, 0x4B, 3, 1, 1, 1]))
        .expect("alloc accepted");
    assert_eq!(
        dev.on_frame(&frame(0x414, &[1, 0x0E, 1, 1, 1])),
        Err(ReceiveBusy),
        "pending TX must trigger ReceiveBusy"
    );
    assert_eq!(
        dev.diagnostics().rx_busy_drops,
        1,
        "ReceiveBusy must increment rx_busy_drops"
    );
    dev.tx_result(TxOutcome::Sent);

    // Bus-off enters CommunicationFault; frames received while faulted increment silent_drop_inactive_state.
    dev.bus_off();
    assert_eq!(
        dev.state(),
        NetworkState::CommunicationFault,
        "bus_off without BOI enters CommunicationFault"
    );
    assert_eq!(
        dev.diagnostics().bus_off_events,
        1,
        "bus_off must increment bus_off_events"
    );
    dev.on_frame(&frame(0x414, &[1, 0x0E, 1, 1, 1]))
        .expect("dropped in CommunicationFault");
    assert_eq!(
        dev.diagnostics().silent_drop_inactive_state,
        2,
        "frame in CommunicationFault must increment silent_drop_inactive_state"
    );
}

#[cfg(feature = "group2-only")]
#[test]
fn diagnostics_tracks_invalid_service_and_explicit_frag_retries_and_errors() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-7.3, 2-9.3; CT31.4 GT-2000-D records 55-63.
    let mut dev: Device<LongReplyDict, NoStorage, 32, 16> = Device::new(
        DeviceConfig::group2_only(MacId::new(2).expect("valid MAC"), test_identity()),
        LongReplyDict,
    );
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(1_000);
    dev.tx_result(TxOutcome::Sent);
    dev.on_time(2_000);

    // Unconnected MsgID 6: invalid service > 0x7F -> silent_drop_invalid_service; frag bit -> explicit_frag_errors.
    dev.on_frame(&frame(0x416, &[1, 0x8E, 1, 1, 1]))
        .expect("gt 0x7F dropped");
    dev.on_frame(&frame(0x416, &[0x81, 0x00, 0x4B, 3, 1, 1, 1]))
        .expect("fragmented unconnected dropped");
    assert_eq!(
        dev.diagnostics().silent_drop_invalid_service,
        1,
        "MsgID 6 svc > 0x7F must increment silent_drop_invalid_service"
    );
    assert_eq!(
        dev.diagnostics().explicit_frag_errors,
        1,
        "fragmented MsgID 6 frame must increment explicit_frag_errors"
    );

    // Allocate Group 2 Explicit from master MAC 1.
    dev.on_frame(&frame(0x416, &[1, 0x4B, 3, 1, 1, 1]))
        .expect("alloc accepted");
    dev.tx_result(TxOutcome::Sent);

    // Connected MsgID 4: unfragmented svc > 0x7F and fragmented svc > 0x7F.
    dev.on_frame(&frame(0x414, &[1, 0xFF, 1, 1, 1]))
        .expect("connected unfrag > 0x7F dropped");
    dev.on_frame(&frame(0x414, &[0x81, 0x00, 0x80, 1, 1, 1]))
        .expect("connected frag > 0x7F dropped");
    assert_eq!(
        dev.diagnostics().silent_drop_invalid_service,
        3,
        "connected svc > 0x7F frames must increment silent_drop_invalid_service"
    );

    // Trigger fragmented 11-byte response (0x8E + 10 bytes) on 0x64/1/1.
    dev.on_frame(&frame(0x414, &[1, 0x0E, 0x64, 1, 1]))
        .expect("long reply request accepted");
    dev.tx_result(TxOutcome::Sent); // frag 0 transmitted at t = 2000

    // Wrong ACK count (0xC3 instead of 0xC0) -> explicit_frag_errors.
    dev.on_frame(&frame(0x414, &[0x81, 0xC3, 0]))
        .expect("wrong ACK ignored");
    assert_eq!(
        dev.diagnostics().explicit_frag_errors,
        2,
        "wrong explicit fragment ACK count must increment explicit_frag_errors"
    );

    // Advance 1 000 ms -> ACK timeout queues retry -> explicit_frag_retries == 1.
    dev.on_time(3_000);
    assert_eq!(
        dev.diagnostics().explicit_frag_retries,
        1,
        "ACK timeout retry must increment explicit_frag_retries"
    );
    assert!(
        dev.pending_frame().is_some(),
        "retried fragment must be queued"
    );
    dev.tx_result(TxOutcome::Sent); // retry sent at t = 3000

    // Advance another 1 000 ms with no ACK -> transfer aborts -> explicit_frag_errors increments.
    dev.on_time(4_000);
    assert_eq!(
        dev.diagnostics().explicit_frag_errors,
        3,
        "exhausted explicit fragment retry abort must increment explicit_frag_errors"
    );
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
struct DummyIo;

#[cfg(all(feature = "group2-only", feature = "poll"))]
impl ObjectDictionary for DummyIo {
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        if req.path.class == 4 && req.path.attribute == Some(3) {
            if req.service == 0x10 {
                return Ok(0);
            }
            if req.service == 0x0E {
                out.fill(0x55);
                return Ok(out.len());
            }
        }
        Err(CipError::PathDestinationUnknown.into())
    }
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
#[test]
fn diagnostics_tracks_malformed_unfragmented_io() {
    use devicenet_core::{AssemblyEndpoint, IoMapping};

    // Unfragmented Poll (consumed = 2 bytes): oversized 5-byte Poll command -> silent_drop_io_malformed.
    let mut unfrag: Device<DummyIo, NoStorage, 64, 16> = Device::new(
        DeviceConfig::group2_only(MacId::new(2).expect("valid MAC"), test_identity()),
        DummyIo,
    );
    unfrag
        .configure_poll(IoMapping::new(
            AssemblyEndpoint::new(8, 2),
            AssemblyEndpoint::new(9, 2),
        ))
        .expect("configure unfrag poll");
    #[cfg(feature = "bit-strobe")]
    unfrag
        .configure_predefined(
            devicenet_device::PredefinedConnection::BitStrobe,
            IoMapping::new(AssemblyEndpoint::new(8, 2), AssemblyEndpoint::new(9, 1)),
        )
        .expect("configure bit-strobe");
    #[cfg(feature = "cos")]
    unfrag
        .configure_predefined(
            devicenet_device::PredefinedConnection::ChangeOfState,
            IoMapping::new(AssemblyEndpoint::new(8, 2), None),
        )
        .expect("configure cos");

    unfrag.tx_result(TxOutcome::Sent);
    unfrag.on_time(1_000);
    unfrag.tx_result(TxOutcome::Sent);
    unfrag.on_time(2_000);
    let choice = 0x03u8
        | if cfg!(feature = "bit-strobe") {
            0x04
        } else {
            0
        }
        | if cfg!(feature = "cos") { 0x10 } else { 0 };
    unfrag
        .on_frame(&frame(0x416, &[1, 0x4B, 3, 1, choice, 1]))
        .expect("alloc accepted");
    unfrag.tx_result(TxOutcome::Sent);
    unfrag
        .on_frame(&frame(0x414, &[1, 0x10, 5, 2, 9, 0, 0]))
        .expect("set poll EPR");
    unfrag.tx_result(TxOutcome::Sent);
    unfrag
        .on_frame(&frame(0x415, &[1, 2, 3, 4, 5]))
        .expect("oversized poll silently dropped");
    assert_eq!(
        unfrag.diagnostics().silent_drop_io_malformed,
        1,
        "oversized unfragmented Poll must increment silent_drop_io_malformed"
    );
    assert_eq!(
        unfrag.diagnostics().io_frag_errors,
        0,
        "unfragmented Poll error must not increment io_frag_errors"
    );

    #[cfg(feature = "bit-strobe")]
    {
        unfrag
            .on_frame(&frame(0x414, &[1, 0x10, 5, 3, 9, 0, 0]))
            .expect("set bit-strobe EPR");
        unfrag.tx_result(TxOutcome::Sent);
        unfrag
            .on_frame(&frame(0x408, &[0; 7]))
            .expect("malformed bit-strobe silently dropped");
        assert_eq!(
            unfrag.diagnostics().silent_drop_io_malformed,
            2,
            "7-byte Bit-Strobe must increment silent_drop_io_malformed"
        );
    }

    #[cfg(feature = "cos")]
    {
        unfrag
            .on_frame(&frame(0x414, &[1, 0x10, 5, 4, 9, 100, 0]))
            .expect("set COS EPR");
        unfrag.tx_result(TxOutcome::Sent);
        unfrag.tx_result(TxOutcome::Sent);
        let before = unfrag.diagnostics().silent_drop_io_malformed;
        unfrag
            .on_frame(&frame(0x412, &[0xAA]))
            .expect("oversized COS ACK silently dropped");
        assert_eq!(
            unfrag.diagnostics().silent_drop_io_malformed,
            before + 1,
            "oversized COS ACK must increment silent_drop_io_malformed"
        );
    }
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
#[test]
fn diagnostics_tracks_io_fragment_errors() {
    use devicenet_core::{AssemblyEndpoint, IoMapping};

    // Fragmented Poll (consumed = 15 bytes): empty frame and out-of-sequence fragment -> io_frag_errors.
    let mut frag: Device<DummyIo, NoStorage, 64, 16> = Device::new(
        DeviceConfig::group2_only(MacId::new(2).expect("valid MAC"), test_identity()),
        DummyIo,
    );
    frag.configure_poll(IoMapping::new(
        AssemblyEndpoint::new(8, 15),
        AssemblyEndpoint::new(9, 15),
    ))
    .expect("configure frag poll");
    frag.tx_result(TxOutcome::Sent);
    frag.on_time(1_000);
    frag.tx_result(TxOutcome::Sent);
    frag.on_time(2_000);
    frag.on_frame(&frame(0x416, &[1, 0x4B, 3, 1, 3, 1]))
        .expect("alloc accepted");
    frag.tx_result(TxOutcome::Sent);
    frag.on_frame(&frame(0x414, &[1, 0x10, 5, 2, 9, 0, 0]))
        .expect("set frag poll EPR");
    frag.tx_result(TxOutcome::Sent);

    frag.on_frame(&frame(0x415, &[]))
        .expect("empty frag poll dropped");
    frag.on_frame(&frame(0x415, &[0x82, 0xFF]))
        .expect("out-of-sequence frag poll dropped");
    assert_eq!(
        frag.diagnostics().io_frag_errors,
        2,
        "malformed fragmented Poll frames must increment io_frag_errors"
    );
    assert_eq!(
        frag.diagnostics().silent_drop_io_malformed,
        2,
        "malformed fragmented Poll frames must also increment silent_drop_io_malformed"
    );
}
