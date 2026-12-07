//! Deterministic zero-dependency xorshift64* adversarial tests for `devicenet-core` codecs and state machines.
//!
//! Exercises short explicit path decoding, padded EPATH decoding, [`ExplicitFragmentEngine`],
//! [`IoReassembly`], [`IoFragmenter`], and [`UcmmResponder`] across thousands of malformed and
//! mutated inputs to prove zero panics and bounded state.

use devicenet_core::{
    CanFrame, CanId, ExplicitFragmentEngine, ExplicitRoute, FragmentTimerEvent, IoFragmentRx,
    IoFragmenter, IoReassembly, MacId, MessageBodyFormat, ObjectPath, Request, TxOutcome,
    UcmmBodyFormats, UcmmResponder,
};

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

#[test]
fn xorshift_decode_explicit_path_and_padded_epath_never_panic() {
    // DeviceNet Vol. 3 Ed. 1.16 Table 2-7.4 & CIP Vol. 1 Ed. 3.37 Appendix C §C-1.4.2.
    let mut rng = Xorshift64::new(0xD3F1_CE01_5EED_0001);
    let formats = [
        MessageBodyFormat::EightEight,
        MessageBodyFormat::EightSixteen,
        MessageBodyFormat::SixteenSixteen,
        MessageBodyFormat::SixteenEight,
    ];
    let mut buf = [0u8; 32];
    let mut reencoded = [0u8; 40];

    for iter in 0..8_000usize {
        let len = rng.next_usize(buf.len() + 1);
        let slice = &mut buf[..len];
        rng.fill_bytes(slice);

        // Bias half the iterations toward structured-mutated padded EPATH headers.
        if iter % 2 == 0 && len >= 2 {
            slice[0] = match rng.next_u8() % 6 {
                0 => 0x20,
                1 => 0x21,
                2 => 0x24,
                3 => 0x25,
                4 => 0x30,
                _ => slice[0],
            };
            if len >= 4 && rng.one_in(2) {
                slice[2] = if rng.one_in(2) { 0x24 } else { 0x25 };
            }
            if len >= 6 && rng.one_in(2) {
                slice[4] = if rng.one_in(2) { 0x30 } else { 0x31 };
            }
        }

        if let Ok(path) = ObjectPath::decode_padded_epath(slice) {
            let mut ep_buf = [0u8; 12];
            let ep_len = path
                .encode_padded_epath(&mut ep_buf)
                .expect("decoded ObjectPath must always encode within 12 bytes");
            assert_eq!(
                ObjectPath::decode_padded_epath(&ep_buf[..ep_len]),
                Ok(path),
                "re-encoded padded EPATH must round-trip"
            );
        }

        let fmt = formats[iter % formats.len()];
        if let Some((_class, _inst, rest)) = fmt.decode_path(slice) {
            assert!(
                rest.len() <= slice.len(),
                "decode_path remainder cannot exceed input slice"
            );
        }
        if let Ok(req) = fmt.decode_request(slice) {
            assert!(
                req.data.len() <= slice.len(),
                "decode_request payload cannot exceed input slice"
            );
            if req.service & 0x80 == 0 {
                let n = fmt
                    .encode_request(req, &mut reencoded)
                    .expect("decoded non-reply request must re-encode cleanly");
                assert_eq!(
                    &reencoded[..n],
                    slice,
                    "decoded short explicit request must round-trip identically"
                );
            }
        }
    }
}

