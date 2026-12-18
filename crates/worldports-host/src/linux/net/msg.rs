//! Messages with their metadata: `sendmsg(2)`, `recvmsg(2)`, their batches (`sendmmsg(2)`,
//! `recvmmsg(2)`) and a transmit stamp from the error queue, each never waiting
//! (`MSG_DONTWAIT`), each on the stack.

use core::{array, ffi::c_int, iter, mem, ptr, ptr::NonNull};
use std::{
    io::{self, IoSlice, IoSliceMut},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
};

use super::{Plain, RawAddr, count, getsockopt, opts::is_v6};
use worldports::{Ecn, NetAddr, PhcTime, RecvMeta, RecvMsg, SendFlags, SendMeta, SendMsg, TxReport, TxStamp, WallTime, ZeroCopySends};

/// The most messages one batch call carries; the count it answers says how many went.
pub(crate) const BATCH: usize = 32;

/// `SO_TIMESTAMPING`'s control message (`SCM_TIMESTAMPING`, the form whose times are 64-bit on
/// 64-bit targets).
const SCM_TIMESTAMPING: c_int = 37;
/// `IP_RECVERR`'s control message on the error queue.
const IP_RECVERR: c_int = 11;
/// `SO_EE_ORIGIN_ZEROCOPY`: an error-queue entry reporting zero-copy sends done.
const SO_EE_ORIGIN_ZEROCOPY: u8 = 5;
/// `SO_EE_CODE_ZEROCOPY_COPIED`: the kernel copied the bytes after all.
const SO_EE_CODE_ZEROCOPY_COPIED: u8 = 1;
/// `IPV6_RECVERR`'s control message on the error queue.
const IPV6_RECVERR: c_int = 25;

/// Room for the control messages one message carries: a packet-info, a traffic class, a segment
/// size and three stamps, each with its header.
#[derive(Clone, Copy)]
#[repr(C, align(8))]
struct Control([u8; 256]);

/// The most a send's control messages take: a packet-info (the IPv6 form, the larger), a
/// traffic class and a segment size, so a send's never overflow a [`Control`].
#[expect(clippy::cast_possible_truncation, reason = "each value is a few bytes")]
const SEND_CONTROL: usize = {
    // SAFETY: computes a size; no pointer argument.
    let pktinfo = unsafe { libc::CMSG_SPACE(size_of::<libc::in6_pktinfo>() as u32) };
    // SAFETY: as above.
    let class = unsafe { libc::CMSG_SPACE(size_of::<c_int>() as u32) };
    // SAFETY: as above.
    let segment = unsafe { libc::CMSG_SPACE(size_of::<u16>() as u32) };
    (pktinfo + class + segment) as usize
};
const _: () = assert!(SEND_CONTROL <= size_of::<Control>(), "a send's control messages fit");

impl Control {
    const fn new() -> Self {
        Self([0; 256])
    }
}

/// Control messages written one after another into a [`Control`].
struct Writer<'a> {
    control: &'a mut Control,
    len: usize,
}

impl Writer<'_> {
    /// Appends a control message of `level` and `kind` carrying `value`.
    fn push<T: Copy>(&mut self, level: c_int, kind: c_int, value: T) -> io::Result<()> {
        let data = u32::try_from(size_of::<T>()).expect("invariant: a control value is a few bytes");
        let space = usize::try_from(cmsg_space(data)).expect("invariant: fits usize");
        let end = self
            .len
            .checked_add(space)
            .filter(|e| *e <= self.control.0.len())
            .ok_or_else(|| io::Error::from_raw_os_error(libc::ENOBUFS))?;
        let header = libc::cmsghdr {
            cmsg_len: usize::try_from(cmsg_len(data)).expect("invariant: fits usize"),
            cmsg_level: level,
            cmsg_type: kind,
        };
        let room = &mut self.control.0[self.len..end];
        let (head, data) = room.split_at_mut(head_len());
        const { assert!(size_of::<libc::cmsghdr>() <= 16) };
        // SAFETY: `head` is `CMSG_LEN(0)` writable bytes, at least a `cmsghdr`; unaligned write.
        unsafe { head.as_mut_ptr().cast::<libc::cmsghdr>().write_unaligned(header) };
        assert!(data.len() >= size_of::<T>(), "invariant: `CMSG_SPACE` has room for the value");
        // SAFETY: `data` has room for a `T` (checked above); unaligned write.
        unsafe { data.as_mut_ptr().cast::<T>().write_unaligned(value) };
        self.len = end;
        Ok(())
    }
}

