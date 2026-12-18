//! A description the world keeps non-blocking, a listening socket or an eventfd, stays so through
//! every handle that names it, so the `_by` calls on it end at their deadlines; and the eventfd
//! writes refuse a descriptor of any other kind. A handle of the world's is checked once: a
//! write through a marked eventfd is one system call.

use std::{
    ffi::c_int,
    io::{self, ErrorKind, Read as _, Write as _},
    net::{TcpListener, TcpStream},
    os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
    path::Path,
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread,
    time::Duration,
};

use worldports::{AsDescriptor, EventfdFlags, Reach, StatusFlag, StatusFlags, prelude::*};
use worldports_host::{Host, Kernel, LibcFd, LibcNet, Linux, RawCall, SiteObserver};

/// The bound a `_by` call is given.
const SOON: Duration = Duration::from_millis(100);

/// How long a call bounded at [`SOON`] may take before the test calls it hung.
const HUNG: Duration = Duration::from_secs(3);

type HostOs = <Host as World>::Os;

/// Turns `NonBlock` off through `fd`: the answer, and whether the description still reads
/// non-blocking.
fn try_blocking(fd: &(impl AsDescriptor<HostOs> + ?Sized)) -> (Result<(), ErrorKind>, bool) {
    let os = Host.os();
    let answer = os.fcntl_setfl(fd, StatusFlag::NonBlock, false).map_err(|e| e.kind());
    (answer, os.fcntl_getfl(fd).expect("fcntl_getfl").contains(StatusFlags::NONBLOCK))
}

/// Runs `call` on a thread and answers its result, or `None` when it has not answered after
/// [`HUNG`], once `rescue` has freed it.
fn bounded<T: Send>(call: impl FnOnce() -> T + Send, rescue: impl FnOnce()) -> Option<T> {
    thread::scope(|s| {
        let (tx, rx) = mpsc::channel();
        s.spawn(move || {
            let _ = tx.send(call());
        });
        rx.recv_timeout(HUNG).ok().or_else(|| {
            rescue();
            let _ = rx.recv();
            None
        })
    })
}

/// Sends `fd` over a Unix seqpacket pair and answers the descriptor received.
fn passed(fd: &(dyn AsDescriptor<LibcNet> + Sync)) -> <LibcNet as Net>::ReceivedFd {
    let net = Host.net();
    let (a, b) = net.unix_seqpacket_pair().expect("a pair");
    net.send_fds(&a, &[fd], b"x").expect("send_fds").expect("room");
    let mut buf = [0u8; 1];
    let (_, mut got) = net.recv_fds(&b, &mut buf, 1).expect("recv_fds").expect("a message");
    got.pop().expect("one descriptor")
}

#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_listener_stays_non_blocking_through_every_handle() {
    let net = Host.net();
    let l = net.tcp_listen("127.0.0.1:0".parse().expect("an address"), 4, &[]).expect("tcp_listen");
    let dup: OwnedFd = l.as_fd().try_clone_to_owned().expect("a duplicate");
    let received = passed(&l);
    let answers = [try_blocking(&l), try_blocking(&l.as_fd()), try_blocking(&dup), try_blocking(&received)];
    assert_eq!(answers, [(Err(ErrorKind::InvalidInput), true); 4], "the listener, a borrowed view, a duplicate, a received one");
    let at = TcpListener::from(dup).local_addr().expect("an address");
    let accepted = bounded(
        || net.tcp_accept_by(&l, Host.clock().now() + SOON).map(|o| o.is_some()).map_err(|e| e.kind()),
        || drop(TcpStream::connect(at)),
    );
    assert_eq!(accepted, Some(Ok(false)), "an accept by a deadline ends at it");
}

#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn an_eventfd_stays_non_blocking_through_every_handle() {
    let os = Host.os();
    let e = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let dup: OwnedFd = e.as_fd().try_clone_to_owned().expect("a duplicate");
    let received = passed(&e);
    let answers = [try_blocking(&e), try_blocking(&e.as_fd()), try_blocking(&dup), try_blocking(&received)];
    assert_eq!(answers, [(Err(ErrorKind::InvalidInput), true); 4], "the eventfd, a borrowed view, a duplicate, a received one");
    os.eventfd_write(&e.as_fd(), u64::MAX - 1).expect("eventfd_write").expect("room");
    let written = bounded(|| os.eventfd_write_by(&e.as_fd(), 1, Host.clock().now() + SOON).map_err(|e| e.kind()), || drop(os.eventfd_read(&e)));
    assert_eq!(written, Some(Ok(None)), "a write by a deadline on a full count ends at it");
}

