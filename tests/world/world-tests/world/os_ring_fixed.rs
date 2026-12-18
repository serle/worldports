//! The ring's fixed reads and writes of the caller's registered ranges on the real kernel: a
//! registration, a write and a read through slices, the refusals that hand each claim back, and
//! the table's limit.

use std::{fs, io, ptr::NonNull, time::Duration};

use worldports::{BufferIndex, Completion, MapFlags, Mapping, MemfdFlags, Prot, RingConfig, RingOp, Rlimit, RlimitResource, RwFlags, Token, World, prelude::*};
use worldports_host::{Host, parts};

use crate::{alike, kernel::counted, net_messages::in_a_child, os_ring::small};

/// Registers `map` on `ring`.
fn registered<W: World>(w: &W, ring: &mut worldports::RingOf<W>, map: &<W::Os as Os>::Mapping) -> io::Result<BufferIndex> {
    let addr = NonNull::new(map.as_ptr()).expect("a mapping is never at 0");
    // SAFETY: the test's own anonymous mapping, kept mapped and untouched while a fixed operation
    // names it, and unmapped only after the claim is given back.
    unsafe { w.os().ring_register_buffer(ring, addr, map.len()) }
}

/// Waits for one completion and answers its result and whether it handed a slice back.
fn reaped<W: World>(w: &W, ring: &mut worldports::RingOf<W>) -> String {
    let os = w.os();
    let _ = os.ring_enter_by(ring, 1, w.clock().now() + Duration::from_secs(1));
    let mut c = os.ring_next(ring).expect("ring_next").expect("a completion");
    let back = c.take_fixed_slice().is_some();
    format!("{}:{:?} slice back {back}", c.token().0, c.result().map_err(|e| e.raw_os_error()))
}

/// A registered range through one life: a table larger than the kernel's refused at setup, a
/// second registration past the caller's entries, a fixed write and read, an unregister refused
/// while one is out, and a slice of an entry given back refused.
pub(crate) fn fixed<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    let mut out = Vec::new();
    let too_big = os.ring_setup(RingConfig { buffers: 1 << 14, ..small() }).map(drop).map_err(|e| e.kind());
    out.push(format!("too big {too_big:?}"));
    let mut ring = os.ring_setup(RingConfig { buffers: 1, ..small() }).expect("ring_setup");
    let map = os.mmap_anon(8192, Prot::READ | Prot::WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    let memfd = os.memfd_create(c"ring-fixed", MemfdFlags::CLOEXEC).expect("memfd_create");
    let file = os.ring_register(&mut ring, &memfd).expect("ring_register");
    let buffer = registered(w, &mut ring, &map).expect("ring_register_buffer");
    let second = registered(w, &mut ring, &map)
        .map(|b| os.ring_unregister_buffer(&mut ring, b).map_err(|e| e.error.kind()))
        .map_err(|e| e.raw_os_error());
    out.push(format!("second {second:?}"));
    let slice = buffer.slice(0..4096, None).expect("a slice");
    // SAFETY: the test touches the mapping through no reference until the write is reaped.
    os.ring_push(&mut ring, unsafe { RingOp::write_fixed(&file, 0, slice, RwFlags::empty(), Token(1)) })
        .map_err(|e| e.error)
        .expect("ring_push");
    os.ring_submit(&mut ring).expect("ring_submit");
    let stats = os.ring_stats(&ring).expect("ring_stats");
    out.push(format!("counted {} {}", stats.buffers, stats.fixed_in_flight));
    let busy = os.ring_unregister_buffer(&mut ring, buffer).expect_err("a write is out");
    out.push(format!("busy {:?}", busy.error.kind()));
    let buffer = busy.value;
    out.push(format!("write {}", reaped(w, &mut ring)));
    let into = buffer.slice(4096..8192, None).expect("a slice");
    // SAFETY: as the write: no reference into the mapping until the read is reaped.
    os.ring_push(&mut ring, unsafe { RingOp::read_fixed(&file, 0, into, RwFlags::empty(), Token(2)) })
        .map_err(|e| e.error)
        .expect("ring_push");
    os.ring_submit(&mut ring).expect("ring_submit");
    out.push(format!("read {}", reaped(w, &mut ring)));
    let release = os.ring_unregister_buffer(&mut ring, buffer).map_err(|e| e.error).expect("ring_unregister_buffer");
    // SAFETY: the push is refused (the entry was given back), so the kernel reads nothing; were it
    // taken, the test touches the mapping through no reference.
    let stale = os
        .ring_push(&mut ring, unsafe { RingOp::write_fixed(&file, 0, slice, RwFlags::empty(), Token(3)) })
        .map_err(|e| e.error.kind());
    out.push(format!("stale {stale:?}"));
    let before = os.ring_stats(&ring).expect("ring_stats");
    let early = registered(w, &mut ring, &map).map(drop).map_err(|e| e.raw_os_error());
    out.push(format!("unpinning {} {} again {early:?}", before.buffers, before.unpinning));
    // The kernel's word that it unpinned the pages is a completion of the ring's own, which a
    // read of the program's completions reaps.
    let early = os.ring_buffer_released(&ring, release).expect("ring_buffer_released");
    out.push(format!("next {:?}", os.ring_next(&mut ring).expect("ring_next").is_some()));
    let after = os.ring_stats(&ring).expect("ring_stats");
    out.push(format!("unpinned {}", after.unpinning));
    let late = os.ring_buffer_released(&ring, release).expect("ring_buffer_released");
    let mut drained = Vec::new();
    let first = os.ring_released_buffers(&mut ring, &mut drained).expect("ring_released_buffers");
    let second = os.ring_released_buffers(&mut ring, &mut drained).expect("ring_released_buffers");
    out.push(format!("released {early} {late} drained {first} {second} {}", drained == [release]));
    let again = registered(w, &mut ring, &map).expect("the index is free once its tag is reaped");
    os.ring_unregister_buffer(&mut ring, again).map_err(|e| e.error).expect("ring_unregister_buffer");
    let _ = os.ring_next(&mut ring).expect("ring_next");
    let read_only = os.mmap_anon(4096, Prot::READ, MapFlags::PRIVATE).expect("mmap_anon");
    let refused = registered(w, &mut ring, &read_only).map(drop).map_err(|e| e.raw_os_error());
    out.push(format!("read-only {refused:?}"));
    let addr = NonNull::new(map.as_ptr()).expect("a mapping is never at 0");
    // SAFETY: refused before the kernel is asked: a range past 1 GiB is never registered.
    let past = unsafe { os.ring_register_buffer(&mut ring, addr, (1 << 30) + 1) }.map(drop).map_err(|e| e.kind());
    out.push(format!("past 1 GiB {past:?}"));
    os.ring_unregister(&mut ring, file).map_err(|e| e.error).expect("ring_unregister");
    out
}

