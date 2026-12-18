//! Composition: `parts!` fills each part not named with `Host`'s, and is the full literal.

use std::{cell::RefCell, ffi::OsString, io, path::Path, time::Duration};

use crate::mixed::MixFs;
use outside::{MapEnv, MemLoader};
use worldports::{
    Cells, Clock, Env, EventfdFlags, Fs, Issuer, Library, Loader, Net, NoEnv, NoFs, NoLoader, NoNet, NoOs, NoProcesses, NoRandom, NoShm, NoSignals, NoThreads, Os, Processes, Random, Scheduled, Shm,
    Signal, Signals, Threads, World, WorldCell,
};
use worldports_host::{DlLoader, Host, LibcNet, LibcOs, LibcProcesses, LibcRandom, LibcSignals, LibcThreads, Linux, ManualClock, Parts, PosixShm, StdEnv, StdFs, SystemClock, parts};

#[test]
fn each_key_replaces_one_part_and_leaves_the_others_as_hosts() {
    let env = MapEnv::default();
    env.set("SPX_FEED_DIR", "/srv/feeds");
    let w = parts! { env: env.clone() };
    assert_eq!((w.clock, w.fs), (SystemClock, StdFs));
    assert_eq!(w.env().var("SPX_FEED_DIR").as_deref(), Some("/srv/feeds"));

    let fs = MixFs::default();
    let w = parts! { fs: fs.clone() };
    w.fs().write("/spx.last", "6050.25").expect("in memory");
    assert_eq!(fs.read_to_string("/spx.last").expect("shared"), "6050.25");
    assert_eq!(w.env, StdEnv);
    assert_eq!((w.shm, w.loader), (PosixShm, DlLoader));
}

#[test]
fn keys_come_in_any_order_with_or_without_a_trailing_comma() {
    let clock = ManualClock::at("2026-12-09T14:30:00Z");
    let a = parts! { env: MapEnv::default(), clock: clock.clone(), fs: MixFs::default(), };
    let b = parts! { fs: MixFs::default(), clock: clock.clone(), env: MapEnv::default() };
    clock.advance(Duration::from_secs(1));
    assert_eq!(a.clock().now(), b.clock().now());
}

#[test]
fn the_macro_writes_the_full_literal() {
    let clock = ManualClock::at("2026-12-09T14:30:00Z");
    let by_macro: Parts<ManualClock> = parts! { clock: clock.clone() };
    let by_literal: Parts<ManualClock> = Parts {
        clock: clock.clone(),
        fs: StdFs,
        env: StdEnv,
        os: LibcOs::reading(clock.clone()),
        net: LibcNet::reading(clock.clone()),
        processes: LibcProcesses::reading(clock.clone()),
        signals: LibcSignals::reading(clock.clone()),
        shm: PosixShm,
        loader: DlLoader,
        random: LibcRandom,
        threads: LibcThreads::reading(clock),
        kernel: Linux,
        cells: Cells::new(),
    };
    assert_eq!((by_macro.fs, by_macro.env), (by_literal.fs, by_literal.env));
    assert_eq!(by_macro.clock().now(), by_literal.clock().now());
}

#[test]
fn the_clock_is_evaluated_before_the_other_parts() {
    let order = RefCell::new(Vec::new());
    let _w = parts! {
        env: { order.borrow_mut().push("env"); StdEnv },
        clock: { order.borrow_mut().push("clock"); SystemClock },
    };
    assert_eq!(*order.borrow(), ["clock", "env"]);
}

/// An environment that is a unit type: a double with nothing to hold.
#[derive(Clone, Copy)]
struct Empty;

impl<T: Threads> Scheduled<T> for Empty {}

impl Env for Empty {
    fn args_os(&self) -> Vec<OsString> {
        Vec::new()
    }
    fn var_os(&self, _: &str) -> Option<OsString> {
        None
    }
    fn vars(&self) -> Vec<(OsString, OsString)> {
        Vec::new()
    }
}

