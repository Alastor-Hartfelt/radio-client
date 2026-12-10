//! Bounded inventory packets for synthetic Minecraft 26.2 (protocol 776) fixtures.
//!
//! IDs and layouts checked against `mj41/mc26-data@e8fe67509133c2999aaf40fa810f3b6a4a8c2a58`
//! (`packets.json`, `packet_schema.json`, `docs/protocol.md`). This module
//! keeps editable inventory component-free. Its separate receipt parser validates
//! a bounded subset of component patches without converting them into ItemStack.
//! This module does not implement container clicks or authorize creative mode.
//! Serverbound encoders return the packet ID separately from the unframed payload.

use crate::{
    network_nbt,
    protocol::{decode_varint, encode_varint, DecodeError},
};

pub const CLIENTBOUND_CONTAINER_CONTENT: i32 = 0x12;
pub const CLIENTBOUND_CONTAINER_SLOT: i32 = 0x14;
pub const CLIENTBOUND_CURSOR_ITEM: i32 = 0x60;
pub const CLIENTBOUND_HELD_SLOT: i32 = 0x69;
pub const CLIENTBOUND_PLAYER_INVENTORY: i32 = 0x6c;
pub const SERVERBOUND_SELECT_HOTBAR: i32 = 0x35;
pub const SERVERBOUND_CREATIVE_SLOT: i32 = 0x38;

/// Fixture implementation bounds, not new protocol limits.
pub const MAX_CONTAINER_SLOTS: usize = 128;
pub const MAX_STACK_COUNT: u32 = 99;
const MAX_PAYLOAD_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ItemStack {
    pub item_id: u32,
    pub count: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InventoryPacket {
    Content {
        container_id: i32,
        state_id: i32,
        slots: Vec<Option<ItemStack>>,
        carried: Option<ItemStack>,
    },
    Slot {
        container_id: i32,
        state_id: i32,
        slot: i16,
        stack: Option<ItemStack>,
    },
    Cursor(Option<ItemStack>),
    HeldSlot(u8),
    PlayerInventory {
        slot: i32,
        stack: Option<ItemStack>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InventoryError {
    UnsupportedPacket(i32),
    PayloadTooLarge,
    Incomplete,
    InvalidVarInt,
    TrailingBytes,
    InvalidSlotCount,
    InvalidStackCount,
    InvalidItemId,
    UnsupportedComponents,
    InvalidHotbarSlot,
    InvalidCreativeSlot,
}

/// Decodes one complete inventory packet's fields after its Play packet ID.
/// Container IDs, state IDs, and signed slot numbers are preserved as carried
/// on the wire; their interpretation and ownership belong to the inventory model.
pub fn decode_clientbound(id: i32, fields: &[u8]) -> Result<InventoryPacket, InventoryError> {
    if fields.len() > MAX_PAYLOAD_BYTES {
        return Err(InventoryError::PayloadTooLarge);
    }

    let mut input = Input(fields);
    let packet = match id {
        CLIENTBOUND_CONTAINER_CONTENT => {
            let container_id = input.varint()?;
            let state_id = input.varint()?;
            let count = input.varint()?;
            let count = usize::try_from(count).map_err(|_| InventoryError::InvalidSlotCount)?;
            if count > MAX_CONTAINER_SLOTS {
                return Err(InventoryError::InvalidSlotCount);
            }
            // Every optional stack takes at least one byte, including carried.
            if input.0.len() <= count {
                return Err(InventoryError::Incomplete);
            }
            let slots = (0..count)
                .map(|_| input.stack())
                .collect::<Result<_, _>>()?;
            InventoryPacket::Content {
                container_id,
                state_id,
                slots,
                carried: input.stack()?,
            }
        }
        CLIENTBOUND_CONTAINER_SLOT => InventoryPacket::Slot {
            container_id: input.varint()?,
            state_id: input.varint()?,
            slot: input.short()?,
            stack: input.stack()?,
        },
        CLIENTBOUND_CURSOR_ITEM => InventoryPacket::Cursor(input.stack()?),
        CLIENTBOUND_HELD_SLOT => InventoryPacket::HeldSlot(hotbar(input.varint()?)?),
        CLIENTBOUND_PLAYER_INVENTORY => InventoryPacket::PlayerInventory {
            slot: input.varint()?,
            stack: input.stack()?,
        },
        _ => return Err(InventoryError::UnsupportedPacket(id)),
    };
    if !input.0.is_empty() {
        return Err(InventoryError::TrailingBytes);
    }
    Ok(packet)
}

pub fn encode_select_hotbar(slot: u8) -> Result<(i32, Vec<u8>), InventoryError> {
    let slot = hotbar(i32::from(slot))?;
    Ok((
        SERVERBOUND_SELECT_HOTBAR,
        i16::from(slot).to_be_bytes().to_vec(),
    ))
}

/// Synthetic creative-menu action for player slots 1–45 or signed -1 (drop).
/// A nonempty stack encodes the delimited patch's two zero counts, with no runs.
pub fn encode_creative_slot(
    slot: i16,
    stack: Option<ItemStack>,
) -> Result<(i32, Vec<u8>), InventoryError> {
    if slot != -1 && !(1..=45).contains(&slot) {
        return Err(InventoryError::InvalidCreativeSlot);
    }
    let mut fields = Vec::with_capacity(10);
    fields.extend_from_slice(&slot.to_be_bytes());
    if let Some(stack) = stack {
        if !(1..=MAX_STACK_COUNT).contains(&stack.count) {
            return Err(InventoryError::InvalidStackCount);
        }
        let item_id = i32::try_from(stack.item_id).map_err(|_| InventoryError::InvalidItemId)?;
        if item_id == 0 {
            return Err(InventoryError::InvalidItemId);
        }
        encode_varint(stack.count as i32, &mut fields);
        encode_varint(item_id, &mut fields);
        fields.extend_from_slice(&[0, 0]);
    } else {
        fields.push(0);
    }
    Ok((SERVERBOUND_CREATIVE_SLOT, fields))
}

fn hotbar(slot: i32) -> Result<u8, InventoryError> {
    if !(0..=8).contains(&slot) {
        return Err(InventoryError::InvalidHotbarSlot);
    }
    Ok(slot as u8)
}

struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn varint(&mut self) -> Result<i32, InventoryError> {
        let (value, used) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => InventoryError::Incomplete,
            DecodeError::Overflow => InventoryError::InvalidVarInt,
        })?;
        self.0 = &self.0[used..];
        Ok(value)
    }

    fn short(&mut self) -> Result<i16, InventoryError> {
        let (bytes, rest) = self
            .0
            .split_at_checked(2)
            .ok_or(InventoryError::Incomplete)?;
        self.0 = rest;
        Ok(i16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn stack(&mut self) -> Result<Option<ItemStack>, InventoryError> {
        let count = self.varint()?;
        if count <= 0 {
            // Java 26.2's OptionalItemStack treats zero and negative as empty.
            return Ok(None);
        }
        if count as u32 > MAX_STACK_COUNT {
            return Err(InventoryError::InvalidStackCount);
        }
        let item_id = self.varint()?;
        if item_id <= 0 {
            return Err(InventoryError::InvalidItemId);
        }
        let adds = self.varint()?;
        let removals = self.varint()?;
        if adds != 0 || removals != 0 {
            // Do not consume or infer an unknown component layout.
            return Err(InventoryError::UnsupportedComponents);
        }
        Ok(Some(ItemStack {
            item_id: item_id as u32,
            count: count as u32,
        }))
    }
}

// Stock Java 26.2 protocol registry domains from the pinned registries.json.
const RECEIPT_ITEM_COUNT: i32 = 1537;
const COMPONENT_COUNT: i32 = 111;
const MAX_RECEIPT_STACK_BYTES: usize = 64 * 1024;
const MAX_TEXT_BYTES: usize = 16 * 1024;
const ENCHANTMENTS_COMPONENT: i32 = 13;
const REPAIR_COST_COMPONENT: i32 = 19;
const STORED_ENCHANTMENTS_COMPONENT: i32 = 42;
const DYED_COLOR_COMPONENT: i32 = 44;
const POTION_CONTENTS_COMPONENT: i32 = 51;
const POTION_REFERENCE_COUNT: i32 = 46;
const MOB_EFFECT_REFERENCE_COUNT: i32 = 40;
const MAX_POTION_CUSTOM_EFFECTS: usize = 32;
const MAX_POTION_EFFECT_DETAIL_LEVELS: usize = 8;
const MAX_POTION_NAME_BYTES: usize = 1_024;
const MAX_ENCHANTMENTS: usize = 64;
const ENCHANTMENT_REFERENCE_LIMIT: usize = 4_096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StackReceiptError {
    Incomplete,
    InvalidVarInt,
    InvalidStackCount,
    InvalidItemId,
    InvalidComponentCount,
    InvalidComponentId,
    DuplicateComponent,
    UnsupportedComponents,
    InvalidDamage,
    InvalidRepairCost,
    InvalidDyedColor,
    InvalidText,
    InvalidLoreCount,
    InvalidEnchantmentCount,
    InvalidEnchantmentReference,
    DuplicateEnchantment,
    InvalidEnchantmentLevel,
    InvalidPotionBoolean,
    InvalidPotionReference,
    InvalidPotionEffectCount,
    InvalidPotionEffectReference,
    InvalidPotionAmplifier,
    PotionEffectDepth,
    InvalidPotionName,
}

/// Validate a trusted vanilla OPTIONAL_ITEM_STACK prefix exactly as transmitted.
/// The returned slice includes the complete component patch; no editable
/// ItemStack is produced and no byte in an unknown added component is skipped.
/// This is not the length-delimited untrusted component codec.
pub(crate) fn validate_received_stack_prefix(bytes: &[u8]) -> Result<&[u8], StackReceiptError> {
    use StackReceiptError::*;
    let bounded = &bytes[..bytes.len().min(MAX_RECEIPT_STACK_BYTES)];
    let mut input = ReceiptInput(bounded);
    let count = input.varint()?;
    if count == 0 && bytes.first() == Some(&0) {
        return Ok(&bytes[..1]);
    }
    // Retain the caller's strict canonical empty policy, although the Mojang
    // decoder also consumes negative counts as empty.
    if count <= 0 || count as u32 > MAX_STACK_COUNT {
        return Err(InvalidStackCount);
    }
    if !(1..RECEIPT_ITEM_COUNT).contains(&input.varint()?) {
        return Err(InvalidItemId);
    }
    let add = input.varint()?;
    let remove = input.varint()?;
    if add < 0 || remove < 0 || i64::from(add) + i64::from(remove) > i64::from(COMPONENT_COUNT) {
        return Err(InvalidComponentCount);
    }
    let mut seen = 0u128;
    for _ in 0..add {
        match input.component_id(&mut seen)? {
            3 => {
                // DataComponents.DAMAGE uses the nonnegative VarInt codec.
                if input.varint()? < 0 {
                    return Err(InvalidDamage);
                }
            }
            4 => {}             // UNBREAKABLE is Unit in 26.2, not an old tooltip Boolean.
            6 => input.text()?, // CUSTOM_NAME
            11 => {
                let lines = input.varint()?;
                if !(0..=256).contains(&lines) {
                    return Err(InvalidLoreCount);
                }
                for _ in 0..lines {
                    input.text()?;
                }
            }
            ENCHANTMENTS_COMPONENT | STORED_ENCHANTMENTS_COMPONENT => input.enchantments()?,
            REPAIR_COST_COMPONENT => {
                // 26.2 DataComponents.REPAIR_COST uses NON_NEGATIVE_INT for
                // data and VAR_INT on the wire (Mojang client SHA-1
                // 2dc72797acbc1b63fc16a11c4ac393605f453754). AnvilMenu.createResult
                // writes this cost to its output; accept up to i32::MAX, as
                // the producer saturates there. Do not compute or change cost.
                if input.varint()? < 0 {
                    return Err(InvalidRepairCost);
                }
            }
            DYED_COLOR_COMPONENT => {
                // Mojang 26.2 DyeRecipe.assemble sets DYED_COLOR using
                // DyedItemColor.applyDyes (ARGB with alpha 0). The stream
                // codec uses BE INT, unlike the persistent RGB color codec.
                // Keep the vanilla 24-bit subset; do not apply or show tint.
                if input.take(4)?[0] != 0 {
                    return Err(InvalidDyedColor);
                }
            }
            POTION_CONTENTS_COMPONENT => input.potion_contents()?,
            _ => return Err(UnsupportedComponents),
        }
    }
    for _ in 0..remove {
        // Removal is a registry ID alone. No payload codec is required.
        input.component_id(&mut seen)?;
    }
    Ok(&bytes[..bounded.len() - input.0.len()])
}

struct ReceiptInput<'a>(&'a [u8]);

impl<'a> ReceiptInput<'a> {
    fn varint(&mut self) -> Result<i32, StackReceiptError> {
        let (value, used) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => StackReceiptError::Incomplete,
            DecodeError::Overflow => StackReceiptError::InvalidVarInt,
        })?;
        self.0 = &self.0[used..];
        Ok(value)
    }

    fn component_id(&mut self, seen: &mut u128) -> Result<i32, StackReceiptError> {
        let id = self.varint()?;
        if !(0..COMPONENT_COUNT).contains(&id) {
            return Err(StackReceiptError::InvalidComponentId);
        }
        let mask = 1u128 << id;
        if *seen & mask != 0 {
            return Err(StackReceiptError::DuplicateComponent);
        }
        *seen |= mask;
        Ok(id)
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], StackReceiptError> {
        let (bytes, rest) = self
            .0
            .split_at_checked(length)
            .ok_or(StackReceiptError::Incomplete)?;
        self.0 = rest;
        Ok(bytes)
    }

    fn potion_bool(&mut self) -> Result<bool, StackReceiptError> {
        match self.take(1)?[0] {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(StackReceiptError::InvalidPotionBoolean),
        }
    }

    fn potion_contents(&mut self) -> Result<(), StackReceiptError> {
        use StackReceiptError::*;
        // Exact Mojang 26.2 PotionContents.STREAM_CODEC and producer
        // PotionBrewing.mix -> PotionContents.createItemStack, verified in
        // client SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754. Both Potion
        // and MobEffect use holderRegistry so their refs are raw stock IDs.
        if self.potion_bool()? && !(0..POTION_REFERENCE_COUNT).contains(&self.varint()?) {
            return Err(InvalidPotionReference);
        }
        if self.potion_bool()? {
            self.take(4)?; // Big-endian i32 optional custom color, not interpreted.
        }
        let count = usize::try_from(self.varint()?).map_err(|_| InvalidPotionEffectCount)?;
        if count > MAX_POTION_CUSTOM_EFFECTS {
            return Err(InvalidPotionEffectCount);
        }
        for _ in 0..count {
            if !(0..MOB_EFFECT_REFERENCE_COUNT).contains(&self.varint()?) {
                return Err(InvalidPotionEffectReference);
            }
            self.potion_effect_details()?;
        }
        if self.potion_bool()? {
            let length = usize::try_from(self.varint()?).map_err(|_| InvalidPotionName)?;
            if length > MAX_POTION_NAME_BYTES {
                return Err(InvalidPotionName);
            }
            let text = self.take(length)?;
            // No display, logging, retention beyond the existing bounded
            // private stack bytes, or conversion into a sendable ItemStack.
            std::str::from_utf8(text).map_err(|_| InvalidPotionName)?;
        }
        Ok(())
    }

    fn potion_effect_details(&mut self) -> Result<(), StackReceiptError> {
        // MobEffectInstance.Details is the same grammar at each hidden-effect
        // level and does not repeat the registry reference. Walk it iteratively.
        for _ in 0..MAX_POTION_EFFECT_DETAIL_LEVELS {
            if !(0..=255).contains(&self.varint()?) {
                return Err(StackReceiptError::InvalidPotionAmplifier);
            }
            self.varint()?; // Signed duration: including -1 (infinite). Never applied.
            self.potion_bool()?; // Ambient
            self.potion_bool()?; // Show particles
            self.potion_bool()?; // Show icon
            if !self.potion_bool()? {
                return Ok(());
            }
        }
        Err(StackReceiptError::PotionEffectDepth)
    }

    fn enchantments(&mut self) -> Result<(), StackReceiptError> {
        use StackReceiptError::*;
        // Mojang 26.2 client SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754:
        // ItemEnchantments.STREAM_CODEC composes a VarInt-counted map of
        // Enchantment.STREAM_CODEC (holderRegistry, raw reference ID) and a
        // VarInt level. LEVEL_CODEC bounds vanilla data to 1..=255.
        // The synced enchantment registry is dynamic; this is structural
        // receipt only, not a registry lookup or an enchantment effect.
        let count = usize::try_from(self.varint()?).map_err(|_| InvalidEnchantmentCount)?;
        if count > MAX_ENCHANTMENTS {
            return Err(InvalidEnchantmentCount);
        }
        let mut references = [0u64; ENCHANTMENT_REFERENCE_LIMIT / 64];
        for _ in 0..count {
            let reference =
                usize::try_from(self.varint()?).map_err(|_| InvalidEnchantmentReference)?;
            if reference >= ENCHANTMENT_REFERENCE_LIMIT {
                return Err(InvalidEnchantmentReference);
            }
            let bit = 1 << (reference % 64);
            let bits = &mut references[reference / 64];
            if *bits & bit != 0 {
                return Err(DuplicateEnchantment);
            }
            *bits |= bit;
            if !(1..=255).contains(&self.varint()?) {
                return Err(InvalidEnchantmentLevel);
            }
        }
        Ok(())
    }

    fn text(&mut self) -> Result<(), StackReceiptError> {
        let bounded = &self.0[..self.0.len().min(MAX_TEXT_BYTES)];
        if bounded.is_empty() {
            return Err(StackReceiptError::Incomplete);
        }
        if !matches!(bounded.first(), Some(8..=10)) {
            return Err(StackReceiptError::InvalidText);
        }
        let (_, used) = network_nbt::decode_prefix(bounded).map_err(|err| match err {
            network_nbt::NbtError::Incomplete if self.0.len() <= MAX_TEXT_BYTES => {
                StackReceiptError::Incomplete
            }
            _ => StackReceiptError::InvalidText,
        })?;
        self.0 = &self.0[used..];
        Ok(())
    }
}

