//! What each listed case exercises: the calls it was measured to make.
//!
//! The repository's tests run each case on the reference parts, over a kernel that notes every
//! call it is told of, with a threads part and an environment that note their own methods, and
//! fail when a run and its row here differ. To change a row, run the case's test and copy the list its
//! assertion prints.

/// Each listed case, sorted by name, with the calls it makes, sorted.
#[rustfmt::skip]
pub(super) const EXERCISED: &[(&str, &[&str])] = &[
    ("accept_shape", &[
        "clock.now", "env.temp_dir", "fs.remove_file", "net.local_addr", "net.tcp_accept_by",
        "net.tcp_connect_by", "net.tcp_listen", "net.unix_seqpacket_accept_by",
        "net.unix_seqpacket_connect_by", "net.unix_seqpacket_listen", "net.unix_stream_accept_by",
        "net.unix_stream_connect_by", "net.unix_stream_listen", "random.next_u64",
    ]),
    ("busy_poll_options", &[
        "net.setsockopt", "net.udp_bind",
    ]),
    ("capabilities_read", &[
        "net.devlink_eswitch_mode", "net.devlink_info", "net.devlink_ports", "net.ethtool_features",
        "net.ethtool_rings", "net.if_nametoindex", "net.xdp_features",
    ]),
    ("child_after_fork", &[
        "clock.now", "env.vars", "processes.spawn", "processes.wait_by", "signals.pidfd_send_signal",
    ]),
    ("child_status", &[
        "clock.now", "env.vars", "processes.spawn", "processes.wait", "processes.wait_by",
        "signals.pidfd_send_signal", "threads.join_by", "threads.spawn",
    ]),
    ("clock_never_backwards", &[
        "clock.now", "threads.join_by", "threads.spawn",
    ]),
    ("command_path", &[
        "clock.now", "env.vars", "processes.spawn", "processes.wait_by",
    ]),
    ("connect_refused", &[
        "clock.now", "net.local_addr", "net.poll_by", "net.take_error", "net.tcp_connect_by",
        "net.tcp_connect_start", "net.tcp_listen",
    ]),
    ("datagram_truncation", &[
        "clock.now", "net.local_addr", "net.recv_msg_by", "net.send_to", "net.udp_bind",
    ]),
    ("descriptor_kinds", &[
        "fs.set_len", "os.add_seals", "os.descriptor_kind", "os.eventfd", "os.memfd_create", "os.page_size", "os.udmabuf_create",
    ]),
    ("devmem_refusals", &[
        "clock.now", "net.devmem_bind_rx", "net.devmem_bind_tx", "net.devmem_dontneed", "net.if_nametoindex",
        "net.local_addr", "net.poll_by", "net.recv_devmem", "net.recv_fds", "net.send_by", "net.send_devmem",
        "net.send_fds", "net.setsockopt", "net.tcp_accept_by", "net.tcp_connect_by", "net.tcp_listen",
        "net.unix_seqpacket_pair", "os.memfd_create", "os.page_size",
    ]),
    ("dma_buf_fences", &[
        "clock.now", "fs.set_len", "os.add_seals", "os.dma_buf_export_sync_file", "os.dma_buf_import_sync_file",
        "os.dma_buf_info", "os.dma_buf_sync_end", "os.dma_buf_sync_start", "os.dup", "os.memfd_create",
        "os.page_size", "os.poll", "os.poll_by", "os.sync_file_info", "os.sync_file_merge", "os.udmabuf_create",
    ]),
    ("empty_recv_is_made", &[
        "clock.now", "net.local_addr", "net.poll_by", "net.recv", "net.send_to", "net.udp_bind",
    ]),
    ("eventfd_counter", &[
        "clock.now", "os.dup", "os.eventfd", "os.eventfd_read", "os.eventfd_write", "os.eventfd_write_by",
        "threads.join_by", "threads.park_by", "threads.spawn",
    ]),
    ("every_subscription", &[
        "clock.now", "signals.raise", "signals.recv_by", "signals.subscribe",
    ]),
    ("fds_truncation", &[
        "clock.now", "net.recv_fds_by", "net.send_fds_by", "net.unix_seqpacket_pair", "os.memfd_create",
    ]),
    ("fds_with_bytes", &[
        "clock.now", "net.recv_fds_by", "net.send_fds_by", "net.unix_seqpacket_pair", "os.memfd_create",
    ]),
    ("fs_missing_is_not_found", &[
        "env.temp_dir", "fs.create_dir_all", "fs.metadata", "fs.read", "fs.read_dir", "fs.remove_dir",
        "fs.remove_file", "fs.write", "random.next_u64",
    ]),
    ("fs_rename", &[
        "env.temp_dir", "fs.create_dir_all", "fs.metadata", "fs.read_dir", "fs.read_to_string",
        "fs.remove_dir", "fs.remove_file", "fs.rename", "fs.write", "random.next_u64",
    ]),
    ("fs_round_trip", &[
        "env.temp_dir", "fs.create_dir_all", "fs.metadata", "fs.read", "fs.read_dir", "fs.read_to_string",
        "fs.remove_dir", "fs.remove_file", "fs.write", "random.next_u64",
    ]),
    ("futex_bitset", &[
        "clock.now", "os.futex_wait_bitset_by", "os.futex_wake_bitset", "threads.join_by", "threads.park_by", "threads.spawn",
    ]),
    ("futex_deadline", &[
        "clock.now", "os.futex_wait_by", "os.futex_wake", "threads.join_by", "threads.park_by",
        "threads.spawn",
    ]),
    ("identity_after_fork", &[
        "net.unix_seqpacket_pair", "os.peer_pidfd", "os.process_identity", "os.self_identity",
    ]),
    ("leak_reported", &[
        "os.report_leak",
    ]),
    ("loader_coherence", &[
        "loader.file_of", "loader.global_symbol", "loader.in_process", "loader.is_undefined_at",
        "loader.link_map", "loader.main_program", "loader.mapped_file_at", "loader.object_at",
        "loader.object_of", "loader.symbol", "loader.versioned_symbol",
    ]),
    ("loader_set_coherence", &[
        "loader.in_process", "loader.link_map", "loader.object_of",
    ]),
    ("loader_set_missing_member", &[
        "loader.in_process", "loader.open_set",
    ]),
    ("loopback_stream", &[
        "clock.now", "net.local_addr", "net.recv_by", "net.send", "net.send_by", "net.shutdown",
        "net.tcp_accept_by", "net.tcp_connect_by", "net.tcp_listen", "threads.join_by", "threads.spawn",
    ]),
    ("memory_pins_count_locks", &[
        "os.memory_pins", "os.mlock", "os.mmap_anon", "os.munlock",
    ]),
    ("missing_program", &[
        "env.vars", "processes.spawn",
    ]),
    ("net_deadline_is_none", &[
        "clock.now", "env.temp_dir", "fs.remove_file", "net.poll_by", "net.recv_batch_by", "net.recv_by",
        "net.recv_errqueue_by", "net.recv_fds_by", "net.recv_from_by", "net.recv_msg_by", "net.send",
        "net.send_by", "net.shutdown", "net.tcp_accept_by", "net.tcp_listen", "net.udp_bind",
        "net.unix_seqpacket_accept_by", "net.unix_seqpacket_listen", "net.unix_seqpacket_pair",
        "net.unix_stream_accept_by", "net.unix_stream_connect", "net.unix_stream_connect_by",
        "net.unix_stream_listen", "net.unix_stream_pair", "os.fcntl_setfl", "random.next_u64",
    ]),
    ("net_nothing_yet_is_none", &[
        "clock.now", "env.temp_dir", "fs.remove_file", "net.local_addr", "net.poll", "net.recv",
        "net.recv_batch", "net.recv_errqueue", "net.recv_fds", "net.recv_from", "net.recv_msg", "net.send",
        "net.tcp_accept", "net.tcp_listen", "net.udp_bind", "net.unix_seqpacket_pair",
        "net.unix_stream_accept", "net.unix_stream_listen", "net.unix_stream_pair", "os.fcntl_setfl",
        "random.next_u64", "threads.join_by", "threads.park_by", "threads.spawn", "threads.thread_of",
        "threads.unpark",
    ]),
    ("netdev_queues_read", &[
        "net.if_nametoindex", "net.netdev_queue_get", "net.netdev_queues",
    ]),
    ("no_cross_delivery", &[
        "clock.now", "signals.raise", "signals.recv", "signals.recv_by", "signals.subscribe",
    ]),
    ("orderly_close", &[
        "clock.now", "net.recv_by", "net.send", "net.shutdown", "net.unix_stream_pair",
    ]),
    ("os_deadline_is_none", &[
        "clock.now", "os.eventfd", "os.eventfd_read_by", "os.eventfd_write", "os.eventfd_write_by",
        "os.futex_wait_by", "os.poll_by", "os.poller_add", "os.poller_create", "os.poller_wait_by",
        "os.spin_until_by", "os.spin_wait64_by", "os.spin_wait_by",
    ]),
    ("os_nothing_yet_is_none", &[
        "clock.now", "os.dup", "os.eventfd", "os.eventfd_read", "os.eventfd_write", "os.poll",
        "os.poller_add", "os.poller_create", "os.poller_wait", "threads.join_by", "threads.park_by",
        "threads.spawn", "threads.thread_of", "threads.unpark",
    ]),
    ("os_page_size", &[
        "os.page_size",
    ]),
    ("os_umask", &[
        "os.umask",
    ]),
    ("peer_credentials", &[
        "clock.now", "env.temp_dir", "fs.remove_file", "net.local_addr", "net.peer_credentials",
        "net.tcp_connect_by", "net.tcp_listen", "net.unix_seqpacket_pair", "net.unix_stream_accept_by",
        "net.unix_stream_connect", "net.unix_stream_listen", "os.geteuid", "os.getpid",
        "random.next_u64",
    ]),
    ("peer_credentials_after_exit", &[
        "clock.now", "env.temp_dir", "fs.remove_file", "net.peer_credentials", "net.recv",
        "net.send", "net.unix_stream_accept_by", "net.unix_stream_connect", "net.unix_stream_listen",
        "os.geteuid", "os.getpid", "random.next_u64",
    ]),
    ("peer_identity", &[
        "net.unix_seqpacket_pair", "os.getpid", "os.peer_pidfd", "os.pidfd_open", "os.process_identity", "os.self_identity",
    ]),
    ("pipe_broken", &[
        "clock.now", "env.vars", "processes.spawn", "processes.wait_by", "processes.write",
    ]),
    ("pipe_round_trip", &[
        "clock.now", "env.vars", "processes.read", "processes.read_by", "processes.spawn",
        "processes.wait_by", "processes.write_by",
    ]),
    ("poll_shape", &[
        "clock.now", "net.poll", "net.unix_stream_pair", "os.eventfd", "os.eventfd_write", "os.poll",
        "os.poll_by",
    ]),
    ("poller_level_and_edge", &[
        "clock.now", "os.eventfd", "os.eventfd_read", "os.eventfd_write", "os.poller_add", "os.poller_create",
        "os.poller_wait", "os.poller_wait_by",
    ]),
    ("positional_shared", &[
        "clock.now", "env.temp_dir", "fs.create_dir_all", "fs.open", "fs.read_at", "fs.read_dir",
        "fs.remove_dir", "fs.remove_file", "fs.write_at", "random.next_u64", "threads.join_by",
        "threads.spawn",
    ]),
    ("process_group", &[
        "clock.now", "env.vars", "os.getpgid", "os.poller_add", "os.poller_create", "os.poller_wait_by",
        "processes.pid", "processes.spawn", "processes.wait_by", "signals.killpg",
    ]),
    ("process_identity", &[
        "clock.now", "os.getpgid", "os.getpgrp", "os.getpid", "os.getppid", "os.gettid", "os.prctl_set_name",
        "os.process_exists", "threads.join_by", "threads.spawn",
    ]),
    ("processes_nothing_yet_is_none", &[
        "clock.now", "env.vars", "os.fcntl_setfl", "processes.pid", "processes.read", "processes.spawn",
        "processes.wait", "processes.wait_by", "processes.write", "signals.pidfd_send_signal",
        "threads.join_by", "threads.park_by", "threads.spawn", "threads.thread_of", "threads.unpark",
    ]),
    ("push_hands_back", &[
        "clock.now", "os.ring_enter_by", "os.ring_next", "os.ring_push", "os.ring_push_or_submit",
        "os.ring_setup", "os.ring_submit",
    ]),
    ("random_fills", &[
        "random.fill", "random.next_u64", "random.stream",
    ]),
    ("readable_on_exit", &[
        "clock.now", "env.vars", "os.poller_add", "os.poller_create", "os.poller_wait", "os.poller_wait_by",
        "processes.spawn", "processes.wait_by",
    ]),
    ("recv_nothing_yet", &[
        "clock.now", "os.fcntl_setfl", "signals.recv", "signals.recv_by", "signals.subscribe",
        "threads.join_by", "threads.park_by", "threads.spawn", "threads.thread_of", "threads.unpark",
    ]),
    ("refused_signals", &[
        "signals.subscribe",
    ]),
    ("register_access", &[
        "clock.now", "os.mmap_anon", "os.mmio_read32", "os.mmio_read64", "os.mmio_write32",
        "os.mmio_write64", "os.page_size", "os.spin_until_by",
    ]),
    ("rename_noreplace", &[
        "env.temp_dir", "fs.create_dir_all", "fs.open_dir", "fs.read_dir", "fs.read_to_string",
        "fs.remove_dir", "fs.remove_file", "fs.rename_at", "fs.write", "random.next_u64",
    ]),
    ("ring_cancel", &[
        "clock.now", "net.local_addr", "net.send_to", "net.udp_bind", "os.ring_enter_by", "os.ring_give_back",
        "os.ring_next", "os.ring_push", "os.ring_recv_group", "os.ring_register", "os.ring_setup",
        "os.ring_submit", "os.ring_unregister",
    ]),
    ("ring_closes", &[
        "clock.now", "os.ring_close", "os.ring_close_by", "os.ring_push", "os.ring_setup", "os.ring_submit",
    ]),
    ("ring_enter_deadline", &[
        "clock.now", "os.ring_enter_by", "os.ring_next", "os.ring_setup", "os.ring_submit",
    ]),
    ("ring_fixed_buffers", &[
        "clock.now", "os.memfd_create", "os.mmap_anon", "os.ring_buffer_released", "os.ring_enter_by",
        "os.ring_next", "os.ring_push", "os.ring_register", "os.ring_register_buffer", "os.ring_released_buffers",
        "os.ring_setup", "os.ring_stats", "os.ring_submit", "os.ring_unregister", "os.ring_unregister_buffer",
    ]),
    ("ring_foreign_claim", &[
        "os.memfd_create", "os.ring_give_back", "os.ring_register", "os.ring_setup", "os.ring_take_slot",
        "os.ring_unregister",
    ]),
    ("ring_forked", &[
        "os.ring_give_back", "os.ring_setup", "os.ring_take_slot",
    ]),
    ("ring_futex", &[
        "clock.now", "os.ring_enter_by", "os.ring_next", "os.ring_push", "os.ring_setup",
    ]),
    ("ring_index_reuse", &[
        "clock.now", "net.local_addr", "net.send_to", "net.udp_bind", "os.ring_enter_by", "os.ring_next",
        "os.ring_push", "os.ring_recv_group", "os.ring_register", "os.ring_setup", "os.ring_stats",
        "os.ring_submit", "os.ring_unregister",
    ]),
    ("ring_no_buffers", &[
        "clock.now", "net.local_addr", "net.send_to", "net.udp_bind", "os.ring_enter_by", "os.ring_next",
        "os.ring_push", "os.ring_recv_group", "os.ring_register", "os.ring_setup", "os.ring_unregister",
    ]),
    ("ring_polled", &[
        "clock.now", "os.memfd_create", "os.ring_enter_by", "os.ring_next", "os.ring_push",
        "os.ring_register", "os.ring_setup_polled",
    ]),
    ("ring_readable", &[
        "clock.now", "os.eventfd", "os.eventfd_write", "os.poller_add", "os.poller_create", "os.poller_wait", "os.poller_wait_by", "os.ring_enter_by", "os.ring_next", "os.ring_push", "os.ring_register", "os.ring_setup_single_issuer", "os.ring_submit", "os.ring_unregister",
    ]),
    ("ring_registered_descriptor", &[
        "clock.now", "net.local_addr", "net.send_to", "net.udp_bind", "os.ring_enter_by", "os.ring_next",
        "os.ring_push", "os.ring_recv_group", "os.ring_register", "os.ring_setup", "os.ring_submit",
        "os.ring_unregister",
    ]),
    ("ring_single_issuer", &[
        "clock.now", "os.ring_enter_by", "os.ring_next", "os.ring_push", "os.ring_setup_single_issuer",
        "os.ring_submit", "threads.join_by", "threads.spawn",
    ]),
    ("ring_sq_poll", &[
        "clock.now", "os.ring_enter_by", "os.ring_next", "os.ring_push_or_submit", "os.ring_setup",
        "os.ring_submit",
    ]),
    ("setfl_keeps_nonblocking", &[
        "clock.now", "env.temp_dir", "fs.remove_file", "net.local_addr", "net.tcp_accept_by",
        "net.tcp_listen", "net.unix_seqpacket_accept_by", "net.unix_seqpacket_listen",
        "net.unix_stream_accept_by", "net.unix_stream_listen", "os.dup", "os.eventfd", "os.eventfd_write",
        "os.eventfd_write_by", "os.fcntl_getfl", "os.fcntl_setfl", "random.next_u64", "threads.join_by",
        "threads.park_by", "threads.spawn", "threads.thread_of", "threads.unpark",
    ]),
    ("setfl_nonblock", &[
        "net.unix_stream_pair", "os.fcntl_getfl", "os.fcntl_setfl",
    ]),
    ("signal_child", &[
        "clock.now", "env.vars", "processes.spawn", "processes.wait_by", "signals.pidfd_send_signal",
    ]),
    ("signals_coalesce", &[
        "clock.now", "signals.raise", "signals.recv", "signals.recv_by", "signals.subscribe",
    ]),
    ("signals_poller_first", &[
        "clock.now", "os.poller_add", "os.poller_create", "os.poller_wait", "os.poller_wait_by",
        "signals.raise", "signals.recv", "signals.subscribe",
    ]),
    ("sleep_by_deadline", &[
        "clock.now", "clock.sleep_by",
    ]),
    ("spin_deadline", &[
        "clock.now", "os.spin_until_by", "os.spin_wait64_by", "os.spin_wait_by",
    ]),
    ("spin_poll_by_polls_to_its_deadline", &[
        "clock.now", "threads.idle_hint", "threads.spin_hint",
    ]),
    ("stream_fds_edges", &[
        "clock.now", "net.send", "net.unix_stream_pair", "net.unix_stream_recv_fds",
        "net.unix_stream_recv_fds_by", "net.unix_stream_send_fds", "net.unix_stream_send_fds_by",
    ]),
    ("stream_fds_nothing_yet", &[
        "clock.now", "net.send", "net.unix_stream_pair", "net.unix_stream_recv_fds",
        "net.unix_stream_send_fds", "os.fcntl_setfl", "threads.join_by", "threads.park_by",
        "threads.spawn", "threads.thread_of", "threads.unpark",
    ]),
    ("stream_fds_reads", &[
        "clock.now", "net.received_socket", "net.recv", "net.send", "net.unix_stream_pair",
        "net.unix_stream_recv_fds_by", "net.unix_stream_send_fds_by",
    ]),
    ("subscribe_and_raise", &[
        "clock.now", "signals.raise", "signals.recv_by", "signals.subscribe",
    ]),
    ("subscribe_race", &[
        "clock.now", "signals.raise", "signals.recv_by", "signals.subscribe", "threads.barrier",
        "threads.barrier_wait_by", "threads.join_by", "threads.spawn",
    ]),
    ("subscription_after_fork", &[
        "clock.now", "signals.recv", "signals.subscribe",
    ]),
    ("syncobj_timeline", &[
        "clock.now", "fs.read_dir", "os.eventfd", "os.poll", "os.poll_by", "os.syncobj_create", "os.syncobj_eventfd", "os.syncobj_export", "os.syncobj_export_sync_file",
        "os.syncobj_import", "os.syncobj_import_sync_file", "os.syncobj_query", "os.syncobj_signal", "os.syncobj_transfer",
        "os.syncobj_wait", "os.syncobj_wait_by",
    ]),
    ("threads_atomic_counts", &[
        "clock.now", "threads.join_by", "threads.spawn",
    ]),
    ("threads_barrier", &[
        "clock.now", "threads.barrier", "threads.barrier_wait_by", "threads.join_by", "threads.spawn",
    ]),
    ("threads_barrier_width", &[
        "threads.barrier",
    ]),
    ("threads_cached_fork", &[
        "clock.now", "threads.join_by", "threads.park_by", "threads.spawn", "threads.thread_of",
        "threads.unpark",
    ]),
    ("threads_cached_install", &[
        "clock.now", "threads.join_by", "threads.park_by", "threads.spawn", "threads.thread_of",
        "threads.unpark",
    ]),
    ("threads_cached_look", &[
        "clock.now", "threads.join_by", "threads.park_by", "threads.spawn", "threads.thread_of",
        "threads.unpark",
    ]),
    ("threads_cached_panic", &[
        "clock.now", "clock.sleep_by", "os.futex_wait_by", "os.futex_wake", "threads.join_by",
        "threads.park_by", "threads.spawn", "threads.thread_of", "threads.unpark",
    ]),
    ("threads_cached_reentrant", &[
        "clock.now",
    ]),
    ("threads_cached_tls_destructor", &[
        "clock.now", "threads.join_by", "threads.spawn",
    ]),
    ("threads_condvar", &[
        "clock.now", "threads.condvar", "threads.condvar_notify_one", "threads.condvar_wait_by",
        "threads.join_by", "threads.lock", "threads.lock_by", "threads.mutex", "threads.spawn",
    ]),
    ("threads_condvar_retake_deadline", &[
        "clock.now", "clock.sleep_by", "threads.condvar", "threads.condvar_notify_one",
        "threads.condvar_wait_by", "threads.join_by", "threads.lock_by", "threads.mutex", "threads.spawn",
    ]),
    ("threads_fork_guarded", &[
        "clock.now", "threads.join_by", "threads.park_by", "threads.spawn", "threads.thread_of",
        "threads.unpark",
    ]),
    ("threads_join_deadline", &[
        "clock.now", "threads.join_by", "threads.park_by", "threads.spawn", "threads.thread_of",
        "threads.unpark",
    ]),
    ("threads_join_panic", &[
        "clock.now", "threads.join_by", "threads.spawn",
    ]),
    ("threads_join_tls_destructor", &[
        "clock.now", "clock.sleep_by", "threads.join_by", "threads.spawn",
    ]),
    ("threads_lock_deadline", &[
        "clock.now", "threads.join_by", "threads.lock", "threads.lock_by", "threads.mutex", "threads.park_by",
        "threads.spawn", "threads.yield_now",
    ]),
    ("threads_park_deadline", &[
        "clock.now", "threads.park_by",
    ]),
    ("threads_spawn_join", &[
        "clock.now", "threads.join", "threads.join_by", "threads.spawn",
    ]),
    ("threads_spawn_long_name", &[
        "threads.spawn",
    ]),
    ("threads_unpark_before_park", &[
        "clock.now", "threads.current", "threads.park_by", "threads.unpark",
    ]),
    ("udmabuf_list", &[
        "fs.set_len", "os.add_seals", "os.memfd_create", "os.page_size", "os.udmabuf_create_list", "os.udmabuf_limits",
    ]),
    ("udmabuf_over_memfd", &[
        "fs.read_to_string", "fs.set_len", "os.add_seals", "os.memfd_create", "os.mmap_file", "os.page_size", "os.udmabuf_create",
    ]),
    ("unix_backlog_full", &[
        "clock.now", "env.temp_dir", "fs.remove_file", "net.unix_stream_accept_by", "net.unix_stream_connect",
        "net.unix_stream_connect_by", "net.unix_stream_listen", "random.next_u64", "threads.join_by",
        "threads.park_by", "threads.spawn",
    ]),
    ("vma_at_an_address", &[
        "fs.set_len", "os.memfd_create", "os.mmap_anon", "os.mmap_file", "os.page_size", "os.procmap_query",
    ]),
    ("wait_deadline", &[
        "clock.now", "env.vars", "os.fcntl_setfl", "processes.pid", "processes.read_by", "processes.spawn",
        "processes.wait", "processes.wait_by", "processes.write", "processes.write_by",
        "signals.pidfd_send_signal", "threads.join_by", "threads.park_by", "threads.spawn",
        "threads.thread_of", "threads.unpark",
    ]),
    ("wall_time_is_wall", &[
        "env.temp_dir", "fs.create_dir_all", "fs.open", "fs.read_dir", "fs.remove_dir", "fs.remove_file",
        "fs.statx", "fs.write_at", "os.clock_gettime", "random.next_u64",
    ]),
    ("wipe_on_fork", &[
        "os.madvise", "os.mmap_anon", "os.page_size",
    ]),
    ("xdp_booked_parts", &[
        "clock.now", "clock.sleep_by", "net.xdp_bind", "net.xdp_kick_tx", "net.xdp_umem",
    ]),
    ("xdp_drop_counted", &[
        "clock.now", "net.xdp_bind", "net.xdp_kick_tx", "net.xdp_statistics", "net.xdp_umem",
    ]),
    ("xdp_fill_ring_full", &[
        "clock.now", "net.xdp_bind", "net.xdp_umem",
    ]),
    ("xdp_link_down", &[
        "clock.now", "net.xdp_bind", "net.xdp_kick_tx", "net.xdp_umem",
    ]),
    ("xdp_queue_bound", &[
        "clock.now", "clock.sleep_by", "net.netdev_queue_get", "net.netdev_queues", "net.xdp_bind", "net.xdp_umem",
    ]),
    ("xdp_reads_need_xdp_socket", &[
        "net.udp_bind", "net.xdp_options", "net.xdp_statistics",
    ]),
    ("xdp_round_trip", &[
        "clock.now", "net.xdp_bind", "net.xdp_kick_tx", "net.xdp_options", "net.xdp_statistics", "net.xdp_umem",
    ]),
    ("xdp_shared_umem", &[
        "clock.now", "net.xdp_bind", "net.xdp_kick_tx", "net.xdp_umem",
    ]),
    ("xdp_umem_issues_once", &[
        "net.xdp_umem",
    ]),
    ("xdp_umem_over_takes_the_mapping", &[
        "net.xdp_umem_over", "net.xdp_umem_over_raw", "os.mmap_anon", "os.page_size",
    ]),
    ("zcrx_refusals", &[
        "net.if_nametoindex", "os.mmap_anon", "os.ring_push", "os.ring_setup_single_issuer", "os.ring_zcrx_bytes",
        "os.ring_zcrx_refill", "os.ring_zcrx_register",
    ]),
    ("zero_copy_send", &[
        "clock.now", "net.local_addr", "net.recv_errqueue_by", "net.send_msg", "net.udp_bind",
    ]),
];