/// The length of a control message's header, `CMSG_LEN(0)`.
fn head_len() -> usize {
    usize::try_from(cmsg_len(0)).expect("invariant: fits usize")
}

/// `CMSG_SPACE(data)`.
fn cmsg_space(data: u32) -> u32 {
    // SAFETY: computes a size; no pointer argument.
    unsafe { libc::CMSG_SPACE(data) }
}

/// `CMSG_LEN(data)`.
fn cmsg_len(data: u32) -> u32 {
    // SAFETY: computes a size; no pointer argument.
    unsafe { libc::CMSG_LEN(data) }
}

/// Each control message in the first `len` bytes of `control`: its level, its type and its data.
fn messages(control: &Control, len: usize) -> impl Iterator<Item = (c_int, c_int, &[u8])> {
    let bytes = &control.0[..len.min(control.0.len())];
    let head = head_len();
    let mut at = 0;
    iter::from_fn(move || {
        let rest = bytes.get(at..)?;
        if rest.len() < head {
            return None;
        }
        let header: libc::cmsghdr = read(rest);
        let end = header.cmsg_len.min(rest.len());
        let data = rest.get(head..end)?;
        at += usize::try_from(cmsg_space(u32::try_from(data.len()).ok()?)).ok()?;
        Some((header.cmsg_level, header.cmsg_type, data))
    })
}

/// Reads a `T` from the start of `bytes`, zero-filled past their end.
fn read<T: Plain>(bytes: &[u8]) -> T {
    let mut whole = [0u8; 64];
    const { assert!(size_of::<T>() <= 64) };
    let n = bytes.len().min(size_of::<T>());
    whole[..n].copy_from_slice(&bytes[..n]);
    // SAFETY: `whole` holds `size_of::<T>()` initialised bytes (asserted above), read unaligned,
    // and a `Plain` value is valid for any bytes.
    unsafe { whole.as_ptr().cast::<T>().read_unaligned() }
}

/// A kernel `timespec` as a wall-clock reading, `None` for zero (the stamp was not taken).
fn wall(t: libc::timespec) -> Option<WallTime> {
    (t.tv_sec != 0 || t.tv_nsec != 0).then(|| WallTime::from_unix_nanos(t.tv_sec.saturating_mul(1_000_000_000).saturating_add(t.tv_nsec)))
}

/// A card's `timespec` as a reading of its clock, `None` for zero.
fn phc(t: libc::timespec) -> Option<PhcTime> {
    (t.tv_sec != 0 || t.tv_nsec != 0).then(|| PhcTime {
        secs: t.tv_sec,
        nanos: u32::try_from(t.tv_nsec).unwrap_or(0),
    })
}

/// Writes `meta`'s control messages into `control` for a message to `to`: the bytes used. An
/// option IPv4 and IPv6 name differently follows the destination's family, or the source's, or
/// the socket's (`socket_v6`, asked only when neither names one and an ECN codepoint needs it).
fn control_of(meta: &SendMeta, to: Option<SocketAddr>, socket_v6: impl FnOnce() -> io::Result<bool>, control: &mut Control) -> io::Result<usize> {
    let mut w = Writer { control, len: 0 };
    let v6 = match (to, meta.src) {
        (Some(to), _) => to.is_ipv6(),
        (None, Some(src)) => src.is_ipv6(),
        (None, None) if meta.ecn != Ecn::NotEct => socket_v6()?,
        (None, None) => false,
    };
    match meta.src {
        Some(IpAddr::V4(a)) => w.push(
            libc::IPPROTO_IP,
            libc::IP_PKTINFO,
            libc::in_pktinfo {
                ipi_ifindex: 0,
                ipi_spec_dst: libc::in_addr {
                    s_addr: u32::from_ne_bytes(a.octets()),
                },
                ipi_addr: libc::in_addr { s_addr: 0 },
            },
        )?,
        Some(IpAddr::V6(a)) => w.push(
            libc::IPPROTO_IPV6,
            libc::IPV6_PKTINFO,
            libc::in6_pktinfo {
                ipi6_addr: libc::in6_addr { s6_addr: a.octets() },
                ipi6_ifindex: 0,
            },
        )?,
        None => {}
    }
    if meta.ecn != Ecn::NotEct {
        let tos = c_int::from(meta.ecn.to_tos());
        if v6 {
            w.push(libc::IPPROTO_IPV6, libc::IPV6_TCLASS, tos)?;
        } else {
            w.push(libc::IPPROTO_IP, libc::IP_TOS, tos)?;
        }
    }
    if let Some(size) = meta.segment {
        w.push(libc::SOL_UDP, libc::UDP_SEGMENT, size)?;
    }
    Ok(w.len)
}

