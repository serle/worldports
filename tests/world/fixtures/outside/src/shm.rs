//! `MemShm`: named shared regions on the heap, shared by every clone of the part, answering
//! with Linux's error numbers.

use std::{
    collections::BTreeMap,
    io, ptr,
    sync::{Arc, Mutex, PoisonError, atomic::AtomicU8},
};

use worldports::{Leak, PageSize, Shm, ShmRegion};

use crate::Token;

/// Linux's "exists" and "no such name" (`EEXIST`, `ENOENT`), as `shm_open` answers.
const EEXIST: i32 = 17;
const ENOENT: i32 = 2;

/// Named regions in memory: `create` makes one, `open` maps it again, `unlink` removes the name.
#[derive(Clone, Debug, Default)]
pub struct MemShm(Arc<Mutex<BTreeMap<String, Arc<[AtomicU8]>>>>);

/// One mapping of a named region: every mapping of a name shares its bytes.
#[derive(Debug)]
pub struct HeapRegion {
    token: Token,
    bytes: Arc<[AtomicU8]>,
}

impl HeapRegion {
    pub(crate) const fn token(&self) -> Token {
        self.token
    }
}

impl Leak for HeapRegion {}

impl ShmRegion for HeapRegion {
    fn as_ptr(&self) -> *mut u8 {
        self.bytes.first().map_or(ptr::null_mut(), AtomicU8::as_ptr)
    }

    fn len(&self) -> usize {
        self.bytes.len()
    }
}

impl Shm for MemShm {
    type Region = HeapRegion;

    fn create(&self, name: &str, len: usize, pages: PageSize) -> io::Result<HeapRegion> {
        if pages != PageSize::Base {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let mut names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if names.contains_key(name) {
            return Err(io::Error::from_raw_os_error(EEXIST));
        }
        let bytes: Arc<[AtomicU8]> = (0..len).map(|_| AtomicU8::new(0)).collect();
        names.insert(name.to_owned(), Arc::clone(&bytes));
        Ok(HeapRegion { token: Token::next(), bytes })
    }

    fn open(&self, name: &str) -> io::Result<HeapRegion> {
        let names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let bytes = Arc::clone(names.get(name).ok_or_else(|| io::Error::from_raw_os_error(ENOENT))?);
        Ok(HeapRegion { token: Token::next(), bytes })
    }

    fn unlink(&self, name: &str) -> io::Result<()> {
        let mut names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        names.remove(name).map(drop).ok_or_else(|| io::Error::from_raw_os_error(ENOENT))
    }
}
