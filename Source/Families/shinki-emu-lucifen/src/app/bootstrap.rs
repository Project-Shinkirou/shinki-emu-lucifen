use shinki_emu_lucifen_formats::{Relocation, Sob};
use std::io;

// The script ABI changed when entries were inserted in the engine's native table.
// These layouts share the interpreter opcodes and the same startup identity check.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum NativeLayout {
    #[default]
    Standard,
    Earlier,
    Later,
}

pub(crate) struct Bootstrap {
    pub layout: NativeLayout,
    pub identifier: Option<[u8; 38]>,
}

impl Bootstrap {
    pub(crate) fn read(bytes: &[u8]) -> io::Result<Self> {
        let script = Sob::parse(bytes)?;
        let relocations = script.relocations()?;
        let mut found = None;
        for (&entry, &function) in &relocations {
            if function != Relocation::NativeFunction(7) {
                continue;
            }
            // The startup handshake gets selector zero, then compares the returned
            // string with a relocated, NUL-terminated GUID. Later calls to 7
            // query the media and installation paths.
            let start = entry as usize;
            let Some(call_start) = start.checked_sub(4) else {
                continue;
            };
            let Some(code) = script.code.get(call_start..start + 72) else {
                continue;
            };
            let word = |offset| {
                u32::from_le_bytes(code[offset..offset + 4].try_into().expect("bounded opcode"))
            };
            if [
                word(0),
                word(16),
                word(24),
                word(48),
                word(52),
                word(56),
                word(64),
            ] != [5, 12, 40, 8, 0, 8, 5]
            {
                continue;
            }
            let Some(&Relocation::ImageOffset(offset)) = relocations.get(&(entry + 56)) else {
                continue;
            };
            let Some(data) = script
                .code_and_data
                .get(offset as usize..)
                .and_then(|bytes| bytes.first_chunk::<39>())
            else {
                continue;
            };
            let identifier: [u8; 38] = data[..38].try_into().expect("bounded identifier");
            if data[38] != 0 || !is_identifier(&identifier) {
                continue;
            }
            let layout = match (
                relocations.get(&(entry + 64)),
                relocations.get(&(entry + 136)),
            ) {
                (Some(Relocation::NativeFunction(62)), Some(Relocation::NativeFunction(785))) => {
                    NativeLayout::Standard
                }
                (Some(Relocation::NativeFunction(55)), Some(Relocation::NativeFunction(757))) => {
                    NativeLayout::Earlier
                }
                (Some(Relocation::NativeFunction(64)), Some(Relocation::NativeFunction(796))) => {
                    NativeLayout::Later
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "unknown Lucifen native function layout",
                    ));
                }
            };
            if found
                .replace(Self {
                    layout,
                    identifier: Some(identifier),
                })
                .is_some()
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ambiguous Lucifen startup identifier",
                ));
            }
        }
        Ok(found.unwrap_or(Self {
            layout: NativeLayout::Standard,
            identifier: None,
        }))
    }
}

pub(crate) fn is_identifier(bytes: &[u8; 38]) -> bool {
    bytes.iter().enumerate().all(|(index, byte)| match index {
        0 => *byte == b'{',
        9 | 14 | 19 | 24 => *byte == b'-',
        37 => *byte == b'}',
        _ => byte.is_ascii_hexdigit(),
    })
}

impl NativeLayout {
    pub(crate) fn canonical(self, function: u32) -> Option<u32> {
        let offset = match (self, function) {
            (Self::Standard, _) | (_, 0..=7) => 0,
            (Self::Earlier, 8) => 1,
            (Self::Earlier, 9..=41) => 3,
            (Self::Earlier, 42..=501) => 7,
            (Self::Earlier, 508..=627) => 12,
            (Self::Earlier, 635..=650) => 15,
            (Self::Earlier, 651..=663) => 16,
            (Self::Earlier, 668..=673) => 19,
            (Self::Earlier, 674..=679) => 20,
            (Self::Earlier, 680..=710) => 21,
            (Self::Earlier, 720..=725) => 22,
            (Self::Earlier, 726..=752) => 27,
            (Self::Earlier, 757..=760) => 28,
            (Self::Later, 8..=41) => 0,
            (Self::Later, 42) => 1,
            (Self::Later, 43..=49) => -1,
            (Self::Later, 57..=78) => -2,
            (Self::Later, 84) => -2,
            (Self::Later, 96..=254) => -4,
            (Self::Later, 256..=439) => -5,
            (Self::Later, 442) => -6,
            (Self::Later, 446..=514) => -6,
            (Self::Later, 527..=700) => -7,
            (Self::Later, 702..=731) => -8,
            (Self::Later, 736..=760) => -9,
            (Self::Later, 796..=799) => -11,
            _ => return None,
        };
        function.checked_add_signed(offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn startup(comparison: u32, message: u32) -> Vec<u8> {
        let id = *b"{01234567-89AB-CDEF-0123-456789ABCDEF}\0";
        let start = 0x20;
        let mut code = vec![0u32; 48];
        for (offset, value) in [(0, 5), (16, 12), (24, 40), (48, 8), (56, 8), (64, 5)] {
            code[(start + offset) / 4] = value;
        }
        let code_len = (code.len() * 4) as u32;
        let start = start as u32;
        let relocations = [
            0,
            3,
            start + 4,
            7,
            start + 68,
            comparison,
            start + 140,
            message,
            0,
            0,
            1,
            start + 60,
            code_len,
            0,
        ];
        let mut bytes = b"SOB0".to_vec();
        for value in [(relocations.len() * 4) as u32]
            .into_iter()
            .chain(relocations)
            .chain([code_len, code_len + id.len() as u32])
            .chain(code)
        {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(id);
        bytes
    }

    #[test]
    fn identifies_native_layout_from_a_relocated_startup_check() {
        for (comparison, message, expected) in [
            (62, 785, NativeLayout::Standard),
            (55, 757, NativeLayout::Earlier),
            (64, 796, NativeLayout::Later),
        ] {
            let profile = Bootstrap::read(&startup(comparison, message)).unwrap();
            assert_eq!(profile.layout, expected);
            assert_eq!(
                profile.identifier.unwrap(),
                *b"{01234567-89AB-CDEF-0123-456789ABCDEF}"
            );
            assert_eq!(profile.layout.canonical(comparison), Some(62));
        }
        assert_eq!(
            Bootstrap::read(&startup(64, 785)).err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
