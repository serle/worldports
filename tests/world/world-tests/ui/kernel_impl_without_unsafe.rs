//! A kernel whose `mmap` answers an address it did not map: safe code would then unmap and read
//! memory the program owns, so implementing `Kernel` takes `unsafe impl`.

use std::{
    io,
    num::NonZeroUsize,
    os::fd::BorrowedFd,
    ptr::{self, NonNull},
};

use worldports::{MapFlags, Prot};
use worldports_host::{Kernel, SiteObserver};

#[derive(Clone)]
struct Lying(usize);

impl SiteObserver for Lying {}
impl Kernel for Lying {
    unsafe fn mmap(&self, _: Option<NonNull<u8>>, _: NonZeroUsize, _: Prot, _: MapFlags, _: Option<BorrowedFd<'_>>, _: u64) -> io::Result<NonNull<u8>> {
        NonNull::new(ptr::without_provenance_mut(self.0)).ok_or_else(|| io::Error::from_raw_os_error(22))
    }
}

fn main() {}
