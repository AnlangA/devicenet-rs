//! In-place I/O image, reassembly receiver, and per-channel runtime state for [`super::IoScanner`].

use super::config::{AckSizes, IoChannelConfig, IoFault, IoMode, IoStatus};
use devicenet_core::protocol::can_id;
use devicenet_core::{CanFrame, IoReassembly, MacId};

pub(super) const ZERO_MAC: MacId = MacId::new(0).expect("MAC ID 0 is valid");

/// Fixed-capacity I/O payload image; intentionally non-`Copy` to prevent large stack copies.
pub(super) struct Image<const B: usize> {
    bytes: [u8; B],
    len: u16,
}

impl<const B: usize> Image<B> {
    pub(super) const EMPTY: Self = Self {
        bytes: [0; B],
        len: 0,
    };

    pub(super) fn as_slice(&self) -> &[u8] {
        self.bytes.get(..usize::from(self.len)).unwrap_or(&[])
    }

    pub(super) fn store(&mut self, data: &[u8]) {
        if let Some(dst) = self.bytes.get_mut(..data.len()) {
            dst.copy_from_slice(data);
            self.len = u16::try_from(data.len()).expect("I/O image length fits u16 capacity");
        }
    }

    pub(super) fn copy_from(&mut self, other: &Self) {
        self.store(other.as_slice());
    }

