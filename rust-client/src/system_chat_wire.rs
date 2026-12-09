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
        || (parser.out.bytes().all(|b| b == b' ')
            && !(parser.out.is_empty() && surface == ChatSurface::ActionBar))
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
                let mut type_seen = false;
                let mut extras_seen = false;
                loop {
                    let kind = self.take(1)?[0];
                    if kind == 0 {
                        return self.insert_literal(start, text?);
                    }
                    match (self.string()?, kind) {
                        // Native Minestom announces a plain text component
                        // explicitly as type="text". Do not interpret any
                        // other type or accept duplicate declarations.
                        (b"type", 8) if !type_seen => {
                            if self.string()? != b"text" {
                                return None;
                            }
                            type_seen = true;
                        }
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
    fn accepts_only_the_exact_native_text_type_and_ignores_unknown_semantics() {
        let notice = b"\x0a\x08\x00\x04type\x00\x04text\x08\x00\x04text\x00\x13[Local] Ready <tag>\x00\x00";
        let observed = decode_fixture_literal_chat(SYSTEM_CHAT_ID, notice).unwrap().unwrap();
        assert_eq!(observed.surface, ChatSurface::Chat);
        assert_eq!(observed.text, "[Local] Ready <tag>");

        let clear = b"\x0a\x08\x00\x04type\x00\x04text\x08\x00\x04text\x00\x00\x00";
        let bar = decode_fixture_literal_chat(ACTION_BAR_ID, clear).unwrap().unwrap();
        assert_eq!(bar.surface, ChatSurface::ActionBar);
        assert!(bar.text.is_empty());

        for denied in [
            &b"\x0a\x08\x00\x04type\x00\x04item\x08\x00\x04text\x00\x01X\x00\x00"[..],
            &b"\x0a\x08\x00\x04type\x00\x04text\x08\x00\x04type\x00\x04text\x08\x00\x04text\x00\x01X\x00\x00"[..],
            &b"\x0a\x08\x00\x04type\x00\x04text\x08\x00\x04text\x00\x01X\x08\x00\x05color\x00\x03red\x00\x00"[..],
        ] {
            assert_eq!(decode_fixture_literal_chat(SYSTEM_CHAT_ID, denied), Ok(None));
        }
    }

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

    #[test]
    fn distinguishes_wire_chat_overlay_and_actionbar_without_relaxing_structure() {
        let chat = decode_fixture_literal_chat(SYSTEM_CHAT_ID, b"\x08\0\x03<A>\0")
            .unwrap()
            .unwrap();
        assert_eq!(chat.surface, ChatSurface::Chat);
        assert_eq!(
            decode_fixture_literal_chat(ACTION_BAR_ID, b"\x08\0\0")
                .unwrap()
                .unwrap()
                .text,
            ""
        );
        assert_eq!(
            decode_fixture_literal_chat(SYSTEM_CHAT_ID, b"\x08\0\0\0"),
            Ok(None)
        );
        assert_eq!(chat.text, "<A>");
        assert!(!format!("{chat:?}").contains("<A>"));
        for (id, wire) in [
            (SYSTEM_CHAT_ID, &b"\x08\0\x03<A>\x01"[..]),
            (ACTION_BAR_ID, &b"\x08\0\x03<A>"[..]),
        ] {
            let line = decode_fixture_literal_chat(id, wire).unwrap().unwrap();
            assert_eq!(line.surface, ChatSurface::ActionBar);
            assert_eq!(line.text, "<A>");
            assert_eq!(discard_chat(id, wire), Ok(()));
        }
        for (id, wire, expected) in [
            (
                SYSTEM_CHAT_ID,
                &b"\x08\0\x03<A>\x02"[..],
                SystemChatError::InvalidOverlay,
            ),
            (
                ACTION_BAR_ID,
                &b"\x08\0\x03<A>\0"[..],
                SystemChatError::TrailingBytes,
            ),
            (
                ACTION_BAR_ID,
                &b"\x08\0\x03<A"[..],
                SystemChatError::Truncated,
            ),
            (
                ACTION_BAR_ID,
                &b"\x08\0\x01\xff"[..],
                SystemChatError::InvalidText,
            ),
            (
                0x58,
                &b"\x08\0\x03<A>"[..],
                SystemChatError::UnsupportedPacket(0x58),
            ),
        ] {
            assert_eq!(decode_fixture_literal_chat(id, wire), Err(expected));
        }
        assert_eq!(
            crate::play::decode_clientbound_packet(ACTION_BAR_ID, b"\x08\0\x03<A>\0"),
            Err(crate::play::PlayError::SystemChat(
                SystemChatError::TrailingBytes
            )),
        );
    }

    #[test]
    fn flattens_nested_literal_extras_in_codec_order_not_compound_key_order() {
        // extra precedes the parent text on the wire. The final order follows semantics.
        let nested = b"\x0a\x09\0\x05extra\x0a\0\0\0\x02\
                        \x08\0\x04text\0\x06nested\0\
                        \x08\0\x04text\0\x01 \x09\0\x05extra\x08\0\0\0\x01\0\x08<b>x</b>\0\
                        \x08\0\x04text\0\x08Fixture \0";
        let line = decode_fixture_literal_chat(ACTION_BAR_ID, nested)
            .unwrap()
            .unwrap();
        assert_eq!(line.text, "Fixture nested <b>x</b>");
    }

    #[test]
    fn supported_structural_text_can_be_entirely_inert_under_preview_whitelist() {
        for body in [
            &b"\x09\x08\0\0\0\x01\0\x02Hi"[..], // receipt-only root list
            &b"\x08\0\x02  "[..],
            &b"\x08\0\x02Hi"[..], // positive control handled below
            &b"\x08\0\x03H\ni"[..],
            &b"\x08\0\x02\xc3\xa9"[..], // modified UTF-8 accepted structurally
            &b"\x08\0\x02\xc0\x80"[..], // Java modified UTF-8 encoded NUL
            &b"\x0a\x08\0\x04text\0\x02Hi\x08\0\x04text\0\x03bye\0"[..],
            &b"\x0a\x08\0\x09translate\0\x02Hi\0"[..],
            &b"\x0a\x08\0\x04text\0\x02Hi\x08\0\x05color\0\x03red\0"[..],
            &b"\x0a\x08\0\x04text\0\x02Hi\x09\0\x05extra\x0a\0\0\0\x01\
                 \x08\0\x04text\0\x01X\x0a\0\x0bclick_event\0\0\0"[..],
            &b"\x0a\x08\0\x04text\0\x02Hi\x09\0\x05extra\x0a\0\0\0\x01\
                 \x08\0\x04text\0\x01X\x0a\0\x0bhover_event\0\0\0"[..],
        ] {
            assert_eq!(discard_chat(ACTION_BAR_ID, body), Ok(()));
            let projected = decode_fixture_literal_chat(ACTION_BAR_ID, body).unwrap();
            if body == b"\x08\0\x02Hi" {
                assert_eq!(projected.unwrap().text, "Hi");
            } else {
                assert_eq!(projected, None);
            }
        }
    }

    #[test]
    fn preview_bytes_nodes_and_depth_do_not_relax_structural_or_display_limits() {
        let mut body = vec![8, 1, 0];
        body.extend([b'x'; 256]);
        assert_eq!(
            decode_fixture_literal_chat(ACTION_BAR_ID, &body)
                .unwrap()
                .unwrap()
                .text
                .len(),
            256
        );
        body[2] = 1;
        body.push(b'x');
        assert_eq!(decode_fixture_literal_chat(ACTION_BAR_ID, &body), Ok(None));

        let mut children = b"\x0a\x08\0\x04text\0\x01X\x09\0\x05extra\x08\0\0\0\x20".to_vec();
        for _ in 0..32 {
            children.extend(b"\0\0");
        }
        children.push(0);
        assert_eq!(discard_chat(ACTION_BAR_ID, &children), Ok(()));
        assert_eq!(
            decode_fixture_literal_chat(ACTION_BAR_ID, &children),
            Ok(None)
        );

        let leaf = b"\x08\0\x04text\0\x01X\0";
        let mut deep = vec![10];
        for _ in 0..9 {
            deep.extend(b"\x08\0\x04text\0\x01X\x09\0\x05extra\x0a\0\0\0\x01");
        }
        deep.extend(leaf);
        deep.extend([0; 9]);
        assert_eq!(discard_chat(ACTION_BAR_ID, &deep), Ok(()));
        assert_eq!(decode_fixture_literal_chat(ACTION_BAR_ID, &deep), Ok(None));
    }
}