/// One message to send, as the kernel reads it: its destination and its control messages.
struct Outgoing {
    name: Option<RawAddr>,
    control: Control,
    control_len: usize,
}

impl Outgoing {
    /// The destination and control messages of `msg` on `fd`.
    fn of(fd: BorrowedFd<'_>, msg: &SendMsg<'_>) -> io::Result<Self> {
        let meta = &msg.meta;
        let mut control = Control::new();
        let control_len = control_of(meta, meta.to, || is_v6(fd), &mut control)?;
        Ok(Self {
            name: meta.to.map(RawAddr::ip),
            control,
            control_len,
        })
    }

    /// A `msghdr` naming `iov` and this message's destination and control messages.
    fn header(&mut self, iov: &mut IoSlice<'_>) -> libc::msghdr {
        // SAFETY: an all-zero `msghdr` is valid; its fields are set below.
        let mut h: libc::msghdr = unsafe { mem::zeroed() };
        h.msg_iov = ptr::from_mut(iov).cast();
        h.msg_iovlen = 1;
        if let Some(name) = &mut self.name {
            h.msg_name = (&raw mut name.storage).cast();
            h.msg_namelen = name.len;
        }
        if self.control_len > 0 {
            h.msg_control = self.control.0.as_mut_ptr().cast();
            h.msg_controllen = self.control_len;
        }
        h
    }
}

/// Room for one received message's sender and control messages.
struct Incoming {
    name: RawAddr,
    control: Control,
}

impl Incoming {
    fn new() -> Self {
        Self {
            name: RawAddr::room(),
            control: Control::new(),
        }
    }

    /// A `msghdr` naming `iov`, this room's sender and its control buffer.
    fn header(&mut self, iov: &mut IoSliceMut<'_>) -> libc::msghdr {
        // SAFETY: an all-zero `msghdr` is valid; its fields are set below.
        let mut h: libc::msghdr = unsafe { mem::zeroed() };
        h.msg_iov = ptr::from_mut(iov).cast();
        h.msg_iovlen = 1;
        h.msg_name = (&raw mut self.name.storage).cast();
        h.msg_namelen = self.name.len;
        h.msg_control = self.control.0.as_mut_ptr().cast();
        h.msg_controllen = self.control.0.len();
        h
    }

    /// What arrived beside `len` bytes, read from the header the kernel filled.
    fn meta(&mut self, h: &libc::msghdr, len: usize) -> RecvMeta {
        meta_of(&mut self.name, &self.control, h, len)
    }
}

/// What arrived beside `len` bytes, read from header `h` the kernel filled and the sender's
/// address `name` and the control messages `control` it names. Descriptors a peer attached are
/// closed: a message's metadata has no place for them.
fn meta_of(name: &mut RawAddr, control: &Control, h: &libc::msghdr, len: usize) -> RecvMeta {
    name.len = h.msg_namelen;
    let mut meta = RecvMeta {
        len,
        from: match name.to_addr() {
            NetAddr::Ip(a) => Some(a),
            _ => None,
        },
        truncated: h.msg_flags & libc::MSG_TRUNC != 0,
        ..RecvMeta::default()
    };
    for (level, kind, data) in messages(control, h.msg_controllen) {
        match (level, kind) {
            (libc::IPPROTO_IP, libc::IP_PKTINFO) => {
                let info: libc::in_pktinfo = read(data);
                meta.dst = Some(IpAddr::V4(Ipv4Addr::from(info.ipi_addr.s_addr.to_ne_bytes())));
            }
            (libc::IPPROTO_IPV6, libc::IPV6_PKTINFO) => {
                let info: libc::in6_pktinfo = read(data);
                meta.dst = Some(IpAddr::V6(Ipv6Addr::from(info.ipi6_addr.s6_addr)));
            }
            (libc::IPPROTO_IP, libc::IP_TOS) => meta.ecn = Ecn::from_tos(read::<u8>(data)),
            (libc::IPPROTO_IPV6, libc::IPV6_TCLASS) => meta.ecn = Ecn::from_tos(read::<c_int>(data).to_ne_bytes()[0]),
            (libc::SOL_UDP, libc::UDP_GRO) => meta.stride = u16::try_from(read::<c_int>(data)).ok(),
            (libc::SOL_SOCKET, SCM_TIMESTAMPING) => {
                let [software, _, hardware]: [libc::timespec; 3] = stamps(data);
                meta.software_stamp = wall(software);
                meta.hardware_stamp = phc(hardware);
            }
            (libc::SOL_SOCKET, libc::SCM_RIGHTS) => close_rights(data),
            _ => {}
        }
    }
    meta
}

