//! The world-lint list: the clippy `disallowed-methods`, `disallowed-types` and `disallowed-macros`
//! that world-bound code merges into its `clippy.toml`, generated from `RAW_CALLS` and the table
//! of ambient inputs below, each denial's reason naming the door that replaces it.

use std::{
    collections::BTreeSet,
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use worldports_host::{RAW_CALLS, RawCall};

use crate::{Failure, Lane, root};

/// Where the list is committed: in the contract's package, so a layer reads the list of the
/// worldports release it builds on.
pub(crate) const LIST: &str = "crates/worldports/world-lint.toml";

/// The raw calls that are waits or admissions, with no `Kernel` method of their name.
const NO_KERNEL_METHOD: &[&str] = &["io_uring_enter", "epoll_wait", "ppoll", "futex_wait", "spin", "clone3", "std_file", "std_env", "dynamic_linker"];

/// The raw calls the `libc` crate has no function for (a raw `syscall`, an `ioctl` or a netlink
/// request inside worldports): their `libc` path is not listed.
const NOT_IN_LIBC: &[&str] = &[
    "process_madvise",
    "mseal",
    "mbind",
    "set_mempolicy",
    "get_mempolicy",
    "move_pages",
    "pagemap_scan",
    "procmap_query",
    "default_huge_page",
    "memfd_secret",
    "dup_cloexec",
    "dup_cloexec_from",
    "kcmp_file",
    "kcmp_file_number",
    "eventfd2",
    "pidfd_open",
    "pidfd_open_thread",
    "clone_vm",
    "capget",
    "iommufd_option",
    "iommufd_iova_ranges",
    "iommufd_map",
    "iommufd_unmap",
    "udmabuf_create",
    "udmabuf_create_list",
    "dma_buf_sync",
    "dma_buf_export_sync_file",
    "dma_buf_import_sync_file",
    "sync_file_merge",
    "sync_file_info",
    "syncobj_create",
    "syncobj_destroy",
    "syncobj_handle_to_fd",
    "syncobj_fd_to_handle",
    "syncobj_timeline_signal",
    "syncobj_query",
    "syncobj_timeline_wait",
    "syncobj_transfer",
    "syncobj_eventfd",
    "dfl_port_dma_map",
    "dfl_port_dma_unmap",
    "vfio_map_dma",
    "vfio_unmap_dma",
    "iommufd_map_file",
    "vfio_device_dma_buf",
    "iommufd_ioas_alloc",
    "vfio_bind_iommufd",
    "vfio_attach_iommufd",
    "vfio_device_info",
    "vfio_region_info",
    "vfio_irq_info",
    "vfio_set_irqs",
    "vfio_unmask_irqs",
    "vfio_device_reset",
    "dfl_port_info",
    "dfl_port_region_info",
    "dfl_port_reset",
    "dfl_port_set_irqs",
    "dfl_fme_port_pr",
    "send_fds",
    "recv_fds",
    "recv_fds_into",
    "recv_errqueue",
    "rtnl_getlink",
    "ethtool_drvinfo",
    "ethtool_channels",
    "ethtool_ring_sizes",
    "ethtool_ts_info",
    "rdma_sys_get",
    "rdma_dev_get",
    "netdev_queue_get",
    "netdev_queues",
    "devmem_bind_rx",
    "devmem_bind_tx",
    "send_devmem",
    "recv_devmem",
    "devmem_dontneed",
    "dcb_get",
    "xdp_features",
    "ethtool_rings",
    "ethtool_features",
    "devlink_ports",
    "devlink_eswitch_mode",
    "devlink_info",
    "phc_open",
    "phc_gettime",
    "phc_offset",
    "xdp_socket",
    "xdp_umem_reg",
    "xdp_ring_size",
    "xdp_bind",
    "getaddrinfo_a",
    "gai_suspend",
    "gai_cancel",
    "ioctl_getflags",
    "ioctl_get_encryption_policy",
    "ioctl_get_encryption_key_status",
    "pidfd_spawn",
    "pidfd_getpid",
    "pidfd_get_info",
    "pidfd_send_signal",
    "io_uring_setup",
    "io_uring_register",
    "io_uring_register_memory",
    "io_uring_register_zcrx",
    "nvme_ns_id",
    "nvme_identify",
    "io_uring_enter",
    "futex_wait",
    "spin",
    "clone3",
    "std_file",
    "std_env",
    "dynamic_linker",
];

/// What clippy list a row's paths go in.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Kind {
    Method,
    Type,
    Macro,
}

