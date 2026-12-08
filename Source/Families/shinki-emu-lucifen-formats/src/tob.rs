use crate::sob::{Relocation, RelocationTable, decode_relocations, word};
use std::{collections::BTreeMap, io};

/// The scene directory in SCRIPT/TGS_INIT.DAT gives each TOB its numeric
/// position, the size of its label table, and the number of menu entries.
pub struct TobSceneIndex {
    scenes: BTreeMap<String, TobScene>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TobScene {
    pub id: usize,
    pub labels: usize,
    pub choices: usize,
}

impl TobSceneIndex {
    pub fn parse(mut bytes: &[u8]) -> io::Result<Self> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Lucifen TOB0 scene index",
            )
        };
        let count = word(bytes, 0).ok_or_else(invalid)? as usize;
        bytes = bytes.get(4..).ok_or_else(invalid)?;
        if count > bytes.len() / 10 {
            return Err(invalid());
        }
        let mut scenes = BTreeMap::new();
        for id in 0..count {
            let length = usize::from(take(&mut bytes, 1).ok_or_else(invalid)?[0]);
            let name = take(&mut bytes, length)
                .and_then(|field| field.strip_suffix(&[0]))
                .and_then(|field| std::str::from_utf8(field).ok())
                .ok_or_else(invalid)?;
            let name = crate::member_key(name)?;
            if name.contains('/') {
                return Err(invalid());
            }
            let fields = take(&mut bytes, 8).ok_or_else(invalid)?;
            let scene = TobScene {
                id,
                labels: word(fields, 0).ok_or_else(invalid)? as usize,
                choices: word(fields, 4).ok_or_else(invalid)? as usize,
            };
            if scenes.insert(name, scene).is_some() {
                return Err(invalid());
            }
        }
        if !bytes.is_empty() {
            return Err(invalid());
        }
        Ok(Self { scenes })
    }

    pub fn scene(&self, name: &str) -> Option<TobScene> {
        self.scenes.get(name).copied()
    }
}

/// The table immediately preceding the TOB0 command stream contains relative
/// positions for labelled blocks. Using the command boundary matters because
/// the stored table size includes the first four bytes of the stream.
pub struct Tob<'a> {
    labels: &'a [u8],
    commands: &'a [u8],
}

#[derive(Debug)]
pub struct TobCommand<'a> {
    pub opcode: u32,
    pub qualifier: TobQualifier<'a>,
    argument_count: u8,
    payload: &'a [u8],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TobQualifier<'a> {
    None,
    Words([u32; 2]),
    Embedded { first: &'a [u8], second: &'a [u8] },
}

#[derive(Debug)]
pub struct TobRecord<'a> {
    pub offset: usize,
    pub kind: TobRecordKind<'a>,
}

#[derive(Debug)]
pub enum TobRecordKind<'a> {
    Command(TobCommand<'a>),
    Statement {
        metadata: &'a [u8],
        program: &'a [u8],
    },
    Text(&'a [u8]),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TobOperand<'a> {
    Omitted,
    Integer(i32),
    Bytes(&'a [u8]),
    TaggedInteger { tag: u8, value: i32 },
    Embedded { first: &'a [u8], second: &'a [u8] },
}

/// Inline SOB wordcode and its relocation table. TOB expressions use one
/// count byte per relocation group, while standalone statements use words.
pub struct TobProgram<'a> {
    pub image: &'a [u8],
    relocations: &'a [u8],
    table: RelocationTable,
}

impl<'a> TobProgram<'a> {
    pub fn expression(image: &'a [u8], relocations: &'a [u8]) -> Self {
        Self {
            image,
            relocations,
            table: RelocationTable::TobExpression,
        }
    }

    pub fn statement(image: &'a [u8], relocations: &'a [u8]) -> Self {
        Self {
            image,
            relocations,
            table: RelocationTable::TobStatement,
        }
    }

    pub fn relocations(&self) -> io::Result<BTreeMap<u32, Relocation>> {
        decode_relocations(self.relocations, self.image, self.table)
    }
}

impl<'a> TobCommand<'a> {
    pub fn operands(&self) -> io::Result<Vec<TobOperand<'a>>> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Lucifen TOB0 operand record",
            )
        };
        let mut rest = self.payload;
        let mut operands = Vec::with_capacity(self.argument_count.into());
        for _ in 0..self.argument_count {
            operands.push(read_operand(&mut rest).ok_or_else(invalid)?);
        }
        if !rest.is_empty() {
            return Err(invalid());
        }
        Ok(operands)
    }

    pub fn count_choice_entries(&self, operands: &[TobOperand<'_>]) -> io::Result<usize> {
        if self.opcode != 13 {
            return Ok(0);
        }
        // The two numeric operands enclose eight possible labels.
        if operands.len() == 10
            && matches!(operands[0], TobOperand::Integer(_))
            && matches!(operands[9], TobOperand::Integer(_))
            && operands[1..9]
                .iter()
                .all(|operand| matches!(operand, TobOperand::Omitted | TobOperand::Bytes(_)))
        {
            return Ok(operands[1..9]
                .iter()
                .filter(|operand| matches!(operand, TobOperand::Bytes(_)))
                .count());
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Lucifen TOB0 choice command",
        ))
    }
}

