//! `MemFs`: whole files and directories in memory, answering as `std::fs` does.

use std::{
    collections::BTreeMap,
    io,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use worldports::{DirEntry, FileId, FileKind, Fs, Metadata};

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

impl Fs for MemFs {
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
