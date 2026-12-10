//! Bounded Java 26.2 / protocol 776 crafting fixture wire formats.
//! IDs and fields: mc26-data v0.262.2 packets.json, packet_schema.json and
//! registries.json; cross-checked with Mojang's checksum-verified 26.2 client.
//! Server inventory Content/Slot packets remain the only result authority.
use crate::{
    inventory_wire::MAX_STACK_COUNT,
    network_nbt::{self, NbtError, NetworkNbt},
    protocol::{decode_varint, encode_varint, DecodeError},
};

pub(crate) const SERVERBOUND_CLOSE_CRAFT_MENU: i32 = 0x13;
pub const SERVERBOUND_PLACE_RECIPE: i32 = 0x27;
pub const CLIENTBOUND_OPEN_SCREEN: i32 = 0x3b;
pub const CLIENTBOUND_PLACE_GHOST_RECIPE: i32 = 0x3f;
pub const CRAFTING_TABLE_MENU_ID: i32 = 12;
const MENU_ID_LIMIT: i32 = 25;
const ITEM_ID_LIMIT: i32 = 1537;
const MAX_CLIENTBOUND_BYTES: usize = 64 * 1024;
const MAX_INGREDIENTS: usize = 9;

#[derive(Debug, PartialEq, Eq)]
pub enum CraftingWireError {
    Truncated,
    MalformedVarInt,
    PacketTooLarge,
    InvalidContainerId(i32),
    InvalidDisplayId(i32),
    InvalidMenuId(i32),
    InvalidRecipeSize,
    UnsupportedRecipeDisplay(i32),
    UnsupportedSlotDisplay(i32),
    InvalidItemId(i32),
    InvalidStackCount(i32),
    UnsupportedComponents,
    InvalidTitle(NbtError),
    TrailingBytes,
}

