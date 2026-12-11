//! Checks any world's answers against the contract's rules: one function per case, which a test
//! double or a simulator runs on its own world, as the reference implementation's tests do.
//!
//! Each case takes the world and answers `Ok(())`, or the first rule it saw broken as a
//! [`Breach`] naming the case, the call and what it answered. A case uses only the contract, so it
//! runs on any world; one whose world does not serve a part it needs answers
//! [`Breach::Setup`], with the part's own refusal (`Unsupported` from a stand-in).
//!
//! - Every `_by` call is checked against a deadline on the world's own clock: "nothing yet" no
//!   sooner than the deadline, and soon after it.
//! - The byte calls' non-blocking rule, a pipe's included, is checked on a descriptor made
//!   blocking first: a plain call answers at once whatever the descriptor's own flags say. The
//!   calls with no per-call flag (an accept, an eventfd's write) are checked on the world's own
//!   listeners and eventfds, which `fcntl_setfl` refuses to make blocking.
//! - The cases that fork take a [`Forker`], the caller's way to run a check in a forked copy of
//!   the process, and fail when the child's check fails or the child ends any other way.
//!
//! ```no_run
//! use worldports::{World, conformance};
//!
//! /// Checks a world's threads part against every case that applies to any world.
//! fn check_threads<W: World>(w: &W) -> Result<(), conformance::Breach> {
//!     conformance::threads_spawn_join(w)?;
//!     conformance::threads_park_deadline(w)?;
//!     conformance::threads_lock_deadline(w)
//! }
//! ```
//!
//! The simulator-only cases ([`threads_sim_cached_wait`], [`threads_sim_deadlock`],
//! [`sim_replay`], [`sim_bounded_report`], [`sim_trap_answers`], [`sim_trap`],
//! [`sim_inputs_replay`] and [`sim_trap_fault`]) run through a [`Simulator`]: a [`Program`] run
//! under a seed with an input, its replay, and how it ended ([`RunEnd`]).
//!
//! Two checks keep their own errors: [`loader_coherence`] for a `Loader`, and
//! [`fds_truncation`] for a `Net`'s cut `recv_fds`.

mod breach;
mod case;
mod cells;
mod child;
mod clock;
mod fs;
mod loader;
mod net;
mod net_waits;
mod os;
mod os_waits;
mod processes;
mod random;
mod ring;
mod seam;
mod signals;
mod sim;
mod sim_trap;
mod threads;

pub use self::{
    breach::Breach,
    cells::{
        threads_cached_fork, threads_cached_install, threads_cached_look, threads_cached_panic, threads_cached_per_world, threads_cached_reentrant, threads_cached_stored_key,
        threads_cached_tls_destructor, threads_sim_cached_wait,
    },
    child::{ChildEnd, Forker},
    clock::{clock_never_backwards, sleep_by_deadline, wall_time_is_wall},
    fs::{fs_missing_is_not_found, fs_rename, fs_round_trip, positional_shared, rename_noreplace},
    loader::{Incoherence, LoaderProbe, loader_coherence},
    net::{CutIncoherence, accept_shape, connect_refused, datagram_truncation, empty_recv_is_made, fds_truncation, loopback_stream, orderly_close, unix_backlog_full},
    net_waits::{net_deadline_is_none, net_nothing_yet_is_none},
    os::{eventfd_counter, os_page_size, os_umask, process_identity, setfl_nonblock},
    os_waits::{futex_deadline, os_deadline_is_none, os_nothing_yet_is_none, poll_shape, poller_level_and_edge, setfl_keeps_nonblocking, spin_deadline},
    processes::{child_after_fork, child_status, command_path, missing_program, pipe_broken, pipe_round_trip, process_group, processes_nothing_yet_is_none, readable_on_exit, wait_deadline},
    random::random_fills,
    ring::{push_hands_back, ring_cancel, ring_enter_deadline, ring_foreign_claim, ring_forked, ring_index_reuse, ring_no_buffers, ring_registered_descriptor},
    seam::{ParseScheduleError, Program, RunEnd, Schedule, Simulator, StoppedThread, panic_text},
    signals::{
        every_subscription, no_cross_delivery, recv_nothing_yet, refused_signals, signal_child, signals_coalesce, signals_poller_first, subscribe_and_raise, subscribe_race, subscription_after_fork,
    },
    sim::{sim_bounded_report, sim_replay, threads_sim_deadlock},
    sim_trap::{sim_inputs_replay, sim_trap, sim_trap_answers, sim_trap_fault},
    threads::{
        threads_atomic_counts, threads_barrier, threads_barrier_width, threads_condvar, threads_condvar_retake_deadline, threads_fork_guarded, threads_join_deadline, threads_join_panic,
        threads_join_tls_destructor, threads_lock_deadline, threads_park_deadline, threads_spawn_join, threads_spawn_long_name, threads_unpark_before_park,
    },
};