/// Closes the descriptors a peer attached to a message that has no place for them: the kernel
/// installed them in this process on receipt, close-on-exec (`MSG_CMSG_CLOEXEC`), and nothing
/// else owns them.
fn close_rights(data: &[u8]) {
    let (numbers, _) = data.as_chunks::<{ size_of::<c_int>() }>();
    for number in numbers {
        let fd = c_int::from_ne_bytes(*number);
        if fd >= 0 {
            // SAFETY: an `SCM_RIGHTS` entry is a descriptor the kernel just installed for this
            // receive, owned by no one else.
            drop(unsafe { OwnedFd::from_raw_fd(fd) });
        }
    }
}

/// The three stamps of an `SCM_TIMESTAMPING` message: software, (deprecated), raw hardware.
fn stamps(data: &[u8]) -> [libc::timespec; 3] {
    let at = |i: usize| read::<libc::timespec>(data.get(i * size_of::<libc::timespec>()..).unwrap_or_default());
    [at(0), at(1), at(2)]
}

/// A ring operation's message, laid out where the kernel reads it after the push: the header,
/// its one buffer (a slot), the peer's address and the control messages. Its header points into
/// itself, so it is made in place ([`put_send`](Self::put_send), [`put_recv`](Self::put_recv))
/// and never moved after.
#[repr(C)]
pub(crate) struct MsgRoom {
    header: libc::msghdr,
    iov: libc::iovec,
    name: RawAddr,
    control: Control,
}

impl MsgRoom {
    /// Makes at `at` the message of a send of the `len` bytes at `bytes`, to `to` (`None`: the
    /// connected peer) with `meta`'s source, ECN codepoint and segment size; `socket_v6` says
    /// the socket's family, read when neither `to` nor the source names one.
    ///
    /// # Safety
    ///
    /// `at` is valid for writes of a `MsgRoom` and aligned for one, and nothing reads or writes
    /// it until this returns.
    pub(crate) unsafe fn put_send(at: NonNull<Self>, meta: &SendMeta, to: Option<SocketAddr>, socket_v6: bool, bytes: NonNull<u8>, len: u32) {
        let mut control = Control::new();
        let control_len = control_of(meta, to, || Ok(socket_v6), &mut control).expect("invariant: a send's control messages fit (`SEND_CONTROL`)");
        // SAFETY: `at` is valid for a `MsgRoom` and aligned, and no one else uses it (this
        // function's contract).
        unsafe { at.write(Self::new(bytes.as_ptr(), len as usize, to.map(RawAddr::ip), control)) };
        // SAFETY: written just above; the `&mut` lives only for this call.
        let room = unsafe { &mut *at.as_ptr() };
        room.aim(to.is_some(), control_len);
    }

    /// Makes at `at` the message of a receive of at most `room` bytes into the slot the kernel
    /// picks, with room for the sender's address and for control messages.
    ///
    /// # Safety
    ///
    /// As [`put_send`](Self::put_send).
    pub(crate) unsafe fn put_recv(at: NonNull<Self>, room: u32) {
        // SAFETY: as `put_send`'s.
        unsafe { at.write(Self::new(ptr::null_mut(), room as usize, Some(RawAddr::room()), Control::new())) };
        // SAFETY: as `put_send`'s.
        let this = unsafe { &mut *at.as_ptr() };
        this.aim(true, this.control.0.len());
    }

