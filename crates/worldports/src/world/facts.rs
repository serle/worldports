//! What each of the contract's own calls states of itself, one row per catalogue entry: the failures
//! it may be answered with, whether it may wait, whether it moves ownership, and whether a simulator
//! may switch threads at it.
//!
//! A catalogue entry with no row here does not compile. A row's failures are those the manual
//! pages of the system calls it makes list for the arguments the call can give them, with four
//! kinds left out: `EFAULT` and `EBADF`, which no safe call can cause (they stay where they name
//! something else: `madvise(2)`'s `EBADF` is a mapping of no file); `EINTR` where the call tries
//! again; a code for an argument the call's types cannot form (`EINVAL` for a resource that is an
//! enum); and `ENOSYS` for a call every kernel of the floor has (it stays for `memfd_secret(2)`,
//! which a boot option turns off). A call that opens a descriptor on its way, to keep or only to
//! ask through, lists `EMFILE` and `ENFILE` whatever its own page says: `if_nametoindex(3)` opens
//! a socket, a write to a descriptor the world has not seen reads what it is from `/proc`.
//! `memfd_secret(2)`'s page names the system-wide limit `EMFILE` a second time; the kernel answers
//! `ENFILE`. A call that makes no system call lists none: the ring's
//! bookkeeping, and the reads of a value the process already holds.
//!
//! Some rows have no manual page to be read from, and list what their kind of call is known to
//! answer: the device calls (`os.nvme_*`, `os.iommufd_*`, `os.dfl_*`, `os.pagemap_scan*`), and
//! `net`'s netlink, ethtool and clock calls (`net.rtnl_getlink`, `net.ethtool_*`, `net.rdma_*`,
//! `net.dcb_get`, `net.phc_*`). `dlopen(3)` names no code: `loader.open` and `loader.open_set` list
//! those of the file the linker could not open or map, which its failure's text carries. `getaddrinfo(3)` answers
//! codes of its own, not `errno`'s, so `net.resolve_by`, `net.resolve_start` and `net.resolve` list none. The loader's lookups and the
//! environment's reads have no failure to be answered with.

use core::num::NonZeroI32;

use super::typed_call::{CallFacts, Code};

const fn code(name: &'static str, n: i32) -> Code {
    match NonZeroI32::new(n) {
        Some(n) => (name, n),
        None => panic!("a failure's code is not 0"),
    }
}

const EPERM: Code = code("EPERM", 1);
const ENOENT: Code = code("ENOENT", 2);
const ESRCH: Code = code("ESRCH", 3);
const EINTR: Code = code("EINTR", 4);
const EIO: Code = code("EIO", 5);
const ENXIO: Code = code("ENXIO", 6);
const E2BIG: Code = code("E2BIG", 7);
const ENOEXEC: Code = code("ENOEXEC", 8);
const EBADF: Code = code("EBADF", 9);
const ECHILD: Code = code("ECHILD", 10);
const EAGAIN: Code = code("EAGAIN", 11);
const ENOMEM: Code = code("ENOMEM", 12);
const EACCES: Code = code("EACCES", 13);
const EFAULT: Code = code("EFAULT", 14);
const EBUSY: Code = code("EBUSY", 16);
const EEXIST: Code = code("EEXIST", 17);
const EXDEV: Code = code("EXDEV", 18);
const ENODEV: Code = code("ENODEV", 19);
const ENOTDIR: Code = code("ENOTDIR", 20);
const EISDIR: Code = code("EISDIR", 21);
const EINVAL: Code = code("EINVAL", 22);
const ENFILE: Code = code("ENFILE", 23);
const EMFILE: Code = code("EMFILE", 24);
const ENOTTY: Code = code("ENOTTY", 25);
const ETXTBSY: Code = code("ETXTBSY", 26);
const EFBIG: Code = code("EFBIG", 27);
const ENOSPC: Code = code("ENOSPC", 28);
const ESPIPE: Code = code("ESPIPE", 29);
const EROFS: Code = code("EROFS", 30);
const EMLINK: Code = code("EMLINK", 31);
const EPIPE: Code = code("EPIPE", 32);
const ERANGE: Code = code("ERANGE", 34);
const ENAMETOOLONG: Code = code("ENAMETOOLONG", 36);
const ENOLCK: Code = code("ENOLCK", 37);
const ENOSYS: Code = code("ENOSYS", 38);
const ENOTEMPTY: Code = code("ENOTEMPTY", 39);
const ELOOP: Code = code("ELOOP", 40);
const ENODATA: Code = code("ENODATA", 61);
const EPROTO: Code = code("EPROTO", 71);
const EOVERFLOW: Code = code("EOVERFLOW", 75);
const EBADFD: Code = code("EBADFD", 77);
const ELIBBAD: Code = code("ELIBBAD", 80);
const ENOTSOCK: Code = code("ENOTSOCK", 88);
const EDESTADDRREQ: Code = code("EDESTADDRREQ", 89);
const EMSGSIZE: Code = code("EMSGSIZE", 90);
const EPROTOTYPE: Code = code("EPROTOTYPE", 91);
const ENOPROTOOPT: Code = code("ENOPROTOOPT", 92);
const EOPNOTSUPP: Code = code("EOPNOTSUPP", 95);
const EAFNOSUPPORT: Code = code("EAFNOSUPPORT", 97);
const EADDRINUSE: Code = code("EADDRINUSE", 98);
const EADDRNOTAVAIL: Code = code("EADDRNOTAVAIL", 99);
const ENETDOWN: Code = code("ENETDOWN", 100);
const ENETUNREACH: Code = code("ENETUNREACH", 101);
const ECONNABORTED: Code = code("ECONNABORTED", 103);
const ECONNRESET: Code = code("ECONNRESET", 104);
const ENOBUFS: Code = code("ENOBUFS", 105);
const ENOTCONN: Code = code("ENOTCONN", 107);
const ETOOMANYREFS: Code = code("ETOOMANYREFS", 109);
const ETIMEDOUT: Code = code("ETIMEDOUT", 110);
const ECONNREFUSED: Code = code("ECONNREFUSED", 111);
const EHOSTUNREACH: Code = code("EHOSTUNREACH", 113);
const ESTALE: Code = code("ESTALE", 116);
const EDQUOT: Code = code("EDQUOT", 122);
const EHWPOISON: Code = code("EHWPOISON", 133);

const fn row(codes: &'static [Code], may_wait: bool, moves_ownership: bool, scheduling_point: bool) -> CallFacts {
    CallFacts {
        codes,
        may_wait,
        moves_ownership,
        scheduling_point,
    }
}
const POINT: bool = true;
const WAITS: bool = true;
const OWNS: bool = true;

