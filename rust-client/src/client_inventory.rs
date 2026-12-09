//! Native model for nine logical creative hotbar slots containing simple numeric
//! item stacks. No menu slot mapping, creative actions, item visuals or player
//! inventory interaction are implemented here.

use crate::inventory_wire::{ItemStack, MAX_STACK_COUNT};

pub const HOTBAR_SLOTS: usize = 9;
pub const MAX_CONTAINER_REVISION: i32 = 0x7fff;
const HALF_REVISION_RANGE: i32 = (MAX_CONTAINER_REVISION + 1) / 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientInventoryError {
    InvalidSlot(usize),
    InvalidSlotCount(usize),
    InvalidStack {
        index: usize,
        item_id: u32,
        count: u32,
    },
    InvalidRevision(i32),
    StaleRevision {
        current: i32,
        received: i32,
    },
}

/// View of one player hotbar within a single connection. The caller normalizes
/// server packet slots to hotbar indexes 0 through 8. Use a fresh model for a
/// new player/session or when rebasing to a different container revision stream.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ClientInventory {
    slots: [Option<ItemStack>; HOTBAR_SLOTS],
    selected: usize,
    revision: Option<i32>,
}

impl ClientInventory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn slots(&self) -> &[Option<ItemStack>; HOTBAR_SLOTS] {
        &self.slots
    }

    pub fn selected_slot(&self) -> usize {
        self.selected
    }

    pub fn held(&self) -> Option<ItemStack> {
        self.slots[self.selected]
    }

    pub fn revision(&self) -> Option<i32> {
        self.revision
    }

    /// Update visible selection; the caller can use `true` to decide whether to
    /// send a local selection message. This changes neither items nor revision,
    /// and can also apply a server-selected slot without sending a response.
    pub fn select(&mut self, index: usize) -> Result<bool, ClientInventoryError> {
        validate_index(index)?;
        let changed = self.selected != index;
        self.selected = index;
        Ok(changed)
    }

    /// Apply a normalized authoritative container snapshot atomically. Existing
    /// selection survives; an empty selected slot correctly shows no held item.
    pub fn replace_container(
        &mut self,
        revision: i32,
        slots: &[Option<ItemStack>],
    ) -> Result<(), ClientInventoryError> {
        self.validate_revision(revision)?;
        let slots: &[Option<ItemStack>; HOTBAR_SLOTS] = slots
            .try_into()
            .map_err(|_| ClientInventoryError::InvalidSlotCount(slots.len()))?;
        for (index, stack) in slots.iter().copied().enumerate() {
            validate_stack(index, stack)?;
        }
        self.slots = *slots;
        self.revision = Some(revision);
        Ok(())
    }

    /// Apply an authoritative container correction for one normalized slot.
    pub fn set_slot(
        &mut self,
        revision: i32,
        index: usize,
        stack: Option<ItemStack>,
    ) -> Result<(), ClientInventoryError> {
        self.validate_revision(revision)?;
        self.set_player_slot(index, stack)?;
        self.revision = Some(revision);
        Ok(())
    }

    /// Apply a dedicated unrevisioned player inventory update in wire order,
    /// without changing the separate menu revision. Do not use for local prediction.
    pub fn set_player_slot(
        &mut self,
        index: usize,
        stack: Option<ItemStack>,
    ) -> Result<(), ClientInventoryError> {
        validate_index(index)?;
        validate_stack(index, stack)?;
        self.slots[index] = stack;
        Ok(())
    }

    fn validate_revision(&self, received: i32) -> Result<(), ClientInventoryError> {
        if !(0..=MAX_CONTAINER_REVISION).contains(&received) {
            return Err(ClientInventoryError::InvalidRevision(received));
        }
        if let Some(current) = self.revision {
            // Local acceptance policy for a wrapping 15-bit counter, not a wire
            // reordering guarantee: equal revisions are valid corrections; forward
            // deltas must be less than half a window; exact half is ambiguous.
            let delta = (received - current) & MAX_CONTAINER_REVISION;
            if delta >= HALF_REVISION_RANGE {
                return Err(ClientInventoryError::StaleRevision { current, received });
            }
        }
        Ok(())
    }
}

fn validate_index(index: usize) -> Result<(), ClientInventoryError> {
    if index >= HOTBAR_SLOTS {
        Err(ClientInventoryError::InvalidSlot(index))
    } else {
        Ok(())
    }
}

