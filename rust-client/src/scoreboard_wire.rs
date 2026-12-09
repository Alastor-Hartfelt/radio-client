//! Java 26.2 (776) scoreboard packet validation plus an opt-in fixture sidebar.
//! IDs and payloads: mc26-data v0.262.2 packets.json, packet_schema.json;
//! NumberFormat discriminator IDs from the corresponding registries.json.
//! The normal receipt path never retains metadata; the separate reducer only
//! accepts a bounded, inert subset for the manually enabled fixture.

use crate::{
    network_nbt,
    protocol::{decode_varint, DecodeError},
};

use std::collections::BTreeMap;

pub const SET_DISPLAY_OBJECTIVE_ID: i32 = 0x62;
pub const SET_OBJECTIVE_ID: i32 = 0x6a;
pub const SET_SCORE_ID: i32 = 0x6e;
pub const RESET_SCORE_ID: i32 = 0x4f;

const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_STRING_UNITS: usize = 32_767;
const DISPLAY_SLOT_COUNT: i32 = 19;
const SIDEBAR_SLOT: i32 = 1;
const MAX_OBJECTIVES: usize = 8;
const MAX_SCORES_PER_OBJECTIVE: usize = 64;
const MAX_LABEL_BYTES: usize = 64;
const MAX_VISIBLE_ROWS: usize = 15;

#[derive(Debug, PartialEq, Eq)]
pub enum ScoreboardWireError {
    UnsupportedPacket,
    TooLarge,
    Truncated,
    TrailingBytes,
    InvalidVarInt,
    InvalidString,
    InvalidMethod,
    InvalidRenderType,
    InvalidDisplaySlot,
    InvalidText,
    InvalidStyle,
    UnsupportedNumberFormat,
}

/// Checks exactly one payload excluding the packet ID. The caller must enforce
/// the Play phase. No scoreboard state, display or callbacks are exposed.
pub fn discard_scoreboard(id: i32, body: &[u8]) -> Result<(), ScoreboardWireError> {
    decode(id, body).map(|_| ())
}

enum Update<'a> {
    SetObjective {
        name: &'a str,
        title: Option<&'a str>,
        create: bool,
    },
    RemoveObjective(&'a str),
    Display {
        slot: i32,
        name: &'a str,
    },
    SetScore {
        objective: &'a str,
        owner: &'a str,
        score: Option<i32>,
    },
    ResetScore {
        owner: &'a str,
        objective: Option<&'a str>,
    },
}

fn decode(id: i32, body: &[u8]) -> Result<Update<'_>, ScoreboardWireError> {
    use ScoreboardWireError::*;
    if body.len() > MAX_BODY_BYTES {
        return Err(TooLarge);
    }
    let mut reader = Reader(body);
    let update = match id {
        SET_OBJECTIVE_ID => {
            let name = reader.string()?;
            match reader.byte()? {
                method @ (0 | 2) => {
                    let title = reader.text()?;
                    let render = reader.varint()?;
                    if !(0..=1).contains(&render) {
                        return Err(InvalidRenderType);
                    }
                    let formatted = reader.number_format()?;
                    Update::SetObjective {
                        name,
                        title: if render == 0 && !formatted {
                            literal_title(title)
                        } else {
                            None
                        },
                        create: method == 0,
                    }
                }
                1 => Update::RemoveObjective(name),
                _ => return Err(InvalidMethod),
            }
        }
        SET_DISPLAY_OBJECTIVE_ID => {
            let slot = reader.varint()?;
            if !(0..DISPLAY_SLOT_COUNT).contains(&slot) {
                return Err(InvalidDisplaySlot);
            }
            Update::Display {
                slot,
                name: reader.string()?,
            }
        }
        SET_SCORE_ID => {
            let owner = reader.string()?;
            let objective = reader.string()?;
            let score = reader.varint()?;
            let has_display = reader.boolean()?;
            if has_display {
                reader.text()?;
            }
            let formatted = reader.number_format()?;
            Update::SetScore {
                objective,
                owner,
                score: (!has_display && !formatted).then_some(score),
            }
        }
        RESET_SCORE_ID => {
            let owner = reader.string()?;
            let objective = if reader.boolean()? {
                Some(reader.string()?)
            } else {
                None
            };
            Update::ResetScore { owner, objective }
        }
        _ => return Err(UnsupportedPacket),
    };
    if reader.0.is_empty() {
        Ok(update)
    } else {
        Err(TrailingBytes)
    }
}

