//! Direct lookup by producer MAC and predefined Group 1 message ID.

use super::config::{IoChannelConfig, IoError, IoKind};
use crate::mac_index::{MacIndex, SlotId};
use devicenet_core::MacId;
use devicenet_core::protocol::can_id::Group1Message;

impl IoKind {
    const fn message(self) -> Group1Message {
        match self {
            Self::MulticastPoll => Group1Message::MulticastPoll,
            Self::ChangeOfState | Self::Cyclic => Group1Message::CosCyclic,
            Self::BitStrobe => Group1Message::BitStrobe,
            Self::Poll => Group1Message::Poll,
        }
    }
}

// A remote can own at most one channel in each of the four input ports
// (Vol. 3 Fig. 3-7.1). A bidirectional event also consumes the Poll reply
// ID as an ACK, but cannot coexist with a Poll channel.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Ports([Option<SlotId>; 4]);

impl Ports {
    const EMPTY: Self = Self([None; 4]);

    const fn column(message: Group1Message) -> usize {
        (message.as_u8() - Group1Message::MulticastPoll.as_u8()) as usize
    }

    pub(super) fn get(self, message: Group1Message) -> Option<usize> {
        self.0.get(Self::column(message))?.map(SlotId::index)
    }

    fn set(&mut self, kind: IoKind, slot: Option<SlotId>) {
        let column = Self::column(kind.message());
        *self.0.get_mut(column).expect("Group 1 I/O IDs are 12..=15") = slot;
    }

    pub(super) fn indices(self) -> impl Iterator<Item = usize> {
        self.0.into_iter().flatten().map(SlotId::index)
    }

    /// Keep the original slot order for configuration writes, even after a
    /// lower slot is reclaimed. Only the four ports of this peer participate.
    pub(super) fn ordered(self) -> impl Iterator<Item = usize> {
        let mut first = 0;
        core::iter::from_fn(move || {
            let index = self.indices().filter(|&i| i >= first).min()?;
            first = index + 1;
            Some(index)
        })
    }
}

/// A 64-byte MAC directory and four bytes per provisioned channel.
/// Rows are shared by all channels of one remote and independent of their
/// storage slots, so removing the first channel never moves another one.
pub(super) struct Routes<const C: usize> {
    by_mac: MacIndex,
    rows: [Ports; C],
}

impl<const C: usize> Routes<C> {
    pub(super) const EMPTY: Self = Self {
        by_mac: MacIndex::EMPTY,
        rows: [Ports::EMPTY; C],
    };

    pub(super) fn ports(&self, remote: MacId) -> Ports {
        self.by_mac
            .get(remote)
            .and_then(|i| self.rows.get(i))
            .copied()
            .unwrap_or(Ports::EMPTY)
    }

    pub(super) fn channel(&self, remote: MacId, kind: IoKind) -> Option<usize> {
        self.ports(remote).get(kind.message())
    }

    pub(super) fn insert(&mut self, cfg: IoChannelConfig, index: usize) -> Result<(), IoError> {
        let slot = SlotId::new(index).ok_or(IoError::Full)?;
        let row = self
            .by_mac
            .get(cfg.remote)
            .or_else(|| self.rows.iter().position(|&ports| ports == Ports::EMPTY))
            .ok_or(IoError::Full)?;
        let id = SlotId::new(row).ok_or(IoError::Full)?;
        let ports = self.rows.get_mut(row).ok_or(IoError::Full)?;
        let kind = cfg.mode.kind();
        if ports.get(kind.message()).is_some() {
            return Err(IoError::Conflict);
        }
        ports.set(kind, Some(slot));
        self.by_mac.set(cfg.remote, Some(id));
        Ok(())
    }

    pub(super) fn remove(&mut self, cfg: IoChannelConfig) {
        let row = self.by_mac.get(cfg.remote).expect("registered I/O channel");
        let ports = self.rows.get_mut(row).expect("registered MAC row");
        ports.set(cfg.mode.kind(), None);
        if *ports == Ports::EMPTY {
            self.by_mac.set(cfg.remote, None);
        }
    }
}