/// What each path call of `fs` may answer, from its manual page: without `EFAULT` and `EBADF`, which
/// no safe call can cause, and without `EINTR` where `std::fs` tries again.
const OPEN: &[Code] = &[
    ENOENT,
    EACCES,
    EPERM,
    EEXIST,
    EISDIR,
    ENOTDIR,
    ELOOP,
    ENAMETOOLONG,
    EMFILE,
    ENFILE,
    ENOMEM,
    ENOSPC,
    EDQUOT,
    EROFS,
    ETXTBSY,
    EBUSY,
    EINVAL,
    ENXIO,
    ENODEV,
    EOPNOTSUPP,
    EOVERFLOW,
    EIO,
];
const READ_PATH: &[Code] = &[ENOENT, EACCES, EISDIR, ENOTDIR, ELOOP, ENAMETOOLONG, EMFILE, ENFILE, ENOMEM, EINVAL, ENXIO, ENODEV, EOVERFLOW, EIO];
const WRITE_PATH: &[Code] = &[
    ENOENT,
    EACCES,
    EPERM,
    EISDIR,
    ENOTDIR,
    ELOOP,
    ENAMETOOLONG,
    EMFILE,
    ENFILE,
    ENOMEM,
    EFBIG,
    ENOSPC,
    EDQUOT,
    EROFS,
    ETXTBSY,
    EINVAL,
    ENXIO,
    ENODEV,
    EOVERFLOW,
    EIO,
];
const STAT: &[Code] = &[ENOENT, EACCES, ENOTDIR, ELOOP, ENAMETOOLONG, ENOMEM, EOVERFLOW, EIO];
const RENAME: &[Code] = &[
    ENOENT,
    EACCES,
    EPERM,
    EBUSY,
    EEXIST,
    ENOTEMPTY,
    EISDIR,
    ENOTDIR,
    ELOOP,
    ENAMETOOLONG,
    EMLINK,
    EXDEV,
    EINVAL,
    ENOMEM,
    ENOSPC,
    EDQUOT,
    EROFS,
    EIO,
];
const LINK: &[Code] = &[ENOENT, EACCES, EPERM, EEXIST, ENOTDIR, ELOOP, ENAMETOOLONG, EMLINK, EXDEV, ENOMEM, ENOSPC, EDQUOT, EROFS, EIO];

/// What the accepts, connects, sends and receives of `net` may answer, from `accept(2)`,
/// `connect(2)`, `socket(2)`, `send(2)`, `recv(2)`, `ip(7)`, `tcp(7)` and `unix(7)`: a `_by` form
/// answers what its plain call may, its wait adding nothing.
const ACCEPT: &[Code] = &[ECONNABORTED, EPROTO, EPERM, ENETUNREACH, EHOSTUNREACH, EMFILE, ENFILE, ENOBUFS, ENOMEM, EINVAL];
const TCP_CONNECT: &[Code] = &[
    ECONNREFUSED,
    ETIMEDOUT,
    ENETUNREACH,
    EHOSTUNREACH,
    EADDRINUSE,
    EADDRNOTAVAIL,
    EACCES,
    EPERM,
    EAGAIN,
    EMFILE,
    ENFILE,
    ENOBUFS,
    ENOMEM,
    EINVAL,
];
const UNIX_CONNECT: &[Code] = &[ECONNREFUSED, ENOENT, EACCES, EPERM, ENOTDIR, ELOOP, EPROTOTYPE, EMFILE, ENFILE, ENOBUFS, ENOMEM, EINVAL];
const SEND: &[Code] = &[
    EPIPE,
    ECONNRESET,
    EMSGSIZE,
    EACCES,
    EPERM,
    ENETUNREACH,
    EHOSTUNREACH,
    ENOTCONN,
    EDESTADDRREQ,
    ENOBUFS,
    ENOMEM,
    EINTR,
    EINVAL,
];
/// A devmem send: a send's errors, a route through another card's interface, and a range past the
/// dma-buf's end.
const SEND_DEVMEM: &[Code] = &[EPIPE, ECONNRESET, ENOTCONN, ENOBUFS, ENOMEM, EINTR, EINVAL, ENODEV, EFAULT];
const RECV: &[Code] = &[ECONNREFUSED, ECONNRESET, ETIMEDOUT, EHOSTUNREACH, ENOTCONN, ENOMEM, EINTR, EINVAL];
const SEND_FDS: &[Code] = &[EPIPE, ECONNRESET, EMSGSIZE, ENOTCONN, ETOOMANYREFS, ENOBUFS, ENOMEM, EINTR, EINVAL];
const RECV_FDS: &[Code] = &[ECONNRESET, ENOTCONN, ENOMEM, EINTR, EINVAL];

/// `fsync(2)`.
const FSYNC: &[Code] = &[EIO, ENOSPC, EDQUOT, EROFS, EINVAL, EINTR];
/// `pread(2)`: what `read(2)` and `lseek(2)` list.
const PREAD: &[Code] = &[EIO, EINTR, EINVAL, EISDIR, EAGAIN, EOVERFLOW, ESPIPE];
/// `preadv2(2)`: [`PREAD`], and a flag the file does not take.
const PREADV2: &[Code] = &[EIO, EINTR, EINVAL, EISDIR, EAGAIN, EOVERFLOW, ESPIPE, EOPNOTSUPP];
/// `pwrite(2)`: what `write(2)` and `lseek(2)` list.
const PWRITE: &[Code] = &[EIO, ENOSPC, EDQUOT, EFBIG, EINTR, EINVAL, EPERM, EAGAIN, EOVERFLOW, ESPIPE];
/// `pwritev2(2)`: [`PWRITE`], and a flag the file does not take.
const PWRITEV2: &[Code] = &[EIO, ENOSPC, EDQUOT, EFBIG, EINTR, EINVAL, EPERM, EAGAIN, EOVERFLOW, ESPIPE, EOPNOTSUPP];
/// `mmap(2)` of memory no file backs, at an address the kernel picks.
const MMAP: &[Code] = &[ENOMEM, EINVAL, EAGAIN, ENFILE, EPERM];
/// `mmap(2)` at a given address, which may be taken.
const MMAP_AT: &[Code] = &[ENOMEM, EINVAL, EAGAIN, ENFILE, EPERM, EEXIST];
/// `munmap(2)`.
const MUNMAP: &[Code] = &[EINVAL, ENOMEM];
/// `madvise(2)`, for advice with no failure of its own.
const MADVISE: &[Code] = &[EINVAL, ENOMEM, EAGAIN];
/// `mlock(2)` and `mlock2(2)`.
const MLOCK: &[Code] = &[EAGAIN, EINVAL, ENOMEM, EPERM];
/// `munlock(2)`.
const MUNLOCK: &[Code] = &[EAGAIN, EINVAL, ENOMEM];
/// `mincore(2)`.
const MINCORE: &[Code] = &[EAGAIN, EINVAL, ENOMEM];
/// `ioctl(PAGEMAP_SCAN)`, which has no page.
const PAGEMAP_SCAN: &[Code] = &[EINVAL, ENOMEM, EPERM, EMFILE, ENFILE];
/// A device or netlink question asked through a descriptor the call opens for it.
const OWN_DESCRIPTOR: &[Code] = &[EOPNOTSUPP, ENODEV, EPERM, EINVAL, EMFILE, ENFILE];
/// `kill(2)`, and the calls that list the same three: `pidfd_send_signal(2)`,
/// `sched_setaffinity(2)`, `sched_setscheduler(2)`.
const KILL: &[Code] = &[EINVAL, EPERM, ESRCH];
/// `socket(2)`.
const SOCKET: &[Code] = &[EACCES, EAFNOSUPPORT, EMFILE, ENFILE, ENOBUFS, ENOMEM];
/// `socket(2)`, then `bind(2)` to an internet address and `listen(2)`.
const INET_BIND: &[Code] = &[EACCES, EAFNOSUPPORT, EMFILE, ENFILE, ENOBUFS, ENOMEM, EADDRINUSE, EADDRNOTAVAIL];
/// `socket(2)`, then `bind(2)` to a path and `listen(2)`.
const UNIX_BIND: &[Code] = &[EACCES, EAFNOSUPPORT, EMFILE, ENFILE, ENOBUFS, ENOMEM, EADDRINUSE, ENOENT, ENOTDIR, ELOOP, ENAMETOOLONG, EROFS];
/// `execve(2)`, with what `pipe2(2)` and `clone(2)` add before it.
const SPAWN: &[Code] = &[
    ENOENT,
    EACCES,
    EPERM,
    E2BIG,
    ENOEXEC,
    ENOTDIR,
    EISDIR,
    ELOOP,
    ENAMETOOLONG,
    ETXTBSY,
    ELIBBAD,
    EINVAL,
    EIO,
    EAGAIN,
    ENOMEM,
    EMFILE,
    ENFILE,
    // A child the kernel reaped before its PID was read: the `SIGCHLD` disposition changed under
    // the start.
    ESRCH,
];

