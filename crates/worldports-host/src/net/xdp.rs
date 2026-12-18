//! `AF_XDP` over a `Kernel`: the UMEM and the two halves of a socket `LibcNet` hands out.
//!
//! The system calls are in [`calls`]. A half's bursts are [`ring`]'s code over the socket's
//! mapped rings ([`words`]): they make no call and tell no kernel.

mod calls;
#[cfg(all(test, worldports_loom))]
mod loom_models;
mod memory;
mod ring;
#[cfg(test)]
mod ring_tests;
mod words;

use core::{
    fmt,
    ops::Range,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};
use std::{
    os::fd::{AsFd, AsRawFd, BorrowedFd},
    sync::{Arc, Mutex},
};

use self::{
    memory::Memory,
    ring::{Consuming, Producing},
    words::Words,
};
use super::LibcNet;
use crate::{HostForkGuard, Kernel, LibcFd, LibcMapping, Linux};
use worldports::{AsSocket, Clock, ForkGuard, Frame, Leak, XdpDesc, XdpRx, XdpTag, XdpTx, XdpUmem};

/// One mapped ring: where its words lie, and the mapping that keeps them there.
struct Mapped<T, K: Kernel> {
    words: Words<T>,
    map: LibcMapping<K>,
}

/// The four rings of a socket not yet bound, in the kernel's order: rx, tx, fill, completion.
struct Rings<K: Kernel> {
    rx: Mapped<XdpDesc, K>,
    tx: Mapped<XdpDesc, K>,
    fill: Mapped<u64, K>,
    completion: Mapped<u64, K>,
}

// SAFETY: the pointers in the rings' `Words` point into the mappings beside them, which this
// value owns: moving it to another thread moves both.
unsafe impl<K: Kernel> Send for Rings<K> {}

/// Where a UMEM's own descriptor stands: it is the first socket bound on the UMEM.
enum First<K: Kernel> {
    /// No bind was tried: the descriptor has no rings.
    Unbound,
    /// A bind made the rings, of these sizes, and the kernel refused it: the next one uses them.
    Refused(Box<Rings<K>>, [u32; 4]),
    /// Bound: every later socket has a descriptor of its own, shares the UMEM, and runs in
    /// this socket's mode.
    Bound {
        /// Whether the kernel granted zero-copy.
        zero_copy: bool,
        /// Whether it was bound with need-wakeup.
        need_wakeup: bool,
    },
}

/// A UMEM [`LibcNet`](struct@LibcNet) made: the mapped memory, and the `AF_XDP` descriptor it
/// is registered on, which becomes the first socket bound.
///
/// ```no_run
/// use worldports::{Frames, Outgoing, Received, XdpBind, XdpUmemConfig, prelude::*};
/// use worldports_host::Host;
///
/// let net = Host.net();
/// let umem = net.xdp_umem(&XdpUmemConfig::default())?;
/// let (mut rx, mut tx) = net.xdp_bind(&umem, &XdpBind::new(net.if_nametoindex("eth0")?, 0))?;
/// // A BPF library steers queue 0 to the socket here: either half is its descriptor.
/// let mut free = Frames::<64>::new(&umem);
/// umem.issue(&mut free);
/// rx.fill(&mut free);
/// let (mut arrived, mut out) = (Received::<64>::new(&umem), Outgoing::<64>::new(&umem));
/// loop {
///     if rx.needs_kick() {
///         net.xdp_kick_rx(&rx)?;
///     }
///     rx.receive(&mut arrived);
///     while out.room() > 0 {
///         let Some(mut frame) = arrived.pop() else { break };
///         frame.bytes_mut(&umem)[..6].copy_from_slice(&[0xff; 6]);
///         let _ = out.push_received(frame);
///     }
///     tx.transmit(&mut out);
///     if tx.needs_kick() {
///         net.xdp_kick_tx(&tx)?;
///     }
///     tx.complete(&mut free);
///     rx.fill(&mut free);
/// }
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct LibcXdpUmem<K: Kernel = Linux> {
    socket: Arc<LibcFd<K>>,
    memory: Memory<K>,
    /// The registered bytes: `chunks * chunk_size`, at most the mapping's.
    len: usize,
    chunk_size: u32,
    chunks: u32,
    tag: XdpTag,
    /// The first chunk never handed out.
    unissued: AtomicU32,
    first: Mutex<First<K>>,
    guard: HostForkGuard,
}

impl<K: Kernel> fmt::Debug for LibcXdpUmem<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "LibcXdpUmem({} x {} at {:p}, tag {}, fd {})",
            self.chunks,
            self.chunk_size,
            self.memory.as_ptr(),
            self.tag,
            self.socket.as_fd().as_raw_fd()
        )
    }
}

