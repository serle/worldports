//! The contract's conformance cases, each run on `Host` and on `parts! {}`, and the files' and
//! randomness's on the outside bench too; the cases that fork run through a real fork.
//!
//! Doors: `clock.now`, `clock.sleep_by`, `os.clock_gettime`, `fs.write`, `fs.read`,
//! `fs.read_to_string`, `fs.metadata`, `fs.read_dir`, `fs.rename`, `fs.rename_at`, `fs.write_at`,
//! `fs.read_at`, `random.fill`, `random.next_u64`, `random.stream`, `os.umask`, `os.page_size`,
//! `os.process_exists`, `os.getpgid`, `os.getpgrp`, `os.gettid`, `os.prctl_set_name`,
//! `os.eventfd`, `os.eventfd_read`, `os.eventfd_write`, `os.eventfd_read_by`,
//! `os.eventfd_write_by`, `os.fcntl_setfl`, `os.fcntl_getfl`, `os.futex_wait_by`, `os.futex_wake`,
//! `os.spin_wait_by`, `os.spin_wait64_by`, `os.spin_until_by`, `os.poll`, `os.poll_by`,
//! `os.poller_create`, `os.poller_add`, `os.poller_wait`, `os.poller_wait_by`, every plain and
//! `_by` byte call of `net`, `net.tcp_connect_start`, `net.take_error`, the accepts,
//! `net.shutdown`, `processes.spawn`, `processes.wait`, `processes.wait_by`, `processes.read`,
//! `processes.read_by`, `processes.write`, `processes.write_by`, `processes.pid`,
//! `signals.subscribe`, `signals.raise`, `signals.recv`, `signals.recv_by`,
//! `signals.pidfd_send_signal`, `signals.killpg`, the threads part's calls, and `os.ring_setup`,
//! `os.ring_push`, `os.ring_push_or_submit`, `os.ring_submit`, `os.ring_enter_by`, `os.ring_next`,
//! `os.ring_register`, `os.ring_unregister`, `os.ring_take_slot`, `os.ring_give_back`,
//! `os.ring_stats`, `os.ring_recv_group`.

use std::{
    io::{self, Write as _},
    panic::{AssertUnwindSafe, catch_unwind},
};

use outside::Bench;
use worldports::{
    Cells,
    conformance::{self, Breach, ChildEnd, Forker},
    shares_process_values,
};
use worldports_host::{Host, Parts, TokioClock, parts};

use crate::alone;

/// Forks this process for a case's check: the child runs it and exits 0 when it passes, 1 when it
/// answers a breach (printed to the child's standard error) and 2 when it panics.
pub(crate) struct RealFork;

impl Forker for RealFork {
    fn run_in_child(&self, check: &mut dyn FnMut() -> Result<(), Breach>) -> ChildEnd {
        // SAFETY: the child runs `check` and leaves by `_exit`, running none of the parent's
        // destructors; glibc's `malloc` has its own fork handlers.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return ChildEnd::Other;
        }
        if pid == 0 {
            let code = match catch_unwind(AssertUnwindSafe(&mut *check)) {
                Ok(Ok(())) => 0,
                Ok(Err(breach)) => {
                    let _ = writeln!(io::stderr(), "in the forked child: {breach}");
                    1
                }
                Err(_) => 2,
            };
            // SAFETY: ends the child at once.
            unsafe { libc::_exit(code) };
        }
        let mut status = 0;
        // SAFETY: `status` is a writable `int`; `pid` is this process's child.
        if unsafe { libc::waitpid(pid, &raw mut status, 0) } != pid || !libc::WIFEXITED(status) {
            return ChildEnd::Other;
        }
        match libc::WEXITSTATUS(status) {
            0 => ChildEnd::Passed,
            1 => ChildEnd::Breached,
            2 => ChildEnd::Panicked,
            _ => ChildEnd::Other,
        }
    }
}

/// Fails the test, naming the world, unless the case passed.
#[track_caller]
fn passes(answer: Result<(), Breach>, world: &str) {
    if let Err(breach) = answer {
        panic!("{world}: {breach}");
    }
}