/// This uses only ASCII, the strict common subset of Java MUTF-8 and UTF-8.
/// All other valid components remain usable on the receipt-only path.
fn literal_title(nbt: &[u8]) -> Option<&str> {
    let [8, _, _, literal @ ..] = nbt else {
        return None;
    };
    let literal = std::str::from_utf8(literal).ok()?;
    safe_label(literal).then_some(literal)
}

fn safe_label(value: &str) -> bool {
    (1..=MAX_LABEL_BYTES).contains(&value.len())
        && value.bytes().all(|byte| matches!(byte, b' '..=b'~'))
}

/// Separate ephemeral model for the explicit synthetic sidebar fixture. No
/// production entrypoint enables it by default. Call `clear` on world changes.
#[derive(Default)]
pub struct SidebarScoreboard {
    active: Option<String>,
    objectives: BTreeMap<String, Objective>,
}

struct Objective {
    title: String,
    scores: BTreeMap<String, i32>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct SidebarView<'a> {
    pub title: &'a str,
    pub rows: Vec<SidebarRow<'a>>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct SidebarRow<'a> {
    pub owner: &'a str,
    pub score: i32,
}

impl SidebarScoreboard {
    /// Validates the entire packet before changing state. The return value
    /// indicates model changes; models may change with no visible sidebar.
    pub fn observe(&mut self, id: i32, body: &[u8]) -> Result<bool, ScoreboardWireError> {
        let update = decode(id, body)?;
        Ok(match update {
            Update::SetObjective {
                name,
                title,
                create,
            } => {
                match title.filter(|_| safe_label(name)) {
                    Some(title) if !create => {
                        if let Some(objective) = self.objectives.get_mut(name) {
                            if objective.title == title {
                                false
                            } else {
                                title.clone_into(&mut objective.title);
                                true
                            }
                        } else {
                            false
                        }
                    }
                    Some(title)
                        if self.objectives.contains_key(name)
                            || self.objectives.len() < MAX_OBJECTIVES =>
                    {
                        if let Some(objective) = self.objectives.get_mut(name) {
                            let changed = objective.title != title || !objective.scores.is_empty();
                            title.clone_into(&mut objective.title);
                            objective.scores.clear();
                            changed
                        } else {
                            self.objectives.insert(
                                name.to_owned(),
                                Objective {
                                    title: title.to_owned(),
                                    scores: BTreeMap::new(),
                                },
                            );
                            true
                        }
                    }
                    Some(_) => false,
                    // Do not allow stale projections of newly unsupported formats.
                    None => self.remove_objective(name),
                }
            }
            Update::RemoveObjective(name) => self.remove_objective(name),
            Update::Display {
                slot: SIDEBAR_SLOT,
                name,
            } => {
                let next = self.objectives.contains_key(name).then_some(name);
                if self.active.as_deref() != next {
                    self.active = next.map(str::to_owned);
                    true
                } else {
                    false
                }
            }
            Update::Display { .. } => false,
            Update::SetScore {
                objective,
                owner,
                score,
            } => {
                if let Some(objective) = self.objectives.get_mut(objective) {
                    let scores = &mut objective.scores;
                    if let Some(score) =
                        score.filter(|_| safe_label(owner) && !owner.starts_with('#'))
                    {
                        if let Some(current) = scores.get_mut(owner) {
                            let changed = *current != score;
                            *current = score;
                            changed
                        } else if scores.len() < MAX_SCORES_PER_OBJECTIVE {
                            scores.insert(owner.to_owned(), score);
                            true
                        } else {
                            false
                        }
                    } else {
                        scores.remove(owner).is_some()
                    }
                } else {
                    false
                }
            }
            Update::ResetScore {
                owner,
                objective: Some(name),
            } => self
                .objectives
                .get_mut(name)
                .is_some_and(|objective| objective.scores.remove(owner).is_some()),
            Update::ResetScore {
                owner,
                objective: None,
            } => {
                let mut removed = false;
                for objective in self.objectives.values_mut() {
                    removed |= objective.scores.remove(owner).is_some();
                }
                removed
            }
        })
    }

