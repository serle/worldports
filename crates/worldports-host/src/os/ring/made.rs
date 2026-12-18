//! A ring's making: `io_uring_setup`, its queues mapped and checked, its fixed-file table, its
//! slots mapped and registered, and each receive pool's buffer ring.

use core::{mem::ManuallyDrop, num::NonZeroUsize, ptr::NonNull, sync::atomic::AtomicU32};
use std::{io, os::fd::AsFd, vec::Vec};

use super::{
    BUF_SIZE, BufRing, Regions, RingCore, Words,
    buffers::Buffers,
    layout::{Layout, MAX_SLOTS, Shape},
    ledger::Ledger,
    prep::SCRATCH,
    queue::{Consumer, Producer},
};
use crate::{
    HostForkGuard, Kernel, RingMemory, RingParams, RingRegister,
    os::{LibcFd, LibcMapping, LibcOs, process::page_size},
};
use worldports::{Clock, Group, MapFlags, Mapping, Prot, RecvMeta, RingConfig, RingIdentity};

/// `IORING_SETUP_IOPOLL`: an enter polls the device for completions.
const SETUP_IOPOLL: u32 = 1 << 0;
/// `IORING_SETUP_SQPOLL`: a kernel thread takes the submissions.
const SETUP_SQPOLL: u32 = 1 << 1;
/// `IORING_SETUP_SQ_AFF`: the submission thread runs on `sq_thread_cpu`.
const SETUP_SQ_AFF: u32 = 1 << 2;
/// `IORING_SETUP_SUBMIT_ALL`: a submit goes on past an entry that fails.
const SETUP_SUBMIT_ALL: u32 = 1 << 7;
/// `IORING_SETUP_SQE128`.
const SETUP_SQE128: u32 = 1 << 10;
/// `IORING_SETUP_CQE32`.
const SETUP_CQE32: u32 = 1 << 11;
/// `IORING_SETUP_SINGLE_ISSUER`: only the maker enters the ring.
const SETUP_SINGLE_ISSUER: u32 = 1 << 12;
/// `IORING_SETUP_DEFER_TASKRUN`: the ring's completion work runs when its issuer asks for
/// completions.
const SETUP_DEFER_TASKRUN: u32 = 1 << 13;
/// `IORING_SETUP_NO_SQARRAY`: the kernel reads entries in queue order, with no index array.
const SETUP_NO_SQARRAY: u32 = 1 << 16;
/// `IORING_OFF_SQ_RING`: the queues' mapping.
const OFF_SQ_RING: u64 = 0;
/// `IORING_OFF_SQES`: the submission entries' mapping.
const OFF_SQES: u64 = 0x1000_0000;

/// Which discipline a ring is made for: the [`RingIssuer`](worldports::RingIssuer) of its type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::os) enum Made {
    /// [`AnyThread`](worldports::AnyThread).
    Shared,
    /// [`SingleIssuer`](worldports::SingleIssuer): entered only by the calling thread, its
    /// completion work deferred to that thread's enters, with 32-byte completions.
    Single,
    /// [`Polled`](worldports::Polled): its completions polled from the device.
    Polled,
}

/// Rounds `len` up to whole pages, as a mapping's length.
pub(super) fn pages(len: usize) -> io::Result<NonZeroUsize> {
    let page = page_size().get();
    len.checked_next_multiple_of(page).and_then(NonZeroUsize::new).ok_or_else(|| io::Error::from_raw_os_error(libc::ENOMEM))
}