    /// Reads what arrived beside the `len` bytes a receive made at `at` wrote, closing any
    /// descriptor a peer attached.
    ///
    /// # Safety
    ///
    /// `at` holds a receive's message made by [`put_recv`](Self::put_recv), which the kernel
    /// writes no more, and nothing else reads or writes it until this returns.
    pub(crate) unsafe fn received(at: NonNull<Self>, len: usize) -> RecvMeta {
        // SAFETY: a `MsgRoom` (this function's contract), every field plain integers, pointers or
        // bytes the kernel wrote within the lengths the header gave it.
        let room = unsafe { &mut *at.as_ptr() };
        let header = room.header;
        meta_of(&mut room.name, &room.control, &header, len)
    }

    /// A message of one buffer of `len` bytes at `base`, its header not yet aimed.
    fn new(base: *mut u8, len: usize, name: Option<RawAddr>, control: Control) -> Self {
        Self {
            // SAFETY: an all-zero `msghdr` is valid; `aim` sets its fields.
            header: unsafe { mem::zeroed() },
            iov: libc::iovec { iov_base: base.cast(), iov_len: len },
            name: name.unwrap_or_else(RawAddr::room),
            control,
        }
    }

    /// Points the header at the buffer, at the address when `named`, and at the first
    /// `control_len` bytes of the control buffer.
    fn aim(&mut self, named: bool, control_len: usize) {
        let h = &mut self.header;
        h.msg_iov = &raw mut self.iov;
        h.msg_iovlen = 1;
        if named {
            h.msg_name = (&raw mut self.name.storage).cast();
            h.msg_namelen = self.name.len;
        }
        if control_len > 0 {
            h.msg_control = self.control.0.as_mut_ptr().cast();
            h.msg_controllen = control_len;
        }
    }
}

/// `sendmsg(2)` of `msg` on `fd`: the bytes sent.
pub(crate) fn sendmsg(fd: BorrowedFd<'_>, msg: &SendMsg<'_>) -> io::Result<usize> {
    let mut out = Outgoing::of(fd, msg)?;
    let mut iov = IoSlice::new(msg.bytes);
    let h = out.header(&mut iov);
    // SAFETY: `h` names live buffers (`iov` over `msg.bytes`, `out`'s address and control),
    // which the kernel only reads.
    count(unsafe { libc::sendmsg(fd.as_raw_fd(), &raw const h, libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL | send_flags(msg.meta.flags)) })
}

/// The `MSG_*` flags of `flags`.
fn send_flags(flags: SendFlags) -> c_int {
    if flags.contains(SendFlags::ZEROCOPY) { libc::MSG_ZEROCOPY } else { 0 }
}

/// `recvmsg(2)` into `msg.buf` on `fd`, filling `msg.meta`: the bytes written.
pub(crate) fn recvmsg(fd: BorrowedFd<'_>, msg: &mut RecvMsg<'_>) -> io::Result<usize> {
    let mut room = Incoming::new();
    let mut iov = IoSliceMut::new(msg.buf);
    let mut h = room.header(&mut iov);
    // SAFETY: `h` names live, writable buffers (`iov` over `msg.buf`, `room`'s address and
    // control) of the lengths it states.
    let n = count(unsafe { libc::recvmsg(fd.as_raw_fd(), &raw mut h, libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC) })?;
    msg.meta = room.meta(&h, n);
    Ok(n)
}

