use crate::worker_fs as fs;
use super::{Host, NativeCall, Word};
use std::{
    io,
    path::{Path, PathBuf},
};

const INSTALL: &[u8] = b"@game/";
const DISC: &[u8] = b"@disc/";

#[derive(Default)]
pub(super) struct Media {
    pub(super) disc: Option<PathBuf>,
    pub(super) directory: Option<PathBuf>,
}

impl Host {
    pub(super) fn media_call(&mut self, call: NativeCall) -> io::Result<i32> {
        let first = self.arg(call, 0)?;
        let name = match first {
            Word::Integer(0) => Vec::new(),
            word => self.game.vm().text(word.address()?)?,
        };
        match call.function {
            92 => {
                let Some(directory) = self.find_media_member(&name)? else {
                    return Ok(1);
                };
                if !fs::metadata(&directory).is_ok_and(|m| m.is_dir()) {
                    return Ok(1);
                }
                self.game.assets_mut().select_media(&directory)?;
                self.media.directory = Some(directory);
                Ok(0)
            }
            97 => {
                let Some(disc) = self.media.disc.as_deref() else {
                    return Ok(1);
                };
                if !name.is_empty() && find_member(disc, &name)?.is_none() {
                    return Ok(2);
                }
                if let Word::Address(output) = self.arg(call, 1)? {
                    self.game.vm_mut().write_text(output, DISC)?;
                }
                Ok(0)
            }
            98 => {
                let Some(path) = self.find_media_member(&name)? else {
                    return Ok(0);
                };
                let metadata = fs::metadata(path)?;
                if !metadata.is_file() {
                    return Ok(0);
                }
                if let Word::Address(output) = self.arg(call, 1)? {
                    let size = metadata.len().min(u64::from(u32::MAX)) as u32;
                    self.game
                        .vm_mut()
                        .write(output, Word::Integer(size as i32))?;
                }
                Ok(1)
            }
            _ => unreachable!("checked Lucifen media call"),
        }
    }

    pub(super) fn install_media_path(&self) -> &'static [u8] {
        INSTALL
    }

    fn find_media_member(&self, name: &[u8]) -> io::Result<Option<PathBuf>> {
        if let Some(name) = name.strip_prefix(INSTALL) {
            find_member(&self.root, name)
        } else if let Some(name) = name.strip_prefix(DISC) {
            self.media
                .disc
                .as_deref()
                .map_or(Ok(None), |disc| find_member(disc, name))
        } else {
            find_member(self.media.directory.as_deref().unwrap_or(&self.root), name)
        }
    }
}

fn find_member(root: &Path, name: &[u8]) -> io::Result<Option<PathBuf>> {
    let Some(name) =
        encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(name)
    else {
        return Ok(None);
    };
    let Ok(name) = shinki_emu_lucifen_formats::member_key(&name) else {
        return Ok(None);
    };
    let root = match fs::canonicalize(root) {
        Ok(root) => root,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut path = root.clone();
    for component in name.split('/') {
        let entries = match fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let mut found = None;
        for entry in entries {
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(component))
            {
                if found.is_some() {
                    return Ok(None);
                }
                found = Some(entry.path());
            }
        }
        let Some(next) = found else { return Ok(None) };
        path = fs::canonicalize(next)?;
        if !path.starts_with(&root) {
            return Ok(None);
        }
    }
    Ok(Some(path))
}
