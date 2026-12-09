//! Receipt-only validation of Java 26.2 (776) Play command metadata.
//! Packet ID, payload and argument IDs: mc26-data v0.262.2
//! `packets.json`, `packet_schema.json`, and `registries.json`.
//! No command metadata is returned, interpreted, retained, or echoed.

use crate::protocol::{decode_varint, DecodeError};
use std::ops::Range;

pub const CLIENTBOUND_COMMANDS: i32 = 0x10;

const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_NODES: usize = 16_384;
const MAX_CHILD_REFS: usize = 65_536;
const MAX_STRING_UNITS: usize = 32_767;

#[derive(Debug, Eq, PartialEq)]
pub enum CommandTreeError {
    TooLarge,
    Truncated,
    InvalidVarInt,
    InvalidCount,
    InvalidNodeFlags,
    InvalidReference,
    InvalidRoot,
    CyclicReferences,
    InvalidString,
    InvalidIdentifier,
    UnsupportedArgument,
    InvalidArgumentProperties,
    TrailingBytes,
}

struct Node {
    kind: u8,
    children: Range<usize>,
    redirect: Option<usize>,
}

/// Validates a packet payload after the packet ID, then discards it.
pub fn validate_commands(body: &[u8]) -> Result<(), CommandTreeError> {
    use CommandTreeError::*;
    if body.len() > MAX_BODY_BYTES {
        return Err(TooLarge);
    }
    let mut reader = Reader(body);
    let count = reader.count(MAX_NODES)?;
    if count == 0 {
        return Err(InvalidRoot);
    }
    // Each entry needs at least flags and a child count, plus one global root index.
    if count * 2 >= reader.0.len() {
        return Err(Truncated);
    }

    let mut nodes = Vec::with_capacity(count);
    let mut children = Vec::new();
    for _ in 0..count {
        let flags = reader.byte()?;
        let kind = flags & 3;
        if flags & !0x1f != 0
            || kind == 3
            || kind != 2 && flags & 0x10 != 0
            || kind == 0 && flags != 0
        {
            return Err(InvalidNodeFlags);
        }
        let start = children.len();
        let child_count = reader.count(MAX_CHILD_REFS - start)?;
        if child_count > reader.0.len() {
            return Err(Truncated);
        }
        for _ in 0..child_count {
            children.push(reader.reference(count)?);
        }
        let redirect = if flags & 8 != 0 {
            Some(reader.reference(count)?)
        } else {
            None
        };
        if kind != 0 {
            reader.string()?;
        }
        if kind == 2 {
            reader.argument()?;
            if flags & 0x10 != 0 {
                reader.identifier()?;
            }
        }
        nodes.push(Node {
            kind,
            children: start..children.len(),
            redirect,
        });
    }

    let root = reader.reference(count)?;
    if !reader.0.is_empty() {
        return Err(TrailingBytes);
    }
    if nodes[root].kind != 0 || nodes.iter().filter(|node| node.kind == 0).count() != 1 {
        return Err(InvalidRoot);
    }

    // Validate the two edge relations separately. A real command such as
    // `execute run` redirects from a descendant back to the root; combined
    // cycle detection would reject that valid command-tree structure.
    if !acyclic(&nodes, |node| {
        children[node.children.clone()].iter().copied()
    }) || !acyclic(&nodes, |node| node.redirect.into_iter())
    {
        return Err(CyclicReferences);
    }
    Ok(())
}

