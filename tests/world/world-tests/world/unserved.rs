//! A conformance case on a world that does not serve what the case needs answers a breach for
//! which `Breach::is_unserved` holds, never a wrong answer: for each call a case makes, left
//! unserved alone, and for each part replaced by its stand-in. The same runs measure what each
//! case requires and what it exercises, which the list must state.
//!
//! Doors: `Breach::is_unserved`, `ListedCase::requires`, `ListedCase::exercises`, and every
//! listed case of `worldports::conformance`.

mod noted;

use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::{create_dir_all, remove_dir_all},
    io,
    path::PathBuf,
    process,
    sync::{Arc, Mutex, PoisonError},
};

use outside::Bench;
use worldports::{
    Env, Loader, NoFs, NoNet, NoProcesses, NoRandom, NoSignals, Part, PartMethod, Reach, Scheduled, Threads, World,
    conformance::{self, Breach, ListedCase, LoaderProbe, LoaderSet, Outcome, Served},
};
use worldports_host::{Host, Kernel, LibcThreads, RawCall, SiteObserver, StdEnv, SystemClock, TypedCall, parts};

use self::noted::{NotedThreads, Notes};
use crate::{alone, conformance::RealFork, lacks_node, library_sets};

/// The real system, but for one entry, which it answers as a world that does not serve the call
/// would; it lists the entries made that can be refused, and every entry it was told of.
#[derive(Clone, Default)]
pub(crate) struct Unserving(Arc<State>);

#[derive(Default)]
struct State {
    unserved: Option<&'static str>,
    made: Mutex<BTreeSet<&'static str>>,
    told: Mutex<BTreeSet<&'static str>>,
    /// The methods of the threads part the case called, which the world's threads note.
    threads: Notes,
    /// The methods of the environment the case called, which the world's environment notes.
    env: Notes,
}

impl Unserving {
    fn of(unserved: &'static str) -> Self {
        Self(Arc::new(State {
            unserved: Some(unserved),
            ..State::default()
        }))
    }

    fn made(&self) -> BTreeSet<&'static str> {
        self.0.made.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Returns every call of a part's trait made so far: the ones this kernel was told of, and
    /// the ones the threads part and the environment noted. A drop is told too, under its type's name, and is no
    /// method.
    fn exercised(&self) -> Vec<&'static str> {
        let mut entries = self.0.told.lock().unwrap_or_else(PoisonError::into_inner).clone();
        entries.extend(self.0.threads.noted());
        entries.extend(self.0.env.noted());
        entries.into_iter().filter(|entry| PartMethod::of_entry(entry).is_some()).collect()
    }
}

impl SiteObserver for Unserving {}

// SAFETY: every call is `Linux`'s; this kernel only refuses, in `enter`.
unsafe impl Kernel for Unserving {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        self.0.told.lock().unwrap_or_else(PoisonError::into_inner).insert(call.entry());
        if !call.refusable() {
            return Ok(());
        }
        self.0.made.lock().unwrap_or_else(PoisonError::into_inner).insert(call.entry());
        if self.0.unserved == Some(call.entry()) { Err(io::ErrorKind::Unsupported.into()) } else { Ok(()) }
    }
}

/// The process's environment, with the temporary directory moved to one the test removes: a
/// case whose clean-up call is the one left unserved leaves its files there. It notes each of
/// its methods a case calls, as the audited threads do.
#[derive(Clone)]
pub(crate) struct TempAt(Arc<PathBuf>, Notes);

impl TempAt {
    fn new(case: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("wp-unserved-{}-{case}", process::id()));
        create_dir_all(&dir).expect("a directory for the case's files");
        Self(Arc::new(dir), Notes::default())
    }
}

impl TempAt {
    /// Returns the process's variable `key`, or the moved directory for `TMPDIR`.
    fn variable(&self, key: &str) -> Option<OsString> {
        if key == "TMPDIR" { Some(self.0.as_os_str().to_owned()) } else { StdEnv.var_os(key) }
    }
}

