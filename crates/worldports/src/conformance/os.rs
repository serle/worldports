//! The system calls' cases outside the waits: the process's identity calls, the umask and page
//! size, the eventfd's counting, `fcntl_setfl`, and the advice that wipes a page in a forked
//! child.

use core::{num::NonZeroU64, time::Duration};
use std::{format, io};

use super::{
    Breach,
    case::{Case, SOON},
    child::{Forker, in_child},
};
use crate::{Advice, Clock, EventfdFlags, MapFlags, Mapping, Net, Os, Pid, Prot, StatusFlag, StatusFlags, Threads, World};

/// Checks `umask`: it answers a mask of permission bits only, and reading it leaves it as it was.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn os_umask<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("os_umask", w.clock());
    let first = case.setup("os.umask", w.os().umask())?;
    case.ensure(first & !0o777 == 0, "os.umask", || format!("answered {first:#o}, which has bits outside 0o777"))?;
    let again = case.setup("os.umask", w.os().umask())?;
    case.ensure(again == first, "os.umask", || format!("answered {first:#o} and then {again:#o}: reading the mask changed it"))
}

/// Checks `page_size`: a power of two, at least 4,096.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn os_page_size<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("os_page_size", w.clock());
    let size = w.os().page_size().get();
    case.ensure(size.is_power_of_two() && size >= 4096, "os.page_size", || {
        format!("answered {size}, not a power of two of at least 4,096")
    })
}

/// Checks the identity calls behind a process model.
///
/// The process exists, its group is the one `getpgid` of itself answers, the thread's id is its own
/// in a second thread, and a thread names itself.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn process_identity<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("process_identity", w.clock()), w.os());
    let me = os.getpid();
    let exists = case.served("os.process_exists", os.process_exists(me))?;
    case.ensure(matches!(exists, Ok(true)), "os.process_exists", || format!("answered {exists:?} for the calling process"))?;
    let parent = case.served("os.process_exists", os.process_exists(os.getppid()))?;
    case.ensure(matches!(parent, Ok(true)), "os.process_exists", || format!("answered {parent:?} for the calling process's parent"))?;
    let gone = Pid::from_raw(0x3fff_ffff).map(|p| os.process_exists(p));
    case.ensure(matches!(gone, Some(Ok(false))), "os.process_exists", || format!("answered {gone:?} for a number above any pid_max"))?;
    let group = case.setup("os.getpgid", os.getpgid(me))?;
    case.ensure(group == os.getpgrp(), "os.getpgid", || {
        format!("answered {group:?} for the calling process, but `getpgrp` answers {:?}", os.getpgrp())
    })?;
    let main_tid = os.gettid();
    let theirs = w.clone();
    let mut h = case.setup(
        "threads.spawn",
        w.threads().spawn("case-identity", move || {
            let os = theirs.os();
            (os.gettid(), os.getpid(), os.prctl_set_name(c"conformance-id").map_err(|e| e.kind()))
        }),
    )?;
    let joined = case.setup("threads.join_by", w.threads().join_by(&mut h, case.after(SOON)))?;
    let Some(Ok((tid, pid, named))) = joined else {
        return Err(case.breach("threads.join_by", format!("answered {joined:?} for a thread that returns at once")));
    };
    let named = case.served_kind("os.prctl_set_name", named)?;
    case.ensure(tid != main_tid, "os.gettid", || format!("answered {tid:?} in two threads"))?;
    case.ensure(pid == me, "os.getpid", || format!("answered {pid:?} in a second thread of process {me:?}"))?;
    case.ensure(named.is_ok(), "os.prctl_set_name", || format!("answered {named:?} for a 14-byte name"))
}

/// Checks the eventfd's count.
///
/// Writes add, a read takes the sum, a semaphore read takes one, an empty read answers `Ok(None)`,
/// a write past the maximum answers `Ok(None)`, and `eventfd_write_by` completes once a read makes
/// room.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn eventfd_counter<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("eventfd_counter", w.clock()), w.os());
    let fd = case.setup("os.eventfd", os.eventfd(0, EventfdFlags::empty()))?;
    case.nothing_yet("os.eventfd_read", || os.eventfd_read(&fd))?;
    case.setup("os.eventfd_write", os.eventfd_write(&fd, 2))?;
    case.setup("os.eventfd_write", os.eventfd_write(&fd, 3))?;
    let sum = case.served("os.eventfd_read", os.eventfd_read(&fd))?;
    case.ensure(matches!(sum, Ok(Some(n)) if n.get() == 5), "os.eventfd_read", || format!("answered {sum:?} after writes of 2 and 3"))?;
    let sem = case.setup("os.eventfd", os.eventfd(2, EventfdFlags::SEMAPHORE))?;
    let one = case.served("os.eventfd_read", os.eventfd_read(&sem))?;
    case.ensure(matches!(one, Ok(Some(n)) if n.get() == 1), "os.eventfd_read", || {
        format!("answered {one:?} on a semaphore counting 2, not 1")
    })?;
    case.setup("os.eventfd_write", os.eventfd_write(&fd, u64::MAX - 1))?;
    case.nothing_yet("os.eventfd_write", || os.eventfd_write(&fd, 1))?;
    let (reader, theirs) = (w.clone(), case.setup("os.dup", os.dup(&fd))?);
    let mut h = case.setup(
        "threads.spawn",
        w.threads().spawn("case-eventfd", move || {
            let os = reader.os();
            reader.threads().park_by(reader.clock().now() + Duration::from_millis(20));
            os.eventfd_read(&theirs).map_err(|e| e.kind())
        }),
    )?;
    let room = os.eventfd_write_by(&fd, 1, case.after(SOON));
    let read: Option<Result<NonZeroU64, io::ErrorKind>> = match case.served("threads.join_by", w.threads().join_by(&mut h, case.after(SOON)))? {
        Ok(Some(Ok(r))) => case.served_kind("os.eventfd_read", r)?.transpose(),
        other => return Err(case.breach("threads.join_by", format!("the reading thread ended {other:?}"))),
    };
    case.ensure(matches!(read, Some(Ok(_))), "os.eventfd_read", || format!("answered {read:?} on a full count"))?;
    let room = case.served("os.eventfd_write_by", room)?;
    case.ensure(matches!(room, Ok(Some(()))), "os.eventfd_write_by", || {
        format!("answered {room:?}, where a read made room before its deadline")
    })
}

