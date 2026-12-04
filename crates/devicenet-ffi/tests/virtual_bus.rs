#![cfg(all(feature = "host", feature = "group2-only", feature = "ucmm"))]

use devicenet_core::{MacId, Node, StaticDictionary, TxOutcome};
use devicenet_device::{Device, DeviceConfig, DeviceMode, Identity};
use devicenet_host::{HostPing, LinkState, ScanState};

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
        assert!(device.pending_tx().is_some());
        device.tx_result(TxOutcome::Sent);
    }
    device.on_time(2_000);
    assert!(device.pending_tx().is_none());
    device
}

// Vol. 3 Ed. 1.16 §2-7.2 and §3-14. Both roles share the same build;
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
        let frame = *host.pending_tx().unwrap();
        assert_eq!(frame.data()[0] & 0x3f, group2_mac.get());
        host.tx_result(TxOutcome::Sent);
        group2.on_frame(&frame).unwrap();
        ucmm.on_frame(&frame).unwrap();
        assert!(group2.pending_tx().is_none() && ucmm.pending_tx().is_none());
        host.on_time(host.next_deadline().unwrap());
    }
    assert_eq!(host.status(group2_mac), Some(ScanState::NoResponse));

    let request = *host.pending_tx().unwrap();
    host.tx_result(TxOutcome::Sent);
    group2.on_frame(&request).unwrap();
    ucmm.on_frame(&request).unwrap();
    assert!(group2.pending_tx().is_none());
    let response = *ucmm.pending_tx().unwrap();
    ucmm.tx_result(TxOutcome::Sent);
    host.on_frame(&response).unwrap();
    assert_eq!(host.status(ucmm_mac), Some(ScanState::UcmmResponded));
    assert!(host.pending_tx().is_none());
}
