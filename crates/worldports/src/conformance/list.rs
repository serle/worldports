//! The list of the cases: each case that takes only the world, the world and a forker, or the
//! world and a probe, with the calls it requires and whether it waits on the world's clock.
//!
//! The calls a case requires are those that can fail and whose answers the case reads: with any
//! of them unserved, the case answers the unserved breach. The repository's tests check each
//! list by leaving each call of each case unserved in turn.

use super::{
    ListedCase,
    loader::{loader_coherence_listed, loader_set_coherence_listed},
    net::fds_truncation_listed,
};
use crate::World;

/// Returns every case that takes only the world, a part at a time.
///
/// A world that serves a subset of the contract does not pick its cases by hand: it runs all of
/// them, and each case says which parts it needs ([`ListedCase::needs`]), so a case outside the
/// subset is expected to answer [`Breach::is_unserved`](super::Breach::is_unserved) and a new
/// case in a later release is run without a change to the caller. [`Served`](super::Served)
/// does exactly that. The cases that fork are [`fork_cases`](super::fork_cases) and the ones that look at something
/// the caller makes are [`probe_cases`]; the simulator-only cases, the library-call cases and
/// the cases on two worlds are not listed.
///
/// ```no_run
/// use worldports::{World, conformance};
///
/// /// Runs every case on a world that serves the whole contract and whose clock moves.
/// fn passes_every_case<W: World>(w: &W) {
///     for case in conformance::cases::<W>() {
///         if let Err(breach) = case.run(w) {
///             panic!("{}: {breach}", case.name());
///         }
///     }
/// }
/// ```
pub fn cases<W: World>() -> impl Iterator<Item = ListedCase<W>> {
    [
        ListedCase::plain("clock_never_backwards", super::clock_never_backwards, &["threads.join_by", "threads.spawn"]),
        ListedCase::plain("sleep_by_deadline", super::sleep_by_deadline, &[]).waiting(),
        ListedCase::plain(
            "wall_time_is_wall",
            super::wall_time_is_wall,
            &["fs.create_dir_all", "fs.open", "fs.statx", "fs.write_at", "random.next_u64"],
        ),
        ListedCase::plain(
            "fs_missing_is_not_found",
            super::fs_missing_is_not_found,
            &["fs.create_dir_all", "fs.metadata", "fs.read", "fs.read_dir", "fs.remove_file", "fs.write", "random.next_u64"],
        ),
        ListedCase::plain(
            "fs_rename",
            super::fs_rename,
            &["fs.create_dir_all", "fs.metadata", "fs.read_dir", "fs.read_to_string", "fs.rename", "fs.write", "random.next_u64"],
        ),
        ListedCase::plain(
            "fs_round_trip",
            super::fs_round_trip,
            &["fs.create_dir_all", "fs.metadata", "fs.read", "fs.read_to_string", "fs.write", "random.next_u64"],
        ),
        ListedCase::plain(
            "positional_shared",
            super::positional_shared,
            &["fs.create_dir_all", "fs.open", "fs.read_at", "fs.write_at", "random.next_u64", "threads.join_by", "threads.spawn"],
        ),
        ListedCase::plain(
            "rename_noreplace",
            super::rename_noreplace,
            &["fs.create_dir_all", "fs.open_dir", "fs.read_to_string", "fs.rename_at", "fs.write", "random.next_u64"],
        ),
        ListedCase::plain("random_fills", super::random_fills, &["random.fill", "random.next_u64", "random.stream"]),
        ListedCase::plain("loader_set_missing_member", super::loader_set_missing_member, &[]),
        ListedCase::plain(
            "eventfd_counter",
            super::eventfd_counter,
            &["os.dup", "os.eventfd", "os.eventfd_read", "os.eventfd_write", "os.eventfd_write_by", "threads.join_by", "threads.spawn"],
        )
        .waiting(),
        ListedCase::plain("os_page_size", super::os_page_size, &[]),
        ListedCase::plain(
            "devmem_refusals",
            super::devmem_refusals,
            &[
                "net.devmem_bind_rx",
                "net.devmem_bind_tx",
                "net.devmem_dontneed",
                "net.if_nametoindex",
                "net.local_addr",
                "net.poll_by",
                "net.recv_devmem",
                "net.recv_fds",
                "net.send_by",
                "net.send_devmem",
                "net.send_fds",
                "net.setsockopt",
                "net.tcp_accept_by",
                "net.tcp_connect_by",
                "net.tcp_listen",
                "net.unix_seqpacket_pair",
                "os.memfd_create",
            ],
        ),
        ListedCase::plain("netdev_queues_read", super::netdev_queues_read, &["net.if_nametoindex", "net.netdev_queue_get", "net.netdev_queues"]),
        ListedCase::plain(
            "capabilities_read",
            super::capabilities_read,
            &[
                "net.devlink_eswitch_mode",
                "net.devlink_info",
                "net.devlink_ports",
                "net.ethtool_features",
                "net.ethtool_rings",
                "net.if_nametoindex",
                "net.xdp_features",
            ],
        ),
        ListedCase::plain("os_umask", super::os_umask, &["os.umask"]),
        ListedCase::plain(
            "descriptor_kinds",
            super::descriptor_kinds,
            &["fs.set_len", "os.add_seals", "os.descriptor_kind", "os.eventfd", "os.memfd_create", "os.udmabuf_create"],
        ),
        ListedCase::plain(
            "udmabuf_list",
            super::udmabuf_list,
            &["fs.set_len", "os.add_seals", "os.memfd_create", "os.udmabuf_create_list", "os.udmabuf_limits"],
        ),
        ListedCase::plain(
            "udmabuf_over_memfd",
            super::udmabuf_over_memfd,
            &["fs.set_len", "os.add_seals", "os.memfd_create", "os.mmap_file", "os.udmabuf_create"],
        ),
        ListedCase::plain(
            "fds_with_bytes",
            super::fds_with_bytes,
            &["net.recv_fds_by", "net.send_fds_by", "net.unix_seqpacket_pair", "os.memfd_create"],
        ),
        ListedCase::plain(
            "peer_identity",
            super::peer_identity,
            &["net.unix_seqpacket_pair", "os.peer_pidfd", "os.pidfd_open", "os.process_identity", "os.self_identity"],
        ),
        ListedCase::plain(
            "peer_credentials",
            super::peer_credentials,
            &[
                "net.local_addr",
                "net.peer_credentials",
                "net.tcp_connect_by",
                "net.tcp_listen",
                "net.unix_seqpacket_pair",
                "net.unix_stream_accept_by",
                "net.unix_stream_connect",
                "net.unix_stream_listen",
                "random.next_u64",
            ],
        ),
        ListedCase::plain(
            "dma_buf_fences",
            super::dma_buf_fences,
            &[
                "fs.set_len",
                "os.add_seals",
                "os.dma_buf_export_sync_file",
                "os.dma_buf_import_sync_file",
                "os.dma_buf_info",
                "os.dma_buf_sync_end",
                "os.dma_buf_sync_start",
                "os.dup",
                "os.memfd_create",
                "os.poll",
                "os.poll_by",
                "os.sync_file_info",
                "os.sync_file_merge",
                "os.udmabuf_create",
            ],
        ),
        ListedCase::plain(
            "syncobj_timeline",
            super::syncobj_timeline,
            &[
                "os.eventfd",
                "os.poll",
                "os.poll_by",
                "os.syncobj_create",
                "os.syncobj_eventfd",
                "os.syncobj_export",
                "os.syncobj_export_sync_file",
                "os.syncobj_import",
                "os.syncobj_import_sync_file",
                "os.syncobj_query",
                "os.syncobj_signal",
                "os.syncobj_transfer",
                "os.syncobj_wait",
                "os.syncobj_wait_by",
            ],
        )
        .waiting(),
        ListedCase::plain("memory_pins_count_locks", super::memory_pins_count_locks, &["os.memory_pins", "os.mlock", "os.mmap_anon", "os.munlock"]),
        ListedCase::plain("process_identity", super::process_identity, &["os.getpgid", "os.process_exists", "threads.join_by", "threads.spawn"]),
        ListedCase::plain("setfl_nonblock", super::setfl_nonblock, &["net.unix_stream_pair", "os.fcntl_setfl"]),
        ListedCase::plain("futex_deadline", super::futex_deadline, &["threads.join_by", "threads.spawn"]).waiting(),
        ListedCase::plain("futex_bitset", super::futex_bitset, &["threads.join_by", "threads.spawn"]).waiting(),
        ListedCase::plain(
            "os_deadline_is_none",
            super::os_deadline_is_none,
            &[
                "os.eventfd",
                "os.eventfd_read_by",
                "os.eventfd_write",
                "os.eventfd_write_by",
                "os.poll_by",
                "os.poller_add",
                "os.poller_create",
                "os.poller_wait_by",
            ],
        )
        .waiting(),
        ListedCase::plain(
            "os_nothing_yet_is_none",
            super::os_nothing_yet_is_none,
            &[
                "os.dup",
                "os.eventfd",
                "os.eventfd_read",
                "os.eventfd_write",
                "os.poll",
                "os.poller_add",
                "os.poller_create",
                "os.poller_wait",
                "threads.join_by",
                "threads.spawn",
            ],
        ),
        ListedCase::plain(
            "poll_shape",
            super::poll_shape,
            &["net.poll", "net.unix_stream_pair", "os.eventfd", "os.eventfd_write", "os.poll", "os.poll_by"],
        ),
        ListedCase::plain(
            "poller_level_and_edge",
            super::poller_level_and_edge,
            &[
                "os.eventfd",
                "os.eventfd_read",
                "os.eventfd_write",
                "os.poller_add",
                "os.poller_create",
                "os.poller_wait",
                "os.poller_wait_by",
            ],
        ),
        ListedCase::plain(
            "setfl_keeps_nonblocking",
            super::setfl_keeps_nonblocking,
            &[
                "net.local_addr",
                "net.tcp_accept_by",
                "net.tcp_listen",
                "net.unix_seqpacket_accept_by",
                "net.unix_seqpacket_listen",
                "net.unix_stream_accept_by",
                "net.unix_stream_listen",
                "os.dup",
                "os.eventfd",
                "os.eventfd_write",
                "os.eventfd_write_by",
                "os.fcntl_setfl",
                "random.next_u64",
                "threads.join_by",
                "threads.spawn",
            ],
        )
        .waiting(),
        ListedCase::plain("spin_deadline", super::spin_deadline, &[]).waiting(),
        ListedCase::plain(
            "accept_shape",
            super::accept_shape,
            &[
                "net.local_addr",
                "net.tcp_accept_by",
                "net.tcp_connect_by",
                "net.tcp_listen",
                "net.unix_seqpacket_accept_by",
                "net.unix_seqpacket_connect_by",
                "net.unix_seqpacket_listen",
                "net.unix_stream_accept_by",
                "net.unix_stream_connect_by",
                "net.unix_stream_listen",
                "random.next_u64",
            ],
        ),
        ListedCase::plain(
            "connect_refused",
            super::connect_refused,
            &["net.local_addr", "net.poll_by", "net.tcp_connect_by", "net.tcp_connect_start", "net.tcp_listen"],
        ),
        ListedCase::plain("busy_poll_options", super::busy_poll_options, &["net.setsockopt", "net.udp_bind"]),
        ListedCase::plain("zero_copy_send", super::zero_copy_send, &["net.local_addr", "net.recv_errqueue_by", "net.send_msg", "net.udp_bind"]),
        ListedCase::plain(
            "zcrx_refusals",
            super::zcrx_refusals,
            &["net.if_nametoindex", "os.mmap_anon", "os.ring_setup_single_issuer", "os.ring_zcrx_register"],
        ),
        ListedCase::plain("leak_reported", super::leak_reported, &[]),
        ListedCase::plain("ring_futex", super::ring_futex, &["os.ring_enter_by", "os.ring_next", "os.ring_setup"]),
        ListedCase::plain("ring_closes", super::ring_closes, &["os.ring_close", "os.ring_close_by", "os.ring_setup", "os.ring_submit"]),
        ListedCase::plain(
            "ring_readable",
            super::ring_readable,
            &[
                "os.eventfd",
                "os.eventfd_write",
                "os.poller_add",
                "os.poller_create",
                "os.poller_wait",
                "os.poller_wait_by",
                "os.ring_enter_by",
                "os.ring_next",
                "os.ring_register",
                "os.ring_setup_single_issuer",
                "os.ring_submit",
                "os.ring_unregister",
            ],
        ),
        ListedCase::plain(
            "vma_at_an_address",
            super::vma_at_an_address,
            &["fs.set_len", "os.memfd_create", "os.mmap_anon", "os.mmap_file", "os.procmap_query"],
        ),
        ListedCase::plain("register_access", super::register_access, &["os.mmap_anon"]),
        ListedCase::plain("spin_poll_by_polls_to_its_deadline", super::spin_poll_by_polls_to_its_deadline, &[]),
        ListedCase::plain("xdp_umem_issues_once", super::xdp_umem_issues_once, &["net.xdp_umem"]),
        ListedCase::plain(
            "xdp_umem_over_takes_the_mapping",
            super::xdp_umem_over_takes_the_mapping,
            &["net.xdp_umem_over", "net.xdp_umem_over_raw", "os.mmap_anon"],
        ),
        ListedCase::plain(
            "xdp_reads_need_xdp_socket",
            super::xdp_reads_need_xdp_socket,
            &["net.udp_bind", "net.xdp_options", "net.xdp_statistics"],
        ),
        ListedCase::plain("datagram_truncation", super::datagram_truncation, &["net.local_addr", "net.recv_msg_by", "net.send_to", "net.udp_bind"]),
        ListedCase::plain(
            "empty_recv_is_made",
            super::empty_recv_is_made,
            &["net.local_addr", "net.poll_by", "net.recv", "net.send_to", "net.udp_bind"],
        ),
        ListedCase::plain(
            "loopback_stream",
            super::loopback_stream,
            &[
                "net.local_addr",
                "net.recv_by",
                "net.send",
                "net.send_by",
                "net.shutdown",
                "net.tcp_accept_by",
                "net.tcp_connect_by",
                "net.tcp_listen",
                "threads.join_by",
                "threads.spawn",
            ],
        )
        .waiting(),
        ListedCase::plain(
            "fds_truncation",
            fds_truncation_listed,
            &["net.recv_fds_by", "net.send_fds_by", "net.unix_seqpacket_pair", "os.memfd_create"],
        ),
        ListedCase::plain(
            "stream_fds_reads",
            super::stream_fds_reads,
            &[
                "net.received_socket",
                "net.recv",
                "net.send",
                "net.unix_stream_pair",
                "net.unix_stream_recv_fds_by",
                "net.unix_stream_send_fds_by",
            ],
        ),
        ListedCase::plain(
            "stream_fds_edges",
            super::stream_fds_edges,
            &[
                "net.send",
                "net.unix_stream_pair",
                "net.unix_stream_recv_fds",
                "net.unix_stream_recv_fds_by",
                "net.unix_stream_send_fds",
                "net.unix_stream_send_fds_by",
            ],
        )
        .waiting(),
        ListedCase::plain(
            "stream_fds_nothing_yet",
            super::stream_fds_nothing_yet,
            &[
                "net.send",
                "net.unix_stream_pair",
                "net.unix_stream_recv_fds",
                "net.unix_stream_send_fds",
                "os.fcntl_setfl",
                "threads.join_by",
                "threads.spawn",
            ],
        ),
        ListedCase::plain("orderly_close", super::orderly_close, &["net.recv_by", "net.send", "net.shutdown", "net.unix_stream_pair"]),
        ListedCase::plain(
            "unix_backlog_full",
            super::unix_backlog_full,
            &[
                "net.unix_stream_accept_by",
                "net.unix_stream_connect",
                "net.unix_stream_connect_by",
                "net.unix_stream_listen",
                "random.next_u64",
                "threads.spawn",
            ],
        )
        .waiting(),
        ListedCase::plain(
            "net_deadline_is_none",
            super::net_deadline_is_none,
            &[
                "net.poll_by",
                "net.recv_batch_by",
                "net.recv_by",
                "net.recv_errqueue_by",
                "net.recv_fds_by",
                "net.recv_from_by",
                "net.recv_msg_by",
                "net.send",
                "net.send_by",
                "net.shutdown",
                "net.tcp_accept_by",
                "net.tcp_listen",
                "net.udp_bind",
                "net.unix_seqpacket_accept_by",
                "net.unix_seqpacket_listen",
                "net.unix_seqpacket_pair",
                "net.unix_stream_accept_by",
                "net.unix_stream_connect",
                "net.unix_stream_connect_by",
                "net.unix_stream_listen",
                "net.unix_stream_pair",
                "os.fcntl_setfl",
                "random.next_u64",
            ],
        )
        .waiting(),
        ListedCase::plain(
            "net_nothing_yet_is_none",
            super::net_nothing_yet_is_none,
            &[
                "net.local_addr",
                "net.poll",
                "net.recv",
                "net.recv_batch",
                "net.recv_errqueue",
                "net.recv_fds",
                "net.recv_from",
                "net.recv_msg",
                "net.send",
                "net.tcp_accept",
                "net.tcp_listen",
                "net.udp_bind",
                "net.unix_seqpacket_pair",
                "net.unix_stream_accept",
                "net.unix_stream_listen",
                "net.unix_stream_pair",
                "os.fcntl_setfl",
                "random.next_u64",
                "threads.join_by",
                "threads.spawn",
            ],
        ),
        ListedCase::plain("threads_atomic_counts", super::threads_atomic_counts, &["threads.join_by", "threads.spawn"]),
        ListedCase::plain("threads_barrier", super::threads_barrier, &["threads.join_by", "threads.spawn"]).waiting(),
        ListedCase::plain("threads_barrier_width", super::threads_barrier_width, &[]),
        ListedCase::plain("threads_condvar", super::threads_condvar, &["threads.spawn"]),
        ListedCase::plain("threads_condvar_retake_deadline", super::threads_condvar_retake_deadline, &["threads.spawn"]).waiting(),
        ListedCase::plain("threads_join_deadline", super::threads_join_deadline, &["threads.join_by", "threads.spawn"]).waiting(),
        ListedCase::plain("threads_join_panic", super::threads_join_panic, &["threads.join_by", "threads.spawn"]),
        ListedCase::plain("threads_join_tls_destructor", super::threads_join_tls_destructor, &["threads.join_by", "threads.spawn"]).waiting(),
        ListedCase::plain("threads_lock_deadline", super::threads_lock_deadline, &["threads.spawn"]).waiting(),
        ListedCase::plain("threads_park_deadline", super::threads_park_deadline, &[]).waiting(),
        ListedCase::plain("threads_spawn_join", super::threads_spawn_join, &["threads.join", "threads.join_by", "threads.spawn"]),
        ListedCase::plain("threads_spawn_long_name", super::threads_spawn_long_name, &["threads.spawn"]),
        ListedCase::plain("threads_unpark_before_park", super::threads_unpark_before_park, &[]),
        ListedCase::plain("threads_cached_install", super::threads_cached_install, &["threads.join_by", "threads.spawn"]).waiting(),
        ListedCase::plain("threads_cached_look", super::threads_cached_look, &["threads.join_by", "threads.spawn"]).waiting(),
        ListedCase::plain("threads_cached_panic", super::threads_cached_panic, &["threads.join_by", "threads.spawn"]).waiting(),
        ListedCase::plain("threads_cached_reentrant", super::threads_cached_reentrant, &[]),
        ListedCase::plain("threads_cached_tls_destructor", super::threads_cached_tls_destructor, &["threads.join_by", "threads.spawn"]),
        ListedCase::plain(
            "child_status",
            super::child_status,
            &[
                "processes.spawn",
                "processes.wait",
                "processes.wait_by",
                "signals.pidfd_send_signal",
                "threads.join_by",
                "threads.spawn",
            ],
        ),
        ListedCase::plain("command_path", super::command_path, &["processes.spawn", "processes.wait_by"]),
        ListedCase::plain("missing_program", super::missing_program, &["processes.spawn"]),
        ListedCase::plain("pipe_broken", super::pipe_broken, &["processes.spawn", "processes.wait_by", "processes.write"]),
        ListedCase::plain(
            "pipe_round_trip",
            super::pipe_round_trip,
            &["processes.read", "processes.read_by", "processes.spawn", "processes.wait_by", "processes.write_by"],
        ),
        ListedCase::plain(
            "process_group",
            super::process_group,
            &[
                "os.getpgid",
                "os.poller_add",
                "os.poller_create",
                "os.poller_wait_by",
                "processes.spawn",
                "processes.wait_by",
                "signals.killpg",
            ],
        ),
        ListedCase::plain(
            "processes_nothing_yet_is_none",
            super::processes_nothing_yet_is_none,
            &[
                "os.fcntl_setfl",
                "processes.read",
                "processes.spawn",
                "processes.wait",
                "processes.wait_by",
                "processes.write",
                "signals.pidfd_send_signal",
                "threads.join_by",
                "threads.spawn",
            ],
        ),
        ListedCase::plain(
            "readable_on_exit",
            super::readable_on_exit,
            &["os.poller_add", "os.poller_create", "os.poller_wait", "os.poller_wait_by", "processes.spawn", "processes.wait_by"],
        ),
        ListedCase::plain(
            "wait_deadline",
            super::wait_deadline,
            &[
                "os.fcntl_setfl",
                "processes.read_by",
                "processes.spawn",
                "processes.wait",
                "processes.wait_by",
                "processes.write",
                "processes.write_by",
                "signals.pidfd_send_signal",
                "threads.join_by",
                "threads.spawn",
            ],
        )
        .waiting(),
        ListedCase::plain("every_subscription", super::every_subscription, &["signals.raise", "signals.recv_by", "signals.subscribe"]).alone(),
        ListedCase::plain("no_cross_delivery", super::no_cross_delivery, &["signals.raise", "signals.recv_by", "signals.subscribe"]).alone(),
        ListedCase::plain(
            "recv_nothing_yet",
            super::recv_nothing_yet,
            &["os.fcntl_setfl", "signals.recv_by", "signals.subscribe", "threads.join_by", "threads.spawn"],
        )
        .waiting()
        .alone(),
        ListedCase::plain("refused_signals", super::refused_signals, &["signals.subscribe"]).alone(),
        ListedCase::plain("signal_child", super::signal_child, &["processes.spawn", "processes.wait_by", "signals.pidfd_send_signal"]).alone(),
        ListedCase::plain("signals_coalesce", super::signals_coalesce, &["signals.raise", "signals.recv_by", "signals.subscribe"]).alone(),
        ListedCase::plain(
            "signals_poller_first",
            super::signals_poller_first,
            &["os.poller_add", "os.poller_create", "os.poller_wait", "os.poller_wait_by", "signals.raise", "signals.subscribe"],
        )
        .alone(),
        ListedCase::plain("subscribe_and_raise", super::subscribe_and_raise, &["signals.raise", "signals.recv_by", "signals.subscribe"]).alone(),
        ListedCase::plain(
            "subscribe_race",
            super::subscribe_race,
            &["signals.raise", "signals.recv_by", "signals.subscribe", "threads.join_by", "threads.spawn"],
        )
        .alone(),
        ListedCase::plain(
            "push_hands_back",
            super::push_hands_back,
            &["os.ring_enter_by", "os.ring_next", "os.ring_push_or_submit", "os.ring_setup", "os.ring_submit"],
        ),
        ListedCase::plain(
            "ring_cancel",
            super::ring_cancel,
            &[
                "net.local_addr",
                "net.send_to",
                "net.udp_bind",
                "os.ring_enter_by",
                "os.ring_next",
                "os.ring_register",
                "os.ring_setup",
                "os.ring_submit",
                "os.ring_unregister",
            ],
        ),
        ListedCase::plain(
            "ring_enter_deadline",
            super::ring_enter_deadline,
            &["os.ring_enter_by", "os.ring_next", "os.ring_setup", "os.ring_submit"],
        )
        .waiting(),
        ListedCase::plain(
            "ring_single_issuer",
            super::ring_single_issuer,
            &["os.ring_enter_by", "os.ring_next", "os.ring_setup_single_issuer", "os.ring_submit", "threads.join_by", "threads.spawn"],
        )
        .waiting(),
        ListedCase::plain(
            "ring_sq_poll",
            super::ring_sq_poll,
            &["os.ring_enter_by", "os.ring_next", "os.ring_push_or_submit", "os.ring_setup", "os.ring_submit"],
        ),
        ListedCase::plain(
            "ring_polled",
            super::ring_polled,
            &["os.memfd_create", "os.ring_enter_by", "os.ring_next", "os.ring_register", "os.ring_setup_polled"],
        ),
        ListedCase::plain(
            "ring_foreign_claim",
            super::ring_foreign_claim,
            &["os.memfd_create", "os.ring_register", "os.ring_setup", "os.ring_unregister"],
        ),
        ListedCase::plain(
            "ring_index_reuse",
            super::ring_index_reuse,
            &[
                "net.local_addr",
                "net.send_to",
                "net.udp_bind",
                "os.ring_enter_by",
                "os.ring_next",
                "os.ring_register",
                "os.ring_setup",
                "os.ring_submit",
                "os.ring_unregister",
            ],
        ),
        ListedCase::plain(
            "ring_no_buffers",
            super::ring_no_buffers,
            &[
                "net.local_addr",
                "net.send_to",
                "net.udp_bind",
                "os.ring_enter_by",
                "os.ring_next",
                "os.ring_register",
                "os.ring_setup",
                "os.ring_unregister",
            ],
        ),
        ListedCase::plain(
            "ring_registered_descriptor",
            super::ring_registered_descriptor,
            &[
                "net.local_addr",
                "net.send_to",
                "net.udp_bind",
                "os.ring_enter_by",
                "os.ring_next",
                "os.ring_register",
                "os.ring_setup",
                "os.ring_submit",
                "os.ring_unregister",
            ],
        ),
        ListedCase::plain(
            "ring_fixed_buffers",
            super::ring_fixed_buffers,
            &[
                "os.memfd_create",
                "os.mmap_anon",
                "os.ring_enter_by",
                "os.ring_next",
                "os.ring_register",
                "os.ring_register_buffer",
                "os.ring_setup",
                "os.ring_submit",
                "os.ring_unregister_buffer",
            ],
        ),
    ]
    .into_iter()
}

