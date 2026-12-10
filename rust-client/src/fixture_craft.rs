//! Single verified loopback crafting-table recipe fill and result pickup.
//! Slot zero availability is not pickup, and a confirmed pickup only proves
//! server-authoritative cursor contents, not delivery to storage.
//! RecipeDisplayId is session-local; 7 is a synthetic peer agreement only.

use crate::{
    client_inventory::MAX_CONTAINER_REVISION,
    container_click::{self, ContainerClickError},
    craft_storage::CraftStoragePlan,
    crafting_wire::{self, CraftingWireError, OpenScreen, CRAFTING_TABLE_MENU_ID},
    inventory_wire::{InventoryPacket, ItemStack, MAX_STACK_COUNT},
    recipe_sync_wire::{OwnedOakAuthority, RecipeSyncError, RECIPE_BOOK_ADD_ID, RECIPE_BOOK_REMOVE_ID},
};

pub const FIXTURE_CRAFT_CONTAINER_ID: i32 = 2;
/// Mojang 26.2 ServerPlayer.nextContainerCounter uses (counter % 100) + 1.
pub const MAX_AIMED_CRAFT_CONTAINER_ID: i32 = 100;
pub const FIXTURE_RECIPE_DISPLAY_ID: i32 = 7;
pub const CRAFTING_TABLE_SLOTS: usize = 46;
// Pinned Java 26.2 item registry (mc26-data v0.262.2).
pub const OAK_LOG_ID: u32 = 161;
pub const OAK_PLANKS_ID: u32 = 63;
const HALF_REVISION_RANGE: i32 = (MAX_CONTAINER_REVISION + 1) / 2;
const RESULT: usize = 0;
const GRID: std::ops::Range<usize> = 1..10;
const STORAGE: std::ops::Range<usize> = 10..CRAFTING_TABLE_SLOTS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FixtureCraftAuthorization {
    /// Only a named local test peer with the agreed container/display IDs.
    LoopbackOakPlanks,
    /// Separately consented one-shot pickup after the same bounded fill.
    LoopbackOakPlanksWithPickup,
    /// Require a preceding armed table interaction; bind the server-assigned ID once.
    AimedLoopbackOakPlanksWithPickup,
    /// Explicit permission for one more primary click into empty storage.
    AimedLoopbackOakPlanksWithStorage,
    AimedLoopbackOakPlanksWithStorageAndClose,
    /// Separate mode. Requires a current server-advertised recipe display.
    AimedLoopbackOakPlanksWithAdvertisedRecipe,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FixtureCraftStatus {
    #[default]
    Disarmed,
    WaitingForMenu,
    WaitingForSnapshot,
    Ready,
    FillPending,
    OutputAvailable,
    PickupPending,
    PickupConfirmed,
    StoragePending,
    StorageConfirmed,
    NotConfirmed,
    Closed,
    Disconnected,
}

/// Categorical proof of the aimed fixture's authoritative menu lifecycle.
/// Holds no menu slot, cursor, or container data.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum FixtureCraftCloseProof {
    #[default]
    None,
    OwnerClosed,
    OwnerClosedAfterConfirmedPickup,
}

#[derive(Debug, Eq, PartialEq)]
pub enum FixtureCraftError {
    AlreadyArmed,
    UnexpectedScreen,
    ForeignContainer(i32),
    InvalidSnapshotSize(usize),
    InvalidStack,
    InvalidSlot(i16),
    InvalidRevision(i32),
    StaleRevision { current: i32, received: i32 },
    NotReady,
    AlreadyRequested,
    PickupAlreadyRequested,
    StorageAlreadyRequested,
    CloseAlreadyRequested,
    Click(ContainerClickError),
    Wire(CraftingWireError),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CraftSnapshot {
    pub container_id: i32,
    pub revision: i32,
    pub slots: [Option<ItemStack>; CRAFTING_TABLE_SLOTS],
    pub carried: Option<ItemStack>,
}

#[derive(Clone, Copy)]
struct Request {
    recipe_display_id: i32,
    revision: i32,
    stored_logs: u32,
}

struct PickupRequest {
    before: CraftSnapshot,
    input_slot: u8,
    output: ItemStack,
}

#[derive(Default)]
pub struct FixtureCraft {
    status: FixtureCraftStatus,
    pickup_enabled: bool,
    aimed_menu: bool,
    bound_container_id: Option<i32>,
    close_proof: FixtureCraftCloseProof,
    latest_revision: Option<i32>,
    snapshot: Option<CraftSnapshot>,
    submitted: Option<Request>,
    pickup: Option<PickupRequest>,
    storage_allowed: bool,
    storage: Option<CraftStoragePlan>,
    close_allowed: bool,
    close_sent: bool,
    advertised_recipe: Option<OwnedOakAuthority>,
}

impl FixtureCraft {
    pub fn status(&self) -> FixtureCraftStatus {
        self.status
    }

    /// A matching server Close in the aimed fixture records only its
    /// category; neither late packets nor a second close can upgrade it.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn close_proof(&self) -> FixtureCraftCloseProof {
        self.close_proof
    }

    /// Only a full snapshot is exposed; partial updates can withdraw it.
    pub fn snapshot(&self) -> Option<&CraftSnapshot> {
        self.snapshot.as_ref()
    }