const PLAYER_MENU_HOTBAR_START: usize = 36;
pub(crate) const READONLY_HOTBAR_SIZE: usize = crate::client_inventory::HOTBAR_SLOTS;
const PLAYER_MENU_EQUIPMENT_SLOTS: [usize; 5] = [5, 6, 7, 8, 45];
pub(crate) const READONLY_EQUIPMENT_SIZE: usize = PLAYER_MENU_EQUIPMENT_SLOTS.len();

/// Numeric slot contents without an item ID, custom name, or writable stack.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ReadonlySlot {
    pub count: u32,
    pub has_components: bool,
}

/// Numeric view only. Raw component bytes remain private and cannot be
/// converted to the simple sendable ItemStack used by the older fixtures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReadonlyInventoryView {
    pub revision: i32,
    pub occupied_slots: usize,
    pub component_slots: usize,
    pub total_items: u32,
    pub selected_hotbar: Option<u8>,
    /// Ordered by hotbar key, starting at key 1.
    pub hotbar: [ReadonlySlot; READONLY_HOTBAR_SIZE],
    /// Ordered head, chest, legs, feet, offhand, matching the player menu.
    pub equipment: [ReadonlySlot; READONLY_EQUIPMENT_SIZE],
    pub cursor_count: u32,
    pub cursor_has_components: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadonlyInventoryError {
    Inventory(InventoryError),
    Stack(StackReceiptError),
    InvalidMenu,
    InvalidRevision,
    Budget,
}

const PLAYER_MENU_SLOTS: usize = 46;
const READONLY_BUDGET: usize = 64 * 1024;
const MAX_REVISION: i32 = crate::client_inventory::MAX_CONTAINER_REVISION;

struct ReadonlyStack<'a> {
    wire: &'a [u8],
    count: u32,
    has_components: bool,
}

struct StoredStack {
    wire: Box<[u8]>,
    count: u32,
    has_components: bool,
}

impl ReadonlyStack<'_> {
    fn owned(self) -> StoredStack {
        StoredStack {
            wire: self.wire.into(),
            count: self.count,
            has_components: self.has_components,
        }
    }
}

