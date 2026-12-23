//! Six-bit address lookup without reserving 64 full peer or channel objects.

use core::num::NonZeroU8;
use devicenet_core::MacId;

const ADDRESS_COUNT: usize = MacId::MAX.get() as usize + 1;

/// One-based encoding keeps `Option<SlotId>` one byte and zero-initializable.
/// At most 63 remote addresses can own four distinct Group 1 ports each.
/// First-free allocation therefore fits even with oversized const capacities.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct SlotId(NonZeroU8);

impl SlotId {
    pub(crate) fn new(index: usize) -> Option<Self> {
        NonZeroU8::new(u8::try_from(index).ok()?.checked_add(1)?).map(Self)
    }

    pub(crate) const fn index(self) -> usize {
        (self.0.get() - 1) as usize
    }
}

/// The key is always a validated MAC ID, including 0 and 63.
pub(crate) struct MacIndex([Option<SlotId>; ADDRESS_COUNT]);

impl MacIndex {
    pub(crate) const EMPTY: Self = Self([None; ADDRESS_COUNT]);

    pub(crate) fn get(&self, mac: MacId) -> Option<usize> {
        self.0.get(usize::from(mac.get()))?.map(SlotId::index)
    }

    pub(crate) fn set(&mut self, mac: MacId, slot: Option<SlotId>) {
        let entry = self
            .0
            .get_mut(usize::from(mac.get()))
            .expect("validated MAC ID");
        *entry = slot;
    }
}

const _: () = assert!(
    size_of::<MacIndex>() == ADDRESS_COUNT,
    "one byte per MAC ID"
);
