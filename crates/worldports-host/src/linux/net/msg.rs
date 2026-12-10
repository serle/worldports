//! Messages with their metadata: `sendmsg(2)`, `recvmsg(2)`, their batches (`sendmmsg(2)`,
//! `recvmmsg(2)`) and a transmit stamp from the error queue, each never waiting
//! (`MSG_DONTWAIT`), each on the stack.

use core::{array, ffi::c_int, iter, mem, ptr};
use std::{
    io::{self, IoSlice, IoSliceMut},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
};

use super::{Plain, RawAddr, count, getsockopt, opts::is_v6};
use worldports::{Ecn, NetAddr, PhcTime, RecvMeta, RecvMsg, SendMsg, TxStamp, WallTime};

/// The most messages one batch call carries; the count it answers says how many went.
pub(crate) const BATCH: usize = 32;

/// `SO_TIMESTAMPING`'s control message (`SCM_TIMESTAMPING`, the form whose times are 64-bit on
/// 64-bit targets).
const SCM_TIMESTAMPING: c_int = 37;
/// `IP_RECVERR`'s control message on the error queue.
const IP_RECVERR: c_int = 11;
/// `IPV6_RECVERR`'s control message on the error queue.
const IPV6_RECVERR: c_int = 25;

/// Room for the control messages one message carries: a packet-info, a traffic class, a segment
/// size and three stamps, each with its header.
#[derive(Clone, Copy)]
#[repr(C, align(8))]
struct Control([u8; 256]);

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

/// One message to send, as the kernel reads it: its destination and its control messages.
struct Outgoing {
    name: Option<RawAddr>,
    control: Control,
    control_len: usize,
}

impl Outgoing {
    /// The destination and control messages of `msg` on `fd`; an option IPv4 and IPv6 name
    /// differently follows the destination's family, or the source's, or the socket's.
    fn of(fd: BorrowedFd<'_>, msg: &SendMsg<'_>) -> io::Result<Self> {
        let meta = &msg.meta;
        let mut out = Self {
            name: meta.to.map(|to| RawAddr::of(&NetAddr::Ip(to))).transpose()?,
            control: Control::new(),
            control_len: 0,
        };
        let mut w = Writer { control: &mut out.control, len: 0 };
        let v6 = match (meta.to, meta.src) {
            (Some(to), _) => to.is_ipv6(),
            (None, Some(src)) => src.is_ipv6(),
            (None, None) if meta.ecn != Ecn::NotEct => is_v6(fd)?,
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
        out.control_len = w.len;
        Ok(out)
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
        self.name.len = h.msg_namelen;
        let mut meta = RecvMeta {
            len,
            from: match self.name.to_addr() {
                NetAddr::Ip(a) => Some(a),
                _ => None,
            },
            truncated: h.msg_flags & libc::MSG_TRUNC != 0,
            ..RecvMeta::default()
        };
        for (level, kind, data) in messages(&self.control, h.msg_controllen) {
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

/// `sendmsg(2)` of `msg` on `fd`: the bytes sent.
pub(crate) fn sendmsg(fd: BorrowedFd<'_>, msg: &SendMsg<'_>) -> io::Result<usize> {
    let mut out = Outgoing::of(fd, msg)?;
    let mut iov = IoSlice::new(msg.bytes);
    let h = out.header(&mut iov);
    // SAFETY: `h` names live buffers (`iov` over `msg.bytes`, `out`'s address and control),
    // which the kernel only reads.
    count(unsafe { libc::sendmsg(fd.as_raw_fd(), &raw const h, libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) })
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
    let sent = unsafe { libc::sendmmsg(fd.as_raw_fd(), hs.as_mut_ptr(), n, libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) };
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
pub(crate) fn recv_errqueue(fd: BorrowedFd<'_>) -> io::Result<TxStamp> {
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
    Ok(stamp)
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
    use super::{Control, Writer, messages, read};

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