#[test]
fn a_world_of_zero_sized_parts_holds_only_its_cells() {
    assert_eq!(size_of::<Parts<SystemClock, StdFs, Empty>>(), size_of::<Cells>());
    assert_eq!(parts! { env: Empty }.env().vars(), []);
}

/// The main program's token, as a library caches it per world.
fn main_program<W: World>(w: &W) -> Library {
    static MAIN: WorldCell<Library> = WorldCell::new();
    *w.cached(&MAIN, || w.loader().main_program()).expect("one thread looks")
}

/// A token's issuer, cached beside it: `init` reads another static through the same world.
fn issuer_of_main<W: World>(w: &W) -> Issuer {
    static ISSUER: WorldCell<Issuer> = WorldCell::new();
    *w.cached(&ISSUER, || main_program(w).issuer()).expect("one thread looks")
}

/// A world with a loader of its own and `Host`, in one process, keep their own cached values:
/// `Host`'s loader is never handed the other loader's token.
///
/// Doors: `World::cached`, `Parts::cells`, `Parts::with_cells`.
#[test]
#[cfg_attr(miri, ignore = "the dynamic linker")]
fn a_composed_world_and_host_keep_their_own_cached_values() {
    let fake = parts! { loader: MemLoader };
    let lib = main_program(&fake);
    assert_eq!(lib.issuer(), MemLoader.main_program().issuer());
    let host_lib = main_program(&Host);
    assert_eq!(Host.loader().object_of(host_lib).issuer(), Host.loader().main_program().issuer(), "Host's own token");
    assert_eq!(fake.loader().object_of(main_program(&fake)).issuer(), lib.issuer(), "the composed world's, unchanged");
    let copy = fake;
    assert_eq!(main_program(&copy), lib, "a copy is the same world");
    assert_eq!(issuer_of_main(&fake), lib.issuer(), "a cached value read inside another's `init`");
    assert_ne!(issuer_of_main(&parts! { cells: Cells::PROCESS }), lib.issuer(), "the process's cells are Host's");
    assert_eq!(main_program(&parts! { cells: Cells::PROCESS }), host_lib);
    assert_eq!(main_program(&parts! {}.with_cells(Cells::PROCESS)), host_lib);
    assert_eq!(main_program(&Parts::host()), host_lib);
}

/// Each stand-in of the contract composes alone beside `Host`'s other parts, and answers
/// `Unsupported` while the parts beside it are the real ones.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn each_stand_in_composes_alone() {
    let unsupported = |answer: io::Result<()>| answer.is_err_and(|e| e.kind() == io::ErrorKind::Unsupported);
    let w = parts! { fs: NoFs };
    assert!(unsupported(w.fs().metadata(Path::new("/")).map(drop)));
    assert!(w.os().getpid().as_raw() > 0);
    // The system's stand-in answers a wait at once, which is right only with no other thread.
    let w = parts! { os: NoOs, threads: NoThreads };
    assert!(unsupported(w.os().eventfd(0, EventfdFlags::empty()).map(drop)));
    assert!(w.fs().metadata(Path::new("/")).is_ok());
    let w = parts! { shm: NoShm };
    assert!(unsupported(w.shm().open("/worldports-no-such-region").map(drop)));
    let w = parts! { net: NoNet };
    assert!(unsupported(w.net().interfaces().map(drop)));
    let w = parts! { env: NoEnv };
    assert_eq!(w.env().var_os("SPX_FEED_DIR"), None);
    let w = parts! { loader: NoLoader };
    assert!(w.loader().in_process(c"libc.so.6").is_none());
    let w = parts! { processes: NoProcesses };
    assert!(unsupported(w.processes().stdin().map(drop)));
    let w = parts! { signals: NoSignals };
    assert!(unsupported(w.signals().kill(w.os().getpid(), Signal::TERM)));
    let w = parts! { random: NoRandom };
    assert!(unsupported(w.random().fill(&mut [0; 8])));
    let w = parts! { threads: NoThreads };
    assert!(w.os().getpid().as_raw() > 0);
}