enum ReadonlyUpdate<'a> {
    Full {
        menu: i32,
        revision: i32,
        slots: Vec<Option<ReadonlyStack<'a>>>,
        cursor: Option<ReadonlyStack<'a>>,
    },
    Slot {
        menu: i32,
        revision: i32,
        slot: i16,
        stack: Option<ReadonlyStack<'a>>,
    },
    Cursor(Option<ReadonlyStack<'a>>),
    Selected(u8),
    PlayerSlot(i32, Option<ReadonlyStack<'a>>),
}

fn decode_readonly(id: i32, fields: &[u8]) -> Result<ReadonlyUpdate<'_>, ReadonlyInventoryError> {
    use ReadonlyInventoryError::*;
    if fields.len() > READONLY_BUDGET {
        return Err(Budget);
    }
    let mut input = Input(fields);
    let result = match id {
        CLIENTBOUND_CONTAINER_CONTENT => {
            let menu = input.varint().map_err(Inventory)?;
            let revision = input.varint().map_err(Inventory)?;
            let count = usize::try_from(input.varint().map_err(Inventory)?)
                .map_err(|_| Inventory(InventoryError::InvalidSlotCount))?;
            if count > MAX_CONTAINER_SLOTS || (menu == 0 && count != PLAYER_MENU_SLOTS) {
                return Err(Inventory(InventoryError::InvalidSlotCount));
            }
            if input.0.len() <= count {
                return Err(Inventory(InventoryError::Incomplete));
            }
            let slots = (0..count)
                .map(|_| input.readonly_stack())
                .collect::<Result<_, _>>()?;
            ReadonlyUpdate::Full {
                menu,
                revision,
                slots,
                cursor: input.readonly_stack()?,
            }
        }
        CLIENTBOUND_CONTAINER_SLOT => ReadonlyUpdate::Slot {
            menu: input.varint().map_err(Inventory)?,
            revision: input.varint().map_err(Inventory)?,
            slot: input.short().map_err(Inventory)?,
            stack: input.readonly_stack()?,
        },
        CLIENTBOUND_CURSOR_ITEM => ReadonlyUpdate::Cursor(input.readonly_stack()?),
        CLIENTBOUND_HELD_SLOT => {
            ReadonlyUpdate::Selected(hotbar(input.varint().map_err(Inventory)?).map_err(Inventory)?)
        }
        CLIENTBOUND_PLAYER_INVENTORY => {
            ReadonlyUpdate::PlayerSlot(input.varint().map_err(Inventory)?, input.readonly_stack()?)
        }
        _ => return Err(Inventory(InventoryError::UnsupportedPacket(id))),
    };
    if !input.0.is_empty() {
        return Err(Inventory(InventoryError::TrailingBytes));
    }
    Ok(result)
}

impl<'a> Input<'a> {
    fn readonly_stack(&mut self) -> Result<Option<ReadonlyStack<'a>>, ReadonlyInventoryError> {
        let wire = validate_received_stack_prefix(self.0).map_err(ReadonlyInventoryError::Stack)?;
        let mut header = ReceiptInput(wire);
        let count = header.varint().map_err(ReadonlyInventoryError::Stack)?;
        let result = if count == 0 {
            None
        } else {
            header.varint().map_err(ReadonlyInventoryError::Stack)?; // Item ID is already validated.
            let add = header.varint().map_err(ReadonlyInventoryError::Stack)?;
            let remove = header.varint().map_err(ReadonlyInventoryError::Stack)?;
            Some(ReadonlyStack {
                wire,
                count: count as u32,
                has_components: add != 0 || remove != 0,
            })
        };
        self.0 = &self.0[wire.len()..];
        Ok(result)
    }
}

/// Private authority for a passive interaction, not an inventory item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadonlyMainHand {
    Unknown,
    Empty,
    Occupied,
}