/// One row of the table: paths of one kind, and the door that replaces them.
struct Row {
    kind: Kind,
    paths: &'static [&'static str],
    reason: &'static str,
}

const fn methods(paths: &'static [&'static str], reason: &'static str) -> Row {
    Row { kind: Kind::Method, paths, reason }
}

const fn types(paths: &'static [&'static str], reason: &'static str) -> Row {
    Row { kind: Kind::Type, paths, reason }
}

/// The ambient inputs world-bound code must not read directly, each with its door. A path listed
/// here takes this reason over the one `RAW_CALLS` would give it.
const TABLE: &[Row] = &[
    methods(
        &["std::time::SystemTime::now", "std::time::SystemTime::elapsed", "libc::gettimeofday", "libc::time"],
        "the calendar: `os.clock_gettime(WallClockId::Realtime)`",
    ),
    methods(
        &["std::time::Instant::now", "std::time::Instant::elapsed", "libc::clock_gettime"],
        "deadlines and durations: `clock.now()`; the calendar: `os.clock_gettime(WallClockId::Realtime)`",
    ),
    methods(
        &["core::arch::x86_64::_rdtsc", "core::arch::x86_64::__rdtscp"],
        "the cycle counter: `clock.ticks()`, `clock.ticks_ordered()` with `clock.tick_rate()`; a count used as entropy: `random.next_u64()` or a `random.stream`",
    ),
    methods(
        &["libc::getrandom", "rand::thread_rng", "rand::rng", "rand::random", "getrandom::fill", "getrandom::getrandom"],
        "randomness: `random.fill`, `random.stream(key)`",
    ),
    types(&["rand::rngs::OsRng"], "randomness: `random.fill`, `random.stream(key)`"),
    methods(
        &["std::thread::spawn", "std::thread::Builder::spawn", "std::thread::park", "std::thread::park_timeout"],
        "threads: `threads.spawn`, `threads.park_by`",
    ),
    types(
        &["std::sync::Mutex", "std::sync::RwLock", "std::sync::Condvar", "std::sync::Barrier"],
        "the threads part's `Mutex`, `Condvar` and `Barrier` (`MutexOf<W, T>`; an `RwLock` is a `Mutex`); a static that cannot be a value keeps its std type under `#[expect(clippy::disallowed_types, reason = \"outside the world: ..\")]`",
    ),
    types(
        &[
            "std::sync::atomic::Atomic",
            "std::sync::atomic::AtomicBool",
            "std::sync::atomic::AtomicI8",
            "std::sync::atomic::AtomicI16",
            "std::sync::atomic::AtomicI32",
            "std::sync::atomic::AtomicI64",
            "std::sync::atomic::AtomicIsize",
            "std::sync::atomic::AtomicU8",
            "std::sync::atomic::AtomicU16",
            "std::sync::atomic::AtomicU32",
            "std::sync::atomic::AtomicU64",
            "std::sync::atomic::AtomicUsize",
            "std::sync::atomic::AtomicPtr",
        ],
        "the world's atomics: `AtomicOf<W, V>`, `AtomicBoolOf<W>`, `AtomicPtrOf<W, T>`; a word another party lays out (memory a device or a C library writes) is viewed in place with `AtomicOf::<W, V>::from_ptr`; code that is not generic over a world, and a static that cannot be a value, keep the `core` type under `#[expect(clippy::disallowed_types, reason = \"outside the world: ..\")]`",
    ),
    types(
        &["std::sync::mpsc::Sender", "std::sync::mpsc::SyncSender", "std::sync::mpsc::Receiver"],
        "a queue of the program's own under the threads part's `Mutex` and `Condvar`, or a socket pair through `net`",
    ),
    methods(
        &["std::sync::mpsc::channel", "std::sync::mpsc::sync_channel"],
        "a queue of the program's own under the threads part's `Mutex` and `Condvar`, or a socket pair through `net`",
    ),
    methods(
        &["std::sync::OnceLock::get_or_init", "std::sync::LazyLock::new", "std::sync::Once::call_once"],
        "an initialiser that makes a world call: a `WorldCell` read with `w.cached(&CELL, init)` or `w.cached_by(&CELL, deadline, init)`; one that makes none keeps its std type under `#[expect(clippy::disallowed_methods, reason = \"no world call: ..\")]`",
    ),
    methods(
        &["std::thread::sleep", "libc::nanosleep", "libc::clock_nanosleep", "libc::sleep", "libc::usleep"],
        "a sleep: `clock.sleep_by(deadline)`",
    ),
    methods(&["core::hint::spin_loop", "std::thread::yield_now"], "`threads.spin_hint()`, `threads.yield_now()`"),
    types(
        &["std::collections::HashMap", "std::collections::HashSet", "std::hash::RandomState"],
        "a map whose default `RandomState` reads the kernel's entropy (`new`, `default`, `from`, `collect`): an ordered map (`BTreeMap`, `BTreeSet`); one with a `BuildHasher` of the program's own, seeded from `random.next_u64()`, keeps its std type under `#[expect(clippy::disallowed_types, reason = \"seeded from the world: ..\")]`",
    ),
    methods(&["std::env::args", "std::env::args_os"], "`env.args_os()`"),
    methods(&["std::io::stdin"], "`processes.stdin()`"),
    methods(&["std::env::current_dir"], "`env.current_dir()`"),
    methods(
        &["libc::umask"],
        "`os.umask()` to read it; it has no setter in a world: a file's mode is given where it is made (`OpenOptions::mode`)",
    ),
    methods(&["std::process::id", "libc::getpid"], "`os.getpid()`"),
    methods(&["libc::sched_getcpu"], "`os.sched_getcpu()`"),
    methods(&["num_cpus::get", "std::thread::available_parallelism"], "`os.sched_getaffinity()`"),
    methods(
        &["core::arch::x86_64::__cpuid", "core::arch::x86_64::__cpuid_count", "libc::getauxval"],
        "`os.cpu_features()`, `os.page_size()`; `AT_RANDOM` has no replacement",
    ),
    methods(&["libc::sysconf"], "`os.page_size()`, `os.sched_getaffinity()` for the CPUs; another limit: `os.getrlimit`"),
    Row {
        kind: Kind::Macro,
        paths: &["std::is_x86_feature_detected", "std::arch::is_aarch64_feature_detected"],
        reason: "`os.cpu_features()`",
    },
    types(
        &["chrono::Local"],
        "a zone loaded by name: the name from `env.var(\"TZ\")` or `fs.read_link(\"/etc/localtime\")`, the file through `fs`",
    ),
    methods(
        &["jiff::tz::TimeZone::system", "jiff::Zoned::now", "libc::localtime_r"],
        "a zone loaded by name: the name from `env.var(\"TZ\")` or `fs.read_link(\"/etc/localtime\")`, the file through `fs`",
    ),
    methods(&["std::env::var", "std::env::var_os", "std::env::vars", "std::env::vars_os"], "`env.var`, `env.var_os`, `env.vars`"),
    methods(
        &["std::env::set_var", "std::env::remove_var"],
        "none: the environment is read-only in a world; pass the value down, or set it for a child in `processes.spawn`'s `Command`",
    ),
    methods(&["std::env::temp_dir"], "`env.temp_dir()`"),
    methods(&["std::env::home_dir"], "`env.var(\"HOME\")`"),
    methods(&["std::env::current_exe"], "`fs.read_link(\"/proc/self/exe\")`"),
    methods(
        &[
            "std::fs::read",
            "std::fs::read_to_string",
            "std::fs::write",
            "std::fs::read_dir",
            "std::fs::metadata",
            "std::fs::symlink_metadata",
            "std::fs::create_dir",
            "std::fs::create_dir_all",
            "std::fs::remove_file",
            "std::fs::remove_dir",
            "std::fs::remove_dir_all",
            "std::fs::rename",
            "std::fs::copy",
            "std::fs::hard_link",
            "std::fs::read_link",
            "std::fs::canonicalize",
            "std::fs::set_permissions",
            "std::fs::exists",
        ],
        "the files part: `fs.*`",
    ),
    types(&["std::fs::File", "std::fs::OpenOptions", "std::fs::DirBuilder"], "the files part: `fs.*`"),
    types(
        &[
            "std::net::TcpStream",
            "std::net::TcpListener",
            "std::net::UdpSocket",
            "std::os::unix::net::UnixStream",
            "std::os::unix::net::UnixListener",
            "std::os::unix::net::UnixDatagram",
            "tokio::net::TcpStream",
            "tokio::net::TcpListener",
            "tokio::net::UdpSocket",
            "tokio::net::UnixStream",
            "tokio::net::UnixListener",
        ],
        "the network part: `net.*`",
    ),
    methods(&["std::net::ToSocketAddrs::to_socket_addrs", "libc::getaddrinfo"], "a name lookup: `net.resolve_by`"),
    types(&["std::process::Command"], "`processes.spawn`"),
    methods(&["std::process::exit", "std::process::abort"], "`processes.exit`"),
    methods(&["std::os::unix::process::parent_id"], "`os.getppid()`"),
    methods(
        &[
            "std::thread::scope",
            "std::thread::Scope::spawn",
            "std::thread::Builder::spawn_scoped",
            "std::thread::Builder::spawn_unchecked",
            "std::thread::sleep_ms",
            "std::thread::park_timeout_ms",
        ],
        "`threads.spawn` and `threads.join_by`; `clock.sleep_by`",
    ),
    methods(&["std::sync::Once::wait", "std::sync::OnceLock::wait", "std::sync::LazyLock::force"], "`w.cached_by`"),
    methods(
        &["std::io::IsTerminal::is_terminal", "libc::isatty"],
        "terminal-ness: a declared `env.var(\"TERM\")`, `NO_COLOR` or a flag in `env.args_os()`",
    ),
    methods(
        &["libc::ioctl"],
        "a raw `ioctl`: the typed call that makes it (`fs.file_flags`, `net.ethtool_*`, `os.nvme_identify`); a terminal's size: a declared `env.var`",
    ),
    methods(&["libc::gettid"], "`os.gettid()`"),
    methods(&["libc::gethostname"], "`os.uname()`, its `nodename`"),
    methods(&["libc::uname"], "`os.uname()`"),
    methods(
        &[
            "libc::getpwnam",
            "libc::getpwuid",
            "libc::getpwnam_r",
            "libc::getpwuid_r",
            "libc::getgrnam",
            "libc::getgrgid",
            "libc::getlogin",
        ],
        "`env.var(\"HOME\")`, `env.var(\"USER\")`, which a simulated world declares",
    ),
    methods(
        &[
            "core::arch::x86_64::_rdrand16_step",
            "core::arch::x86_64::_rdrand32_step",
            "core::arch::x86_64::_rdrand64_step",
            "core::arch::x86_64::_rdseed16_step",
            "core::arch::x86_64::_rdseed32_step",
            "core::arch::x86_64::_rdseed64_step",
            "libc::getentropy",
        ],
        "randomness: `random.fill`, `random.stream(key)`",
    ),
    methods(
        &[
            "libc::mkstemp",
            "libc::mkostemp",
            "libc::mkdtemp",
            "libc::tmpfile",
            "libc::tmpnam",
            "tempfile::tempfile",
            "tempfile::tempdir",
        ],
        "a name drawn from `random.stream`, created with `fs` and `O_EXCL`",
    ),
    types(&["tempfile::NamedTempFile", "tempfile::TempDir"], "a name drawn from `random.stream`, created with `fs` and `O_EXCL`"),
    methods(
        &["libc::pthread_getcpuclockid", "libc::clock_getcpuclockid", "libc::getrusage", "libc::times"],
        "CPU time: `fs.read(\"/proc/self/stat\")` or `/proc/self/schedstat`; a measurement: `clock.ticks()`",
    ),
    methods(
        &[
            "libc::alarm",
            "libc::setitimer",
            "libc::getitimer",
            "libc::timer_create",
            "libc::timer_settime",
            "libc::timerfd_create",
            "libc::timerfd_settime",
        ],
        "a timer: `clock.sleep_by` on a thread, or `RingOp::timeout`",
    ),
    methods(
        &["libc::sysinfo", "libc::getloadavg"],
        "`fs.read(\"/proc/meminfo\")`, `fs.read(\"/proc/loadavg\")`, `os.sched_getaffinity()`",
    ),
    methods(
        &["libc::fork", "libc::vfork", "libc::clone", "libc::syscall", "libc::posix_spawn", "libc::execve"],
        "a child process: `processes.spawn`, or a worker by `processes.fork_worker_by`; a world under a simulator's threads refuses a fork",
    ),
    methods(&["libc::eventfd"], "`os.eventfd`"),
    methods(
        &[
            "libc::dlopen",
            "libc::dlmopen",
            "libc::dlclose",
            "libc::dlsym",
            "libc::dlvsym",
            "libc::dlerror",
            "libc::dladdr",
            "libc::dladdr1",
            "libc::dlinfo",
            "libc::dl_iterate_phdr",
            "libloading::Library::new",
            "libloading::os::unix::Library::new",
            "libloading::os::unix::Library::open",
            "libloading::os::unix::Library::this",
        ],
        "the dynamic linker: `loader.open`, `loader.open_set`, `loader.in_process`, `loader.symbol`, `loader.versioned_symbol`, `loader.global_symbol`, `loader.object_at`, `loader.link_map`",
    ),
    types(&["libloading::Library", "libloading::os::unix::Library"], "the dynamic linker: `loader.open` and its tokens"),
];

