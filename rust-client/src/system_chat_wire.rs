//! Java 26.2 (776) System Chat and Set Action Bar Text.
//! IDs and TEXT[/BOOL] layouts: mc26-data v0.262.2 packets.json and
//! packet_schema.json. Default sessions keep receipt-only validation. Only
//! the explicit fixture can project the narrow inert subset to plain text.

use crate::network_nbt;

pub const SYSTEM_CHAT_ID: i32 = 0x79;
pub const ACTION_BAR_ID: i32 = 0x57;
pub(crate) const MAX_LITERAL_CHAT_BYTES: usize = 256;
const MAX_LITERAL_NODES: usize = 32;
const MAX_LITERAL_DEPTH: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ChatSurface {
    Chat,
    ActionBar,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct LiteralChatLine {
    pub surface: ChatSurface,
    pub text: String,
}

impl std::fmt::Debug for LiteralChatLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiteralChatLine")
            .field("surface", &self.surface)
            .field("text_bytes", &self.text.len())
            .finish()
    }
}
const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Debug, Eq, PartialEq)]
pub enum SystemChatError {
    UnsupportedPacket(i32),
    TooLarge,
    Truncated,
    InvalidText,
    InvalidOverlay,
    TrailingBytes,
}

/// Validate one bounded anonymous network NBT component structurally
/// and discard it along with its overlay flag. This does not implement
/// Mojang's semantic component codec, signed player chat, or a chat UI.
pub fn discard_system_chat(body: &[u8]) -> Result<(), SystemChatError> {
    discard_chat(SYSTEM_CHAT_ID, body)
}

pub(crate) fn discard_chat(id: i32, body: &[u8]) -> Result<(), SystemChatError> {
    validate_packet(id, body).map(|_| ())
}

fn validate_packet(id: i32, body: &[u8]) -> Result<(ChatSurface, &[u8]), SystemChatError> {
    use SystemChatError::*;
    if !matches!(id, SYSTEM_CHAT_ID | ACTION_BAR_ID) {
        return Err(UnsupportedPacket(id));
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(TooLarge);
    }
    match body.first() {
        None => return Err(Truncated),
        // Text component roots: literal string, list, or structured compound.
        Some(8..=10) => {}
        _ => return Err(InvalidText),
    }
    let (text, consumed) = network_nbt::decode_prefix(body).map_err(|error| match error {
        network_nbt::NbtError::Incomplete => Truncated,
        _ => InvalidText,
    })?;
    let surface = match (id, &body[consumed..]) {
        (ACTION_BAR_ID, []) => ChatSurface::ActionBar,
        (ACTION_BAR_ID, _) => return Err(TrailingBytes),
        (SYSTEM_CHAT_ID, [0]) => ChatSurface::Chat,
        (SYSTEM_CHAT_ID, [1]) => ChatSurface::ActionBar,
        (SYSTEM_CHAT_ID, [_]) => return Err(InvalidOverlay),
        (SYSTEM_CHAT_ID, []) => return Err(Truncated),
        _ => return Err(TrailingBytes),
    };
    Ok((surface, text.as_bytes()))
}

/// Validate structurally before interpreting a second, stricter subset.
/// Printable ASCII only; angle brackets remain literal bytes, not markup.
/// Lists are supported only as homogeneous string/compound `extra` entries;
/// root lists and compound styles, translations, events or other semantics
/// are deliberately noticed but omitted in their entirety.
pub(crate) fn decode_fixture_literal_chat(
    id: i32,
    body: &[u8],
) -> Result<Option<LiteralChatLine>, SystemChatError> {
    let (surface, text) = validate_packet(id, body)?;
    let mut parser = LiteralParser {
        remaining: &text[1..],
        nodes: 0,
        out: String::new(),
    };
    if parser.component(text[0], 0).is_none()
        || !parser.remaining.is_empty()
        || parser.out.bytes().all(|b| b == b' ')
    {
        return Ok(None);
    }
    Ok(Some(LiteralChatLine {
        surface,
        text: parser.out,
    }))
}

