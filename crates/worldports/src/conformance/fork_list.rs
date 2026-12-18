//! The list of the cases that fork.

use super::{ListedCase, listed::Lent};
use crate::World;

/// Returns every case that forks: each runs a check in a forked copy of the process, through
/// the caller's [`Forker`](super::Forker), with [`ListedCase::run_forked`].
pub fn fork_cases<W: World>() -> impl Iterator<Item = ListedCase<W>> {
    [
        ListedCase::forking("threads_fork_guarded", |w, forker| super::threads_fork_guarded(w, &Lent(forker)), &["threads.join_by", "threads.spawn"]),
        ListedCase::forking("threads_cached_fork", |w, forker| super::threads_cached_fork(w, &Lent(forker)), &["threads.join_by", "threads.spawn"]).waiting(),
        ListedCase::forking(
            "child_after_fork",
            |w, forker| super::child_after_fork(w, &Lent(forker)),
            &["processes.spawn", "processes.wait_by", "signals.pidfd_send_signal"],
        )
        .waiting(),
        ListedCase::forking("subscription_after_fork", |w, forker| super::subscription_after_fork(w, &Lent(forker)), &["signals.subscribe"]),
        ListedCase::forking("ring_forked", |w, forker| super::ring_forked(w, &Lent(forker)), &["os.ring_setup"]),
        ListedCase::forking(
            "identity_after_fork",
            |w, forker| super::identity_after_fork(w, &Lent(forker)),
            &["net.unix_seqpacket_pair", "os.peer_pidfd", "os.process_identity", "os.self_identity"],
        ),
        ListedCase::forking(
            "peer_credentials_after_exit",
            |w, forker| super::peer_credentials_after_exit(w, &Lent(forker)),
            &[
                "net.peer_credentials",
                "net.recv",
                "net.send",
                "net.unix_stream_accept_by",
                "net.unix_stream_connect",
                "net.unix_stream_listen",
                "random.next_u64",
            ],
        ),
        ListedCase::forking("wipe_on_fork", |w, forker| super::wipe_on_fork(w, &Lent(forker)), &["os.madvise", "os.mmap_anon"]),
    ]
    .into_iter()
}