    pub fn clear(&mut self) -> bool {
        let changed = self.active.is_some() || !self.objectives.is_empty();
        self.active = None;
        self.objectives.clear();
        changed
    }

    pub fn view(&self) -> Option<SidebarView<'_>> {
        let objective = self.objectives.get(self.active.as_deref()?)?;
        let mut rows: Vec<_> = objective
            .scores
            .iter()
            .map(|(owner, score)| SidebarRow {
                owner,
                score: *score,
            })
            .collect();
        // Fixture behavior: descending score, ASCII case-insensitive lexical
        // names, then original bytes for an explicit case-only tie-break.
        rows.sort_unstable_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| {
                    a.owner
                        .bytes()
                        .map(|b| b.to_ascii_lowercase())
                        .cmp(b.owner.bytes().map(|b| b.to_ascii_lowercase()))
                })
                .then_with(|| a.owner.cmp(b.owner))
        });
        rows.truncate(MAX_VISIBLE_ROWS);
        Some(SidebarView {
            title: &objective.title,
            rows,
        })
    }

    fn remove_objective(&mut self, name: &str) -> bool {
        if self.active.as_deref() == Some(name) {
            self.active = None;
        }
        self.objectives.remove(name).is_some()
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], ScoreboardWireError> {
        let (value, rest) = self
            .0
            .split_at_checked(len)
            .ok_or(ScoreboardWireError::Truncated)?;
        self.0 = rest;
        Ok(value)
    }

    fn byte(&mut self) -> Result<u8, ScoreboardWireError> {
        Ok(self.take(1)?[0])
    }

    fn boolean(&mut self) -> Result<bool, ScoreboardWireError> {
        // Actual Minecraft/Netty readBoolean: any nonzero byte is true.
        Ok(self.byte()? != 0)
    }

    fn varint(&mut self) -> Result<i32, ScoreboardWireError> {
        use ScoreboardWireError::*;
        let (value, used) = decode_varint(self.0).map_err(|err| match err {
            DecodeError::Incomplete => Truncated,
            DecodeError::Overflow => InvalidVarInt,
        })?;
        self.0 = &self.0[used..];
        Ok(value)
    }

    fn string(&mut self) -> Result<&'a str, ScoreboardWireError> {
        use ScoreboardWireError::InvalidString;
        let len = usize::try_from(self.varint()?)
            .ok()
            .filter(|len| *len <= MAX_STRING_UNITS * 3)
            .ok_or(InvalidString)?;
        let text = std::str::from_utf8(self.take(len)?).map_err(|_| InvalidString)?;
        if text.encode_utf16().count() > MAX_STRING_UNITS {
            return Err(InvalidString);
        }
        Ok(text)
    }

    fn text(&mut self) -> Result<&'a [u8], ScoreboardWireError> {
        self.nbt(8..=10, ScoreboardWireError::InvalidText)
    }

    fn nbt(
        &mut self,
        roots: std::ops::RangeInclusive<u8>,
        invalid: ScoreboardWireError,
    ) -> Result<&'a [u8], ScoreboardWireError> {
        // The shared scanner is bounded to depth 64 and 65,536 tags.
        // We validate only structure, never semantic components or style.
        use ScoreboardWireError::Truncated;
        let tag = self.0.first().ok_or(Truncated)?;
        if !roots.contains(tag) {
            return Err(invalid);
        }
        let (_, used) = network_nbt::decode_prefix(self.0).map_err(|err| match err {
            network_nbt::NbtError::Incomplete => Truncated,
            _ => invalid,
        })?;
        self.take(used)
    }

    fn number_format(&mut self) -> Result<bool, ScoreboardWireError> {
        use ScoreboardWireError::*;
        if !self.boolean()? {
            return Ok(false);
        }
        match self.varint()? {
            0 => {} // Blank: no data.
            1 => {
                self.nbt(10..=10, InvalidStyle)?;
            }
            2 => {
                self.text()?;
            }
            _ => return Err(UnsupportedNumberFormat),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_varint;

    const OBJECTIVE: &[u8] = b"\x03obj\x00\x08\x00\x01X\x00\x01\x01\x0a\x00";
    const DISPLAY: &[u8] = b"\x01\x03obj";
    const SCORE: &[u8] = b"\x01A\x03obj\x07\x01\x08\x00\x01X\x01\x02\x08\x00\x017";
    const RESET: &[u8] = b"\x01A\x01\x03obj";

    #[test]
    fn accepts_real_scoreboard_receipts_and_requires_full_payloads() {
        for (id, body) in [
            (0x6a, OBJECTIVE),
            (0x62, DISPLAY),
            (0x6e, SCORE),
            (0x4f, RESET),
        ] {
            assert_eq!(discard_scoreboard(id, body), Ok(()), "id {id:#x}");
            for end in 0..body.len() {
                assert_eq!(
                    discard_scoreboard(id, &body[..end]),
                    Err(ScoreboardWireError::Truncated),
                    "id {id:#x}, cut {end}"
                );
            }
            let mut extra = body.to_vec();
            extra.push(0);
            assert_eq!(
                discard_scoreboard(id, &extra),
                Err(ScoreboardWireError::TrailingBytes)
            );
        }
    }

    #[test]
    fn conditional_fields_match_each_method_and_format() {
        // Objective update has hearts + blank, remove has no fields.
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x02\x08\x00\x01X\x01\x01\x00"),
            Ok(())
        );
        assert_eq!(discard_scoreboard(0x6a, b"\x03obj\x01"), Ok(()));
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x00\x08\x00\x01X\x00\x00"),
            Ok(())
        );
        // Display clear and reset all objectives.
        assert_eq!(discard_scoreboard(0x62, b"\x12\x00"), Ok(()));
        assert_eq!(discard_scoreboard(0x4f, b"\x01A\x00"), Ok(()));
        // Vanilla considers nonzero presence true. Score allows negative values.
        assert_eq!(discard_scoreboard(0x4f, b"\x01A\x02\x03obj"), Ok(()));
        assert_eq!(
            discard_scoreboard(0x6e, b"\x01A\x03obj\xff\xff\xff\xff\x0f\x00\x00"),
            Ok(())
        );
        // Valid style is a self-delimiting compound, not an implicit struct.
        assert_eq!(
            discard_scoreboard(
                0x6a,
                b"\x03obj\x00\x08\x00\x01X\x00\x01\x01\x0a\x01\x00\x04bold\x01\x00"
            ),
            Ok(())
        );
    }

    #[test]
    fn fails_closed_for_unknown_layouts_and_bad_discriminants() {
        use ScoreboardWireError::*;
        assert_eq!(discard_scoreboard(0x63, DISPLAY), Err(UnsupportedPacket));
        assert_eq!(
            discard_scoreboard(0x62, b"\x13\x00"),
            Err(InvalidDisplaySlot)
        );
        assert_eq!(discard_scoreboard(0x6a, b"\x03obj\x03"), Err(InvalidMethod));
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x01\x00"),
            Err(TrailingBytes)
        );
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x00\x08\x00\x01X\x02\x00"),
            Err(InvalidRenderType)
        );
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x00\x08\x00\x01X\x00\x01\x07"),
            Err(UnsupportedNumberFormat)
        );
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x00\x08\x00\x01X\x00\x01\x01\x08\x00\x00"),
            Err(InvalidStyle)
        );
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x00\x00"),
            Err(InvalidText)
        );
        assert_eq!(
            discard_scoreboard(0x6e, b"\x01A\x03obj\x07\x00\x01\x02\x08\x00\x01\xff"),
            Err(InvalidText)
        );
    }

    #[test]
    fn bounds_utf16_strings_and_total_work() {
        use ScoreboardWireError::*;
        assert_eq!(
            discard_scoreboard(0x4f, &vec![0; MAX_BODY_BYTES + 1]),
            Err(TooLarge)
        );
        assert_eq!(
            discard_scoreboard(0x4f, b"\x01\xff\x00"),
            Err(InvalidString)
        );
        assert_eq!(
            discard_scoreboard(0x4f, b"\xff\xff\xff\xff\x0f"),
            Err(InvalidString)
        );
        assert_eq!(
            discard_scoreboard(0x4f, b"\xff\xff\xff\xff\x1f"),
            Err(InvalidVarInt)
        );

        let units = "a".repeat(MAX_STRING_UNITS);
        let mut max = Vec::new();
        encode_varint(units.len() as i32, &mut max);
        max.extend_from_slice(units.as_bytes());
        max.push(0);
        assert_eq!(discard_scoreboard(0x4f, &max), Ok(()));
        let mut excessive = Vec::new();
        encode_varint((units.len() + 1) as i32, &mut excessive);
        excessive.extend_from_slice(units.as_bytes());
        excessive.extend_from_slice(b"b\x00");
        assert_eq!(discard_scoreboard(0x4f, &excessive), Err(InvalidString));
    }
}

