//! Conformance of the threads part on the real worlds, the stand-ins, and the type identities the
//! part promises.
//!
//! Doors: `threads.spawn`, `threads.join`, `threads.join_by`, `threads.yield_now`,
//! `threads.lock`, `threads.lock_by`, `threads.condvar_wait_by`, `threads.condvar_notify_one`,
//! `threads.park_by`, `threads.unpark`, `threads.barrier_wait_by`.

use std::{
    any::TypeId,
    io,
    net::SocketAddr,
    num::NonZeroUsize,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use worldports::{
    AtomicOf, AtomicWord, Clock, Command, Env, Fs, Loader, MutexOf, Net, NoEnv, NoFs, NoLoader, NoNet, NoOs, NoProcesses, NoRandom, NoShm, NoSignals, NoThreads, Os, Port, Processes, Random, Shm,
    Table, Threads, Timestamp, World,
};
use worldports_host::{Host, ManualClock, Parts, SystemClock, TokioClock, parts};

use crate::{
    alike,
    kernel::{Counting, counted},
};

/// Starts a thread, joins it with a deadline, and checks a spent handle, a long name and a lock
/// held past a deadline.
pub(crate) fn spawns<W: World>(w: &W) -> Vec<String> {
    let t = w.threads();
    let deadline = w.clock().now() + Duration::from_secs(5);
    let shared = Arc::new(t.mutex(0_u32));
    let theirs = Arc::clone(&shared);
    let worker = t.clone();
    let mut h = t
        .spawn("spx-worker", move || {
            *worker.lock_by(&theirs, deadline).expect("the lock in time") += 1;
            6050_u32
        })
        .expect("a thread");
    let joined = t.join_by(&mut h, deadline).map(|j| j.map(|r| r.ok()));
    let spent = t.join(&mut h).map_err(|e| e.kind());
    let mut quick = t.spawn("spx-quick", || 5912_u32).expect("a thread");
    let looked = loop {
        match t.join(&mut quick) {
            Ok(None) if w.clock().now() < deadline => t.yield_now(),
            other => break other.map(|j| j.map(|r| r.ok())),
        }
    };
    let long = t.spawn("sixteen-bytes-xx", || ()).map(drop).map_err(|e| e.kind());
    let g = t.lock(&shared).expect("free");
    let late = t.lock_by(&shared, w.clock().now() + Duration::from_millis(5)).is_none();
    let counted = *g;
    drop(g);
    t.yield_now();
    vec![
        format!("joined {joined:?}"),
        format!("spent {spent:?}"),
        format!("looked {looked:?}"),
        format!("long name {long:?}"),
        format!("held lock times out {late}, counted {counted}"),
    ]
}

/// Doors: `threads.spawn`, `threads.join`, `threads.join_by`, `threads.lock`, `threads.lock_by`,
/// `threads.yield_now`.
#[test]
#[cfg_attr(miri, ignore = "real threads and futexes")]
fn spawns_answer_alike() {
    let system = spawns(&Host);
    assert_eq!(
        system,
        [
            "joined Ok(Some(Some(6050)))",
            "spent Err(InvalidInput)",
            "looked Ok(Some(Some(5912)))",
            "long name Err(InvalidInput)",
            "held lock times out true, counted 1",
        ]
    );
    alike(&system, &spawns(&parts! {}));
    alike(&system, &spawns(&counted()));
}

/// A condvar waiter sees its notify, a parked thread its unpark, and a barrier releases its
/// generation with one leader.
#[test]
#[cfg_attr(miri, ignore = "real threads and futexes")]
fn the_waits_are_released() {
    let t = Host.threads();
    let deadline = Host.clock().now() + Duration::from_secs(5);
    let shared = Arc::new((t.mutex(false), t.condvar(), t.barrier(NonZeroUsize::new(2).expect("2"))));
    let me = t.current();
    let theirs = Arc::clone(&shared);
    let mut h = t
        .spawn("spx-signal", move || {
            let t = Host.threads();
            *t.lock_by(&theirs.0, deadline).expect("in time") = true;
            t.condvar_notify_one(&theirs.1);
            t.unpark(&me);
            t.barrier_wait_by(&theirs.2, deadline).expect("released")
        })
        .expect("a thread");
    let mut g = t.lock_by(&shared.0, deadline).expect("in time");
    while !*g {
        g = t.condvar_wait_by(&shared.1, g, deadline).expect("notified in time");
    }
    drop(g);
    assert_eq!(t.park_by(deadline), Some(()));
    let mine = t.barrier_wait_by(&shared.2, deadline).expect("released");
    let theirs = t.join_by(&mut h, deadline).expect("no error").expect("in time").expect("no panic");
    assert!(mine != theirs, "one leader");
}

/// A world of stand-ins: every call that can fail is refused, every other answers empty, and
/// one thread's locks work.
#[derive(Clone)]
struct Nothing;

impl World for Nothing {
    type Clock = ManualClock;
    type Fs = NoFs;
    type Env = NoEnv;
    type Os = NoOs;
    type Net = NoNet;
    type Processes = NoProcesses;
    type Signals = NoSignals;
    type Shm = NoShm;
    type Loader = NoLoader;
    type Random = NoRandom;
    type Threads = NoThreads;
    type Endpoint<P: Port> = <Host as World>::Endpoint<P>;
    type Store<T: Table> = <Host as World>::Store<T>;

    fn clock(&self) -> ManualClock {
        ManualClock::at("2026-12-10T14:30:00Z")
    }
    fn fs(&self) -> &NoFs {
        &NoFs
    }
    fn env(&self) -> &NoEnv {
        &NoEnv
    }
    fn os(&self) -> &NoOs {
        &NoOs
    }
    fn net(&self) -> &NoNet {
        &NoNet
    }
    fn processes(&self) -> &NoProcesses {
        &NoProcesses
    }
    fn signals(&self) -> &NoSignals {
        &NoSignals
    }
    fn shm(&self) -> &NoShm {
        &NoShm
    }
    fn loader(&self) -> &NoLoader {
        &NoLoader
    }
    fn random(&self) -> &NoRandom {
        &NoRandom
    }
    fn threads(&self) -> &NoThreads {
        &NoThreads
    }
    fn endpoint<P: Port>(&self, port: P, addr: SocketAddr) -> Self::Endpoint<P> {
        Host.endpoint(port, addr)
    }
    fn store<T: Table>(&self, table: T, url: &str) -> Self::Store<T> {
        Host.store(table, url)
    }
}

#[test]
fn the_stand_ins_refuse_or_answer_empty() {
    let w = Nothing;
    let unsupported = |r: io::Result<()>| r.map_err(|e| e.kind()) == Err(io::ErrorKind::Unsupported);
    assert!(unsupported(w.fs().read("/spx.close").map(drop)));
    assert!(unsupported(w.os().umask().map(drop)));
    assert!(unsupported(w.net().unix_stream_pair().map(drop)));
    assert!(unsupported(w.processes().spawn(&Command::new("true"), &[]).map(drop)));
    assert!(unsupported(w.processes().stdin().map(drop)));
    assert!(unsupported(w.shm().unlink("spx")));
    assert!(unsupported(w.random().fill(&mut [0; 8])));
    assert!(unsupported(w.threads().spawn("spx", || ()).map(drop)));
    assert!(w.env().var("SPX_FEED").is_none());
    assert_eq!(w.env().current_dir().expect("an answer"), Path::new("/"));
    assert_eq!(w.os().page_size().get(), 4096);
    assert!(w.loader().global_symbol(c"malloc").is_none());
    let m = w.threads().mutex(5912_u32);
    assert_eq!(w.threads().lock_by(&m, Timestamp::ZERO).map(|g| *g), Some(5912));
    let t = w.threads();
    assert!(t.park_by(Timestamp::MAX).is_none(), "no permit: nothing can wake the one thread");
    t.unpark(&t.current());
    assert!(t.park_by(Timestamp::MAX).is_some(), "its own unpark gave the permit");
    assert!(t.park_by(Timestamp::MAX).is_none(), "the park took it");
}

/// Host's parts compose with the single-threaded stand-in: each is scheduled by `NoThreads`.
#[test]
fn host_parts_compose_with_no_threads() {
    let w = parts! { threads: NoThreads };
    assert!(w.threads().spawn("spx", || ()).is_err());
    assert!(w.env().var("PATH").is_some());
}

/// One stored type per resource, whatever the clock or kernel: two worlds of one machine share
/// what is keyed by their stored types.
#[test]
fn the_lock_and_atomic_types_do_not_depend_on_the_clock_or_kernel() {
    fn same<A: 'static, B: 'static>() -> bool {
        TypeId::of::<A>() == TypeId::of::<B>()
    }
    type Manual = Parts<ManualClock>;
    assert!(same::<MutexOf<Host, u8>, MutexOf<Host<TokioClock>, u8>>());
    assert!(same::<MutexOf<Host, u8>, MutexOf<Manual, u8>>());
    assert!(same::<AtomicOf<Host, u64>, AtomicU64>());
    assert!(same::<AtomicOf<Manual, u64>, AtomicOf<Host<SystemClock, Counting>, u64>>());
    let a = <AtomicOf<Host, u64> as AtomicWord<u64>>::new(1);
    assert_eq!(a.fetch_add(1, Ordering::Relaxed), 1);
}
