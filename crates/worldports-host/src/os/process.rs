//! `LibcOs`'s calls on status flags, the eventfd, process groups and the machine's facts, and
//! the reaping of a `clone_vm` helper.

use core::{
    ffi::CStr,
    num::{NonZeroU64, NonZeroUsize},
};
use std::{
    format,
    io::{self, IoSliceMut},
    os::fd::{AsFd, AsRawFd, BorrowedFd},
    path::Path,
    sync::OnceLock,
    vec::Vec,
};

use super::LibcOs;
use crate::{HostDescriptor, Kernel, LibcFd, descriptor::StaysNonblocking, linux::os as raw};
use worldports::CpuFeatures;
use worldports::{AccessMode, Clock, ExitStatus, Pid, RwFlags, StatusFlag, StatusFlags, Timestamp};
#[cfg(target_arch = "x86_64")]
use worldports::{Arch, CpuFeature};

/// The status flags `fcntl(F_GETFL)` answered, as the contract's set.
pub(super) fn status_flags(bits: i32) -> StatusFlags {
    let mut flags = StatusFlags::empty();
    for (bit, flag) in [
        (libc::O_NONBLOCK, StatusFlags::NONBLOCK),
        (libc::O_APPEND, StatusFlags::APPEND),
        (libc::O_DIRECT, StatusFlags::DIRECT),
        (libc::O_DSYNC, StatusFlags::DSYNC),
        (libc::O_NOATIME, StatusFlags::NOATIME),
        (libc::O_ASYNC, StatusFlags::ASYNC),
    ] {
        if bits & bit == bit {
            flags = flags | flag;
        }
    }
    if bits & libc::O_SYNC == libc::O_SYNC {
        flags = flags | StatusFlags::SYNC;
    }
    let access = if bits & libc::O_PATH != 0 {
        AccessMode::Path
    } else {
        match bits & libc::O_ACCMODE {
            libc::O_WRONLY => AccessMode::WriteOnly,
            libc::O_RDWR => AccessMode::ReadWrite,
            _ => AccessMode::ReadOnly,
        }
    };
    flags.with_access(access)
}

/// The `O_*` bit of the one flag `fcntl_setfl` changes, or `Unsupported` for a flag this host
/// does not know.
pub(super) fn status_bit(flag: StatusFlag) -> io::Result<i32> {
    match flag {
        StatusFlag::NonBlock => Ok(libc::O_NONBLOCK),
        StatusFlag::Append => Ok(libc::O_APPEND),
        _ => Err(io::Error::from(io::ErrorKind::Unsupported)),
    }
}

/// Why `fcntl_setfl` refuses to clear `O_NONBLOCK` on a descriptor the world keeps non-blocking.
pub(super) const KEPT_NONBLOCKING: &str = "the world keeps this descriptor non-blocking: a call on it has no per-call way not to wait";

/// Why the eventfd writes refuse a descriptor of another kind.
const NOT_AN_EVENTFD: &str = "not an eventfd: an eventfd write on any other descriptor may wait past its deadline";

/// `name` in the 16 bytes `PR_SET_NAME` takes, or `InvalidInput` past 15 bytes, which the kernel
/// would cut short silently.
pub(super) fn thread_name(name: &CStr) -> io::Result<[u8; 16]> {
    let bytes = name.to_bytes();
    if bytes.len() > 15 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a thread's name is at most 15 bytes"));
    }
    let mut buf = [0; 16];
    buf[..bytes.len()].copy_from_slice(bytes);
    Ok(buf)
}