#[cfg(test)]
mod sidebar_tests {
    use super::*;
    use crate::protocol::encode_varint;

    fn string(body: &mut Vec<u8>, value: &str) {
        encode_varint(value.len() as i32, body);
        body.extend_from_slice(value.as_bytes());
    }

    fn objective(name: &str, method: u8, title: &str) -> Vec<u8> {
        let mut body = Vec::new();
        string(&mut body, name);
        body.push(method);
        if method != 1 {
            body.push(8);
            body.extend_from_slice(&(title.len() as u16).to_be_bytes());
            body.extend_from_slice(title.as_bytes());
            body.extend([0, 0]);
        }
        body
    }

    fn add(state: &mut SidebarScoreboard, name: &str, title: &str) -> bool {
        state.observe(0x6a, &objective(name, 0, title)).unwrap()
    }

    fn display(state: &mut SidebarScoreboard, name: &str) -> bool {
        let mut body = vec![1];
        string(&mut body, name);
        state.observe(0x62, &body).unwrap()
    }

    fn score(owner: &str, name: &str, score: i32) -> Vec<u8> {
        let mut body = Vec::new();
        string(&mut body, owner);
        string(&mut body, name);
        encode_varint(score, &mut body);
        body.extend([0, 0]);
        body
    }

    fn put(state: &mut SidebarScoreboard, owner: &str, name: &str, value: i32) -> bool {
        state.observe(0x6e, &score(owner, name, value)).unwrap()
    }