impl<'a> Tob<'a> {
    pub fn parse(bytes: &'a [u8]) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid Lucifen TOB0 tables");
        if bytes.get(..4) != Some(b"TOB0") {
            return Err(invalid());
        }
        let header_size = word(bytes, 4).ok_or_else(invalid)? as usize;
        let header_end = 8usize.checked_add(header_size).ok_or_else(invalid)?;
        let metadata = bytes.get(8..header_end).ok_or_else(invalid)?;
        let table_word = metadata.len().checked_sub(4).ok_or_else(invalid)?;
        let table_size = word(metadata, table_word).ok_or_else(invalid)? as usize;
        let table_end = header_end
            .checked_add(table_size.checked_sub(4).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        let table = bytes.get(header_end..table_end).ok_or_else(invalid)?;
        let label_count = word(table, 0).ok_or_else(invalid)? as usize;
        let labels = table.get(4..).ok_or_else(invalid)?;
        if labels.len() != label_count.checked_mul(4).ok_or_else(invalid)? {
            return Err(invalid());
        }
        let commands = bytes.get(table_end..).ok_or_else(invalid)?;
        if commands.last() != Some(&0) {
            return Err(invalid());
        }
        for &offset in labels.as_chunks::<4>().0 {
            let position = u32::from_le_bytes(offset) as usize;
            read_command(commands.get(position..).ok_or_else(invalid)?).ok_or_else(invalid)?;
        }
        Ok(Self { labels, commands })
    }

    pub fn label_count(&self) -> usize {
        self.labels.len() / 4
    }

    pub fn label_offset(&self, index: usize) -> Option<usize> {
        word(self.labels, index.checked_mul(4)?).map(|position| position as usize)
    }

    pub fn stream(&self) -> &'a [u8] {
        self.commands
    }

    pub fn records(&self) -> impl Iterator<Item = io::Result<TobRecord<'a>>> + use<'a> {
        let commands = self.commands;
        let mut offset = 0;
        std::iter::from_fn(move || {
            if offset > commands.len() {
                return None;
            }
            match TobRecord::read(commands, offset) {
                Ok(Some((record, next))) => {
                    offset = next;
                    Some(Ok(record))
                }
                Ok(None) => None,
                Err(error) => {
                    offset = commands.len() + 1;
                    Some(Err(error))
                }
            }
        })
    }
}

impl<'a> TobRecord<'a> {
    pub fn read(stream: &'a [u8], offset: usize) -> io::Result<Option<(Self, usize)>> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid Lucifen TOB0 record at offset {offset}"),
            )
        };
        let bytes = stream.get(offset..).ok_or_else(invalid)?;
        if bytes == [0] {
            return Ok(None);
        }
        let (kind, length) = read_record(bytes).ok_or_else(invalid)?;
        Ok(Some((Self { offset, kind }, offset + length)))
    }
}