fn validate_stack(index: usize, stack: Option<ItemStack>) -> Result<(), ClientInventoryError> {
    if let Some(ItemStack { item_id, count }) = stack {
        if item_id == 0 || item_id > i32::MAX as u32 || count == 0 || count > MAX_STACK_COUNT {
            return Err(ClientInventoryError::InvalidStack {
                index,
                item_id,
                count,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STONE: ItemStack = ItemStack {
        item_id: 1,
        count: 64,
    };
    const OTHER: ItemStack = ItemStack {
        item_id: 300,
        count: 1,
    };

    #[test]
    fn authoritative_snapshot_and_corrections_control_visible_held_stack() {
        let mut inventory = ClientInventory::new();
        assert_eq!(inventory.selected_slot(), 0);
        assert_eq!(inventory.held(), None);
        assert_eq!(inventory.revision(), None);
        let mut snapshot = [None; HOTBAR_SLOTS];
        snapshot[1] = Some(STONE);
        snapshot[8] = Some(OTHER);
        assert_eq!(inventory.replace_container(12, &snapshot), Ok(()));

        assert_eq!(inventory.select(8), Ok(true));
        assert_eq!(inventory.select(8), Ok(false));
        assert_eq!(inventory.held(), Some(OTHER));
        assert_eq!(inventory.revision(), Some(12)); // Selection is not a container mutation.

        assert_eq!(inventory.set_slot(13, 1, None), Ok(()));
        assert_eq!(inventory.held(), Some(OTHER)); // Offhand/hotbar presentation is not guessed.
        assert_eq!(inventory.set_slot(13, 8, Some(STONE)), Ok(())); // Equal-revision correction.
        assert_eq!(inventory.held(), Some(STONE));
        assert_eq!(inventory.set_slot(14, 8, None), Ok(()));
        assert_eq!(inventory.held(), None);
        assert_eq!(inventory.revision(), Some(14));

        snapshot[8] = Some(OTHER);
        assert_eq!(inventory.replace_container(15, &snapshot), Ok(()));
        assert_eq!(inventory.selected_slot(), 8);
        assert_eq!(inventory.held(), Some(OTHER));
    }

    #[test]
    fn newer_revision_wraps_without_allowing_delayed_updates_to_undo_it() {
        let mut inventory = ClientInventory::new();
        inventory.set_slot(32767, 0, Some(OTHER)).unwrap();
        assert_eq!(inventory.set_slot(0, 0, Some(STONE)), Ok(()));
        let after_wrap = inventory.clone();
        assert_eq!(
            inventory.set_slot(32767, 0, None),
            Err(ClientInventoryError::StaleRevision {
                current: 0,
                received: 32767
            })
        );
        assert_eq!(
            inventory.replace_container(32760, &[None; HOTBAR_SLOTS]),
            Err(ClientInventoryError::StaleRevision {
                current: 0,
                received: 32760
            })
        );
        assert_eq!(
            inventory.set_slot(16384, 0, None),
            Err(ClientInventoryError::StaleRevision {
                current: 0,
                received: 16384
            })
        );
        assert_eq!(inventory, after_wrap);
        assert_eq!(inventory.set_slot(2, 0, Some(OTHER)), Ok(())); // Skips are normal.
        assert_eq!(inventory.held(), Some(OTHER));
    }

    #[test]
    fn invalid_late_slot_or_snapshot_leaves_both_revision_and_inventory_unchanged() {
        let mut inventory = ClientInventory::new();
        inventory.set_slot(1, 0, Some(STONE)).unwrap();
        let before = inventory.clone();

        assert_eq!(
            inventory.select(9),
            Err(ClientInventoryError::InvalidSlot(9))
        );
        assert_eq!(
            inventory.set_slot(2, usize::MAX, None),
            Err(ClientInventoryError::InvalidSlot(usize::MAX))
        );
        assert_eq!(
            inventory.set_slot(-1, 0, None),
            Err(ClientInventoryError::InvalidRevision(-1))
        );
        assert_eq!(
            inventory.set_slot(32768, 0, None),
            Err(ClientInventoryError::InvalidRevision(32768))
        );
        for count in [8, 10, 46] {
            assert_eq!(
                inventory.replace_container(2, &vec![None; count]),
                Err(ClientInventoryError::InvalidSlotCount(count))
            );
        }
        for (item_id, count) in [(0, 1), (u32::MAX, 1), (1, 0), (1, MAX_STACK_COUNT + 1)] {
            let mut slots = [Some(OTHER); HOTBAR_SLOTS];
            slots[8] = Some(ItemStack { item_id, count });
            assert_eq!(
                inventory.replace_container(3, &slots),
                Err(ClientInventoryError::InvalidStack {
                    index: 8,
                    item_id,
                    count
                })
            );
        }
        assert_eq!(inventory, before);
        assert_eq!(inventory.held(), Some(STONE));
    }

    #[test]
    fn unrevisioned_player_inventory_update_does_not_advance_menu_revision() {
        let mut inventory = ClientInventory::new();
        assert_eq!(inventory.set_player_slot(1, Some(OTHER)), Ok(()));
        assert_eq!(inventory.revision(), None);
        assert_eq!(inventory.select(1), Ok(true));
        assert_eq!(inventory.held(), Some(OTHER));

        inventory.set_slot(17, 1, Some(STONE)).unwrap();
        assert_eq!(inventory.set_player_slot(1, None), Ok(()));
        assert_eq!(inventory.revision(), Some(17));
        assert_eq!(inventory.held(), None);
        assert_eq!(inventory.slots()[0], None);
    }
}