fn fuzz_explicit_fragment_engine<const N: usize>(seed: u64, iterations: usize) {
    // DeviceNet Vol. 3 Ed. 1.16 §2-9.3.
    let mut rng = Xorshift64::new(seed);
    let mut engine = ExplicitFragmentEngine::<N>::new();
    let id = CanId::new(0x413).expect("valid response CAN ID");
    let mut now = 0u64;
    let mut raw = [0u8; 10];

    for iter in 0..iterations {
        let header = (rng.next_u8() & 0x7F) | if rng.one_in(4) { 0x40 } else { 0 };
        let route = ExplicitRoute::new(id, header);
        let dlc = rng.next_usize(raw.len() + 1);
        let slice = raw.get_mut(..dlc).expect("dlc <= raw.len()");
        rng.fill_bytes(slice);

        // Bias header/control bytes to exercise both valid and adversarial fragment paths.
        if let Some(first) = slice.first_mut()
            && !rng.one_in(5)
        {
            *first = (route.header() & 0x3F)
                | (if rng.one_in(2) { 0x80 } else { 0x00 })
                | (if rng.one_in(3) { 0x40 } else { 0x00 });
        }
        if let Some(second) = slice.get_mut(1)
            && rng.one_in(3)
        {
            let kind = (rng.next_u8() & 0x03) << 6;
            let count = rng.next_u8() & 0x3F;
            *second = kind | count;
        }

        let completed_len = match engine.receive_fragment(slice, route) {
            Ok(rx) => rx.completed().map(<[u8]>::len),
            Err(_) => None,
        };
        assert!(
            engine.input_data().len() <= N,
            "reassembled explicit body must stay within capacity N"
        );
        if let Some(len) = completed_len {
            assert!(len <= N, "completed slice length must stay within N");
            let resp_len = rng.next_usize(N + 8);
            engine.finish_response(resp_len, route);
        }

        if iter % 7 == 0 {
            let unfrag_res = engine.accept_unfragmented();
            assert!(
                unfrag_res.is_ok() || engine.pending().is_some(),
                "accept_unfragmented only fails when a TX frame is pending"
            );
        }
        if iter % 11 == 0 {
            let resp_len = rng.next_usize(N + 8);
            if engine.pending().is_none() {
                engine.finish_response(resp_len, route);
            }
        }
        if let Some(frame) = engine.pending() {
            assert!(
                frame.len() <= 8,
                "pending explicit fragment must fit in classic CAN DLC"
            );
            let outcome = if rng.one_in(4) {
                TxOutcome::Retry
            } else {
                TxOutcome::Sent
            };
            engine.tx_result(outcome, now);
        }

        now = now.saturating_add(u64::from(rng.next_u16() % 1_500));
        let event = engine.on_time_checked(now);
        assert!(
            matches!(
                event,
                FragmentTimerEvent::None
                    | FragmentTimerEvent::Retried
                    | FragmentTimerEvent::Aborted
            ),
            "timer event must be a valid variant"
        );

        if iter % 250 == 249 {
            engine.reset();
            assert!(
                engine.pending().is_none(),
                "reset must clear pending explicit frames"
            );
            assert!(
                !engine.transmitting(),
                "reset must clear active explicit transmission"
            );
            assert!(
                engine.input_data().is_empty(),
                "reset must clear reassembled input data"
            );
        }
    }
}

#[test]
fn xorshift_explicit_fragment_engine_never_panics_and_stays_bounded() {
    fuzz_explicit_fragment_engine::<7>(0xE591_0007, 2_000);
    fuzz_explicit_fragment_engine::<16>(0xE591_0016, 2_000);
    fuzz_explicit_fragment_engine::<64>(0xE591_0064, 2_000);
}

#[test]
fn xorshift_io_reassembly_and_fragmenter_never_panic() {
    // DeviceNet Vol. 3 Ed. 1.16 §2-9.2.
    let mut rng = Xorshift64::new(0x10F8_A600_5EED_0002);
    let id = CanId::new(0x415).expect("valid Poll CAN ID");
    let mut rx = IoReassembly::new();
    let mut storage = [0u8; 255];
    let mut payload = [0u8; 8];
    let cap_choices = [0usize, 1, 7, 8, 9, 15, 16, 64, 255];

    for iter in 0..6_000usize {
        let cap = cap_choices[rng.next_usize(cap_choices.len())];
        let dlc = rng.next_usize(9);
        rng.fill_bytes(&mut payload[..dlc]);
        if dlc >= 1 && rng.one_in(3) {
            payload[0] = match rng.next_u8() % 5 {
                0 => 0x00,
                1 => 0x3F,
                2 => 0x40 | (rng.next_u8() & 0x3F),
                3 => 0x80 | (rng.next_u8() & 0x3F),
                _ => 0xC0 | (rng.next_u8() & 0x3F),
            };
        }
        let frame = CanFrame::new(id, &payload[..dlc]).expect("DLC <= 8 is always valid");
        match rx.receive_checked(&frame, &mut storage[..cap]) {
            IoFragmentRx::Complete(assembled) => {
                assert!(
                    assembled.len() <= cap,
                    "completed I/O image must stay within caller buffer"
                );
            }
            IoFragmentRx::Progress | IoFragmentRx::Error => {}
        }

        // Periodically verify round-trip fragmentation/reassembly recovers cleanly after garbage.
        if iter % 500 == 499 {
            let snap_len = rng.next_usize(65);
            let mut snap = [0u8; 64];
            rng.fill_bytes(&mut snap[..snap_len]);
            let mut frag = IoFragmenter::new();
            let mut out_buf = [0u8; 64];
            let mut final_len = None;
            while let Some(f) = frag
                .next_frame(id, &snap[..snap_len])
                .expect("snapshot <= 64 bytes always fits")
            {
                if let IoFragmentRx::Complete(done) = rx.receive_checked(&f, &mut out_buf) {
                    final_len = Some(done.len());
                }
            }
            assert_eq!(
                final_len,
                Some(snap_len),
                "IoReassembly must recover cleanly after adversarial traffic"
            );
            assert_eq!(
                &out_buf[..snap_len],
                &snap[..snap_len],
                "round-tripped I/O snapshot bytes must match"
            );
        }
    }
}