/// One denial, as written to the list.
struct Entry {
    kind: Kind,
    path: String,
    reason: String,
}

/// Returns the list's text: the table's rows, then each raw call's `Kernel` method and `libc`
/// function that the table does not name.
pub(crate) fn generate() -> String {
    let mut seen = BTreeSet::new();
    let mut entries = Vec::new();
    for row in TABLE {
        for path in row.paths {
            // The table names each path once (a unit test); `seen` keeps the raw calls off it.
            seen.insert((*path).to_owned());
            entries.push(Entry {
                kind: row.kind,
                path: (*path).to_owned(),
                reason: row.reason.to_owned(),
            });
        }
    }
    for call in RawCall::ALL {
        let name = call.name();
        let reason = raw_reason(*call);
        let mut paths = Vec::new();
        if !NO_KERNEL_METHOD.contains(&name) {
            paths.push(format!("worldports_host::Kernel::{name}"));
        }
        if !NOT_IN_LIBC.contains(&name) {
            paths.push(format!("libc::{name}"));
        }
        for path in paths {
            if seen.insert(path.clone()) {
                entries.push(Entry {
                    kind: Kind::Method,
                    path,
                    reason: reason.clone(),
                });
            }
        }
    }
    render(&entries)
}

/// The typed calls shown in one reason; the rest are counted.
const SHOWN: usize = 6;

