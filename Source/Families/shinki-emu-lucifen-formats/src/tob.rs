use crate::sob::word;
use std::io;

/// The table immediately preceding the TOB0 command stream contains relative
/// positions for labelled blocks. Using the command boundary matters because
/// the stored table size includes the first four bytes of the stream.
pub struct Tob<'a> {
    labels: &'a [u8],
    commands: &'a [u8],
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
        if commands.len() < 6
            || !commands.starts_with(b"[ ")
            || labels.as_chunks::<4>().0.iter().any(|offset| {
                let offset = u32::from_le_bytes(*offset) as usize;
                !commands
                    .get(offset..)
                    .is_some_and(|stream| stream.starts_with(b"[ "))
            })
        {
            return Err(invalid());
        }
        Ok(Self { labels, commands })
    }

    pub fn label_count(&self) -> usize {
        self.labels.len() / 4
    }

    pub fn entry_command(&self) -> u32 {
        word(self.commands, 2).expect("validated command header")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toc_length_includes_four_bytes_of_the_first_command() {
        let mut bytes = b"TOB0".to_vec();
        for value in [8u32, 0, 12, 1, 4] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(b"[ ab[ cd");
        let script = Tob::parse(&bytes).unwrap();
        assert_eq!(script.label_count(), 1);
        assert_eq!(script.entry_command(), u32::from_le_bytes(*b"ab[ "));
        bytes[20..24].copy_from_slice(&5u32.to_le_bytes());
        assert!(Tob::parse(&bytes).is_err());
    }
}