fn acyclic<T: Iterator<Item = usize>>(nodes: &[Node], edges: impl Fn(&Node) -> T) -> bool {
    let mut incoming = vec![0usize; nodes.len()];
    for node in nodes {
        for edge in edges(node) {
            incoming[edge] += 1;
        }
    }
    let mut pending: Vec<_> = incoming
        .iter()
        .enumerate()
        .filter_map(|(i, degree)| (*degree == 0).then_some(i))
        .collect();
    let mut removed = 0;
    while let Some(entry) = pending.pop() {
        removed += 1;
        for edge in edges(&nodes[entry]) {
            incoming[edge] -= 1;
            if incoming[edge] == 0 {
                pending.push(edge);
            }
        }
    }
    removed == nodes.len()
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], CommandTreeError> {
        if n > self.0.len() {
            return Err(CommandTreeError::Truncated);
        }
        let (bytes, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8, CommandTreeError> {
        Ok(self.take(1)?[0])
    }

    fn varint(&mut self) -> Result<i32, CommandTreeError> {
        let (value, used) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => CommandTreeError::Truncated,
            DecodeError::Overflow => CommandTreeError::InvalidVarInt,
        })?;
        self.0 = &self.0[used..];
        Ok(value)
    }

    fn count(&mut self, max: usize) -> Result<usize, CommandTreeError> {
        usize::try_from(self.varint()?)
            .ok()
            .filter(|count| *count <= max)
            .ok_or(CommandTreeError::InvalidCount)
    }

    fn reference(&mut self, nodes: usize) -> Result<usize, CommandTreeError> {
        usize::try_from(self.varint()?)
            .ok()
            .filter(|index| *index < nodes)
            .ok_or(CommandTreeError::InvalidReference)
    }

    fn string(&mut self) -> Result<&'a str, CommandTreeError> {
        let len = self.count(MAX_STRING_UNITS * 3)?;
        let text =
            std::str::from_utf8(self.take(len)?).map_err(|_| CommandTreeError::InvalidString)?;
        if text.encode_utf16().count() > MAX_STRING_UNITS {
            return Err(CommandTreeError::InvalidString);
        }
        Ok(text)
    }

    fn identifier(&mut self) -> Result<(), CommandTreeError> {
        let text = self.string()?;
        let (namespace, path) = text.split_once(':').unwrap_or(("", text));
        let common =
            |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.');
        if path.is_empty()
            || !namespace.bytes().all(common)
            || !path.bytes().all(|b| common(b) || b == b'/')
        {
            return Err(CommandTreeError::InvalidIdentifier);
        }
        Ok(())
    }

    fn flagged_number(&mut self, width: usize) -> Result<(), CommandTreeError> {
        let flags = self.byte()?;
        if flags & !3 != 0 {
            return Err(CommandTreeError::InvalidArgumentProperties);
        }
        self.take(flags.count_ones() as usize * width)?;
        Ok(())
    }

    fn argument(&mut self) -> Result<(), CommandTreeError> {
        use CommandTreeError::*;
        match self.varint()? {
            1 | 3 => self.flagged_number(4)?, // Brigadier float/integer
            2 | 4 => self.flagged_number(8)?, // Brigadier double/long
            5 => {
                if !(0..=2).contains(&self.varint()?) {
                    return Err(InvalidArgumentProperties);
                }
            }
            6 => {
                // minecraft:entity: single entity and players-only flags.
                if self.byte()? & !3 != 0 {
                    return Err(InvalidArgumentProperties);
                }
            }
            31 => {
                // minecraft:score_holder: allows multiple holders.
                if self.byte()? & !1 != 0 {
                    return Err(InvalidArgumentProperties);
                }
            }
            43 => {
                self.take(4)?; // minecraft:time minimum, signed big endian
            }
            44..=48 => self.identifier()?, // resource[_or_tag][_key], resource_selector
            0 | 7..=30 | 32..=42 | 49..=56 => {} // verified empty templates
            _ => return Err(UnsupportedArgument),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_varint;

    fn varint(value: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        encode_varint(value as i32, &mut bytes);
        bytes
    }

    // Root -> "help"; argument "topic" includes a string template and
    // minecraft:ask_server; "run" under "help" redirects to the root.
    const TREE: &[u8] = b"\x04\x00\x01\x01\x05\x02\x02\x03\x04help\x16\x00\x05topic\x05\x02\x14minecraft:ask_server\x09\x00\x00\x03run\x00";

    #[test]
    fn validates_realistic_nodes_without_exposing_metadata() {
        assert_eq!(CLIENTBOUND_COMMANDS, 0x10);
        assert_eq!(validate_commands(TREE), Ok(()));
        assert_eq!(
            validate_commands(b"\x02\x00\x01\x01\x05\x00\x04help\x00"),
            Ok(())
        );
        // The root index is explicit, not necessarily zero.
        assert_eq!(
            validate_commands(b"\x02\x05\x00\x04help\x00\x01\x00\x01"),
            Ok(())
        );
        for end in 0..TREE.len() {
            assert!(validate_commands(&TREE[..end]).is_err(), "cut at {end}");
        }
    }

    #[test]
    fn rejects_out_of_bounds_nonroot_and_cyclic_refs() {
        use CommandTreeError::*;
        assert_eq!(
            validate_commands(b"\x02\x00\x01\x02\x05\x00\x01a\x00"),
            Err(InvalidReference)
        );
        assert_eq!(
            validate_commands(b"\x02\x00\x01\x01\x05\x00\x01a\x01"),
            Err(InvalidRoot)
        );
        assert_eq!(
            validate_commands(b"\x02\x00\x01\x01\x01\x01\x00\x01a\x00"),
            Err(CyclicReferences)
        );
        assert_eq!(
            validate_commands(b"\x02\x00\x01\x01\x09\x00\x01\x01a\x00"),
            Err(CyclicReferences)
        );
        assert_eq!(
            validate_commands(b"\x02\x00\x01\x01\x00\x00\x00"),
            Err(InvalidRoot)
        );
    }

    fn argument_packet(parser: u8, properties: &[u8]) -> Vec<u8> {
        let mut body = vec![2, 0, 1, 1, 2, 0, 1, b'x', parser];
        body.extend_from_slice(properties);
        body.push(0);
        body
    }

    #[test]
    fn exact_parser_ids_distinguish_property_widths_and_custom_ids() {
        use CommandTreeError::*;
        let samples: &[(u8, &[u8])] = &[
            (0, &[]),
            (1, &[1, 0xbf, 0x80, 0, 0]),
            (2, &[2, 0x3f, 0xf0, 0, 0, 0, 0, 0, 0]),
            (3, &[3, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 9]),
            (4, &[1, 0, 0, 0, 0, 0, 0, 0, 7]),
            (5, &[0]),
            (6, &[3]),
            (31, &[1]),
            (43, &[0, 0, 0, 1]),
            (44, b"\x08item/tag"),
            (45, b"\x09minecraft"),
            (46, b"\x0eminecraft:item"),
            (47, b"\x01a"),
            (48, b"\x04:abc"),
            (49, &[]),
            (56, &[]),
        ];
        for (id, properties) in samples {
            assert_eq!(
                validate_commands(&argument_packet(*id, properties)),
                Ok(()),
                "parser {id}"
            );
        }
        for id in [57, 64, 127] {
            assert_eq!(
                validate_commands(&argument_packet(id, &[])),
                Err(UnsupportedArgument)
            );
        }
        for (id, invalid) in [(1, 4), (5, 3), (6, 4), (31, 2)] {
            assert_eq!(
                validate_commands(&argument_packet(id, &[invalid])),
                Err(InvalidArgumentProperties)
            );
        }
        assert_eq!(
            validate_commands(&argument_packet(48, b"\x04a:b:")),
            Err(InvalidIdentifier)
        );
    }

    #[test]
    fn bounds_and_flags_are_checked_before_processing_data() {
        use CommandTreeError::*;
        assert_eq!(
            validate_commands(&vec![0; MAX_BODY_BYTES + 1]),
            Err(TooLarge)
        );
        assert_eq!(validate_commands(&varint(MAX_NODES + 1)), Err(InvalidCount));
        assert_eq!(validate_commands(&[1, 0xff, 0, 0]), Err(InvalidNodeFlags));
        assert_eq!(validate_commands(&[1, 0x10, 0, 0]), Err(InvalidNodeFlags));
        assert_eq!(
            validate_commands(&[0xff, 0xff, 0xff, 0xff, 0x10]),
            Err(InvalidVarInt)
        );
        assert_eq!(validate_commands(&[1, 0, 0, 0, 0]), Err(TrailingBytes));
        assert_eq!(
            validate_commands(b"\x02\x00\x01\x01\x05\x00\x01\xff\x00"),
            Err(InvalidString)
        );

        let mut over_budget = vec![1, 0];
        over_budget.extend_from_slice(&varint(MAX_CHILD_REFS + 1));
        over_budget.push(0);
        assert_eq!(validate_commands(&over_budget), Err(InvalidCount));
    }

    #[test]
    fn handles_a_deep_chain_without_using_call_stack_depth() {
        let mut chain = varint(MAX_NODES);
        for i in 0..MAX_NODES {
            chain.push(u8::from(i != 0));
            chain.push(u8::from(i + 1 < MAX_NODES));
            if i + 1 < MAX_NODES {
                encode_varint((i + 1) as i32, &mut chain);
            }
            if i != 0 {
                chain.extend_from_slice(b"\x01x");
            }
        }
        chain.push(0);
        assert_eq!(validate_commands(&chain), Ok(()));
    }
}
