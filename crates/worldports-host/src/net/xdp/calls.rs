//! `LibcNet`'s `AF_XDP` calls: the UMEM, the bind, the kicks and the two reads.

use core::{num::NonZeroUsize, ptr::NonNull, sync::atomic::AtomicU32};
use std::{
    io,
    os::fd::{AsFd, BorrowedFd},
    sync::{Arc, PoisonError},
};

use super::{
    First, LibcXdpRx, LibcXdpTx, LibcXdpUmem, Mapped, Rings,
    memory::{Keeper, Memory},
    ring::{Consuming, Producing},
    words::{RingOffsets, Words, offsets_of},
};
use crate::{HostForkGuard, Kernel, LibcFd, LibcMapping, XdpRing, linux::os::page_size, net::LibcNet, net::nothing_yet};
use worldports::{Clock, ForkGuard, Forked, HandBackError, MapFlags, PageSize, Prot, XdpBind, XdpDesc, XdpMode, XdpOptions, XdpStatistics, XdpTag, XdpUmemConfig};

/// `XDP_OPTIONS_ZEROCOPY`.
const OPTIONS_ZEROCOPY: u32 = 1;

fn einval() -> io::Error {
    io::Error::from_raw_os_error(libc::EINVAL)
}

fn enomem() -> io::Error {
    io::Error::from_raw_os_error(libc::ENOMEM)
}

/// The answer of a read only an `AF_XDP` socket has, with the kernel's "no such option on this
/// socket" (`EOPNOTSUPP`, `ENOPROTOOPT`) read as `InvalidInput`: the part serves the read, and
/// the socket is the wrong one. The kernel's error stays inside.
fn of_xdp<T>(answer: io::Result<T>) -> io::Result<T> {
    answer.map_err(|e| match e.raw_os_error() {
        Some(libc::EOPNOTSUPP | libc::ENOPROTOOPT) => io::Error::new(io::ErrorKind::InvalidInput, e),
        _ => e,
    })
}

/// `Forked` in a forked child of the process that made the handle `guard` is in.
fn not_forked(guard: HostForkGuard) -> io::Result<()> {
    if guard.is_forked() { Err(io::Error::other(Forked)) } else { Ok(()) }
}

/// The bytes of `cfg`'s chunks, where `[at, at + bytes)` is a range a UMEM can be registered
/// over: some chunks, from a page boundary, each with room after its headroom. `EINVAL`
/// otherwise, before any call.
pub(super) fn umem_range(at: usize, cfg: &XdpUmemConfig) -> io::Result<usize> {
    let len = (cfg.chunks as usize).checked_mul(cfg.chunk_size.bytes() as usize).filter(|len| *len != 0).ok_or_else(einval)?;
    if !at.is_multiple_of(page_size()) || at.checked_add(len).is_none() || cfg.headroom >= cfg.chunk_size.bytes() {
        return Err(einval());
    }
    Ok(len)
}

impl<C: Clock, K: Kernel> LibcNet<C, K> {
    pub(in crate::net) fn xdp_umem_made(&self, cfg: &XdpUmemConfig) -> io::Result<LibcXdpUmem<K>> {
        let kernel = self.kernel();
        let chunk = cfg.chunk_size.bytes();
        let len = (cfg.chunks as usize).checked_mul(chunk as usize).filter(|len| *len != 0).ok_or_else(einval)?;
        let base = MapFlags::PRIVATE | MapFlags::POPULATE;
        let (flags, page) = match cfg.pages {
            PageSize::Base => (base, page_size()),
            PageSize::Huge2M => (base.huge_shift(21), 1 << 21),
            PageSize::Huge1G => (base.huge_shift(30), 1 << 30),
            _ => return Err(einval()),
        };
        let run = len.checked_next_multiple_of(page).and_then(NonZeroUsize::new).ok_or_else(enomem)?;
        // The socket first: without the capability it is refused before any memory is mapped.
        let socket = self.fd(kernel.xdp_socket()?);
        // SAFETY: no `MAP_FIXED`: the kernel picks the address.
        let p = unsafe { kernel.mmap(None, run, Prot::READ_WRITE, MapFlags::from_bits_retain(flags.bits() | libc::MAP_ANONYMOUS), None, 0) }?;
        // SAFETY: the run `mmap` just made, `run` bytes, owned by nothing else (`Kernel`'s
        // *Mapped*).
        let map = unsafe { LibcMapping::from_raw(p, run, kernel.clone()) };
        // SAFETY: `[p, p + len)` is inside the run just mapped, and it is reached from here on
        // only through raw pointers, and through references to a chunk the program holds, which
        // the kernel leaves alone (`Kernel`'s *XDP rings*).
        unsafe { self.xdp_umem_on(socket, p, len, cfg) }.map(|on| on(Keeper::Mapped(map)))
    }