fn read_record(bytes: &[u8]) -> Option<(TobRecordKind<'_>, usize)> {
    if bytes.starts_with(b"[ ") {
        let (command, end) = read_command(bytes)?;
        return Some((TobRecordKind::Command(command), end));
    }
    if bytes.starts_with(b"[s") {
        let start = 7usize.checked_add(word(bytes, 2)? as usize)?;
        let end = start.checked_add(word(bytes, start)? as usize)?;
        let metadata = bytes.get(6..start)?;
        let program = bytes.get(start.checked_add(4)?..end)?;
        return Some((TobRecordKind::Statement { metadata, program }, end));
    }
    let mut end = 0;
    while let Some(&byte) = bytes.get(end) {
        let rest = &bytes[end..];
        if byte == 0 || rest.starts_with(b"[ ") || rest.starts_with(b"[s") {
            break;
        }
        // An opening bracket can be the trail byte of a Shift JIS character.
        end += if matches!(byte, 0x81..=0x9f | 0xe0..=0xfc) {
            2
        } else {
            1
        };
    }
    if end == 0 {
        return None;
    }
    Some((TobRecordKind::Text(bytes.get(..end)?), end))
}

fn read_command(bytes: &[u8]) -> Option<(TobCommand<'_>, usize)> {
    if !bytes.starts_with(b"[ ") {
        return None;
    }
    let opcode = word(bytes, 2)?;
    let (qualifier, start) = match *bytes.get(6)? {
        1 => (TobQualifier::None, 7),
        2 => (TobQualifier::Words([word(bytes, 7)?, word(bytes, 11)?]), 15),
        3 => {
            let mut rest = bytes.get(7..)?;
            let (first, second) = read_embedded(&mut rest)?;
            (
                TobQualifier::Embedded { first, second },
                bytes.len() - rest.len(),
            )
        }
        _ => return None,
    };
    // The operand span starts at its own length field, after any qualifier.
    let end = start.checked_add(word(bytes, start)? as usize)?;
    let arguments = bytes.get(start.checked_add(4)?..end)?;
    let (&argument_count, payload) = arguments.split_first()?;
    Some((
        TobCommand {
            opcode,
            qualifier,
            argument_count,
            payload,
        },
        end,
    ))
}

fn read_operand<'a>(rest: &mut &'a [u8]) -> Option<TobOperand<'a>> {
    let tag = take(rest, 1)?[0];
    Some(match tag {
        0 => TobOperand::Omitted,
        1 => match take(rest, 1)?[0] {
            0 => TobOperand::Integer(read_integer(rest)?),
            1 => {
                let length = read_operand_length(rest)?;
                TobOperand::Bytes(take(rest, length)?)
            }
            3 => {
                let (first, second) = read_embedded(rest)?;
                TobOperand::Embedded { first, second }
            }
            _ => return None,
        },
        2 => TobOperand::TaggedInteger {
            tag,
            value: read_integer(rest)?,
        },
        255 if take(rest, 1)?[0] == 0 => TobOperand::TaggedInteger {
            tag,
            value: read_integer(rest)?,
        },
        _ => return None,
    })
}

fn read_embedded<'a>(rest: &mut &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
    let length = read_operand_length(rest)?;
    let first = take(rest, length)?;
    if take(rest, 1)?[0] != 0 {
        return None;
    }
    let length = read_operand_length(rest)?.checked_sub(2)?;
    Some((first, take(rest, length)?))
}

fn take<'a>(rest: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
    let (value, next) = rest.split_at_checked(length)?;
    *rest = next;
    Some(value)
}

fn read_integer(rest: &mut &[u8]) -> Option<i32> {
    Some(i32::from_le_bytes(take(rest, 4)?.try_into().ok()?))
}