/// A registration past `RLIMIT_MEMLOCK` is refused with `ENOMEM`: the kernel charges the pinned
/// pages to the limit (a process without `CAP_IPC_LOCK`).
fn past_the_memlock_limit() -> bool {
    let os = Host.os();
    let mut ring = os.ring_setup(RingConfig { buffers: 1, ..small() }).expect("ring_setup");
    let map = os.mmap_anon(4 << 20, Prot::READ | Prot::WRITE, MapFlags::PRIVATE).expect("mmap_anon");
    // The hard limit stays the machine's: only a privileged process may raise it.
    let hard = os.getrlimit(RlimitResource::Memlock).expect("getrlimit").hard;
    let limit = Rlimit { soft: Some(64 << 10), hard };
    if os.setrlimit(RlimitResource::Memlock, limit).is_err() {
        return false;
    }
    registered(&Host, &mut ring, &map).map(drop).map_err(|e| e.raw_os_error()) == Err(Some(libc::ENOMEM))
}

/// Doors: `os.ring_register_buffer` past `RLIMIT_MEMLOCK`.
#[test]
#[cfg_attr(miri, ignore = "io_uring")]
fn a_range_past_the_memlock_limit_is_refused() {
    // `CapEff` in `/proc/self/status`; `CAP_IPC_LOCK` is bit 14.
    let status = fs::read_to_string("/proc/self/status").expect("/proc/self/status");
    let eff = status.lines().find_map(|l| l.strip_prefix("CapEff:")).map(str::trim).and_then(|h| u64::from_str_radix(h, 16).ok());
    if eff.is_none_or(|bits| bits & (1 << 14) != 0) {
        eprintln!("skipped: CAP_IPC_LOCK lifts the limit");
        return;
    }
    assert!(in_a_child(past_the_memlock_limit));
}

/// Doors: `os.ring_register_buffer`, `os.ring_unregister_buffer`, `RingOp::read_fixed`,
/// `RingOp::write_fixed`, `Completion::take_fixed_slice`.
#[test]
#[cfg_attr(miri, ignore = "io_uring")]
fn a_registered_range_answers_alike() {
    let system = fixed(&Host);
    assert_eq!(
        system,
        [
            "too big Err(InvalidInput)",
            "second Err(Some(23))",
            "counted 1 1",
            "busy ResourceBusy",
            "write 1:Ok(4096) slice back true",
            "read 2:Ok(4096) slice back true",
            "stale Err(InvalidInput)",
            "unpinning 0 1 again Err(Some(23))",
            "next false",
            "unpinned 0",
            "released false true drained 1 0 true",
            "read-only Err(Some(14))",
            "past 1 GiB Err(InvalidInput)",
        ]
    );
    alike(&system, &fixed(&parts! {}));
    alike(&system, &fixed(&counted()));
}