    /// Registers `[base, base + len)` on `socket` as a UMEM of `cfg`'s chunks, and answers
    /// what makes the UMEM once it is told what keeps the memory mapped.
    ///
    /// # Safety
    ///
    /// As `Kernel::xdp_umem_reg`: the range is mapped, and is reached from here on only
    /// through the UMEM, while it or a socket bound on it lives.
    unsafe fn xdp_umem_on(&self, socket: LibcFd<K>, base: NonNull<u8>, len: usize, cfg: &XdpUmemConfig) -> io::Result<impl FnOnce(Keeper<K>) -> LibcXdpUmem<K>> {
        let (chunk_size, chunks) = (cfg.chunk_size.bytes(), cfg.chunks);
        // SAFETY: the caller's contract, passed on.
        unsafe { self.kernel().xdp_umem_reg(socket.as_fd(), base, len, chunk_size, cfg.headroom) }?;
        let tag = XdpTag::next()?;
        Ok(move |keeper| LibcXdpUmem {
            socket: Arc::new(socket),
            memory: Memory::new(base, keeper),
            len,
            chunk_size,
            chunks,
            tag,
            unissued: AtomicU32::new(0),
            first: std::sync::Mutex::new(First::Unbound),
            guard: HostForkGuard::new(),
        })
    }