/// The mask on the `Umask:` line of `/proc/self/status`.
pub(super) fn umask_of(status: &[u8]) -> io::Result<u32> {
    let text = core::str::from_utf8(status).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    let line = text
        .lines()
        .find_map(|l| l.strip_prefix("Umask:"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no `Umask:` line"))?;
    u32::from_str_radix(line.trim(), 8).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a `Umask:` that is not octal"))
}

/// The size of a base page (`getauxval(AT_PAGESZ)`): the kernel always passes it.
pub(super) fn page_size() -> NonZeroUsize {
    // SAFETY: `getauxval` reads the process's auxiliary vector and takes no pointer.
    let size = unsafe { libc::getauxval(libc::AT_PAGESZ) };
    usize::try_from(size).ok().and_then(NonZeroUsize::new).expect("invariant: the kernel passes `AT_PAGESZ`")
}

/// Writes the table of std's detection, one entry per [`CpuFeature`].
#[cfg(target_arch = "x86_64")]
macro_rules! detected {
    ($($variant:ident = $name:tt),* $(,)?) => {
        [$((CpuFeature::$variant, std::arch::is_x86_feature_detected!($name))),*]
    };
}

/// The processor's features as std's detection answers them, read once per process.
pub(super) fn cpu_features() -> CpuFeatures {
    static FEATURES: OnceLock<CpuFeatures> = OnceLock::new();
    *FEATURES.get_or_init(detected_features)
}

/// The processor's features, from CPUID and `XGETBV` through std's detection.
#[cfg(target_arch = "x86_64")]
fn detected_features() -> CpuFeatures {
    let on: Vec<CpuFeature> = detection().into_iter().filter(|(_, on)| *on).map(|(f, _)| f).collect();
    CpuFeatures::from_features(Arch::X86_64, &on).expect("invariant: the detection table holds x86-64 features only")
}

/// The processor's features, from the kernel's `AT_HWCAP` and `AT_HWCAP2` words as std's
/// detection reads them. glibc's `getauxval` answers the kernel's own words on AArch64.
#[cfg(target_arch = "aarch64")]
fn detected_features() -> CpuFeatures {
    CpuFeatures::from_hwcap(hwcap())
}

/// The kernel's `AT_HWCAP` and `AT_HWCAP2` words.
#[cfg(target_arch = "aarch64")]
fn hwcap() -> [u64; 2] {
    // SAFETY: `getauxval` reads the process's auxiliary vector and takes no pointer.
    let hwcap = unsafe { libc::getauxval(libc::AT_HWCAP) };
    // SAFETY: as above.
    let hwcap2 = unsafe { libc::getauxval(libc::AT_HWCAP2) };
    [hwcap, hwcap2]
}

/// Each feature, and whether std's detection reports it.
#[cfg(target_arch = "x86_64")]
fn detection() -> [(CpuFeature, bool); 62] {
    detected! {
        X86Aes = "aes", Pclmulqdq = "pclmulqdq", Rdrand = "rdrand", Rdseed = "rdseed", Tsc = "tsc", Mmx = "mmx", Sse = "sse",
        Sse2 = "sse2", Sse3 = "sse3", Ssse3 = "ssse3", Sse41 = "sse4.1", Sse42 = "sse4.2", Sse4a = "sse4a", Sha = "sha",
        Avx = "avx", Avx2 = "avx2", Sha512 = "sha512", Sm3 = "sm3", X86Sm4 = "sm4", Avx512f = "avx512f", Avx512cd = "avx512cd",
        Avx512er = "avx512er", Avx512pf = "avx512pf", Avx512bw = "avx512bw", Avx512dq = "avx512dq", Avx512vl = "avx512vl",
        Avx512ifma = "avx512ifma", Avx512vbmi = "avx512vbmi", Avx512vpopcntdq = "avx512vpopcntdq", Avx512vbmi2 = "avx512vbmi2",
        Gfni = "gfni", Vaes = "vaes", Vpclmulqdq = "vpclmulqdq", Avx512vnni = "avx512vnni", Avx512bitalg = "avx512bitalg",
        Avx512bf16 = "avx512bf16", Avx512vp2intersect = "avx512vp2intersect", Avx512fp16 = "avx512fp16", Avxifma = "avxifma",
        Avxneconvert = "avxneconvert", Avxvnni = "avxvnni", Avxvnniint16 = "avxvnniint16", Avxvnniint8 = "avxvnniint8",
        F16c = "f16c", Fma = "fma", Bmi1 = "bmi1", Bmi2 = "bmi2", Lzcnt = "lzcnt", Tbm = "tbm", Popcnt = "popcnt", Fxsr = "fxsr",
        Xsave = "xsave", Xsaveopt = "xsaveopt", Xsaves = "xsaves", Xsavec = "xsavec", Cmpxchg16b = "cmpxchg16b", Kl = "kl",
        Widekl = "widekl", Adx = "adx", Rtm = "rtm", Movbe = "movbe", Ermsb = "ermsb",
    }
}

impl<C: Clock, K: Kernel> LibcOs<C, K> {
    /// Takes an eventfd's count: `None` while it is zero. The read is `preadv2` with
    /// `RWF_NOWAIT`, which an eventfd honours whatever its file flags say, so it never waits on a
    /// descriptor whose `O_NONBLOCK` is clear.
    pub(super) fn eventfd_take(&self, fd: BorrowedFd<'_>) -> io::Result<Option<NonZeroU64>> {
        let mut count = [0; 8];
        match self.kernel.preadv2(fd, &mut [IoSliceMut::new(&mut count)], None, RwFlags::NOWAIT) {
            Ok(8) => Ok(raw::eventfd_count(count)),
            Ok(n) => Err(io::Error::new(io::ErrorKind::InvalidData, std::format!("an eventfd read answered {n} bytes, not 8"))),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Adds `n` to an eventfd's count: `None` while that would carry it past its maximum.
    ///
    /// The write is `write(2)`: an eventfd refuses `RWF_NOWAIT` on a write (`EOPNOTSUPP`), and has
    /// no other per-call way not to wait. On a descriptor whose `O_NONBLOCK` is clear it waits
    /// only while the count is within `n` of its maximum, 2^64 − 2.
    pub(super) fn eventfd_add(&self, fd: BorrowedFd<'_>, n: u64) -> io::Result<Option<()>> {
        if n == u64::MAX {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "an eventfd refuses a write of `u64::MAX`"));
        }
        match self.kernel.write(fd, &n.to_ne_bytes()) {
            Ok(8) => Ok(Some(())),
            Ok(k) => Err(io::Error::new(io::ErrorKind::InvalidData, std::format!("an eventfd write answered {k} bytes, not 8"))),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The process's file-mode creation mask, read from `/proc/self/status` through the kernel.
    pub(super) fn umask_body(&self) -> io::Result<u32> {
        umask_of(&read_proc(&self.kernel, Path::new("/proc/self/status"))?)
    }

    /// Returns whether the description behind `d` is one the world keeps non-blocking whatever
    /// handle names it: a listening socket (its `accept4`) or an eventfd (its `write`).
    ///
    /// The mark answers alone, except that a socket's listening is asked each time (one
    /// `getsockopt`). An unmarked descriptor is asked in full ([`kind_of`]), and the answer is
    /// filed in its handle's mark, if the handle keeps one.
    pub(super) fn keeps_nonblocking(&self, d: HostDescriptor<'_>, fd: BorrowedFd<'_>) -> io::Result<bool> {
        match d.stays_nonblocking() {
            StaysNonblocking::Yes | StaysNonblocking::Eventfd => Ok(true),
            StaysNonblocking::Free | StaysNonblocking::Plain => Ok(false),
            StaysNonblocking::NotEventfd => Ok(listening(&self.kernel, fd)? == Some(true)),
            StaysNonblocking::Unchecked => {
                let kind = kind_of(&self.kernel, fd)?;
                // A socket may stop listening: its handle asks again at the next clearing.
                d.learn(if kind == StaysNonblocking::Yes { StaysNonblocking::NotEventfd } else { kind });
                Ok(matches!(kind, StaysNonblocking::Yes | StaysNonblocking::Eventfd))
            }
        }
    }

    /// Returns the descriptor an eventfd write goes to, refusing one that is not an eventfd.
    ///
    /// A marked descriptor is taken on its mark, with no system call. An unmarked one is read in
    /// its `/proc/self/fdinfo` (an `openat`, two `read`s and a `close`), and the answer is filed
    /// in its handle's mark, so a handle is read once. A borrowed view (`as_fd()`) or a
    /// descriptor of std's keeps no mark, and is read at each write.
    pub(super) fn eventfd_target<'a>(&self, d: HostDescriptor<'a>) -> io::Result<BorrowedFd<'a>> {
        let fd = d.fd()?;
        let eventfd = match d.stays_nonblocking() {
            StaysNonblocking::Eventfd | StaysNonblocking::Free => true,
            StaysNonblocking::Yes | StaysNonblocking::NotEventfd | StaysNonblocking::Plain => false,
            StaysNonblocking::Unchecked => {
                let eventfd = is_eventfd(&self.kernel, fd)?;
                d.learn(if eventfd { StaysNonblocking::Eventfd } else { StaysNonblocking::NotEventfd });
                eventfd
            }
        };
        if eventfd { Ok(fd) } else { Err(io::Error::new(io::ErrorKind::InvalidInput, NOT_AN_EVENTFD)) }
    }

    /// Reaps the helper `pid` once it ends, waiting on a pidfd of it until `deadline`.
    pub(super) fn reap_by(&self, pid: Pid, deadline: Timestamp) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.kernel.wait4(pid)? {
            return Ok(Some(status));
        }
        let pidfd = self.fd(self.kernel.pidfd_open(pid)?);
        self.look_until(pidfd.as_fd(), libc::POLLIN, deadline, || self.kernel.wait4(pid))
    }
}

/// Reads a whole `/proc` file through `k`.
pub(super) fn read_proc<K: Kernel>(k: &K, path: &Path) -> io::Result<Vec<u8>> {
    let file = LibcFd::new(k.openat(None, path, libc::O_RDONLY | libc::O_CLOEXEC, 0)?, k.clone());
    let mut bytes = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        let n = k.read(file.as_fd(), &mut chunk)?;
        if n == 0 {
            return Ok(bytes);
        }
        bytes.extend_from_slice(chunk.get(..n).ok_or_else(|| io::Error::other("a read answered more than its buffer"))?);
    }
}