/// Returns every case that looks at something of the world's that the caller makes for it: a
/// probe, held by the caller's [`Served`](super::Served), which runs the case with it.
///
/// [`loader_coherence`](super::loader_coherence) looks at a library the world's loader holds
/// and a symbol the library defines ([`Served::loader_probe`](super::Served::loader_probe)), and
/// [`loader_set_coherence`](super::loader_set_coherence) at a set the loader opened
/// ([`Served::loader_set`](super::Served::loader_set)). Which library and which set is the
/// world's to say, so the list cannot make them. Without its probe a case is reported as not
/// run, never left out.
///
/// ```no_run
/// use worldports::{
///     Loader, World,
///     conformance::{LoaderProbe, Served},
/// };
///
/// /// Runs the whole list on a world whose loader holds the C library.
/// fn check<W: World>(w: &W) {
///     let library = w.loader().in_process(c"libc.so.6").expect("the C library is loaded");
///     let probe = LoaderProbe { library, defined: c"strlen", version: None, soname: Some(c"libc.so.6") };
///     let served = Served { loader_probe: Some(probe), ..Served::everything() };
///     let report = served.check(w);
///     assert!(report.is_clean(), "{report}");
///     // No set was given: the set case says so.
///     assert_eq!(report.not_run().filter(|case| *case == "loader_set_coherence").count(), 1);
/// }
/// ```
pub fn probe_cases<W: World>() -> impl Iterator<Item = ListedCase<W>> {
    [
        ListedCase::on_library("loader_coherence", loader_coherence_listed),
        ListedCase::on_set("loader_set_coherence", loader_set_coherence_listed),
    ]
    .into_iter()
}