/// Checks `fcntl_setfl` on a socket made blocking: setting `NonBlock` reads back with
/// `fcntl_getfl`, and no other flag changed.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn setfl_nonblock<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("setfl_nonblock", w.clock()), w.os());
    let (a, _b) = case.setup("net.unix_stream_pair", w.net().unix_stream_pair())?;
    case.setup("os.fcntl_setfl", os.fcntl_setfl(&a, StatusFlag::NonBlock, false))?;
    let before = case.setup("os.fcntl_getfl", os.fcntl_getfl(&a))?;
    case.ensure(!before.contains(StatusFlags::NONBLOCK), "os.fcntl_setfl", || format!("left {before:?} after clearing `NonBlock`"))?;
    case.setup("os.fcntl_setfl", os.fcntl_setfl(&a, StatusFlag::NonBlock, true))?;
    let after = case.setup("os.fcntl_getfl", os.fcntl_getfl(&a))?;
    case.ensure(after == (before | StatusFlags::NONBLOCK), "os.fcntl_setfl", || {
        format!("changed {before:?} to {after:?}, not only `NONBLOCK`")
    })
}

/// Checks `madvise` with [`Advice::WipeOnFork`] and [`Advice::KeepOnFork`] on a private page.
///
/// A byte written to a page advised `WipeOnFork` reads zero in a forked child and keeps its value
/// in the parent; a page advised `WipeOnFork` and then `KeepOnFork` keeps its value in the child.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]; [`Breach::Child`] when the child's check fails.
pub fn wipe_on_fork<W: World>(w: &W, forker: &impl Forker) -> Result<(), Breach> {
    let (case, os) = (Case::new("wipe_on_fork", w.clock()), w.os());
    let page = os.page_size().get();
    let wiped = case.setup("os.mmap_anon", os.mmap_anon(page, Prot::READ_WRITE, MapFlags::PRIVATE))?;
    let kept = case.setup("os.mmap_anon", os.mmap_anon(page, Prot::READ_WRITE, MapFlags::PRIVATE))?;
    store(&wiped, 0x5a);
    store(&kept, 0xa5);
    case.setup("os.madvise", os.madvise(&wiped, 0..page, Advice::WipeOnFork))?;
    case.setup("os.madvise", os.madvise(&kept, 0..page, Advice::WipeOnFork))?;
    case.setup("os.madvise", os.madvise(&kept, 0..page, Advice::KeepOnFork))?;
    in_child(case.name, forker, || {
        let (w, k) = (load(&wiped), load(&kept));
        case.ensure(w == 0, "os.madvise", || format!("a page advised `WipeOnFork` reads {w:#x} in the child, not 0"))?;
        case.ensure(k == 0xa5, "os.madvise", || format!("a page advised `KeepOnFork` reads {k:#x} in the child, not 0xa5"))
    })?;
    let after = load(&wiped);
    case.ensure(after == 0x5a, "os.madvise", || {
        format!("a page advised `WipeOnFork` reads {after:#x} in the parent after the fork, not 0x5a")
    })
}

/// Writes `byte` to the first byte of `map`.
#[expect(unsafe_code, reason = "one byte written through a mapping the case made")]
fn store(map: &impl Mapping, byte: u8) {
    // SAFETY: the first byte of a writable mapping of at least a page, which the case made and
    // no Rust reference points into.
    unsafe { map.as_ptr().write_volatile(byte) };
}

/// Reads the first byte of `map`.
#[expect(unsafe_code, reason = "one byte read through a mapping the case made")]
fn load(map: &impl Mapping) -> u8 {
    // SAFETY: as in `store`, read only.
    unsafe { map.as_ptr().read_volatile() }
}

/// Checks the process's pinned and locked memory: a locked range is counted.
///
/// After `mlock` of 64 KiB, `memory_pins` answers at least that much locked, and the room it
/// leaves is no more than the limit; the range is unlocked again.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn memory_pins_count_locks<W: World>(w: &W) -> Result<(), Breach> {
    const LEN: usize = 64 << 10;
    let (case, os) = (Case::new("memory_pins_count_locks", w.clock()), w.os());
    let map = case.setup("os.mmap_anon", os.mmap_anon(LEN, Prot::READ | Prot::WRITE, MapFlags::PRIVATE))?;
    case.setup("os.mlock", os.mlock(&map, 0..LEN))?;
    let pins = os.memory_pins();
    let unlocked = os.munlock(&map, 0..LEN);
    let pins = case.setup("os.memory_pins", pins)?;
    case.ensure(pins.locked >= LEN as u64, "os.memory_pins", || format!("counted {} bytes locked with {LEN} locked", pins.locked))?;
    case.ensure(pins.limit.soft.is_none_or(|soft| pins.room().is_some_and(|room| room <= soft)), "os.memory_pins", || {
        format!("answered room {:?} past the limit {:?}", pins.room(), pins.limit.soft)
    })?;
    case.setup("os.munlock", unlocked)
}