/// Returns whether `fd` is an eventfd: its `/proc/self/fdinfo` entry has an `eventfd-count`
/// line.
fn is_eventfd<K: Kernel>(k: &K, fd: BorrowedFd<'_>) -> io::Result<bool> {
    let info = read_proc(k, Path::new(&format!("/proc/self/fdinfo/{}", fd.as_raw_fd())))?;
    Ok(info.split(|&b| b == b'\n').any(|line| line.starts_with(b"eventfd-count:")))
}

/// Returns whether the socket `fd` listens (`SO_ACCEPTCONN`), or `None` for a descriptor that is
/// no socket.
fn listening<K: Kernel>(k: &K, fd: BorrowedFd<'_>) -> io::Result<Option<bool>> {
    let mut listening = [0; 4];
    match k.getsockopt(fd, libc::SOL_SOCKET, libc::SO_ACCEPTCONN, &mut listening) {
        Ok(_) => Ok(Some(i32::from_ne_bytes(listening) != 0)),
        Err(e) if e.raw_os_error() == Some(libc::ENOTSOCK) => Ok(None),
        Err(e) => Err(e),
    }
}

/// The mark of the description behind `fd`, asked of the kernel: `Yes` for a listening socket,
/// `NotEventfd` for another socket, `Eventfd` for an eventfd, `Plain` for anything else.
///
/// One `getsockopt`, and for a descriptor that is no socket one read of its `fdinfo`.
///
/// # Errors
///
/// As `getsockopt(2)`, and as the `openat(2)` and `read(2)` of `/proc/self/fdinfo`: without
/// `/proc` (not mounted, or `openat` refused by a seccomp filter) a non-socket's kind is unknown.
pub(super) fn kind_of<K: Kernel>(k: &K, fd: BorrowedFd<'_>) -> io::Result<StaysNonblocking> {
    Ok(match listening(k, fd)? {
        Some(true) => StaysNonblocking::Yes,
        Some(false) => StaysNonblocking::NotEventfd,
        None if is_eventfd(k, fd)? => StaysNonblocking::Eventfd,
        None => StaysNonblocking::Plain,
    })
}

