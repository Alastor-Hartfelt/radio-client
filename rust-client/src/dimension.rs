//! The part of the 26.2 dimension type registry needed to index chunk sections.
//! Source: https://github.com/mj41/mc26-data/blob/v0.262.2/data/minecraft/dimension_type/overworld.json
use crate::network_nbt::{NbtError, NetworkNbt};

const SECTION_HEIGHT: i32 = 16;
// Local bound: vertical coordinates addressable by the Java BlockPos wire encoding.
const MIN_Y: i32 = -2_048;
const MAX_Y_EXCLUSIVE: i32 = 2_048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DimensionLayout {
    min_y: i32,
    height: i32,
    has_skylight: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DimensionError {
    Nbt(NbtError),
    MissingField(&'static str),
    DuplicateField(&'static str),
    InvalidField(&'static str),
    UnsupportedBounds,
}

impl DimensionLayout {
    pub fn decode(data: NetworkNbt<'_>) -> Result<Self, DimensionError> {
        let mut min_y = None;
        let mut height = None;
        let mut has_skylight = None;
        let mut error = None;
        data.visit_compound(|name, tag, value| {
            if error.is_some() {
                return;
            }
            error = match name {
                b"min_y" => read_int(&mut min_y, "min_y", tag, value).err(),
                b"height" => read_int(&mut height, "height", tag, value).err(),
                b"has_skylight" => {
                    if has_skylight.is_some() {
                        Some(DimensionError::DuplicateField("has_skylight"))
                    } else if tag != 1 || !matches!(value, [0] | [1]) {
                        Some(DimensionError::InvalidField("has_skylight"))
                    } else {
                        has_skylight = Some(value[0] == 1);
                        None
                    }
                }
                _ => None,
            };
        })
        .map_err(DimensionError::Nbt)?;
        if let Some(error) = error {
            return Err(error);
        }
        let min_y = min_y.ok_or(DimensionError::MissingField("min_y"))?;
        let height = height.ok_or(DimensionError::MissingField("height"))?;
        let has_skylight = has_skylight.ok_or(DimensionError::MissingField("has_skylight"))?;
        if min_y < MIN_Y
            || min_y % SECTION_HEIGHT != 0
            || height <= 0
            || height % SECTION_HEIGHT != 0
            || !min_y
                .checked_add(height)
                .is_some_and(|top| top <= MAX_Y_EXCLUSIVE)
        {
            return Err(DimensionError::UnsupportedBounds);
        }
        Ok(Self {
            min_y,
            height,
            has_skylight,
        })
    }

    pub fn min_y(self) -> i32 {
        self.min_y
    }
    pub fn section_count(self) -> usize {
        (self.height / SECTION_HEIGHT) as usize
    }
    pub fn has_skylight(self) -> bool {
        self.has_skylight
    }

    pub fn section_index(self, block_y: i32) -> Option<usize> {
        let offset = block_y.checked_sub(self.min_y)?;
        (0..self.height)
            .contains(&offset)
            .then_some((offset / SECTION_HEIGHT) as usize)
    }
}

fn read_int(
    slot: &mut Option<i32>,
    field: &'static str,
    tag: u8,
    value: &[u8],
) -> Result<(), DimensionError> {
    if slot.is_some() {
        return Err(DimensionError::DuplicateField(field));
    }
    if tag != 3 {
        return Err(DimensionError::InvalidField(field));
    }
    *slot = Some(i32::from_be_bytes(
        value
            .try_into()
            .map_err(|_| DimensionError::InvalidField(field))?,
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network_nbt::decode_prefix;

    fn layout(wire: &[u8]) -> Result<DimensionLayout, DimensionError> {
        DimensionLayout::decode(decode_prefix(wire).unwrap().0)
    }

    fn sample(y: i32, height: i32) -> Vec<u8> {
        let mut bytes = b"\x0a\x03\x00\x05min_y".to_vec();
        bytes.extend(y.to_be_bytes());
        bytes.extend(b"\x03\x00\x06height");
        bytes.extend(height.to_be_bytes());
        bytes.extend(b"\x01\x00\x0chas_skylight\x01\x00");
        bytes
    }

    #[test]
    fn negative_min_y_and_skylight_map_to_exact_section_indices() {
        let layout = layout(&sample(-64, 384)).unwrap();
        assert_eq!(layout.min_y(), -64);
        assert_eq!(layout.section_count(), 24);
        assert!(layout.has_skylight());
        assert_eq!(layout.section_index(-65), None);
        assert_eq!(layout.section_index(-64), Some(0));
        assert_eq!(layout.section_index(-49), Some(0));
        assert_eq!(layout.section_index(-48), Some(1));
        assert_eq!(layout.section_index(319), Some(23));
        assert_eq!(layout.section_index(320), None);
        assert_eq!(layout.section_index(i32::MAX), None);
    }

    #[test]
    fn rejects_missing_wrong_type_duplicate_or_unsafe_layout() {
        assert_eq!(
            layout(b"\x0a\x00"),
            Err(DimensionError::MissingField("min_y"))
        );
        assert_eq!(
            layout(b"\x0a\x01\x00\x05min_y\x00\x00"),
            Err(DimensionError::InvalidField("min_y"))
        );
        let mut duplicate = sample(0, 256);
        duplicate.pop();
        duplicate.extend(b"\x03\x00\x05min_y\x00\x00\x00\x00\x00");
        assert_eq!(
            layout(&duplicate),
            Err(DimensionError::DuplicateField("min_y"))
        );
        for (y, height) in [
            (-65, 384),
            (0, 0),
            (0, 15),
            (2_032, 32),
            (16, i32::MAX - 15),
        ] {
            assert_eq!(
                layout(&sample(y, height)),
                Err(DimensionError::UnsupportedBounds)
            );
        }
    }
}