#[test]
fn xorshift_ucmm_responder_never_panics_and_maintains_invariants() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-7.2, 2-7.3, 3-3.
    let mut rng = Xorshift64::new(0x0C33_5EED_0003);
    let local = MacId::new(12).expect("valid local MAC ID");
    let mut responders = [
        UcmmResponder::with_body_formats(UcmmBodyFormats::ALL),
        UcmmResponder::for_scanner_with_body_formats(UcmmBodyFormats::ALL),
    ];
    let mut now = 0u64;
    let mut args = [0u8; 16];
    let mut out = [0u8; 16];
    let mut frame_data = [0u8; 8];

    for iter in 0..4_000usize {
        let ucmm = &mut responders[iter % responders.len()];
        let peer = MacId::new(rng.next_u8() & 0x3F).expect("masked 6-bit MAC is valid");
        let svc = match rng.next_u8() % 4 {
            0 => 0x4B,
            1 => 0x4C,
            _ => rng.next_u8(),
        };
        let args_len = rng.next_usize(args.len() + 1);
        let out_len = rng.next_usize(out.len() + 1);
        rng.fill_bytes(&mut args[..args_len]);

        if let Ok(written) = ucmm.management(peer, svc, &args[..args_len], &mut out[..out_len], now)
        {
            assert!(
                written <= out_len,
                "management reply length must not exceed output slice"
            );
        }
        assert_eq!(
            ucmm.body_format().is_some(),
            ucmm.is_open(),
            "negotiated body_format must match open state"
        );

        let raw_id = rng.next_u16() & 0x7FF;
        let dlc = rng.next_usize(9);
        rng.fill_bytes(&mut frame_data[..dlc]);
        let frame = CanFrame::from_raw(raw_id, &frame_data[..dlc]).expect("valid 11-bit CAN frame");
        let route = ucmm.connected_route(local, &frame, rng.next_u8());
        if route.is_some() {
            assert!(
                ucmm.is_open(),
                "connected_route only returns Some when open"
            );
        }

        let obj_req = Request {
            service: rng.next_u8(),
            path: ObjectPath {
                class: if rng.one_in(2) { 5 } else { rng.next_u16() },
                instance: match rng.next_u8() % 4 {
                    0 => 0,
                    1 => devicenet_core::UCMM_INSTANCE,
                    _ => rng.next_u16(),
                },
                attribute: if rng.one_in(4) {
                    None
                } else {
                    Some(u16::from(rng.next_u8() % 24))
                },
            },
            data: &args[..args_len],
        };
        if let Ok(written) = ucmm.object(local, 64, obj_req, &mut out[..out_len], now) {
            assert!(
                written <= out_len,
                "connection object reply must not exceed output slice"
            );
        }

        if iter % 9 == 0 {
            ucmm.touch(now);
        }
        if iter % 13 == 0
            && let Some(formats) = UcmmBodyFormats::from_bits(rng.next_u8() & 0x0F)
        {
            let res = ucmm.set_body_formats(formats);
            if ucmm.is_open() {
                assert!(
                    res.is_err(),
                    "set_body_formats must fail while dynamic connection is open"
                );
            }
        }
        if iter % 29 == 0 {
            ucmm.close(now);
            assert!(!ucmm.is_open(), "close must clear active connection");
        }
        now = now.saturating_add(u64::from(rng.next_u16() % 3_000));
        ucmm.on_time(now);
        assert_eq!(
            ucmm.body_format().is_some(),
            ucmm.is_open(),
            "post-timer body_format must match open state"
        );
    }
}
