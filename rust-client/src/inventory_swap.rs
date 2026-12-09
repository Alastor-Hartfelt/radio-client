//! Authoritative menu-0 state for one synthetic 26.2 hotbar-swap flow.
//! No UI or network lifecycle. Predicts a click packet, never slot writes.
//!
//! The caller must report player-menu activation/deactivation, deliver every
//! relevant packet in wire order, and invalidate on uncertain delivery. Vanilla
//! need not echo matching client predictions: a fresh full snapshot is required
//! here before another request; this is not a general click acknowledgment.

use crate::{
    client_inventory::MAX_CONTAINER_REVISION,
    container_click::{self, ContainerClickError, HotbarButton, PlayerMenuSlot},
    inventory_wire::{self, InventoryError, InventoryPacket, ItemStack, MAX_STACK_COUNT},
};

pub const PLAYER_MENU_SLOTS: usize = 46;
const PLAYER_CONTAINER: i32 = 0;
const HALF_REVISION_RANGE: i32 = (MAX_CONTAINER_REVISION + 1) / 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InventorySwapError {
    InactiveMenu,
    MissingSnapshot,
    WaitingForSnapshot,
    InvalidSnapshotSize(usize),
    InvalidMenuSlot(i16),
    InvalidStack,
    InvalidRevision(i32),
    StaleRevision { current: i32, received: i32 },
    Wire(InventoryError),
    Click(ContainerClickError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    revision: i32,
    slots: [Option<ItemStack>; PLAYER_MENU_SLOTS],
    carried: Option<ItemStack>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct InventorySwap {
    player_menu_active: bool,
    snapshot: Option<Snapshot>,
    pending_revision: Option<i32>,
}

impl InventorySwap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Call only when menu 0 is the effective active window; other windows and
    /// a changed connection must not inherit cached menu state.
    pub fn set_player_menu_active(&mut self, active: bool) {
        if active != self.player_menu_active {
            self.invalidate();
            self.player_menu_active = active;
        }
    }

    /// Discard state after an uncertain send, missed/unsupported update, or
    /// session reset. Menu activation remains a separate lifecycle decision.
    pub fn invalidate(&mut self) {
        self.snapshot = None;
        self.pending_revision = None;
    }

    pub fn revision(&self) -> Option<i32> {
        self.snapshot.as_ref().map(|state| state.revision)
    }

    pub fn stack(&self, slot: PlayerMenuSlot) -> Option<Option<ItemStack>> {
        self.snapshot
            .as_ref()
            .map(|state| state.slots[slot.wire_id() as usize])
    }

    pub fn waiting_for_snapshot(&self) -> bool {
        self.pending_revision.is_some()
    }

    /// Prefer this entry point when independent of another decoder. An
    /// unreadable inventory update can make the previous snapshot unsafe to use.
    pub fn apply_wire(&mut self, id: i32, fields: &[u8]) -> Result<bool, InventorySwapError> {
        match inventory_wire::decode_clientbound(id, fields) {
            Ok(packet) => self.apply_packet(&packet),
            Err(error) => {
                if !matches!(error, InventoryError::UnsupportedPacket(_)) {
                    self.invalidate();
                }
                Err(InventorySwapError::Wire(error))
            }
        }
    }

    /// Returns true only when a relevant authoritative update was applied.
    /// A caller using a separate wire decoder must call invalidate on a failed
    /// decode of a relevant packet instead of silently retaining old state.
    pub fn apply_packet(&mut self, packet: &InventoryPacket) -> Result<bool, InventorySwapError> {
        if !self.player_menu_active {
            return Ok(false);
        }
        let result = self.apply(packet);
        if matches!(
            result,
            Err(InventorySwapError::InvalidSnapshotSize(_)
                | InventorySwapError::InvalidMenuSlot(_)
                | InventorySwapError::InvalidStack
                | InventorySwapError::InvalidRevision(_))
        ) {
            self.invalidate();
        }
        result
    }

    fn apply(&mut self, packet: &InventoryPacket) -> Result<bool, InventorySwapError> {
        match packet {
            InventoryPacket::Content {
                container_id: PLAYER_CONTAINER,
                state_id,
                slots,
                carried,
            } => {
                validate_revision(self.revision(), *state_id)?;
                let slots: [Option<ItemStack>; PLAYER_MENU_SLOTS] = slots
                    .as_slice()
                    .try_into()
                    .map_err(|_| InventorySwapError::InvalidSnapshotSize(slots.len()))?;
                for stack in slots.iter().copied().chain([*carried]) {
                    validate_stack(stack)?;
                }
                self.snapshot = Some(Snapshot {
                    revision: *state_id,
                    slots,
                    carried: *carried,
                });

                if self.pending_revision.is_some_and(|sent| {
                    let delta = (*state_id - sent) & MAX_CONTAINER_REVISION;
                    delta > 0 && delta < HALF_REVISION_RANGE
                }) {
                    self.pending_revision = None;
                }
                Ok(true)
            }
            InventoryPacket::Slot {
                container_id: PLAYER_CONTAINER,
                state_id,
                slot,
                stack,
            } => {
                let Some(state) = self.snapshot.as_mut() else {
                    return Ok(false);
                };
                validate_revision(Some(state.revision), *state_id)?;
                let index = usize::try_from(*slot)
                    .ok()
                    .filter(|&index| index < PLAYER_MENU_SLOTS)
                    .ok_or(InventorySwapError::InvalidMenuSlot(*slot))?;
                validate_stack(*stack)?;
                state.slots[index] = *stack;
                state.revision = *state_id;
                Ok(true)
            }
            InventoryPacket::Cursor(carried) => {
                let Some(state) = self.snapshot.as_mut() else {
                    return Ok(false);
                };
                validate_stack(*carried)?;
                state.carried = *carried;
                Ok(true)
            }
            InventoryPacket::PlayerInventory { slot, stack } => {
                let Some(state) = self.snapshot.as_mut() else {
                    return Ok(false);
                };
                // The dedicated packet indexes PlayerInventory, not its menu:
                // storage keeps 9..35, hotbar's 0..8 becomes menu 36..44.
                let index = match *slot {
                    0..=8 => (*slot + 36) as usize,
                    9..=35 => *slot as usize,
                    _ => return Ok(false),
                };
                validate_stack(*stack)?;
                state.slots[index] = *stack;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Prepare once using the current wire revision, cursor, and both stacks.
    /// Does not send, mutate slots, or itself establish server acceptance.
    pub fn prepare_swap(
        &mut self,
        source: PlayerMenuSlot,
        button: HotbarButton,
    ) -> Result<(i32, Vec<u8>), InventorySwapError> {
        let state = self.actionable_snapshot()?;
        let packet = Self::swap_packet(state, source, button)?;
        self.pending_revision = Some(state.revision);
        Ok(packet)
    }

    /// Check the same gate and exact slot/cursor encoding without consuming
    /// the send allowance, so browser controls can start disabled.
    pub fn check_swap(
        &self,
        source: PlayerMenuSlot,
        button: HotbarButton,
    ) -> Result<(), InventorySwapError> {
        Self::swap_packet(self.actionable_snapshot()?, source, button).map(|_| ())
    }

    fn actionable_snapshot(&self) -> Result<&Snapshot, InventorySwapError> {
        if !self.player_menu_active {
            return Err(InventorySwapError::InactiveMenu);
        }
        if self.waiting_for_snapshot() {
            return Err(InventorySwapError::WaitingForSnapshot);
        }
        self.snapshot
            .as_ref()
            .ok_or(InventorySwapError::MissingSnapshot)
    }

    fn swap_packet(
        state: &Snapshot,
        source: PlayerMenuSlot,
        button: HotbarButton,
    ) -> Result<(i32, Vec<u8>), InventorySwapError> {
        container_click::encode_hotbar_swap(
            state.revision,
            source,
            button,
            state.slots[source.wire_id() as usize],
            state.slots[button.menu_slot() as usize],
            state.carried,
        )
        .map_err(InventorySwapError::Click)
    }
}

fn validate_revision(current: Option<i32>, received: i32) -> Result<(), InventorySwapError> {
    if !(0..=MAX_CONTAINER_REVISION).contains(&received) {
        return Err(InventorySwapError::InvalidRevision(received));
    }
    if let Some(current) = current {
        if ((received - current) & MAX_CONTAINER_REVISION) >= HALF_REVISION_RANGE {
            return Err(InventorySwapError::StaleRevision { current, received });
        }
    }
    Ok(())
}

fn validate_stack(stack: Option<ItemStack>) -> Result<(), InventorySwapError> {
    if stack.is_some_and(|stack| {
        !(1..=i32::MAX as u32).contains(&stack.item_id)
            || !(1..=MAX_STACK_COUNT).contains(&stack.count)
    }) {
        return Err(InventorySwapError::InvalidStack);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Option<ItemStack> = Some(ItemStack {
        item_id: 300,
        count: 64,
    });
    const TWO: Option<ItemStack> = Some(ItemStack {
        item_id: 3,
        count: 2,
    });

    fn storage() -> PlayerMenuSlot {
        PlayerMenuSlot::try_from(9).unwrap()
    }

    fn initial(revision: i32) -> InventoryPacket {
        let mut slots = vec![None; 46];
        slots[9] = ONE;
        InventoryPacket::Content {
            container_id: 0,
            state_id: revision,
            slots,
            carried: None,
        }
    }

    fn active() -> InventorySwap {
        let mut state = InventorySwap::new();
        state.set_player_menu_active(true);
        state
    }

    #[test]
    fn requires_active_window_and_full_wire_snapshot_before_literal_swap() {
        let mut state = InventorySwap::new();
        assert_eq!(state.apply_packet(&initial(300)), Ok(false));
        assert_eq!(
            state.prepare_swap(storage(), HotbarButton::Nine),
            Err(InventorySwapError::InactiveMenu)
        );
        state.set_player_menu_active(true);
        assert_eq!(
            state.prepare_swap(storage(), HotbarButton::Nine),
            Err(InventorySwapError::MissingSnapshot)
        );
        let mut contents = vec![0, 0xac, 2, 46];
        contents.extend([0; 9]);
        contents.extend([64, 0xac, 2, 0, 0]);
        contents.extend([0; 37]);
        assert_eq!(state.apply_wire(0x12, &contents), Ok(true));
        assert_eq!(
            state.prepare_swap(storage(), HotbarButton::Nine),
            Ok((
                0x12,
                vec![0, 0xac, 2, 0, 9, 8, 2, 2, 0, 9, 0, 0, 44, 1, 0xac, 2, 64, 0, 0, 0]
            ))
        );
        assert_eq!(state.stack(storage()), Some(ONE));
        assert_eq!(
            state.stack(PlayerMenuSlot::Hotbar(HotbarButton::Nine)),
            Some(None)
        );
        assert_eq!(
            state.prepare_swap(storage(), HotbarButton::Nine),
            Err(InventorySwapError::WaitingForSnapshot)
        );
    }

    #[test]
    fn authoritative_cursor_and_dedicated_hotbar_mapping_are_used() {
        let mut state = active();
        assert_eq!(state.apply_packet(&initial(7)), Ok(true));
        assert_eq!(state.apply_wire(0x6c, &[8, 2, 3, 0, 0]), Ok(true));
        assert_eq!(state.apply_wire(0x60, &[2, 3, 0, 0]), Ok(true));
        assert_eq!(
            state.stack(PlayerMenuSlot::Hotbar(HotbarButton::Nine)),
            Some(TWO)
        );
        assert_eq!(
            state.prepare_swap(storage(), HotbarButton::Nine),
            Ok((
                0x12,
                vec![
                    0, 7, 0, 9, 8, 2, 2, 0, 9, 1, 3, 2, 0, 0, 0, 44, 1, 0xac, 2, 64, 0, 0, 1, 3, 2,
                    0, 0,
                ]
            ))
        );
    }

    #[test]
    fn only_a_new_complete_snapshot_releases_pending_and_handles_wrap() {
        let mut state = active();
        state.apply_packet(&initial(32767)).unwrap();
        state.prepare_swap(storage(), HotbarButton::Nine).unwrap();
        assert_eq!(state.apply_packet(&initial(32767)), Ok(true));
        assert!(state.waiting_for_snapshot());
        assert_eq!(
            state.apply_packet(&InventoryPacket::Slot {
                container_id: 0,
                state_id: 0,
                slot: 9,
                stack: None
            }),
            Ok(true)
        );
        assert_eq!(state.stack(storage()), Some(None));
        assert!(state.waiting_for_snapshot());
        assert_eq!(
            state.apply_packet(&initial(32766)),
            Err(InventorySwapError::StaleRevision {
                current: 0,
                received: 32766
            })
        );
        assert_eq!(state.apply_packet(&initial(0)), Ok(true));
        assert!(!state.waiting_for_snapshot());
        assert_eq!(state.stack(storage()), Some(ONE));
    }

    #[test]
    fn bad_or_unhandled_relevant_updates_and_menu_changes_fail_closed() {
        let mut state = active();
        assert_eq!(state.apply_packet(&initial(1)), Ok(true));
        let foreign = InventoryPacket::Slot {
            container_id: 2,
            state_id: 5,
            slot: 9,
            stack: Some(ItemStack {
                item_id: 4,
                count: 1,
            }),
        };
        assert_eq!(state.apply_packet(&foreign), Ok(false));
        assert_eq!(state.revision(), Some(1));
        assert_eq!(
            state.apply_wire(0x60, &[1, 3, 1, 0]),
            Err(InventorySwapError::Wire(
                InventoryError::UnsupportedComponents
            ))
        );
        assert_eq!(
            state.prepare_swap(storage(), HotbarButton::Nine),
            Err(InventorySwapError::MissingSnapshot)
        );

        state.apply_packet(&initial(1)).unwrap();
        state.set_player_menu_active(false);
        state.set_player_menu_active(true);
        assert_eq!(
            state.prepare_swap(storage(), HotbarButton::Nine),
            Err(InventorySwapError::MissingSnapshot)
        );
        assert_eq!(
            state.apply_packet(&InventoryPacket::Content {
                container_id: 0,
                state_id: 2,
                slots: vec![None; 45],
                carried: None
            }),
            Err(InventorySwapError::InvalidSnapshotSize(45))
        );
        assert_eq!(state.revision(), None);
    }
}