/// The reason a raw call is denied: the typed calls whose `RAW_CALLS` row lists it, the thread
/// `threads.spawn` starts, and a resource's drop where a release makes it.
fn raw_reason(call: RawCall) -> String {
    let rows = || RAW_CALLS.iter().filter(|r| r.calls.contains(&call));
    let mut doors: BTreeSet<&str> = rows().filter(|r| !r.entry.contains("::")).map(|r| r.entry).collect();
    if rows().any(|r| r.entry == "LibcThreads::spawn thread") {
        doors.insert("threads.spawn");
    }
    let mut named: Vec<String> = doors.iter().take(SHOWN).map(|d| format!("`{d}`")).collect();
    if doors.len() > SHOWN {
        named.push(format!("and {} more", doors.len() - SHOWN));
    }
    if rows().any(|r| r.entry.ends_with("::drop")) {
        named.push("a resource's drop".to_owned());
    }
    format!("a raw call outside the world: what makes it is {}", named.join(", "))
}

/// Whether clippy must find `path` everywhere the list is used: std's portable paths. Every other
/// path (a crate the program may not depend on, an architecture it may not build for) is marked
/// `allow-invalid`, so a layer that lacks it gets no warning.
fn always_resolves(path: &str) -> bool {
    is_std(path) && arch_of(path).is_none()
}

