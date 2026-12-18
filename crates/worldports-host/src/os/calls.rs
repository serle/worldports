//! The bodies of `LibcOs`'s typed calls that check or convert before or after their kernel calls:
//! each runs between the kernel's `enter` and `leave`, which `LibcOs`'s `Os` impl makes around it.

use core::{
    ffi::{c_int, c_void},
    num::NonZeroUsize,
    ops::Range,
    ptr::{self, NonNull},
};
use std::{
    format, io,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    path::Path,
    string::String,
    vec,
    vec::Vec,
};

use super::{IOV_MAX, LibcFd, LibcMapping, LibcOs, fixed_survivors, inside, process, runs};
use crate::{
    Fcntl, Kernel,
    descriptor::StaysNonblocking,
    linux::os::{MAP_FIXED_NOREPLACE, stack_range},
};
use worldports::{AsDescriptor, Clock, CloneVm, DmaBuf, HandBackError, MapFlags, Mapping, Pid, Prot, Seals, ThreadStack, UdmabufLimits, UdmabufRefusal, Unmapped};

/// `MAP_ANONYMOUS`.
const MAP_ANONYMOUS: c_int = libc::MAP_ANONYMOUS;

/// hugetlbfs's `f_type` (`HUGETLBFS_MAGIC`).
const HUGETLBFS_MAGIC: u64 = 0x9584_58f6;

/// `EINVAL`.
fn einval() -> io::Error {
    io::Error::from_raw_os_error(libc::EINVAL)
}

/// Returns the count `n` a kernel answered for a buffer of `room`, after checking it fits: a
/// count past the buffer is a bug of the kernel's implementation, not a condition to report.
#[track_caller]
pub(crate) fn counted(call: &str, n: usize, room: usize) -> usize {
    assert!(n <= room, "Kernel::{call} answered {n} for a buffer of {room}: a kernel's count never exceeds the buffer it was given");
    n
}

/// The caller's mapping flags, or `EINVAL` when they hold `MAP_FIXED`: only `mmap_fixed` replaces
/// pages, and only inside the reservation it consumes.
fn not_fixed(flags: MapFlags) -> io::Result<c_int> {
    if flags.bits() & libc::MAP_FIXED == 0 { Ok(flags.bits()) } else { Err(einval()) }
}

/// The run the kernel maps for `len` bytes in pages of `page` bytes (`None`: base pages, `len`
/// as given): `len` rounded up to whole pages, as the kernel rounds a huge-page mapping, so the
/// mapping's length is the run's and its one `munmap` covers it. `ENOMEM` past `usize`, and
/// `EINVAL` for none, as `mmap` answers a zero length.
fn whole_pages(len: usize, page: Option<usize>) -> io::Result<NonZeroUsize> {
    let len = page.map_or(Ok(len), |p| len.checked_next_multiple_of(p).ok_or_else(|| io::Error::from_raw_os_error(libc::ENOMEM)))?;
    NonZeroUsize::new(len).ok_or_else(einval)
}

/// The huge page an anonymous mapping with `flags` maps, if any: the size it names, or the
/// kernel's default.
#[track_caller]
fn huge_page<K: Kernel>(kernel: &K, flags: MapFlags) -> Option<usize> {
    flags.huge_page(1)?;
    kernel.default_huge_page().and_then(|d| flags.huge_page(d))
}

/// The descriptors of `fds`, lent to one kernel call.
pub(super) fn lent<'fd, K: Kernel>(fds: &[Option<&'fd LibcFd<K>>]) -> Vec<Option<BorrowedFd<'fd>>> {
    fds.iter().map(|fd| fd.map(AsFd::as_fd)).collect()
}

/// The address and length of `range` of `map`'s run, after checking it is inside the run.
pub(super) fn run_of<K: Kernel>(map: &LibcMapping<K>, range: &Range<usize>) -> io::Result<(NonNull<u8>, usize)> {
    inside(range, map.len())?;
    let p = NonNull::new(map.as_ptr().wrapping_add(range.start)).ok_or_else(einval)?;
    Ok((p, range.end - range.start))
}