    #[test]
    fn tracks_a_single_selected_sidebar_and_ties_without_interpreting_text() {
        let mut state = SidebarScoreboard::default();
        assert!(add(&mut state, "main", "<img src=x>"));
        assert!(add(&mut state, "other", "Alternate"));
        assert!(put(&mut state, "Birch", "main", -5));
        assert!(put(&mut state, "ada", "main", 14));
        assert!(put(&mut state, "Ada", "main", 14));
        assert!(put(&mut state, "Cedar", "main", 14));
        assert!(!put(&mut state, "#secret", "main", i32::MAX));
        assert!(put(&mut state, "Ignored", "other", 99));
        assert_eq!(state.view(), None);
        assert!(!state.observe(0x62, b"\x00\x04main").unwrap());
        assert_eq!(state.view(), None);
        assert!(display(&mut state, "main"));
        let view = state.view().unwrap();
        assert_eq!(view.title, "<img src=x>");
        assert_eq!(
            view.rows
                .iter()
                .map(|r| (r.owner, r.score))
                .collect::<Vec<_>>(),
            [("Ada", 14), ("ada", 14), ("Cedar", 14), ("Birch", -5)]
        );
        assert!(state
            .observe(0x6a, &objective("main", 2, "Changed"))
            .unwrap());
        assert_eq!(state.view().unwrap().title, "Changed");
        assert_eq!(state.view().unwrap().rows.len(), 4);
        assert!(put(&mut state, "Birch", "main", 21));
        assert!(!put(&mut state, "Birch", "main", 21));
        assert_eq!(state.view().unwrap().rows[0].owner, "Birch");
    }