/// Expands to `LibcOs`'s calls on status flags, the eventfd, process groups and the machine's
/// facts, as items of its `Os` implementation.
macro_rules! process_impl {
    () => {
        #[inline]
        #[track_caller]
        fn fcntl_getfl(&self, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<StatusFlags> {
            typed!(self, FcntlGetfl, ("{}", fd.as_descriptor()), {
                let fd = fd.as_descriptor().fd()?;
                self.kernel.fcntl(fd, Fcntl::GetFl).map(process::status_flags)
            })
        }
        #[inline]
        #[track_caller]
        fn fcntl_setfl(&self, fd: &(impl AsDescriptor<Self> + ?Sized), flag: StatusFlag, on: bool) -> io::Result<()> {
            typed!(self, FcntlSetfl, ("{} {flag:?} {on}", fd.as_descriptor()), {
                let d = fd.as_descriptor();
                let clears_nonblocking = flag == StatusFlag::NonBlock && !on;
                if clears_nonblocking && matches!(d.stays_nonblocking(), StaysNonblocking::Yes | StaysNonblocking::Eventfd) {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, process::KEPT_NONBLOCKING));
                }
                let fd = d.fd()?;
                let old = self.kernel.fcntl(fd, Fcntl::GetFl)?;
                let bit = process::status_bit(flag)?;
                let new = if on { old | bit } else { old & !bit };
                if new == old {
                    return Ok(());
                }
                // A handle the world has not marked (a borrowed view, a duplicate, one received
                // over a socket) is asked what it names; a socket, whether it listens now.
                if clears_nonblocking && self.keeps_nonblocking(d, fd)? {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, process::KEPT_NONBLOCKING));
                }
                self.kernel.fcntl(fd, Fcntl::SetFl(new)).map(drop)
            })
        }
        #[inline]
        #[track_caller]
        fn eventfd(&self, initial: u32, flags: EventfdFlags) -> io::Result<LibcFd<K>> {
            typed!(self, Eventfd, ("{initial} {flags:?}"), self.kernel.eventfd2(initial, flags).map(|fd| self.fd_keeping(fd, StaysNonblocking::Eventfd)))
        }
        #[inline]
        #[track_caller]
        fn eventfd_read(&self, fd: &(impl AsDescriptor<Self> + ?Sized)) -> io::Result<Option<NonZeroU64>> {
            typed!(self, EventfdRead, ("{}", fd.as_descriptor()), {
                let fd = fd.as_descriptor().fd()?;
                self.eventfd_take(fd)
            })
        }
        #[inline]
        #[track_caller]
        fn eventfd_write(&self, fd: &(impl AsDescriptor<Self> + ?Sized), n: u64) -> io::Result<Option<()>> {
            typed!(self, EventfdWrite, ("{} {n}", fd.as_descriptor()), {
                let fd = self.eventfd_target(fd.as_descriptor())?;
                self.eventfd_add(fd, n)
            })
        }
        #[inline]
        #[track_caller]
        fn getpgrp(&self) -> Pgid {
            typed!(@sure self, Getpgrp, (""), self.kernel.getpgrp())
        }
        #[inline]
        #[track_caller]
        fn getpgid(&self, pid: Pid) -> io::Result<Pgid> {
            typed!(self, Getpgid, ("{pid:?}"), self.kernel.getpgid(pid))
        }
        #[inline]
        #[track_caller]
        fn setpgid(&self, pid: Pid, pgid: Pgid) -> io::Result<()> {
            typed!(self, Setpgid, ("{pid:?} {pgid:?}"), self.kernel.setpgid(pid, pgid))
        }
        #[inline]
        #[track_caller]
        fn process_exists(&self, pid: Pid) -> io::Result<bool> {
            typed!(self, ProcessExists, ("{pid:?}"), match self.kernel.kill(pid, Signal::from_raw(0)) {
                Ok(()) => Ok(true),
                Err(e) if e.raw_os_error() == Some(libc::EPERM) => Ok(true),
                Err(e) if e.raw_os_error() == Some(libc::ESRCH) => Ok(false),
                Err(e) => Err(e),
            })
        }
        #[inline]
        #[track_caller]
        fn prctl_set_pdeathsig(&self, signal: Option<Signal>) -> io::Result<()> {
            typed!(self, PrctlSetPdeathsig, ("{signal:?}"), self.kernel.prctl(Prctl::SetPdeathsig(signal)).map(drop))
        }
        #[inline]
        #[track_caller]
        fn prctl_set_name(&self, name: &CStr) -> io::Result<()> {
            typed!(self, PrctlSetName, ("{name:?}"), {
                let name = process::thread_name(name)?;
                self.kernel.prctl(Prctl::SetName(name)).map(drop)
            })
        }
        #[inline]
        #[track_caller]
        fn umask(&self) -> io::Result<u32> {
            typed!(self, Umask, (""), self.umask_body())
        }
        #[inline]
        #[track_caller]
        fn procmap_query(&self, address: usize) -> io::Result<Option<Vma>> {
            typed!(self, ProcmapQuery, ("{address:#x}"), self.kernel.procmap_query(address))
        }
        #[inline]
        #[track_caller]
        fn page_size(&self) -> NonZeroUsize {
            typed!(@sure self, PageSize, (""), process::page_size())
        }
        #[inline]
        #[track_caller]
        fn cpu_features(&self) -> CpuFeatures {
            typed!(@sure self, CpuFeatures, (""), process::cpu_features())
        }
        #[track_caller]
        fn report_leak(&self, what: &'static str, why: fmt::Arguments<'_>) {
            reported::<K, os_calls::ReportLeak>(&self.kernel, &|f| write!(f, "{what}: {why}"), Leaked::Reported { what, why });
        }
        #[inline]
        #[track_caller]
        fn waitpid_wall(&self, pid: Pid) -> io::Result<Option<ExitStatus>> {
            typed!(self, WaitpidWall, ("{pid:?}"), self.kernel.wait4(pid))
        }
    };
}