#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn other_descriptors_may_be_made_blocking_and_the_eventfd_writes_refuse_them() {
    let (net, os) = (Host.net(), Host.os());
    let s = net.udp_bind("127.0.0.1:0".parse().expect("an address"), &[]).expect("udp_bind");
    os.fcntl_setfl(&s, StatusFlag::NonBlock, true).expect("non-blocking");
    assert_eq!(try_blocking(&s), (Ok(()), false), "a socket that is not listening");
    let (mut r, w) = io::pipe().expect("a pipe");
    os.fcntl_setfl(&w, StatusFlag::NonBlock, true).expect("non-blocking");
    while (&w).write(&[0; 4096]).is_ok() {}
    assert_eq!(try_blocking(&w), (Ok(()), false), "a pipe");
    let refused = bounded(
        || {
            [
                os.eventfd_write(&w, 1).map_err(|e| e.kind()),
                os.eventfd_write_by(&w, 1, Host.clock().now() + SOON).map_err(|e| e.kind()),
            ]
        },
        || drop(r.read(&mut [0; 65536])),
    );
    assert_eq!(refused, Some([Err(ErrorKind::InvalidInput); 2]), "a full blocking pipe is no eventfd");
    let l = net.tcp_listen("127.0.0.1:0".parse().expect("an address"), 4, &[]).expect("tcp_listen");
    assert_eq!(
        os.eventfd_write(&l, 1).map_err(|e| e.kind()),
        Err(ErrorKind::InvalidInput),
        "a listener the world keeps non-blocking is no eventfd"
    );
}

/// The real kernel, logging each raw call it makes; with `no_proc`, its `openat` answers
/// `ENOENT`, as on a system with no `/proc` mounted.
#[derive(Clone, Default)]
struct Logged {
    calls: Arc<Mutex<Vec<RawCall>>>,
    no_proc: bool,
}

impl Logged {
    fn without_proc() -> Self {
        Self { no_proc: true, ..Self::default() }
    }
    fn log(&self, call: RawCall) {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner).push(call);
    }
    /// The raw calls `f` made.
    fn made(&self, f: impl FnOnce()) -> Vec<RawCall> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner).clear();
        f();
        std::mem::take(&mut *self.calls.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl SiteObserver for Logged {}

// SAFETY: every call is the real one, logged first; with `no_proc`, `openat` is refused instead,
// with no effect.
unsafe impl Kernel for Logged {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, call: RawCall) -> bool {
        self.log(call);
        true
    }
    fn openat(&self, dir: Option<BorrowedFd<'_>>, path: &Path, flags: c_int, mode: u32) -> io::Result<OwnedFd> {
        self.log(RawCall::Openat);
        if self.no_proc {
            return Err(io::Error::from_raw_os_error(libc::ENOENT));
        }
        Linux.openat(dir, path, flags, mode)
    }
}

/// The kind check `fdinfo` costs: `openat`, two `read`s and a `close`, then the write.
const CHECKED_WRITE: [RawCall; 5] = [RawCall::Openat, RawCall::Read, RawCall::Read, RawCall::Close, RawCall::Write];

#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn a_write_through_a_marked_eventfd_is_one_system_call() {
    let k = Logged::default();
    let w = Host::with_kernel(k.clone());
    let os = w.os();
    let write = |fd: &dyn AsDescriptor<_>| k.made(|| os.eventfd_write(fd, 1).expect("eventfd_write").expect("room"));
    let made = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let adopted = adopt(OwnedFd::from(Host.os().eventfd(0, EventfdFlags::empty()).expect("eventfd")));
    assert_eq!([write(&made), write(&adopted)], [vec![RawCall::Write], vec![RawCall::Write]], "made, and adopted: marked once");
    let unmarked = os.dup(&made.as_fd()).expect("a duplicate of a borrowed view");
    assert_eq!([write(&unmarked), write(&unmarked)], [CHECKED_WRITE.to_vec(), vec![RawCall::Write]], "checked at the first write only");
    let received = passed(&made);
    assert_eq!([write(&received), write(&received)], [CHECKED_WRITE.to_vec(), vec![RawCall::Write]], "a received one, likewise");
    assert_eq!(write(&made.as_fd()), CHECKED_WRITE.to_vec(), "a borrowed view keeps no mark: checked at each write");
}

#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn without_proc_an_unmarked_descriptor_is_never_made_blocking() {
    let k = Logged::without_proc();
    let w = Host::with_kernel(k.clone());
    let os = w.os();
    let (_r, pipe) = io::pipe().expect("a pipe");
    os.fcntl_setfl(&pipe, StatusFlag::NonBlock, true).expect("non-blocking");
    let refused = os.fcntl_setfl(&pipe, StatusFlag::NonBlock, false).map_err(|e| e.raw_os_error());
    assert_eq!(refused, Err(Some(libc::ENOENT)), "the `openat` of its `fdinfo` refused");
    assert!(os.fcntl_getfl(&pipe).expect("fcntl_getfl").contains(StatusFlags::NONBLOCK), "the flag is left as it was");
    let e = os.eventfd(0, EventfdFlags::empty()).expect("eventfd");
    let through_view = os.eventfd_write(&e.as_fd(), 1).map_err(|e| e.raw_os_error());
    assert_eq!(through_view, Err(Some(libc::ENOENT)), "an unmarked view cannot be checked");
    assert_eq!(os.eventfd_write(&e, 1).map_err(|e| e.kind()), Ok(Some(())), "a marked eventfd needs no `/proc`");
    assert_eq!(os.eventfd_read(&e).expect("eventfd_read").map(|n| n.get()), Some(1), "only the marked write landed");
}