impl Drop for TempAt {
    fn drop(&mut self) {
        if Arc::strong_count(&self.0) == 1 {
            // What a case left is removed with the directory; one that left nothing fails nothing.
            let _ = remove_dir_all(&*self.0);
        }
    }
}

impl Env for TempAt {
    fn args_os(&self) -> Vec<OsString> {
        self.1.note("env.args_os");
        StdEnv.args_os()
    }
    fn var_os(&self, key: &str) -> Option<OsString> {
        self.1.note("env.var_os");
        self.variable(key)
    }
    fn var(&self, key: &str) -> Option<String> {
        self.1.note("env.var");
        self.variable(key)?.into_string().ok()
    }
    fn vars(&self) -> Vec<(OsString, OsString)> {
        self.1.note("env.vars");
        StdEnv.vars()
    }
    fn temp_dir(&self) -> PathBuf {
        self.1.note("env.temp_dir");
        (*self.0).clone()
    }
    fn current_dir(&self) -> io::Result<PathBuf> {
        self.1.note("env.current_dir");
        StdEnv.current_dir()
    }
}

// It reads the process's environment and waits for nothing, so any threads schedule it.
impl<T: Threads> Scheduled<T> for TempAt {}

/// The world a case is audited on: the reference parts over `kernel`, its files under `temp`,
/// its threads noting their calls in `kernel`'s notes.
pub(crate) fn world(kernel: Unserving, temp: TempAt) -> impl World {
    let threads = NotedThreads(LibcThreads::with_kernel(SystemClock, kernel.clone()), kernel.0.threads.clone());
    let env = TempAt(Arc::clone(&temp.0), kernel.0.env.clone());
    parts! { kernel: kernel, env: env, threads: threads }
}

/// Runs `run` once with every call served, which must pass, and once more for each entry it
/// made, with that entry alone unserved: each of those answers the unserved breach, but for the
/// entries in `unread`, whose answers the case does not read, so that it passes without them.
pub(crate) fn audit<W: World>(case: &str, unread: &[&str], world: fn(Unserving, TempAt) -> W, run: impl Fn(&W) -> Result<(), Breach>) {
    if lacks_node(case) {
        return;
    }
    let temp = TempAt::new(case);
    let whole = Unserving::default();
    if let Err(breach) = run(&world(whole.clone(), temp.clone())) {
        panic!("with every call served: {breach}");
    }
    let (mut passed, mut misread) = (Vec::new(), Vec::new());
    for entry in whole.made() {
        match run(&world(Unserving::of(entry), temp.clone())) {
            Err(breach) if breach.is_unserved() => {}
            Ok(()) => passed.push(entry),
            Err(breach) => misread.push(format!("without `{entry}`: {breach}")),
        }
    }
    assert!(misread.is_empty(), "an unserved call was read as another breach:\n{}", misread.join("\n"));
    assert_eq!(passed, unread, "the entries the case passes without");
    let needed: Vec<_> = whole.made().into_iter().filter(|entry| !passed.contains(entry)).collect();
    let listed = ListedCase::<Host>::named(case).expect("a listed case");
    assert_eq!(listed.requires(), needed, "the calls the list says `{case}` requires, against the ones it fails without");
    // What the case made on this run, with the calls it makes only when its threads meet in one
    // order, which the list holds and this run may not have made.
    let mut made = whole.exercised();
    made.extend(
        ON_SOME_RUNS
            .iter()
            .filter(|(racing, entry, _)| *racing == case && listed.exercises().contains(entry))
            .map(|(_, entry, _)| *entry),
    );
    made.sort_unstable();
    made.dedup();
    assert_eq!(listed.exercises(), made, "EXERCISED {case}: the calls the list says `{case}` exercises, against the ones it made");
}