impl<K: Kernel> LibcXdpUmem<K> {
    /// The chunk `frame` names, or a panic: a chunk of another UMEM, or an address outside
    /// this one.
    #[inline]
    #[track_caller]
    fn chunk(&self, frame: &Frame) -> *mut u8 {
        assert!(frame.tag() == self.tag.get(), "a frame of UMEM {} used with UMEM {}", frame.tag(), self.tag);
        let at = usize::try_from(frame.addr()).unwrap_or(usize::MAX);
        assert!(
            at % self.chunk_size as usize == 0 && at.checked_add(self.chunk_size as usize).is_some_and(|end| end <= self.len),
            "a frame at {at:#x} is not a chunk of the UMEM of {:#x} bytes",
            self.len
        );
        self.memory.as_ptr().wrapping_add(at)
    }
}

// SAFETY: the tag is drawn with `XdpTag::next` for this UMEM alone; the chunk size is 2048 or
// 4096, fixed at the making, and `chunks × chunk_size` is `len`, at most the mapping's; `take_unissued` advances
// an atomic cursor that answers each index once, and `taken` reads that cursor; `bytes` and
// `bytes_mut` check the frame's tag and slice its chunk inside the mapping.
unsafe impl<K: Kernel> XdpUmem for LibcXdpUmem<K> {
    #[inline]
    fn tag(&self) -> XdpTag {
        self.tag
    }
    #[inline]
    fn chunk_size(&self) -> u32 {
        self.chunk_size
    }
    #[inline]
    fn chunks(&self) -> u32 {
        self.chunks
    }
    #[inline]
    fn as_ptr(&self) -> *mut u8 {
        self.memory.as_ptr()
    }
    #[inline]
    fn len(&self) -> usize {
        self.len
    }
    #[inline]
    #[track_caller]
    fn bytes<'a>(&'a self, frame: &'a Frame) -> &'a [u8] {
        let p = self.chunk(frame);
        // SAFETY: `chunk` checked the chunk lies in the registered memory, which `self` keeps
        // mapped for `'a`. The token is the one right to the chunk: one is minted per chunk
        // (`take_unissued`, and a ring's return of a chunk given to it, whose token the giving
        // consumed), so while it is borrowed nothing writes the bytes: no other token exists,
        // and the kernel writes only chunks it was given (`Kernel`'s *XDP rings*).
        unsafe { core::slice::from_raw_parts(p, self.chunk_size as usize) }
    }
    #[inline]
    #[track_caller]
    fn bytes_mut<'a>(&'a self, frame: &'a mut Frame) -> &'a mut [u8] {
        let p = self.chunk(frame);
        // SAFETY: as `bytes`; the token is borrowed uniquely for `'a`, so the slice is the only
        // reference to the chunk.
        unsafe { core::slice::from_raw_parts_mut(p, self.chunk_size as usize) }
    }
    fn taken(&self) -> u32 {
        self.unissued.load(Relaxed)
    }
    fn take_unissued(&self, max: u32) -> Range<u32> {
        if self.guard.is_forked() {
            return 0..0;
        }
        let mut end = 0;
        let start = self
            .unissued
            .try_update(Relaxed, Relaxed, |at| {
                end = at.saturating_add(max).min(self.chunks);
                Some(end)
            })
            .unwrap_or(self.chunks);
        start..end
    }
}

impl<K: Kernel> Leak for LibcXdpUmem<K> {
    /// Forgets the mapping, mapped, and the descriptor, open, once no socket bound on it holds
    /// it too.
    #[track_caller]
    fn leak(self) {
        let Self { socket, memory, first, .. } = self;
        drop(first);
        memory.leak();
        leak_socket(socket);
    }
}

/// Tells the kernel the socket is kept and forgets it, open, if this is its last holder; the
/// other holder's drop or leak decides otherwise.
#[track_caller]
fn leak_socket<K: Kernel>(socket: Arc<LibcFd<K>>) {
    if let Some(fd) = Arc::into_inner(socket) {
        fd.leak_socket();
    }
}

/// Writes what both halves share: `Debug`, the descriptor, `Leak`, the socket marker, and the
/// thread markers.
macro_rules! half {
    ($name:ident, $a:ident, $b:ident) => {
        impl<K: Kernel> fmt::Debug for $name<K> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({}, tag {})"), self.socket.as_fd().as_raw_fd(), self.tag)
            }
        }
        impl<K: Kernel> AsFd for $name<K> {
            #[inline]
            fn as_fd(&self) -> BorrowedFd<'_> {
                self.socket.as_fd()
            }
        }
        impl<K: Kernel> Leak for $name<K> {
            /// Forgets the half's two rings, mapped, and the socket, open, once the other half
            /// (and, for a UMEM's first socket, the UMEM) is leaked or dropped too.
            #[track_caller]
            fn leak(self) {
                let Self { socket, maps, .. } = self;
                maps.into_iter().for_each(Leak::leak);
                leak_socket(socket);
            }
        }
        impl<C: Clock, K: Kernel, K2: Kernel> AsSocket<LibcNet<C, K>> for $name<K2> {}
        // SAFETY: the pointers in the two ring ends point into the mappings in `maps`, which
        // the value owns: moving it to another thread moves both, and nothing is thread-local.
        unsafe impl<K: Kernel> Send for $name<K> {}
        // SAFETY: a shared reference reads plain fields and one atomic word of a ring (its
        // flags); a burst, which moves a ring's indices, takes `&mut self`.
        unsafe impl<K: Kernel> Sync for $name<K> {}
    };
}

