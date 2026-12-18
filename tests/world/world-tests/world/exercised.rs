//! What the listed cases exercise: each case's measured list is well formed, a method leads to
//! the cases that make it, and every method no case makes is named with the reason.
//!
//! Doors: `ListedCase::exercises`, `ListedCase::exercising`.

use std::collections::{BTreeMap, BTreeSet};

use worldports::{
    Part, PartMethod,
    conformance::{self, ListedCase},
};
use worldports_host::Host;

/// Every listed case, of the three lists.
fn listed() -> impl Iterator<Item = ListedCase<Host>> {
    conformance::cases::<Host>()
        .chain(conformance::fork_cases::<Host>())
        .chain(conformance::probe_cases::<Host>())
        .chain(conformance::link_cases::<Host>())
}

/// What a case exercises is sorted, names each call once, is made of methods of the parts'
/// traits, and holds every call the case requires. The lists themselves are held to a run of
/// each case by the tests of `unserved`.
#[test]
fn what_a_case_exercises_is_methods_and_holds_what_it_requires() {
    for case in listed() {
        let exercises = case.exercises();
        let mut sorted = exercises.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(exercises, sorted, "{}'s calls are sorted and named once", case.name());
        for call in exercises {
            assert!(PartMethod::of_entry(call).is_some(), "{}: `{call}` is no method of a part", case.name());
        }
        for call in case.requires() {
            assert!(exercises.contains(call), "{} requires `{call}` and is not listed as making it", case.name());
        }
        assert!(!exercises.is_empty(), "{} is listed as making no call", case.name());
    }
}

/// A method leads to exactly the cases whose lists name it.
#[test]
fn a_method_leads_to_the_cases_that_exercise_it() {
    let mut by_entry: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for case in listed() {
        for call in case.exercises() {
            by_entry.entry(call).or_default().push(case.name());
        }
    }
    for method in Part::ALL.iter().flat_map(|part| part.methods()) {
        let cases: Vec<_> = ListedCase::<Host>::exercising(method).map(|case| case.name()).collect();
        assert_eq!(cases, by_entry.remove(method.entry()).unwrap_or_default(), "the cases that exercise `{}`", method.entry());
    }
    assert!(by_entry.is_empty(), "exercised and no method: {by_entry:?}");
    // What the contract's documentation says of the list.
    let covering = |entry: &str| -> Vec<&str> {
        let method = PartMethod::of_entry(entry).expect("a method of a part");
        ListedCase::<Host>::exercising(method).map(|case| case.name()).collect()
    };
    assert_eq!(
        covering("os.page_size"),
        [
            "os_page_size",
            "devmem_refusals",
            "descriptor_kinds",
            "udmabuf_list",
            "udmabuf_over_memfd",
            "dma_buf_fences",
            "vma_at_an_address",
            "register_access",
            "xdp_umem_over_takes_the_mapping",
            "wipe_on_fork"
        ]
    );
    assert!(covering("threads.mutex").contains(&"threads_condvar"));
    assert!(covering("os.nvme_identify").is_empty());
    let case = |name| ListedCase::<Host>::named(name).expect("a listed case");
    assert!(!case("threads_condvar").requires().contains(&"threads.lock") && case("threads_condvar").exercises().contains(&"threads.lock"));
    assert!(case("rename_noreplace").exercises().contains(&"fs.remove_file"));
}