/// Runs the listed case `name` on `w` with what `given` holds, as the list runs it.
pub(crate) fn listed<W: World>(name: &str, given: &Served<'_>, w: &W) -> Result<(), Breach> {
    let case = ListedCase::<W>::named(name).expect("a listed case");
    match given.outcome(w, &case) {
        Outcome::Passed | Outcome::ServedAfterAll => Ok(()),
        Outcome::Unserved(breach) | Outcome::Breached(breach) | Outcome::LeftOut(breach) => Err(breach),
        other => panic!("`{name}` was not run: {other}"),
    }
}

/// The calls a case makes on some runs only, each with the reason: the list says the case
/// exercises the call, and a run that did not make it is no stale list.
const ON_SOME_RUNS: &[(&str, &str, &str)] = &[
    ("xdp_booked_parts", "clock.sleep_by", "the case sleeps only when a frame or a completion is not there at its first look"),
    (
        "xdp_queue_bound",
        "clock.sleep_by",
        "the case sleeps only when the kernel's binding outlives the socket's close, as it may",
    ),
    (
        "threads_cached_install",
        "threads.park_by",
        "the waiter parks only when it looks before the installing thread has unparked it",
    ),
    ("futex_bitset", "threads.park_by", "the waker parks only when its first wake finds the waiter not yet asleep"),
];

/// The C library, which every process's link map holds.
const LIBC: &core::ffi::CStr = c"libc.so.6";

/// The entries each case passes without. Three kinds: the removal of the case's own files or
/// ring registrations, whose failure is no breach; the join of a helper thread whose value the case does not read; and
/// `loader.open_set`, whose refusal by a kernel is the answer the case asks for.
fn unread(case: &str) -> &'static [&'static str] {
    match case {
        "fs_round_trip" | "positional_shared" | "rename_noreplace" | "wall_time_is_wall" => &["fs.read_dir", "fs.remove_dir", "fs.remove_file"],
        "fs_rename" => &["fs.remove_dir", "fs.remove_file"],
        "fs_missing_is_not_found" => &["fs.remove_dir"],
        "accept_shape" | "peer_credentials" | "peer_credentials_after_exit" | "net_deadline_is_none" | "net_nothing_yet_is_none" | "setfl_keeps_nonblocking" => &["fs.remove_file"],
        "unix_backlog_full" => &["fs.remove_file", "threads.join_by"],
        "threads_condvar" | "threads_condvar_retake_deadline" | "threads_lock_deadline" => &["threads.join_by"],
        "loader_set_missing_member" => &["loader.open_set"],
        "udmabuf_over_memfd" => &["fs.read_to_string"],
        "syncobj_timeline" => &["fs.read_dir"],
        "ring_fixed_buffers" => &["os.ring_unregister"],
        _ => &[],
    }
}