/// The receive half of an `AF_XDP` socket [`LibcNet`](struct@LibcNet) bound: its rx and fill
/// rings.
pub struct LibcXdpRx<K: Kernel = Linux> {
    rx: Consuming<XdpDesc, Words<XdpDesc>>,
    fill: Producing<u64, Words<u64>>,
    guard: HostForkGuard,
    tag: XdpTag,
    chunk_size: u32,
    zero_copy: bool,
    need_wakeup: bool,
    socket: Arc<LibcFd<K>>,
    maps: [LibcMapping<K>; 2],
}

/// The transmit half of an `AF_XDP` socket [`LibcNet`](struct@LibcNet) bound: its tx and
/// completion rings.
pub struct LibcXdpTx<K: Kernel = Linux> {
    tx: Producing<XdpDesc, Words<XdpDesc>>,
    completion: Consuming<u64, Words<u64>>,
    guard: HostForkGuard,
    tag: XdpTag,
    chunk_size: u32,
    zero_copy: bool,
    need_wakeup: bool,
    socket: Arc<LibcFd<K>>,
    maps: [LibcMapping<K>; 2],
}

/// Whether a receive half must be kicked: with need-wakeup, what the fill ring's flag word
/// says; without it never, since the driver then keeps looking at the fill ring by itself.
#[inline]
fn rx_needs_kick(need_wakeup: bool, asked: impl FnOnce() -> bool) -> bool {
    need_wakeup && asked()
}

/// Whether a transmit half must be kicked: with need-wakeup, what the tx ring's flag word
/// says; without it always, in copy mode and in zero-copy. The word says nothing then, and a
/// zero-copy driver that is not kicked sends at its next interrupt, which on an idle queue was
/// measured at a second away.
#[inline]
fn tx_needs_kick(need_wakeup: bool, asked: impl FnOnce() -> bool) -> bool {
    !need_wakeup || asked()
}

half!(LibcXdpRx, rx, fill);
half!(LibcXdpTx, tx, completion);

// SAFETY: the tag is the bound UMEM's; `receive_descs` reads the kernel's rx ring, which hands
// back only chunks given through this socket's fill ring, each once for each giving.
unsafe impl<K: Kernel> XdpRx for LibcXdpRx<K> {
    #[inline]
    fn tag(&self) -> XdpTag {
        self.tag
    }
    #[inline]
    fn chunk_size(&self) -> u32 {
        self.chunk_size
    }
    #[inline]
    fn zero_copy(&self) -> bool {
        self.zero_copy
    }
    #[inline]
    fn need_wakeup(&self) -> bool {
        self.need_wakeup
    }
    #[inline]
    fn needs_kick(&self) -> bool {
        rx_needs_kick(self.need_wakeup, || self.fill.ring().needs_wakeup())
    }
    #[inline]
    unsafe fn fill_addrs(&mut self, addrs: &[u64]) -> usize {
        if self.guard.is_forked() {
            return 0;
        }
        self.fill.push(addrs)
    }
    #[inline]
    fn receive_descs(&mut self, descs: &mut [XdpDesc]) -> usize {
        if self.guard.is_forked() {
            return 0;
        }
        self.rx.pop(descs)
    }
}

// SAFETY: the tag is the bound UMEM's; `complete_addrs` reads the kernel's completion ring,
// which hands back only chunks given through this socket's tx ring, each once for each giving.
unsafe impl<K: Kernel> XdpTx for LibcXdpTx<K> {
    #[inline]
    fn tag(&self) -> XdpTag {
        self.tag
    }
    #[inline]
    fn chunk_size(&self) -> u32 {
        self.chunk_size
    }
    #[inline]
    fn zero_copy(&self) -> bool {
        self.zero_copy
    }
    #[inline]
    fn need_wakeup(&self) -> bool {
        self.need_wakeup
    }
    #[inline]
    fn needs_kick(&self) -> bool {
        tx_needs_kick(self.need_wakeup, || self.tx.ring().needs_wakeup())
    }
    #[inline]
    unsafe fn transmit_descs(&mut self, descs: &[XdpDesc]) -> usize {
        if self.guard.is_forked() {
            return 0;
        }
        self.tx.push(descs)
    }
    #[inline]
    fn complete_addrs(&mut self, addrs: &mut [u64]) -> usize {
        if self.guard.is_forked() {
            return 0;
        }
        self.completion.pop(addrs)
    }
}