/// Read-only selected-slot authorization, never a sendable item stack.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VerifiedMiningTool {
    Empty,
    WoodenPickaxe,
    StonePickaxe,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct VerifiedMiningHand {
    pub selected: u8,
    pub tool: VerifiedMiningTool,
    pub damage: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct VerifiedMiningSlotReceipt {
    pub hand: VerifiedMiningHand,
    pub revision: i32,
}

#[derive(Default)]
pub(crate) struct ReadonlyInventory {
    snapshot: Option<ReadonlySnapshot>,
    selected: Option<u8>,
    // Keep the diagnostic view's rollback behavior after a bad receipt,
    // but do not reuse a potentially stale input authorization.
    hand_snapshot_current: bool,
    hand_selection_current: bool,
}

struct ReadonlySnapshot {
    revision: i32,
    slots: Vec<Option<StoredStack>>,
    cursor: Option<StoredStack>,
    bytes: usize,
}

impl ReadonlyInventory {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Current verified selected slot only. A nonempty cursor prevents
    /// authorization even when the selected stack is otherwise empty.
    pub(crate) fn selected_main_hand(&self) -> ReadonlyMainHand {
        use ReadonlyMainHand::*;
        match self.authoritative_selected_slot() {
            Some((_, Some(_), _)) => Occupied,
            Some((_, None, true)) => Empty,
            _ => Unknown,
        }
    }

    pub(crate) fn verified_selected_empty(&self) -> bool {
        self.selected_main_hand() == ReadonlyMainHand::Empty
    }

    /// Mining-specific evidence, only from a current full menu 0 baseline
    /// and explicit server selection. No arbitrary tools or item mutations.
    pub(crate) fn verified_mining_hand(&self) -> Option<VerifiedMiningHand> {
        let (selected, stack, cursor_empty) = self.authoritative_selected_slot()?;
        if !cursor_empty {
            return None;
        }
        let (tool, damage) = match stack {
            None => (VerifiedMiningTool::Empty, 0),
            Some(stack) => verified_pickaxe(&stack.wire)?,
        };
        Some(VerifiedMiningHand { selected, tool, damage })
    }

    /// Internal proof for the isolated hotbar regression: exactly the
    /// untouched stock tools, all other menu slots empty, no cursor stack.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn scoped_survival_hotbar_proof(&self) -> Option<(i32, u8)> {
        let (selected, _, empty_cursor) = self.authoritative_selected_slot()?;
        let snapshot = self.snapshot.as_ref()?;
        if !empty_cursor || selected > 1 || snapshot.slots.len() != PLAYER_MENU_SLOTS {
            return None;
        }
        for (index, stack) in snapshot.slots.iter().enumerate() {
            let expected = match index {
                36 => Some(VerifiedMiningTool::StonePickaxe),
                37 => Some(VerifiedMiningTool::WoodenPickaxe),
                _ => None,
            };
            if stack.is_some() != expected.is_some() {
                return None;
            }
            if let (Some(stack), Some(expected)) = (stack, expected) {
                if verified_pickaxe(&stack.wire) != Some((expected, 0)) {
                    return None;
                }
            }
        }
        Some((snapshot.revision, selected))
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn scoped_survival_empty_menu(&self) -> bool {
        matches!(self.authoritative_selected_slot(), Some((0, None, true)))
            && self.snapshot.as_ref().is_some_and(|menu|
                menu.slots.len() == PLAYER_MENU_SLOTS && menu.slots.iter().all(Option::is_none))
    }

    /// Verify native canonical all-empty 26.2 receipts before feeding the
    /// separately armed Survival sandbox's read-only inventory reducer.
    /// No equivalent noncanonical VarInt, cursor item or foreign menu qualifies.
    pub(crate) fn sandbox_survival_receipt(id: i32, fields: &[u8]) -> bool {
        fn exact_varint(input: &mut &[u8]) -> Option<i32> {
            let (value, width) = crate::protocol::decode_varint(input).ok()?;
            if value < 0 { return None; }
            let mut canonical = Vec::new();
            crate::protocol::encode_varint(value, &mut canonical);
            if input.get(..width)? != canonical { return None; }
            *input = input.get(width..)?;
            Some(value)
        }
        fn menu_revision(rest: &mut &[u8]) -> bool {
            exact_varint(rest) == Some(0)
                && exact_varint(rest).is_some_and(|revision| (0..=MAX_REVISION).contains(&revision))
        }
        let mut rest = fields;
        match id {
            CLIENTBOUND_CONTAINER_CONTENT => menu_revision(&mut rest)
                && exact_varint(&mut rest) == Some(PLAYER_MENU_SLOTS as i32)
                && rest == [0; PLAYER_MENU_SLOTS + 1],
            CLIENTBOUND_CONTAINER_SLOT => menu_revision(&mut rest)
                && rest.len() == 3 && rest[0] == 0
                && usize::from(rest[1]) < PLAYER_MENU_SLOTS && rest[2] == 0,
            CLIENTBOUND_CURSOR_ITEM | CLIENTBOUND_HELD_SLOT => fields == [0],
            CLIENTBOUND_PLAYER_INVENTORY => exact_varint(&mut rest)
                .is_some_and(|slot| player_inventory_menu_slot(slot).is_ok()) && rest == [0],
            _ => false,
        }
    }

    /// Current exact stock one-stone hand for the separately armed sandbox.
    /// The wire bytes are canonical 26.2: count 1, stone ID 1, no patch.
    pub(crate) fn sandbox_creative_stone(&self) -> bool {
        let Some((0, Some(stone), true)) = self.authoritative_selected_slot() else {
            return false;
        };
        stone.wire.as_ref() == [1, 1, 0, 0]
            && self.snapshot.as_ref().is_some_and(|menu| {
                menu.slots.len() == PLAYER_MENU_SLOTS
                    && menu.slots.iter().enumerate().all(|(index, stack)| {
                        stack.is_some() == (index == PLAYER_MENU_HOTBAR_START)
                    })
            })
    }

    fn authoritative_selected_slot(&self) -> Option<(u8, Option<&StoredStack>, bool)> {
        if !self.hand_snapshot_current || !self.hand_selection_current {
            return None;
        }
        let snapshot = self.snapshot.as_ref()?;
        let selected = self.selected?;
        let index = usize::from(selected);
        if index >= READONLY_HOTBAR_SIZE {
            return None;
        }
        let stack = snapshot.slots.get(PLAYER_MENU_HOTBAR_START + index)?.as_ref();
        Some((selected, stack, snapshot.cursor.is_none()))
    }

    pub(crate) fn view(&self) -> Option<ReadonlyInventoryView> {
        let snapshot = self.snapshot.as_ref()?;
        let mut result = ReadonlyInventoryView {
            revision: snapshot.revision,
            occupied_slots: 0,
            component_slots: 0,
            total_items: 0,
            selected_hotbar: self.selected,
            hotbar: std::array::from_fn(|index| {
                readonly_slot_summary(&snapshot.slots[PLAYER_MENU_HOTBAR_START + index])
            }),
            equipment: PLAYER_MENU_EQUIPMENT_SLOTS
                .map(|index| readonly_slot_summary(&snapshot.slots[index])),
            cursor_count: snapshot.cursor.as_ref().map_or(0, |s| s.count),
            cursor_has_components: snapshot.cursor.as_ref().is_some_and(|s| s.has_components),
        };
        for slot in snapshot.slots.iter().flatten() {
            result.occupied_slots += 1;
            result.component_slots += usize::from(slot.has_components);
            result.total_items += slot.count;
        }
        Some(result)
    }

    /// Parse the entire packet before touching the retained snapshot, then
    /// validate revision, indices and memory budget before any replacement.
    pub(crate) fn observe(&mut self, id: i32, fields: &[u8]) -> Result<(), ReadonlyInventoryError> {
        self.observe_applied_slot(id, fields).map(|_| ())
    }

    /// Fences new wear only on a successfully applied Set Container Slot
    /// for the explicit current hand. Other authoritative packet families
    /// and same-revision echoes may update the view but never provide this
    /// routine stock receipt.
    pub(crate) fn observe_for_mining(
        &mut self,
        id: i32,
        fields: &[u8],
    ) -> Result<Option<VerifiedMiningSlotReceipt>, ReadonlyInventoryError> {
        let applied = self.observe_applied_slot(id, fields)?;
        Ok(applied.and_then(|(index, revision)| {
            let hand = self.verified_mining_hand()?;
            (index == PLAYER_MENU_HOTBAR_START + usize::from(hand.selected))
                .then_some(VerifiedMiningSlotReceipt { hand, revision })
        }))
    }

    fn observe_applied_slot(
        &mut self,
        id: i32,
        fields: &[u8],
    ) -> Result<Option<(usize, i32)>, ReadonlyInventoryError> {
        let outcome = self.observe_validated(id, fields);
        if outcome.is_err() {
            self.hand_snapshot_current = false;
            self.hand_selection_current = false;
        }
        outcome
    }

    fn observe_validated(
        &mut self,
        id: i32,
        fields: &[u8],
    ) -> Result<Option<(usize, i32)>, ReadonlyInventoryError> {
        use ReadonlyInventoryError::*;
        match decode_readonly(id, fields)? {
            ReadonlyUpdate::Full {
                menu,
                revision,
                slots,
                cursor,
            } => {
                if menu < 0 {
                    return Err(InvalidMenu);
                }
                validate_readonly_revision(None, revision)?;
                if menu != 0 {
                    self.clear();
                    return Ok(None);
                }
                validate_readonly_revision(self.snapshot.as_ref().map(|s| s.revision), revision)?;
                let bytes = slots.iter().flatten().map(|s| s.wire.len()).sum::<usize>()
                    + cursor.as_ref().map_or(0, |s| s.wire.len());
                if bytes > READONLY_BUDGET {
                    return Err(Budget);
                }
                self.snapshot = Some(ReadonlySnapshot {
                    revision,
                    slots: slots
                        .into_iter()
                        .map(|s| s.map(ReadonlyStack::owned))
                        .collect(),
                    cursor: cursor.map(ReadonlyStack::owned),
                    bytes,
                });
                self.hand_snapshot_current = true;
            }
            ReadonlyUpdate::Slot {
                menu,
                revision,
                slot,
                stack,
            } => {
                if menu < 0 {
                    return Err(InvalidMenu);
                }
                validate_readonly_revision(None, revision)?;
                if menu != 0 {
                    self.clear();
                    return Ok(None);
                }
                let index = usize::try_from(slot)
                    .ok()
                    .filter(|i| *i < PLAYER_MENU_SLOTS)
                    .ok_or(Inventory(InventoryError::InvalidSlotCount))?;
                if let Some(snapshot) = self.snapshot.as_mut() {
                    validate_readonly_revision(Some(snapshot.revision), revision)?;
                    replace_readonly_stack(&mut snapshot.slots[index], &mut snapshot.bytes, stack)?;
                    let advanced = revision != snapshot.revision;
                    snapshot.revision = revision;
                    return Ok(advanced.then_some((index, revision)));
                }
            }
            ReadonlyUpdate::Cursor(stack) => {
                if let Some(snapshot) = self.snapshot.as_mut() {
                    replace_readonly_stack(&mut snapshot.cursor, &mut snapshot.bytes, stack)?;
                }
            }
            ReadonlyUpdate::Selected(slot) => {
                self.selected = Some(slot);
                self.hand_selection_current = true;
            }
            ReadonlyUpdate::PlayerSlot(slot, stack) => {
                if let Some(index) = player_inventory_menu_slot(slot)? {
                    if let Some(snapshot) = self.snapshot.as_mut() {
                        // This packet has no menu revision. Apply to the
                        // existing authoritative snapshot in receive order.
                        replace_readonly_stack(
                            &mut snapshot.slots[index],
                            &mut snapshot.bytes,
                            stack,
                        )?;
                    }
                }
            }
        }
        Ok(None)
    }
}

/// The pinned 26.2 item registry assigns wooden/stone picks 941/951.
/// The checksummed stock ToolMaterial sets 59/131 durability; ItemStack
/// removes a broken item rather than leaving a usable stack at its maximum.
/// Accept only exact canonical OptionalItemStack bytes: singleton, default
/// patch, or one positive DAMAGE component added and none removed. The
/// structural receipt parser has already validated the whole source packet.
fn verified_pickaxe(wire: &[u8]) -> Option<(VerifiedMiningTool, u32)> {
    use VerifiedMiningTool::{StonePickaxe, WoodenPickaxe};
    let (tool, max_damage, patch) = match wire {
        [1, 0xad, 7, patch @ ..] => (WoodenPickaxe, 59, patch),
        [1, 0xb7, 7, patch @ ..] => (StonePickaxe, 131, patch),
        _ => return None,
    };
    let damage = match patch {
        [0, 0] => 0,
        [1, 0, 3, value @ 1..=127] => u32::from(*value),
        [1, 0, 3, low @ 128..=255, 1] => 128 + u32::from(*low & 0x7f),
        _ => return None,
    };
    (damage < max_damage).then_some((tool, damage))
}

fn readonly_slot_summary(stack: &Option<StoredStack>) -> ReadonlySlot {
    stack
        .as_ref()
        .map_or_else(ReadonlySlot::default, |stack| ReadonlySlot {
            count: stack.count,
            has_components: stack.has_components,
        })
}

/// Minecraft 26.2 / protocol 776: ClientPacketListener.handleSetPlayerInventory
/// writes the raw index into Inventory.setItem. Inventory.EQUIPMENT_SLOT_MAPPING,
/// InventoryMenu and AbstractContainerMenu.addStandardInventorySlots establish
/// these two index spaces. Verified in Mojang client SHA-1
/// 2dc72797acbc1b63fc16a11c4ac393605f453754, not the EquipmentSlot wire ordinal.
fn player_inventory_menu_slot(index: i32) -> Result<Option<usize>, ReadonlyInventoryError> {
    let menu = match index {
        0..=8 => PLAYER_MENU_HOTBAR_START + index as usize,
        9..=35 => index as usize,
        36..=39 => (44 - index) as usize, // feet, legs, chest, head => 8, 7, 6, 5
        40 => 45,                         // offhand
        41 | 42 => return Ok(None),       // body and saddle are not slots of menu 0
        _ => {
            return Err(ReadonlyInventoryError::Inventory(
                InventoryError::InvalidSlotCount,
            ))
        }
    };
    Ok(Some(menu))
}

fn validate_readonly_revision(
    current: Option<i32>,
    revision: i32,
) -> Result<(), ReadonlyInventoryError> {
    let valid = (0..=MAX_REVISION).contains(&revision)
        && current.is_none_or(|old| ((revision - old) & MAX_REVISION) < (MAX_REVISION + 1) / 2);
    if valid {
        Ok(())
    } else {
        Err(ReadonlyInventoryError::InvalidRevision)
    }
}

fn replace_readonly_stack(
    destination: &mut Option<StoredStack>,
    bytes: &mut usize,
    stack: Option<ReadonlyStack<'_>>,
) -> Result<(), ReadonlyInventoryError> {
    let before = destination.as_ref().map_or(0, |s| s.wire.len());
    let after = stack.as_ref().map_or(0, |s| s.wire.len());
    let next = *bytes - before + after;
    if next > READONLY_BUDGET {
        return Err(ReadonlyInventoryError::Budget);
    }
    *destination = stack.map(ReadonlyStack::owned);
    *bytes = next;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STACK: Option<ItemStack> = Some(ItemStack {
        item_id: 300,
        count: 64,
    });

    const COMPONENT_STACK: &[u8] =
        b"\x01\xbf\x07\x04\x01\x03\x07\x04\x06\x08\0\x01X\x0b\x01\x08\0\x01L\0";

    fn readonly_full(revision: i32) -> Vec<u8> {
        let mut fields = vec![0];
        encode_varint(revision, &mut fields);
        fields.push(46);
        fields.extend([0; 36]);
        fields.extend(COMPONENT_STACK);
        fields.extend([0; 9]);
        fields.push(0);
        fields
    }

    #[test]
    fn scoped_empty_dirt_hand_requires_exact_whole_inventory_authority() {
        let mut inv = ReadonlyInventory::default();
        let mut empty = vec![0, 0, 46];
        empty.extend([0; 47]);
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &empty).unwrap();
        assert!(!inv.scoped_survival_empty_menu());
        inv.observe(CLIENTBOUND_HELD_SLOT, &[1]).unwrap();
        assert!(!inv.scoped_survival_empty_menu());
        inv.observe(CLIENTBOUND_HELD_SLOT, &[0]).unwrap();
        assert!(inv.scoped_survival_empty_menu());
        inv.observe(CLIENTBOUND_CURSOR_ITEM, &[1, 1, 0, 0]).unwrap();
        assert!(!inv.scoped_survival_empty_menu());
        inv.observe(CLIENTBOUND_CURSOR_ITEM, &[0]).unwrap();
        assert!(inv.scoped_survival_empty_menu());
        let mut tool_elsewhere = vec![0, 1, 46, 1, 1, 0, 0];
        tool_elsewhere.extend([0; 46]);
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &tool_elsewhere).unwrap();
        assert!(!inv.scoped_survival_empty_menu());
    }

    #[test]
    fn scoped_survival_hotbar_requires_two_exact_tools_and_explicit_selection() {
        let mut inv = ReadonlyInventory::default();
        let mut full = vec![0, 0, 46];
        full.extend([0; 36]);
        full.extend([1, 0xb7, 7, 0, 0]); // one stone pickaxe, untouched
        full.extend([1, 0xad, 7, 0, 0]); // one wooden pickaxe, untouched
        full.extend([0; 9]); // remaining eight slots and empty cursor
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &full).unwrap();
        assert_eq!(inv.scoped_survival_hotbar_proof(), None);
        inv.observe(CLIENTBOUND_HELD_SLOT, &[0]).unwrap();
        assert_eq!(inv.scoped_survival_hotbar_proof(), Some((0, 0)));
        inv.observe(CLIENTBOUND_HELD_SLOT, &[1]).unwrap();
        assert_eq!(inv.scoped_survival_hotbar_proof(), Some((0, 1)));
        inv.observe(CLIENTBOUND_CURSOR_ITEM, &[1, 1, 0, 0]).unwrap();
        assert_eq!(inv.scoped_survival_hotbar_proof(), None);
        inv.observe(CLIENTBOUND_CURSOR_ITEM, &[0]).unwrap();
        inv.observe(CLIENTBOUND_HELD_SLOT, &[2]).unwrap();
        assert_eq!(inv.scoped_survival_hotbar_proof(), None);
        inv.observe(CLIENTBOUND_HELD_SLOT, &[0]).unwrap();
        inv.observe(CLIENTBOUND_CONTAINER_SLOT, &[0, 1, 0, 37, 1, 0xad, 7, 1, 0, 3, 1]).unwrap();
        assert_eq!(inv.scoped_survival_hotbar_proof(), None); // worn, not an untouched seed
        inv.clear();
        assert_eq!(inv.scoped_survival_hotbar_proof(), None);
    }

    #[test]
    fn readonly_mining_hand_reports_exact_worn_picks_without_converting_inventory() {
        use VerifiedMiningTool::*;
        let mut inv = ReadonlyInventory::default();
        let mut full = vec![0, 1, 46];
        full.extend([0; 36]);
        full.extend([1, 0xb7, 7, 0, 0]); // selected at menu slot 36
        full.extend([0; 10]);
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &full).unwrap();
        assert_eq!(inv.verified_mining_hand(), None); // no inferred selection
        inv.observe(CLIENTBOUND_HELD_SLOT, &[0]).unwrap();
        let tool = |selected, tool, damage| Some(VerifiedMiningHand { selected, tool, damage });
        assert_eq!(inv.verified_mining_hand(), tool(0, StonePickaxe, 0));
        let slot_packet = |revision, slot, stack: &[u8]| {
            let mut fields = vec![0, revision, 0, slot];
            fields.extend(stack);
            fields
        };
        let worn = &[1, 0xb7, 7, 1, 0, 3, 1];
        inv.observe(CLIENTBOUND_CONTAINER_SLOT, &slot_packet(2, 36, worn)).unwrap();
        assert_eq!(inv.verified_mining_hand(), tool(0, StonePickaxe, 1));
        let exact = inv.snapshot.as_ref().unwrap().slots[36].as_ref().unwrap();
        assert_eq!(&*exact.wire, worn);
        inv.observe(CLIENTBOUND_CONTAINER_SLOT, &slot_packet(3, 37, COMPONENT_STACK)).unwrap();
        assert_eq!(inv.verified_mining_hand(), tool(0, StonePickaxe, 1));
        inv.observe(CLIENTBOUND_HELD_SLOT, &[1]).unwrap();
        assert_eq!(inv.verified_mining_hand(), None);
        inv.observe(CLIENTBOUND_HELD_SLOT, &[8]).unwrap();
        assert_eq!(inv.verified_mining_hand(), tool(8, Empty, 0));
        inv.observe(CLIENTBOUND_HELD_SLOT, &[0]).unwrap();
        inv.observe(CLIENTBOUND_CURSOR_ITEM, COMPONENT_STACK).unwrap();
        assert_eq!(inv.verified_mining_hand(), None);
        inv.observe(CLIENTBOUND_CURSOR_ITEM, &[0]).unwrap();

        for (fields, result) in [
            (&[1, 0xad, 7, 1, 0, 3, 58][..], tool(0, WoodenPickaxe, 58)),
            (&[1, 0xad, 7, 1, 0, 3, 59], None),
            (&[1, 0xb7, 7, 1, 0, 3, 0x82, 1], tool(0, StonePickaxe, 130)),
            (&[1, 0xb7, 7, 1, 0, 3, 0x83, 1], None),
            (&[1, 0xb7, 7, 1, 0, 3, 0], None), // noncanonical explicit default
            (&[1, 0xb7, 7, 1, 0, 3, 0x81, 0], None), // overlong encoding
            (&[2, 0xb7, 7, 1, 0, 3, 1], None), // not a singleton
            (&[1, 0xb7, 7, 2, 0, 3, 1, 4], None), // unbreakable changes eligibility
            (&[1, 0xb7, 7, 1, 1, 3, 1, 4], None), // removed patch also ineligible
        ] {
            inv.observe(CLIENTBOUND_CONTAINER_SLOT, &slot_packet(4, 36, fields)).unwrap();
            assert_eq!(inv.verified_mining_hand(), result);
        }
        inv.observe(CLIENTBOUND_CONTAINER_SLOT, &slot_packet(5, 36, worn)).unwrap();
        assert_eq!(inv.verified_mining_hand(), tool(0, StonePickaxe, 1));
        let duplicate = &[1, 0xb7, 7, 2, 0, 3, 1, 3, 2];
        assert!(inv.observe(CLIENTBOUND_CONTAINER_SLOT, &slot_packet(6, 36, duplicate)).is_err());
        assert_eq!(inv.verified_mining_hand(), None); // stored display remains, proof is revoked
        inv.observe(CLIENTBOUND_CONTAINER_SLOT, &slot_packet(6, 36, worn)).unwrap();
        assert_eq!(inv.verified_mining_hand(), None); // partial update can't restore authorization
        inv.clear();
        assert_eq!(inv.verified_mining_hand(), None);
    }

    #[test]
    fn readonly_mining_receipt_fences_only_the_applied_selected_container_slot() {
        use VerifiedMiningTool::StonePickaxe;
        let mut inv = ReadonlyInventory::default();
        let mut full = vec![0, 1, 46];
        full.extend([0; 36]);
        full.extend([1, 0xb7, 7, 0, 0]);
        full.extend([0; 10]);
        let selected_delta = [0, 3, 0, 36, 1, 0xb7, 7, 1, 0, 3, 1];
        assert_eq!(inv.observe_for_mining(CLIENTBOUND_HELD_SLOT, &[0]), Ok(None));
        assert_eq!(inv.observe_for_mining(CLIENTBOUND_CONTAINER_SLOT, &selected_delta), Ok(None));
        assert_eq!(inv.observe_for_mining(CLIENTBOUND_CONTAINER_CONTENT, &full), Ok(None));
        let other_slot = [0, 2, 0, 37, 0];
        assert_eq!(inv.observe_for_mining(CLIENTBOUND_CONTAINER_SLOT, &other_slot), Ok(None));
        assert_eq!(inv.observe_for_mining(CLIENTBOUND_PLAYER_INVENTORY, &[0, 1, 0xb7, 7, 1, 0, 3, 2]), Ok(None));
        assert_eq!(inv.verified_mining_hand().unwrap().damage, 2);
        assert_eq!(
            inv.observe_for_mining(CLIENTBOUND_CONTAINER_SLOT, &selected_delta),
            Ok(Some(VerifiedMiningSlotReceipt {
                hand: VerifiedMiningHand { selected: 0, tool: StonePickaxe, damage: 1 },
                revision: 3,
            })),
        );
        assert_eq!(inv.observe_for_mining(CLIENTBOUND_CONTAINER_SLOT, &selected_delta), Ok(None));
        let stale = [0, 1, 0, 36, 0];
        assert_eq!(
            inv.observe_for_mining(CLIENTBOUND_CONTAINER_SLOT, &stale),
            Err(ReadonlyInventoryError::InvalidRevision),
        );
        assert_eq!(inv.verified_mining_hand(), None);
    }

    #[test]
    fn readonly_empty_hand_requires_current_full_snapshot_and_explicit_selection() {
        use ReadonlyMainHand::*;
        let mut inv = ReadonlyInventory::default();
        assert_eq!(inv.selected_main_hand(), Unknown);
        inv.observe(CLIENTBOUND_CONTAINER_SLOT, &[0, 5, 0, 44, 0]).unwrap();
        inv.observe(CLIENTBOUND_HELD_SLOT, &[8]).unwrap();
        assert_eq!(inv.selected_main_hand(), Unknown); // a partial slot isn't whole authority
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(5)).unwrap();
        assert!(inv.verified_selected_empty()); // Other slot 36 contains a component stack.
        assert_eq!(inv.selected_main_hand(), Empty);
        inv.observe(CLIENTBOUND_HELD_SLOT, &[0]).unwrap();
        assert_eq!(inv.selected_main_hand(), Occupied);
        inv.observe(CLIENTBOUND_CONTAINER_SLOT, &[0, 6, 0, 36, 0]).unwrap();
        assert!(inv.verified_selected_empty());
        inv.observe(CLIENTBOUND_CURSOR_ITEM, COMPONENT_STACK).unwrap();
        assert_eq!(inv.selected_main_hand(), Unknown);
        inv.observe(CLIENTBOUND_CURSOR_ITEM, &[0]).unwrap();
        assert!(inv.verified_selected_empty());
        inv.observe(CLIENTBOUND_PLAYER_INVENTORY, &[0, 1, 1, 0, 0]).unwrap();
        assert_eq!(inv.selected_main_hand(), Occupied);
        inv.observe(CLIENTBOUND_HELD_SLOT, &[8]).unwrap();
        assert!(inv.verified_selected_empty());

        let prior = inv.view();
        assert!(inv.observe(CLIENTBOUND_HELD_SLOT, &[9]).is_err());
        assert_eq!(inv.view(), prior); // Diagnostics still roll back atomically.
        assert_eq!(inv.selected_main_hand(), Unknown);
        inv.observe(CLIENTBOUND_HELD_SLOT, &[8]).unwrap();
        inv.observe(CLIENTBOUND_CONTAINER_SLOT, &[0, 7, 0, 44, 0]).unwrap();
        assert_eq!(inv.selected_main_hand(), Unknown);
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(8)).unwrap();
        assert!(inv.verified_selected_empty());

        assert!(inv.observe(CLIENTBOUND_CONTAINER_SLOT, &[0, 7, 0, 44, 0]).is_err());
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(9)).unwrap();
        assert_eq!(inv.selected_main_hand(), Unknown);
        inv.observe(CLIENTBOUND_HELD_SLOT, &[8]).unwrap();
        assert!(inv.verified_selected_empty());
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &[2, 0, 1, 0, 0]).unwrap();
        assert_eq!(inv.selected_main_hand(), Unknown);
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(10)).unwrap();
        assert_eq!(inv.selected_main_hand(), Unknown); // Foreign menu clears both proofs.
        inv.observe(CLIENTBOUND_HELD_SLOT, &[8]).unwrap();
        assert!(inv.verified_selected_empty());
        inv.clear();
        assert_eq!(inv.selected_main_hand(), Unknown);
    }

    #[test]
    fn readonly_snapshot_keeps_exact_patch_and_count_without_editable_conversion() {
        let mut inv = ReadonlyInventory::default();
        assert!(inv.view().is_none());
        inv.observe(CLIENTBOUND_HELD_SLOT, &[8]).unwrap();
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(0x7fff))
            .unwrap();
        assert_eq!(
            inv.view(),
            Some(ReadonlyInventoryView {
                revision: 0x7fff,
                occupied_slots: 1,
                component_slots: 1,
                total_items: 1,
                selected_hotbar: Some(8),
                hotbar: std::array::from_fn(|slot| if slot == 0 {
                    ReadonlySlot {
                        count: 1,
                        has_components: true,
                    }
                } else {
                    ReadonlySlot::default()
                }),
                equipment: [ReadonlySlot::default(); READONLY_EQUIPMENT_SIZE],
                cursor_count: 0,
                cursor_has_components: false,
            })
        );
        let mut stack = COMPONENT_STACK.to_vec();
        stack[0] = 2;
        let mut slot = vec![0, 0, 0, 36]; // Revision wraps to zero.
        slot.extend(&stack);
        inv.observe(CLIENTBOUND_CONTAINER_SLOT, &slot).unwrap();
        inv.observe(CLIENTBOUND_CURSOR_ITEM, COMPONENT_STACK)
            .unwrap();
        let snapshot = inv.snapshot.as_ref().unwrap();
        assert_eq!(&*snapshot.slots[36].as_ref().unwrap().wire, &stack);
        assert_eq!(&*snapshot.cursor.as_ref().unwrap().wire, COMPONENT_STACK);
        assert_eq!(inv.view().unwrap().total_items, 2);
        assert_eq!(inv.view().unwrap().cursor_count, 1);
        assert!(inv.view().unwrap().cursor_has_components);
        assert_eq!(
            decode_clientbound(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(0)),
            Err(InventoryError::UnsupportedComponents)
        );
    }

    #[test]
    fn readonly_hotbar_tracks_positions_even_when_aggregate_and_revision_are_unchanged() {
        let mut inv = ReadonlyInventory::default();
        let mut fields = vec![0, 7, 46];
        fields.extend([0; 35]);
        fields.extend([9, 1, 0, 0]); // Player menu slot 35 is not hotbar.
        fields.extend(COMPONENT_STACK); // Slot 36 (key 1).
        fields.extend([3, 1, 0, 0]); // Slot 37 (key 2).
        fields.extend([0; 7]);
        fields.extend(COMPONENT_STACK); // Slot 45 is offhand, not hotbar.
        fields.push(0); // Independent cursor.
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &fields).unwrap();
        inv.observe(CLIENTBOUND_HELD_SLOT, &[8]).unwrap();
        let first = inv.view().unwrap();
        assert_eq!(first.selected_hotbar, Some(8));
        assert_eq!(
            first.hotbar[0],
            ReadonlySlot {
                count: 1,
                has_components: true
            }
        );
        assert_eq!(
            first.hotbar[1],
            ReadonlySlot {
                count: 3,
                has_components: false
            }
        );
        assert_eq!(first.hotbar[8], ReadonlySlot::default());
        assert_eq!(first.occupied_slots, 4);
        assert_eq!(first.total_items, 14);

        let start = 3 + 35 + 4;
        let end = start + COMPONENT_STACK.len() + 4;
        fields.splice(
            start..end,
            [3, 1, 0, 0]
                .into_iter()
                .chain(COMPONENT_STACK.iter().copied()),
        );
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &fields).unwrap();
        let after = inv.view().unwrap();
        assert_ne!(first, after);
        let mut expected = first;
        expected.hotbar.swap(0, 1);
        assert_eq!(after, expected);

        // Dedicated player-slot hotbar corrections preserve the menu revision.
        inv.observe(CLIENTBOUND_PLAYER_INVENTORY, &[8, 4, 1, 0, 0])
            .unwrap();
        let next = inv.view().unwrap();
        assert_eq!(next.revision, 7);
        assert_eq!(
            next.hotbar[8],
            ReadonlySlot {
                count: 4,
                has_components: false
            }
        );
        assert_eq!(
            &*inv.snapshot.as_ref().unwrap().slots[37]
                .as_ref()
                .unwrap()
                .wire,
            COMPONENT_STACK
        );
    }

    #[test]
    fn readonly_dedicated_slots_follow_776_player_menu_layout_without_advancing_revision() {
        let ids = [
            (0, 36),
            (8, 44),
            (9, 9),
            (35, 35),
            (36, 8),
            (37, 7),
            (38, 6),
            (39, 5),
            (40, 45),
        ];
        let mut inv = ReadonlyInventory::default();
        inv.observe(CLIENTBOUND_HELD_SLOT, &[2]).unwrap();
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(21))
            .unwrap();
        for (index, menu) in ids {
            let mut update = vec![index];
            let mut stack = COMPONENT_STACK.to_vec();
            stack[0] = index + 1;
            update.extend(&stack);
            inv.observe(CLIENTBOUND_PLAYER_INVENTORY, &update).unwrap();
            let stored = inv.snapshot.as_ref().unwrap().slots[menu].as_ref().unwrap();
            assert_eq!(&*stored.wire, &stack);
        }
        let view = inv.view().unwrap();
        assert_eq!(view.revision, 21);
        assert_eq!(view.selected_hotbar, Some(2));
        assert_eq!(view.occupied_slots, 9);
        assert_eq!(view.hotbar[0].count, 1);
        assert_eq!(view.hotbar[8].count, 9);
        assert_eq!(view.equipment.map(|s| s.count), [40, 39, 38, 37, 41]);
        assert!(view.equipment.iter().all(|s| s.has_components));
        for index in [41, 42] {
            inv.observe(CLIENTBOUND_PLAYER_INVENTORY, &[index, 1, 1, 0, 0])
                .unwrap();
        }
        assert_eq!(inv.view(), Some(view), "no menu slots for body or saddle");
        assert_eq!(
            inv.observe(CLIENTBOUND_PLAYER_INVENTORY, &[43, 0]),
            Err(ReadonlyInventoryError::Inventory(
                InventoryError::InvalidSlotCount
            ))
        );
        assert!(inv
            .observe(CLIENTBOUND_PLAYER_INVENTORY, &[40, 1, 1, 1, 0, 1])
            .is_err());
        assert_eq!(
            inv.view(),
            Some(view),
            "invalid slot or unknown patch cannot change the snapshot"
        );
        inv.observe(CLIENTBOUND_PLAYER_INVENTORY, &[40, 0]).unwrap();
        assert_eq!(inv.view().unwrap().equipment[4], ReadonlySlot::default());
        assert_eq!(inv.view().unwrap().revision, 21);
    }

    #[test]
    fn invalid_readonly_updates_are_atomic_and_foreign_menu_hides_view() {
        let mut inv = ReadonlyInventory::default();
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(5))
            .unwrap();
        let prior = inv.view();
        let mut malformed = readonly_full(6);
        // The full payload is otherwise correct, but cursor uses an unknown
        // un-delimited component. A preceding valid slot cannot be committed.
        malformed.pop();
        malformed.extend([1, 1, 1, 0, 1]);
        assert_eq!(
            inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &malformed),
            Err(ReadonlyInventoryError::Stack(
                StackReceiptError::UnsupportedComponents
            ))
        );
        assert_eq!(
            inv.observe(CLIENTBOUND_CONTAINER_SLOT, &[0, 4, 0, 36, 0]),
            Err(ReadonlyInventoryError::InvalidRevision)
        );
        assert_eq!(
            inv.observe(CLIENTBOUND_CONTAINER_SLOT, &[0, 6, 0, 46, 0]),
            Err(ReadonlyInventoryError::Inventory(
                InventoryError::InvalidSlotCount
            ))
        );
        assert_eq!(
            inv.observe(CLIENTBOUND_CURSOR_ITEM, &[0, 0]),
            Err(ReadonlyInventoryError::Inventory(
                InventoryError::TrailingBytes
            ))
        );
        assert_eq!(inv.view(), prior);
        assert_eq!(
            &*inv.snapshot.as_ref().unwrap().slots[36]
                .as_ref()
                .unwrap()
                .wire,
            COMPONENT_STACK
        );
        assert_eq!(
            inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &[2, 0, 1, 0, 0]),
            Ok(())
        );
        assert!(inv.view().is_none());
    }

    #[test]
    fn incremental_packets_cannot_outgrow_the_readonly_budget() {
        let mut inv = ReadonlyInventory::default();
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(1))
            .unwrap();
        let large_name = 14_000_u16;
        let large = large_name.to_be_bytes();
        for index in 0..5 {
            let mut slot = vec![0, 1, 0, index, 1, 1, 1, 0, 6, 8, large[0], large[1]];
            slot.resize(slot.len() + usize::from(large_name), b'x');
            let before = inv.view();
            let result = inv.observe(CLIENTBOUND_CONTAINER_SLOT, &slot);
            if index < 4 {
                assert_eq!(result, Ok(()));
            } else {
                assert_eq!(result, Err(ReadonlyInventoryError::Budget));
                assert_eq!(inv.view(), before);
                assert!(inv.snapshot.as_ref().unwrap().slots[usize::from(index)].is_none());
            }
        }
        inv.clear();
        assert!(inv.view().is_none());
    }

    #[test]
    fn receipt_preserves_exact_supported_component_bytes_and_stops_before_next_field() {
        const STACK: &[u8] =
            b"\x01\xbf\x07\x04\x01\x03\x07\x04\x06\x08\0\x01X\x0b\x01\x08\0\x01L\0";
        let mut input = STACK.to_vec();
        input.extend([0xff, 0x04]);
        assert_eq!(validate_received_stack_prefix(&input), Ok(STACK));
        for end in 0..STACK.len() {
            assert_eq!(
                validate_received_stack_prefix(&STACK[..end]),
                Err(StackReceiptError::Incomplete)
            );
        }
        // Same valid component stack cannot become the sendable, component-free
        // ItemStack representation used by the existing gameplay fixtures.
        assert_eq!(
            decode_clientbound(CLIENTBOUND_CURSOR_ITEM, STACK),
            Err(InventoryError::UnsupportedComponents)
        );
        let mut content = vec![0, 1, 2, 0];
        content.extend(STACK);
        content.push(0);
        assert_eq!(
            decode_clientbound(CLIENTBOUND_CONTAINER_CONTENT, &content),
            Err(InventoryError::UnsupportedComponents)
        );
    }

    #[test]
    fn stock_dyed_leather_receipt_is_bounded_exact_and_readonly() {
        // Mojang 26.2 SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754,
        // leather_helmet_dyed recipe + DyeColor.RED and DyedItemColor.applyDyes.
        // Fresh leather helmet 982, one dye, 0x00b02e26.
        const HELMET: &[u8] = &[1, 0xd6, 7, 1, 0, 44, 0, 0xb0, 0x2e, 0x26];
        let mut tagged = HELMET.to_vec();
        tagged.extend([0x5a, 0xff]);
        assert_eq!(validate_received_stack_prefix(&tagged), Ok(HELMET));
        for end in 0..HELMET.len() {
            assert_eq!(
                validate_received_stack_prefix(&HELMET[..end]),
                Err(StackReceiptError::Incomplete)
            );
        }
        assert_eq!(
            decode_clientbound(CLIENTBOUND_CURSOR_ITEM, HELMET),
            Err(InventoryError::UnsupportedComponents)
        );

        let mut inventory = ReadonlyInventory::default();
        inventory
            .observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(5))
            .unwrap();
        let mut correction = vec![39]; // Dedicated player inventory raw head slot.
        correction.extend(HELMET);
        inventory
            .observe(CLIENTBOUND_PLAYER_INVENTORY, &correction)
            .unwrap();
        let prior = inventory.view().unwrap();
        assert_eq!(
            prior.equipment[0],
            ReadonlySlot {
                count: 1,
                has_components: true
            }
        );
        assert_eq!(prior.revision, 5);
        correction[7] = 0xff;
        assert_eq!(
            inventory.observe(CLIENTBOUND_PLAYER_INVENTORY, &correction),
            Err(ReadonlyInventoryError::Stack(
                StackReceiptError::InvalidDyedColor
            ))
        );
        assert_eq!(inventory.view(), Some(prior));
        assert_eq!(
            &*inventory.snapshot.as_ref().unwrap().slots[5]
                .as_ref()
                .unwrap()
                .wire,
            HELMET
        );
    }

    const HEALING_POTION: &[u8] = &[1, 0xfe, 8, 1, 0, 51, 1, 24, 0, 0, 0];

    #[test]
    fn receipt_preserves_stock_healing_potion_and_bounded_custom_effect_grammar() {
        // Synthetic stack wrapper, actual Brewing 26.2 output type and preset.
        let mut with_tail = HEALING_POTION.to_vec();
        with_tail.extend([0x5a, 0xff]);
        assert_eq!(
            validate_received_stack_prefix(&with_tail),
            Ok(HEALING_POTION)
        );
        for end in 0..HEALING_POTION.len() {
            assert_eq!(
                validate_received_stack_prefix(&HEALING_POTION[..end]),
                Err(StackReceiptError::Incomplete)
            );
        }
        assert_eq!(
            decode_clientbound(CLIENTBOUND_CURSOR_ITEM, HEALING_POTION),
            Err(InventoryError::UnsupportedComponents)
        );

        let custom = [
            1, 0xfe, 8, 1, 0, 51, // One PotionContents addition.
            1, 0, // Explicit potion ref zero is water, not an absent optional.
            1, 0, 0x11, 0x22, 0x33, // Explicit fixed-width custom RGB.
            1, 39, // One custom effect of known type 39.
            2, 0xff, 0xff, 0xff, 0xff, 0x0f, 0, 1, 0,
            1, // Amplifier 2, duration -1; hidden Details present.
            1, 60, 1, 0, 1, 0, // Nested amplifier 1/duration 60; no additional effect holder.
            1, 3, b'R', b'a', b'w', // Optional UTF8 name, never displayed.
        ];
        assert_eq!(
            validate_received_stack_prefix(&custom),
            Ok(custom.as_slice())
        );
        let mut inventory = ReadonlyInventory::default();
        inventory
            .observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(1))
            .unwrap();
        let mut packet = vec![0, 2, 0, 36];
        packet.extend(custom);
        inventory
            .observe(CLIENTBOUND_CONTAINER_SLOT, &packet)
            .unwrap();
        assert_eq!(
            inventory.view().unwrap().hotbar[0],
            ReadonlySlot {
                count: 1,
                has_components: true
            }
        );
        assert_eq!(
            &*inventory.snapshot.as_ref().unwrap().slots[36]
                .as_ref()
                .unwrap()
                .wire,
            &custom
        );
    }

    #[test]
    fn malformed_potion_receipts_never_apply_and_cannot_exceed_work_caps() {
        use StackReceiptError::*;
        let mut inventory = ReadonlyInventory::default();
        inventory
            .observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(1))
            .unwrap();
        let prior = inventory.view();
        let mut deep = vec![0, 0, 1, 0];
        for _ in 0..MAX_POTION_EFFECT_DETAIL_LEVELS {
            deep.extend([0, 1, 0, 0, 0, 1]);
        }
        for (fields, error) in [
            (&[2][..], InvalidPotionBoolean),
            (&[1, 46], InvalidPotionReference),
            (&[0, 1, 0, 1, 2], Incomplete),
            (&[0, 0, 33], InvalidPotionEffectCount),
            (&[0, 0, 1, 40], InvalidPotionEffectReference),
            (&[0, 0, 1, 3, 0x80, 2], InvalidPotionAmplifier),
            (&[0, 0, 1, 3, 0, 1, 0, 0, 2], InvalidPotionBoolean),
            (&[0, 0, 0, 1, 0x81, 8], InvalidPotionName),
            (&[0, 0, 0, 1, 1, 0xff], InvalidPotionName),
            (&deep, PotionEffectDepth),
        ] {
            let mut packet = vec![0, 2, 0, 36, 1, 0xfe, 8, 1, 0, 51];
            packet.extend(fields);
            assert_eq!(
                inventory.observe(CLIENTBOUND_CONTAINER_SLOT, &packet),
                Err(ReadonlyInventoryError::Stack(error))
            );
            assert_eq!(inventory.view(), prior);
        }
    }

    #[test]
    fn anvil_repair_cost_receipt_is_exact_nonnegative_and_does_not_enable_edits() {
        // Iron sword with a repaired damage value, one enchantment and the
        // prior-work cost 3 emitted by the stock 2 * previous + 1 rule.
        const SWORD: &[u8] = &[1, 0xbf, 7, 3, 0, 3, 7, 13, 1, 0, 2, 19, 3];
        let mut tagged = SWORD.to_vec();
        tagged.push(0x5a);
        assert_eq!(validate_received_stack_prefix(&tagged), Ok(SWORD));
        assert_eq!(
            validate_received_stack_prefix(&SWORD[..SWORD.len() - 1]),
            Err(StackReceiptError::Incomplete)
        );
        assert_eq!(
            decode_clientbound(CLIENTBOUND_CURSOR_ITEM, SWORD),
            Err(InventoryError::UnsupportedComponents)
        );
        assert_eq!(
            validate_received_stack_prefix(&[1, 1, 1, 0, 19, 0]),
            Ok(&[1, 1, 1, 0, 19, 0][..])
        );
        let high = [1, 1, 1, 0, 19, 0xff, 0xff, 0xff, 0xff, 0x07];
        assert_eq!(validate_received_stack_prefix(&high), Ok(high.as_slice()));

        let mut inventory = ReadonlyInventory::default();
        inventory
            .observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(4))
            .unwrap();
        let mut update = vec![0, 5, 0, 36];
        update.extend(SWORD);
        inventory
            .observe(CLIENTBOUND_CONTAINER_SLOT, &update)
            .unwrap();
        let prior = inventory.view().unwrap();
        assert_eq!(prior.revision, 5);
        assert_eq!(
            prior.hotbar[0],
            ReadonlySlot {
                count: 1,
                has_components: true
            }
        );
        let invalid = [0, 6, 0, 36, 1, 1, 1, 0, 19, 0xff, 0xff, 0xff, 0xff, 0x0f];
        assert_eq!(
            inventory.observe(CLIENTBOUND_CONTAINER_SLOT, &invalid),
            Err(ReadonlyInventoryError::Stack(
                StackReceiptError::InvalidRepairCost
            ))
        );
        assert_eq!(inventory.view(), Some(prior));
        assert_eq!(
            &*inventory.snapshot.as_ref().unwrap().slots[36]
                .as_ref()
                .unwrap()
                .wire,
            SWORD
        );
    }

    #[test]
    fn enchantment_receipts_keep_exact_weapon_and_book_bytes_without_authorizing_editable_stacks() {
        // Synthetic dynamic registry refs; these are not universal raw IDs
        // for named enchantments. Item IDs: iron_sword 959, enchanted_book 1274.
        const SWORD: &[u8] = &[1, 0xbf, 7, 2, 1, 3, 7, 13, 2, 0, 3, 0x80, 1, 2, 0];
        const BOOK: &[u8] = &[1, 0xfa, 9, 1, 0, 42, 2, 0, 1, 0xff, 0x1f, 0xff, 1];
        for stack in [SWORD, BOOK] {
            let mut fields = stack.to_vec();
            fields.extend([0xff, 0x7b]);
            assert_eq!(validate_received_stack_prefix(&fields), Ok(stack));
            for end in 0..stack.len() {
                assert_eq!(
                    validate_received_stack_prefix(&stack[..end]),
                    Err(StackReceiptError::Incomplete),
                    "prefix {end}"
                );
            }
            assert_eq!(
                decode_clientbound(CLIENTBOUND_CURSOR_ITEM, stack),
                Err(InventoryError::UnsupportedComponents)
            );
        }
        let mut inv = ReadonlyInventory::default();
        let mut fields = vec![0, 2, 46];
        fields.extend([0; 36]);
        fields.extend(SWORD);
        fields.extend([0; 9]);
        fields.extend(BOOK);
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &fields).unwrap();
        let view = inv.view().unwrap();
        assert_eq!(
            view.hotbar[0],
            ReadonlySlot {
                count: 1,
                has_components: true
            }
        );
        assert_eq!(view.cursor_count, 1);
        assert!(view.cursor_has_components);
        let snapshot = inv.snapshot.as_ref().unwrap();
        assert_eq!(&*snapshot.slots[36].as_ref().unwrap().wire, SWORD);
        assert_eq!(&*snapshot.cursor.as_ref().unwrap().wire, BOOK);
    }

    #[test]
    fn malformed_or_unverified_enchantment_maps_fail_without_advancing_inventory() {
        use StackReceiptError::*;
        let mut inv = ReadonlyInventory::default();
        inv.observe(CLIENTBOUND_CONTAINER_CONTENT, &readonly_full(2))
            .unwrap();
        let prior = inv.view();
        for (fields, error) in [
            (&[65][..], InvalidEnchantmentCount),
            (&[1, 0x80, 0x20, 1], InvalidEnchantmentReference),
            (&[1, 0, 0], InvalidEnchantmentLevel),
            (&[1, 0, 0x80, 2], InvalidEnchantmentLevel),
            (&[2, 1, 2, 1, 1], DuplicateEnchantment),
            (
                &[1, 0xff, 0xff, 0xff, 0xff, 0x0f, 1],
                InvalidEnchantmentReference,
            ),
            (
                &[1, 1, 0xff, 0xff, 0xff, 0xff, 0x0f],
                InvalidEnchantmentLevel,
            ),
            (&[0xff, 0xff, 0xff, 0xff, 0x0f], InvalidEnchantmentCount),
        ] {
            let mut packet = vec![0, 3, 0, 36, 1, 1, 1, 0, 13];
            packet.extend(fields);
            assert_eq!(
                inv.observe(CLIENTBOUND_CONTAINER_SLOT, &packet),
                Err(ReadonlyInventoryError::Stack(error))
            );
            assert_eq!(inv.view(), prior);
        }
        assert_eq!(
            &*inv.snapshot.as_ref().unwrap().slots[36]
                .as_ref()
                .unwrap()
                .wire,
            COMPONENT_STACK
        );
    }

    #[test]
    fn unknown_additions_and_invalid_removals_never_desynchronize() {
        use StackReceiptError::*;
        let cases: &[(&[u8], StackReceiptError)] = &[
            (&[1, 1, 1, 0, 1, 0xff], UnsupportedComponents),
            (&[1, 1, 1, 0, 111], InvalidComponentId),
            (&[1, 1, 0, 1, 111], InvalidComponentId),
            (&[1, 1, 0, 2, 110, 110], DuplicateComponent),
            (&[1, 1, 1, 1, 4, 4], DuplicateComponent),
            (&[1, 1, 2, 0, 4, 4], DuplicateComponent),
            (&[1, 1, 111, 1], InvalidComponentCount),
            (
                &[1, 1, 1, 0, 3, 0xff, 0xff, 0xff, 0xff, 0x0f],
                InvalidDamage,
            ),
            (&[1, 1, 1, 0, 11, 0x81, 0x02], InvalidLoreCount),
            (&[1, 1, 1, 0, 6, 8, 0, 1, 0xff], InvalidText),
        ];
        for &(bytes, expected) in cases {
            assert_eq!(validate_received_stack_prefix(bytes), Err(expected));
        }
        assert_eq!(
            validate_received_stack_prefix(&[1, 1, 0, 2, 110, 0, 99]),
            Ok(&[1, 1, 0, 2, 110, 0][..])
        );
        // Exactly 256 lore strings is legal, but a single over-limit text is not.
        let mut lore = vec![1, 1, 1, 0, 11, 0x80, 2];
        for _ in 0..256 {
            lore.extend([8, 0, 0]);
        }
        assert_eq!(validate_received_stack_prefix(&lore), Ok(lore.as_slice()));
        let mut large = vec![1, 1, 1, 0, 6, 8, 0x40, 0];
        large.resize(8 + MAX_TEXT_BYTES, b'x');
        assert_eq!(validate_received_stack_prefix(&large), Err(InvalidText));
    }

    #[test]
    fn decodes_exact_full_content_and_optional_stacks() {
        assert_eq!(
            decode_clientbound(0x12, &[0, 0x81, 1, 2, 0, 64, 0xac, 2, 0, 0, 1, 1, 0, 0]),
            Ok(InventoryPacket::Content {
                container_id: 0,
                state_id: 129,
                slots: vec![None, STACK],
                carried: Some(ItemStack {
                    item_id: 1,
                    count: 1
                }),
            })
        );
        assert_eq!(
            decode_clientbound(0x12, &[0, 0, 0, 0]),
            Ok(InventoryPacket::Content {
                container_id: 0,
                state_id: 0,
                slots: vec![],
                carried: None
            })
        );
        assert_eq!(
            decode_clientbound(0x60, &[0xff, 0xff, 0xff, 0xff, 0x0f]),
            Ok(InventoryPacket::Cursor(None))
        );
    }

    #[test]
    fn decodes_exact_slot_hotbar_and_player_inventory_preserving_signed_values() {
        assert_eq!(
            decode_clientbound(0x14, &[0xff, 0xff, 0xff, 0xff, 0x0f, 7, 0xff, 0xff, 0]),
            Ok(InventoryPacket::Slot {
                container_id: -1,
                state_id: 7,
                slot: -1,
                stack: None
            })
        );
        assert_eq!(
            decode_clientbound(
                0x14,
                &[0xfe, 0xff, 0xff, 0xff, 0x0f, 8, 0xff, 0xfe, 64, 0xac, 2, 0, 0]
            ),
            Ok(InventoryPacket::Slot {
                container_id: -2,
                state_id: 8,
                slot: -2,
                stack: STACK
            })
        );
        assert_eq!(
            decode_clientbound(0x69, &[8]),
            Ok(InventoryPacket::HeldSlot(8))
        );
        assert_eq!(
            decode_clientbound(0x6c, &[0xac, 2, 64, 0xac, 2, 0, 0]),
            Ok(InventoryPacket::PlayerInventory {
                slot: 300,
                stack: STACK
            })
        );
    }

    #[test]
    fn encodes_exact_creative_slot_and_select_packets() {
        assert_eq!(encode_select_hotbar(8), Ok((0x35, vec![0, 8])));
        assert_eq!(
            encode_creative_slot(-1, STACK),
            Ok((0x38, vec![0xff, 0xff, 64, 0xac, 2, 0, 0]))
        );
        assert_eq!(encode_creative_slot(45, None), Ok((0x38, vec![0, 45, 0])));
        for invalid in [-2, 0, 46, i16::MAX] {
            assert_eq!(
                encode_creative_slot(invalid, None),
                Err(InventoryError::InvalidCreativeSlot)
            );
        }
        for count in [0, MAX_STACK_COUNT + 1] {
            assert_eq!(
                encode_creative_slot(1, Some(ItemStack { item_id: 1, count })),
                Err(InventoryError::InvalidStackCount)
            );
        }
        for item_id in [0, i32::MAX as u32 + 1] {
            assert_eq!(
                encode_creative_slot(1, Some(ItemStack { item_id, count: 1 })),
                Err(InventoryError::InvalidItemId)
            );
        }
        assert_eq!(
            encode_select_hotbar(9),
            Err(InventoryError::InvalidHotbarSlot)
        );
    }

    #[test]
    fn rejects_components_bad_lengths_and_unrelated_ids() {
        for fields in [[1, 1, 1, 0], [1, 1, 0, 1]] {
            assert_eq!(
                decode_clientbound(0x60, &fields),
                Err(InventoryError::UnsupportedComponents)
            );
        }
        assert_eq!(
            decode_clientbound(0x60, &[100]),
            Err(InventoryError::InvalidStackCount)
        );
        assert_eq!(
            decode_clientbound(0x60, &[1, 0, 0, 0]),
            Err(InventoryError::InvalidItemId)
        );
        assert_eq!(
            decode_clientbound(0x60, &[1, 1, 0]),
            Err(InventoryError::Incomplete)
        );
        assert_eq!(
            decode_clientbound(0x12, &[0, 0, 0x81, 1]),
            Err(InventoryError::InvalidSlotCount)
        );
        assert_eq!(
            decode_clientbound(0x12, &[0, 0, 0xff, 0xff, 0xff, 0xff, 0x0f]),
            Err(InventoryError::InvalidSlotCount)
        );
        assert_eq!(
            decode_clientbound(0x12, &[0, 0, 1, 0]),
            Err(InventoryError::Incomplete)
        );
        assert_eq!(
            decode_clientbound(0x14, &[0, 0, 0]),
            Err(InventoryError::Incomplete)
        );
        assert_eq!(
            decode_clientbound(0x69, &[9]),
            Err(InventoryError::InvalidHotbarSlot)
        );
        assert_eq!(
            decode_clientbound(0x69, &[0, 0]),
            Err(InventoryError::TrailingBytes)
        );
        assert_eq!(
            decode_clientbound(0x69, &[0x80; 5]),
            Err(InventoryError::InvalidVarInt)
        );
        assert_eq!(
            decode_clientbound(0x12, &[0; MAX_PAYLOAD_BYTES + 1]),
            Err(InventoryError::PayloadTooLarge)
        );
        assert_eq!(
            decode_clientbound(0x35, &[0, 0]),
            Err(InventoryError::UnsupportedPacket(0x35))
        );
    }
}