/// Returns the word at `offset` in the mapping at `base`.
fn word(base: NonNull<u8>, offset: usize) -> NonNull<AtomicU32> {
    // SAFETY: `offset` is inside the mapping at `base` (`Layout::of` checked every offset against
    // the mapping's length), so the pointer is not null.
    unsafe { base.add(offset).cast() }
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// Maps `len` bytes of the ring's descriptor at `offset`, shared.
    fn ring_map(&self, fd: &LibcFd<K>, offset: u64, len: usize) -> io::Result<LibcMapping<K>> {
        let len = pages(len)?;
        // SAFETY: no `MAP_FIXED`: the kernel picks the address.
        let p = unsafe { self.kernel.mmap(None, len, Prot::READ | Prot::WRITE, MapFlags::SHARED | MapFlags::POPULATE, Some(fd.as_fd()), offset) }?;
        // SAFETY: the run `mmap` just made, `len` bytes, owned by nothing else (`Kernel`'s
        // *Mapped*).
        Ok(unsafe { LibcMapping::from_raw(p, len, self.kernel.clone()) })
    }

    /// Maps `len` bytes of private memory, populated.
    pub(super) fn private_map(&self, len: usize) -> io::Result<LibcMapping<K>> {
        self.private_map_of(len, MapFlags::POPULATE)
    }

    /// Maps `len` bytes of private memory, with `more` flags.
    fn private_map_of(&self, len: usize, more: MapFlags) -> io::Result<LibcMapping<K>> {
        let len = pages(len)?;
        // SAFETY: no `MAP_FIXED`: the kernel picks the address.
        let p = unsafe {
            self.kernel.mmap(
                None,
                len,
                Prot::READ | Prot::WRITE,
                MapFlags::from_bits_retain((MapFlags::PRIVATE | more).bits() | libc::MAP_ANONYMOUS),
                None,
                0,
            )
        }?;
        // SAFETY: as `ring_map`.
        Ok(unsafe { LibcMapping::from_raw(p, len, self.kernel.clone()) })
    }

    /// `ring_setup`, `ring_setup_single_issuer` and `ring_setup_polled`, as `made` says.
    pub(in crate::os) fn ring_made(&self, cfg: &RingConfig, made: Made) -> io::Result<RingCore<K>> {
        let shape = Shape::of(cfg, page_size().get())?;
        let mut flags = SETUP_SUBMIT_ALL | SETUP_NO_SQARRAY;
        if cfg.big_entries {
            flags |= SETUP_SQE128 | SETUP_CQE32;
        }
        let single = made == Made::Single;
        if made == Made::Polled {
            flags |= SETUP_IOPOLL;
        }
        if single {
            flags |= SETUP_SINGLE_ISSUER | SETUP_DEFER_TASKRUN | SETUP_CQE32;
        }
        let mut params = RingParams::default();
        if let Some(poll) = cfg.sq_poll {
            if single {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a single-issuer ring defers its completion work, which a submission thread cannot",
                ));
            }
            flags |= SETUP_SQPOLL;
            params.sq_thread_idle = u32::try_from(poll.idle.as_millis()).unwrap_or(u32::MAX).max(1);
            if let Some(cpu) = poll.cpu {
                flags |= SETUP_SQ_AFF;
                params.sq_thread_cpu = cpu;
            }
        }
        params.flags = flags;
        let fd = LibcFd::new(self.kernel.io_uring_setup(shape.entries, &mut params)?, self.kernel.clone());
        let layout = Layout::of(&params, cfg.big_entries, flags & SETUP_CQE32 != 0)?;
        let rings = self.ring_map(&fd, OFF_SQ_RING, layout.rings_len)?;
        let sqes = self.ring_map(&fd, OFF_SQES, layout.sqes_len)?;
        let base = NonNull::new(rings.as_ptr()).unwrap_or_else(|| unreachable!("a mapping is never at 0"));
        let masks = [layout.sq_mask, layout.cq_mask].map(|at| {
            // SAFETY: a word of the queues' mapping, inside it and aligned (`Layout::of`).
            unsafe { word(base, at).as_ref() }.load(core::sync::atomic::Ordering::Relaxed)
        });
        if masks != [layout.sq_entries - 1, layout.cq_entries - 1] {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the kernel's ring masks do not match its entries"));
        }
        let words = Words {
            sq_head: word(base, layout.sq_head),
            sq_tail: word(base, layout.sq_tail),
            sq_flags: word(base, layout.sq_flags),
            cq_head: word(base, layout.cq_head),
            cq_tail: word(base, layout.cq_tail),
        };
        let ring_fd = fd.as_fd();
        self.kernel.io_uring_register(ring_fd, RingRegister::SparseFiles { count: shape.files * 2 })?;
        self.kernel.io_uring_register(ring_fd, RingRegister::FileAllocRange { at: shape.files, count: shape.files })?;
        self.kernel.io_uring_register(ring_fd, RingRegister::SparseBuffers { count: MAX_SLOTS })?;
        // Touched an operation at a time, so mapped without populating: a deep ring's scratch is
        // large and most of it may never be used.
        let scratch = self.private_map_of(layout.cq_entries as usize * SCRATCH, MapFlags::empty())?;
        let mut ring = RingCore {
            sq: Producer::new(layout.sq_entries, 0),
            cq: Consumer::new(layout.cq_entries, 0),
            words,
            sqes: NonNull::new(sqes.as_ptr()).unwrap_or_else(|| unreachable!("a mapping is never at 0")),
            sqe_size: layout.sqe_size,
            cqes: word(base, layout.cqes).cast(),
            cqe_size: layout.cqe_size,
            scratch: NonNull::new(scratch.as_ptr()).unwrap_or_else(|| unreachable!("a mapping is never at 0")),
            slot_len: shape.slot_len,
            slot_at: Vec::new(),
            pools: Vec::new(),
            zcrx: Vec::new(),
            ledger: Ledger::new(0, shape.files, layout.cq_entries),
            buffers: Buffers::new(shape.buffers, layout.cq_entries),
            identity: RingIdentity::new(),
            received: RecvMeta::default(),
            drop_within: cfg.drop_within,
            big: cfg.big_entries,
            sq_poll: cfg.sq_poll.is_some(),
            io_poll: made == Made::Polled,
            cancelled_to: None,
            guard: HostForkGuard::new(),
            issuer: single.then(super::this_thread),
            regions: ManuallyDrop::new(Regions {
                fd,
                rings,
                sqes,
                scratch,
                slots: Vec::new(),
                buf_rings: Vec::new(),
                zcrx_rings: Vec::new(),
            }),
        };
        self.slots_added(&mut ring, shape.send, None)?;
        self.slots_added(&mut ring, shape.recv.0, Some(shape.recv.1))?;
        Ok(ring)
    }

    /// `ring_new_recv_group`.
    pub(in crate::os) fn ring_grouped(&self, ring: &mut RingCore<K>, slots: u32) -> io::Result<Group> {
        ring.live()?;
        if slots == 0 || u64::from(ring.ledger.slot_count()) + u64::from(slots) + u64::from(ring.buffers.entries()) > u64::from(MAX_SLOTS) || ring.pools.len() >= usize::from(u16::MAX) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a receive pool has at least one slot, and a ring at most 16,384 slots"));
        }
        let group = self.slots_added(ring, slots, Some(slots.next_power_of_two()))?;
        Ok(ring.identity.group(group))
    }

    /// Maps `n` more slots and registers them: the send pool's when `buf_entries` is `None`, else
    /// a new receive pool's, with a buffer ring of that many entries, every slot published to it.
    /// Returns the receive pool's group.
    ///
    /// On an error nothing is added. Slots the kernel registered before it stay in its table,
    /// named by no claim and so by no operation, until the next slots registered there replace
    /// them; the kernel holds its own reference to their pages, so unmapping the program's
    /// leaves it nothing of the program's to write.
    fn slots_added(&self, ring: &mut RingCore<K>, n: u32, buf_entries: Option<u32>) -> io::Result<u16> {
        let ring_fd = ring.regions.fd.as_fd();
        let first = ring.ledger.slot_count();
        let slots = if n == 0 {
            None
        } else {
            let map = self.private_map(n as usize * ring.slot_len as usize)?;
            let addr = NonNull::new(map.as_ptr()).unwrap_or_else(|| unreachable!("a mapping is never at 0"));
            // SAFETY: the slots are the ring's own mapping, kept mapped by `regions` until the
            // ring's drop, which unmaps only once no operation that could write them is in
            // flight; no operation names them yet.
            let done = unsafe {
                self.kernel.io_uring_register_memory(
                    ring_fd,
                    RingMemory::Buffers {
                        at: first,
                        addr,
                        len: ring.slot_len,
                        count: n,
                    },
                )
            }?;
            if done != n {
                return Err(io::Error::from_raw_os_error(libc::ENOMEM));
            }
            Some((map, addr))
        };
        let group = match buf_entries {
            None => None,
            Some(entries) => {
                let map = self.private_map(entries as usize * BUF_SIZE)?;
                let addr = NonNull::new(map.as_ptr()).unwrap_or_else(|| unreachable!("a mapping is never at 0"));
                let group = u16::try_from(ring.pools.len()).unwrap_or(u16::MAX);
                // SAFETY: the buffer ring is the ring's own mapping, kept as the slots are; the
                // kernel only reads it.
                unsafe { self.kernel.io_uring_register_memory(ring_fd, RingMemory::BufferRing { addr, entries, group }) }?;
                Some((map, addr, entries))
            }
        };
        if let Some((map, addr)) = slots {
            let len = ring.slot_len as usize;
            ring.slot_at.extend((0..n as usize).map(|k| {
                // SAFETY: slot `k` of `n` in the mapping, inside it, so not null.
                unsafe { addr.add(k * len) }
            }));
            ring.regions.slots.push(map);
        }
        let Some((map, addr, entries)) = group else {
            ring.ledger.add_send(n);
            return Ok(0);
        };
        let (g, first) = ring.ledger.add_pool(n);
        ring.pools.push(BufRing {
            producer: Producer::new(entries, 0),
            entries: addr,
        });
        ring.regions.buf_rings.push(map);
        for i in first..first + n {
            ring.publish_to_pool(g, i);
        }
        Ok(g)
    }
}