/// `sendmmsg(2)` of the first [`BATCH`] of `msgs` on `fd`: the count of messages sent.
pub(crate) fn sendmmsg(fd: BorrowedFd<'_>, msgs: &[SendMsg<'_>]) -> io::Result<usize> {
    let msgs = &msgs[..msgs.len().min(BATCH)];
    // One call takes one set of flags for every message.
    let flags = msgs.first().map_or(SendFlags::empty(), |m| m.meta.flags);
    if msgs.iter().any(|m| m.meta.flags != flags) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a batch's messages differ in their send flags"));
    }
    let mut out: [Option<Outgoing>; BATCH] = [const { None }; BATCH];
    let mut iovs: [IoSlice<'_>; BATCH] = [IoSlice::new(&[]); BATCH];
    // SAFETY: an all-zero `mmsghdr` is valid; each used one is set below.
    let mut hs: [libc::mmsghdr; BATCH] = unsafe { mem::zeroed() };
    for (i, msg) in msgs.iter().enumerate() {
        iovs[i] = IoSlice::new(msg.bytes);
        out[i] = Some(Outgoing::of(fd, msg)?);
    }
    for (i, (o, iov)) in out.iter_mut().zip(iovs.iter_mut()).take(msgs.len()).enumerate() {
        if let Some(o) = o {
            hs[i].msg_hdr = o.header(iov);
        }
    }
    let n = u32::try_from(msgs.len()).expect("invariant: at most `BATCH` messages");
    // SAFETY: the first `n` headers name live buffers (the messages' bytes, `out`'s addresses and
    // controls), which the kernel only reads, and their counts it writes.
    let sent = unsafe { libc::sendmmsg(fd.as_raw_fd(), hs.as_mut_ptr(), n, libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL | send_flags(flags)) };
    usize::try_from(sent).map_err(|_| io::Error::last_os_error())
}

/// `recvmmsg(2)` into the first [`BATCH`] of `msgs` on `fd`, filling each one's `meta`: the
/// count of messages received.
pub(crate) fn recvmmsg(fd: BorrowedFd<'_>, msgs: &mut [RecvMsg<'_>]) -> io::Result<usize> {
    let used = msgs.len().min(BATCH);
    let mut rooms: [Incoming; BATCH] = array::from_fn(|_| Incoming::new());
    let mut iovs: [IoSliceMut<'_>; BATCH] = array::from_fn(|_| IoSliceMut::new(&mut []));
    // SAFETY: an all-zero `mmsghdr` is valid; each used one is set below.
    let mut hs: [libc::mmsghdr; BATCH] = unsafe { mem::zeroed() };
    for (i, msg) in msgs.iter_mut().take(used).enumerate() {
        iovs[i] = IoSliceMut::new(msg.buf);
    }
    for (i, (room, iov)) in rooms.iter_mut().zip(iovs.iter_mut()).take(used).enumerate() {
        hs[i].msg_hdr = room.header(iov);
    }
    let n = u32::try_from(used).expect("invariant: at most `BATCH` messages");
    // SAFETY: the first `n` headers name live, writable buffers of the lengths they state; no
    // timeout pointer.
    let got = unsafe { libc::recvmmsg(fd.as_raw_fd(), hs.as_mut_ptr(), n, libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC, ptr::null_mut()) };
    let got = usize::try_from(got).map_err(|_| io::Error::last_os_error())?.min(used);
    for (i, msg) in msgs.iter_mut().take(got).enumerate() {
        let len = usize::try_from(hs[i].msg_len).unwrap_or(usize::MAX);
        msg.meta = rooms[i].meta(&hs[i].msg_hdr, len);
    }
    Ok(got)
}

/// `recvmsg(2)` with `MSG_ERRQUEUE` on `fd`: the next transmit stamp, its send's number with
/// `OPT_ID`.
///
/// An entry that is not a stamp (an ICMP error, with `IP_RECVERR` on) answers its error, and a
/// socket of a family with no error queue (a Unix socket) `InvalidInput`. With the queue empty, a pending socket error answers that error, read and cleared as `SO_ERROR`
/// reads it, so a wait for a stamp ends on a socket whose error would keep it ready.
pub(crate) fn recv_errqueue(fd: BorrowedFd<'_>) -> io::Result<TxReport> {
    // A family with no error queue reads `MSG_ERRQUEUE` as an ordinary receive, and would take
    // the next datagram.
    let mut domain = [0u8; size_of::<c_int>()];
    getsockopt(fd, libc::SOL_SOCKET, libc::SO_DOMAIN, &mut domain)?;
    if !matches!(c_int::from_ne_bytes(domain), libc::AF_INET | libc::AF_INET6 | libc::AF_PACKET) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "only an IP or packet socket has an error queue"));
    }
    let mut room = Incoming::new();
    let mut packet = [0u8; 64];
    let mut iov = IoSliceMut::new(&mut packet);
    let mut h = room.header(&mut iov);
    // SAFETY: `h` names live, writable buffers of the lengths it states.
    match count(unsafe { libc::recvmsg(fd.as_raw_fd(), &raw mut h, libc::MSG_ERRQUEUE | libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC) }) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(socket_error(fd)?.unwrap_or(e)),
        Err(e) => return Err(e),
    }
    let mut stamp = TxStamp::default();
    for (level, kind, data) in messages(&room.control, h.msg_controllen) {
        match (level, kind) {
            (libc::SOL_SOCKET, SCM_TIMESTAMPING) => {
                let [software, _, hardware] = stamps(data);
                stamp.software = wall(software);
                stamp.hardware = phc(hardware);
            }
            (libc::IPPROTO_IP, IP_RECVERR) | (libc::IPPROTO_IPV6, IPV6_RECVERR) => {
                let err: libc::sock_extended_err = read(data);
                if err.ee_origin == SO_EE_ORIGIN_ZEROCOPY {
                    return Ok(TxReport::ZeroCopyDone {
                        sends: ZeroCopySends {
                            first: err.ee_info,
                            last: err.ee_data,
                        },
                        copied: err.ee_code & SO_EE_CODE_ZEROCOPY_COPIED != 0,
                    });
                }
                if err.ee_origin != libc::SO_EE_ORIGIN_TIMESTAMPING {
                    let errno = c_int::try_from(err.ee_errno).unwrap_or(libc::EIO);
                    return Err(io::Error::from_raw_os_error(errno));
                }
                stamp.id = Some(err.ee_data);
            }
            (libc::SOL_SOCKET, libc::SCM_RIGHTS) => close_rights(data),
            _ => {}
        }
    }
    Ok(TxReport::Stamp(stamp))
}