#[derive(Debug, PartialEq, Eq)]
pub struct OpenScreen<'a> {
    pub container_id: i32,
    pub menu_id: i32,
    /// Structurally validated network NBT, not rendered or interpreted as text.
    pub title: NetworkNbt<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeGeometry {
    Shapeless,
    Shaped { width: u8, height: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotDisplay {
    Empty,
    Item { item_id: u32 },
    Stack { item_id: u32, count: u32 },
}

#[derive(Debug, PartialEq, Eq)]
pub struct GhostRecipe {
    pub container_id: i32,
    pub geometry: RecipeGeometry,
    pub ingredients: Vec<SlotDisplay>,
    pub result: SlotDisplay,
    pub crafting_station: SlotDisplay,
}

/// One standard Java 26.2 Close Container, only for an already-owned
/// positive fixture menu ID. Verified via the pinned protocol-776 registry.
pub(crate) fn encode_close_owned_craft_menu(container_id: i32) -> Result<(i32, Vec<u8>), CraftingWireError> {
    if !(1..=100).contains(&container_id) {
        return Err(CraftingWireError::InvalidContainerId(container_id));
    }
    let mut fields = Vec::with_capacity(1);
    encode_varint(container_id, &mut fields);
    Ok((SERVERBOUND_CLOSE_CRAFT_MENU, fields))
}

/// Ask the server to place one recipe. The supplied display index is scoped
/// to the server's Recipe Book, not a static recipe identifier or a result.
pub fn encode_place_recipe_once(
    container_id: i32,
    display_id: i32,
) -> Result<(i32, Vec<u8>), CraftingWireError> {
    if container_id < 0 {
        return Err(CraftingWireError::InvalidContainerId(container_id));
    }
    if display_id < 0 {
        return Err(CraftingWireError::InvalidDisplayId(display_id));
    }
    let mut body = Vec::with_capacity(11);
    encode_varint(container_id, &mut body);
    encode_varint(display_id, &mut body);
    body.push(0); // useMaxItems: false
    Ok((SERVERBOUND_PLACE_RECIPE, body))
}

/// Payload only, after transport framing and packet ID are removed.
pub fn decode_open_screen(payload: &[u8]) -> Result<OpenScreen<'_>, CraftingWireError> {
    let mut r = Reader::new(payload)?;
    let container_id = r.container_id()?;
    if container_id == 0 {
        // Container zero belongs to the persistent player menu, not Open Screen.
        return Err(CraftingWireError::InvalidContainerId(container_id));
    }
    let menu_id = r.varint()?;
    if !(0..MENU_ID_LIMIT).contains(&menu_id) {
        return Err(CraftingWireError::InvalidMenuId(menu_id));
    }
    let (title, used) = network_nbt::decode_prefix(r.0).map_err(CraftingWireError::InvalidTitle)?;
    r.take(used)?;
    r.finish()?;
    Ok(OpenScreen { container_id, menu_id, title })
}

/// Decode just the plain shaped/shapeless ghost recipes needed by local
/// fixtures. Complex displays fail explicitly; nothing is added to inventory.
/// A ghost response carries no RecipeDisplayId and is not a success indication.
pub fn decode_ghost_recipe(payload: &[u8]) -> Result<GhostRecipe, CraftingWireError> {
    let mut r = Reader::new(payload)?;
    let container_id = r.container_id()?;
    let geometry = match r.varint()? {
        0 => RecipeGeometry::Shapeless,
        1 => RecipeGeometry::Shaped { width: r.grid_edge()?, height: r.grid_edge()? },
        id => return Err(CraftingWireError::UnsupportedRecipeDisplay(id)),
    };
    let count = usize::try_from(r.varint()?)
        .ok()
        .filter(|count| (1..=MAX_INGREDIENTS).contains(count))
        .ok_or(CraftingWireError::InvalidRecipeSize)?;
    if let RecipeGeometry::Shaped { width, height } = geometry {
        if count != usize::from(width) * usize::from(height) {
            return Err(CraftingWireError::InvalidRecipeSize);
        }
    }
    if r.0.len() < count + 2 {
        return Err(CraftingWireError::Truncated);
    }
    let mut ingredients = Vec::with_capacity(count);
    for _ in 0..count {
        ingredients.push(r.slot_display()?);
    }
    let result = r.slot_display()?;
    let crafting_station = r.slot_display()?;
    r.finish()?;
    Ok(GhostRecipe { container_id, geometry, ingredients, result, crafting_station })
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Result<Self, CraftingWireError> {
        if bytes.len() > MAX_CLIENTBOUND_BYTES {
            return Err(CraftingWireError::PacketTooLarge);
        }
        Ok(Self(bytes))
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], CraftingWireError> {
        if count > self.0.len() {
            return Err(CraftingWireError::Truncated);
        }
        let (field, rest) = self.0.split_at(count);
        self.0 = rest;
        Ok(field)
    }

    fn finish(self) -> Result<(), CraftingWireError> {
        if self.0.is_empty() { Ok(()) } else { Err(CraftingWireError::TrailingBytes) }
    }

    fn varint(&mut self) -> Result<i32, CraftingWireError> {
        let (value, read) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => CraftingWireError::Truncated,
            DecodeError::Overflow => CraftingWireError::MalformedVarInt,
        })?;
        self.take(read)?;
        Ok(value)
    }

    fn container_id(&mut self) -> Result<i32, CraftingWireError> {
        let id = self.varint()?;
        if id >= 0 { Ok(id) } else { Err(CraftingWireError::InvalidContainerId(id)) }
    }

    fn grid_edge(&mut self) -> Result<u8, CraftingWireError> {
        let value = self.varint()?;
        if (1..=3).contains(&value) {
            Ok(value as u8)
        } else {
            Err(CraftingWireError::InvalidRecipeSize)
        }
    }

    fn item_id(&mut self) -> Result<u32, CraftingWireError> {
        let id = self.varint()?;
        if !(1..ITEM_ID_LIMIT).contains(&id) {
            return Err(CraftingWireError::InvalidItemId(id));
        }
        Ok(id as u32)
    }

    fn slot_display(&mut self) -> Result<SlotDisplay, CraftingWireError> {
        match self.varint()? {
            0 => Ok(SlotDisplay::Empty),
            4 => Ok(SlotDisplay::Item { item_id: self.item_id()? }),
            5 => {
                let item_id = self.item_id()?;
                let count = self.varint()?;
                if !(1..=MAX_STACK_COUNT as i32).contains(&count) {
                    return Err(CraftingWireError::InvalidStackCount(count));
                }
                // ItemStackTemplate uses DataComponentPatch.STREAM_CODEC:
                // exactly two zero counts in this deliberately limited subset.
                let add = self.varint()?;
                let remove = self.varint()?;
                if add != 0 || remove != 0 {
                    return Err(CraftingWireError::UnsupportedComponents);
                }
                Ok(SlotDisplay::Stack { item_id, count: count as u32 })
            }
            id => Err(CraftingWireError::UnsupportedSlotDisplay(id)),
        }
    }
}


#[cfg(test)]
mod tests {
    #[test]
    fn close_codec_is_exact_for_owned_positive_menu_ids() {
        for id in [1, 2, 100] {
            assert_eq!(super::encode_close_owned_craft_menu(id), Ok((0x13, vec![id as u8])));
        }
        for id in [i32::MIN, -1, 0, 101, i32::MAX] {
            assert_eq!(super::encode_close_owned_craft_menu(id), Err(super::CraftingWireError::InvalidContainerId(id)));
        }
    }

    use super::*;

    const OPEN: &[u8] = b"\x02\x0c\x08\0\x08Crafting";
    const GHOST: &[u8] = b"\x02\x00\x01\x04\xa1\x01\x05\x3f\x04\x00\x00\x04\xe8\x02";

