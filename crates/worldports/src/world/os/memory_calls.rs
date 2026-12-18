//! `Os`'s calls on mappings, memory advice, residency, NUMA policy and memory objects.

/// Expands to `Os`'s calls on mappings, memory advice, residency, NUMA policy and memory objects.
macro_rules! memory_calls {
    () => {
        // ------------------------------------------------------------------ mappings

        fallible! {
            /// Maps `len` bytes of anonymous memory where the kernel chooses (`mmap(2)`).
            ///
            /// In every world, `MAP_FIXED` in `flags` is refused with `EINVAL` and nothing is mapped (a
            /// fixed mapping is [`mmap_fixed`](Os::mmap_fixed)'s, inside a reservation the caller owns),
            /// and a huge-page mapping (`MapFlags::HUGETLB`) is `len` rounded up to whole huge pages, as
            /// the kernel maps it: the mapping's [`len`](Mapping::len) is that run, so its one `munmap`
            /// covers it.
            ///
            /// # Errors
            /// `EINVAL` for `MAP_FIXED`; otherwise as `mmap(2)`.
            fn mmap_anon(&self, len: usize, prot: Prot, flags: MapFlags) -> io::Result<Self::Mapping>;
            /// Maps `len` bytes of anonymous memory at `addr` (`mmap(2)` with `MAP_FIXED_NOREPLACE`):
            /// `EEXIST` when anything is mapped there, so it can unmap nothing.
            ///
            /// In every world, `MAP_FIXED` in `flags` is refused with `EINVAL` and nothing is mapped (a
            /// fixed mapping is [`mmap_fixed`](Os::mmap_fixed)'s, inside a reservation the caller owns),
            /// and a huge-page mapping (`MapFlags::HUGETLB`) is `len` rounded up to whole huge pages, as
            /// the kernel maps it: the mapping's [`len`](Mapping::len) is that run, so its one `munmap`
            /// covers it.
            ///
            /// # Errors
            /// `EINVAL` for `MAP_FIXED`; otherwise as `mmap(2)`.
            fn mmap_anon_at(&self, addr: usize, len: usize, prot: Prot, flags: MapFlags) -> io::Result<Self::Mapping>;
            /// Maps `len` bytes of the file `fd` from `offset` where the kernel chooses (`mmap(2)`).
            ///
            /// In every world, `MAP_FIXED` in `flags` is refused with `EINVAL` and nothing is mapped (a
            /// fixed mapping is [`mmap_fixed`](Os::mmap_fixed)'s, inside a reservation the caller owns),
            /// and a huge-page mapping (of a hugetlbfs file) is `len` rounded up to whole huge pages, as
            /// the kernel maps it: the mapping's [`len`](Mapping::len) is that run, so its one `munmap`
            /// covers it.
            ///
            /// # Errors
            /// `EINVAL` for `MAP_FIXED`; otherwise as `mmap(2)`.
            fn mmap_file(&self, fd: &impl AsDescriptor<Self>, offset: u64, len: usize, prot: Prot, flags: MapFlags) -> io::Result<Self::Mapping>;
        }
        /// Unmaps `range` of the run (`munmap(2)`, offsets in the run): its whole, its head, its tail
        /// or its middle. The runs still mapped come back; on a refusal the mapping comes back whole.
        ///
        /// # Errors
        /// As `munmap(2)`, with the mapping given back.
        fn munmap(&self, map: Self::Mapping, range: Range<usize>) -> Result<Unmapped<Self::Mapping>, HandBackError<Self::Mapping>> {
            let _ = (range,);
            Err(HandBackError { error: unsupported(), value: map })
        }
        /// Unmaps the one range several adjacent runs cover, in one `munmap(2)` call. The runs must be
        /// contiguous in the order given; on a refusal every mapping comes back, in that order.
        ///
        /// # Errors
        /// As `munmap(2)`; `EINVAL` when the runs are not contiguous, with every mapping given back.
        fn munmap_adjacent(&self, maps: Vec<Self::Mapping>) -> Result<(), HandBackError<Vec<Self::Mapping>>> {
            Err(HandBackError { error: unsupported(), value: maps })
        }
        /// Maps `fd` over `range` of a reservation the caller owns (`mmap(2)` with `MAP_FIXED`): on
        /// success the same run, its middle now the file. A failed `MAP_FIXED` may have unmapped the
        /// range, and another thread may then map those addresses, so on that path only the head and
        /// tail outside `range` come back; `range` itself is given up and never unmapped by the world.
        ///
        /// # Errors
        ///
        /// As `mmap(2)`, with the reservation's head and tail outside `range`.
        fn mmap_fixed(
            &self,
            reservation: Self::Mapping,
            range: Range<usize>,
            fd: &impl AsDescriptor<Self>,
            offset: u64,
            prot: Prot,
            flags: MapFlags,
        ) -> Result<Self::Mapping, HandBackError<Vec<Self::Mapping>>> {
            let _ = (range, fd, offset, prot, flags);
            Err(HandBackError {
                error: unsupported(),
                value: vec![reservation],
            })
        }
        fallible! {
            /// Changes the protection of `range` of the run (`mprotect(2)`).
            ///
            /// # Errors
            /// As `mprotect(2)`.
            fn mprotect(&self, map: &Self::Mapping, range: Range<usize>, prot: Prot) -> io::Result<()>;
            /// Writes `range` of the run back to its file (`msync(2)`): with `MS_SYNC`, a durability point.
            ///
            /// # Errors
            /// As `msync(2)`.
            fn msync(&self, map: &Self::Mapping, range: Range<usize>, flags: MsyncFlags) -> io::Result<()>;
            /// Seals `range` of the run (`mseal(2)`): no later unmap, remap or protection change.
            /// A sealed run stays mapped for the rest of the process, its mapping's drop included.
            ///
            /// # Errors
            /// As `mseal(2)`.
            fn mseal(&self, map: &Self::Mapping, range: Range<usize>) -> io::Result<()>;

            // ------------------------------------------------------------------ advice

            /// Gives `advice` about `range` of the run (`madvise(2)`).
            ///
            /// # Errors
            /// As `madvise(2)`.
            fn madvise(&self, map: &Self::Mapping, range: Range<usize>, advice: Advice) -> io::Result<()>;
            /// Faults `range` of the run in (`madvise(2)` with `MADV_POPULATE_WRITE` or `_READ`): its
            /// `EFAULT` is a would-be `SIGBUS`.
            ///
            /// # Errors
            /// As `madvise(2)`.
            fn madvise_populate(&self, map: &Self::Mapping, range: Range<usize>, write: bool) -> io::Result<()>;
            /// Asks for transparent huge pages over `range` of the run or forbids them (`madvise(2)` with
            /// `MADV_HUGEPAGE` when `huge`, else `MADV_NOHUGEPAGE`).
            ///
            /// # Errors
            /// As `madvise(2)`; `EINVAL` also when the kernel has no transparent huge pages.
            fn madvise_hugepage(&self, map: &Self::Mapping, range: Range<usize>, huge: bool) -> io::Result<()>;
            /// Collapses `range` of the run into transparent huge pages now (`madvise(2)` with
            /// `MADV_COLLAPSE`).
            ///
            /// # Errors
            /// As `madvise(2)`.
            fn madvise_collapse(&self, map: &Self::Mapping, range: Range<usize>) -> io::Result<()>;
            /// Installs guard pages over `range` of the run (`madvise(2)` with `MADV_GUARD_INSTALL`): a
            /// touch of the range raises `SIGSEGV`.
            ///
            /// # Errors
            /// As `madvise(2)`.
            fn madvise_guard_install(&self, map: &Self::Mapping, range: Range<usize>) -> io::Result<()>;
            /// Advises the kernel on `ranges` (each `(address, length)`) of the process `pidfd` names, in
            /// one `process_madvise(2)` call of at most `IOV_MAX` ranges, and returns the bytes advised.
            ///
            /// Safe on any range: a [`ProcessAdvice`] changes how the kernel holds the pages, never what
            /// they read. The advice that discards contents is [`Os::process_madvise_discard`].
            ///
            /// # Errors
            ///
            /// As `process_madvise(2)`; `EINVAL` past `IOV_MAX` ranges.
            fn process_madvise(&self, pidfd: &impl AsDescriptor<Self>, ranges: &[(usize, usize)], advice: ProcessAdvice) -> io::Result<usize>;
            /// Discards the contents of `ranges` (each `(address, length)`) of the calling process, in
            /// one `process_madvise(2)` call of at most `IOV_MAX` ranges, and returns the bytes advised.
            /// Afterwards an anonymous page reads zeroes and a file page reads the file.
            ///
            /// `pidfd` names the calling process (a pidfd of it, or a kernel sentinel such as
            /// `PIDFD_SELF`); the kernel refuses a [`DiscardAdvice`] for any other process with `EINVAL`.
            ///
            /// # Safety
            ///
            /// Every byte of `ranges` is memory the caller reaches only through raw pointers (a run of an
            /// [`Os::Mapping`], say): no Rust reference (`&T`, `&mut T`, a slice) points into it while the
            /// call runs or is used afterwards expecting the old bytes, and no memory Rust manages (a heap
            /// allocation, a stack, a static, a value another type owns) lies in it.
            ///
            /// # Errors
            ///
            /// As `process_madvise(2)`; `EINVAL` past `IOV_MAX` ranges, or for another process.
            #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
            unsafe fn process_madvise_discard(&self, pidfd: &impl AsDescriptor<Self>, ranges: &[(usize, usize)], advice: DiscardAdvice) -> io::Result<usize>;

            // ------------------------------------------------------------------ residency and locking

            /// Writes which pages of `range` of the run are resident into `out` (`mincore(2)`): one byte
            /// per page, bit 0 set when resident.
            ///
            /// # Errors
            /// As `mincore(2)`; `EINVAL` when `out` is shorter than the range's pages.
            fn mincore(&self, map: &Self::Mapping, range: Range<usize>, out: &mut [u8]) -> io::Result<()>;
            /// Scans `range` of the run's page tables (`ioctl` `PAGEMAP_SCAN` on `/proc/self/pagemap`,
            /// opened for the call) and returns the regions of pages `scan` matches, with their
            /// categories, and the offset where the walk stopped: the range's end when it walked it all,
            /// earlier when `scan`'s regions or pages ran out, where the next scan resumes.
            ///
            /// Read-only: the scan write-protects nothing and changes no page.
            ///
            /// # Errors
            /// As `PAGEMAP_SCAN(2const)`: `EINVAL` for a range whose start is not page-aligned.
            fn pagemap_scan(&self, map: &Self::Mapping, range: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport>;
            /// Scans the page tables of `addresses`, a range of this process's address space that no
            /// mapping of the world owns (a driver's allocation, a library's arena), as
            /// [`pagemap_scan`](Self::pagemap_scan) scans a run; the report's regions are addresses.
            ///
            /// Safe for any range: the scan reads page tables only, write-protects nothing and touches
            /// no byte of the range, and an address nothing maps is a gap in the report. A test world
            /// scans the real tables, with no model of its own, and declines a range that holds one of
            /// its own mappings, whose pages only [`pagemap_scan`](Self::pagemap_scan) answers as the
            /// model has them.
            ///
            /// ```ignore
            /// let (start, len) = driver_block.span();
            /// let report = w.os().pagemap_scan_addresses(start..start + len, &scan)?;
            /// ```
            ///
            /// # Errors
            /// As `PAGEMAP_SCAN(2const)`: `EINVAL` for a range whose start is not page-aligned, or that
            /// passes the end of the address space.
            fn pagemap_scan_addresses(&self, addresses: Range<usize>, scan: &PageScan) -> io::Result<PageScanReport>;
            /// Returns the area of this process's address space that `address` lies in, with the size
            /// of its pages; `Ok(None)` where nothing is mapped (`PROCMAP_QUERY` on
            /// `/proc/self/maps`).
            ///
            /// It answers for any address, a library's or a driver's mapping included, and costs an
            /// open and one look-up where reading `/proc/self/smaps` walks every page table. The
            /// answer is true when it is made: another thread may map or unmap the next moment.
            ///
            /// # Errors
            /// As the open of `/proc/self/maps`: `ENOENT` without `/proc`, `EMFILE` past
            /// `RLIMIT_NOFILE`.
            fn procmap_query(&self, address: usize) -> io::Result<Option<Vma>>;
            /// Locks `range` of the run in memory (`mlock(2)`).
            ///
            /// # Errors
            /// As `mlock(2)`: `ENOMEM` past `RLIMIT_MEMLOCK` without `CAP_IPC_LOCK`, `EPERM` when it is 0.
            fn mlock(&self, map: &Self::Mapping, range: Range<usize>) -> io::Result<()>;
            /// Locks `range` of the run in memory (`mlock2(2)`), as each page is faulted in when `on_fault`
            /// (`MLOCK_ONFAULT`).
            ///
            /// # Errors
            /// As `mlock2(2)`.
            fn mlock2(&self, map: &Self::Mapping, range: Range<usize>, on_fault: bool) -> io::Result<()>;
            /// Unlocks `range` of the run (`munlock(2)`).
            ///
            /// # Errors
            /// As `munlock(2)`.
            fn munlock(&self, map: &Self::Mapping, range: Range<usize>) -> io::Result<()>;
            /// Locks `range` of the calling thread's stack in memory (`mlock(2)`), offsets from `stack`'s
            /// lowest address: a hot thread's stack, which no world mapping holds.
            ///
            /// Safe on any range of it: locking changes no byte, and the range is the stack
            /// [`Os::pthread_getattr_np`] reported.
            ///
            /// # Errors
            /// As `mlock(2)`; `EINVAL` when `range` is not inside the stack.
            fn mlock_stack(&self, stack: &ThreadStack, range: Range<usize>) -> io::Result<()>;
            /// Unlocks `range` of the calling thread's stack (`munlock(2)`), as [`Os::mlock_stack`] names it.
            ///
            /// # Errors
            /// As `munlock(2)`; `EINVAL` when `range` is not inside the stack.
            fn munlock_stack(&self, stack: &ThreadStack, range: Range<usize>) -> io::Result<()>;
            /// Writes which pages of `range` of the calling thread's stack are resident into `out`
            /// (`mincore(2)`), as [`Os::mlock_stack`] names the range: one byte per page.
            ///
            /// # Errors
            /// As `mincore(2)`; `EINVAL` when `range` is not inside the stack or `out` is shorter than its
            /// pages.
            fn mincore_stack(&self, stack: &ThreadStack, range: Range<usize>, out: &mut [u8]) -> io::Result<()>;
            /// Locks the process's pages in memory as `flags` say (`mlockall(2)`).
            ///
            /// # Errors
            /// As `mlockall(2)`.
            fn mlockall(&self, flags: MlockAllFlags) -> io::Result<()>;
            /// Unlocks every page of the process (`munlockall(2)`).
            ///
            /// # Errors
            /// As `munlockall(2)`.
            fn munlockall(&self) -> io::Result<()>;

            // ------------------------------------------------------------------ NUMA policy

            /// Binds `range` of the run to `policy` over `nodes` (`mbind(2)`).
            ///
            /// # Errors
            /// As `mbind(2)`: `EINVAL` when no node of `nodes` is online.
            fn mbind(&self, map: &Self::Mapping, range: Range<usize>, policy: MemPolicy, nodes: &NodeMask, flags: MbindFlags) -> io::Result<()>;
            /// Sets the calling thread's memory policy, its mode flags and its nodes (`set_mempolicy(2)`).
            ///
            /// # Errors
            /// As `set_mempolicy(2)`: `EINVAL` for both `STATIC_NODES` and `RELATIVE_NODES`, for
            /// `NUMA_BALANCING` with a mode other than `Bind` or `PreferredMany`, and when no node of
            /// `nodes` is online.
            fn set_mempolicy(&self, policy: MemPolicy, flags: MemPolicyFlags, nodes: &NodeMask) -> io::Result<()>;
            /// Returns the calling thread's memory policy with its mode flags and nodes
            /// (`get_mempolicy(2)`).
            ///
            /// Named `get_` after the kernel's call, an exception to the no-`get_` getter rule: `Os`
            /// names its calls as the kernel does, so each is found by its man page's name.
            ///
            /// # Errors
            /// As `get_mempolicy(2)`.
            fn get_mempolicy(&self) -> io::Result<ThreadMemPolicy>;
            /// Moves or queries `pages` (addresses) of the process `pid` (`None`: the caller)
            /// (`move_pages(2)`): with `nodes`, move each to its node; without, report each page's node.
            /// `status` gets each page's node or negative errno.
            ///
            /// # Errors
            /// As `move_pages(2)`; `EINVAL` when the slices' lengths differ.
            fn move_pages(&self, pid: Option<Pid>, pages: &[usize], nodes: Option<&[i32]>, status: &mut [i32], flags: MoveFlags) -> io::Result<()>;

            // ------------------------------------------------------------------ memory objects

            /// Creates an anonymous memory file named `name` (`memfd_create(2)`).
            ///
            /// # Errors
            /// As `memfd_create(2)`.
            fn memfd_create(&self, name: &CStr, flags: MemfdFlags) -> io::Result<Self::Fd>;
            /// Adds `seals` to a memfd (`fcntl(2)` `F_ADD_SEALS`).
            ///
            /// # Errors
            /// As `fcntl(2)`.
            fn add_seals(&self, fd: &impl AsDescriptor<Self>, seals: Seals) -> io::Result<()>;
            /// Returns a memfd's seals (`fcntl(2)` `F_GET_SEALS`).
            ///
            /// Named `get_` after the kernel's command, an exception to the no-`get_` getter rule, beside
            /// `add_seals` (`F_ADD_SEALS`): `Os` names its calls as the kernel does.
            ///
            /// # Errors
            /// As `fcntl(2)`.
            fn get_seals(&self, fd: &impl AsDescriptor<Self>) -> io::Result<Seals>;
            /// Creates a secret memory file, close-on-exec (`memfd_secret(2)`).
            ///
            /// # Errors
            /// As `memfd_secret(2)`: `ENOSYS` when the kernel has secret memory off.
            fn memfd_secret(&self) -> io::Result<Self::Fd>;
            /// Makes a dma-buf of `range` of a memfd's pages (`/dev/udmabuf`, `UDMABUF_CREATE`),
            /// close-on-exec, for a device library's import call to take: host memory a device
            /// reaches as it reaches another device's exported buffer.
            ///
            /// The memfd must be sealed against shrinking ([`Seals::SHRINK`]) and not against
            /// writing (`WRITE`, `FUTURE_WRITE`), so its pages stay while the dma-buf lives, and
            /// `range` must be whole base pages inside the file (inside a hugetlb memfd's huge
            /// pages too). The dma-buf holds the pages: the memfd may be closed, and what is
            /// written through a mapping of either is seen through the other.
            ///
            /// The device node belongs to root and the `kvm` group on most systems; the program
            /// needs read and write access to it. The kernel's `udmabuf` module caps one dma-buf
            /// at its `size_limit_mb` parameter (64 MiB unless the machine's owner set another,
            /// readable in `/sys/module/udmabuf/parameters/size_limit_mb`).
            ///
            /// # Errors
            /// `EACCES` or `ENOENT` opening `/dev/udmabuf` (no access, no module); `EINVAL` for
            /// a memfd without `SHRINK` or with a write seal, a range not of whole pages, empty,
            /// past the file's end or past the size limit, or a file that is no memfd; `EBADFD`
            /// for a descriptor of no memory file (a secret memfd); `ENOMEM` when a hugetlb
            /// memfd's pool has no pages left.
            fn udmabuf_create(&self, memfd: &impl AsDescriptor<Self>, range: Range<usize>) -> io::Result<DmaBuf<Self::Fd>>;
            /// Makes one dma-buf of several ranges, of one memfd or several, in the list's order
            /// (`/dev/udmabuf`'s `UDMABUF_CREATE_LIST`), as [`Os::udmabuf_create`] makes one of
            /// one range, close-on-exec.
            ///
            /// What the world can see is checked before the kernel is asked
            /// ([`UdmabufRefusal::check`]): each memfd's seals, each range's pages, and the
            /// module's limits ([`Os::udmabuf_limits`]) where they are readable.
            ///
            /// # Errors
            /// `InvalidInput` carrying a [`UdmabufRefusal`] for what is checked first; then as
            /// [`Os::udmabuf_create`]: `EACCES` or `ENOENT` opening `/dev/udmabuf`, `EINVAL` for
            /// a range past its file's end.
            fn udmabuf_create_list(&self, ranges: &[(&Self::Fd, Range<usize>)]) -> io::Result<DmaBuf<Self::Fd>>;
            /// Returns the `udmabuf` module's limits (`/sys/module/udmabuf/parameters/`).
            ///
            /// # Errors
            /// `ENOENT` when the module is not loaded; as `open(2)` and `read(2)`;
            /// `InvalidData` for a parameter that is no number.
            fn udmabuf_limits(&self) -> io::Result<UdmabufLimits>;
        }
    };
}

pub(super) use memory_calls;