/// A test per case, running it on `Host` and `parts! {}`.
macro_rules! on_both {
    ($($case:ident),* $(,)?) => {
        $(
        #[test]
        #[cfg_attr(miri, ignore = "real system calls")]
        fn $case() {
            passes(conformance::$case(&Host), "Host");
            passes(conformance::$case(&parts! {}), "parts! {}");
        }
    )*
        /// The cases run on `Host` and `parts! {}`.
        pub(crate) const ON_BOTH: &[&str] = &[$(stringify!($case)),*];
    };
}

/// A test per case that changes the process's signal dispositions or forks, so runs only in a
/// process of its own (`alone`), on `Host` and `parts! {}`.
macro_rules! on_both_alone {
    ($($case:ident),* $(,)?) => {
        $(
        #[test]
        #[cfg_attr(miri, ignore = "real system calls")]
        fn $case() {
            if !alone() {
                return;
            }
            passes(conformance::$case(&Host), "Host");
            passes(conformance::$case(&parts! {}), "parts! {}");
        }
    )*
        /// The cases run in a process of their own.
        pub(crate) const ALONE: &[&str] = &[$(stringify!($case)),*];
    };
}

/// A test per case that forks, run through [`RealFork`] in a process of its own.
macro_rules! forked {
    ($($case:ident),* $(,)?) => {
        $(
        #[test]
        #[cfg_attr(miri, ignore = "fork")]
        fn $case() {
            if !alone() {
                return;
            }
            passes(conformance::$case(&Host, &RealFork), "Host");
            passes(conformance::$case(&parts! {}, &RealFork), "parts! {}");
        }
    )*
        /// The cases that fork.
        pub(crate) const FORKED: &[&str] = &[$(stringify!($case)),*];
    };
}

/// A test per case that the outside bench serves too, run on all three worlds.
macro_rules! on_every_world {
    ($($case:ident),* $(,)?) => {
        $(
        #[test]
        #[cfg_attr(miri, ignore = "real system calls")]
        fn $case() {
            passes(conformance::$case(&Host), "Host");
            passes(conformance::$case(&parts! {}), "parts! {}");
            passes(conformance::$case(&Bench::new()), "outside Bench");
        }
    )*
        /// The cases run on all three worlds.
        pub(crate) const ON_EVERY_WORLD: &[&str] = &[$(stringify!($case)),*];
    };
}

on_every_world!(
    fs_round_trip,
    fs_missing_is_not_found,
    fs_rename,
    random_fills,
    loader_set_missing_member,
    push_hands_back,
    ring_foreign_claim,
    leak_reported,
    register_access,
    ring_futex,
    ring_closes,
    ring_polled,
    ring_sq_poll,
    threads_cached_reentrant
);

on_both!(
    clock_never_backwards,
    sleep_by_deadline,
    wall_time_is_wall,
    rename_noreplace,
    positional_shared,
    os_umask,
    vma_at_an_address,
    ring_readable,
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
    ring_index_reuse,
    ring_cancel,
    threads_cached_look,
    threads_cached_install,
    threads_cached_panic,
    threads_cached_tls_destructor,
);

on_both_alone!(
    subscribe_and_raise,
    recv_nothing_yet,
    signals_poller_first,
    every_subscription,
    no_cross_delivery,
    signals_coalesce,
    refused_signals,
    signal_child,
    subscribe_race,
);

forked!(
    threads_fork_guarded,
    child_after_fork,
    subscription_after_fork,
    ring_forked,
    threads_cached_fork,
    wipe_on_fork,
    identity_after_fork,
    peer_credentials_after_exit
);

/// Two composed worlds keep their own values; `Host` and a composed world given the process's
/// cells share one, and `shares_process_values` says which worlds share.
///
/// Doors: `World::cached_by`, `World::install`.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn threads_cached_per_world() {
    passes(conformance::threads_cached_per_world(&parts! {}, &parts! {}), "two parts! {}");
    passes(
        conformance::threads_cached_per_world(&Host, &parts! { cells: Cells::PROCESS }),
        "Host and parts! { cells: Cells::PROCESS }",
    );
    passes(conformance::threads_cached_per_world(&Host, &parts! {}), "Host and parts! {}");
    passes(conformance::threads_cached_per_world(&parts! {}, &Bench::new()), "parts! {} and the outside Bench");
    assert!(shares_process_values(&Host) && shares_process_values(&Parts::host()));
    assert!(!shares_process_values(&parts! {}) && !shares_process_values(&Bench::new()));
}

