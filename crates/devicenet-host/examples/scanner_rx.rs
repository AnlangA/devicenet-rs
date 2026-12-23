//! Measure receive and lookup costs with 1, 8 and 32 Group 2 Only devices.
//! Run `cargo run --release -p devicenet-host --example scanner_rx --locked`.
//! Each result is the median of seven batches of 32,768 frames. The driver
//! clock is held constant. Discovery, configuration, verification and printing
//! are outside the timer. This measures CPU dispatch, not CAN latency.

use devicenet_core::protocol::can_id::{self, Group1Message, Group2Message};
use devicenet_core::protocol::service;
use devicenet_core::{CanFrame, MacId, Node, TxCompletion, TxOutcome};
use devicenet_host::LinkState;
use devicenet_host::io::{AckPolicy, IoChannelConfig, IoKind, TriggerDirection};
use devicenet_host::scanner::{PeerConfig, PeerStatus, Scanner};
use std::hint::black_box;
use std::time::Instant;

type Fleet<const N: usize> = Scanner<N, N, 64, 8, 1>;

fn mac(index: usize) -> MacId {
    MacId::new(u8::try_from(index).expect("index fits a byte")).expect("MAC ID within 0..64")
}

fn online<const N: usize>() -> Fleet<N> {
    let mut scanner = Fleet::new(mac(0));
    for remote in (1..=N).map(mac) {
        scanner
            .add(remote, PeerConfig::default())
            .expect("unique peer");
        scanner
            .configure_io(IoChannelConfig::cyclic(
                remote,
                AckPolicy::Unacknowledged,
                TriggerDirection::InputOnly,
                4,
                0,
                50,
            ))
            .expect("one channel per peer");
    }
    scanner
        .set_link_state(LinkState::Online)
        .expect("manual admission");
    // Ignore both UCMM discovery attempts, then emulate allocation and EPR writes.
    for tick in [0, 1_000, 2_000] {
        scanner.on_time(tick);
        while let Some(tx) = scanner.pending_tx() {
            let (token, frame) = (tx.token, *tx.frame);
            assert_eq!(
                scanner.complete_tx(token, TxOutcome::Sent),
                TxCompletion::Applied,
                "scanner must accept the fresh token"
            );
            let Some((remote, message)) = can_id::parse_group2(frame.id()) else {
                assert_eq!(
                    frame.id(),
                    can_id::ucmm_request_id(mac(0)),
                    "discovery frame"
                );
                continue;
            };
            let id = Group2Message::ExplicitResponse.can_id(remote);
            let response = match (message, frame.data()) {
                (
                    Group2Message::UnconnectedRequest,
                    [header, service::ALLOCATE_MASTER_SLAVE, ..],
                ) => CanFrame::new(
                    id,
                    &[
                        *header,
                        service::ALLOCATE_MASTER_SLAVE | service::REPLY_BIT,
                        0,
                    ],
                ),
                (
                    Group2Message::ExplicitRequest,
                    [header, service::SET_ATTRIBUTE_SINGLE, _, _, 9, lo, hi],
                ) => CanFrame::new(
                    id,
                    &[
                        *header,
                        service::SET_ATTRIBUTE_SINGLE | service::REPLY_BIT,
                        *lo,
                        *hi,
                    ],
                ),
                _ => panic!("unexpected setup frame {frame:?}"),
            }
            .expect("short configuration response");
            scanner.on_frame(&response).expect("configuration reply");
        }
    }
    assert!(
        scanner
            .peers()
            .all(|(_, status)| status == PeerStatus::OnlineGroup2),
        "all peers must finish discovery"
    );
    scanner
}

fn measure<T>(items: &[T], mut process: impl FnMut(&T)) -> u128 {
    const COUNT: usize = 32_768;
    let mut samples = [0; 7];
    for sample in &mut samples {
        let start = Instant::now();
        for item in items.iter().cycle().take(COUNT) {
            process(black_box(item));
        }
        *sample = start.elapsed().as_nanos() / COUNT as u128;
    }
    samples.sort_unstable();
    samples[3]
}

fn run<const N: usize>() {
    let mut scanner = online::<N>();
    // Some data images begin with a byte indistinguishable from an explicit
    // header addressed to our scanner. The second byte identifies the sender.
    let sample = |remote: MacId| [remote.get() % 2, remote.get(), 3, 4];
    let input = |remote| {
        CanFrame::new(Group1Message::CosCyclic.can_id(remote), &sample(remote))
            .expect("four bytes fit in a CAN frame")
    };
    let frames: [CanFrame; N] = std::array::from_fn(|i| input(mac(i + 1)));
    let mut receive = |frame: &CanFrame| scanner.on_frame(frame).expect("unacknowledged input");
    let cyclic = measure(&frames, &mut receive);
    let unrelated = measure(&[input(mac(63))], receive);
    let remotes: [MacId; N] = std::array::from_fn(|i| mac(i + 1));
    let lookup = measure(&remotes, |&remote| {
        black_box((
            scanner.status(remote),
            scanner.input(remote, IoKind::Cyclic),
        ));
    });
    for peer in (1..=N).map(mac) {
        assert_eq!(
            scanner.input(peer, IoKind::Cyclic),
            Some(&sample(peer)[..]),
            "each peer must receive its cyclic sample"
        );
    }
    #[expect(clippy::print_stdout, reason = "the example reports benchmark results")]
    {
        println!(
            "{N:2} peers: {cyclic:5} ns/cyclic frame, {unrelated:5} ns/unrelated frame, {lookup:5} ns/status + input"
        );
    }
}

fn main() {
    #[expect(clippy::print_stdout, reason = "report memory cost alongside timing")]
    {
        println!(
            "Scanner<4, 8, 128, 32, 2, 16>: {} bytes",
            size_of::<Scanner<4, 8, 128, 32, 2, 16>>()
        );
    }
    run::<1>();
    run::<8>();
    run::<32>();
}
