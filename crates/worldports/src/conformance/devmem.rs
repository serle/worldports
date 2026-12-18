//! devmem TCP where no card offers it: the binds refused, and a receive and a give-back on a
//! loopback connection, whose bytes are all copied.

use std::{
    format,
    io::{self, ErrorKind},
    vec,
    vec::Vec,
};

use super::{
    Breach,
    case::{Case, SOON},
    net::{ip_of, loopback},
};
use crate::{Clock, DevmemBinding, DevmemFragment, DevmemTokens, DmaBuf, Interest, MemfdFlags, Net, Os, SockOpt, World, errno_of};

const BIND_RX: &str = "net.devmem_bind_rx";
const BIND_TX: &str = "net.devmem_bind_tx";
const RECV: &str = "net.recv_devmem";
const DONTNEED: &str = "net.devmem_dontneed";
const SEND: &str = "net.send_devmem";
/// The kernel's `EINVAL`, which a refusal the world makes never carries.
const EINVAL: i32 = 22;
/// The kernel's `EOPNOTSUPP`, which a world that does not serve a call never carries.
const EOPNOTSUPP: i32 = 95;

/// Checks devmem TCP's refusals and its copied path.
///
/// A receive bind to interface `u32::MAX` is `PermissionDenied` for a program without
/// `CAP_NET_ADMIN`; with it, `NotFound`, and a receive bind to the loopback, which cannot restart
/// a queue over other memory, is `Unsupported`. A send bind, which asks no capability, is
/// `Unsupported` on the loopback, which cannot send from device memory. The binds are refused
/// before the dma-buf is read, so a memfd stands in for one.
///
/// On a loopback connection, `recv_devmem` answers the bytes sent, copied, as one linear
/// fragment of their length; giving back a token nobody holds frees none, and 129 runs, past
/// the kernel's 128, are `InvalidInput`. A devmem send of an empty range is `InvalidInput`, made
/// before any send; one on a socket without `SockOpt::ZeroCopy` is the kernel's `EINVAL`, even
/// with the range at bytes the program holds, and with it on, so is a binding id that names no
/// send binding.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
#[expect(unsafe_code, reason = "binds of memory the case never maps, and give-backs on a socket that holds no fragment")]
pub fn devmem_refusals<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net, os) = (Case::new("devmem_refusals", w.clock()), w.net(), w.os());
    let fd = case.setup("os.memfd_create", os.memfd_create(c"case-devmem", MemfdFlags::CLOEXEC))?;
    let buf = DmaBuf::from_exported(fd, os.page_size().get());
    let lo = case.setup("net.if_nametoindex", net.if_nametoindex("lo"))?;
    // SAFETY: the memfd standing in for a dma-buf is never mapped, so no reference points into
    // its memory whatever the card writes.
    match case.served(BIND_RX, unsafe { net.devmem_bind_rx(u32::MAX, &[0], &buf) }.map(|b| b.id()))? {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {}
        // SAFETY: as above.
        Err(e) if e.kind() == ErrorKind::NotFound => kernel_refused(&case, BIND_RX, unsafe { net.devmem_bind_rx(lo, &[0], &buf) }.map(|b| b.id()))?,
        other => return Err(case.breach(BIND_RX, format!("answered {other:?} for interface {}, not `PermissionDenied` or `NotFound`", u32::MAX))),
    }
    kernel_refused(&case, BIND_TX, net.devmem_bind_tx(lo, &buf).map(|b| b.id()))?;
    copied(w, &case)
}

/// Ensures `bound` is the kernel's `EOPNOTSUPP` on the loopback; any other `Unsupported` is a
/// world that does not serve `call`.
fn kernel_refused<C: Clock>(case: &Case<C>, call: &'static str, bound: io::Result<u32>) -> Result<(), Breach> {
    match bound {
        Err(e) if errno_of(&e) == Some(EOPNOTSUPP) => Ok(()),
        other => {
            let other = case.served(call, other)?;
            Err(case.breach(call, format!("answered {other:?} on the loopback, not `EOPNOTSUPP`")))
        }
    }
}