pub(super) use process_impl;

#[cfg(test)]
mod tests {
    use super::{status_flags, thread_name, umask_of};
    use worldports::{AccessMode, StatusFlags};

    /// `F_GETFL`'s bits read as the contract's flags and access mode; `O_SYNC` is not mistaken
    /// for `O_DSYNC` alone.
    #[test]
    fn status_bits_read_as_the_contracts_flags() {
        let flags = status_flags(libc::O_RDWR | libc::O_NONBLOCK | libc::O_APPEND);
        assert_eq!(flags.access(), AccessMode::ReadWrite);
        assert!(flags.contains(StatusFlags::NONBLOCK | StatusFlags::APPEND));
        assert!(!flags.contains(StatusFlags::SYNC));
        let sync = status_flags(libc::O_WRONLY | libc::O_SYNC);
        assert!(sync.contains(StatusFlags::SYNC | StatusFlags::DSYNC));
        assert_eq!(sync.access(), AccessMode::WriteOnly);
        assert!(!status_flags(libc::O_DSYNC).contains(StatusFlags::SYNC));
        assert_eq!(status_flags(libc::O_PATH).access(), AccessMode::Path);
    }

    /// A name of 15 bytes fits with its NUL; 16 is refused.
    #[test]
    fn a_thread_name_fits_in_sixteen_bytes() {
        assert_eq!(thread_name(c"spx-feed").ok().map(|b| b[8]), Some(0));
        assert!(thread_name(c"0123456789abcde").is_ok());
        assert!(thread_name(c"0123456789abcdef").is_err());
    }

