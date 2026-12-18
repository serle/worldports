//! `Kernel`'s rows for mappings, memory advice, residency and NUMA policy.

/// Expands to `Kernel`'s rows for mappings, memory advice, residency and NUMA policy.
macro_rules! memory_rows {
    () => {
        /// `mmap(2)` at the hint `addr` (or where the kernel picks), returning the run's address.
        ///
        /// # Safety
        ///
        /// When `flags` holds `MAP_FIXED`, `[addr, addr + len)` is a run the caller owns and no Rust
        /// reference points into it: the new mapping replaces whatever was there.
        #[inline]
        #[track_caller]
        unsafe fn mmap(&self, addr: Option<NonNull<u8>>, len: NonZeroUsize, prot: Prot, flags: MapFlags, fd: Option<BorrowedFd<'_>>, offset: u64) -> io::Result<NonNull<u8>> {
            admit!(self, Mmap);
            // SAFETY: the caller's contract (this fn's `# Safety`), which is `raw::mmap`'s.
            unsafe { raw::mmap(addr.map_or(0, |a| a.addr().get()), len.get(), prot.bits(), flags.bits(), fd, offset) }
        }
        /// `munmap(2)`.
        ///
        /// # Safety
        ///
        /// `[addr, addr + len)` lies in a run the caller owns, and no Rust reference points into it.
        #[inline]
        #[track_caller]
        unsafe fn munmap(&self, addr: NonNull<u8>, len: NonZeroUsize) -> io::Result<()> {
            admit!(self, Munmap);
            // SAFETY: the caller's contract, which is `raw::munmap`'s.
            unsafe { raw::munmap(addr.as_ptr(), len.get()) }
        }
        /// `mprotect(2)`.
        ///
        /// # Safety
        ///
        /// As [`munmap`](Self::munmap): a protection change may fault code that reads the range.
        #[inline]
        #[track_caller]
        unsafe fn mprotect(&self, addr: NonNull<u8>, len: usize, prot: Prot) -> io::Result<()> {
            admit!(self, Mprotect);
            // SAFETY: the caller's contract, which is `raw::mprotect`'s.
            unsafe { raw::mprotect(addr.as_ptr(), len, prot.bits()) }
        }
        /// `madvise(2)` with the advice's value (`MADV_*`).
        ///
        /// # Safety
        ///
        /// As [`munmap`](Self::munmap): an advice may drop the pages' contents.
        #[inline]
        #[track_caller]
        unsafe fn madvise(&self, addr: NonNull<u8>, len: usize, advice: c_int) -> io::Result<()> {
            admit!(self, Madvise);
            // SAFETY: the caller's contract, which is `raw::madvise`'s.
            unsafe { raw::madvise(addr.as_ptr(), len, advice) }
        }
        /// `process_madvise(2)` of `ranges` (address, length) of the process `pidfd` names.
        ///
        /// # Safety
        ///
        /// When `advice` discards contents and `pidfd` names this process, no Rust reference points
        /// into `ranges` and no memory Rust manages lies in them.
        #[inline]
        #[track_caller]
        unsafe fn process_madvise(&self, pidfd: BorrowedFd<'_>, ranges: &[(usize, usize)], advice: c_int) -> io::Result<usize> {
            admit!(self, ProcessMadvise);
            // SAFETY: the caller's contract, which is `raw::process_madvise`'s.
            unsafe { raw::process_madvise(pidfd, ranges, advice) }
        }
        /// `msync(2)`. It writes the pages back and changes none.
        #[inline]
        #[track_caller]
        fn msync(&self, addr: NonNull<u8>, len: usize, flags: MsyncFlags) -> io::Result<()> {
            admit!(self, Msync);
            wraps(addr, len)?;
            // SAFETY: a range that does not wrap; `msync` reads the pages and changes no byte of them.
            unsafe { raw::msync(addr.as_ptr(), len, flags.bits()) }
        }
        /// `mseal(2)`. Sealing forbids later changes to the mappings; it changes no byte.
        #[inline]
        #[track_caller]
        fn mseal(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
            admit!(self, Mseal);
            wraps(addr, len)?;
            // SAFETY: a range that does not wrap; sealing changes no byte and moves no page.
            unsafe { raw::mseal(addr.as_ptr(), len) }
        }
        /// `mincore(2)`, one byte per page into `out`.
        #[inline]
        #[track_caller]
        fn mincore(&self, addr: NonNull<u8>, len: usize, out: &mut [u8]) -> io::Result<()> {
            admit!(self, Mincore);
            wraps(addr, len)?;
            // SAFETY: a range that does not wrap (checked above), which is all `raw::mincore` asks.
            unsafe { raw::mincore(addr.as_ptr(), len, out) }
        }
        /// `mlock(2)`.
        #[inline]
        #[track_caller]
        fn mlock(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
            admit!(self, Mlock);
            wraps(addr, len)?;
            // SAFETY: a range that does not wrap (checked above), which is all `raw::mlock` asks.
            unsafe { raw::mlock(addr.as_ptr(), len) }
        }
        /// `mlock2(2)`, with `MLOCK_ONFAULT` when `on_fault`.
        #[inline]
        #[track_caller]
        fn mlock2(&self, addr: NonNull<u8>, len: usize, on_fault: bool) -> io::Result<()> {
            admit!(self, Mlock2);
            wraps(addr, len)?;
            // SAFETY: as `mlock`.
            unsafe { raw::mlock2(addr.as_ptr(), len, on_fault) }
        }
        /// `munlock(2)`.
        #[inline]
        #[track_caller]
        fn munlock(&self, addr: NonNull<u8>, len: usize) -> io::Result<()> {
            admit!(self, Munlock);
            wraps(addr, len)?;
            // SAFETY: as `mlock`.
            unsafe { raw::munlock(addr.as_ptr(), len) }
        }
        /// `mlockall(2)`.
        #[inline]
        #[track_caller]
        fn mlockall(&self, flags: MlockAllFlags) -> io::Result<()> {
            admit!(self, Mlockall);
            raw::mlockall(flags.bits())
        }
        /// `munlockall(2)`.
        #[inline]
        #[track_caller]
        fn munlockall(&self) -> io::Result<()> {
            admit!(self, Munlockall);
            raw::munlockall()
        }
        /// `mbind(2)`. Moving pages keeps their contents.
        #[inline]
        #[track_caller]
        fn mbind(&self, addr: NonNull<u8>, len: usize, policy: MemPolicy, nodes: &NodeMask, flags: MbindFlags) -> io::Result<()> {
            admit!(self, Mbind);
            wraps(addr, len)?;
            // SAFETY: a range that does not wrap; a policy and a move change where pages live, never
            // what they hold.
            unsafe { raw::mbind(addr.as_ptr(), len, policy, nodes, flags.bits()) }
        }
        /// `set_mempolicy(2)`.
        #[inline]
        #[track_caller]
        fn set_mempolicy(&self, policy: MemPolicy, flags: MemPolicyFlags, nodes: &NodeMask) -> io::Result<()> {
            admit!(self, SetMempolicy);
            raw::set_mempolicy(policy, flags, nodes)
        }
        /// `get_mempolicy(2)` of the calling thread.
        #[inline]
        #[track_caller]
        fn get_mempolicy(&self) -> io::Result<ThreadMemPolicy> {
            admit!(self, GetMempolicy);
            raw::get_mempolicy()
        }
        /// `move_pages(2)` of process `pid` (`None`: the caller).
        #[inline]
        #[track_caller]
        fn move_pages(&self, pid: Option<Pid>, pages: &[usize], nodes: Option<&[i32]>, status: &mut [i32], flags: MoveFlags) -> io::Result<()> {
            admit!(self, MovePages);
            raw::move_pages(pid.map_or(0, Pid::as_raw), pages, nodes, status, flags.bits())
        }
        /// `ioctl(PAGEMAP_SCAN)` over `range` of the run at `base`, read-only, on this process's
        /// `/proc/self/pagemap`.
        #[inline]
        #[track_caller]
        fn pagemap_scan(&self, base: usize, range: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport> {
            admit!(self, PagemapScan);
            raw::pagemap_scan(base, range, scan)
        }
        /// `ioctl(PROCMAP_QUERY)` on `/proc/self/maps`: the area `address` lies in.
        #[inline]
        #[track_caller]
        fn procmap_query(&self, address: usize) -> io::Result<Option<Vma>> {
            admit!(self, ProcmapQuery);
            raw::procmap_query(address)
        }
        /// The size of the huge pages `MAP_HUGETLB` maps when it names none: `Hugepagesize` of
        /// `/proc/meminfo`, read once per process; `None` without huge pages. Not a system call: the
        /// one fact of the machine `mmap_anon` needs to round a huge mapping to whole pages.
        #[inline]
        #[track_caller]
        fn default_huge_page(&self) -> Option<usize> {
            admit!(@sure self, DefaultHugePage);
            raw::default_huge_page()
        }
    };
}

pub(super) use memory_rows;