    #[test]
    fn single_place_recipe_uses_two_varints_and_never_requests_make_all() {
        assert_eq!(encode_place_recipe_once(2, 7), Ok((0x27, vec![2, 7, 0])));
        assert_eq!(encode_place_recipe_once(128, 300), Ok((0x27, vec![0x80, 1, 0xac, 2, 0])));
        assert_eq!(encode_place_recipe_once(0, 0), Ok((0x27, vec![0, 0, 0])));
        assert_eq!(encode_place_recipe_once(-1, 7), Err(CraftingWireError::InvalidContainerId(-1)));
        assert_eq!(encode_place_recipe_once(2, -1), Err(CraftingWireError::InvalidDisplayId(-1)));
    }

    #[test]
    fn open_screen_reads_menu_and_borrows_exact_network_nbt_title() {
        assert_eq!(CLIENTBOUND_OPEN_SCREEN, 0x3b);
        let open = decode_open_screen(OPEN).unwrap();
        assert_eq!(open.container_id, 2);
        assert_eq!(open.menu_id, CRAFTING_TABLE_MENU_ID);
        assert_eq!(open.title.as_bytes(), b"\x08\0\x08Crafting");
        assert_eq!(open.title.as_bytes().as_ptr(), OPEN[2..].as_ptr());
        assert_eq!(decode_open_screen(b"\x00\x0c\x08\0\x01x"), Err(CraftingWireError::InvalidContainerId(0)));
        assert_eq!(decode_open_screen(b"\x02\x19"), Err(CraftingWireError::InvalidMenuId(25)));
        assert_eq!(decode_open_screen(&OPEN[..OPEN.len()-1]), Err(CraftingWireError::InvalidTitle(NbtError::Incomplete)));
        let mut trailing = OPEN.to_vec();
        trailing.push(0);
        assert_eq!(decode_open_screen(&trailing), Err(CraftingWireError::TrailingBytes));
        assert_eq!(decode_open_screen(&vec![0; MAX_CLIENTBOUND_BYTES + 1]), Err(CraftingWireError::PacketTooLarge));
    }

    #[test]
    fn ghost_recipe_has_a_display_and_no_recipe_id_or_result_authority() {
        assert_eq!(CLIENTBOUND_PLACE_GHOST_RECIPE, 0x3f);
        assert_eq!(decode_ghost_recipe(GHOST), Ok(GhostRecipe {
            container_id: 2,
            geometry: RecipeGeometry::Shapeless,
            ingredients: vec![SlotDisplay::Item { item_id: 161 }],
            result: SlotDisplay::Stack { item_id: 63, count: 4 },
            crafting_station: SlotDisplay::Item { item_id: 360 },
        }));
        let shaped = b"\x04\x01\x02\x01\x02\x00\x04\x3f\x04\x01\x00";
        let decoded = decode_ghost_recipe(shaped).unwrap();
        assert_eq!(decoded.geometry, RecipeGeometry::Shaped { width: 2, height: 1 });
        assert_eq!(decoded.ingredients, [SlotDisplay::Empty, SlotDisplay::Item { item_id: 63 }]);
        assert_eq!(decoded.result, SlotDisplay::Item { item_id: 1 });
    }

    #[test]
    fn stock_crafting_max_container_id_keeps_the_exact_wire_byte() {
        // Vanilla's positive container counter wraps at 100. The fixture
        // reducer enforces that range; this generic codec preserves VarInts.
        let mut open = OPEN.to_vec();
        let mut ghost = GHOST.to_vec();
        for id in [1, 2, 100] {
            open[0] = id;
            ghost[0] = id;
            assert_eq!(decode_open_screen(&open).unwrap().container_id, i32::from(id));
            assert_eq!(decode_ghost_recipe(&ghost).unwrap().container_id, i32::from(id));
            assert_eq!(
                encode_place_recipe_once(i32::from(id), 7),
                Ok((SERVERBOUND_PLACE_RECIPE, vec![id, 7, 0]))
            );
        }
    }

    #[test]
    fn incomplete_or_unknown_ghost_data_never_partially_decodes() {
        assert_eq!(decode_ghost_recipe(&GHOST[..GHOST.len()-1]), Err(CraftingWireError::Truncated));
        assert_eq!(decode_ghost_recipe(b"\x02\x04"), Err(CraftingWireError::UnsupportedRecipeDisplay(4)));
        assert_eq!(decode_ghost_recipe(b"\x02\x01\x02\x01\x01"), Err(CraftingWireError::InvalidRecipeSize));
        assert_eq!(decode_ghost_recipe(b"\x02\x00\x0a"), Err(CraftingWireError::InvalidRecipeSize));
        assert_eq!(decode_ghost_recipe(b"\x02\x00\x01\x06\x00\x00"), Err(CraftingWireError::UnsupportedSlotDisplay(6)));
        assert_eq!(decode_ghost_recipe(b"\x02\x00\x01\x04\x81\x0c\x00\x00"), Err(CraftingWireError::InvalidItemId(1537)));
        let mut patched = GHOST.to_vec();
        patched[9] = 1;
        assert_eq!(decode_ghost_recipe(&patched), Err(CraftingWireError::UnsupportedComponents));
    }
}
