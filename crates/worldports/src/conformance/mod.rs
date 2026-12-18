//! Checks any world's answers against the contract's rules: one function per case, which a test
//! double or a simulator runs on its own world, as the reference implementation's tests do.
//!
//! Each case takes the world and answers `Ok(())`, or the first rule it saw broken as a
//! [`Breach`] naming the case, the call and what it answered. A case uses only the contract, so it
//! runs on any world; one whose world does not serve a call it needs answers
//! [`Breach::Setup`], with the call's own refusal (`Unsupported` from a stand-in or from the
//! contract's default), and [`Breach::is_unserved`] says so.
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
//! The suite lists its own cases: [`cases`], [`fork_cases`] and [`probe_cases`] give each as a
//! [`ListedCase`], with the calls it requires and exercises, the parts it needs and whether it
//! waits on the clock. A world declares what
//! it serves as a [`Served`], whose `check` runs the whole list and compares each case's answer
//! with the declaration, so a caller names no case and a later release's cases are run without
//! a change.
//!
//! ```no_run
//! use worldports::{Part, World, conformance::Served};
//!
//! /// Checks a world that serves a clock, files and randomness, and nothing else.
//! fn check<W: World>(w: &W) {
//!     let report = Served::parts(&[Part::CLOCK, Part::FS, Part::RANDOM]).check(w);
//!     assert!(report.is_clean(), "{report}");
//! }
//! ```
//!
//! The simulator-only cases (those named `sim_` and `threads_sim_`, such as [`sim_replay`],
//! [`sim_trap`] and [`threads_sim_deadlock`]) run through a [`Simulator`]: a [`Program`] run
//! under a seed with an input, its replay, and how it ended ([`RunEnd`]).
//!
//! Three checks keep their own errors when called by name: [`loader_coherence`] and
//! [`loader_set_coherence`] for a `Loader`, and [`fds_truncation`] for a `Net`'s cut `recv_fds`.
//! The list runs them too, and reports each as a [`Breach`].

mod booking;
mod breach;
mod caps;
mod case;
mod cells;
mod child;
mod clock;
mod crossing;
mod devmem;
mod dma_buf;
mod exercised;
mod fork_list;
mod fs;
mod handles;
mod leaks;
mod library;
mod link_list;
mod list;
mod listed;
mod loader;
mod net;
mod net_opts;
mod net_waits;
mod netdev;
mod os;
mod os_waits;
mod processes;
mod random;
mod register;
mod ring;
mod ring_fixed;
mod ring_issuer;
mod ring_polls;
mod ring_waits;
mod seam;
mod served;
mod signals;
mod sim;
mod sim_trap;
mod sim_waits;
mod spin_poll;
mod stream_fds;
mod sync;
mod threads;
mod told;
mod vma;
mod xdp;
mod xdp_booked;
mod xdp_over;
mod zcrx;

pub use self::{
    booking::{Booking, BookingLedger},
    breach::Breach,
    caps::capabilities_read,
    cells::{
        threads_cached_fork, threads_cached_install, threads_cached_look, threads_cached_panic, threads_cached_per_world, threads_cached_reentrant, threads_cached_stored_key,
        threads_cached_tls_destructor, threads_sim_cached_wait,
    },
    child::{ChildEnd, Forker},
    clock::{clock_never_backwards, sleep_by_deadline, wall_time_is_wall},
    crossing::{descriptor_crossing, descriptor_duplicated_high, descriptor_given_up},
    devmem::devmem_refusals,
    dma_buf::{descriptor_kinds, udmabuf_list, udmabuf_over_memfd},
    fork_list::fork_cases,
    fs::{fs_missing_is_not_found, fs_rename, fs_round_trip, positional_shared, rename_noreplace},
    handles::{fds_with_bytes, identity_after_fork, peer_credentials, peer_credentials_after_exit, peer_identity},
    leaks::leak_reported,
    library::{
        Answer, ObservedRun, Reply, Step, library_always, library_call_pairs, library_calls, library_codes, library_errno, library_facts, library_nests, library_refusal, library_untold,
        library_verdicts,
    },
    link_list::link_cases,
    list::{cases, probe_cases},
    listed::ListedCase,
    loader::{Incoherence, LoaderProbe, LoaderSet, loader_coherence, loader_set_coherence, loader_set_missing_member},
    net::{CutIncoherence, accept_shape, connect_refused, datagram_truncation, empty_recv_is_made, fds_truncation, loopback_stream, orderly_close, unix_backlog_full},
    net_opts::{busy_poll_options, zero_copy_send},
    net_waits::{net_deadline_is_none, net_nothing_yet_is_none},
    netdev::{netdev_queues_read, xdp_queue_bound},
    os::{eventfd_counter, memory_pins_count_locks, os_page_size, os_umask, process_identity, setfl_nonblock, wipe_on_fork},
    os_waits::{futex_bitset, futex_deadline, os_deadline_is_none, os_nothing_yet_is_none, poll_shape, poller_level_and_edge, setfl_keeps_nonblocking, spin_deadline},
    processes::{child_after_fork, child_status, command_path, missing_program, pipe_broken, pipe_round_trip, process_group, processes_nothing_yet_is_none, readable_on_exit, wait_deadline},
    random::random_fills,
    register::register_access,
    ring::{push_hands_back, ring_cancel, ring_enter_deadline, ring_foreign_claim, ring_forked, ring_index_reuse, ring_no_buffers, ring_registered_descriptor},
    ring_fixed::ring_fixed_buffers,
    ring_issuer::ring_single_issuer,
    ring_polls::{ring_polled, ring_sq_poll},
    ring_waits::{ring_closes, ring_futex, ring_readable},
    seam::{ParseScheduleError, Program, RunEnd, Schedule, Simulator, StoppedThread, panic_text},
    served::{NotRun, Outcome, Report, Served},
    signals::{
        every_subscription, no_cross_delivery, recv_nothing_yet, refused_signals, signal_child, signals_coalesce, signals_poller_first, subscribe_and_raise, subscribe_race, subscription_after_fork,
    },
    sim::{sim_bounded_report, sim_replay, threads_sim_deadlock},
    sim_trap::{sim_inputs_replay, sim_trap, sim_trap_answers, sim_trap_fault},
    sim_waits::{
        threads_sim_blocked_outside, threads_sim_cycle_backoff, threads_sim_event, threads_sim_fork_refused, threads_sim_handshake, threads_sim_livelock, threads_sim_lost_wake_timeout,
        threads_sim_second_look, threads_sim_spin_fair, threads_sim_tas_spinner,
    },
    spin_poll::spin_poll_by_polls_to_its_deadline,
    stream_fds::{stream_fds_edges, stream_fds_nothing_yet, stream_fds_reads},
    sync::{dma_buf_fences, syncobj_timeline},
    threads::{
        threads_atomic_counts, threads_barrier, threads_barrier_width, threads_condvar, threads_condvar_retake_deadline, threads_fork_guarded, threads_join_deadline, threads_join_panic,
        threads_join_tls_destructor, threads_lock_deadline, threads_park_deadline, threads_spawn_join, threads_spawn_long_name, threads_unpark_before_park,
    },
    told::told_once,
    vma::vma_at_an_address,
    xdp::{XdpLink, xdp_drop_counted, xdp_fill_ring_full, xdp_link_down, xdp_reads_need_xdp_socket, xdp_round_trip, xdp_shared_umem, xdp_umem_issues_once},
    xdp_booked::xdp_booked_parts,
    xdp_over::xdp_umem_over_takes_the_mapping,
    zcrx::zcrx_refusals,
};
