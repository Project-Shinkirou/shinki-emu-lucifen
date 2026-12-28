//! Resource inspection uses the same bootstrap, archive catalogue and lazy
//! member reader as the game. No script execution or playback is needed.
use super::{GameAssets, Mounted, SCRIPT_ARCHIVE, member_key};
use shinki_emu_lucifen_formats::decode_elg;
use shinki_emu_sdk::vfs::{self, Entry, Format, IndexedVfs, ReadOnlyVfs};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashSet},
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

pub(crate) fn mount(root: &Path) -> io::Result<Box<dyn ReadOnlyVfs>> {
    let mut game = GameAssets::open(root)?;
    for name in game.catalog.keys().cloned().collect::<Vec<_>>() {
        let key = game.declared_keys.get(&name).copied();
        // Unrelated or unavailable optional banks must not hide script.lpk.
        if name != SCRIPT_ARCHIVE {
            let _ = game.mount(&name, key);
        }
    }
    let inner = browse(game.archives)?;
    let loose = vfs::DirectoryVfs::new(root)?;
    overlay(inner, Loose::Native(loose))
}

pub(crate) fn mount_tree(tree: shinki_emu_abi::FileTreeV1) -> io::Result<Box<dyn ReadOnlyVfs>> {
    // The VFS ABI owns the grant until close, including readers kept by Mounted.
    let tree = unsafe { vfs::FileTreeVfs::new(tree)? };
    let mut catalog = BTreeMap::new();
    for entry in tree.entries()? {
        if entry.path.contains('/') || !entry.path.to_ascii_lowercase().ends_with(".lpk") {
            continue;
        }
        if catalog.insert(member_key(&entry.path)?, entry.id).is_some() {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let open = |name: &str, id, key| {
        let reader = tree.open_id(id)?;
        let len = reader.len();
        Mounted::from_reader(reader, len, name, key)
    };
    let id = catalog
        .remove(SCRIPT_ARCHIVE)
        .ok_or(io::ErrorKind::NotFound)?;
    let mut script = open(SCRIPT_ARCHIVE, id, None)?;
    let keys = script.bootstrap()?;
    let mut archives = BTreeMap::from([("script".to_string(), script)]);
    for (name, id) in catalog {
        if let Ok(archive) = open(&name, id, keys.get(&name).copied()) {
            archives.insert(
                name.strip_suffix(".lpk")
                    .ok_or(io::ErrorKind::InvalidData)?
                    .to_string(),
                archive,
            );
        }
    }
    let inner = browse(archives)?;
    overlay(inner, Loose::Tree(tree))
}

enum Loose {
    Native(vfs::DirectoryVfs),
    Tree(vfs::FileTreeVfs),
}

impl Loose {
    fn entries(&self) -> io::Result<Vec<Entry>> {
        match self {
            Self::Native(vfs) => vfs.entries(),
            Self::Tree(vfs) => vfs.entries(),
        }
    }

    fn open(&self, path: &str) -> io::Result<vfs::VfsReader> {
        match self {
            Self::Native(vfs) => vfs.open(path).map(vfs::VfsReader::Native),
            Self::Tree(vfs) => vfs.open(path).map(vfs::VfsReader::Tree),
        }
    }
}

enum OverlaySource {
    Inner(u64),
    Loose(String),
}

struct Overlay {
    inner: Box<dyn ReadOnlyVfs>,
    loose: Loose,
    entries: Vec<Entry>,
    sources: Vec<OverlaySource>,
    cache: vfs::ReadCache,
}

fn loose_path(relative: &str) -> Option<String> {
    let lower = relative.to_ascii_lowercase();
    if lower.starts_with(".shinki/")
        || lower.starts_with("savedata/")
        || lower.starts_with("save/")
    {
        return None;
    }
    let extension = lower
        .rsplit_once('.')
        .map(|(_, ext)| ext)
        .unwrap_or_default();
    if matches!(extension, "lpk" | "exe" | "dll" | "sig" | "sys" | "ico") {
        return None;
    }
    Some(format!("logical/{lower}"))
}

fn overlay(inner: Box<dyn ReadOnlyVfs>, loose: Loose) -> io::Result<Box<dyn ReadOnlyVfs>> {
    let mut entries = Vec::new();
    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    // Loose media files override same-named archive members, matching the runtime's media lookup.
    for entry in loose.entries()? {
        let Some(path) = loose_path(&entry.path) else {
            continue;
        };
        if !seen.insert(path.to_ascii_lowercase()) {
            continue;
        }
        entries.push(Entry {
            id: entries.len() as u64,
            path: path.clone(),
            size: entry.size,
            formats: vfs::formats_for(&path),
        });
        sources.push(OverlaySource::Loose(entry.path));
    }
    for entry in inner.entries()? {
        let lower = entry.path.to_ascii_lowercase();
        if lower.starts_with("logical/") && seen.contains(&lower) {
            continue;
        }
        if !seen.insert(lower) {
            continue;
        }
        entries.push(Entry {
            id: entries.len() as u64,
            path: entry.path,
            size: entry.size,
            formats: entry.formats,
        });
        sources.push(OverlaySource::Inner(entry.id));
    }
    Ok(Box::new(Overlay {
        inner,
        loose,
        entries,
        sources,
        cache: vfs::ReadCache::default(),
    }))
}

impl ReadOnlyVfs for Overlay {
    fn entries(&self) -> io::Result<Vec<Entry>> {
        Ok(self.entries.clone())
    }

    fn index(&self) -> io::Result<std::borrow::Cow<'_, [Entry]>> {
        Ok(std::borrow::Cow::Borrowed(&self.entries))
    }

    fn read(&self, id: u64, format: Format, offset: u64, dst: &mut [u8]) -> io::Result<usize> {
        let row = usize::try_from(id).map_err(|_| io::ErrorKind::InvalidInput)?;
        let entry = self
            .entries
            .get(row)
            .ok_or(io::ErrorKind::NotFound)?;
        if format != Format::Raw && !entry.formats.contains(&format) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        match &self.sources[row] {
            OverlaySource::Inner(inner_id) => self.inner.read(*inner_id, format, offset, dst),
            OverlaySource::Loose(relative) => {
                if format == Format::Raw {
                    if offset >= entry.size {
                        return Ok(0);
                    }
                    let want = entry.size.saturating_sub(offset).min(dst.len() as u64) as usize;
                    let mut file = self.loose.open(relative)?;
                    file.seek(SeekFrom::Start(offset))?;
                    let mut read = 0;
                    while read < want {
                        let count = file.read(&mut dst[read..want])?;
                        if count == 0 {
                            break;
                        }
                        read += count;
                    }
                    if read == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    return Ok(read);
                }
                self.cache.read(id, format, offset, dst, || {
                    if entry.size > vfs::MAX_RESOURCE_BYTES as u64 {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    let mut bytes = vec![0; entry.size as usize];
                    self.loose.open(relative)?.read_exact(&mut bytes)?;
                    vfs::convert(format, &bytes)
                })
            }
        }
    }
}

fn browse<R: Read + Seek + 'static>(
    archives: BTreeMap<String, Mounted<R>>,
) -> io::Result<Box<dyn ReadOnlyVfs>> {
    let mut entries = Vec::new();
    let mut resources = Vec::new();
    for (bank, archive) in &archives {
        let name = format!("{bank}.lpk");
        let index = &archive.index;
        for member in index.entries() {
            let path = shinki_emu_lucifen_formats::member_key(member.name())?;
            let resource = format!("{bank}/{path}");
            let formats = if path.ends_with(".elg") {
                vec![Format::Png]
            } else {
                vfs::formats_for(&path)
            };
            for path in [
                format!("archive/{name}/{path}"),
                format!("logical/{resource}"),
            ] {
                entries.push(Entry {
                    id: entries.len() as u64 + 1,
                    path,
                    size: index.member_size(member),
                    formats: formats.clone(),
                });
            }
            resources.push(resource);
        }
    }
    let archives = RefCell::new(archives);
    Ok(Box::new(IndexedVfs::new(entries, move |id, format| {
        let index = id.checked_sub(1).ok_or(io::ErrorKind::InvalidInput)? / 2;
        let path = resources
            .get(index as usize)
            .ok_or(io::ErrorKind::NotFound)?;
        let (bank, member) = path.split_once('/').ok_or(io::ErrorKind::InvalidInput)?;
        let bytes = archives
            .borrow_mut()
            .get_mut(bank)
            .ok_or(io::ErrorKind::NotFound)?
            .read(member, vfs::MAX_RESOURCE_BYTES)?
            .ok_or(io::ErrorKind::NotFound)?;
        match format {
            Format::Raw => Ok(bytes),
            Format::Png if path.ends_with(".elg") => {
                let image = decode_elg(&bytes)?;
                vfs::png(image.width, image.height, &image.rgba)
            }
            other => vfs::convert(other, &bytes),
        }
    })))
}
