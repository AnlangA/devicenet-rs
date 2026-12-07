//! Deterministic zero-dependency xorshift64* adversarial tests for `devicenet-device`.
//!
//! Exercises `Multiple_Service_Packet` (`0x0A`) and `Device::on_frame` across thousands of
//! malformed CAN frames and payloads to prove zero panics and bounded state.

#![cfg(any(
    feature = "multiple-service-packet",
    feature = "group2-only",
    feature = "ucmm"
))]

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::CanFrame;
use devicenet_core::MacId;
#[cfg(feature = "ucmm")]
use devicenet_core::StaticDictionary;
#[cfg(any(feature = "multiple-service-packet", feature = "group2-only"))]
use devicenet_core::protocol::{class_id, service};
#[cfg(any(feature = "multiple-service-packet", feature = "group2-only"))]
use devicenet_core::{CipError, ExplicitError, ObjectDictionary, Request};
#[cfg(feature = "multiple-service-packet")]
use devicenet_device::DeviceMode;
use devicenet_device::{Device, DeviceConfig, Identity, NoStorage};

struct Xorshift64(u64);

impl Xorshift64 {
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn next_u8(&mut self) -> u8 {
        self.next_u64().to_le_bytes()[0]
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    fn next_u16(&mut self) -> u16 {
        let b = self.next_u64().to_le_bytes();
        u16::from_le_bytes([b[0], b[1]])
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        usize::try_from(self.next_u64() % (bound as u64)).expect("modulo bound fits in usize")
    }

    fn one_in(&mut self, denom: u8) -> bool {
        self.next_u8().is_multiple_of(denom)
    }

    fn fill_bytes(&mut self, buf: &mut [u8]) {
        for slot in buf {
            *slot = self.next_u8();
        }
    }
}

fn test_identity() -> Identity {
    Identity {
        vendor_id: 0x0715,
        device_type: 0x0027,
        product_code: 0x0106,
        major_revision: 1,
        minor_revision: 3,
        serial_number: 0x1122_3344,
    }
}

#[cfg(any(feature = "multiple-service-packet", feature = "group2-only"))]
#[derive(Default)]
struct FuzzApp {
    image: [u8; 16],
}

#[cfg(any(feature = "multiple-service-packet", feature = "group2-only"))]
impl ObjectDictionary for FuzzApp {
    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        visit(class_id::ASSEMBLY);
        visit(0x64);
    }

    fn dispatch(&mut self, req: Request<'_>, out: &mut [u8]) -> Result<usize, ExplicitError> {
        match (
            req.path.class,
            req.path.instance,
            req.path.attribute,
            req.service,
        ) {
            (class_id::ASSEMBLY, 8, Some(3), service::GET_ATTRIBUTE_SINGLE) => {
                let len = out.len().min(self.image.len());
                if let (Some(dst), Some(src)) = (out.get_mut(..len), self.image.get(..len)) {
                    dst.copy_from_slice(src);
                }
                Ok(len)
            }
            (class_id::ASSEMBLY, 9, Some(3), service::SET_ATTRIBUTE_SINGLE) => {
                let len = req.data.len().min(self.image.len());
                if let (Some(dst), Some(src)) = (self.image.get_mut(..len), req.data.get(..len)) {
                    dst.copy_from_slice(src);
                }
                Ok(0)
            }
            (0x64, 1, Some(1), service::GET_ATTRIBUTE_SINGLE) => {
                *out.first_mut().ok_or(CipError::ReplyDataTooLarge)? = self.image[0];
                Ok(1)
            }
            (0x64, 1, Some(1), service::SET_ATTRIBUTE_SINGLE) => {
                let &[v] = req.data else {
                    return Err(CipError::InvalidAttributeValue.into());
                };
                self.image[0] = v;
                Ok(0)
            }
            _ => Err(CipError::PathDestinationUnknown.into()),
        }
    }
}