/// `getsockopt(SO_ERROR)`, which reads and clears the socket's pending error: `None` when there
/// is none.
fn socket_error(fd: BorrowedFd<'_>) -> io::Result<Option<io::Error>> {
    let mut value = [0u8; size_of::<c_int>()];
    getsockopt(fd, libc::SOL_SOCKET, libc::SO_ERROR, &mut value)?;
    Ok(match c_int::from_ne_bytes(value) {
        0 => None,
        errno => Some(io::Error::from_raw_os_error(errno)),
    })
}

#[cfg(test)]
mod tests {
    use core::{mem::MaybeUninit, ptr::NonNull};
    use std::net::{IpAddr, SocketAddr};

    use worldports::{Ecn, SendMeta};

    use super::{Control, MsgRoom, RawAddr, Writer, messages, read};

    /// A send's message, made in place, names its own address, bytes and control messages, the
    /// traffic class picked by the socket's family when nothing else names one.
    #[test]
    fn a_send_message_points_into_itself() {
        let mut room = Box::new(MaybeUninit::<MsgRoom>::uninit());
        let at = NonNull::from(&mut *room).cast::<MsgRoom>();
        let bytes = *b"SPX 4500P";
        let to: SocketAddr = "127.0.0.1:5912".parse().expect("an address");
        let meta = SendMeta {
            ecn: Ecn::Ect1,
            ..SendMeta::default()
        };
        // SAFETY: `at` is a live, aligned `MsgRoom`'s room, used by no one else.
        unsafe { MsgRoom::put_send(at, &meta, Some(to), false, NonNull::from(&bytes).cast(), 9) };
        // SAFETY: made just above.
        let room = unsafe { room.assume_init_ref() };
        let h = room.header;
        assert_eq!(h.msg_iov.cast_const(), (&raw const room.iov).cast());
        assert_eq!((room.iov.iov_base.cast_const(), room.iov.iov_len), (bytes.as_ptr().cast(), 9));
        assert_eq!(h.msg_name.cast_const(), (&raw const room.name.storage).cast());
        assert_eq!(room.name.to_addr(), worldports::NetAddr::Ip(to));
        let sent: Vec<_> = messages(&room.control, h.msg_controllen).map(|(l, k, d)| (l, k, read::<i32>(d))).collect();
        assert_eq!(sent, [(libc::IPPROTO_IP, libc::IP_TOS, 1)]);

        let mut room = Box::new(MaybeUninit::<MsgRoom>::uninit());
        let at = NonNull::from(&mut *room).cast::<MsgRoom>();
        // SAFETY: as above.
        unsafe { MsgRoom::put_send(at, &meta, None, true, NonNull::from(&bytes).cast(), 9) };
        // SAFETY: made just above.
        let room = unsafe { room.assume_init_ref() };
        assert!(room.header.msg_name.is_null(), "a connected socket's send names no address");
        let (level, kind, _) = messages(&room.control, room.header.msg_controllen).next().expect("one");
        assert_eq!((level, kind), (libc::IPPROTO_IPV6, libc::IPV6_TCLASS));
    }