/// The address and length of `range` of a thread's stack: `ENOMEM` for address 0, which the
/// kernel answers for an unmapped address.
pub(super) fn stack_of(stack: &ThreadStack, range: &Range<usize>) -> io::Result<(NonNull<u8>, usize)> {
    let (p, len) = stack_range(stack, range)?;
    Ok((NonNull::new(p).ok_or_else(|| io::Error::from_raw_os_error(libc::ENOMEM))?, len))
}

/// The run `mmap` made at `p` for `len` bytes, as a mapping over `kernel`.
fn mapped<K: Kernel>(p: NonNull<u8>, len: NonZeroUsize, kernel: &K) -> LibcMapping<K> {
    // SAFETY: the run `mmap` just made, `len` bytes, owned by nothing else (`Kernel`'s *Mapped*;
    // its length the page size `default_huge_page` or `fstatfs` gave, *True facts*).
    unsafe { LibcMapping::from_raw(p, len, kernel.clone()) }
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    #[inline]
    #[track_caller]
    pub(super) fn mmap_anon_body(&self, len: usize, prot: Prot, flags: MapFlags) -> io::Result<LibcMapping<K>> {
        let bits = not_fixed(flags)?;
        let len = whole_pages(len, huge_page(&self.kernel, flags))?;
        // SAFETY: no `MAP_FIXED` (refused above): the kernel picks the address.
        let p = unsafe { self.kernel.mmap(None, len, prot, MapFlags::from_bits_retain(bits | MAP_ANONYMOUS), None, 0) }?;
        Ok(mapped(p, len, &self.kernel))
    }

    #[inline]
    #[track_caller]
    pub(super) fn mmap_anon_at_body(&self, addr: usize, len: usize, prot: Prot, flags: MapFlags) -> io::Result<LibcMapping<K>> {
        let bits = not_fixed(flags)?;
        let len = whole_pages(len, huge_page(&self.kernel, flags))?;
        let hint = NonNull::new(ptr::without_provenance_mut(addr));
        // SAFETY: no `MAP_FIXED` (refused above); `MAP_FIXED_NOREPLACE` refuses an occupied range.
        let p = unsafe { self.kernel.mmap(hint, len, prot, MapFlags::from_bits_retain(bits | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE), None, 0) }?;
        Ok(mapped(p, len, &self.kernel))
    }

    #[inline]
    #[track_caller]
    pub(super) fn mmap_file_body(&self, fd: &impl AsDescriptor<Self>, offset: u64, len: usize, prot: Prot, flags: MapFlags) -> io::Result<LibcMapping<K>> {
        let bits = not_fixed(flags)?;
        let fd = fd.as_descriptor().fd()?;
        // The page of a hugetlbfs file is its block size; any other file maps base pages.
        let s = self.kernel.fstatfs(fd)?;
        let page = (s.fs_type == HUGETLBFS_MAGIC).then(|| usize::try_from(s.block_size).ok()).flatten();
        let len = whole_pages(len, page)?;
        // SAFETY: no `MAP_FIXED` (refused above): the kernel picks the address.
        let p = unsafe { self.kernel.mmap(None, len, prot, MapFlags::from_bits_retain(bits), Some(fd), offset) }?;
        Ok(mapped(p, len, &self.kernel))
    }

    #[inline]
    #[track_caller]
    pub(super) fn munmap_body(&self, map: LibcMapping<K>, range: Range<usize>) -> Result<Unmapped<LibcMapping<K>>, HandBackError<LibcMapping<K>>> {
        let (at, n) = match run_of(&map, &range) {
            Ok(r) => r,
            Err(e) => return Err(HandBackError { error: e, value: map }),
        };
        let n = NonZeroUsize::new(n).unwrap_or_else(|| unreachable!("`inside` refuses an empty range"));
        // SAFETY: `range` is inside `map`'s run (checked above), which `map` owns and this call
        // consumes; the head and tail it keeps are rebuilt below from the parts not unmapped. On
        // `Err` nothing was unmapped (`Kernel`'s *No effect on `Err`*), so `map` goes back whole.
        if let Err(e) = unsafe { self.kernel.munmap(at, n) } {
            return Err(HandBackError { error: e, value: map });
        }
        let (ptr, len, kernel) = map.into_raw();
        let head = NonZeroUsize::new(range.start).map(|h| {
            // SAFETY: the part of `map`'s run before `range`, still mapped (`Kernel`'s *In
            // range*: `munmap` touched only `range`) and owned by nothing else now that `map`
            // gave its run up.
            unsafe { LibcMapping::from_raw(ptr, h, kernel.clone()) }
        });
        let tail = NonNull::new(ptr.as_ptr().wrapping_add(range.end)).zip(NonZeroUsize::new(len.get() - range.end)).map(|(p, t)| {
            // SAFETY: the part after `range`, as for `head`.
            unsafe { LibcMapping::from_raw(p, t, kernel) }
        });
        Ok(Unmapped { head, tail })
    }

    #[inline]
    #[track_caller]
    pub(super) fn munmap_adjacent_body(&self, maps: Vec<LibcMapping<K>>) -> Result<(), HandBackError<Vec<LibcMapping<K>>>> {
        let Some(first) = maps.first() else { return Ok(()) };
        let contiguous = maps.windows(2).all(|w| w[0].as_ptr().addr() + w[0].len() == w[1].as_ptr().addr());
        if !contiguous {
            return Err(HandBackError { error: einval(), value: maps });
        }
        let total: usize = maps.iter().map(Mapping::len).sum();
        let (at, total) = (NonNull::new(first.as_ptr()), NonZeroUsize::new(total));
        let (Some(at), Some(total)) = (at, total) else {
            return Err(HandBackError { error: einval(), value: maps });
        };
        // SAFETY: the mappings are contiguous (checked above), so `[first, first + total)` is
        // exactly their runs, which this call consumes. On `Err` nothing was unmapped (`Kernel`'s
        // *No effect on `Err`*), so every mapping goes back whole.
        if let Err(e) = unsafe { self.kernel.munmap(at, total) } {
            return Err(HandBackError { error: e, value: maps });
        }
        for m in maps {
            let _ = m.into_raw();
        }
        Ok(())
    }

    #[inline]
    #[track_caller]
    pub(super) fn mmap_fixed_body(
        &self,
        reservation: LibcMapping<K>,
        range: Range<usize>,
        fd: &impl AsDescriptor<Self>,
        offset: u64,
        prot: Prot,
        flags: MapFlags,
    ) -> Result<LibcMapping<K>, HandBackError<Vec<LibcMapping<K>>>> {
        let fd = match fd.as_descriptor().fd() {
            Ok(fd) => fd,
            Err(e) => return Err(HandBackError { error: e, value: vec![reservation] }),
        };
        let (at, n) = match run_of(&reservation, &range) {
            Ok(r) => r,
            Err(e) => return Err(HandBackError { error: e, value: vec![reservation] }),
        };
        let n = NonZeroUsize::new(n).unwrap_or_else(|| unreachable!("`inside` refuses an empty range"));
        let flags = MapFlags::from_bits_retain(flags.bits() | libc::MAP_FIXED);
        // SAFETY: `range` is inside the reservation's run (checked above), which this call
        // consumes, so `MAP_FIXED` replaces only pages the caller gave up (`Kernel`'s *In range*);
        // on `Ok` the reservation's run is still one mapping (*Mapped*).
        match unsafe { self.kernel.mmap(Some(at), n, prot, flags, Some(fd), offset) } {
            Ok(_) => Ok(reservation),
            Err(e) => {
                let (ptr, len, kernel) = reservation.into_raw();
                // SAFETY: the reservation's run, given up above; the failed `MAP_FIXED` touched
                // nothing outside `range` (`Kernel`'s *No effect on `Err`*), so its head and tail
                // are still mapped and still the caller's.
                let value = unsafe { runs(ptr, fixed_survivors(ptr.as_ptr().addr(), len.get(), &range), &kernel) };
                Err(HandBackError { error: e, value })
            }
        }
    }

    #[inline]
    #[track_caller]
    pub(super) fn process_madvise_body(&self, pidfd: &impl AsDescriptor<Self>, ranges: &[(usize, usize)], advice: c_int, discard: bool) -> io::Result<usize> {
        if ranges.len() > IOV_MAX {
            return Err(einval());
        }
        let pidfd = pidfd.as_descriptor().fd()?;
        let n = if discard {
            // SAFETY: the caller of `process_madvise_discard` guarantees no Rust reference or
            // Rust-managed memory lies in `ranges` (`Os::process_madvise_discard`'s `# Safety`).
            unsafe { self.kernel.process_madvise(pidfd, ranges, advice) }
        } else {
            // SAFETY: a `ProcessAdvice` changes how the kernel holds the pages, never what they
            // read.
            unsafe { self.kernel.process_madvise(pidfd, ranges, advice) }
        }?;
        let room = ranges.iter().fold(0_usize, |sum, r| sum.saturating_add(r.1));
        Ok(counted("process_madvise", n, room))
    }

    #[inline]
    #[track_caller]
    pub(super) unsafe fn clone_vm_body(&self, body: extern "C" fn(*mut c_void) -> c_int, arg: *mut c_void, stack: &LibcMapping<K>, flags: CloneVm) -> io::Result<Pid> {
        let top = NonNull::new(stack.as_ptr().wrapping_add(stack.len())).ok_or_else(einval)?;
        // SAFETY: `stack` is the caller's to give the helper and `body` is sound on `arg` there
        // (`Os::clone_vm`'s `# Safety`); its end is the top of a run `stack` keeps mapped. The
        // kernel's `clone_vm` is Linux's (`Kernel`'s *As Linux*).
        unsafe { self.kernel.clone_vm(body, top, arg, flags) }
    }
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// A descriptor this part's kernel made, closed through it.
    #[inline(always)]
    pub(super) fn fd(&self, fd: OwnedFd) -> LibcFd<K> {
        LibcFd::new(fd, self.kernel.clone())
    }
    /// A dma-buf of `range` of `memfd`, made through `/dev/udmabuf`, which is opened for the call
    /// and closed after it, through this part's kernel.
    pub(super) fn udmabuf_of(&self, memfd: BorrowedFd<'_>, range: Range<usize>) -> io::Result<DmaBuf<LibcFd<K>>> {
        let size = range.end.checked_sub(range.start).ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let dev = self.kernel.openat(None, Path::new("/dev/udmabuf"), libc::O_RDWR | libc::O_CLOEXEC, 0)?;
        // SAFETY: `dev` was opened from `/dev/udmabuf`, the device node of the `udmabuf` driver,
        // on the line above.
        let made = unsafe { self.kernel.udmabuf_create(dev.as_fd(), memfd, range.start as u64, size as u64) };
        // The device's descriptor holds nothing the dma-buf needs: its close answers nothing.
        let _ = self.kernel.close(dev);
        made.map(|fd| DmaBuf::from_exported(self.fd(fd), size))
    }
    /// `udmabuf_create_list`: the ranges checked against their memfds' seals, the page size and
    /// the module's limits, then one dma-buf of them.
    pub(super) fn udmabuf_list_of(&self, ranges: &[(&LibcFd<K>, Range<usize>)]) -> io::Result<DmaBuf<LibcFd<K>>> {
        let mut checked = Vec::with_capacity(ranges.len());
        for (fd, range) in ranges {
            let fd = AsDescriptor::<Self>::as_descriptor(*fd).fd()?;
            let seals = Seals::from_bits_retain(self.kernel.fcntl(fd, Fcntl::GetSeals)?);
            checked.push(((seals, range.clone()), (fd, range.start as u64, range.end.saturating_sub(range.start) as u64)));
        }
        let limits = self.udmabuf_limits_read().ok();
        let page = process::page_size().get();
        let size = UdmabufRefusal::check(page, limits, checked.iter().map(|(c, _)| c.clone())).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let items: Vec<_> = checked.into_iter().map(|(_, item)| item).collect();
        let dev = self.kernel.openat(None, Path::new("/dev/udmabuf"), libc::O_RDWR | libc::O_CLOEXEC, 0)?;
        // SAFETY: `dev` was opened from `/dev/udmabuf`, the device node of the `udmabuf` driver,
        // on the line above.
        let made = unsafe { self.kernel.udmabuf_create_list(dev.as_fd(), &items) };
        // The device's descriptor holds nothing the dma-buf needs: its close answers nothing.
        let _ = self.kernel.close(dev);
        let size = usize::try_from(size).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
        made.map(|fd| DmaBuf::from_exported(self.fd(fd), size))
    }

    /// `udmabuf_limits`: the module's two parameters.
    pub(super) fn udmabuf_limits_read(&self) -> io::Result<UdmabufLimits> {
        let number = |name: &str| -> io::Result<u64> {
            let bytes = process::read_proc(&self.kernel, Path::new(&format!("/sys/module/udmabuf/parameters/{name}")))?;
            String::from_utf8_lossy(&bytes)
                .trim()
                .parse()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a udmabuf parameter that is no number"))
        };
        Ok(UdmabufLimits {
            size_limit: number("size_limit_mb")?.saturating_mul(1 << 20),
            list_limit: u32::try_from(number("list_limit")?).unwrap_or(u32::MAX),
        })
    }

    /// A descriptor made outside the world, closed through this part's kernel from here on, made
    /// non-blocking and marked by its kind (see `Os::adopt_fd` on [`LibcOs`]).
    pub(super) fn adopted(&self, fd: OwnedFd) -> LibcFd<K> {
        // `F_GETFL` and an `F_SETFL` of `O_NONBLOCK` fail only on a closed descriptor, which an
        // `OwnedFd` never is.
        if let Ok(flags) = self.kernel.fcntl(fd.as_fd(), Fcntl::GetFl)
            && flags & libc::O_NONBLOCK == 0
        {
            let _ = self.kernel.fcntl(fd.as_fd(), Fcntl::SetFl(flags | libc::O_NONBLOCK));
        }
        let stays = process::kind_of(&self.kernel, fd.as_fd()).unwrap_or(StaysNonblocking::Unchecked);
        self.fd_keeping(fd, stays)
    }
    /// A descriptor this part's kernel made, closed through it, and kept non-blocking as
    /// `stays` says.
    #[inline(always)]
    pub(super) fn fd_keeping(&self, fd: OwnedFd, stays: StaysNonblocking) -> LibcFd<K> {
        LibcFd::keeping(fd, self.kernel.clone(), stays)
    }
    /// `madvise` of `range` of `map` with the advice's value.
    #[inline]
    #[track_caller]
    pub(super) fn advise(&self, map: &LibcMapping<K>, range: &Range<usize>, advice: c_int) -> io::Result<()> {
        let (p, n) = run_of(map, range)?;
        // SAFETY: `range` is inside `map`'s run (checked by `run_of`), which `map` owns, and the
        // advice reaches no further (`Kernel`'s *In range*); a mapping is raw memory, reached
        // only through pointers, so no Rust reference points into it.
        unsafe { self.kernel.madvise(p, n, advice) }
    }
}

/// One mapping, given back as the list `mmap_fixed`'s refusal answers.
pub(super) fn vec_of<K: Kernel>(m: LibcMapping<K>) -> Vec<LibcMapping<K>> {
    vec![m]
}

/// The `madvise(2)` value of `MADV_POPULATE_READ` and `_WRITE` (Linux 5.14).
pub(super) const MADV_POPULATE_READ: i32 = 22;
/// See [`MADV_POPULATE_READ`].
pub(super) const MADV_POPULATE_WRITE: i32 = 23;
/// `MADV_COLLAPSE` (Linux 6.1).
pub(super) const MADV_COLLAPSE: i32 = 25;
/// `MADV_GUARD_INSTALL` (Linux 6.13).
pub(super) const MADV_GUARD_INSTALL: i32 = 102;