pub(super) const ROWS: &[(&str, CallFacts)] = &[
    ("clock.now", row(&[], false, false, POINT)),
    ("clock.sleep_by", row(&[], WAITS, false, POINT)),
    ("clock.sleep_by_async", row(&[], WAITS, false, POINT)),
    ("clock.at_monotonic", row(&[], false, false, POINT)),
    ("clock.ticks", row(&[], false, false, POINT)),
    ("clock.ticks_ordered", row(&[], false, false, POINT)),
    ("clock.tick_rate", row(&[EOPNOTSUPP], false, false, false)),
    ("fs.open", row(OPEN, false, OWNS, false)),
    ("fs.read", row(READ_PATH, false, false, false)),
    ("fs.read_to_string", row(READ_PATH, false, false, false)),
    ("fs.write", row(WRITE_PATH, false, false, false)),
    ("fs.read_dir", row(&[ENOENT, EACCES, ENOTDIR, ELOOP, ENAMETOOLONG, EMFILE, ENFILE, ENOMEM, EIO], false, false, false)),
    ("fs.metadata", row(STAT, false, false, false)),
    ("fs.statfs", row(&[ENOENT, EACCES, ENOTDIR, ELOOP, ENAMETOOLONG, EINTR, ENOMEM, EOVERFLOW, EIO], false, false, false)),
    ("fs.sync_all", row(FSYNC, WAITS, false, false)),
    ("fs.sync_data", row(FSYNC, WAITS, false, false)),
    (
        "fs.create_dir_all",
        row(
            &[ENOENT, EACCES, EPERM, EEXIST, ENOTDIR, ELOOP, ENAMETOOLONG, EMLINK, EINVAL, ENOMEM, ENOSPC, EDQUOT, EROFS, EIO],
            false,
            false,
            false,
        ),
    ),
    (
        "fs.remove_file",
        row(&[ENOENT, EACCES, EPERM, EBUSY, EISDIR, ENOTDIR, ELOOP, ENAMETOOLONG, ENOMEM, EROFS, EIO], false, false, false),
    ),
    ("fs.rename", row(RENAME, false, false, false)),
    ("fs.read_link", row(&[ENOENT, EACCES, EINVAL, ENOTDIR, ELOOP, ENAMETOOLONG, ENOMEM, EIO], false, false, false)),
    ("fs.symlink_metadata", row(STAT, false, false, false)),
    ("fs.hard_link", row(LINK, false, false, false)),
    (
        "fs.remove_dir",
        row(
            &[ENOENT, EACCES, EPERM, EBUSY, ENOTDIR, ENOTEMPTY, ELOOP, ENAMETOOLONG, EINVAL, ENOMEM, EROFS, EIO],
            false,
            false,
            false,
        ),
    ),
    (
        "fs.open_dir",
        row(&[ENOENT, EACCES, ENOTDIR, ELOOP, ENAMETOOLONG, EMFILE, ENFILE, ENOMEM, EINTR, EIO], false, OWNS, false),
    ),
    ("fs.open_at", row(OPEN, false, OWNS, false)),
    ("fs.link_at", row(LINK, false, false, false)),
    (
        "fs.unlink_at",
        row(
            &[ENOENT, EACCES, EPERM, EBUSY, EISDIR, ENOTDIR, ENOTEMPTY, ELOOP, ENAMETOOLONG, EINVAL, ENOMEM, EROFS, EIO],
            false,
            false,
            false,
        ),
    ),
    ("fs.stat_at", row(&[ENOENT, EACCES, ENOTDIR, ELOOP, ENAMETOOLONG, ENOMEM, EINVAL, EOVERFLOW, EIO], false, false, false)),
    ("fs.read_at", row(PREAD, false, false, false)),
    ("fs.write_at", row(PWRITE, false, false, false)),
    ("fs.read_at_with", row(PREADV2, false, false, false)),
    ("fs.write_at_with", row(PWRITEV2, false, false, false)),
    ("fs.rename_at", row(RENAME, false, false, false)),
    ("fs.file_flags", row(&[ENOTTY, EOPNOTSUPP], false, false, false)),
    ("fs.encryption_policy", row(&[ENOTTY, EOPNOTSUPP, EINVAL, EOVERFLOW], false, false, false)),
    ("fs.encryption_key_status", row(&[ENOTTY, EOPNOTSUPP, EINVAL], false, false, false)),
    ("fs.set_times", row(&[EACCES, EPERM, EROFS, EINVAL], false, false, false)),
    ("fs.sync_file_range", row(&[EINVAL, EIO, ENOMEM, ENOSPC, ESPIPE], WAITS, false, false)),
    ("fs.fstat", row(&[ENOMEM, EOVERFLOW], false, false, false)),
    ("fs.fstatfs", row(&[EINTR, EIO, ENOMEM, EOVERFLOW], false, false, false)),
    ("fs.statx", row(&[EINVAL, ENOMEM], false, false, false)),
    ("fs.set_len", row(&[EFBIG, EINTR, EINVAL, EIO, EPERM, ETXTBSY], false, false, false)),
    (
        "fs.fallocate",
        row(&[EFBIG, EINTR, EINVAL, EIO, ENODEV, ENOSPC, EOPNOTSUPP, EPERM, ESPIPE, ETXTBSY], false, false, false),
    ),
    ("fs.xattr_get", row(&[ENODATA, ERANGE, E2BIG, EOPNOTSUPP, EACCES, EIO], false, false, false)),
    ("fs.xattr_set", row(&[ENODATA, EEXIST, ERANGE, ENOSPC, EDQUOT, EPERM, EOPNOTSUPP, EACCES, EIO], false, false, false)),
    ("fs.flock", row(&[EAGAIN, EINTR, EINVAL, ENOLCK], WAITS, false, POINT)),
    ("fs.ofd_lock", row(&[EAGAIN, EINTR, EINVAL, ENOLCK], false, false, POINT)),
    ("fs.ofd_query", row(&[EINTR, EINVAL, ENOLCK], false, false, false)),
    (
        "fs.open_by_handle_at",
        row(
            &[ESTALE, EPERM, EACCES, EISDIR, ELOOP, EMFILE, ENFILE, ENOMEM, EROFS, ETXTBSY, EINVAL, ENXIO, EOVERFLOW, EINTR, EIO],
            false,
            OWNS,
            false,
        ),
    ),
    ("random.fill", row(&[EAGAIN], false, false, false)),
    ("random.next_u64", row(&[EAGAIN], false, false, false)),
    ("random.stream", row(&[EAGAIN], false, OWNS, false)),
    ("threads.spawn", row(&[EAGAIN, ENOMEM], false, OWNS, POINT)),
    ("threads.join", row(&[EMFILE, ENFILE, ENOMEM], false, OWNS, POINT)),
    ("threads.join_by", row(&[EMFILE, ENOMEM], WAITS, OWNS, POINT)),
    ("threads.park_by", row(&[], WAITS, false, POINT)),
    ("threads.unpark", row(&[], false, false, POINT)),
    ("threads.yield_now", row(&[], false, false, POINT)),
    ("threads.lock", row(&[], false, OWNS, POINT)),
    ("threads.lock_by", row(&[], WAITS, OWNS, POINT)),
    ("threads.condvar_wait_by", row(&[], WAITS, OWNS, POINT)),
    ("threads.condvar_notify_one", row(&[], false, false, POINT)),
    ("threads.condvar_notify_all", row(&[], false, false, POINT)),
    ("threads.barrier_wait_by", row(&[], WAITS, false, POINT)),
    ("shm.create", row(&[EACCES, EEXIST, EINVAL, EMFILE, ENFILE, ENAMETOOLONG, ENOMEM, EPERM], false, OWNS, false)),
    ("shm.open", row(&[ENOENT, EACCES, EINVAL, EMFILE, ENFILE, ENAMETOOLONG, ENOMEM], false, OWNS, false)),
    ("shm.unlink", row(&[ENOENT, EACCES, ENAMETOOLONG], false, false, false)),
    ("env.args_os", row(&[], false, false, false)),
    ("env.var", row(&[], false, false, false)),
    ("env.var_os", row(&[], false, false, false)),
    ("env.vars", row(&[], false, false, false)),
    ("env.temp_dir", row(&[], false, false, false)),
    ("env.current_dir", row(&[ENOENT, EACCES, ENOMEM], false, false, false)),
    ("os.mmap_anon", row(MMAP, false, OWNS, false)),
    ("os.mmap_anon_at", row(MMAP_AT, false, OWNS, false)),
    ("os.mmap_file", row(&[ENOMEM, EINVAL, EAGAIN, ENFILE, EPERM, EACCES, ENODEV], false, OWNS, false)),
    ("os.munmap", row(MUNMAP, false, OWNS, false)),
    ("os.munmap_adjacent", row(MUNMAP, false, OWNS, false)),
    ("os.mmap_fixed", row(MMAP_AT, false, OWNS, false)),
    ("os.mprotect", row(&[EACCES, EINVAL, ENOMEM], false, false, false)),
    ("os.msync", row(&[EBUSY, EINVAL, ENOMEM], WAITS, false, false)),
    ("os.mseal", row(&[EINVAL, ENOMEM], false, false, false)),
    ("os.madvise", row(&[EINVAL, ENOMEM, EAGAIN, EACCES, EBADF, EIO], false, false, false)),
    ("os.madvise_populate", row(&[EINVAL, ENOMEM, EAGAIN, EFAULT, EHWPOISON], false, false, false)),
    ("os.madvise_hugepage", row(MADVISE, false, false, false)),
    ("os.madvise_collapse", row(&[EINVAL, ENOMEM, EAGAIN, EBUSY], false, false, false)),
    ("os.madvise_guard_install", row(MADVISE, false, false, false)),
    ("os.process_madvise", row(&[EINVAL, ENOMEM, EPERM, ESRCH, EAGAIN, EBADF, EIO, EBUSY], false, false, false)),
    ("os.mincore", row(MINCORE, false, false, false)),
    ("os.mlock_stack", row(MLOCK, false, false, false)),
    ("os.munlock_stack", row(MUNLOCK, false, false, false)),
    ("os.mincore_stack", row(MINCORE, false, false, false)),
    ("os.pagemap_scan", row(PAGEMAP_SCAN, false, false, false)),
    ("os.pagemap_scan_addresses", row(PAGEMAP_SCAN, false, false, false)),
    ("os.procmap_query", row(&[EACCES, ENOENT, EMFILE, ENFILE, ENOMEM], false, false, false)),
    ("os.mlock", row(MLOCK, false, false, false)),
    ("os.mlock2", row(MLOCK, false, false, false)),
    ("os.munlock", row(MUNLOCK, false, false, false)),
    ("os.mlockall", row(&[EINVAL, ENOMEM, EPERM], false, false, false)),
    ("os.munlockall", row(&[], false, false, false)),
    ("os.mbind", row(&[EINVAL, EIO, ENOMEM, EPERM], false, false, false)),
    ("os.set_mempolicy", row(&[EINVAL, ENOMEM], false, false, false)),
    ("os.get_mempolicy", row(&[EINVAL], false, false, false)),
    ("os.move_pages", row(&[E2BIG, EACCES, EINVAL, ENODEV, EPERM, ESRCH], false, false, false)),
    ("os.memfd_create", row(&[EINVAL, EMFILE, ENFILE, ENOMEM, EPERM], false, OWNS, false)),
    ("os.add_seals", row(&[EINVAL, EPERM, EBUSY], false, false, false)),
    ("os.get_seals", row(&[EINVAL], false, false, false)),
    ("os.memfd_secret", row(&[EINVAL, EMFILE, ENFILE, ENOMEM, ENOSYS], false, OWNS, false)),
    // `EINVAL` past the `udmabuf` module's `size_limit_mb` (64 MiB by default; root's to change):
    // measured on 7.0, with every other code here, unprivileged.
    ("os.udmabuf_create", row(&[EACCES, ENOENT, EINVAL, EBADFD, ENOMEM, EMFILE, ENFILE], false, OWNS, false)),
    ("os.udmabuf_create_list", row(&[EACCES, ENOENT, EINVAL, EBADFD, ENOMEM, EMFILE, ENFILE], false, OWNS, false)),
    ("os.udmabuf_limits", row(&[EACCES, ENOENT, EMFILE, ENFILE, ENOMEM], false, false, false)),
    // The dma-buf calls first check the descriptor is a dma-buf (`EINVAL` when not).
    ("os.dma_buf_sync_start", row(&[EINVAL, EINTR], WAITS, false, false)),
    ("os.dma_buf_sync_end", row(&[EINVAL], false, false, false)),
    ("os.dma_buf_export_sync_file", row(&[EINVAL, EMFILE, ENFILE, ENOMEM], false, OWNS, false)),
    ("os.dma_buf_import_sync_file", row(&[EINVAL, ENOMEM], false, false, false)),
    ("os.descriptor_kind", row(&[EBADF, ENOENT, EACCES, EINVAL, ENOMEM, ENAMETOOLONG], false, false, false)),
    ("os.dma_buf_info", row(&[EINVAL, EACCES, ENOENT, EMFILE, ENFILE, ENOMEM], false, false, false)),
    ("os.sync_file_merge", row(&[EINVAL, EMFILE, ENFILE, ENOMEM], false, OWNS, false)),
    ("os.sync_file_info", row(&[EINVAL, ENOMEM], false, false, false)),
    ("os.syncobj_create", row(&[ENOENT, EACCES, EINVAL, ENODEV, EOPNOTSUPP, EMFILE, ENFILE, ENOMEM], false, OWNS, false)),
    ("os.syncobj_import", row(&[ENOENT, EACCES, EINVAL, ENODEV, EOPNOTSUPP, EMFILE, ENFILE, ENOMEM], false, OWNS, false)),
    ("os.syncobj_export", row(&[EINVAL, EMFILE, ENFILE, ENOMEM], false, OWNS, false)),
    ("os.syncobj_signal", row(&[EINVAL, ENOMEM, EOPNOTSUPP], false, false, false)),
    ("os.syncobj_query", row(&[EINVAL, EOPNOTSUPP], false, false, false)),
    ("os.syncobj_wait", row(&[EINVAL, ENOMEM, EOPNOTSUPP], false, false, false)),
    ("os.syncobj_wait_by", row(&[EINVAL, EINTR, ENOMEM, EOPNOTSUPP], WAITS, false, POINT)),
    ("os.syncobj_eventfd", row(&[EBADF, EINVAL, ENOENT, ENOMEM, EOPNOTSUPP], false, false, false)),
    ("os.syncobj_transfer", row(&[EINVAL, ENOENT, ENOMEM, EOPNOTSUPP, EMFILE, ENFILE], false, false, false)),
    ("os.syncobj_export_sync_file", row(&[EINVAL, EMFILE, ENFILE, ENOMEM], false, OWNS, false)),
    ("os.syncobj_import_sync_file", row(&[EINVAL, ENOENT, ENOMEM, EMFILE, ENFILE], false, false, false)),
    ("os.dup", row(&[EMFILE, ENOMEM], false, OWNS, false)),
    ("os.dup_cloexec", row(&[EMFILE, ENOMEM], false, OWNS, false)),
    ("os.dup_cloexec_from", row(&[EINVAL, EMFILE, ENOMEM], false, false, false)),
    ("os.adopt_fd", row(&[], false, false, false)),
    ("os.adopt_fd_number", row(&[], false, false, false)),
    ("os.fcntl_getfl", row(&[], false, false, false)),
    ("os.fcntl_setfl", row(&[EPERM, EMFILE, ENFILE], false, false, false)),
    ("os.fcntl_getfd", row(&[], false, false, false)),
    ("os.kcmp_file", row(&[EINVAL, EPERM, ESRCH], false, false, false)),
    ("os.kcmp_file_number", row(&[EBADF, EINVAL, EPERM, ESRCH], false, false, false)),
    ("os.eventfd", row(&[EINVAL, EMFILE, ENFILE, ENODEV, ENOMEM], false, OWNS, false)),
    ("os.eventfd_read", row(&[EINVAL, EIO], false, false, POINT)),
    ("os.eventfd_read_by", row(&[EINVAL, EIO, ENOMEM], WAITS, false, POINT)),
    ("os.eventfd_write", row(&[EINVAL, EMFILE, ENFILE], false, false, POINT)),
    ("os.eventfd_write_by", row(&[EINVAL, ENOMEM, EMFILE, ENFILE], WAITS, false, POINT)),
    ("os.clock_gettime", row(&[], false, false, false)),
    ("os.getpid", row(&[], false, false, false)),
    ("os.getppid", row(&[], false, false, false)),
    ("os.gettid", row(&[], false, false, false)),
    ("os.getpgrp", row(&[], false, false, false)),
    ("os.pidfd_open", row(&[EINVAL, EMFILE, ENFILE, ENODEV, ENOMEM, ESRCH], false, OWNS, false)),
    ("os.peer_pidfd", row(&[EBADF, EINVAL, EMFILE, ENFILE, ENODATA, ENOMEM, ENOTSOCK, ESRCH], false, OWNS, false)),
    ("os.process_identity", row(&[EBADF, ENOMEM], false, false, false)),
    ("os.self_identity", row(&[EMFILE, ENFILE, ENOMEM], false, false, false)),
    ("os.memory_pins", row(&[EACCES, EMFILE, ENFILE, ENOMEM], false, false, false)),
    ("os.getpgid", row(&[ESRCH], false, false, false)),
    ("os.setpgid", row(&[EACCES, EINVAL, EPERM, ESRCH], false, false, false)),
    ("os.process_exists", row(&[EINVAL], false, false, false)),
    ("os.prctl_set_pdeathsig", row(&[EINVAL], false, false, false)),
    ("os.prctl_set_name", row(&[], false, false, false)),
    ("os.prctl_set_memory_merge", row(&[EINVAL, ENOMEM], false, false, false)),
    ("os.prctl_get_memory_merge", row(&[EINVAL], false, false, false)),
    ("os.prctl_set_thp_disable", row(&[EINVAL], false, false, false)),
    ("os.prctl_get_thp_disable", row(&[EINVAL], false, false, false)),
    ("os.pthread_getattr_np", row(&[ENOMEM, EMFILE, ENFILE], false, false, false)),
    ("os.pthread_self", row(&[], false, false, false)),
    ("os.waitpid_wall", row(&[ECHILD, EINTR], false, OWNS, POINT)),
    ("os.waitpid_wall_by", row(&[ECHILD, EINTR, EMFILE, ENFILE], WAITS, OWNS, POINT)),
    ("os.uname", row(&[], false, false, false)),
    ("os.getrlimit", row(&[], false, false, false)),
    ("os.setrlimit", row(&[EINVAL, EPERM], false, false, false)),
    ("os.geteuid", row(&[], false, false, false)),
    ("os.getuid", row(&[], false, false, false)),
    ("os.capget", row(&[], false, false, false)),
    ("os.sched_setaffinity", row(KILL, false, false, false)),
    ("os.sched_getaffinity", row(&[EINVAL, ESRCH], false, false, false)),
    ("os.sched_setscheduler", row(KILL, false, false, false)),
    ("os.sched_getscheduler", row(&[EINVAL, ESRCH], false, false, false)),
    ("os.sched_getcpu", row(&[], false, false, false)),
    ("os.setpriority", row(&[EACCES, EPERM, ESRCH], false, false, false)),
    ("os.umask", row(&[ENOENT, EACCES, EMFILE, ENFILE, ENOMEM], false, false, false)),
    ("os.page_size", row(&[], false, false, false)),
    ("os.cpu_features", row(&[], false, false, false)),
    ("os.report_leak", row(&[], false, false, false)),
    ("os.futex_wait_by", row(&[], WAITS, false, POINT)),
    ("os.futex_wake", row(&[], false, false, POINT)),
    ("os.futex_wait_bitset_by", row(&[], WAITS, false, POINT)),
    ("os.futex_wake_bitset", row(&[], false, false, POINT)),
    ("os.spin_wait_by", row(&[], WAITS, false, POINT)),
    ("os.spin_wait64_by", row(&[], WAITS, false, POINT)),
    ("os.spin_until_by", row(&[], WAITS, false, POINT)),
    ("os.poll", row(&[EINVAL, ENOMEM], false, false, POINT)),
    ("os.poll_by", row(&[EINVAL, ENOMEM], WAITS, false, POINT)),
    ("os.poller_create", row(&[EINVAL, EMFILE, ENFILE, ENOMEM], false, OWNS, false)),
    ("os.poller_add", row(&[EEXIST, EINVAL, ELOOP, ENOMEM, ENOSPC, EPERM], false, false, false)),
    ("os.poller_modify", row(&[EINVAL, ENOENT, ENOMEM], false, false, false)),
    ("os.poller_delete", row(&[EINVAL, ENOENT, ENOMEM], false, false, false)),
    ("os.poller_wait", row(&[EINTR, EINVAL], false, false, POINT)),
    ("os.poller_wait_by", row(&[EINTR, EINVAL], WAITS, false, POINT)),
    ("os.ring_setup", row(&[EINVAL, EMFILE, ENFILE, ENOMEM, EPERM, ENXIO, EBUSY, EOPNOTSUPP], false, OWNS, false)),
    (
        "os.ring_setup_single_issuer",
        row(&[EINVAL, EMFILE, ENFILE, ENOMEM, EPERM, ENXIO, EBUSY, EOPNOTSUPP], false, OWNS, false),
    ),
    ("os.ring_setup_polled", row(&[EINVAL, EMFILE, ENFILE, ENOMEM, EPERM, ENXIO, EBUSY, EOPNOTSUPP], false, OWNS, false)),
    ("os.ring_register", row(&[EINVAL, EMFILE, ENFILE, ENOMEM, ENXIO], false, OWNS, false)),
    ("os.ring_unregister", row(&[EINVAL, ENXIO, EAGAIN, EBUSY], false, OWNS, false)),
    ("os.ring_register_buffer", row(&[EFAULT, EINVAL, ENFILE, ENOMEM, EOVERFLOW], false, OWNS, false)),
    ("os.ring_unregister_buffer", row(&[EBUSY, EINVAL, ENXIO], false, OWNS, false)),
    ("os.ring_recv_group", row(&[], false, OWNS, false)),
    ("os.ring_new_recv_group", row(&[EINVAL, ENOMEM, EEXIST], false, OWNS, false)),
    ("os.ring_take_slot", row(&[], false, OWNS, POINT)),
    ("os.ring_fill", row(&[], false, false, false)),
    ("os.ring_fill_at", row(&[], false, false, false)),
    ("os.ring_set_len", row(&[], false, false, false)),
    ("os.ring_slot_bytes_mut", row(&[], false, false, false)),
    (
        "os.ring_zcrx_register",
        row(&[EPERM, ENODEV, EOPNOTSUPP, EINVAL, EEXIST, EBUSY, ERANGE, EFAULT, ENOMEM], false, false, false),
    ),
    (
        "os.ring_zcrx_register_dma_buf",
        row(&[EPERM, ENODEV, EOPNOTSUPP, EINVAL, EEXIST, EBUSY, ERANGE, EFAULT, ENOMEM, EBADF], false, false, false),
    ),
    ("os.ring_zcrx_bytes", row(&[], false, false, false)),
    ("os.ring_zcrx_refill", row(&[], false, false, false)),
    ("os.ring_give_back", row(&[], false, OWNS, false)),
    ("os.ring_stats", row(&[], false, false, false)),
    ("os.ring_buffer_released", row(&[], false, false, false)),
    ("os.ring_released_buffers", row(&[], false, false, false)),
    ("os.ring_push", row(&[], false, OWNS, false)),
    ("os.ring_push_chain", row(&[], false, OWNS, false)),
    ("os.ring_push_or_submit", row(&[EAGAIN, EBUSY, EINVAL, ENXIO], false, OWNS, false)),
    ("os.ring_submit", row(&[EAGAIN, EBUSY, EINVAL, ENXIO], false, false, false)),
    ("os.ring_enter_by", row(&[EAGAIN, EBUSY, EINVAL, ENXIO], WAITS, false, POINT)),
    ("os.ring_close", row(&[EAGAIN, EBUSY, EINVAL, ENXIO], false, OWNS, false)),
    ("os.ring_close_by", row(&[EAGAIN, EBUSY, EINVAL, ENXIO], WAITS, OWNS, POINT)),
    ("os.ring_next", row(&[EAGAIN, EINVAL, ENXIO], false, OWNS, POINT)),
    ("os.nvme_identify", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL, ENOTTY], false, false, false)),
    ("os.nvme_namespace", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL, ENOTTY], false, false, false)),
    ("os.process_madvise_discard", row(&[EINVAL, ENOMEM, EPERM, ESRCH, EAGAIN, EACCES], false, false, false)),
    ("os.clone_vm", row(&[EAGAIN, ENOMEM, EINVAL], false, OWNS, false)),
    ("os.iommufd_option", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, false, false)),
    ("os.iommufd_iova_ranges", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL, ENOENT], false, false, false)),
    ("os.iommufd_map", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, OWNS, false)),
    ("os.iommufd_unmap", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL, ENOENT], false, OWNS, false)),
    ("os.dfl_port_dma_map", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, OWNS, false)),
    ("os.dfl_port_dma_unmap", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, OWNS, false)),
    ("os.vfio_map_dma", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, OWNS, false)),
    ("os.vfio_unmap_dma", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, OWNS, false)),
    ("os.iommufd_map_file", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, OWNS, false)),
    ("os.vfio_device_dma_buf", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL, EMFILE, ENFILE, ENOTTY], false, OWNS, false)),
    ("os.iommufd_ioas_alloc", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, OWNS, false)),
    ("os.vfio_bind_iommufd", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, OWNS, false)),
    ("os.vfio_attach_iommufd", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL, ENOENT], false, OWNS, false)),
    ("os.vfio_device_info", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, false, false)),
    ("os.vfio_region_info", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, false, false)),
    ("os.vfio_irq_info", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, false, false)),
    ("os.vfio_set_irqs", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, OWNS, false)),
    ("os.vfio_unmask_irqs", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL, ENOTTY], false, false, false)),
    ("os.vfio_device_reset", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL, ENOTTY], false, false, false)),
    ("os.dfl_port_info", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, false, false)),
    ("os.dfl_port_region_info", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, false, false)),
    ("os.dfl_port_reset", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL, ETIMEDOUT], false, false, false)),
    ("os.dfl_port_set_irqs", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, OWNS, false)),
    ("os.dfl_fme_port_pr", row(&[ENODEV, EIO, ENOMEM, EBUSY, EINVAL], false, false, false)),
    ("os.mmio_read32", row(&[], false, false, POINT)),
    ("os.mmio_read64", row(&[], false, false, POINT)),
    ("os.mmio_write32", row(&[], false, false, POINT)),
    ("os.mmio_write64", row(&[], false, false, POINT)),
    ("loader.in_process", row(&[], false, false, false)),
    ("loader.main_program", row(&[], false, false, false)),
    ("loader.symbol", row(&[], false, false, false)),
    ("loader.versioned_symbol", row(&[], false, false, false)),
    ("loader.global_symbol", row(&[], false, false, false)),
    ("loader.global_versioned_symbol", row(&[], false, false, false)),
    ("loader.object_of", row(&[], false, false, false)),
    ("loader.object_at", row(&[], false, false, false)),
    ("loader.is_undefined_at", row(&[], false, false, false)),
    ("loader.file_of", row(&[], false, false, false)),
    ("loader.mapped_file_at", row(&[], false, false, false)),
    ("loader.symbol_at", row(&[], false, false, false)),
    ("loader.link_map", row(&[], false, false, false)),
    ("loader.open", row(&[ENOENT, EACCES, ENOMEM, EMFILE, ENFILE], false, OWNS, false)),
    ("loader.open_set", row(&[ENOENT, EACCES, ENOMEM, EMFILE, ENFILE], false, OWNS, false)),
    ("net.resolve_by", row(&[], WAITS, false, POINT)),
    ("net.resolve_start", row(&[], false, OWNS, false)),
    ("net.resolve", row(&[], false, false, false)),
    ("net.stats", row(&[], false, false, false)),
    ("net.interfaces", row(&[EMFILE, ENFILE, ENOBUFS, ENOMEM], false, false, false)),
    ("net.if_nametoindex", row(&[ENODEV, EMFILE, ENFILE], false, false, false)),
    ("net.rtnl_getlink", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.ethtool_drvinfo", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.ethtool_channels", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.ethtool_ring_sizes", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.ethtool_ts_info", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.rdma_sys_get", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.rdma_dev_get", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.netdev_queue_get", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.netdev_queues", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.dcb_get", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.xdp_features", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.ethtool_rings", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.ethtool_features", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.devlink_ports", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.devlink_eswitch_mode", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.devlink_info", row(OWN_DESCRIPTOR, false, false, false)),
    ("net.phc_open", row(OWN_DESCRIPTOR, false, OWNS, false)),
    ("net.phc_gettime", row(&[EOPNOTSUPP, ENODEV, EPERM, EINVAL], false, false, false)),
    ("net.phc_offset", row(&[EOPNOTSUPP, ENODEV, EPERM, EINVAL], false, false, false)),
    ("net.tcp_socket", row(SOCKET, false, OWNS, false)),
    ("net.tcp_listen", row(INET_BIND, false, OWNS, false)),
    ("net.tcp_accept", row(ACCEPT, false, OWNS, POINT)),
    ("net.tcp_accept_by", row(ACCEPT, WAITS, OWNS, POINT)),
    ("net.tcp_connect_start", row(TCP_CONNECT, false, OWNS, false)),
    ("net.tcp_connect_by", row(TCP_CONNECT, WAITS, OWNS, POINT)),
    ("net.udp_bind", row(INET_BIND, false, OWNS, false)),
    ("net.udp_connect", row(&[ENETUNREACH, EADDRNOTAVAIL, EAFNOSUPPORT, EAGAIN, EACCES, EPERM], false, false, false)),
    ("net.unix_stream_listen", row(UNIX_BIND, false, OWNS, false)),
    ("net.unix_stream_accept", row(ACCEPT, false, OWNS, POINT)),
    ("net.unix_stream_accept_by", row(ACCEPT, WAITS, OWNS, POINT)),
    ("net.unix_stream_connect", row(UNIX_CONNECT, false, OWNS, POINT)),
    ("net.unix_stream_connect_by", row(UNIX_CONNECT, WAITS, OWNS, POINT)),
    ("net.unix_stream_pair", row(&[EMFILE, ENFILE], false, OWNS, false)),
    ("net.unix_seqpacket_listen", row(UNIX_BIND, false, OWNS, false)),
    ("net.unix_seqpacket_accept", row(ACCEPT, false, OWNS, POINT)),
    ("net.unix_seqpacket_accept_by", row(ACCEPT, WAITS, OWNS, POINT)),
    ("net.unix_seqpacket_connect", row(UNIX_CONNECT, false, OWNS, POINT)),
    ("net.unix_seqpacket_connect_by", row(UNIX_CONNECT, WAITS, OWNS, POINT)),
    ("net.unix_seqpacket_pair", row(&[EMFILE, ENFILE], false, OWNS, false)),
    ("net.send", row(SEND, false, false, POINT)),
    ("net.send_by", row(SEND, WAITS, false, POINT)),
    ("net.recv", row(RECV, false, false, POINT)),
    ("net.recv_by", row(RECV, WAITS, false, POINT)),
    ("net.send_to", row(SEND, false, false, POINT)),
    ("net.send_to_by", row(SEND, WAITS, false, POINT)),
    ("net.recv_from", row(RECV, false, false, POINT)),
    ("net.recv_from_by", row(RECV, WAITS, false, POINT)),
    ("net.send_msg", row(SEND, false, false, POINT)),
    ("net.send_msg_by", row(SEND, WAITS, false, POINT)),
    ("net.recv_msg", row(RECV, false, false, POINT)),
    ("net.recv_msg_by", row(RECV, WAITS, false, POINT)),
    ("net.send_batch", row(SEND, false, false, POINT)),
    ("net.send_batch_by", row(SEND, WAITS, false, POINT)),
    ("net.recv_batch", row(RECV, false, false, POINT)),
    ("net.recv_batch_by", row(RECV, WAITS, false, POINT)),
    ("net.send_fds", row(SEND_FDS, false, false, POINT)),
    ("net.send_fds_by", row(SEND_FDS, WAITS, false, POINT)),
    ("net.recv_fds", row(RECV_FDS, false, OWNS, POINT)),
    ("net.recv_fds_by", row(RECV_FDS, WAITS, OWNS, POINT)),
    ("net.unix_stream_send_fds", row(SEND_FDS, false, false, POINT)),
    ("net.unix_stream_send_fds_by", row(SEND_FDS, WAITS, false, POINT)),
    ("net.unix_stream_recv_fds", row(RECV_FDS, false, OWNS, POINT)),
    ("net.unix_stream_recv_fds_by", row(RECV_FDS, WAITS, OWNS, POINT)),
    ("net.received_socket", row(&[ENOTSOCK], false, OWNS, false)),
    ("net.socket_of", row(&[ENOTSOCK], false, false, false)),
    ("net.recv_errqueue", row(RECV, false, false, POINT)),
    ("net.recv_errqueue_by", row(RECV, WAITS, false, POINT)),
    ("net.setsockopt", row(&[EINVAL, ENOPROTOOPT, EPERM, ENODEV, ENOBUFS, EADDRINUSE, EADDRNOTAVAIL], false, false, false)),
    ("net.sock_info", row(&[EINVAL, ENOPROTOOPT], false, false, false)),
    ("net.local_addr", row(&[ENOBUFS], false, false, false)),
    ("net.peer_credentials", row(&[ENODATA], false, false, false)),
    ("net.peer_addr", row(&[ENOTCONN, ENOBUFS], false, false, false)),
    ("net.take_error", row(&[], false, false, false)),
    ("net.shutdown", row(&[ENOTCONN], false, false, false)),
    ("net.poll", row(&[ENOMEM], false, false, POINT)),
    ("net.xdp_umem", row(&[EPERM, EINVAL, ENOMEM, ENOBUFS, EMFILE, ENFILE], false, OWNS, false)),
    (
        "net.devmem_bind_rx",
        row(&[EPERM, ENODEV, EOPNOTSUPP, EINVAL, ERANGE, EEXIST, EBUSY, EBADF, ENOMEM, EMFILE, ENFILE], false, OWNS, false),
    ),
    ("net.devmem_bind_tx", row(&[ENODEV, EOPNOTSUPP, EINVAL, EBADF, ENOMEM, EMFILE, ENFILE], false, OWNS, false)),
    ("net.send_devmem", row(SEND_DEVMEM, false, false, POINT)),
    ("net.recv_devmem", row(RECV, false, false, POINT)),
    ("net.devmem_dontneed", row(&[EINVAL, ENOMEM], false, false, false)),
    ("net.xdp_umem_over", row(&[EPERM, EINVAL, EFAULT, ENOMEM, ENOBUFS, EMFILE, ENFILE], false, OWNS, false)),
    ("net.xdp_umem_over_raw", row(&[EPERM, EINVAL, EFAULT, ENOMEM, ENOBUFS, EMFILE, ENFILE], false, OWNS, false)),
    ("net.xdp_bind", row(&[EBUSY, ENODEV, EOPNOTSUPP, EINVAL, ENOMEM, EPERM, EMFILE, ENFILE], false, OWNS, false)),
    // Zero-copy with no program attached: `ENETDOWN` on mlx5, `EINVAL` on ice.
    ("net.xdp_kick_tx", row(&[EBUSY, ENETDOWN, EINVAL, ENOBUFS, ENXIO], false, false, POINT)),
    ("net.xdp_kick_rx", row(&[ENETDOWN, ENOBUFS, ENXIO, EINVAL], false, false, POINT)),
    ("net.xdp_statistics", row(&[EINVAL, ENOPROTOOPT, EOPNOTSUPP], false, false, false)),
    ("net.xdp_options", row(&[EINVAL, ENOPROTOOPT, EOPNOTSUPP], false, false, false)),
    ("net.poll_by", row(&[ENOMEM], WAITS, false, POINT)),
    ("processes.spawn", row(SPAWN, false, OWNS, false)),
    ("processes.wait", row(&[ECHILD], false, OWNS, POINT)),
    ("processes.wait_by", row(&[ECHILD], WAITS, OWNS, POINT)),
    ("processes.pid", row(&[], false, false, false)),
    ("processes.read", row(&[EIO, EINTR, EMFILE, ENFILE], false, false, POINT)),
    ("processes.read_by", row(&[EIO, EINTR, EMFILE, ENFILE], WAITS, false, POINT)),
    ("processes.stdin", row(&[EMFILE, ENFILE, ENOMEM], false, OWNS, false)),
    ("processes.write", row(&[EPIPE, EIO, EINTR], false, false, POINT)),
    ("processes.write_by", row(&[EPIPE, EIO, EINTR], WAITS, false, POINT)),
    ("processes.exit", row(&[], false, false, false)),
    ("processes.fork_worker_by", row(&[EAGAIN, ENOMEM, EMFILE, ENFILE], WAITS, OWNS, POINT)),
    ("signals.subscribe", row(&[EINVAL, EMFILE, ENFILE, ENODEV, ENOMEM], false, OWNS, false)),
    ("signals.recv", row(&[], false, false, POINT)),
    ("signals.recv_by", row(&[ENOMEM], WAITS, false, POINT)),
    ("signals.disposition", row(&[EINVAL], false, false, false)),
    ("signals.ignore", row(&[EINVAL], false, OWNS, false)),
    ("signals.kill", row(KILL, false, false, false)),
    ("signals.killpg", row(KILL, false, false, false)),
    ("signals.pidfd_send_signal", row(KILL, false, false, false)),
    ("signals.tgkill", row(&[EAGAIN, EINVAL, EPERM, ESRCH], false, false, false)),
    ("signals.raise", row(&[EAGAIN, EINVAL], false, false, false)),
    ("signals.pthread_sigmask", row(&[], false, false, false)),
    ("signals.sigaction", row(&[EINVAL], false, OWNS, false)),
    ("signals.sigaltstack", row(&[EINVAL, ENOMEM, EPERM], false, OWNS, false)),
];