/// On a loopback connection: a receive answers one linear fragment; a give-back frees nothing,
/// and too many runs are refused.
#[expect(unsafe_code, reason = "give-backs on a socket that received no fragment into a dma-buf")]
fn copied<W: World>(w: &W, case: &Case<W::Clock>) -> Result<(), Breach> {
    let net = w.net();
    let l = case.setup("net.tcp_listen", net.tcp_listen(loopback(), 1, &[]))?;
    let at = ip_of(net, case, &l)?;
    let tx = case.setup("net.tcp_connect_by", net.tcp_connect_by(at, &[], case.after(SOON)))?;
    let tx = tx.ok_or_else(|| case.breach("net.tcp_connect_by", "answered `None` for a listening loopback port"))?;
    let rx = case.setup("net.tcp_accept_by", net.tcp_accept_by(&l, case.after(SOON)))?;
    let (rx, _) = rx.ok_or_else(|| case.breach("net.tcp_accept_by", "answered `None` with a connect queued"))?;
    case.setup("net.send_by", net.send_by(&tx, b"SPX 6050.25", case.after(SOON)))?;
    case.setup("net.poll_by", net.poll_by(&rx, Interest::READABLE, case.after(SOON)))?;
    let (mut buf, mut fragments) = ([0u8; 64], Vec::new());
    let got = case.setup(RECV, net.recv_devmem(&rx, &mut buf, &mut fragments))?;
    case.ensure(got == Some(11) && &buf[..11] == b"SPX 6050.25" && fragments == [DevmemFragment::Linear { len: 11 }], RECV, || {
        format!("answered {got:?} and {fragments:?} for 11 copied bytes")
    })?;
    // SAFETY: the socket received only copied bytes, so token 7 names no fragment of it.
    let freed = case.setup(DONTNEED, unsafe { net.devmem_dontneed(&rx, &[DevmemTokens::one(7)]) })?;
    case.ensure(freed == 0, DONTNEED, || format!("freed {freed} tokens where none was held"))?;
    let many = vec![DevmemTokens::one(7); 129];
    // SAFETY: as above.
    let refused = case.served(DONTNEED, unsafe { net.devmem_dontneed(&rx, &many) })?;
    case.ensure(matches!(&refused, Err(e) if e.kind() == ErrorKind::InvalidInput), DONTNEED, || {
        format!("answered {refused:?} for 129 runs, not `InvalidInput`")
    })?;
    sent(w, case, &tx)
}

/// On a loopback connection, with a binding id no bind answered: the devmem sends the world
/// refuses, then the one the kernel refuses.
#[expect(unsafe_code, reason = "devmem sends over loopback, whose route has scatter-gather, with no key on the socket")]
fn sent<W: World>(w: &W, case: &Case<W::Clock>, tx: &<W::Net as Net>::TcpStream) -> Result<(), Breach> {
    let net = w.net();
    let (a, b) = case.setup("net.unix_seqpacket_pair", net.unix_seqpacket_pair())?;
    case.setup("net.send_fds", net.send_fds(&a, &[&a], b"SPX"))?;
    let got = case.setup("net.recv_fds", net.recv_fds(&b, &mut [0; 8], 1))?;
    let fd = got
        .and_then(|(_, mut fds)| fds.pop())
        .ok_or_else(|| case.breach("net.recv_fds", "answered no descriptor for one sent"))?;
    let binding = DevmemBinding::new(u32::MAX, fd);
    // SAFETY: a loopback connection with no TCP-MD5 or TCP-AO key and no IPsec, over `lo`,
    // whose scatter-gather is on; and the id names no send binding.
    let empty = case.served(SEND, unsafe { net.send_devmem(tx, &binding, 64..64) })?;
    case.ensure(matches!(&empty, Err(e) if e.kind() == ErrorKind::InvalidInput && e.raw_os_error().is_none()), SEND, || {
        format!("answered {empty:?} for an empty range, not the world's `InvalidInput`")
    })?;
    // The range is the address of bytes this program holds: a kernel that read the iovec as an
    // address would send them and answer 64.
    let held = [0x5au8; 64];
    let at = held.as_ptr().addr() as u64;
    // SAFETY: as above.
    let off = case.served(SEND, unsafe { net.send_devmem(tx, &binding, at..at + 64) })?;
    case.ensure(matches!(&off, Err(e) if errno_of(e) == Some(EINVAL)), SEND, || {
        format!("answered {off:?} on a socket without `ZeroCopy`, not the kernel's `EINVAL`")
    })?;
    case.setup("net.setsockopt", net.setsockopt(tx, SockOpt::ZeroCopy(true)))?;
    // SAFETY: as above.
    let unbound = case.served(SEND, unsafe { net.send_devmem(tx, &binding, 0..64) })?;
    case.ensure(matches!(&unbound, Err(e) if e.raw_os_error() == Some(EINVAL)), SEND, || {
        format!("answered {unbound:?} for a binding id no bind answered, not `EINVAL`")
    })
}
