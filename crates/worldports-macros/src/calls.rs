//! The calls a site may label, per part. A proc macro cannot read its runtime crate, so the list
//! is kept here, and a test in `worldports` checks it against the contract's call markers
//! (`call_entries!`).

use proc_macro2::TokenStream;
use quote::quote;

/// The parts a site's call belongs to, in the order the errors list them.
pub(crate) const PARTS: &[&str] = &["fs", "shm", "env", "os", "loader", "random"];

/// Every part name, the unlabelled ones included: a library's name is never one of them, so a
/// site's first segment says whether it names a part's call or a library's site.
pub(crate) const PART_NAMES: &[&str] = &["fs", "shm", "env", "os", "loader", "random", "clock", "endpoint", "store"];

/// The calls of each part a site may label, the `unsafe` ones included.
pub(crate) const CALLS: &[(&str, &[&str])] = &[
    (
        "fs",
        &[
            "open",
            "read",
            "read_to_string",
            "write",
            "read_dir",
            "metadata",
            "statfs",
            "sync_all",
            "sync_data",
            "create_dir_all",
            "remove_file",
            "rename",
            "read_link",
            "symlink_metadata",
            "hard_link",
            "remove_dir",
            "open_dir",
            "open_at",
            "link_at",
            "unlink_at",
            "stat_at",
            "read_at",
            "write_at",
            "fstat",
            "fstatfs",
            "statx",
            "set_len",
            "fallocate",
            "xattr_get",
            "xattr_set",
            "flock",
            "ofd_lock",
            "ofd_query",
            "open_by_handle_at",
        ],
    ),
    ("shm", &["create", "open", "unlink"]),
    ("env", &["args_os", "var", "var_os", "vars", "temp_dir", "current_dir"]),
    (
        "os",
        &[
            "mmap_anon",
            "mmap_anon_at",
            "mmap_file",
            "munmap",
            "munmap_adjacent",
            "mmap_fixed",
            "mprotect",
            "msync",
            "mseal",
            "madvise",
            "madvise_populate",
            "madvise_hugepage",
            "madvise_collapse",
            "madvise_guard_install",
            "process_madvise",
            "mincore",
            "mlock_stack",
            "munlock_stack",
            "mincore_stack",
            "pagemap_scan",
            "pagemap_scan_addresses",
            "mlock",
            "mlock2",
            "munlock",
            "mlockall",
            "munlockall",
            "mbind",
            "set_mempolicy",
            "get_mempolicy",
            "move_pages",
            "memfd_create",
            "add_seals",
            "get_seals",
            "memfd_secret",
            "dup",
            "dup_cloexec",
            "fcntl_getfl",
            "fcntl_setfl",
            "fcntl_getfd",
            "kcmp_file",
            "eventfd",
            "eventfd_read",
            "eventfd_read_by",
            "eventfd_write",
            "eventfd_write_by",
            "clock_gettime",
            "getpid",
            "getppid",
            "gettid",
            "getpgrp",
            "pidfd_open",
            "getpgid",
            "setpgid",
            "process_exists",
            "prctl_set_pdeathsig",
            "prctl_set_name",
            "kill",
            "prctl_set_memory_merge",
            "prctl_get_memory_merge",
            "prctl_set_thp_disable",
            "prctl_get_thp_disable",
            "pthread_getattr_np",
            "pthread_self",
            "waitpid_wall",
            "waitpid_wall_by",
            "uname",
            "getrlimit",
            "setrlimit",
            "geteuid",
            "getuid",
            "capget",
            "sched_setaffinity",
            "sched_getaffinity",
            "sched_setscheduler",
            "sched_getscheduler",
            "sched_getcpu",
            "setpriority",
            "umask",
            "page_size",
            "cpu_features",
            "futex_wait_by",
            "futex_wake",
            "spin_wait_by",
            "spin_wait64_by",
            "spin_until_by",
            "poll",
            "poll_by",
            "unix_pair",
            "unix_bind",
            "unix_connect",
            "unix_accept",
            "send_fds",
            "recv_fds",
            "ethtool_drvinfo",
            "process_madvise_discard",
            "clone_vm",
            "iommufd_option",
            "iommufd_iova_ranges",
            "iommufd_map",
            "iommufd_unmap",
            "dfl_port_dma_map",
            "dfl_port_dma_unmap",
        ],
    ),
    (
        "loader",
        &[
            "in_process",
            "main_program",
            "symbol",
            "versioned_symbol",
            "global_symbol",
            "global_versioned_symbol",
            "object_of",
            "object_at",
            "is_undefined_at",
            "file_of",
            "mapped_file_at",
            "symbol_at",
            "link_map",
            "open",
        ],
    ),
    ("random", &["fill", "next_u64", "stream"]),
];

/// Returns the calls of `part`, or none when it is not a labelled part.
pub(crate) fn of(part: &str) -> &'static [&'static str] {
    CALLS.iter().find(|(p, _)| *p == part).map_or(&[], |(_, calls)| calls)
}

/// Returns every part name, as a slice expression.
pub(crate) fn part_names() -> TokenStream {
    let all = PART_NAMES.iter();
    quote!(&[#(#all),*])
}

/// Returns every entry, `part.call`, as a slice expression.
pub(crate) fn entries() -> TokenStream {
    let all = CALLS.iter().flat_map(|(part, calls)| calls.iter().map(move |call| format!("{part}.{call}")));
    quote!(&[#(#all),*])
}
