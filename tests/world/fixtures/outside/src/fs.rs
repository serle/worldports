//! `MemFs`: files and directories in memory, answering as `std::fs` does.

use std::{
    collections::BTreeMap,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use worldports::{AsDescriptor, DirEntry, FileId, FileKind, Fs, Leak, Metadata, OpenOptions};

use crate::{Token, descriptor::Open};

/// Files and directories in memory, shared by every clone. `/` always exists.
#[derive(Clone, Debug, Default)]
pub struct MemFs(Arc<Mutex<Tree>>);

#[derive(Debug, Default)]
struct Tree {
    nodes: BTreeMap<PathBuf, Node>,
    next_ino: u64,
}

#[derive(Debug)]
struct Node {
    ino: u64,
    bytes: Option<Vec<u8>>,
}

impl Node {
    fn kind(&self) -> FileKind {
        if self.bytes.is_some() { FileKind::File } else { FileKind::Dir }
    }
}

/// The device number every `MemFs` file reports.
const DEV: u64 = 0x4d45_4d00;

fn normal(path: &Path) -> io::Result<PathBuf> {
    let mut out = PathBuf::from("/");
    for c in path.components() {
        match c {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => out.push(name),
            Component::ParentDir => {
                out.pop();
            }
            Component::Prefix(_) => return Err(io::ErrorKind::InvalidInput.into()),
        }
    }
    Ok(out)
}

impl Tree {
    fn is_dir(&self, path: &Path) -> bool {
        path == Path::new("/") || self.nodes.get(path).is_some_and(|n| n.bytes.is_none())
    }

    fn parent_is_dir(&self, path: &Path) -> io::Result<()> {
        match path.parent() {
            Some(p) if self.is_dir(p) => Ok(()),
            _ => Err(io::ErrorKind::NotFound.into()),
        }
    }

    fn insert(&mut self, path: PathBuf, bytes: Option<Vec<u8>>) {
        self.next_ino += 1;
        let ino = self.next_ino;
        self.nodes.insert(path, Node { ino, bytes });
    }
}

impl MemFs {
    fn tree(&self) -> MutexGuard<'_, Tree> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A file `MemFs` opened: reads and writes go to the file's bytes in the tree, at a cursor.
#[derive(Debug)]
pub struct MemFile {
    token: Token,
    fs: MemFs,
    path: PathBuf,
    pos: u64,
    read: bool,
    write: bool,
    append: bool,
}

impl MemFile {
    pub(crate) const fn token(&self) -> Token {
        self.token
    }

    fn with_bytes<T>(&self, f: impl FnOnce(&mut Vec<u8>) -> io::Result<T>) -> io::Result<T> {
        let mut tree = self.fs.tree();
        match tree.nodes.get_mut(&self.path) {
            Some(Node { bytes: Some(b), .. }) => f(b),
            Some(_) => Err(io::ErrorKind::IsADirectory.into()),
            // Removed while open: as a Linux file whose name is gone, it reads empty.
            None => f(&mut Vec::new()),
        }
    }
}

impl Leak for MemFile {}

impl Drop for MemFile {
    fn drop(&mut self) {
        self.token.close();
    }
}

impl Read for MemFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.read {
            return Err(io::Error::from_raw_os_error(9));
        }
        let pos = usize::try_from(self.pos).unwrap_or(usize::MAX);
        let n = self.with_bytes(|b| {
            let rest = b.get(pos..).unwrap_or_default();
            let n = rest.len().min(buf.len());
            buf[..n].copy_from_slice(&rest[..n]);
            Ok(n)
        })?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Write for MemFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if !self.write {
            return Err(io::Error::from_raw_os_error(9));
        }
        let (append, pos) = (self.append, usize::try_from(self.pos).unwrap_or(usize::MAX));
        let end = self.with_bytes(|b| {
            let at = if append { b.len() } else { pos };
            if b.len() < at {
                b.resize(at, 0);
            }
            let overlap = (b.len() - at).min(buf.len());
            b[at..at + overlap].copy_from_slice(&buf[..overlap]);
            b.extend_from_slice(&buf[overlap..]);
            Ok(at + buf.len())
        })?;
        self.pos = end as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for MemFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let len = self.with_bytes(|b| Ok(b.len() as u64))?;
        let pos = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = pos.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}

/// A directory `MemFs` opened.
#[derive(Debug)]
pub struct MemDir {
    token: Token,
    /// The directory's path in the tree.
    pub path: PathBuf,
}

impl MemDir {
    pub(crate) const fn token(&self) -> Token {
        self.token
    }
}

impl Leak for MemDir {}

impl Drop for MemDir {
    fn drop(&mut self) {
        self.token.close();
    }
}

/// The device number every memfd the bench makes reports.
const ANON_DEV: u64 = 0x414e_4f4e;

impl Fs for MemFs {
    type File = MemFile;
    type Dir = MemDir;

    fn open(&self, path: impl AsRef<Path>, opts: &OpenOptions) -> io::Result<MemFile> {
        let path = normal(path.as_ref())?;
        let mut tree = self.tree();
        let exists = tree.nodes.contains_key(&path);
        if tree.is_dir(&path) {
            return Err(io::ErrorKind::IsADirectory.into());
        }
        if opts.is_create_new() && exists {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if !exists {
            if !(opts.is_create() || opts.is_create_new()) {
                return Err(io::ErrorKind::NotFound.into());
            }
            tree.parent_is_dir(&path)?;
            tree.insert(path.clone(), Some(Vec::new()));
        } else if opts.is_truncate()
            && let Some(Node { bytes: Some(b), .. }) = tree.nodes.get_mut(&path)
        {
            b.clear();
        }
        drop(tree);
        Ok(MemFile {
            token: Token::open(Open::File(self.clone(), path.clone())),
            fs: self.clone(),
            path,
            pos: 0,
            read: opts.is_read(),
            write: opts.is_write() || opts.is_append(),
            append: opts.is_append(),
        })
    }

    fn open_dir(&self, path: impl AsRef<Path>) -> io::Result<MemDir> {
        let path = normal(path.as_ref())?;
        let tree = self.tree();
        if tree.is_dir(&path) {
            Ok(MemDir {
                token: Token::open(Open::Dir(self.clone(), path.clone())),
                path,
            })
        } else if tree.nodes.contains_key(&path) {
            Err(io::ErrorKind::NotADirectory.into())
        } else {
            Err(io::ErrorKind::NotFound.into())
        }
    }

    fn sync_all(&self, file: &impl AsDescriptor<Self>) -> io::Result<()> {
        file.as_descriptor().with(|_| Ok(()))
    }

    fn sync_data(&self, file: &impl AsDescriptor<Self>) -> io::Result<()> {
        file.as_descriptor().with(|_| Ok(()))
    }

    fn fstat(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Metadata> {
        let token = fd.as_descriptor();
        token.with(|open| match open {
            Open::File(fs, path) | Open::Dir(fs, path) => fs.metadata(path),
            Open::Anon(bytes) => {
                let len = bytes.lock().unwrap_or_else(PoisonError::into_inner).len();
                Ok(Metadata::new(u64::try_from(len).unwrap_or(u64::MAX), FileKind::File, FileId::new(ANON_DEV, token.0)))
            }
        })
    }

    fn set_len(&self, fd: &impl AsDescriptor<Self>, len: u64) -> io::Result<()> {
        let len = usize::try_from(len).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        fd.as_descriptor().with(|open| match open {
            Open::File(fs, path) => match fs.tree().nodes.get_mut(path) {
                Some(Node { bytes: Some(b), .. }) => {
                    b.resize(len, 0);
                    Ok(())
                }
                _ => Err(io::ErrorKind::NotFound.into()),
            },
            Open::Anon(bytes) => {
                bytes.lock().unwrap_or_else(PoisonError::into_inner).resize(len, 0);
                Ok(())
            }
            Open::Dir(..) => Err(io::Error::from_raw_os_error(21)),
        })
    }

    fn read(&self, path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        let path = normal(path.as_ref())?;
        let tree = self.tree();
        match tree.nodes.get(&path) {
            Some(Node { bytes: Some(b), .. }) => Ok(b.clone()),
            Some(_) => Err(io::ErrorKind::IsADirectory.into()),
            None if tree.is_dir(&path) => Err(io::ErrorKind::IsADirectory.into()),
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }

    fn read_to_string(&self, path: impl AsRef<Path>) -> io::Result<String> {
        String::from_utf8(self.read(path)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    fn write(&self, path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
        let path = normal(path.as_ref())?;
        let mut tree = self.tree();
        tree.parent_is_dir(&path)?;
        match tree.nodes.get_mut(&path) {
            Some(Node { bytes: Some(b), .. }) => *b = bytes.as_ref().to_vec(),
            Some(_) => return Err(io::ErrorKind::IsADirectory.into()),
            None => tree.insert(path, Some(bytes.as_ref().to_vec())),
        }
        Ok(())
    }

    fn read_dir(&self, path: impl AsRef<Path>) -> io::Result<Vec<DirEntry>> {
        let path = normal(path.as_ref())?;
        let tree = self.tree();
        if !tree.is_dir(&path) {
            return Err(if tree.nodes.contains_key(&path) { io::ErrorKind::NotADirectory } else { io::ErrorKind::NotFound }.into());
        }
        let children = tree.nodes.iter().filter(|(p, _)| p.parent() == Some(&path));
        Ok(children.filter_map(|(p, n)| Some(DirEntry::new(p.file_name()?, n.kind()))).collect())
    }

    fn metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        let path = normal(path.as_ref())?;
        let tree = self.tree();
        if path == Path::new("/") {
            return Ok(Metadata::new(0, FileKind::Dir, FileId::new(DEV, 0)));
        }
        let node = tree.nodes.get(&path).ok_or(io::ErrorKind::NotFound)?;
        let len = node.bytes.as_ref().map_or(0, |b| u64::try_from(b.len()).unwrap_or(u64::MAX));
        Ok(Metadata::new(len, node.kind(), FileId::new(DEV, node.ino)))
    }

    fn create_dir_all(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = normal(path.as_ref())?;
        let mut tree = self.tree();
        for dir in path.ancestors().collect::<Vec<_>>().into_iter().rev().skip(1) {
            match tree.nodes.get(dir) {
                Some(Node { bytes: None, .. }) => {}
                Some(_) => return Err(io::ErrorKind::AlreadyExists.into()),
                None => tree.insert(dir.to_path_buf(), None),
            }
        }
        Ok(())
    }

    fn remove_file(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = normal(path.as_ref())?;
        let mut tree = self.tree();
        match tree.nodes.get(&path) {
            Some(Node { bytes: Some(_), .. }) => {
                tree.nodes.remove(&path);
                Ok(())
            }
            Some(_) => Err(io::ErrorKind::IsADirectory.into()),
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }

    fn rename(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        let (from, to) = (normal(from.as_ref())?, normal(to.as_ref())?);
        let mut tree = self.tree();
        tree.parent_is_dir(&to)?;
        let node = tree.nodes.remove(&from).ok_or(io::ErrorKind::NotFound)?;
        if node.bytes.is_none() {
            let below: Vec<PathBuf> = tree.nodes.keys().filter(|p| p.starts_with(&from)).cloned().collect();
            for p in below {
                if let (Some(n), Ok(rest)) = (tree.nodes.remove(&p), p.strip_prefix(&from)) {
                    tree.nodes.insert(to.join(rest), n);
                }
            }
        }
        tree.nodes.insert(to, node);
        Ok(())
    }
}
