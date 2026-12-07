use object::{
    endian::LittleEndian as LE,
    pe::{self, RT_VERSION},
    pod::from_bytes,
    read::pe::{ResourceDirectory, ResourceNameOrId, SectionTable},
};
use std::collections::BTreeSet;

pub(super) fn descriptions(executable: &[u8]) -> BTreeSet<String> {
    version_descriptions(executable).unwrap_or_default()
}

fn version_descriptions(executable: &[u8]) -> Option<BTreeSet<String>> {
    let dos = pe::ImageDosHeader::parse(executable).ok()?;
    let offset = dos.nt_headers_offset() as usize;
    let rest = executable.get(offset..)?.strip_prefix(b"PE\0\0")?;
    let (header, rest) = from_bytes::<pe::ImageFileHeader>(rest).ok()?;
    let optional_size = usize::from(header.size_of_optional_header.get(LE));
    let optional = rest.get(..optional_size)?;
    let directory_offset = match *optional.first_chunk()? {
        [0x0b, 0x01] => size_of::<pe::ImageOptionalHeader32>(),
        [0x0b, 0x02] => size_of::<pe::ImageOptionalHeader64>(),
        _ => return None,
    };
    // Read the resource entry inside the declared optional header. Some
    // launchers store an inaccurate directory count or virtual resource size.
    let entry_size = size_of::<pe::ImageDataDirectory>();
    let resource_offset = directory_offset + entry_size * pe::IMAGE_DIRECTORY_ENTRY_RESOURCE;
    let (resource, _) =
        from_bytes::<pe::ImageDataDirectory>(optional.get(resource_offset..)?).ok()?;
    let section_offset = offset + 4 + size_of::<pe::ImageFileHeader>() + optional_size;
    let sections = SectionTable::parse(header, executable, section_offset as u64).ok()?;
    let mapped = sections.pe_data_at(executable, resource.virtual_address.get(LE))?;
    let directory =
        ResourceDirectory::new(&mapped[..mapped.len().min(resource.size.get(LE) as usize)]);

    let mut values = BTreeSet::new();
    let root = directory.root().ok()?;
    for kind in root
        .entries
        .iter()
        .filter(|entry| matches!(entry.name_or_id(), ResourceNameOrId::Id(id) if id == RT_VERSION))
    {
        let Some(names) = kind.data(directory).ok().and_then(|entry| entry.table()) else {
            continue;
        };
        for name in names.entries {
            let Some(languages) = name.data(directory).ok().and_then(|entry| entry.table()) else {
                continue;
            };
            for language in languages.entries {
                let Some(entry) = language.data(directory).ok().and_then(|entry| entry.data())
                else {
                    continue;
                };
                let Some(data) = sections
                    .pe_data_at(executable, entry.offset_to_data.get(LE))
                    .and_then(|tail| tail.get(..entry.size.get(LE) as usize))
                else {
                    continue;
                };
                if let Some(version) = VersionBlock::read(data)
                    && version.name == "VS_VERSION_INFO"
                {
                    values.extend(
                        version
                            .children()
                            .filter(|block| block.name == "StringFileInfo")
                            .flat_map(|strings| strings.children())
                            .flat_map(|language| language.children())
                            .filter(|field| field.name == "FileDescription")
                            .filter_map(|field| unicode(field.value)),
                    );
                }
            }
        }
    }
    Some(values)
}

struct VersionBlock<'a> {
    bytes: &'a [u8],
    name: String,
    value: &'a [u8],
    child_offset: usize,
}

impl<'a> VersionBlock<'a> {
    fn read(bytes: &'a [u8]) -> Option<Self> {
        let half = |offset| {
            let pair = bytes.get(offset..)?.first_chunk()?;
            Some(usize::from(u16::from_le_bytes(*pair)))
        };
        let bytes = bytes.get(..half(0)?)?;
        let name = bytes.get(6..)?;
        let name_len = name.chunks_exact(2).position(|pair| pair == [0, 0])? * 2;
        let start = (6 + name_len + 2).next_multiple_of(4);
        let value_len = if half(4)? == 1 {
            half(2)? * 2
        } else {
            half(2)?
        };
        let value = if value_len == 0 {
            &[]
        } else {
            bytes.get(start..start + value_len)?
        };
        Some(Self {
            bytes,
            name: unicode(&name[..name_len])?,
            value,
            child_offset: (start + value_len).next_multiple_of(4),
        })
    }

    fn children(&self) -> impl Iterator<Item = VersionBlock<'a>> + use<'a> {
        let mut tail = self.bytes.get(self.child_offset..).unwrap_or_default();
        std::iter::from_fn(move || {
            let block = Self::read(tail)?;
            tail = tail
                .get(block.bytes.len().next_multiple_of(4)..)
                .unwrap_or_default();
            Some(block)
        })
    }
}

fn unicode(bytes: &[u8]) -> Option<String> {
    let code_units: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .take_while(|unit| *unit != 0)
        .collect();
    String::from_utf16(&code_units).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version_block(key: &str, text: Option<&str>, child: &[u8]) -> Vec<u8> {
        let mut block = vec![0; 6];
        for unit in key.encode_utf16().chain([0]) {
            block.extend(unit.to_le_bytes());
        }
        block.resize(block.len().next_multiple_of(4), 0);
        if let Some(text) = text {
            let text: Vec<_> = text.encode_utf16().chain([0]).collect();
            block[2..4].copy_from_slice(&(text.len() as u16).to_le_bytes());
            block[4..6].copy_from_slice(&1u16.to_le_bytes());
            block.extend(text.into_iter().flat_map(u16::to_le_bytes));
        }
        block.extend(child);
        let length = block.len() as u16;
        block[..2].copy_from_slice(&length.to_le_bytes());
        block
    }

    #[test]
    fn reads_version_description_with_inaccurate_pe_directory_bounds() {
        let field = version_block("FileDescription", Some("Example"), &[]);
        let table = version_block("041103A4", None, &field);
        let strings = version_block("StringFileInfo", None, &table);
        let version = version_block("VS_VERSION_INFO", None, &strings);

        let mut exe = vec![0; 0x400];
        exe[..2].copy_from_slice(b"MZ");
        exe[0x80..0x84].copy_from_slice(b"PE\0\0");
        exe[0x98..0x9a].copy_from_slice(&0x10bu16.to_le_bytes());
        exe[0x178..0x180].copy_from_slice(b".rsrc\0\0\0");
        let mut put = |at: usize, value: u32| exe[at..at + 4].copy_from_slice(&value.to_le_bytes());
        for (offset, value) in [
            (0x3c, 0x80),
            (0x84, 0x0001_014c),
            (0x94, 0xe0),
            // Directory count is invalid and Size extends beyond the raw section.
            (0xf4, u32::MAX),
            (0x108, 0x1000),
            (0x10c, 0x900),
            (0x180, 0x900),
            (0x184, 0x1000),
            (0x188, 0x200),
            (0x18c, 0x200),
            (0x20c, 0x0001_0000),
            (0x210, u32::from(RT_VERSION)),
            (0x214, 0x8000_0018),
            (0x224, 0x0001_0000),
            (0x228, 1),
            (0x22c, 0x8000_0030),
            (0x23c, 0x0001_0000),
            (0x240, 1041),
            (0x244, 0x48),
            (0x248, 0x1080),
            (0x24c, version.len() as u32),
        ] {
            put(offset, value);
        }
        exe[0x280..0x280 + version.len()].copy_from_slice(&version);
        assert_eq!(descriptions(&exe), BTreeSet::from(["Example".to_owned()]));
        assert!(descriptions(&exe[..0x282]).is_empty());
    }
}