/// Whether `path` is the standard library's.
fn is_std(path: &str) -> bool {
    ["std::", "core::", "alloc::"].iter().any(|p| path.starts_with(p))
}

/// The architecture a path exists on only, if it names one.
fn arch_of(path: &str) -> Option<&'static str> {
    ["x86", "aarch64"].into_iter().find(|a| path.contains(a))
}

fn render(entries: &[Entry]) -> String {
    let mut out = String::from(
        "# The world-lint list: what world-bound code calls through `w` instead, each reason naming the door.\n\
         # Generated by `cargo xtask lint-list` from `RAW_CALLS` and the table of ambient inputs: do not edit.\n\
         # Merge these keys into the `clippy.toml` of the crates whose code must reach the outside only through a world.\n",
    );
    for (kind, key) in [(Kind::Method, "disallowed-methods"), (Kind::Type, "disallowed-types"), (Kind::Macro, "disallowed-macros")] {
        let _ = write!(out, "\n{key} = [\n");
        for e in entries.iter().filter(|e| e.kind == kind) {
            let invalid = if always_resolves(&e.path) { "" } else { ", allow-invalid = true" };
            let _ = writeln!(out, "  {{ path = \"{}\", reason = \"{}\"{invalid} }},", e.path, toml_escaped(&e.reason));
        }
        out.push_str("]\n");
    }
    out
}