    pub(in crate::net) fn xdp_umem_over_made<M: worldports::Mapped + 'static>(&self, map: M, offset: usize, cfg: &XdpUmemConfig) -> Result<LibcXdpUmem<K>, HandBackError<M>> {
        let made = (|| {
            let base = NonNull::new(map.as_ptr().wrapping_add(offset)).ok_or_else(einval)?;
            let len = umem_range(base.addr().get(), cfg)?;
            if offset.checked_add(len).is_none_or(|end| end > map.len()) {
                return Err(einval());
            }
            let socket = self.fd(self.kernel().xdp_socket()?);
            // SAFETY: `[base, base + len)` is inside `map` (checked above), which the UMEM
            // made below keeps from here on. `map` is `Mapped`: its run stays mapped, readable
            // and writable, while it lives, no other handle to the same mapping makes a
            // reference into it, and a device it is also registered with keeps to that
            // registration's own promise.
            unsafe { self.xdp_umem_on(socket, base, len, cfg) }
        })();
        match made {
            Ok(on) => Ok(on(Keeper::Lent(Box::new(map)))),
            Err(error) => Err(HandBackError { error, value: map }),
        }
    }

    /// # Safety
    ///
    /// As `Net::xdp_umem_over_raw`.
    pub(in crate::net) unsafe fn xdp_umem_over_raw_made(&self, memory: NonNull<u8>, cfg: &XdpUmemConfig) -> io::Result<LibcXdpUmem<K>> {
        let len = umem_range(memory.addr().get(), cfg)?;
        let socket = self.fd(self.kernel().xdp_socket()?);
        // SAFETY: the caller's contract: the range is mapped and stays so while the UMEM or a
        // socket on it lives, reached only through the UMEM.
        unsafe { self.xdp_umem_on(socket, memory, len, cfg) }.map(|on| on(Keeper::Callers))
    }

    /// Maps the ring `ring` of `fd`, of `entries` entries of `T`, laid out at `at`.
    fn xdp_ring<T: Copy>(&self, fd: BorrowedFd<'_>, ring: XdpRing, at: &RingOffsets, entries: u32) -> io::Result<Mapped<T, K>> {
        let kernel = self.kernel();
        let len = at
            .region(entries, size_of::<T>())
            .and_then(|len| len.checked_next_multiple_of(page_size()))
            .and_then(NonZeroUsize::new)
            .ok_or_else(einval)?;
        // SAFETY: no `MAP_FIXED`: the kernel picks the address.
        let p = unsafe { kernel.mmap(None, len, Prot::READ_WRITE, MapFlags::SHARED | MapFlags::POPULATE, Some(fd), ring.map_offset()) }?;
        // SAFETY: the run `mmap` just made, `len` bytes, owned by nothing else (`Kernel`'s
        // *Mapped*).
        let map = unsafe { LibcMapping::from_raw(p, len, kernel.clone()) };
        // SAFETY: the run is mapped readable and writable, shared with the kernel's end of the
        // ring only (`Kernel`'s *XDP rings*), and `map`, kept beside the words, keeps it so.
        let words = unsafe { Words::at(p, len.get(), at, entries) }?;
        Ok(Mapped { words, map })
    }

    /// Makes the four rings of `fd`, of `bind`'s sizes, and maps them.
    fn xdp_rings(&self, fd: BorrowedFd<'_>, bind: &XdpBind) -> io::Result<Rings<K>> {
        let kernel = self.kernel();
        for (ring, entries) in [(XdpRing::Rx, bind.rx), (XdpRing::Tx, bind.tx), (XdpRing::Fill, bind.fill), (XdpRing::Completion, bind.completion)] {
            kernel.xdp_ring_size(fd, ring, entries)?;
        }
        let mut bytes = [0u8; 128];
        let n = kernel.getsockopt(fd, libc::SOL_XDP, libc::XDP_MMAP_OFFSETS, &mut bytes)?;
        let [rx, tx, fill, completion] = bytes.get(..n).and_then(offsets_of).ok_or_else(einval)?;
        Ok(Rings {
            rx: self.xdp_ring(fd, XdpRing::Rx, &rx, bind.rx)?,
            tx: self.xdp_ring(fd, XdpRing::Tx, &tx, bind.tx)?,
            fill: self.xdp_ring(fd, XdpRing::Fill, &fill, bind.fill)?,
            completion: self.xdp_ring(fd, XdpRing::Completion, &completion, bind.completion)?,
        })
    }

    pub(in crate::net) fn xdp_bound(&self, umem: &LibcXdpUmem<K>, bind: &XdpBind) -> io::Result<(LibcXdpRx<K>, LibcXdpTx<K>)> {
        not_forked(umem.guard)?;
        let kernel = self.kernel();
        let sizes = [bind.rx, bind.tx, bind.fill, bind.completion];
        // Checked before any ring is made: a ring made on the UMEM's own descriptor cannot be
        // made again in another size.
        if sizes.iter().any(|n| !n.is_power_of_two()) {
            return Err(einval());
        }
        let mut first = umem.first.lock().unwrap_or_else(PoisonError::into_inner);
        let (socket, rings, zero_copy, need_wakeup) = match &mut *first {
            First::Bound { zero_copy, need_wakeup } => {
                // The kernel binds a sharing socket in the first one's mode and takes no flag.
                let fits = match bind.mode {
                    XdpMode::Copy => !*zero_copy,
                    XdpMode::ZeroCopy => *zero_copy,
                    _ => true,
                };
                if !fits || bind.need_wakeup != *need_wakeup {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "a socket that shares a UMEM runs in the mode of the UMEM's first socket"));
                }
                let socket = self.fd(kernel.xdp_socket()?);
                let rings = self.xdp_rings(socket.as_fd(), bind)?;
                kernel.xdp_bind(socket.as_fd(), bind, Some(umem.socket.as_fd()))?;
                (Arc::new(socket), rings, *zero_copy, *need_wakeup)
            }
            state => {
                match state {
                    First::Refused(_, made) if *made != sizes => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "the UMEM's first bind was refused: it binds again with the same ring sizes only",
                        ));
                    }
                    First::Refused(..) => {}
                    _ => *state = First::Refused(Box::new(self.xdp_rings(umem.socket.as_fd(), bind)?), sizes),
                }
                kernel.xdp_bind(umem.socket.as_fd(), bind, None)?;
                let zero_copy = self.xdp_options_of(umem.socket.as_fd())?.zero_copy;
                let bound = First::Bound {
                    zero_copy,
                    need_wakeup: bind.need_wakeup,
                };
                let First::Refused(rings, _) = core::mem::replace(state, bound) else {
                    unreachable!("invariant: the state was set to `Refused` above")
                };
                (Arc::clone(&umem.socket), *rings, zero_copy, bind.need_wakeup)
            }
        };
        drop(first);
        let Rings { rx, tx, fill, completion } = rings;
        // SAFETY: the ring was just made and mapped for this socket, so this is its one program
        // end, and the kernel's end follows the ring's protocol (`Kernel`'s *XDP rings*).
        let rx_end = unsafe { Consuming::<XdpDesc, _>::new(rx.words) };
        // SAFETY: as the rx ring.
        let fill_end = unsafe { Producing::<u64, _>::new(fill.words) };
        // SAFETY: as the rx ring.
        let tx_end = unsafe { Producing::<XdpDesc, _>::new(tx.words) };
        // SAFETY: as the rx ring.
        let mut completion_end = unsafe { Consuming::<u64, _>::new(completion.words) };
        // A completion published before the program could put a frame on the tx ring is none
        // of its frames, and its slot was never written: read as an address it would be a
        // chunk the program still holds.
        completion_end.discount_published();
        let rx_half = LibcXdpRx {
            rx: rx_end,
            fill: fill_end,
            guard: HostForkGuard::new(),
            tag: umem.tag,
            chunk_size: umem.chunk_size,
            zero_copy,
            need_wakeup,
            socket: Arc::clone(&socket),
            maps: [rx.map, fill.map],
        };
        let tx_half = LibcXdpTx {
            tx: tx_end,
            completion: completion_end,
            guard: HostForkGuard::new(),
            tag: umem.tag,
            chunk_size: umem.chunk_size,
            zero_copy,
            need_wakeup,
            socket,
            maps: [tx.map, completion.map],
        };
        Ok((rx_half, tx_half))
    }

    pub(in crate::net) fn xdp_kicked_tx(&self, tx: &LibcXdpTx<K>) -> io::Result<Option<()>> {
        not_forked(tx.guard)?;
        nothing_yet(self.kernel().sendto(tx.socket.as_fd(), &[], None).map(drop))
    }

    pub(in crate::net) fn xdp_kicked_rx(&self, rx: &LibcXdpRx<K>) -> io::Result<Option<()>> {
        not_forked(rx.guard)?;
        nothing_yet(self.kernel().recvfrom(rx.socket.as_fd(), &mut []).map(drop))
    }

    pub(in crate::net) fn xdp_statistics_of(&self, fd: BorrowedFd<'_>) -> io::Result<XdpStatistics> {
        let mut bytes = [0u8; 48];
        let n = of_xdp(self.kernel().getsockopt(fd, libc::SOL_XDP, libc::XDP_STATISTICS, &mut bytes))?;
        let (words, _) = bytes.get(..n).ok_or_else(einval)?.as_chunks::<8>();
        let word = |i: usize| words.get(i).map_or(0, |w| u64::from_ne_bytes(*w));
        Ok(XdpStatistics {
            rx_dropped: word(0),
            rx_invalid_descs: word(1),
            tx_invalid_descs: word(2),
            rx_ring_full: word(3),
            rx_fill_ring_empty_descs: word(4),
            tx_ring_empty_descs: word(5),
        })
    }

    pub(in crate::net) fn xdp_options_of(&self, fd: BorrowedFd<'_>) -> io::Result<XdpOptions> {
        let mut bytes = [0u8; 4];
        let n = of_xdp(self.kernel().getsockopt(fd, libc::SOL_XDP, libc::XDP_OPTIONS, &mut bytes))?;
        if n != bytes.len() {
            return Err(einval());
        }
        Ok(XdpOptions {
            zero_copy: u32::from_ne_bytes(bytes) & OPTIONS_ZEROCOPY != 0,
        })
    }
}