fn read_operand_length(rest: &mut &[u8]) -> Option<usize> {
    Some(u16::from_le_bytes(take(rest, 2)?.try_into().ok()?).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_scene_ordinals_and_rejects_duplicate_names() {
        let mut bytes = 1u32.to_le_bytes().to_vec();
        bytes.extend(b"\x04A_1\0");
        bytes.extend(25u32.to_le_bytes());
        bytes.extend(2u32.to_le_bytes());
        let scene = TobSceneIndex::parse(&bytes).unwrap().scene("a_1").unwrap();
        assert_eq!(
            scene,
            TobScene {
                id: 0,
                labels: 25,
                choices: 2
            }
        );
        let entry = bytes[4..].to_vec();
        bytes[..4].copy_from_slice(&2u32.to_le_bytes());
        bytes.extend(entry);
        assert!(TobSceneIndex::parse(&bytes).is_err());
    }

    #[test]
    fn toc_length_includes_four_bytes_of_the_first_command() {
        let mut bytes = b"TOB0".to_vec();
        for value in [8u32, 0, 12, 1, 12] {
            bytes.extend(value.to_le_bytes());
        }
        for opcode in [18u32, 16] {
            bytes.extend(b"[ ");
            bytes.extend(opcode.to_le_bytes());
            bytes.extend([1, 5, 0, 0, 0, 0]);
        }
        bytes.push(0);
        let script = Tob::parse(&bytes).unwrap();
        assert_eq!(script.label_count(), 1);
        assert_eq!(script.label_offset(0), Some(12));
        let first = script.records().next().unwrap().unwrap();
        assert!(matches!(
            first.kind,
            TobRecordKind::Command(TobCommand { opcode: 18, .. })
        ));
        bytes.truncate(bytes.len() - 2);
        assert!(Tob::parse(&bytes).is_err());
    }

    #[test]
    fn reads_qualified_commands_and_statements_at_their_own_boundaries() {
        let mut bytes = b"TOB0".to_vec();
        for value in [8u32, 0, 8, 0] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(b"[ \0\0\0\0\x02");
        for value in [0x10bu32, 0, 11] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend([1, 1, 0, 60, 0, 0, 0]);
        bytes.extend([0x81, b'[', b' ']);
        bytes.extend(b"[ \x08\0\0\0\x03\x02\0[ \0\x03\0x");
        bytes.extend([6, 0, 0, 0, 1, 0]);
        bytes.extend(b"[s\x02\0\0\0abc\x06\0\0\0[ \0");

        let script = Tob::parse(&bytes).unwrap();
        let records = script.records().collect::<io::Result<Vec<_>>>().unwrap();
        let [branch, text, qualified, statement] = records.as_slice() else {
            panic!("expected four TOB0 records");
        };
        let TobRecordKind::Command(branch) = &branch.kind else {
            panic!("expected a qualified command");
        };
        assert_eq!(branch.qualifier, TobQualifier::Words([0x10b, 0]));
        assert_eq!(branch.operands().unwrap(), [TobOperand::Integer(60)]);
        assert_eq!(text.offset, 26);
        assert!(matches!(
            text.kind,
            TobRecordKind::Text(&[0x81, b'[', b' '])
        ));
        let TobRecordKind::Command(qualified) = &qualified.kind else {
            panic!("expected a command with embedded data");
        };
        assert_eq!(
            qualified.qualifier,
            TobQualifier::Embedded {
                first: b"[ ",
                second: b"x"
            }
        );
        assert!(matches!(
            statement.kind,
            TobRecordKind::Statement {
                metadata: b"abc",
                program: b"[ "
            }
        ));
    }

    #[test]
    fn decodes_mixed_operands_and_rejects_an_incomplete_embedded_block() {
        let bytes = [
            0, // omitted
            1, 0, 5, 0, 0, 0, // integer
            1, 1, 2, 0, b'x', 0, // byte string
            2, 9, 0, 0, 0, // tagged integer
            255, 0, 4, 0, 0, 0, // extended tagged integer
            1, 3, 2, 0, 7, 8, 0, 3, 0, 9,
        ];
        let command = TobCommand {
            opcode: 1,
            qualifier: TobQualifier::None,
            argument_count: 6,
            payload: &bytes,
        };
        assert_eq!(
            command.operands().unwrap(),
            [
                TobOperand::Omitted,
                TobOperand::Integer(5),
                TobOperand::Bytes(b"x\0"),
                TobOperand::TaggedInteger { tag: 2, value: 9 },
                TobOperand::TaggedInteger { tag: 255, value: 4 },
                TobOperand::Embedded {
                    first: &[7, 8],
                    second: &[9]
                },
            ]
        );
        let truncated = TobCommand {
            payload: &bytes[..bytes.len() - 1],
            ..command
        };
        assert!(truncated.operands().is_err());
    }
}