#[cfg(feature = "multiple-service-packet")]
#[test]
fn xorshift_multiple_service_packet_adversarial_payloads() {
    // CIP Vol. 1 Ed. 3.37 §5A-3, Appendix A-4.10.
    let mut rng = Xorshift64::new(0x0A5E_ED00_0001_2345);
    let mut dev: Device<FuzzApp, NoStorage, 128, 16> = Device::new(
        DeviceConfig::new(MacId::new(2).expect("valid MAC"), test_identity())
            .with_mode(DeviceMode::Local),
        FuzzApp::default(),
    );
    let mut payload = [0u8; 96];
    let mut out = [0u8; 128];
    let out_caps = [0usize, 1, 2, 4, 6, 10, 16, 32, 64, 128];

    for iter in 0..5_000usize {
        let len = rng.next_usize(payload.len() + 1);
        let slice = &mut payload[..len];
        rng.fill_bytes(slice);

        // Bias half the cases into well-formed offset tables with adversarial sub-requests
        // (nested 0x0A, svc > 0x7F, truncated paths, valid/invalid mixes).
        if iter % 2 == 0 && len >= 10 {
            let count = (rng.next_usize(4) + 1).min((len - 2) / 3).max(1);
            let header_len = 2 + count * 2;
            if header_len + count <= len {
                let count_u16 = u16::try_from(count).expect("small count fits in u16");
                slice[0..2].copy_from_slice(&count_u16.to_le_bytes());
                let body_span = len - header_len;
                let step = (body_span / count).max(1);
                for i in 0..count {
                    let off = header_len + i * step;
                    let off_u16 = u16::try_from(off).expect("offset fits in u16");
                    slice[2 + i * 2..4 + i * 2].copy_from_slice(&off_u16.to_le_bytes());
                    if off < len {
                        slice[off] = match rng.next_u8() % 6 {
                            0 => service::GET_ATTRIBUTE_SINGLE,
                            1 => service::SET_ATTRIBUTE_SINGLE,
                            2 => service::MULTIPLE_SERVICE_PACKET,
                            3 => 0x80 | (rng.next_u8() & 0x7F),
                            4 => service::RESET,
                            _ => rng.next_u8(),
                        };
                    }
                    if off + 1 < len && rng.one_in(2) {
                        slice[off + 1] = rng.next_u8() % 6;
                    }
                }
            }
        }

        let cap = out_caps[rng.next_usize(out_caps.len())];
        let req = Request::service(
            service::MULTIPLE_SERVICE_PACKET,
            class_id::MESSAGE_ROUTER,
            1,
            slice,
        );
        if let Ok(written) = dev.dispatch(req, &mut out[..cap]) {
            assert!(
                written <= cap,
                "Multiple_Service_Packet reply length must not exceed output buffer"
            );
        }
    }
}

#[cfg(feature = "group2-only")]
fn make_group2_fuzz_device() -> Device<FuzzApp, NoStorage, 64, 16> {
    let cfg = DeviceConfig::group2_only(MacId::new(2).expect("valid MAC"), test_identity());
    #[cfg(not(any(
        feature = "poll",
        feature = "bit-strobe",
        feature = "multicast-poll",
        feature = "cos"
    )))]
    {
        Device::new(cfg, FuzzApp::default())
    }
    #[cfg(any(
        feature = "poll",
        feature = "bit-strobe",
        feature = "multicast-poll",
        feature = "cos"
    ))]
    {
        use devicenet_core::{AssemblyEndpoint, IoMapping};

        let mut dev: Device<FuzzApp, NoStorage, 64, 16> = Device::new(cfg, FuzzApp::default());
        #[cfg(feature = "poll")]
        dev.configure_poll(IoMapping::new(
            AssemblyEndpoint::new(8, 12),
            AssemblyEndpoint::new(9, 12),
        ))
        .expect("configure fragmented poll");
        #[cfg(feature = "bit-strobe")]
        dev.configure_predefined(
            devicenet_device::PredefinedConnection::BitStrobe,
            IoMapping::new(AssemblyEndpoint::new(8, 2), AssemblyEndpoint::new(9, 1)),
        )
        .expect("configure bit-strobe");
        #[cfg(feature = "multicast-poll")]
        dev.configure_predefined(
            devicenet_device::PredefinedConnection::MulticastPoll,
            IoMapping::new(AssemblyEndpoint::new(8, 2), AssemblyEndpoint::new(9, 2)),
        )
        .expect("configure multicast poll");
        #[cfg(feature = "cos")]
        dev.configure_predefined(
            devicenet_device::PredefinedConnection::ChangeOfState,
            IoMapping::new(AssemblyEndpoint::new(8, 4), None),
        )
        .expect("configure cos");
        dev
    }
}

