//! A session's quest-log view. The descriptor remains twenty slots; Keldurn's negotiated
//! extension supplies a second, independent twenty-slot window.

use std::ops::{Deref, DerefMut};

use super::{QuestSlotView, QUEST_LOG_SLOTS};

/// The largest quest log Keldurn's version-1 extension negotiates.
pub const MAX_QUEST_LOG_SLOTS: usize = 40;

/// All quest slots visible to a VM, with their physical slot numbers preserved. Slots beyond
/// the session's negotiated capacity are inaccessible, even if the snapshot carries them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuestLogSlotsView {
    slots: [QuestSlotView; MAX_QUEST_LOG_SLOTS],
    capacity: u8,
}

impl Default for QuestLogSlotsView {
    fn default() -> Self {
        Self::from([QuestSlotView::default(); QUEST_LOG_SLOTS])
    }
}

impl From<[QuestSlotView; QUEST_LOG_SLOTS]> for QuestLogSlotsView {
    fn from(stock: [QuestSlotView; QUEST_LOG_SLOTS]) -> Self {
        let mut slots = [QuestSlotView::default(); MAX_QUEST_LOG_SLOTS];
        slots[..QUEST_LOG_SLOTS].copy_from_slice(&stock);
        Self {
            slots,
            capacity: QUEST_LOG_SLOTS as u8,
        }
    }
}

impl QuestLogSlotsView {
    /// Combine the unchanged descriptor window and a session overlay. An invalid capacity
    /// cannot produce an extended view.
    pub fn extended(
        stock: [QuestSlotView; QUEST_LOG_SLOTS],
        extra: [QuestSlotView; QUEST_LOG_SLOTS],
        capacity: u8,
    ) -> Option<Self> {
        if !(QUEST_LOG_SLOTS..=MAX_QUEST_LOG_SLOTS).contains(&usize::from(capacity)) {
            return None;
        }
        let mut view = Self::from(stock);
        view.slots[QUEST_LOG_SLOTS..].copy_from_slice(&extra);
        view.capacity = capacity;
        Some(view)
    }

    /// The negotiated limit, twenty until the server advertises an extension.
    pub fn capacity(&self) -> usize {
        usize::from(self.capacity)
    }

    /// The original descriptor window, for legacy live-query providers and test fixtures.
    pub fn stock(&self) -> [QuestSlotView; QUEST_LOG_SLOTS] {
        std::array::from_fn(|i| self.slots[i])
    }
}

impl Deref for QuestLogSlotsView {
    type Target = [QuestSlotView];

    fn deref(&self) -> &Self::Target {
        &self.slots[..self.capacity()]
    }
}

impl DerefMut for QuestLogSlotsView {
    fn deref_mut(&mut self) -> &mut Self::Target {
        let capacity = self.capacity();
        &mut self.slots[..capacity]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_masks_extras_without_renumbering_physical_slots() {
        let stock = std::array::from_fn(|i| QuestSlotView {
            quest_id: i as u32 + 1,
            ..Default::default()
        });
        let extra = std::array::from_fn(|i| QuestSlotView {
            quest_id: i as u32 + 101,
            ..Default::default()
        });
        for capacity in 20..=40 {
            let view = QuestLogSlotsView::extended(stock, extra, capacity).unwrap();
            assert_eq!(view.stock(), stock);
            assert_eq!(view.len(), usize::from(capacity));
            for slot in 20..usize::from(capacity) {
                assert_eq!(view[slot].quest_id, slot as u32 + 81);
            }
            assert!(view.get(usize::from(capacity)).is_none());
        }
        for capacity in [0, 19, 41, 255] {
            assert!(QuestLogSlotsView::extended(stock, extra, capacity).is_none());
        }
    }

    #[test]
    fn a_legacy_provider_remains_an_exact_twenty_slot_view() {
        let mut stock = [QuestSlotView::default(); QUEST_LOG_SLOTS];
        stock[19].quest_id = 900;
        let view = QuestLogSlotsView::from(stock);
        assert_eq!(view.capacity(), 20);
        assert_eq!(view.stock(), stock);
        assert!(view.get(20).is_none());
        assert_eq!(QuestLogSlotsView::default().len(), 20);
    }
}
