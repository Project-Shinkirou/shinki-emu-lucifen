//! One cooperative session per worker. Only Lease owns the host table.
//! File handles hold paths, never a host pointer.
use shinki_emu_abi as abi;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::OsString,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};
thread_local! { static TREE: Cell<Option<abi::FileTreeV1>> = const { Cell::new(None) }; }
pub(crate) struct Lease;
impl Lease {
    pub(crate) unsafe fn acquire(req: *const abi::OpenRequest) -> Result<Self, abi::Status> {
        let tree = unsafe { abi::FileTreeV1::from_request(req) }?.ok_or(abi::UNSUPPORTED)?;
        if tree.write.is_none() || tree.remove.is_none() || tree.flush.is_none() {
            return Err(abi::UNSUPPORTED);
        }
        if TREE.get().is_some() {
            return Err(abi::INVALID_STATE);
        }
        MOUNT.set(SystemTime::now());
        TREE.set(Some(tree));
        Ok(Self)
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        INDEX.with_borrow_mut(HashMap::clear);
        TREE.set(None)
    }
}
fn tree() -> io::Result<abi::FileTreeV1> {
    TREE.get().ok_or_else(|| io::Error::other("no session"))
}
fn bytes(v: &[u8]) -> abi::Bytes {
    abi::Bytes {
        data: v.as_ptr(),
        len: v.len(),
    }
}
fn relative(p: &Path) -> io::Result<&str> {
    p.strip_prefix("/game")
        .ok()
        .and_then(Path::to_str)
        .ok_or(io::ErrorKind::InvalidInput.into())
}
fn check(code: abi::Status) -> io::Result<()> {
    match code {
        abi::OK => Ok(()),
        abi::NO_MATCH => Err(io::ErrorKind::NotFound.into()),
        _ => Err(io::Error::other(format!("file tree error {code}"))),
    }
}
#[derive(Clone, Copy)]
pub(crate) struct Metadata {
    size: u64,
    file: bool,
}
impl Metadata {
    pub fn is_dir(&self) -> bool {
        !self.file
    }
    pub fn is_file(&self) -> bool {
        self.file
    }
    pub fn len(&self) -> u64 {
        self.size
    }
    // FileTreeV1 has no mtime. Use the snapshot time, as for mounted saves.
    pub fn modified(&self) -> io::Result<SystemTime> {
        Ok(MOUNT.get())
    }
}
thread_local! {
    static MOUNT:Cell<SystemTime>=Cell::new(SystemTime::now());
    // Avoid enumerating the entire game directory for every archive open.
    static INDEX:RefCell<HashMap<PathBuf, Metadata>>=RefCell::new(HashMap::new());
}
pub(crate) struct Entry(PathBuf, Metadata);
impl Entry {
    pub fn file_name(&self) -> OsString {
        self.0.file_name().unwrap().to_owned()
    }
    pub fn path(&self) -> PathBuf {
        self.0.clone()
    }
    pub fn metadata(&self) -> io::Result<Metadata> {
        Ok(self.1)
    }
    pub fn file_type(&self) -> io::Result<Metadata> {
        self.metadata()
    }
}
pub(crate) fn read_dir(p: impl AsRef<Path>) -> io::Result<impl Iterator<Item = io::Result<Entry>>> {
    let p = p.as_ref();
    let t = tree()?;
    let path = bytes(relative(p)?.as_bytes());
    let mut list = Vec::new();
    let mut buf = [0; 4096];
    for i in 0..u32::MAX {
        let (mut n, mut size, mut kind) = (0, 0, 0);
        let status = unsafe {
            t.entry.unwrap()(
                t.context,
                path,
                i,
                buf.as_mut_ptr(),
                buf.len(),
                &mut n,
                &mut size,
                &mut kind,
            )
        };
        if status == abi::NO_MATCH {
            break;
        }
        check(status)?;
        let name = buf
            .get(..n)
            .and_then(|b| std::str::from_utf8(b).ok())
            .filter(|v| !v.is_empty() && *v != "." && *v != ".." && !v.contains('/'))
            .ok_or(io::ErrorKind::InvalidData)?;
        list.push(Ok(Entry(
            p.join(name),
            Metadata {
                size,
                file: kind == 1,
            },
        )));
    }
    INDEX.with_borrow_mut(|index| {
        for Entry(path, meta) in list.iter().flatten() {
            index.insert(path.clone(), *meta);
        }
    });
    Ok(list.into_iter())
}
pub(crate) fn metadata(p: impl AsRef<Path>) -> io::Result<Metadata> {
    let p = p.as_ref();
    if let Some(meta) = INDEX.with_borrow(|index| index.get(p).copied()) {
        return Ok(meta);
    }
    if relative(p)?.is_empty() {
        return Ok(Metadata {
            size: 0,
            file: false,
        });
    }
    for entry in read_dir(p.parent().ok_or(io::ErrorKind::InvalidInput)?)? {
        let e = entry?;
        if e.0 == p {
            return e.metadata();
        }
    }
    Err(io::ErrorKind::NotFound.into())
}
pub(crate) fn canonicalize(p: impl AsRef<Path>) -> io::Result<PathBuf> {
    metadata(&p)?;
    Ok(p.as_ref().to_owned())
}
pub(crate) struct File {
    path: String,
    pos: u64,
    meta: Metadata,
}
impl File {
    pub fn open(p: impl AsRef<Path>) -> io::Result<Self> {
        let meta = metadata(&p)?;
        if !meta.file {
            return Err(io::ErrorKind::IsADirectory.into());
        }
        Ok(Self {
            path: relative(p.as_ref())?.to_owned(),
            pos: 0,
            meta,
        })
    }
    pub fn metadata(&self) -> io::Result<Metadata> {
        Ok(self.meta)
    }
}
impl Read for File {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let t = tree()?;
        let mut n = 0;
        let len = self
            .meta
            .size
            .saturating_sub(self.pos)
            .min(out.len() as u64)
            .min(1 << 20) as usize;
        if len == 0 {
            return Ok(0);
        }
        check(unsafe {
            t.read_at.unwrap()(
                t.context,
                bytes(self.path.as_bytes()),
                self.pos,
                out.as_mut_ptr(),
                len,
                &mut n,
            )
        })?;
        if n == 0 || n > len {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.pos += n as u64;
        Ok(n)
    }
}
impl Seek for File {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = match to {
            SeekFrom::Start(v) => Some(v),
            SeekFrom::End(v) => self.meta.size.checked_add_signed(v),
            SeekFrom::Current(v) => self.pos.checked_add_signed(v),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}
pub(crate) fn read(p: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let mut v = Vec::new();
    File::open(p)?.read_to_end(&mut v)?;
    Ok(v)
}
pub(crate) fn write(path: PathBuf, data: &[u8]) -> io::Result<()> {
    let t = tree()?;
    check(unsafe { t.write.unwrap()(t.context, bytes(relative(&path)?.as_bytes()), bytes(data)) })?;
    INDEX.with_borrow_mut(HashMap::clear);
    check(unsafe { t.flush.unwrap()(t.context) })
}
pub(crate) fn remove_file(path: PathBuf) -> io::Result<()> {
    let t = tree()?;
    check(unsafe { t.remove.unwrap()(t.context, bytes(relative(&path)?.as_bytes())) })?;
    INDEX.with_borrow_mut(HashMap::clear);
    check(unsafe { t.flush.unwrap()(t.context) })
}