    /// Result currently visible in the verified full menu snapshot, not picked up.
    pub fn output(&self) -> Option<ItemStack> {
        if self.status == FixtureCraftStatus::OutputAvailable {
            self.snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.slots[RESULT])
        } else {
            None
        }
    }

    /// Cursor stack visible in a full snapshot that confirms the fixture pickup.
    pub fn pickup_cursor(&self) -> Option<ItemStack> {
        if self.status == FixtureCraftStatus::PickupConfirmed {
            self.snapshot.as_ref().and_then(|snapshot| snapshot.carried)
        } else {
            None
        }
    }

    pub fn arm(
        &mut self,
        authorization: FixtureCraftAuthorization,
    ) -> Result<(), FixtureCraftError> {
        if self.status != FixtureCraftStatus::Disarmed {
            return Err(FixtureCraftError::AlreadyArmed);
        }
        self.pickup_enabled = authorization != FixtureCraftAuthorization::LoopbackOakPlanks;
        let advertised = authorization == FixtureCraftAuthorization::AimedLoopbackOakPlanksWithAdvertisedRecipe;
        self.advertised_recipe = advertised.then(OwnedOakAuthority::default);
        self.close_allowed = advertised
            || authorization == FixtureCraftAuthorization::AimedLoopbackOakPlanksWithStorageAndClose;
        self.storage_allowed = self.close_allowed
            || authorization == FixtureCraftAuthorization::AimedLoopbackOakPlanksWithStorage;
        self.aimed_menu = self.storage_allowed
            || authorization == FixtureCraftAuthorization::AimedLoopbackOakPlanksWithPickup;
        self.status = FixtureCraftStatus::WaitingForMenu;
        Ok(())
    }

    /// Raw Java startup may preserve the legacy fill-only test arm but never
    /// its Direct-only picking capability.
    pub(crate) fn disable_pickup(&mut self) {
        self.pickup_enabled = false;
        self.storage_allowed = false;
        self.close_allowed = false;
    }

    /// A menu is authoritative only after the accepted Open Screen in its
    /// chosen fixture mode; terminal contexts never keep a reusable binding.
    pub fn bound_container_id(&self) -> Option<i32> {
        self.bound_container_id
    }

    /// Legacy mode accepts only the prearranged container ID. Calling this
    /// on an aimed fixture does not stand in for a pending world interaction.
    pub fn observe_open(&mut self, open: &OpenScreen<'_>) -> Result<bool, FixtureCraftError> {
        self.bind_open(open, false)
    }

    /// Only the reducer's pending, trusted table-use path can call this.
    pub(crate) fn observe_aimed_open(
        &mut self,
        open: &OpenScreen<'_>,
    ) -> Result<bool, FixtureCraftError> {
        self.bind_open(open, true)
    }

    fn bind_open(&mut self, open: &OpenScreen<'_>, aimed: bool) -> Result<bool, FixtureCraftError> {
        use FixtureCraftStatus as Status;
        if matches!(
            self.status,
            Status::Disarmed | Status::Closed | Status::Disconnected | Status::NotConfirmed
        ) {
            return Ok(false);
        }
        let expected_id = if self.aimed_menu {
            (1..=MAX_AIMED_CRAFT_CONTAINER_ID).contains(&open.container_id)
        } else {
            open.container_id == FIXTURE_CRAFT_CONTAINER_ID
        };
        if self.status != Status::WaitingForMenu
            || self.aimed_menu != aimed
            || !expected_id
            || open.menu_id != CRAFTING_TABLE_MENU_ID
        {
            self.invalidate();
            return Err(FixtureCraftError::UnexpectedScreen);
        }
        self.bound_container_id = Some(open.container_id);
        self.status = Status::WaitingForSnapshot;
        Ok(true)
    }

    /// Observe decoded InventoryPacket data in wire order. Any relevant
    /// decode failure must instead be handed to invalidate by the caller.
    pub fn observe_inventory(
        &mut self,
        packet: &InventoryPacket,
    ) -> Result<bool, FixtureCraftError> {
        use FixtureCraftStatus as Status;
        if !matches!(
            self.status,
            Status::WaitingForSnapshot
                | Status::Ready
                | Status::FillPending
                | Status::OutputAvailable
                | Status::PickupPending
                | Status::PickupConfirmed
                | Status::StoragePending
                | Status::StorageConfirmed
        ) {
            return Ok(false);
        }
        let result = self.observe(packet);
        if matches!(
            result,
            Err(FixtureCraftError::ForeignContainer(_)
                | FixtureCraftError::InvalidSnapshotSize(_)
                | FixtureCraftError::InvalidStack
                | FixtureCraftError::InvalidSlot(_)
                | FixtureCraftError::InvalidRevision(_))
        ) {
            self.invalidate();
        }
        result
    }

    fn observe(&mut self, packet: &InventoryPacket) -> Result<bool, FixtureCraftError> {
        match packet {
            InventoryPacket::Content {
                container_id,
                state_id,
                slots,
                carried,
            } if Some(*container_id) == self.bound_container_id =>
                self.observe_contents(*container_id, *state_id, slots, *carried),
            InventoryPacket::Slot {
                container_id,
                state_id,
                slot,
                stack,
            } if Some(*container_id) == self.bound_container_id => {
                checked_revision(self.latest_revision, *state_id)?;
                if !usize::try_from(*slot).is_ok_and(|index| index < CRAFTING_TABLE_SLOTS) {
                    return Err(FixtureCraftError::InvalidSlot(*slot));
                }
                checked_stack(*stack)?;
                self.latest_revision = Some(*state_id);
                self.withdraw_snapshot();
                Ok(true)
            }
            InventoryPacket::Content { container_id, .. }
            | InventoryPacket::Slot { container_id, .. }
                if *container_id > 0 =>
            {
                Err(FixtureCraftError::ForeignContainer(*container_id))
            }
            InventoryPacket::Content { .. }
            | InventoryPacket::Slot { .. }
            | InventoryPacket::Cursor(_)
            | InventoryPacket::PlayerInventory { .. } => {
                // They might change the cursor or ingredient storage, but
                // can't confer authority to issue/confirm a crafting request.
                self.withdraw_snapshot();
                Ok(true)
            }
            InventoryPacket::HeldSlot(_) => Ok(false),
        }
    }

    fn observe_contents(
        &mut self,
        container_id: i32,
        revision: i32,
        slots: &[Option<ItemStack>],
        carried: Option<ItemStack>,
    ) -> Result<bool, FixtureCraftError> {
        use FixtureCraftStatus as Status;
        checked_revision(self.latest_revision, revision)?;
        let slots: [Option<ItemStack>; CRAFTING_TABLE_SLOTS] = slots
            .try_into()
            .map_err(|_| FixtureCraftError::InvalidSnapshotSize(slots.len()))?;
        for stack in slots.iter().copied().chain([carried]) {
            checked_stack(stack)?;
        }
        if let Some(storage) = &self.storage {
            let (_, original_revision, _, _) = storage.click_fields();
            if revision == original_revision {
                return Ok(false);
            }
            checked_revision(Some(original_revision), revision)?;
            let snapshot = CraftSnapshot { container_id, revision, slots, carried };
            self.latest_revision = Some(revision);
            self.status = if storage.confirms(&snapshot) {
                Status::StorageConfirmed
            } else {
                Status::NotConfirmed
            };
            self.store_snapshot(snapshot);
            return Ok(true);
        }
        if let Some(pickup) = &self.pickup {
            if revision == pickup.before.revision {
                return Ok(false);
            }
            checked_revision(Some(pickup.before.revision), revision)?;
            let snapshot = CraftSnapshot {
                container_id,
                revision,
                slots,
                carried,
            };
            self.latest_revision = Some(revision);
            self.status = if pickup_verified(&snapshot, pickup) {
                Status::PickupConfirmed
            } else {
                Status::NotConfirmed
            };
            self.store_snapshot(snapshot);
            return Ok(true);
        }
        if self
            .submitted
            .is_some_and(|request| revision == request.revision)
        {
            // A same-revision echo is not evidence of a submitted fill.
            return Ok(false);
        }
        if let Some(request) = self.submitted {
            // A long chain of partial updates cannot turn a wrapped or
            // ambiguous revision into evidence for this one-shot request.
            checked_revision(Some(request.revision), revision)?;
        }

        let snapshot = CraftSnapshot {
            container_id,
            revision,
            slots,
            carried,
        };
        self.latest_revision = Some(revision);
        self.status = match self.submitted {
            Some(request) if output_verified(&snapshot, request) => Status::OutputAvailable,
            Some(_) => Status::NotConfirmed,
            None if can_fill(&snapshot) => Status::Ready,
            None => Status::WaitingForSnapshot,
        };
        self.store_snapshot(snapshot);
        Ok(true)
    }

    fn store_snapshot(&mut self, snapshot: CraftSnapshot) {
        if self.aimed_menu && self.status == FixtureCraftStatus::NotConfirmed {
            self.invalidate();
        } else {
            self.snapshot = Some(snapshot);
        }
    }

    fn withdraw_snapshot(&mut self) {
        self.snapshot = None;
        self.status = if self.storage.is_some() {
            FixtureCraftStatus::StoragePending
        } else if self.pickup.is_some() {
            FixtureCraftStatus::PickupPending
        } else if self.submitted.is_some() {
            FixtureCraftStatus::FillPending
        } else {
            FixtureCraftStatus::WaitingForSnapshot
        };
    }

    /// Before a fill, the choice follows the current discovery. After fill,
    /// pickup refers to the single submitted request, even if the book changed.
    pub(crate) fn choice_display_id(&self) -> Option<i32> {
        if let Some(submitted) = self.submitted {
            return Some(submitted.recipe_display_id);
        }
        match self.advertised_recipe {
            Some(authority) => authority.active(),
            None => Some(FIXTURE_RECIPE_DISPLAY_ID),
        }
    }

    /// Consume already ordered Play notices. The future session adapter must
    /// apply this on bundle commit, never on a half-open bundle.
    pub(crate) fn observe_fixture_recipe_book(
        &mut self,
        id: i32,
        body: &[u8],
    ) -> Result<bool, RecipeSyncError> {
        use FixtureCraftStatus::*;
        if matches!(self.status, Disarmed | Closed | Disconnected | NotConfirmed) {
            return Ok(false);
        }
        let Some(authority) = &mut self.advertised_recipe else {
            return Ok(false);
        };
        match id {
            RECIPE_BOOK_ADD_ID => authority.apply_add(body)?,
            RECIPE_BOOK_REMOVE_ID => authority.apply_remove(body)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// One `useMaxItems=false` request including no pickup. No model writes
    /// change slots; even a send failure spends this authorization.
    pub fn prepare_fill(&mut self) -> Result<(i32, Vec<u8>), FixtureCraftError> {
        if self.submitted.is_some() {
            return Err(FixtureCraftError::AlreadyRequested);
        }
        if self.status != FixtureCraftStatus::Ready {
            return Err(FixtureCraftError::NotReady);
        }
        let snapshot = self.snapshot.as_ref().ok_or(FixtureCraftError::NotReady)?;
        let container_id = self.bound_container_id.ok_or(FixtureCraftError::NotReady)?;
        if snapshot.container_id != container_id {
            return Err(FixtureCraftError::NotReady);
        }
        let recipe_display_id = self.choice_display_id().ok_or(FixtureCraftError::NotReady)?;
        let packet = crafting_wire::encode_place_recipe_once(container_id, recipe_display_id)
            .map_err(FixtureCraftError::Wire)?;
        self.submitted = Some(Request {
            recipe_display_id,
            revision: snapshot.revision,
            stored_logs: stored_logs(snapshot),
        });
        self.status = FixtureCraftStatus::FillPending;
        Ok(packet)
    }

    /// Check without spending the one-shot pickup or predicting any state.
    pub fn check_pickup(&self) -> Result<(), FixtureCraftError> {
        self.pickup_preflight().map(|_| ())
    }

    fn pickup_preflight(&self) -> Result<(&CraftSnapshot, u8, ItemStack), FixtureCraftError> {
        if self.pickup.is_some() {
            return Err(FixtureCraftError::PickupAlreadyRequested);
        }
        if !self.pickup_enabled || self.status != FixtureCraftStatus::OutputAvailable {
            return Err(FixtureCraftError::NotReady);
        }
        let before = self.snapshot.as_ref().ok_or(FixtureCraftError::NotReady)?;
        let fill = self.submitted.ok_or(FixtureCraftError::NotReady)?;
        if Some(before.container_id) != self.bound_container_id
            || self.latest_revision != Some(before.revision)
            || !output_verified(before, fill)
        {
            return Err(FixtureCraftError::NotReady);
        }
        let input_slot = GRID
            .clone()
            .find(|&slot| before.slots[slot].is_some())
            .ok_or(FixtureCraftError::NotReady)? as u8;
        let output = before.slots[RESULT].ok_or(FixtureCraftError::NotReady)?;
        Ok((before, input_slot, output))
    }

    /// Prepare exactly one primary click of result slot zero. Predictions are
    /// wire fields only: never overwrite slots or cursor locally. The caller
    /// should invalidate if it cannot send, and must not retry automatically.
    ///
    /// Vanilla can send only corrective slot/cursor deltas or no update when
    /// predictions match. Neither confirms this fixture pickup. Do not force
    /// a full resync with a stale revision or deliberately inaccurate hashes.
    pub fn prepare_pickup(&mut self) -> Result<(i32, Vec<u8>), FixtureCraftError> {
        let (before, input_slot, output) = self.pickup_preflight()?;
        let packet = container_click::encode_single_input_result_pickup(
            before.container_id,
            before.revision,
            input_slot,
            output,
        )
        .map_err(FixtureCraftError::Click)?;
        self.pickup = Some(PickupRequest {
            before: before.clone(),
            input_slot,
            output,
        });
        self.status = FixtureCraftStatus::PickupPending;
        Ok(packet)
    }

    /// Check the current complete menu without reserving a click.
    pub(crate) fn storage_preflight(&self, slot: usize) -> Option<CraftStoragePlan> {
        if !self.storage_allowed || self.storage.is_some() {
            return None;
        }
        let plan = CraftStoragePlan::from_confirmed_pickup(self, slot)?;
        let (container, revision, _, _) = plan.click_fields();
        (self.bound_container_id == Some(container) && self.latest_revision == Some(revision)).then_some(plan)
    }

    /// Consume the one scoped storage authorization before handing out bytes.
    /// Only the next complete exact readback can update the visible inventory.
    pub(crate) fn prepare_storage(&mut self, slot: usize) -> Result<(i32, Vec<u8>), FixtureCraftError> {
        if self.storage.is_some() {
            return Err(FixtureCraftError::StorageAlreadyRequested);
        }
        let plan = self.storage_preflight(slot).ok_or(FixtureCraftError::NotReady)?;
        let request = container_click::encode_craft_storage(&plan);
        self.storage = Some(plan);
        self.status = FixtureCraftStatus::StoragePending;
        Ok(request)
    }

    /// A current full storage proof can admit one explicit close request.
    /// Sending it never closes the local panel or proves server teardown.
    pub(crate) fn storage_close_preflight(&self) -> Option<i32> {
        if !self.close_allowed || self.close_sent || self.status != FixtureCraftStatus::StorageConfirmed {
            return None;
        }
        let snap = self.snapshot.as_ref()?;
        let plan = self.storage.as_ref()?;
        (self.bound_container_id == Some(snap.container_id) && self.latest_revision == Some(snap.revision)
            && plan.confirms(snap)).then_some(snap.container_id)
    }

    pub(crate) fn storage_close_requested(&self) -> bool { self.close_sent }

    pub(crate) fn prepare_storage_close(&mut self) -> Result<(i32, Vec<u8>), FixtureCraftError> {
        if self.close_sent { return Err(FixtureCraftError::CloseAlreadyRequested); }
        let id = self.storage_close_preflight().ok_or(FixtureCraftError::NotReady)?;
        let wire = crafting_wire::encode_close_owned_craft_menu(id).map_err(FixtureCraftError::Wire)?;
        self.close_sent = true;
        Ok(wire)
    }

    /// A ghost display is not output or storage authority.
    pub fn observe_ghost(&mut self, container_id: i32) {
        if self.bound_container_id.is_some()
            && ((self.aimed_menu && self.bound_container_id != Some(container_id))
                || (self.bound_container_id == Some(container_id)
                    && matches!(self.status, FixtureCraftStatus::FillPending | FixtureCraftStatus::PickupPending | FixtureCraftStatus::StoragePending)))
        {
            self.invalidate();
        }
    }

    pub fn observe_close(&mut self, container_id: i32) {
        match self.bound_container_id {
            Some(bound) if bound == container_id => {
                if self.aimed_menu {
                    // A stock player-menu update can precede the exact server close. A
                    // previously earned, same-owner request says nothing about new stacks.
                    self.close_proof = if self.pickup_cursor().is_some() || self.status == FixtureCraftStatus::StorageConfirmed || self.close_sent {
                        FixtureCraftCloseProof::OwnerClosedAfterConfirmedPickup
                    } else {
                        FixtureCraftCloseProof::OwnerClosed
                    };
                    self.discard_aimed_history();
                }
                self.snapshot = None;
                self.bound_container_id = None;
                self.status = FixtureCraftStatus::Closed;
            }
            Some(_) if self.aimed_menu => self.invalidate(),
            None if !self.aimed_menu
                && container_id == FIXTURE_CRAFT_CONTAINER_ID
                && !matches!(self.status, FixtureCraftStatus::Disarmed | FixtureCraftStatus::Disconnected) =>
            {
                // Preserve the legacy fixed-ID close even before Open Screen.
                self.snapshot = None;
                self.status = FixtureCraftStatus::Closed;
            }
            _ => {}
        }
    }

    fn discard_aimed_history(&mut self) {
        if let Some(authority) = &mut self.advertised_recipe {
            *authority = OwnedOakAuthority::default();
        }
        if self.aimed_menu {
            self.latest_revision = None;
            self.submitted = None;
            self.pickup = None;
            self.storage = None;
        }
    }

    pub fn disconnect(&mut self) {
        self.close_proof = FixtureCraftCloseProof::None;
        self.discard_aimed_history();
        self.snapshot = None;
        self.bound_container_id = None;
        self.status = FixtureCraftStatus::Disconnected;
    }

    pub fn invalidate(&mut self) {
        if !matches!(
            self.status,
            FixtureCraftStatus::Disarmed
                | FixtureCraftStatus::Closed
                | FixtureCraftStatus::Disconnected
        ) {
            self.snapshot = None;
            self.bound_container_id = None;
            self.discard_aimed_history();
            self.status = FixtureCraftStatus::NotConfirmed;
        }
    }
}

fn checked_revision(current: Option<i32>, received: i32) -> Result<(), FixtureCraftError> {
    if !(0..=MAX_CONTAINER_REVISION).contains(&received) {
        return Err(FixtureCraftError::InvalidRevision(received));
    }
    if let Some(current) = current {
        if ((received - current) & MAX_CONTAINER_REVISION) >= HALF_REVISION_RANGE {
            return Err(FixtureCraftError::StaleRevision { current, received });
        }
    }
    Ok(())
}

fn checked_stack(stack: Option<ItemStack>) -> Result<(), FixtureCraftError> {
    if stack.is_some_and(|stack| {
        !(1..=i32::MAX as u32).contains(&stack.item_id)
            || !(1..=MAX_STACK_COUNT).contains(&stack.count)
    }) {
        return Err(FixtureCraftError::InvalidStack);
    }
    Ok(())
}

fn stored_logs(snapshot: &CraftSnapshot) -> u32 {
    snapshot.slots[STORAGE]
        .iter()
        .flatten()
        .filter(|stack| stack.item_id == OAK_LOG_ID)
        .map(|stack| stack.count)
        .sum()
}

fn can_fill(snapshot: &CraftSnapshot) -> bool {
    snapshot.carried.is_none()
        && snapshot.slots[RESULT].is_none()
        && snapshot.slots[GRID].iter().all(Option::is_none)
        && stored_logs(snapshot) > 0
}

fn output_verified(snapshot: &CraftSnapshot, request: Request) -> bool {
    snapshot.carried.is_none()
        && snapshot.slots[RESULT]
            == Some(ItemStack {
                item_id: OAK_PLANKS_ID,
                count: 4,
            })
        && snapshot.slots[GRID]
            .iter()
            .flatten()
            .copied()
            .eq([ItemStack {
                item_id: OAK_LOG_ID,
                count: 1,
            }])
        && stored_logs(snapshot) + 1 == request.stored_logs
}

fn pickup_verified(snapshot: &CraftSnapshot, pickup: &PickupRequest) -> bool {
    snapshot.container_id == pickup.before.container_id
        && snapshot.carried == Some(pickup.output)
        && snapshot.slots.iter().enumerate().all(|(index, slot)| {
            if index == RESULT || index == usize::from(pickup.input_slot) {
                slot.is_none()
            } else {
                *slot == pickup.before.slots[index]
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{crafting_wire::decode_open_screen, inventory_wire::decode_clientbound};

    const OPEN: &[u8] = b"\x02\x0c\x08\x00\x05Craft";
    const LOG: Option<ItemStack> = Some(ItemStack {
        item_id: OAK_LOG_ID,
        count: 1,
    });
    const PLANKS: Option<ItemStack> = Some(ItemStack {
        item_id: OAK_PLANKS_ID,
        count: 4,
    });

    fn contents(revision: i32, filled: bool) -> InventoryPacket {
        let mut slots = vec![None; 46];
        slots[10] = Some(ItemStack {
            item_id: OAK_LOG_ID,
            count: if filled { 1 } else { 2 },
        });
        if filled {
            slots[0] = PLANKS;
            slots[5] = LOG;
        }
        InventoryPacket::Content {
            container_id: 2,
            state_id: revision,
            slots,
            carried: None,
        }
    }

    fn ready(revision: i32) -> FixtureCraft {
        let mut fixture = FixtureCraft::default();
        fixture
            .arm(FixtureCraftAuthorization::LoopbackOakPlanksWithPickup)
            .unwrap();
        assert_eq!(
            fixture.observe_open(&decode_open_screen(OPEN).unwrap()),
            Ok(true)
        );
        assert_eq!(
            fixture.observe_inventory(&contents(revision, false)),
            Ok(true)
        );
        assert_eq!(fixture.status(), FixtureCraftStatus::Ready);
        fixture
    }

    fn with_output() -> FixtureCraft {
        let mut fixture = ready(1);
        fixture.prepare_fill().unwrap();
        fixture.observe_inventory(&contents(2, true)).unwrap();
        assert_eq!(fixture.check_pickup(), Ok(()));
        fixture
    }

    fn pickup_contents(revision: i32) -> InventoryPacket {
        let mut snapshot = contents(revision, true);
        if let InventoryPacket::Content { slots, carried, .. } = &mut snapshot {
            slots[0] = None;
            slots[5] = None;
            *carried = PLANKS;
        }
        snapshot
    }

    #[test]
    fn silence_and_matching_partial_pickup_updates_are_not_confirmation_or_rejection() {
        for cursor_first in [false, true] {
            let mut fixture = with_output();
            let before = fixture.snapshot().unwrap().clone();
            assert_eq!(
                fixture.prepare_pickup(),
                Ok((
                    0x12,
                    vec![2, 2, 0, 0, 0, 0, 2, 0, 0, 0, 0, 5, 0, 1, 63, 4, 0, 0]
                ))
            );
            assert_eq!(fixture.snapshot(), Some(&before));
            assert_eq!(fixture.status(), FixtureCraftStatus::PickupPending);
            assert_eq!(fixture.pickup_cursor(), None);
            assert_eq!(
                fixture.prepare_pickup(),
                Err(FixtureCraftError::PickupAlreadyRequested)
            );
            assert_eq!(fixture.observe_inventory(&pickup_contents(2)), Ok(false));
            let cleared = |slot| InventoryPacket::Slot {
                container_id: 2,
                state_id: 3,
                slot,
                stack: None,
            };
            if cursor_first {
                fixture
                    .observe_inventory(&InventoryPacket::Cursor(PLANKS))
                    .unwrap();
            }
            fixture.observe_inventory(&cleared(0)).unwrap();
            fixture.observe_inventory(&cleared(5)).unwrap();
            if !cursor_first {
                fixture
                    .observe_inventory(&InventoryPacket::Cursor(PLANKS))
                    .unwrap();
            }
            assert_eq!(fixture.status(), FixtureCraftStatus::PickupPending);
            assert_eq!(fixture.pickup_cursor(), None);
            assert_eq!(fixture.snapshot(), None);
            assert_eq!(fixture.observe_inventory(&pickup_contents(3)), Ok(true));
            assert_eq!(fixture.status(), FixtureCraftStatus::PickupConfirmed);
            assert_eq!(fixture.pickup_cursor(), PLANKS);
            assert_eq!(fixture.output(), None);
        }
    }

    fn picked_for_storage(authorization: FixtureCraftAuthorization) -> FixtureCraft {
        let mut craft = FixtureCraft::default();
        craft.arm(authorization).unwrap();
        craft.observe_aimed_open(&decode_open_screen(OPEN).unwrap()).unwrap();
        craft.observe_inventory(&contents(1, false)).unwrap();
        craft.prepare_fill().unwrap();
        craft.observe_inventory(&contents(2, true)).unwrap();
        craft.prepare_pickup().unwrap();
        craft.observe_inventory(&pickup_contents(3)).unwrap();
        assert_eq!(craft.pickup_cursor(), PLANKS);
        craft
    }

    fn stored_contents(revision: i32) -> InventoryPacket {
        let mut packet = pickup_contents(revision);
        if let InventoryPacket::Content { slots, carried, .. } = &mut packet {
            slots[11] = PLANKS;
            *carried = None;
        }
        packet
    }

    #[test]
    fn storage_requires_its_distinct_arm_and_confirming_whole_snapshot() {
        let mut legacy = picked_for_storage(FixtureCraftAuthorization::AimedLoopbackOakPlanksWithPickup);
        assert_eq!(legacy.prepare_storage(11), Err(FixtureCraftError::NotReady));
        let mut craft = picked_for_storage(FixtureCraftAuthorization::AimedLoopbackOakPlanksWithStorage);
        let before = craft.snapshot().unwrap().clone();
        assert_eq!(craft.prepare_storage(10), Err(FixtureCraftError::NotReady));
        assert_eq!(craft.prepare_storage(11), Ok((0x12, vec![2,3,0,11,0,0,1,0,11,1,63,4,0,0,0])));
        assert_eq!(craft.snapshot(), Some(&before));
        assert_eq!(craft.status(), FixtureCraftStatus::StoragePending);
        assert_eq!(craft.prepare_storage(12), Err(FixtureCraftError::StorageAlreadyRequested));
        assert_eq!(craft.observe_inventory(&stored_contents(3)), Ok(false));
        craft.observe_inventory(&InventoryPacket::Cursor(None)).unwrap();
        assert_eq!(craft.snapshot(), None);
        assert_eq!(craft.status(), FixtureCraftStatus::StoragePending);
        craft.observe_inventory(&stored_contents(4)).unwrap();
        assert_eq!(craft.status(), FixtureCraftStatus::StorageConfirmed);
        assert_eq!(craft.snapshot().unwrap().slots[11], PLANKS);
        assert_eq!(craft.snapshot().unwrap().carried,None);
        craft.observe_close(2);
        assert_eq!(craft.close_proof(), FixtureCraftCloseProof::OwnerClosedAfterConfirmedPickup);
    }

    #[test]
    fn an_owned_close_requires_a_separate_arm_and_waits_for_the_server() {
        let mut existing = picked_for_storage(FixtureCraftAuthorization::AimedLoopbackOakPlanksWithStorage);
        existing.prepare_storage(11).unwrap();
        existing.observe_inventory(&stored_contents(4)).unwrap();
        assert_eq!(existing.prepare_storage_close(), Err(FixtureCraftError::NotReady));
        let mut craft = picked_for_storage(FixtureCraftAuthorization::AimedLoopbackOakPlanksWithStorageAndClose);
        assert_eq!(craft.prepare_storage_close(), Err(FixtureCraftError::NotReady));
        craft.prepare_storage(11).unwrap();
        assert_eq!(craft.prepare_storage_close(), Err(FixtureCraftError::NotReady));
        craft.observe_inventory(&stored_contents(4)).unwrap();
        let before=craft.snapshot().unwrap().clone();
        assert_eq!(craft.prepare_storage_close(), Ok((0x13, vec![2])));
        assert_eq!(craft.snapshot(), Some(&before));
        assert_eq!(craft.close_proof(), FixtureCraftCloseProof::None);
        assert_eq!(craft.prepare_storage_close(), Err(FixtureCraftError::CloseAlreadyRequested));
        craft.observe_inventory(&InventoryPacket::Cursor(None)).unwrap();
        assert_eq!(craft.snapshot(), None);
        assert_eq!(craft.close_proof(), FixtureCraftCloseProof::None);
        craft.observe_close(2);
        assert_eq!(craft.status(), FixtureCraftStatus::Closed);
        assert_eq!(craft.close_proof(), FixtureCraftCloseProof::OwnerClosedAfterConfirmedPickup);
        assert_eq!(craft.snapshot(), None);
    }

    #[test]
    fn storage_rejects_mismatched_delta_without_retry() {
        let mut craft = picked_for_storage(FixtureCraftAuthorization::AimedLoopbackOakPlanksWithStorage);
        craft.prepare_storage(11).unwrap();
        let mut bad = stored_contents(4);
        if let InventoryPacket::Content { slots, .. } = &mut bad {
            slots[10] = None;
        }
        craft.observe_inventory(&bad).unwrap();
        assert_eq!(craft.status(), FixtureCraftStatus::NotConfirmed);
        assert_eq!(craft.snapshot(), None);
        assert_eq!(craft.prepare_storage(11), Err(FixtureCraftError::NotReady));
    }

    #[test]
    fn pickup_requires_exact_new_cursor_grid_and_unchanged_player_storage() {
        for mismatch in 0..5 {
            let mut fixture = with_output();
            fixture.prepare_pickup().unwrap();
            let mut after = pickup_contents(3);
            if let InventoryPacket::Content { slots, carried, .. } = &mut after {
                match mismatch {
                    0 => *carried = None,
                    1 => {
                        *carried = Some(ItemStack {
                            item_id: OAK_LOG_ID,
                            count: 4,
                        })
                    }
                    2 => slots[5] = LOG,
                    3 => slots[0] = PLANKS,
                    4 => slots[10] = None,
                    _ => unreachable!(),
                }
            }
            assert_eq!(fixture.observe_inventory(&after), Ok(true));
            assert_eq!(fixture.status(), FixtureCraftStatus::NotConfirmed);
            assert_eq!(fixture.pickup_cursor(), None);
        }
        let mut fixture = ready(0x7ffe);
        fixture.prepare_fill().unwrap();
        fixture.observe_inventory(&contents(0x7fff, true)).unwrap();
        fixture.prepare_pickup().unwrap();
        assert_eq!(
            fixture.observe_inventory(&pickup_contents(0x7ffe)),
            Err(FixtureCraftError::StaleRevision {
                current: 0x7fff,
                received: 0x7ffe
            })
        );
        assert_eq!(fixture.status(), FixtureCraftStatus::PickupPending);
        fixture.observe_inventory(&pickup_contents(0)).unwrap();
        assert_eq!(fixture.pickup_cursor(), PLANKS);
    }

    #[test]
    fn pickup_cannot_use_stale_cursor_or_survive_window_close_or_replacement() {
        let mut fixture = with_output();
        fixture
            .observe_inventory(&InventoryPacket::Cursor(LOG))
            .unwrap();
        assert_eq!(fixture.prepare_pickup(), Err(FixtureCraftError::NotReady));
        let mut occupied = contents(3, true);
        if let InventoryPacket::Content { carried, .. } = &mut occupied {
            *carried = LOG;
        }
        fixture.observe_inventory(&occupied).unwrap();
        assert_eq!(fixture.prepare_pickup(), Err(FixtureCraftError::NotReady));

        for shutdown in 0..5 {
            let mut fixture = with_output();
            fixture.prepare_pickup().unwrap();
            match shutdown {
                0 => fixture.observe_close(2),
                1 => fixture.disconnect(),
                2 => {
                    let open = decode_open_screen(b"\x03\x0c\x08\x00\x01X").unwrap();
                    assert_eq!(
                        fixture.observe_open(&open),
                        Err(FixtureCraftError::UnexpectedScreen)
                    );
                }
                3 => {
                    let mut wrong_window = pickup_contents(3);
                    if let InventoryPacket::Content { container_id, .. } = &mut wrong_window {
                        *container_id = 3;
                    }
                    assert_eq!(
                        fixture.observe_inventory(&wrong_window),
                        Err(FixtureCraftError::ForeignContainer(3))
                    );
                }
                4 => {
                    // A caller's timeout or uncertain write terminates
                    // observation, not the history of an unproven action.
                    fixture.invalidate();
                    assert_eq!(fixture.status(), FixtureCraftStatus::NotConfirmed);
                }
                _ => unreachable!(),
            }
            assert_eq!(fixture.observe_inventory(&pickup_contents(4)), Ok(false));
            assert_eq!(fixture.pickup_cursor(), None);
            assert_eq!(
                fixture.prepare_pickup(),
                Err(FixtureCraftError::PickupAlreadyRequested)
            );
        }
    }

    #[test]
    fn aimed_bindings_use_stock_positive_ids_and_keep_legacy_fixed() {
        let new = || {
            let mut fixture = FixtureCraft::default();
            fixture.arm(FixtureCraftAuthorization::AimedLoopbackOakPlanksWithPickup).unwrap();
            fixture
        };
        let open = |id| [id, 0x0c, 8, 0, 1, b'X'];
        let rebind = |mut packet, container_id: i32| {
            if let InventoryPacket::Content { container_id: current, .. } = &mut packet {
                *current = container_id;
            } else { unreachable!(); }
            packet
        };
        for id in [1u8, 2, 100] {
            let body = open(id);
            let decoded = decode_open_screen(&body).unwrap();
            let mut fixture = new();
            assert_eq!(fixture.bound_container_id(), None);
            assert_eq!(fixture.observe_inventory(&rebind(contents(1, false), i32::from(id))), Ok(false));
            assert_eq!(fixture.prepare_fill(), Err(FixtureCraftError::NotReady));
            assert_eq!(fixture.observe_aimed_open(&decoded), Ok(true));
            assert_eq!(fixture.bound_container_id(), Some(i32::from(id)));
            fixture.observe_inventory(&rebind(contents(1, false), i32::from(id))).unwrap();
            assert_eq!(fixture.prepare_fill(), Ok((0x27, vec![id, 7, 0])));
            fixture.observe_inventory(&rebind(contents(2, true), i32::from(id))).unwrap();
            assert_eq!(fixture.snapshot().unwrap().container_id, i32::from(id));
            assert_eq!(fixture.prepare_pickup(), Ok((
                0x12, vec![id, 2, 0, 0, 0, 0, 2, 0, 0, 0, 0, 5, 0, 1, 63, 4, 0, 0]
            )));
            fixture.observe_inventory(&rebind(pickup_contents(3), i32::from(id))).unwrap();
            assert_eq!(fixture.pickup_cursor(), PLANKS);
            fixture.observe_close(i32::from(id));
            assert_eq!(fixture.bound_container_id(), None);
            assert_eq!(fixture.status(), FixtureCraftStatus::Closed);
            assert_eq!(fixture.observe_aimed_open(&decoded), Ok(false));
        }

        let invalid = open(101);
        assert_eq!(new().observe_aimed_open(&decode_open_screen(&invalid).unwrap()),
            Err(FixtureCraftError::UnexpectedScreen));
        let body = open(100);
        let decoded = decode_open_screen(&body).unwrap();
        let mut unsolicited = new();
        assert_eq!(unsolicited.observe_open(&decoded), Err(FixtureCraftError::UnexpectedScreen));
        assert_eq!(unsolicited.bound_container_id(), None);

        for foreign in 0..4 {
            let mut fixture = new();
            fixture.observe_aimed_open(&decoded).unwrap();
            fixture.observe_inventory(&rebind(contents(1, false), 100)).unwrap();
            fixture.prepare_fill().unwrap();
            match foreign {
                0 => assert_eq!(fixture.observe_inventory(&contents(2, true)), Err(FixtureCraftError::ForeignContainer(2))),
                1 => fixture.observe_ghost(2),
                2 => fixture.observe_close(2),
                3 => assert_eq!(fixture.observe_open(&decoded), Err(FixtureCraftError::UnexpectedScreen)),
                _ => unreachable!(),
            }
            assert_eq!(fixture.bound_container_id(), None);
            assert_eq!(fixture.status(), FixtureCraftStatus::NotConfirmed);
            assert_eq!(fixture.output(), None);
            assert_eq!(fixture.pickup_cursor(), None);
            assert_eq!(fixture.observe_aimed_open(&decoded), Ok(false));
        }
        let mut legacy = FixtureCraft::default();
        legacy.arm(FixtureCraftAuthorization::LoopbackOakPlanksWithPickup).unwrap();
        assert_eq!(legacy.observe_open(&decoded), Err(FixtureCraftError::UnexpectedScreen));
        assert_eq!(legacy.bound_container_id(), None);
    }

    #[test]
    fn aimed_owner_close_certifies_only_live_full_pickup_and_retires_contents() {
        use FixtureCraftCloseProof as Proof;
        let new = || {
            let mut f = FixtureCraft::default();
            f.arm(FixtureCraftAuthorization::AimedLoopbackOakPlanksWithPickup).unwrap();
            f
        };
        let open = decode_open_screen(OPEN).unwrap();

        for variant in 0..5 {
            let mut craft = new();
            if variant == 4 {
                craft.observe_close(2); // even an exact numeric ID was never bound
                assert_eq!(craft.close_proof(), Proof::None);
                continue;
            }
            craft.observe_aimed_open(&open).unwrap();
            craft.observe_inventory(&contents(1, false)).unwrap();
            craft.prepare_fill().unwrap();
            craft.observe_inventory(&contents(2, true)).unwrap();
            craft.prepare_pickup().unwrap();
            if variant != 1 {
                craft.observe_inventory(&pickup_contents(3)).unwrap();
                assert_eq!(craft.pickup_cursor(), PLANKS);
            }
            if variant == 2 {
                craft.observe_inventory(&InventoryPacket::Cursor(PLANKS)).unwrap();
                assert_eq!(craft.pickup_cursor(), None); // latest receipt was only a delta
            }
            if variant == 3 {
                craft.observe_close(100); // foreign close cannot certify this owner
                assert_eq!(craft.status(), FixtureCraftStatus::NotConfirmed);
                craft.observe_close(2); // a later exact ID cannot revive a retired context
                assert_eq!(craft.close_proof(), Proof::None);
                assert!(craft.pickup.is_none());
                continue;
            }
            craft.observe_close(2);
            let expected = if variant == 0 {
                Proof::OwnerClosedAfterConfirmedPickup
            } else {
                Proof::OwnerClosed
            };
            assert_eq!(craft.close_proof(), expected);
            assert_eq!(craft.status(), FixtureCraftStatus::Closed);
            assert!(craft.snapshot().is_none() && craft.pickup_cursor().is_none());
            assert!(craft.bound_container_id().is_none());
            assert!(craft.pickup.is_none() && craft.submitted.is_none());
            assert_eq!(craft.prepare_pickup(), Err(FixtureCraftError::NotReady));
            craft.observe_close(2);
            craft.observe_close(100);
            assert_eq!(craft.observe_inventory(&pickup_contents(4)), Ok(false));
            assert_eq!(craft.observe_aimed_open(&open), Ok(false));
            assert_eq!(craft.status(), FixtureCraftStatus::Closed);
            assert_eq!(craft.close_proof(), expected);
            craft.disconnect();
            assert_eq!(craft.close_proof(), Proof::None);
        }

        let mut legacy = with_output();
        legacy.prepare_pickup().unwrap();
        legacy.observe_inventory(&pickup_contents(3)).unwrap();
        legacy.observe_close(2);
        assert_eq!(legacy.status(), FixtureCraftStatus::Closed);
        assert_eq!(legacy.close_proof(), Proof::None);
    }

    #[test]
    fn exact_fixture_wire_then_only_authoritative_full_output() {
        let mut fixture = FixtureCraft::default();
        let open = decode_open_screen(OPEN).unwrap();
        assert_eq!(fixture.observe_open(&open), Ok(false));
        assert_eq!(fixture.observe_inventory(&contents(1, false)), Ok(false));
        assert_eq!(fixture.prepare_fill(), Err(FixtureCraftError::NotReady));
        fixture
            .arm(FixtureCraftAuthorization::LoopbackOakPlanks)
            .unwrap();
        assert_eq!(fixture.observe_inventory(&contents(1, false)), Ok(false));
        assert_eq!(fixture.observe_open(&open), Ok(true));

        let mut before = vec![2, 1, 46];
        before.extend([0; 10]);
        before.extend([2, 0xa1, 1, 0, 0]); // 2 oak logs in storage slot 10.
        before.extend([0; 36]); // remaining slots and carried.
        assert_eq!(
            fixture.observe_inventory(&decode_clientbound(0x12, &before).unwrap()),
            Ok(true)
        );
        let original = fixture.snapshot().unwrap().clone();
        assert_eq!(fixture.prepare_fill(), Ok((0x27, vec![2, 7, 0])));
        assert_eq!(fixture.snapshot(), Some(&original));
        assert_eq!(fixture.output(), None);
        assert_eq!(fixture.status(), FixtureCraftStatus::FillPending);
        assert_eq!(
            fixture.prepare_fill(),
            Err(FixtureCraftError::AlreadyRequested)
        );

        assert_eq!(fixture.observe_inventory(&contents(1, true)), Ok(false)); // same revision
        assert_eq!(fixture.status(), FixtureCraftStatus::FillPending);
        let output_delta = InventoryPacket::Slot {
            container_id: 2,
            state_id: 2,
            slot: 0,
            stack: PLANKS,
        };
        assert_eq!(fixture.observe_inventory(&output_delta), Ok(true));
        assert_eq!(fixture.status(), FixtureCraftStatus::FillPending);
        assert!(fixture.snapshot().is_none());

        let mut after = vec![2, 2, 46, 4, 63, 0, 0];
        after.extend([0; 4]);
        after.extend([1, 0xa1, 1, 0, 0]); // grid slot 5
        after.extend([0; 4]);
        after.extend([1, 0xa1, 1, 0, 0]); // storage slot 10
        after.extend([0; 36]);
        assert_eq!(
            fixture.observe_inventory(&decode_clientbound(0x12, &after).unwrap()),
            Ok(true)
        );
        assert_eq!(fixture.status(), FixtureCraftStatus::OutputAvailable);
        assert_eq!(fixture.snapshot().unwrap().slots[0], PLANKS);
        assert_eq!(fixture.output(), PLANKS);
        assert_eq!(
            fixture.prepare_fill(),
            Err(FixtureCraftError::AlreadyRequested)
        );
    }

    #[test]
    fn rejects_foreign_and_reopened_contexts_and_invalid_shapes() {
        let mut fixture = FixtureCraft::default();
        fixture
            .arm(FixtureCraftAuthorization::LoopbackOakPlanks)
            .unwrap();
        let open = decode_open_screen(b"\x02\x00\x08\x00\x01X").unwrap();
        assert_eq!(
            fixture.observe_open(&open),
            Err(FixtureCraftError::UnexpectedScreen)
        );
        assert_eq!(fixture.status(), FixtureCraftStatus::NotConfirmed);
        let mut fixture = ready(1);
        assert_eq!(
            fixture.observe_open(&decode_open_screen(OPEN).unwrap()),
            Err(FixtureCraftError::UnexpectedScreen)
        );
        let mut fixture = ready(1);
        assert_eq!(
            fixture.observe_inventory(&InventoryPacket::Slot {
                container_id: 3,
                state_id: 2,
                slot: 0,
                stack: PLANKS
            }),
            Err(FixtureCraftError::ForeignContainer(3))
        );
        let mut fixture = ready(1);
        assert_eq!(
            fixture.observe_inventory(&InventoryPacket::Content {
                container_id: 2,
                state_id: 2,
                slots: vec![None; 45],
                carried: None
            }),
            Err(FixtureCraftError::InvalidSnapshotSize(45))
        );
        assert!(fixture.snapshot().is_none());
    }

    #[test]
    fn stale_and_partial_data_do_not_override_or_seed_readiness() {
        let mut fixture = ready(8);
        assert_eq!(
            fixture.observe_inventory(&contents(7, true)),
            Err(FixtureCraftError::StaleRevision {
                current: 8,
                received: 7
            })
        );
        assert_eq!(fixture.snapshot().unwrap().revision, 8);
        assert_eq!(
            fixture.observe_inventory(&InventoryPacket::Cursor(LOG)),
            Ok(true)
        );
        assert_eq!(fixture.status(), FixtureCraftStatus::WaitingForSnapshot);
        assert_eq!(fixture.prepare_fill(), Err(FixtureCraftError::NotReady));
        assert_eq!(fixture.observe_inventory(&contents(9, false)), Ok(true));
        assert_eq!(fixture.prepare_fill(), Ok((0x27, vec![2, 7, 0])));
    }

    #[test]
    fn requires_matching_input_result_and_server_side_movement_at_wrap() {
        let mut fixture = ready(0x7fff);
        fixture.prepare_fill().unwrap();
        assert_eq!(fixture.observe_inventory(&contents(0, true)), Ok(true));
        assert_eq!(fixture.status(), FixtureCraftStatus::OutputAvailable);

        for slot in [5, 10, 0] {
            let mut fixture = ready(1);
            fixture.prepare_fill().unwrap();
            let mut response = contents(2, true);
            if let InventoryPacket::Content { slots, .. } = &mut response {
                slots[slot] = None;
            }
            assert_eq!(fixture.observe_inventory(&response), Ok(true));
            assert_eq!(fixture.status(), FixtureCraftStatus::NotConfirmed);
        }
    }

    #[test]
    fn ghost_close_disconnect_or_failed_delivery_never_supply_output() {
        let mut fixture = ready(1);
        fixture.prepare_fill().unwrap();
        fixture.observe_ghost(9);
        assert_eq!(fixture.status(), FixtureCraftStatus::FillPending);
        fixture.observe_ghost(2);
        assert_eq!(fixture.status(), FixtureCraftStatus::NotConfirmed);
        assert!(fixture.snapshot().is_none());
        assert_eq!(fixture.observe_inventory(&contents(2, true)), Ok(false));

        let mut fixture = ready(1);
        fixture.prepare_fill().unwrap();
        fixture.observe_close(2);
        assert_eq!(fixture.status(), FixtureCraftStatus::Closed);
        assert_eq!(fixture.observe_inventory(&contents(2, true)), Ok(false));
        fixture.disconnect();
        assert_eq!(fixture.status(), FixtureCraftStatus::Disconnected);
        assert_eq!(
            fixture.arm(FixtureCraftAuthorization::LoopbackOakPlanks),
            Err(FixtureCraftError::AlreadyArmed)
        );

        let mut fixture = ready(1);
        fixture.prepare_fill().unwrap();
        fixture.invalidate();
        assert_eq!(
            fixture.prepare_fill(),
            Err(FixtureCraftError::AlreadyRequested)
        );
        assert!(fixture.snapshot().is_none());
    }

    #[test]
    fn advertised_fixture_uses_the_server_id_and_never_guesses_the_legacy_id() {
        let mut fixture = FixtureCraft::default();
        fixture.arm(FixtureCraftAuthorization::AimedLoopbackOakPlanksWithAdvertisedRecipe).unwrap();
        let open = decode_open_screen(&[2, 0x0c, 8, 0, 1, b'X']).unwrap();
        fixture.observe_aimed_open(&open).unwrap();
        fixture.observe_inventory(&contents(1, false)).unwrap();
        assert_eq!(fixture.prepare_fill(), Err(FixtureCraftError::NotReady));

        // One server-advertised exact display numbered 308. Recipe body is
        // the stock shapeless one-log, four-plain-plank, table-station profile.
        let packet = [
            1, 0xb4, 2, 0, 1, 4, 0xa1, 1, 5, 63, 4, 0, 0, 4, 0xe8, 2, 0, 0, 0, 0, 1,
        ];
        assert_eq!(fixture.observe_fixture_recipe_book(RECIPE_BOOK_ADD_ID, &packet), Ok(true));
        assert_eq!(fixture.observe_fixture_recipe_book(RECIPE_BOOK_REMOVE_ID, &[1, 0xb4, 2]), Ok(true));
        assert_eq!(fixture.prepare_fill(), Err(FixtureCraftError::NotReady));
        assert_eq!(fixture.observe_fixture_recipe_book(RECIPE_BOOK_ADD_ID, &packet), Ok(true));
        assert_eq!(fixture.prepare_fill(), Ok((0x27, vec![2, 0xb4, 2, 0])));
        assert_eq!(fixture.observe_fixture_recipe_book(RECIPE_BOOK_REMOVE_ID, &[1, 0xb4, 2]), Ok(true));
        assert_eq!(fixture.choice_display_id(), Some(308), "pickup stays bound to the one submitted fill");

        fixture.observe_close(2);
        assert_eq!(fixture.observe_fixture_recipe_book(RECIPE_BOOK_ADD_ID, &packet), Ok(false));
        assert_eq!(fixture.prepare_fill(), Err(FixtureCraftError::NotReady));
        let mut legacy = ready(1);
        assert_eq!(legacy.observe_fixture_recipe_book(RECIPE_BOOK_ADD_ID, &packet), Ok(false));
        assert_eq!(legacy.prepare_fill(), Ok((0x27, vec![2, 7, 0])));
    }

}
