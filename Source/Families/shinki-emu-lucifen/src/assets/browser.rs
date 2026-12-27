//! Resource inspection uses the same bootstrap, archive catalogue and lazy
//! member reader as the game. No script execution or playback is needed.
use super::{GameAssets, Mounted, SCRIPT_ARCHIVE, member_key};
use shinki_emu_lucifen_formats::decode_elg;
use shinki_emu_sdk::vfs::{self, Entry, Format, IndexedVfs, ReadOnlyVfs};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    io::{self, Read, Seek},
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
    browse(game.archives)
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
    browse(archives)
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