/// Returns `s` as the inside of a TOML basic string.
fn toml_escaped(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Writes the list, or with `check` refuses a committed list that differs from the generated one,
/// then has clippy resolve every path this machine can: std's, the `libc` crate's and
/// worldports-host's, each must name a real item.
pub(crate) fn lint_list(check: bool) -> Lane {
    let root = root()?;
    let text = generate();
    let committed = root.join(LIST);
    if !check {
        fs::write(&committed, &text)?;
        return Ok(());
    }
    if fs::read_to_string(&committed)? != text {
        return Err(Failure::Step(format!("{LIST} is not what the generator writes: run `cargo xtask lint-list` and review the change")));
    }
    resolve(&root, &text)
}

/// The probe's denied inputs, one statement a line: clippy must flag each line, so a row that
/// denies nothing (an alias the path does not reach) fails the check. One of each kind of entry,
/// and each alias or method the table names beside its type.
const PROBE_LINES: &[&str] = &[
    "std::thread::sleep(std::time::Duration::ZERO);",
    "let started = std::time::Instant::now();",
    "let _ = started.elapsed();",
    "let _ = std::time::UNIX_EPOCH.elapsed();",
    "let _ = std::sync::atomic::AtomicU32::new(0);",
    "let _ = core::sync::atomic::AtomicU64::new(0);",
    "let _ = std::sync::atomic::AtomicBool::new(false);",
    "let _ = std::sync::atomic::AtomicPtr::<u8>::new(std::ptr::null_mut());",
    "let _ = std::sync::Mutex::new(0_u8);",
    "let _: std::collections::HashMap<u8, u8> = std::collections::HashMap::default();",
    "let _ = std::collections::HashMap::from([(1_u8, 2_u8)]);",
    "let _: std::collections::HashSet<u8> = [1_u8].into_iter().collect();",
    "let _ = std::hash::RandomState::new();",
    "let _ = std::sync::mpsc::channel::<u8>();",
    "let _ = std::sync::mpsc::sync_channel::<u8>(1);",
    "std::sync::Once::new().call_once(|| ());",
    "let _ = std::env::temp_dir();",
    "let _ = unsafe { libc::dlerror() };",
];

/// The probe's denied macro, on the architecture the probe builds for.
const PROBE_MACRO: &str = if cfg!(target_arch = "x86_64") {
    "let _ = std::is_x86_feature_detected!(\"avx2\");"
} else {
    "let _ = std::arch::is_aarch64_feature_detected!(\"neon\");"
};

/// Runs clippy on a probe crate holding the list, with `allow-invalid` taken off every path this
/// machine can resolve, and refuses any warning about the list itself (a path that does not
/// exist, or names an item of another kind), and a list that leaves a line of the probe's
/// denied inputs unflagged.
fn resolve(root: &Path, text: &str) -> Lane {
    let target = env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let probe = target.join("world-lint-probe");
    fs::create_dir_all(probe.join("src"))?;
    fs::create_dir_all(probe.join("conf"))?;
    let host = root.join("crates/worldports-host");
    fs::write(
        probe.join("Cargo.toml"),
        format!(
            "[package]\nname = \"world-lint-probe\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[workspace]\n\n[dependencies]\nlibc = \"0.2\"\nworldports-host = {{ path = {:?} }}\n",
            host.display().to_string()
        ),
    )?;
    fs::copy(root.join("Cargo.lock"), probe.join("Cargo.lock"))?;
    fs::write(probe.join("conf/clippy.toml"), checked_here(text))?;
    // Written after the configuration, so cargo lints again: a changed `clippy.toml` alone does
    // not make it.
    let head = "//! Loads the crates the world-lint list names, and makes each input it must deny.\nuse libc as _;\nuse worldports_host as _;\nfn main() {\n";
    let first = head.lines().count() + 1;
    let body: Vec<&str> = PROBE_LINES.iter().copied().chain([PROBE_MACRO]).collect();
    fs::write(probe.join("src/main.rs"), format!("{head}    {}\n}}\n", body.join("\n    ")))?;
    let out = Command::new("cargo")
        .args(["clippy", "--offline", "--quiet"])
        .env("CLIPPY_CONF_DIR", probe.join("conf"))
        .env("CARGO_TARGET_DIR", &target)
        .current_dir(&probe)
        .output()?;
    let said = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        return Err(Failure::Step(format!("clippy on the world-lint probe failed: {said}")));
    }
    let about_the_list = about_the_list(&said);
    if !about_the_list.is_empty() {
        return Err(Failure::Step(format!("clippy found the world-lint list itself wrong: {about_the_list:?}")));
    }
    let unflagged: Vec<&str> = body
        .iter()
        .enumerate()
        .filter(|(i, _)| !said.contains(&format!("src/main.rs:{}:", first + i)))
        .map(|(_, line)| *line)
        .collect();
    if !unflagged.is_empty() {
        return Err(Failure::Step(format!("the world-lint list leaves these probe lines unflagged: {unflagged:?}\n{said}")));
    }
    // The door is in the message.
    if said.contains("clock.sleep_by(deadline)") {
        Ok(())
    } else {
        Err(Failure::Step(format!("clippy denied the probe's `std::thread::sleep` without naming its door: {said}")))
    }
}