    pub(super) const fn clear(&mut self) {
        self.len = 0;
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

pub(super) struct Receiver<const B: usize> {
    image: Image<B>,
    partial: [u8; B],
    pub(super) rx: IoReassembly,
    received: bool,
}

impl<const B: usize> Receiver<B> {
    pub(super) const EMPTY: Self = Self {
        image: Image::EMPTY,
        partial: [0; B],
        rx: IoReassembly::new(),
        received: false,
    };

    pub(super) fn reset(&mut self) {
        self.image.clear();
        self.rx.reset();
        self.received = false;
    }

    pub(super) fn accept(&mut self, size: u16, frame: &CanFrame) -> bool {
        let size = usize::from(size);
        let data = if size > can_id::MAX_DLC {
            let Some(buf) = self.partial.get_mut(..size) else {
                return false;
            };
            let Some(complete) = self.rx.receive(frame, buf) else {
                return false;
            };
            complete
        } else {
            if frame.data().len() > size {
                return false;
            }
            frame.data()
        };
        self.image.store(data);
        self.received = true;
        true
    }

    pub(super) fn latest(&self) -> Option<&[u8]> {
        self.received.then_some(self.image.as_slice())
    }

    pub(super) const fn latest_is_empty(&self) -> bool {
        !self.received || self.image.is_empty()
    }
}

#[derive(Clone, Copy)]
pub(super) struct ChannelFlags(u8);

impl ChannelFlags {
    pub(super) const HAS_DUE: u8 = 1 << 0;
    pub(super) const HAS_REPLY_BY: u8 = 1 << 1;
    pub(super) const HAS_INPUT_BY: u8 = 1 << 2;
    pub(super) const DIRTY: u8 = 1 << 3;
    pub(super) const RETRY_PENDING: u8 = 1 << 4;
    pub(super) const ACK_DUE: u8 = 1 << 5;
    pub(super) const STAGED: u8 = 1 << 6;
    const ACK_PENDING: u8 = Self::HAS_REPLY_BY | Self::RETRY_PENDING | Self::ACK_DUE;

    pub(super) const INITIAL: Self = Self(Self::HAS_DUE | Self::DIRTY);

    pub(super) const fn get(self, mask: u8) -> bool {
        self.0 & mask != 0
    }

    pub(super) const fn set(&mut self, mask: u8) {
        self.0 |= mask;
    }

    pub(super) const fn clear(&mut self, mask: u8) {
        self.0 &= !mask;
    }
}

pub(super) struct Channel<const B: usize, const A: usize> {
    pub(super) config: IoChannelConfig,
    pub(super) output: Image<B>,
    pub(super) last_output: Image<B>,
    pub(super) input: Receiver<B>,
    pub(super) ack_input: Receiver<A>,
    pub(super) ack_output: Image<A>,
    pub(super) due: u64,
    pub(super) inhibit_until: u64,
    pub(super) reply_by: u64,
    pub(super) input_by: u64,
    pub(super) ack_sizes: AckSizes,
    pub(super) state: IoStatus,
    pub(super) retries: u8,
    pub(super) flags: ChannelFlags,
}

impl<const B: usize, const A: usize> Channel<B, A> {
    const EMPTY: Self = Self {
        config: IoChannelConfig::poll(ZERO_MAC, 0, 0, 0, 0),
        output: Image::EMPTY,
        last_output: Image::EMPTY,
        input: Receiver::EMPTY,
        ack_input: Receiver::EMPTY,
        ack_output: Image::EMPTY,
        due: 0,
        inhibit_until: 0,
        reply_by: 0,
        input_by: 0,
        ack_sizes: AckSizes::EMPTY,
        state: IoStatus::Active,
        retries: 0,
        flags: ChannelFlags::INITIAL,
    };

    /// Initialize directly into caller-owned storage without constructing a large stack temporary.
    pub(super) fn insert_in_place(
        slot: &mut crate::ZeroSlot<Self>,
        config: IoChannelConfig,
        now: u64,
    ) {
        *slot = const { crate::ZeroSlot::Live(Self::EMPTY) };
        if let Some(ch) = slot.as_mut() {
            ch.config = config;
            ch.due = now;
            ch.inhibit_until = now;
            ch.watch_input(now);
        }
    }

    /// Initialize a pre-configured staged slot before the remote connection is attached.
    pub(super) fn insert_staged(slot: &mut crate::ZeroSlot<Self>, config: IoChannelConfig) {
        *slot = const { crate::ZeroSlot::Live(Self::EMPTY) };
        if let Some(ch) = slot.as_mut() {
            ch.config = config;
            ch.flags = ChannelFlags(ChannelFlags::STAGED);
        }
    }

    /// Reset transient timers/receivers in place for resume while preserving staged outputs and ACKs.
    pub(super) fn reset_for_resume(&mut self, now: u64) {
        self.last_output.clear();
        self.input.reset();
        self.ack_input.reset();
        self.due = now;
        self.inhibit_until = now;
        self.reply_by = 0;
        self.input_by = 0;
        self.state = IoStatus::Active;
        self.retries = 0;
        self.flags = ChannelFlags::INITIAL;
        self.watch_input(now);
    }

    /// Return an attached channel back to staged state while preserving staged outputs and ACKs.
    pub(super) fn reset_to_staged(&mut self) {
        self.last_output.clear();
        self.input.reset();
        self.ack_input.reset();
        self.due = 0;
        self.inhibit_until = 0;
        self.reply_by = 0;
        self.input_by = 0;
        self.state = IoStatus::Active;
        self.retries = 0;
        self.flags = ChannelFlags(ChannelFlags::STAGED);
    }

    pub(super) fn stage_output(&mut self, data: &[u8]) -> bool {
        if self.output.as_slice() == data {
            return false;
        }
        self.output.store(data);
        self.flags.set(ChannelFlags::DIRTY);
        true
    }

    /// A completed zero-length image counts as received traffic too.
    pub(super) const fn has_ack_activity(&self) -> bool {
        self.flags.get(ChannelFlags::ACK_PENDING) || self.input.received || self.ack_input.received
    }

    pub(super) const fn due(&self) -> Option<u64> {
        if self.flags.get(ChannelFlags::HAS_DUE) {
            Some(self.due)
        } else {
            None
        }
    }

    pub(super) const fn reply_by(&self) -> Option<u64> {
        if self.flags.get(ChannelFlags::HAS_REPLY_BY) {
            Some(self.reply_by)
        } else {
            None
        }
    }

    pub(super) const fn input_by(&self) -> Option<u64> {
        if self.flags.get(ChannelFlags::HAS_INPUT_BY) {
            Some(self.input_by)
        } else {
            None
        }
    }

    pub(super) const fn watch_input(&mut self, now: u64) {
        if self.config.mode.is_triggered() && self.config.input_watchdog_ms != 0 {
            self.input_by = now.saturating_add(self.config.input_watchdog_ms as u64);
            self.flags.set(ChannelFlags::HAS_INPUT_BY);
        } else {
            self.flags.clear(ChannelFlags::HAS_INPUT_BY);
        }
    }

    pub(super) fn work_at(&self, now: u64) -> Option<u64> {
        if self.state != IoStatus::Active {
            return None;
        }
        if self.flags.get(ChannelFlags::ACK_DUE) || self.flags.get(ChannelFlags::RETRY_PENDING) {
            return Some(now);
        }
        if !self.config.mode.produces() || self.flags.get(ChannelFlags::HAS_REPLY_BY) {
            return None;
        }
        if self.flags.get(ChannelFlags::DIRTY)
            && matches!(self.config.mode, IoMode::ChangeOfState { .. })
        {
            return Some(
                self.due()
                    .map_or(self.inhibit_until, |period| period.min(self.inhibit_until)),
            );
        }
        self.due()
    }

    pub(super) fn expire(&mut self, now: u64) {
        if self.state != IoStatus::Active {
            return;
        }
        if self.flags.get(ChannelFlags::HAS_INPUT_BY) && self.input_by <= now {
            self.state = IoStatus::TimedOut(IoFault::InputTimeout);
        } else if self.flags.get(ChannelFlags::HAS_REPLY_BY) && self.reply_by <= now {
            self.flags.clear(ChannelFlags::HAS_REPLY_BY);
            if self.config.mode.is_triggered() {
                self.ack_input.rx.reset();
            } else {
                self.input.rx.reset();
            }
            // CIP Vol. 1 §5A-31.6.3: at ACK timeout, prefer new COS
            // data when the inhibit timer has already expired.
            if matches!(self.config.mode, IoMode::ChangeOfState { .. })
                && self.flags.get(ChannelFlags::DIRTY)
                && self.inhibit_until <= now
            {
                return;
            }
            if self.config.mode.is_acknowledged() && self.retries < self.config.mode.ack_retries() {
                self.retries += 1;
                self.flags.set(ChannelFlags::RETRY_PENDING);
            } else {
                self.state = IoStatus::TimedOut(IoFault::ResponseTimeout);
            }
        }
    }
}