/// Calls `$then!` with the cases that take only the world, and then the ones that fork.
macro_rules! every_case {
    ($then:ident) => {
        $then! {
                [
        fs_round_trip,
        fs_missing_is_not_found,
        fs_rename,
        random_fills,
        loader_set_missing_member,
        push_hands_back,
        ring_foreign_claim,
        threads_cached_reentrant,
        clock_never_backwards,
        sleep_by_deadline,
        wall_time_is_wall,
        rename_noreplace,
        positional_shared,
        os_umask,
        udmabuf_over_memfd,
        udmabuf_list,
        descriptor_kinds,
        dma_buf_fences,
        syncobj_timeline,
        fds_with_bytes,
        stream_fds_reads,
        stream_fds_edges,
        stream_fds_nothing_yet,
        peer_identity,
        peer_credentials,
        os_page_size,
        netdev_queues_read,
        capabilities_read,
        devmem_refusals,
        process_identity,
        memory_pins_count_locks,
        eventfd_counter,
        setfl_nonblock,
        setfl_keeps_nonblocking,
        futex_deadline,
        futex_bitset,
        spin_deadline,
        poll_shape,
        poller_level_and_edge,
        os_nothing_yet_is_none,
        os_deadline_is_none,
        connect_refused,
        accept_shape,
        orderly_close,
        empty_recv_is_made,
        loopback_stream,
        unix_backlog_full,
        datagram_truncation,
        busy_poll_options,
        zero_copy_send,
        zcrx_refusals,
        spin_poll_by_polls_to_its_deadline,
        xdp_umem_issues_once,
        xdp_umem_over_takes_the_mapping,
        xdp_reads_need_xdp_socket,
        net_nothing_yet_is_none,
        net_deadline_is_none,
        threads_spawn_join,
        threads_spawn_long_name,
        threads_join_deadline,
        threads_join_tls_destructor,
        threads_join_panic,
        threads_unpark_before_park,
        threads_park_deadline,
        threads_lock_deadline,
        threads_condvar,
        threads_condvar_retake_deadline,
        threads_barrier,
        threads_barrier_width,
        threads_atomic_counts,
        child_status,
        processes_nothing_yet_is_none,
        wait_deadline,
        missing_program,
        command_path,
        pipe_round_trip,
        pipe_broken,
        readable_on_exit,
        process_group,
        ring_enter_deadline,
        ring_no_buffers,
        ring_registered_descriptor,
        ring_fixed_buffers,
        ring_single_issuer,
        vma_at_an_address,
        ring_futex,
        ring_closes,
        ring_readable,
        leak_reported,
        register_access,
        ring_polled,
        ring_sq_poll,
        ring_index_reuse,
        ring_cancel,
        threads_cached_look,
        threads_cached_install,
        threads_cached_panic,
        threads_cached_tls_destructor,
        subscribe_and_raise,
        recv_nothing_yet,
        signals_poller_first,
        every_subscription,
        no_cross_delivery,
        signals_coalesce,
        refused_signals,
        signal_child,
        subscribe_race,
                ]
                [threads_fork_guarded, child_after_fork, subscription_after_fork, ring_forked, threads_cached_fork, peer_credentials_after_exit]
            }
    };
}

/// A test per case: the case with each of its calls left unserved in turn.
macro_rules! each_call_unserved {
    ([$($case:ident),* $(,)?] [$($forked:ident),* $(,)?]) => {
        $(
            #[test]
            #[cfg_attr(miri, ignore = "real system calls")]
            fn $case() {
                if alone() {
                    audit(stringify!($case), unread(stringify!($case)), world, |w| conformance::$case(w));
                }
            }
        )*
        $(
            #[test]
            #[cfg_attr(miri, ignore = "fork")]
            fn $forked() {
                if alone() {
                    audit(stringify!($forked), unread(stringify!($forked)), world, |w| conformance::$forked(w, &RealFork));
                }
            }
        )*
    };
}

every_case!(each_call_unserved);

/// The check that keeps an error of its own when called by name, run as the list runs it.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn fds_truncation() {
    audit("fds_truncation", unread("fds_truncation"), world, |w| listed("fds_truncation", &Served::everything(), w));
}

/// The loader's coherence on a library the world's loader holds, run as the list runs it.
#[test]
#[cfg_attr(miri, ignore = "dlopen and dladdr are foreign calls Miri cannot make")]
fn loader_coherence() {
    audit("loader_coherence", unread("loader_coherence"), world, |w| {
        let probe = LoaderProbe {
            library: w.loader().in_process(LIBC).expect("the C library is in every process's link map"),
            defined: c"getpid",
            version: cfg!(target_arch = "x86_64").then_some(c"GLIBC_2.2.5"),
            soname: Some(LIBC),
        };
        let given = Served {
            loader_probe: Some(probe),
            ..Served::everything()
        };
        listed("loader_coherence", &given, w)
    });
}