/// The methods of the parts' traits that no listed case is measured to make, each group with
/// its reason. A case that starts to make one, a method added to a trait and a method that
/// loses its last case all fail the test below until this list says so.
const UNEXERCISED: &[(&str, &[&str])] = &[
    (
        "a kernel is told nothing of it and it is no method of `Threads`, so no run can be measured to make it; `positional_shared` reads through `fs.reader`, `wall_time_is_wall` writes through `fs.writer` and `loader_coherence` asks `loader.issuer`",
        &["fs.reach", "fs.real_path", "fs.reader", "fs.writer", "os.fork_guard", "net.now", "loader.issuer"],
    ),
    (
        "clock: no case sleeps on a future, reads the cycle counter, or has a reading of the kernel's monotonic clock to convert",
        &["clock.sleep_by_async", "clock.at_monotonic", "clock.ticks", "clock.ticks_ordered", "clock.tick_rate"],
    ),
    (
        "files: no case yet for durability, links, the `*at` calls on a directory but `rename_at`, flagged and vectored I/O, a file's flags, times, size, extended attributes and locks, or a file system's facts",
        &[
            "fs.statfs",
            "fs.sync_all",
            "fs.sync_data",
            "fs.read_link",
            "fs.symlink_metadata",
            "fs.hard_link",
            "fs.open_at",
            "fs.link_at",
            "fs.unlink_at",
            "fs.stat_at",
            "fs.read_at_with",
            "fs.write_at_with",
            "fs.file_flags",
            "fs.encryption_policy",
            "fs.encryption_key_status",
            "fs.set_times",
            "fs.sync_file_range",
            "fs.fstat",
            "fs.fstatfs",
            "fs.fallocate",
            "fs.xattr_get",
            "fs.xattr_set",
            "fs.flock",
            "fs.ofd_lock",
            "fs.ofd_query",
            "fs.open_by_handle_at",
        ],
    ),
    (
        "environment: no case reads the arguments, a variable or the working directory; the file cases ask only for the temporary directory",
        &["env.args_os", "env.var_os", "env.var", "env.current_dir"],
    ),
    (
        "memory: no case yet of its own for mappings (one maps anonymous memory for a UMEM, one a memfd and a dma-buf), protection, advice beyond a fork's, residency, locking, NUMA policy or seals",
        &[
            "os.mmap_anon_at",
            "os.munmap",
            "os.munmap_adjacent",
            "os.mmap_fixed",
            "os.mprotect",
            "os.msync",
            "os.mseal",
            "os.madvise_populate",
            "os.madvise_hugepage",
            "os.madvise_collapse",
            "os.madvise_guard_install",
            "os.process_madvise",
            "os.process_madvise_discard",
            "os.mincore",
            "os.pagemap_scan",
            "os.pagemap_scan_addresses",
            "os.mlock2",
            "os.mlock_stack",
            "os.munlock_stack",
            "os.mincore_stack",
            "os.mlockall",
            "os.munlockall",
            "os.mbind",
            "os.set_mempolicy",
            "os.get_mempolicy",
            "os.move_pages",
            "os.get_seals",
            "os.memfd_secret",
        ],
    ),
    (
        "descriptors: no case yet for a close-on-exec duplicate, a descriptor's flags, or whether two descriptors are one file",
        &["os.dup_cloexec", "os.fcntl_getfd", "os.kcmp_file"],
    ),
    (
        "adoption: `descriptor_crossing`, `descriptor_given_up` and `descriptor_duplicated_high` exercise it, and are not listed cases, since they need a world whose descriptors are real ones",
        &["os.adopt_fd", "os.adopt_fd_number", "os.dup_cloexec_from", "os.kcmp_file_number"],
    ),
    (
        "the process and its threads: no case yet for a pidfd of another process, the process's settings, limits, identity, capabilities, scheduling, or a raw thread and its wait",
        &[
            "os.setpgid",
            "os.prctl_set_pdeathsig",
            "os.prctl_set_memory_merge",
            "os.prctl_get_memory_merge",
            "os.prctl_set_thp_disable",
            "os.prctl_get_thp_disable",
            "os.pthread_getattr_np",
            "os.pthread_self",
            "os.clone_vm",
            "os.waitpid_wall",
            "os.waitpid_wall_by",
            "os.uname",
            "os.getrlimit",
            "os.setrlimit",
            "os.getuid",
            "os.capget",
            "os.sched_setaffinity",
            "os.sched_getaffinity",
            "os.sched_setscheduler",
            "os.sched_getscheduler",
            "os.sched_getcpu",
            "os.setpriority",
            "os.cpu_features",
        ],
    ),
    ("poller: no case changes or removes a registration", &["os.poller_modify", "os.poller_delete"]),
    (
        "devices: an IOMMU, an FPGA port and an NVMe drive are hardware not every machine has, and no case asks for them",
        &[
            "os.iommufd_option",
            "os.iommufd_iova_ranges",
            "os.iommufd_map",
            "os.iommufd_unmap",
            "os.dfl_port_dma_map",
            "os.dfl_port_dma_unmap",
            "os.vfio_map_dma",
            "os.vfio_unmap_dma",
            "os.iommufd_map_file",
            "os.vfio_device_dma_buf",
            "os.iommufd_ioas_alloc",
            "os.vfio_bind_iommufd",
            "os.vfio_attach_iommufd",
            "os.vfio_device_info",
            "os.vfio_region_info",
            "os.vfio_irq_info",
            "os.vfio_set_irqs",
            "os.vfio_unmask_irqs",
            "os.vfio_device_reset",
            "os.dfl_port_info",
            "os.dfl_port_region_info",
            "os.dfl_port_reset",
            "os.dfl_port_set_irqs",
            "os.dfl_fme_port_pr",
            "os.nvme_identify",
            "os.nvme_namespace",
        ],
    ),
    (
        "ring: no case yet fills a buffer group by hand or pushes a chain",
        &[
            "os.ring_new_recv_group",
            "os.ring_fill",
            "os.ring_fill_at",
            "os.ring_set_len",
            "os.ring_push_chain",
            "os.ring_slot_bytes_mut",
        ],
    ),
    (
        "zero-copy receive: a dma-buf area is device memory a card exports, which no case has",
        &["os.ring_zcrx_register_dma_buf"],
    ),
    (
        "network facts: name lookup, the interfaces and a card's facts depend on the machine, and no case asks for them",
        &[
            "net.resolve_by",
            "net.resolve_start",
            "net.resolve",
            "net.stats",
            "net.interfaces",
            "net.rtnl_getlink",
            "net.ethtool_drvinfo",
            "net.ethtool_channels",
            "net.ethtool_ring_sizes",
            "net.ethtool_ts_info",
            "net.rdma_sys_get",
            "net.rdma_dev_get",
            "net.dcb_get",
            "net.phc_open",
            "net.phc_gettime",
            "net.phc_offset",
        ],
    ),
    (
        "sockets: no case yet makes these forms of connect, accept and send, checks a received socket, or reads a socket's facts",
        &[
            "net.tcp_socket",
            "net.udp_connect",
            "net.unix_seqpacket_accept",
            "net.unix_seqpacket_connect",
            "net.send_batch",
            "net.socket_of",
            "net.sock_info",
            "net.peer_addr",
            "net.send_to_by",
            "net.send_msg_by",
            "net.send_batch_by",
        ],
    ),
    (
        "AF_XDP: the cases bind in copy mode, where the kernel never asks for a kick of the receive side, so a case makes it only when a socket says it is needed",
        &["net.xdp_kick_rx"],
    ),
    (
        "processes: no case reads the world's own standard input, ends the process, or starts a worker",
        &["processes.stdin", "processes.exit", "processes.fork_worker_by"],
    ),
    (
        "signals: no case yet for dispositions, masks, handlers, alternate stacks, or the sends by process and thread id",
        &[
            "signals.disposition",
            "signals.ignore",
            "signals.kill",
            "signals.tgkill",
            "signals.pthread_sigmask",
            "signals.sigaction",
            "signals.sigaltstack",
        ],
    ),
    ("shared memory: no case yet", &["shm.create", "shm.open", "shm.unlink"]),
    (
        "loader: opening a library is the caller's, who knows which library its world has, and no case looks a versioned symbol up globally or asks what symbol an address is",
        &["loader.open", "loader.global_versioned_symbol", "loader.symbol_at"],
    ),
    ("threads: no case wakes every waiter of a condition variable", &["threads.condvar_notify_all"]),
];

