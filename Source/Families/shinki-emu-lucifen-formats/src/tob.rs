use crate::sob::word;
use std::io;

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
    argument_count: Option<u8>,
    payload: &'a [u8],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TobOperand<'a> {
    Omitted,
    Integer(i32),
    Bytes(&'a [u8]),
    TaggedInteger { tag: u8, value: i32 },
    Embedded { first: &'a [u8], second: &'a [u8] },
}

impl<'a> TobCommand<'a> {
    pub fn operands(&self) -> io::Result<Option<Vec<TobOperand<'a>>>> {
        let Some(count) = self.argument_count else {
            return Ok(None);
        };
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Lucifen TOB0 operand record",
            )
        };
        let mut rest = self.payload;
        let mut operands = Vec::with_capacity(count.into());
        for _ in 0..count {
            operands.push(read_operand(&mut rest).ok_or_else(invalid)?);
        }
        if !rest.is_empty() {
            return Err(invalid());
        }
        Ok(Some(operands))
    }

    pub fn payload_len(&self) -> usize {
        self.payload.len()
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
        for position in std::iter::once(0).chain(
            labels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|offset| u32::from_le_bytes(*offset) as usize),
        ) {
            read_command(commands.get(position..).ok_or_else(invalid)?).ok_or_else(invalid)?;
        }
        Ok(Self { labels, commands })
    }

    pub fn label_count(&self) -> usize {
        self.labels.len() / 4
    }

    pub fn entry_command(&self) -> TobCommand<'a> {
        read_command(self.commands).expect("validated command record")
    }
}

fn read_command(bytes: &[u8]) -> Option<TobCommand<'_>> {
    if !bytes.starts_with(b"[ ") {
        return None;
    }
    let opcode = word(bytes, 2)?;
    // The declared span starts at the length field and includes it.
    let end = 7usize.checked_add(word(bytes, 7)? as usize)?;
    let (argument_count, payload) = match *bytes.get(6)? {
        1 => (Some(*bytes.get(11)?), 12),
        2 => (None, 11),
        _ => return None,
    };
    Some(TobCommand {
        opcode,
        argument_count,
        payload: bytes.get(payload..end)?,
    })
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
                let length = read_operand_length(rest)?;
                let first = take(rest, length)?;
                if take(rest, 1)?[0] != 0 {
                    return None;
                }
                let length = read_operand_length(rest)?.checked_sub(2)?;
                TobOperand::Embedded {
                    first,
                    second: take(rest, length)?,
                }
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
        let script = Tob::parse(&bytes).unwrap();
        assert_eq!(script.label_count(), 1);
        assert_eq!(script.entry_command().opcode, 18);
        bytes.truncate(bytes.len() - 1);
        assert!(Tob::parse(&bytes).is_err());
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
            argument_count: Some(6),
            payload: &bytes,
        };
        assert_eq!(
            command.operands().unwrap().unwrap(),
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