#[cfg(feature = "group2-only")]
fn bring_online<D: ObjectDictionary>(dev: &mut Device<D, NoStorage, 64, 16>, now: &mut u64) {
    use devicenet_core::TxOutcome;
    dev.tx_result(TxOutcome::Sent);
    *now += 1_000;
    dev.on_time(*now);
    dev.tx_result(TxOutcome::Sent);
    *now += 1_000;
    dev.on_time(*now);
}

#[cfg(feature = "group2-only")]
fn seed_group2_session(dev: &mut Device<FuzzApp, NoStorage, 64, 16>, busy_count: &mut u32) {
    use devicenet_core::{TxCompletion, TxOutcome};
    for (id, payload) in [
        (0x416u16, &[1u8, 0x4B, 3, 1, 0x03, 1][..]),
        (0x414u16, &[1u8, 0x10, 5, 2, 9, 100, 0][..]),
    ] {
        if dev
            .on_frame(&CanFrame::from_raw(id, payload).expect("valid seed frame"))
            .is_err()
        {
            *busy_count += 1;
        }
        if let Some(tx) = dev.pending_tx() {
            assert_eq!(
                dev.complete_tx(tx.token, TxOutcome::Sent),
                TxCompletion::Applied,
                "seed reply token must apply"
            );
        }
    }
}

#[cfg(feature = "group2-only")]
#[test]
fn xorshift_device_on_frame_group2_adversarial() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-3, 2-7, 2-9, 3-5, 3-11.
    use devicenet_core::{TxCompletion, TxOutcome};

    let mut rng = Xorshift64::new(0x6200_5EED_CAFE_0001);
    let mut dev = make_group2_fuzz_device();
    let mut now = 0u64;
    let mut raw = [0u8; 8];
    let mut busy_count = 0u32;

    bring_online(&mut dev, &mut now);

    for iter in 0..6_000usize {
        if iter % 300 == 0 {
            seed_group2_session(&mut dev, &mut busy_count);
        }

        let can_id = match rng.next_u8() % 8 {
            0..=5 => 0x400 | (2 << 3) | u16::from(rng.next_u8() & 0x07),
            6 => 0x408,
            _ => rng.next_u16() & 0x7FF,
        };
        let dlc = rng.next_usize(9);
        rng.fill_bytes(&mut raw[..dlc]);
        if dlc >= 1 && (can_id == 0x414 || can_id == 0x416) && rng.one_in(2) {
            raw[0] = (rng.next_u8() & 0xC0) | 1;
        }
        let frame = CanFrame::from_raw(can_id, &raw[..dlc]).expect("valid 11-bit CAN frame");
        if dev.on_frame(&frame).is_err() {
            busy_count += 1;
        }

        if let Some(pending) = dev.pending_tx() {
            assert!(
                pending.frame.len() <= 8,
                "pending CAN frame DLC must stay within 8 bytes"
            );
            let stale = rng.one_in(10);
            let token = if stale {
                pending.token.next()
            } else {
                pending.token
            };
            let outcome = if rng.one_in(5) {
                TxOutcome::Retry
            } else {
                TxOutcome::Sent
            };
            let expected = if stale {
                TxCompletion::Stale
            } else {
                TxCompletion::Applied
            };
            assert_eq!(
                dev.complete_tx(token, outcome),
                expected,
                "stale vs current TX token must classify deterministically"
            );
        }

        if iter % 17 == 0 {
            now = now.saturating_add(u64::from(rng.next_u16() % 500));
            dev.on_time(now);
        }
        if iter % 900 == 899 {
            dev.bus_off();
            dev.reset();
            bring_online(&mut dev, &mut now);
        }
    }

    #[cfg(feature = "diagnostics")]
    {
        let diag = dev.diagnostics();
        assert!(
            diag.rx_frames >= 6_000,
            "rx_frames must count at least all 6,000 injected frames"
        );
        assert_eq!(
            diag.rx_busy_drops, busy_count,
            "rx_busy_drops must exactly match ReceiveBusy returns"
        );
        assert!(
            diag.silent_drop_invalid_service <= diag.rx_frames,
            "silent_drop_invalid_service cannot exceed rx_frames"
        );
        assert!(
            diag.io_frag_errors <= diag.silent_drop_io_malformed,
            "io_frag_errors must stay bounded by silent_drop_io_malformed"
        );
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = busy_count;
}