/// A loopback TCP socket made outside the world: bound, not yet listening.
fn bound_socket() -> OwnedFd {
    use std::os::fd::FromRawFd as _;
    // SAFETY: `socket` returns a fresh descriptor or -1, and takes no pointers.
    let raw = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    assert!(raw >= 0, "socket");
    // SAFETY: `raw` is fresh, and nothing else owns it.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: `sockaddr_in` is plain data, and all zeroes is a valid value of it.
    let mut addr: libc::sockaddr_in = unsafe { core::mem::zeroed() };
    addr.sin_family = libc::sa_family_t::try_from(libc::AF_INET).expect("AF_INET fits");
    addr.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
    let len = u32::try_from(size_of::<libc::sockaddr_in>()).expect("a small struct");
    // SAFETY: `addr` is a valid `sockaddr_in` of `len` bytes, and lives across the call.
    let rc = unsafe { libc::bind(raw, (&raw const addr).cast(), len) };
    assert_eq!(rc, 0, "bind");
    fd
}

/// Makes a bound socket listen, from outside the world.
fn start_listening(fd: BorrowedFd<'_>) {
    use std::os::fd::AsRawFd as _;
    // SAFETY: `fd` is open for the call, and `listen` takes no pointers.
    assert_eq!(unsafe { libc::listen(fd.as_raw_fd(), 4) }, 0, "listen");
}

#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn an_adopted_socket_that_starts_listening_stays_non_blocking() {
    let adopted = adopt(bound_socket());
    start_listening(adopted.as_fd());
    assert_eq!(try_blocking(&adopted), (Err(ErrorKind::InvalidInput), true), "adopted, then listens");
}

#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn a_checked_socket_that_starts_listening_stays_non_blocking() {
    let os = Host.os();
    let raw = bound_socket();
    let unmarked = os.dup(&raw.as_fd()).expect("dup of a view");
    os.fcntl_setfl(&unmarked, StatusFlag::NonBlock, true).expect("non-blocking");
    // Not listening: it may be made blocking, and its mark says only "not an eventfd".
    assert_eq!(try_blocking(&unmarked), (Ok(()), false), "not listening");
    os.fcntl_setfl(&unmarked, StatusFlag::NonBlock, true).expect("non-blocking again");
    // Listening now: the mark can't answer, so the clear asks again and is refused.
    start_listening(unmarked.as_fd());
    assert_eq!(try_blocking(&unmarked), (Err(ErrorKind::InvalidInput), true), "listens now");
}

/// Adopts `fd` into `Host` (`Os::adopt_fd`).
fn adopt(fd: OwnedFd) -> LibcFd {
    Host.os().adopt_fd(fd).unwrap_or_else(|back| panic!("adopt_fd: {}", back.error))
}

/// A descriptor crosses to a library and back on `Host`: lent, given away, adopted.
#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn a_descriptor_crosses_to_a_library_and_back() {
    worldports::conformance::descriptor_crossing(&Host).expect("Host lends, gives away and adopts");
    worldports::conformance::descriptor_given_up(&Host).expect("Host looks at a number given up, and adopts it");
    worldports::conformance::descriptor_duplicated_high(&Host).expect("Host duplicates to a number near its limit");
}

/// An observer that refuses the adoption gets the descriptor handed back, the same one, open.
#[test]
#[cfg_attr(miri, ignore = "real descriptors")]
fn a_refused_adoption_hands_the_descriptor_back() {
    #[derive(Clone, Copy, Debug)]
    struct NoAdoption;
    impl SiteObserver for NoAdoption {}
    // SAFETY: it refuses one call and makes every other as `Linux` does.
    unsafe impl Kernel for NoAdoption {
        const REACH: Reach = Reach::REAL;
        fn admits_real(&self, _: RawCall) -> bool {
            true
        }
        fn enter(&self, call: &worldports_host::TypedCall<'_>) -> io::Result<()> {
            if call.entry() == "os.adopt_fd" { Err(io::Error::from_raw_os_error(libc::EPERM)) } else { Ok(()) }
        }
    }
    let outside = OwnedFd::from(Host.os().eventfd(0, EventfdFlags::empty()).expect("eventfd"));
    let number = outside.as_raw_fd();
    let back = Host::with_kernel(NoAdoption).os().adopt_fd(outside).expect_err("refused");
    assert_eq!((back.error.raw_os_error(), back.value.as_raw_fd()), (Some(libc::EPERM), number));
    assert!(back.value.try_clone().is_ok(), "handed back open");
}
