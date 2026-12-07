//! Integration tests verifying Group 2 Only and UCMM nodes coexist with [`HostPing`].

use devicenet_core::{CanFrame, Identity, MacId, Node, StaticDictionary, TxCompletion, TxOutcome};
use devicenet_device::{Device, DeviceConfig, DeviceMode};
use devicenet_host::{HostPing, LinkState, ScanState};

fn send_one(node: &mut impl Node) -> CanFrame {
    let pending = node.pending_tx().expect("expected pending TX frame");
    let (token, frame) = (pending.token, *pending.frame);
    assert_eq!(
        node.complete_tx(token, TxOutcome::Sent),
        TxCompletion::Applied,
        "fresh TX token must apply"
    );
    frame
}

fn device(mac: MacId, mode: DeviceMode) -> Device<StaticDictionary> {
    let mut device = Device::new(
        DeviceConfig::new(
            mac,
            Identity {
                vendor_id: 1,
                device_type: 0,
                product_code: 1,
                major_revision: 1,
                minor_revision: 0,
                serial_number: u32::from(mac.get()),
            },
        )
        .with_mode(mode),
        StaticDictionary::new(),
    );
    for now in [0, 1_000] {
        device.on_time(now);
        let _ = send_one(&mut device);
    }
    device.on_time(2_000);
    assert!(
        device.pending_tx().is_none(),
        "admitted device should have no pending TX frames"
    );
    device
}

// Vol. 3 Ed. 1.16 §2-7.2 and §3-14. Both roles share the same bus;
// only the UCMM instance answers a Group 3 Node Ping addressed to itself.
#[test]
fn scanner_observes_both_device_modes_on_the_same_bus() {
    let controller = MacId::new(1).unwrap();
    let group2_mac = MacId::new(2).unwrap();
    let ucmm_mac = MacId::new(3).unwrap();
    let mut group2 = device(group2_mac, DeviceMode::Group2Only);
    let mut ucmm = device(ucmm_mac, DeviceMode::Ucmm);
    let mut host = HostPing::<2>::new(controller);
    host.add(group2_mac).unwrap();
    host.add(ucmm_mac).unwrap();
    host.on_time(2_000);
    host.set_link_state(LinkState::Online);

    for _ in 0..2 {
        let frame = send_one(&mut host);
        assert_eq!(frame.data()[0] & 0x3f, group2_mac.get());
        group2.on_frame(&frame).unwrap();
        ucmm.on_frame(&frame).unwrap();
        assert!(
            group2.pending_tx().is_none() && ucmm.pending_tx().is_none(),
            "neither device should reply to a Node Ping targeting Group 2 Only peer"
        );
        host.on_time(host.next_deadline().unwrap());
    }
    assert_eq!(host.status(group2_mac), Some(ScanState::NoResponse));

    let request = send_one(&mut host);
    group2.on_frame(&request).unwrap();
    ucmm.on_frame(&request).unwrap();
    assert!(
        group2.pending_tx().is_none(),
        "Group 2 Only device must ignore UCMM Node Ping addressed to UCMM peer"
    );
    let response = send_one(&mut ucmm);
    host.on_frame(&response).unwrap();
    assert_eq!(host.status(ucmm_mac), Some(ScanState::UcmmResponded));
    assert!(
        host.pending_tx().is_none(),
        "host ping queue should be empty after probing both nodes"
    );
}