struct LiteralParser<'a> {
    remaining: &'a [u8],
    nodes: usize,
    out: String,
}

impl<'a> LiteralParser<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (taken, tail) = self.remaining.split_at_checked(n)?;
        self.remaining = tail;
        Some(taken)
    }

    fn string(&mut self) -> Option<&'a [u8]> {
        let length = u16::from_be_bytes(self.take(2)?.try_into().ok()?);
        self.take(usize::from(length))
    }

    fn literal(&mut self) -> Option<&'a str> {
        let value = self.string()?;
        if !value.iter().all(|&b| (b' '..=b'~').contains(&b)) {
            return None;
        }
        std::str::from_utf8(value).ok()
    }

    fn insert_literal(&mut self, at: usize, value: &str) -> Option<()> {
        if self.out.len() + value.len() > MAX_LITERAL_CHAT_BYTES {
            return None;
        }
        self.out.insert_str(at, value);
        Some(())
    }

    fn component(&mut self, kind: u8, depth: usize) -> Option<()> {
        if depth > MAX_LITERAL_DEPTH || self.nodes >= MAX_LITERAL_NODES {
            return None;
        }
        self.nodes += 1;
        let start = self.out.len();
        match kind {
            8 => {
                let value = self.literal()?;
                self.insert_literal(start, value)
            }
            10 => {
                let mut text = None;
                let mut extras_seen = false;
                loop {
                    let kind = self.take(1)?[0];
                    if kind == 0 {
                        return self.insert_literal(start, text?);
                    }
                    match (self.string()?, kind) {
                        (b"text", 8) if text.is_none() => text = Some(self.literal()?),
                        (b"extra", 9) if !extras_seen => {
                            extras_seen = true;
                            let child = self.take(1)?[0];
                            let count = i32::from_be_bytes(self.take(4)?.try_into().ok()?);
                            let count = usize::try_from(count).ok()?;
                            if count > MAX_LITERAL_NODES - self.nodes
                                || (!matches!(child, 8 | 10) && !(child == 0 && count == 0))
                            {
                                return None;
                            }
                            for _ in 0..count {
                                self.component(child, depth + 1)?;
                            }
                        }
                        _ => return None,
                    }
                }
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structurally_valid_components_are_discarded() {
        assert_eq!(SYSTEM_CHAT_ID, 0x79);
        assert_eq!(discard_system_chat(b"\x08\x00\x07Welcome\x00"), Ok(()));
        assert_eq!(
            discard_system_chat(b"\x09\x08\x00\x00\x00\x01\x00\x02Hi\x00"),
            Ok(())
        );
        assert_eq!(
            discard_system_chat(b"\x0a\x08\x00\x04text\x00\x02Hi\x00\x01"),
            Ok(())
        );
    }

    #[test]
    fn rejects_malformed_payloads_without_exposing_chat() {
        use SystemChatError::*;
        assert_eq!(
            discard_system_chat(&vec![0; MAX_BODY_BYTES + 1]),
            Err(TooLarge)
        );
        assert_eq!(discard_system_chat(b"\x00\x00"), Err(InvalidText));
        assert_eq!(discard_system_chat(b"\x03\0\0\0\0\0"), Err(InvalidText));
        assert_eq!(
            discard_system_chat(b"\x08\x00\x01\xff\x00"),
            Err(InvalidText)
        );
        assert_eq!(discard_system_chat(b"\x08\x00\x03ab"), Err(Truncated));
        assert_eq!(discard_system_chat(b"\x08\x00\x02Hi"), Err(Truncated));
        assert_eq!(
            discard_system_chat(b"\x08\x00\x02Hi\x02"),
            Err(InvalidOverlay)
        );
        assert_eq!(
            discard_system_chat(b"\x08\x00\x02Hi\x01\x00"),
            Err(TrailingBytes)
        );
    }
}