/// The per-world singleton keyed by `MutexOf<W, _>`: `Host` and `Host<TokioClock>` share one.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn threads_cached_stored_key() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().expect("a runtime");
    let _inside = runtime.enter();
    passes(conformance::threads_cached_stored_key(&Host, &Host::<TokioClock>::default()), "Host and Host<TokioClock>");
}

/// A forker that runs nothing and answers the end it was given: what a child that failed looks
/// like to the case.
struct Ends(ChildEnd);

impl Forker for Ends {
    fn run_in_child(&self, _check: &mut dyn FnMut() -> Result<(), Breach>) -> ChildEnd {
        self.0
    }
}

/// A fork case fails when its child does, however the child ended.
#[test]
#[cfg_attr(miri, ignore = "real threads")]
fn a_fork_case_fails_when_its_child_fails() {
    for end in [ChildEnd::Breached, ChildEnd::Panicked, ChildEnd::Other] {
        let answer = conformance::threads_fork_guarded(&Host, &Ends(end));
        assert!(matches!(answer, Err(Breach::Child { end: e, .. }) if e == end), "{end:?}: {answer:?}");
        let answer = conformance::threads_cached_fork(&parts! {}, &Ends(end));
        assert!(matches!(answer, Err(Breach::Child { end: e, .. }) if e == end), "{end:?}: {answer:?}");
    }
}

/// The real forker reports a child's breach, a panic and a pass as each.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn the_real_forker_tells_each_end_apart() {
    if !alone() {
        return;
    }
    let breach = || Breach::Answer {
        case: "forker",
        call: "none",
        what: "a planted breach".to_owned(),
    };
    assert_eq!(RealFork.run_in_child(&mut || Ok(())), ChildEnd::Passed);
    assert_eq!(RealFork.run_in_child(&mut || Err(breach())), ChildEnd::Breached);
    assert_eq!(RealFork.run_in_child(&mut || panic!("in the child")), ChildEnd::Panicked);
}

/// A world whose part is a stand-in answers the stand-in's refusal as a setup breach of the case.
#[test]
fn a_world_without_a_network_is_refused_at_setup() {
    let answer = conformance::net_nothing_yet_is_none(&Bench::new());
    assert!(matches!(&answer, Err(Breach::Setup { source, .. }) if source.kind() == io::ErrorKind::Unsupported), "{answer:?}");
    assert_eq!(answer.as_ref().err().map(Breach::case), Some("nothing_yet_is_none"));
}

/// The outside bench's simulated ring answers a wait "nothing yet" before its deadline, as its
/// clock moves only by hand: the case sees the breach.
#[test]
fn the_benchs_early_ring_wait_is_a_breach() {
    let answer = conformance::ring_enter_deadline(&Bench::new());
    assert!(matches!(&answer, Err(Breach::Answer { call: "os.ring_enter_by", .. })), "{answer:?}");
}

/// A world whose descriptors are no real ones lends none, gives none away, and hands back the
/// resource it refused: the crossing case passes on the refusals alone.
#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn a_simulated_world_refuses_every_crossing() {
    passes(conformance::descriptor_crossing(&Bench::new()), "the outside Bench");
    passes(conformance::descriptor_crossing(&parts! {}), "parts! {}");
}

/// A world whose descriptors are no real ones cannot give one up as a number: the case is
/// unserved there, and passes on a world of real parts.
#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn a_simulated_world_gives_up_no_number() {
    let answer = conformance::descriptor_given_up(&Bench::new());
    assert!(answer.as_ref().is_err_and(Breach::is_unserved), "{answer:?}");
    passes(conformance::descriptor_given_up(&parts! {}), "parts! {}");
    let answer = conformance::descriptor_duplicated_high(&Bench::new());
    assert!(answer.as_ref().is_err_and(Breach::is_unserved), "{answer:?}");
    passes(conformance::descriptor_duplicated_high(&parts! {}), "parts! {}");
}