/// Returns the header of each diagnostic clippy located in the list's `clippy.toml`.
fn about_the_list(said: &str) -> Vec<String> {
    let mut header = "";
    let mut found = Vec::new();
    for line in said.lines() {
        if line.starts_with("warning") || line.starts_with("error") {
            header = line;
        } else if line.trim_start().starts_with("-->") && line.contains("clippy.toml") {
            found.push(header.to_owned());
        }
    }
    found
}

/// Returns the list with `allow-invalid` taken off each path this machine can resolve: std's
/// (its own architecture's included), the `libc` crate's and worldports-host's.
fn checked_here(text: &str) -> String {
    let here = if cfg!(target_arch = "x86_64") { "x86" } else { "aarch64" };
    text.lines()
        .map(|line| {
            let path = line.split('"').nth(1).unwrap_or_default();
            let std_here = is_std(path) && arch_of(path).is_none_or(|a| a == here);
            if std_here || path.starts_with("libc::") || path.starts_with("worldports_host::") {
                line.replace(", allow-invalid = true", "")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, fs};

    use worldports_host::RawCall;

    use super::{LIST, NO_KERNEL_METHOD, NOT_IN_LIBC, TABLE, about_the_list, checked_here, generate};
    use crate::root;

    #[test]
    fn the_committed_list_is_current() {
        let committed = fs::read_to_string(root().expect("the root").join(LIST)).expect("the committed list");
        assert!(committed == generate(), "{LIST} is stale: run `cargo xtask lint-list`");
    }

    #[test]
    fn every_exception_names_a_raw_call() {
        let names: BTreeSet<&str> = RawCall::ALL.iter().map(|c| c.name()).collect();
        for name in NO_KERNEL_METHOD.iter().chain(NOT_IN_LIBC) {
            assert!(names.contains(name), "`{name}` is no raw call: drop it from the exceptions");
        }
    }

    #[test]
    fn each_path_is_denied_once_with_its_door() {
        let text = generate();
        let paths: Vec<&str> = text.lines().filter_map(|l| l.split('"').nth(1)).collect();
        let unique: BTreeSet<&str> = paths.iter().copied().collect();
        assert_eq!(paths.len(), unique.len(), "a path is listed twice");
        assert!(TABLE.iter().all(|r| !r.reason.is_empty() && !r.paths.is_empty()));
        let named: Vec<&str> = TABLE.iter().flat_map(|r| r.paths.iter().copied()).collect();
        assert_eq!(named.len(), named.iter().collect::<BTreeSet<_>>().len(), "the table names a path twice");
        assert!(text.contains(r#"{ path = "libc::getpid", reason = "`os.getpid()`""#), "the table's reason wins over the raw call's");
        assert!(text.contains(r#"{ path = "std::time::Instant::now", reason = "deadlines and durations: `clock.now()`"#));
        assert!(text.contains(r#"{ path = "worldports_host::Kernel::mmap", reason = "a raw call outside the world: what makes it is `net.xdp_bind`, `net.xdp_umem`, `os.mmap_"#));
        assert!(text.contains(r#"{ path = "libc::munmap", reason = "a raw call outside the world: what makes it is `net.xdp_bind`, `net.xdp_umem`, `os.munmap`"#));
        let reason = |path: &str| text.lines().find(|l| l.contains(&format!("\"{path}\""))).expect("listed").to_owned();
        assert!(reason("libc::munmap").ends_with("a resource's drop\", allow-invalid = true },"), "a release names the drop");
        assert!(reason("worldports_host::Kernel::pidfd_open_thread").contains("`threads.spawn`"));
        assert!(reason("libc::epoll_wait").contains("`os.poller_wait_by`"), "a wait names its door");
        assert!(reason("libc::close").contains("and "), "a long list is counted");
        assert!(!reason("libc::mmap").contains("::drop"), "a release is no typed call");
        assert!(!text.contains("worldports_host::Kernel::ppoll"), "a wait has no `Kernel` method");
        assert!(!text.contains("libc::rtnl_getlink"), "a netlink request has no `libc` function");
        for path in ["libc::dlsym", "libc::dl_iterate_phdr", "libloading::os::unix::Library::this"] {
            assert!(reason(path).contains("the dynamic linker: `loader.open`"), "{path} names the loader's doors");
        }
        assert!(
            reason("std::sync::atomic::AtomicU32").contains("viewed in place with `AtomicOf::<W, V>::from_ptr`"),
            "a word another party lays out has its route"
        );
        assert!(text.contains(r#"{ path = "libloading::Library", reason = "the dynamic linker: `loader.open` and its tokens", allow-invalid = true }"#));
    }

    #[test]
    fn a_diagnostic_located_in_the_list_is_about_the_list() {
        let said = "warning: expected a function, found a struct\n  --> /t/world-lint-probe/conf/clippy.toml:3:5\nwarning: use of a disallowed method\n --> src/main.rs:5:5\n";
        assert_eq!(about_the_list(said), ["warning: expected a function, found a struct"]);
    }

    #[test]
    fn only_paths_every_layer_resolves_are_checked_by_clippy_everywhere() {
        let text = generate();
        let line = |path: &str| text.lines().find(|l| l.contains(&format!("\"{path}\""))).expect("listed").to_owned();
        assert!(!line("std::thread::spawn").contains("allow-invalid"));
        for path in [
            "libc::getpid",
            "worldports_host::Kernel::mmap",
            "rand::thread_rng",
            "core::arch::x86_64::_rdtsc",
            "std::is_x86_feature_detected",
        ] {
            assert!(line(path).contains("allow-invalid = true"), "{path}");
        }
        let here = checked_here(&text);
        assert!(here.lines().any(|l| l.contains("\"libc::getpid\"") && !l.contains("allow-invalid")));
        assert!(here.lines().any(|l| l.contains("\"rand::thread_rng\"") && l.contains("allow-invalid")));
    }
}