    /// A receive's message, filled as the kernel fills it (through the header's pointers and
    /// into the header's lengths), reads back as its metadata, a control length past the buffer
    /// clipped to it.
    #[test]
    fn a_received_message_reads_back_its_metadata() {
        let mut room = Box::new(MaybeUninit::<MsgRoom>::uninit());
        let at = NonNull::from(&mut *room).cast::<MsgRoom>();
        // SAFETY: as above.
        unsafe { MsgRoom::put_recv(at, 4096) };
        // SAFETY: a place inside the room made just above; no reference is made.
        let header = unsafe { &raw mut (*at.as_ptr()).header };
        // SAFETY: made just above; read as the kernel reads it.
        let h = unsafe { header.read() };
        // SAFETY: the header's one buffer, made just above.
        let iov = unsafe { h.msg_iov.read() };
        assert!(iov.iov_base.is_null(), "the kernel picks the slot");
        assert_eq!(iov.iov_len, 4096);
        let from: SocketAddr = "127.0.0.1:6000".parse().expect("an address");
        let sender = RawAddr::ip(from);
        assert!(h.msg_namelen as usize >= size_of::<libc::sockaddr_in>());
        // SAFETY: the header names the room's own address storage, room for a `sockaddr_storage`.
        unsafe { h.msg_name.cast::<libc::sockaddr_storage>().write(sender.storage) };
        // SAFETY: the header names the room's control buffer, `msg_controllen` bytes of it.
        let control = unsafe { &mut *h.msg_control.cast::<Control>() };
        let mut w = Writer { control, len: 0 };
        w.push(libc::IPPROTO_IP, libc::IP_TOS, 3_u8).expect("room");
        w.push(libc::SOL_SOCKET, libc::SCM_RIGHTS, [-1_i32, -1]).expect("room");
        let back = libc::msghdr {
            msg_namelen: sender.len,
            msg_controllen: 4096,
            msg_flags: libc::MSG_TRUNC,
            ..h
        };
        // SAFETY: the room's header, which the kernel writes back as a `msghdr`.
        unsafe { header.write(back) };
        // SAFETY: a receive's message made by `put_recv`, which nothing else writes now.
        let meta = unsafe { MsgRoom::received(at, 4096) };
        assert_eq!((meta.len, meta.from, meta.ecn, meta.truncated), (4096, Some(from), Ecn::Ce, true));
        assert_eq!(meta.dst, None::<IpAddr>);
    }

    /// A control message written reads back with its level, type and value.
    #[test]
    fn a_control_message_reads_back_as_written() {
        let mut control = Control::new();
        let mut w = Writer { control: &mut control, len: 0 };
        w.push(libc::IPPROTO_IP, libc::IP_TOS, 2_i32).expect("room");
        w.push(libc::SOL_UDP, libc::UDP_SEGMENT, 1200_u16).expect("room");
        let len = w.len;
        let read_back: Vec<_> = messages(&control, len).map(|(l, k, d)| (l, k, d.len())).collect();
        assert_eq!(read_back, [(libc::IPPROTO_IP, libc::IP_TOS, 4), (libc::SOL_UDP, libc::UDP_SEGMENT, 2)]);
        let (_, _, data) = messages(&control, len).nth(1).expect("two");
        assert_eq!(read::<u16>(data), 1200);
    }

    /// A buffer too full for another control message refuses it.
    #[test]
    fn a_full_control_buffer_refuses_more() {
        let mut control = Control::new();
        let mut w = Writer { control: &mut control, len: 0 };
        let refused = (0..64).map(|_| w.push(libc::SOL_SOCKET, 37, [0_u64; 6])).find(Result::is_err);
        assert_eq!(refused.and_then(|r| r.err()).and_then(|e| e.raw_os_error()), Some(libc::ENOBUFS));
    }
}
