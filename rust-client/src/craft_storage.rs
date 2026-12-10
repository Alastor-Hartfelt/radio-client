//! Pure planning and reconciliation for a single owned craft result.
//! Does not read browser state, write to the connection, or advance inventory.
use crate::{
    client_inventory::MAX_CONTAINER_REVISION,
    fixture_craft::{CraftSnapshot, FixtureCraft, MAX_AIMED_CRAFT_CONTAINER_ID, OAK_PLANKS_ID},
    inventory_wire::ItemStack,
};

const FIRST_STORAGE_SLOT: usize = 10;
const LAST_STORAGE_SLOT: usize = 45;
const REVISION_HALF_RANGE: i32 = (MAX_CONTAINER_REVISION + 1) / 2;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CraftStoragePlan {
    before: CraftSnapshot,
    slot: usize,
    stack: ItemStack,
}

impl CraftStoragePlan {
    /// The operational caller uses the already-confirmed craft pickup. Tests
    /// can exercise snapshot and authority invariants without a socket.
    pub(crate) fn from_confirmed_pickup(fixture: &FixtureCraft, slot: usize) -> Option<Self> {
        Self::from_snapshot(fixture.snapshot()?, fixture.pickup_cursor()?, slot)
    }

    fn from_snapshot(before: &CraftSnapshot, stack: ItemStack, slot: usize) -> Option<Self> {
        if !(FIRST_STORAGE_SLOT..=LAST_STORAGE_SLOT).contains(&slot)
            || !(1..=MAX_AIMED_CRAFT_CONTAINER_ID).contains(&before.container_id)
            || !(0..=MAX_CONTAINER_REVISION).contains(&before.revision)
            || before.slots[slot].is_some()
            || before.slots[..FIRST_STORAGE_SLOT].iter().any(Option::is_some)
            || before.carried != Some(stack)
            || stack.item_id != OAK_PLANKS_ID
            || stack.count != 4
        {
            return None;
        }
        Some(Self { before: before.clone(), slot, stack })
    }

    pub(crate) fn click_fields(&self) -> (i32, i32, usize, ItemStack) {
        (self.before.container_id, self.before.revision, self.slot, self.stack)
    }

    /// Newer full snapshot, same owner, only the selected empty slot and
    /// cursor differ. No optimistic storage count and no partial proof.
    pub(crate) fn confirms(&self, now: &CraftSnapshot) -> bool {
        if now.container_id != self.before.container_id
            || !(0..=MAX_CONTAINER_REVISION).contains(&now.revision)
            || now.carried.is_some()
            || now.slots[self.slot] != Some(self.stack)
        {
            return false;
        }
        let step = (now.revision - self.before.revision).rem_euclid(MAX_CONTAINER_REVISION + 1);
        (1..REVISION_HALF_RANGE).contains(&step)
            && now.slots.iter().zip(self.before.slots.iter()).enumerate()
                .all(|(i, (after, before))| i == self.slot || after == before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_craft::{CRAFTING_TABLE_SLOTS, OAK_LOG_ID};

    const PLANKS: ItemStack = ItemStack { item_id: OAK_PLANKS_ID, count: 4 };
    const LOG: ItemStack = ItemStack { item_id: OAK_LOG_ID, count: 1 };

    fn before() -> CraftSnapshot {
        let mut slots = [None; CRAFTING_TABLE_SLOTS];
        slots[10] = Some(LOG);
        CraftSnapshot { container_id: 12, revision: MAX_CONTAINER_REVISION, slots, carried: Some(PLANKS) }
    }

    #[test]
    fn planning_requires_a_known_empty_storage_slot_and_exact_cursor() {
        let original=before();
        for slot in [0,1,9,10,46,usize::MAX] {
            assert!(CraftStoragePlan::from_snapshot(&original, PLANKS, slot).is_none());
        }
        for slot in [11,45] {
            let plan=CraftStoragePlan::from_snapshot(&original, PLANKS, slot).unwrap();
            assert_eq!(plan.click_fields(), (12, MAX_CONTAINER_REVISION, slot, PLANKS));
            assert_eq!(original.slots[slot],None);
        }
        assert!(CraftStoragePlan::from_snapshot(&original, LOG, 11).is_none());
        let mut foreign=original;
        foreign.container_id=0;
        assert!(CraftStoragePlan::from_snapshot(&foreign,PLANKS,11).is_none());
    }

    #[test]
    fn primary_click_encodes_only_the_selected_slot_and_empty_cursor() {
        let original = before();
        let plan = CraftStoragePlan::from_snapshot(&original, PLANKS, 11).unwrap();
        let (packet, fields) = crate::container_click::encode_craft_storage(&plan);
        assert_eq!(packet, 0x12);
        assert_eq!(fields,
            [12, 0xff, 0xff, 1, 0, 11, 0, 0, 1, 0, 11, 1, 63, 4, 0, 0, 0]);
        assert_eq!(original.slots[11], None);
        assert_eq!(original.carried, Some(PLANKS));
    }

    #[test]
    fn only_a_new_owner_snapshot_with_the_exact_delta_can_confirm() {
        let original=before();
        let plan=CraftStoragePlan::from_snapshot(&original,PLANKS,11).unwrap();
        assert!(!plan.confirms(&original));
        let mut now=original;
        now.revision=0;
        now.slots[11]=Some(PLANKS);
        assert!(!plan.confirms(&now));
        now.carried=None;
        assert!(plan.confirms(&now)); // Valid revision wrap.
        let mut wrong=now.clone();
        wrong.slots[10]=None;
        assert!(!plan.confirms(&wrong));
        wrong=now.clone();
        wrong.container_id=13;
        assert!(!plan.confirms(&wrong));
        wrong=now.clone();
        wrong.revision=MAX_CONTAINER_REVISION;
        assert!(!plan.confirms(&wrong));
        wrong.revision=REVISION_HALF_RANGE - 1;
        assert!(!plan.confirms(&wrong));
    }
}