#[cfg(feature = "ucmm")]
#[test]
fn xorshift_device_on_frame_ucmm_adversarial() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-7.2, 2-7.3, 2-9.3.
    use devicenet_core::{TxCompletion, TxOutcome, UcmmBodyFormats};

    let mut rng = Xorshift64::new(0x0C33_DE71_CE00_0002);
    let mut dev: Device<StaticDictionary, NoStorage, 64, 16> = Device::new(
        DeviceConfig::ucmm(MacId::new(5).expect("valid MAC"), test_identity())
            .with_ucmm_body_formats(UcmmBodyFormats::ALL),
        StaticDictionary::new(),
    );
    let mut now = 0u64;
    let mut raw = [0u8; 8];
    let mut busy_count = 0u32;

    dev.tx_result(TxOutcome::Sent);
    now += 1_000;
    dev.on_time(now);
    dev.tx_result(TxOutcome::Sent);
    now += 1_000;
    dev.on_time(now);

    for iter in 0..4_000usize {
        if iter % 250 == 0 {
            // Open a dynamic Group 3 UCMM link from peer MAC 1.
            if dev
                .on_frame(
                    &CanFrame::from_raw(0x781, &[0x05, 0x4B, rng.next_u8() & 0x03, 0x30])
                        .expect("valid UCMM open"),
                )
                .is_err()
            {
                busy_count += 1;
            }
            if let Some(tx) = dev.pending_tx() {
                assert_eq!(
                    dev.complete_tx(tx.token, TxOutcome::Sent),
                    TxCompletion::Applied,
                    "UCMM open reply token must apply"
                );
            }
        }

        let can_id = match rng.next_u8() % 6 {
            0 => 0x781,                                              // UCMM management from MAC 1
            1 => 0x601, // Group 3 dynamic request from MAC 1
            2 => 0x400 | (5 << 3) | u16::from(rng.next_u8() & 0x07), // Device's own Group 2 IDs
            3 => 0x001, // Group 1 dynamic request from MAC 1
            _ => rng.next_u16() & 0x7FF,
        };
        let dlc = rng.next_usize(9);
        rng.fill_bytes(&mut raw[..dlc]);
        if dlc >= 1 && rng.one_in(2) {
            raw[0] = (rng.next_u8() & 0xC0) | 5;
        }
        let frame = CanFrame::from_raw(can_id, &raw[..dlc]).expect("valid 11-bit CAN frame");
        if dev.on_frame(&frame).is_err() {
            busy_count += 1;
        }

        if let Some(pending) = dev.pending_tx() {
            assert!(
                pending.frame.len() <= 8,
                "UCMM pending frame DLC must stay within 8 bytes"
            );
            assert_eq!(
                dev.complete_tx(pending.token, TxOutcome::Sent),
                TxCompletion::Applied,
                "UCMM pending token must apply"
            );
        }
        if iter % 23 == 0 {
            now = now.saturating_add(u64::from(rng.next_u16() % 1_200));
            dev.on_time(now);
        }
    }

    #[cfg(feature = "diagnostics")]
    {
        let diag = dev.diagnostics();
        assert!(
            diag.rx_frames >= 4_000,
            "UCMM adversarial loop must count all injected frames"
        );
        assert_eq!(
            diag.rx_busy_drops, busy_count,
            "rx_busy_drops must exactly match ReceiveBusy returns"
        );
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = busy_count;
}