/// Every method of every part is made by a listed case or named in `UNEXERCISED`, and nothing
/// named there is made by one.
#[test]
fn every_method_no_case_exercises_is_named_with_its_reason() {
    let unexercised: Vec<_> = Part::ALL
        .iter()
        .flat_map(|part| part.methods())
        .filter(|method| ListedCase::<Host>::exercising(method).next().is_none())
        .map(PartMethod::entry)
        .collect();
    let named: Vec<_> = UNEXERCISED.iter().flat_map(|(_, entries)| entries.iter().copied()).collect();
    assert_eq!(named.len(), named.iter().collect::<BTreeSet<_>>().len(), "a method is named twice");
    let by_table = |entries: &[&'static str]| {
        let mut rows: Vec<_> = entries.iter().filter_map(|entry| PartMethod::of_entry(entry)).map(PartMethod::entry).collect();
        rows.sort_by_key(|entry| Part::ALL.iter().flat_map(|part| part.methods()).position(|method| method.entry() == *entry));
        rows
    };
    assert_eq!(by_table(&named).len(), named.len(), "a name here is no method of a part");
    assert_eq!(by_table(&named), unexercised, "the methods named here, against the methods no listed case makes");
    assert!(UNEXERCISED.iter().all(|(reason, entries)| !reason.is_empty() && !entries.is_empty()));
}