/// The coherence of a set the world's loader opened, run as the list runs it.
#[test]
#[cfg_attr(miri, ignore = "dlopen is a foreign call Miri cannot make")]
fn loader_set_coherence() {
    let (x, y) = (library_sets::toy("audited", "x"), library_sets::toy("audited", "y"));
    let members = [&*x, &*y];
    // Opening the set is the caller's call, not the case's: the reference loaders of one
    // process share their tokens, so the set is opened once, on `Host`.
    let library = library_sets::set_of(Host.loader(), &members).expect("the set");
    audit("loader_set_coherence", unread("loader_set_coherence"), world, |w| {
        let given = Served {
            loader_set: Some(LoaderSet { library, members: &members }),
            ..Served::everything()
        };
        listed("loader_set_coherence", &given, w)
    });
}

/// Runs every listed case on the reference parts with one part a stand-in, declared as serving
/// every part but that one: each case that needs the part answers the unserved breach, every
/// other passes, and at least `least` need it.
fn serves_all_but<W: World>(w: &W, part: Part, least: usize) {
    let parts: Vec<_> = Part::ALL.into_iter().filter(|served| *served != part).collect();
    let served = Served {
        own_process: true,
        forker: Some(&RealFork),
        ..Served::parts(&parts)
    };
    let report = served.check(w);
    assert!(report.is_clean(), "{report}");
    assert!(report.unserved().count() >= least, "{report}, where at least {least} cases need `{part}`");
    let probing: Vec<_> = conformance::probe_cases::<W>().chain(conformance::link_cases::<W>()).map(|case| case.name()).collect();
    assert_eq!(report.not_run().collect::<Vec<_>>(), probing, "{report}: only the cases that take a probe are not run");
}

/// A test per stand-in: every case on the reference parts with that one part replaced.
macro_rules! without {
    ($($test:ident: $part:ident = $stand_in:expr, $which:expr, $least:literal;)*) => {$(
        #[test]
        #[cfg_attr(miri, ignore = "real system calls")]
        fn $test() {
            if alone() {
                let temp = TempAt::new(stringify!($test));
                serves_all_but(&parts! { $part: $stand_in, env: temp }, $which, $least);
            }
        }
    )*};
}

without! {
    a_world_without_files: fs = NoFs, Part::FS, 5;
    a_world_without_a_network: net = NoNet, Part::NET, 9;
    a_world_without_processes: processes = NoProcesses, Part::PROCESSES, 9;
    a_world_without_signals: signals = NoSignals, Part::SIGNALS, 9;
    a_world_without_randomness: random = NoRandom, Part::RANDOM, 5;
}

/// The five cases whose first call to a part is the call they check, on the outside bench, which
/// serves no processes, no signals, no `Fs::rename_at` and no `Os::process_exists`: each names
/// the call the bench leaves unserved.
#[test]
fn the_bench_is_unserved_where_a_case_checks_its_first_call() {
    let bench = Bench::new();
    let answers = [
        (conformance::rename_noreplace(&bench), "fs.rename_at"),
        (conformance::process_identity(&bench), "os.process_exists"),
        (conformance::command_path(&bench), "processes.spawn"),
        (conformance::missing_program(&bench), "processes.spawn"),
        (conformance::refused_signals(&bench), "signals.subscribe"),
    ];
    for (answer, call) in answers {
        let breach = answer.expect_err("the bench does not serve the call");
        assert!(breach.is_unserved(), "{breach}");
        assert_eq!(breach.call(), Some(call), "{breach}");
    }
}

/// A set-up call that fails any other way, a wrong answer and a child's end are not "unserved".
#[test]
fn only_an_unsupported_set_up_is_unserved() {
    let failed = Breach::Setup {
        case: "fs_round_trip",
        call: "fs.write",
        source: io::ErrorKind::StorageFull.into(),
    };
    let wrong = Breach::Answer {
        case: "fs_round_trip",
        call: "fs.read",
        what: "answered Err(Unsupported)".to_owned(),
    };
    let child = Breach::Child {
        case: "ring_forked",
        end: conformance::ChildEnd::Breached,
    };
    assert!(!failed.is_unserved() && !wrong.is_unserved() && !child.is_unserved());
}