    #[test]
    fn reset_remove_clear_and_recreation_never_reveal_stale_values() {
        let mut state = SidebarScoreboard::default();
        for name in ["one", "two"] {
            add(&mut state, name, name);
            put(&mut state, "Ada", name, 10);
        }
        display(&mut state, "one");
        assert!(state.observe(0x4f, b"\x03Ada\x01\x03one").unwrap());
        assert!(state.view().unwrap().rows.is_empty());
        display(&mut state, "two");
        assert_eq!(state.view().unwrap().rows.len(), 1);
        assert!(state.observe(0x4f, b"\x03Ada\x00").unwrap());
        assert!(state.view().unwrap().rows.is_empty());
        assert!(display(&mut state, ""));
        assert_eq!(state.view(), None);
        display(&mut state, "two");
        assert!(state.observe(0x6a, &objective("two", 1, "")).unwrap());
        assert_eq!(state.view(), None);
        assert!(add(&mut state, "two", "New"));
        assert_eq!(state.view(), None);
        display(&mut state, "two");
        assert!(state.view().unwrap().rows.is_empty());
        assert!(state.clear());
        assert!(!state.clear());
        assert_eq!(state.view(), None);
        assert!(!display(&mut state, "two"));
    }

    #[test]
    fn fully_validates_before_applying_and_omits_unsupported_formats() {
        let mut state = SidebarScoreboard::default();
        add(&mut state, "obj", "Old");
        display(&mut state, "obj");
        put(&mut state, "Ada", "obj", 7);
        // Mode 2 and a full-looking title followed by an unknown format ID.
        assert!(state
            .observe(0x6a, b"\x03obj\x02\x08\x00\x01X\x00\x01\x07")
            .is_err());
        assert!(state.observe(0x6a, b"\x03obj\x01\x00").is_err());
        let mut bad_score = score("Ada", "obj", 99);
        bad_score.pop();
        assert!(state.observe(0x6e, &bad_score).is_err());
        assert_eq!(state.view().unwrap().title, "Old");
        assert_eq!(state.view().unwrap().rows[0].score, 7);
        // A valid styled update is receipted but clears the unsupported row.
        assert!(state
            .observe(0x6e, b"\x03Ada\x03obj\x07\x00\x01\x01\x0a\x00")
            .unwrap());
        assert!(state.view().unwrap().rows.is_empty());
        assert!(!put(&mut state, "A\nB", "obj", 7));
        // Semantically complex objective text: never carry stale old title forward.
        assert!(state
            .observe(
                0x6a,
                b"\x03obj\x02\x0a\x08\x00\x04text\x00\x01X\x00\x00\x00"
            )
            .unwrap());
        assert_eq!(state.view(), None);
        assert!(!add(&mut state, "unicode", "Lūna"));
        assert!(!add(&mut state, "long", &"x".repeat(MAX_LABEL_BYTES + 1)));
    }

    #[test]
    fn limits_memory_and_visible_rows_for_all_objectives() {
        let mut state = SidebarScoreboard::default();
        for i in 0..MAX_OBJECTIVES {
            assert!(add(&mut state, &format!("obj{i}"), "Title"));
        }
        assert!(!add(&mut state, "over", "Title"));
        assert!(display(&mut state, "obj0"));
        for i in 0..MAX_SCORES_PER_OBJECTIVE {
            assert!(put(&mut state, &format!("row{i}"), "obj0", i as i32));
        }
        assert!(!put(&mut state, "extra", "obj0", i32::MAX));
        assert!(put(&mut state, "row0", "obj0", i32::MAX));
        let view = state.view().unwrap();
        assert_eq!(view.rows.len(), MAX_VISIBLE_ROWS);
        assert_eq!(view.rows[0].owner, "row0");
        assert_eq!(view.rows[1].score, (MAX_SCORES_PER_OBJECTIVE - 1) as i32);
        assert_eq!(state.objectives.len(), MAX_OBJECTIVES);
        assert_eq!(
            state.objectives["obj0"].scores.len(),
            MAX_SCORES_PER_OBJECTIVE
        );
        assert!(display(&mut state, "over"));
        assert_eq!(state.view(), None);
    }
}