    /// The mask is read from its line, in octal.
    #[test]
    fn the_umask_is_read_from_its_line() {
        assert_eq!(umask_of(b"Name:\tfeed\nUmask:\t0022\nState:\tR\n").ok(), Some(0o022));
        assert!(umask_of(b"Name:\tfeed\n").is_err());
    }
}

#[cfg(all(test, target_arch = "aarch64"))]
mod on_aarch64 {
    use std::arch::is_aarch64_feature_detected;

    use worldports::CpuFeature;

    /// Writes the check of each feature against std's detection.
    macro_rules! agrees {
        ($features:expr; $($variant:ident = $name:tt),* $(,)?) => {
            $(assert_eq!($features.has(CpuFeature::$variant), is_aarch64_feature_detected!($name), $name);)*
        };
    }

    /// The `AT_HWCAP` read answers each feature as std's detection does on this machine: every
    /// feature `is_aarch64_feature_detected!` names on stable.
    #[test]
    fn the_hwcap_read_agrees_with_std() {
        let features = super::cpu_features();
        agrees! { features;
            Neon = "neon", Pmull = "pmull", Fp = "fp", Aarch64Aes = "aes", Bf16 = "bf16", Bti = "bti", Crc = "crc",
            Dit = "dit", Dpb = "dpb", Dpb2 = "dpb2", Dotprod = "dotprod", F32mm = "f32mm", F64mm = "f64mm",
            Fcma = "fcma", Fhm = "fhm", Flagm = "flagm", Fp16 = "fp16", Frintts = "frintts", I8mm = "i8mm",
            Jsconv = "jsconv", Lse = "lse", Lse2 = "lse2", Mte = "mte", Paca = "paca", Pacg = "pacg", Rand = "rand",
            Rcpc = "rcpc", Rcpc2 = "rcpc2", Rdm = "rdm", Sb = "sb", Sha2 = "sha2", Sha3 = "sha3", Aarch64Sm4 = "sm4",
            Ssbs = "ssbs", Sve = "sve", Sve2 = "sve2", Sve2Aes = "sve2-aes", Sve2Bitperm = "sve2-bitperm",
            Sve2Sha3 = "sve2-sha3", Sve2Sm4 = "sve2-sm4", Tme = "tme",
        }
    }
}
