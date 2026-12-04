use devicenet_core::{CipError, MacId, Node, ObjectDictionary, ObjectPath, Request, TxOutcome};
use devicenet_device::{Device, DeviceConfig, DeviceMode, Identity, NoStorage};
use devicenet_host::LinkState;
use devicenet_host::scanner::{PeerConfig, PeerStatus, Scanner, ScannerError};

#[derive(Default)]
struct Echo {
    calls: usize,
}
impl ObjectDictionary for Echo {
    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, CipError> {
        if req.service != 0x42 || req.path.class != 0x64 {
            return Err(CipError::ServiceNotSupported);
        }
        self.calls += 1;
        out.get_mut(..req.data.len())
            .ok_or(CipError::ReplyDataTooLarge)?
            .copy_from_slice(req.data);
        Ok(req.data.len())
    }
}

#[test]
fn scanner_reassembles_long_responses_and_fragmented_requests_over_both_transports() {
    // Vol. 3 Ed. 1.16 §§2-9.3 and 3-15.1. Each leg crosses the 64-fragment count wrap.
    for (mode, status) in [
        (DeviceMode::Group2Only, PeerStatus::OnlineGroup2),
        (DeviceMode::Ucmm, PeerStatus::OnlineUcmm),
    ] {
        let remote = MacId::new(2).unwrap();
        let mut device = Device::<_, NoStorage, 512, 16>::new(
            DeviceConfig::new(
                remote,
                Identity {
                    vendor_id: 1,
                    device_type: 1,
                    product_code: 1,
                    major_revision: 1,
                    minor_revision: 0,
                    serial_number: 1,
                },
            )
            .with_mode(mode),
            Echo::default(),
        );
        let mut scanner = Scanner::<1, 0, 512, 1>::new(MacId::new(1).unwrap());
        for t in [1000, 2000] {
            device.tx_result(TxOutcome::Sent);
            device.on_time(t);
        }
        scanner.add(remote, PeerConfig::default()).unwrap();
        scanner.on_time(2000);
        scanner.set_link_state(LinkState::Online);
        let mut now = 2000;
        for _ in 0..80 {
            pump(&mut scanner, &mut device);
            if scanner.status(remote) == Some(status) {
                break;
            }
            now = scanner.next_deadline().unwrap().max(now + 1);
            scanner.on_time(now);
            device.on_time(now);
        }
        assert_eq!(scanner.status(remote), Some(status));
        let data = core::array::from_fn::<_, 400, _>(|i| ((i * 13) % 251) as u8);
        let req = Request {
            service: 0x42,
            path: ObjectPath {
                class: 0x64,
                instance: 1,
                attribute: None,
            },
            data: &data,
        };
        scanner.explicit(remote, req).unwrap();
        let count = pump(&mut scanner, &mut device);
        assert!(count > 240);
        assert_eq!(device.dictionary_mut().calls, 1);
        assert_eq!(
            scanner.take_response(remote, &mut [0; 8]),
            Err(ScannerError::TooSmall)
        );
        let mut result = [0; 400];
        assert_eq!(scanner.take_response(remote, &mut result), Ok(Some(400)));
        assert_eq!(data, result);
    }
}

fn pump(left: &mut impl Node, right: &mut impl Node) -> usize {
    let mut count = 0;
    for _ in 0..1024 {
        let mut progress = false;
        if let Some(f) = left.pending_tx().copied() {
            left.tx_result(TxOutcome::Sent);
            right.on_frame(&f).unwrap();
            progress = true;
            count += 1;
        }
        if let Some(f) = right.pending_tx().copied() {
            right.tx_result(TxOutcome::Sent);
            left.on_frame(&f).unwrap();
            progress = true;
            count += 1;
        }
        if !progress {
            return count;
        }
    }
    panic!("mailbox did not settle");
}
