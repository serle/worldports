//! The Unix-socket calls `Os` makes: a socket pair, bind, connect and accept on a path, and
//! descriptors passed over a socket (`SCM_RIGHTS`).
//!
//! Design: .notes/design/WORLDPORTS.md §02

use core::{ffi::c_int, mem, ptr};
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    vec,
    vec::Vec,
};

use super::{check, owned};
use worldports::FdsTruncated;

/// `socketpair(2)` `AF_UNIX` `SOCK_SEQPACKET`, close-on-exec.
pub(crate) fn unix_pair() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as c_int; 2];
    // SAFETY: `fds` holds two writable descriptors.
    check(unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr()) })?;
    // SAFETY: `socketpair` succeeded, so `fds[0]` is a new descriptor nobody else owns.
    let a = unsafe { owned(fds[0])? };
    // SAFETY: as `fds[0]`.
    let b = unsafe { owned(fds[1])? };
    Ok((a, b))
}
/// A `sockaddr_un` for `path` (at most 107 bytes).
fn sockaddr(path: &[u8]) -> io::Result<(libc::sockaddr_un, libc::socklen_t)> {
    // SAFETY: an all-zero `sockaddr_un` is valid.
    let mut a: libc::sockaddr_un = unsafe { mem::zeroed() };
    if path.len() >= a.sun_path.len() {
        return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
    }
    a.sun_family = libc::sa_family_t::try_from(libc::AF_UNIX).unwrap_or(1);
    for (d, s) in a.sun_path.iter_mut().zip(path) {
        *d = libc::c_char::from_ne_bytes([*s]);
    }
    let len = libc::socklen_t::try_from(mem::offset_of!(libc::sockaddr_un, sun_path) + path.len() + 1).unwrap_or(0);
    Ok((a, len))
}
/// A new `AF_UNIX` `SOCK_SEQPACKET` socket, close-on-exec.
fn unix_socket() -> io::Result<OwnedFd> {
    // SAFETY: no pointer argument; the descriptor returned is new.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    unsafe { owned(fd) }
}
/// `bind(2)` to `path` and `listen(2)`.
pub(crate) fn unix_bind(path: &[u8]) -> io::Result<OwnedFd> {
    let s = unix_socket()?;
    let (a, len) = sockaddr(path)?;
    // SAFETY: `a` is a live `sockaddr_un` of `len` bytes.
    check(unsafe { libc::bind(s.as_raw_fd(), (&raw const a).cast(), len) })?;
    // SAFETY: no pointer argument.
    check(unsafe { libc::listen(s.as_raw_fd(), 16) })?;
    Ok(s)
}
/// `connect(2)` to `path`.
pub(crate) fn unix_connect(path: &[u8]) -> io::Result<OwnedFd> {
    let s = unix_socket()?;
    let (a, len) = sockaddr(path)?;
    // SAFETY: `a` is a live `sockaddr_un` of `len` bytes.
    check(unsafe { libc::connect(s.as_raw_fd(), (&raw const a).cast(), len) })?;
    Ok(s)
}
/// `accept4(2)`, close-on-exec.
pub(crate) fn unix_accept(listener: BorrowedFd<'_>) -> io::Result<OwnedFd> {
    // SAFETY: null address arguments: the peer's address is not asked for.
    let fd = unsafe { libc::accept4(listener.as_raw_fd(), ptr::null_mut(), ptr::null_mut(), libc::SOCK_CLOEXEC) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    unsafe { owned(fd) }
}
/// `sendmsg(2)` of `bytes` with `fds` as `SCM_RIGHTS`.
pub(crate) fn send_fds(socket: BorrowedFd<'_>, fds: &[BorrowedFd<'_>], bytes: &[u8]) -> io::Result<usize> {
    let raw: Vec<c_int> = fds.iter().map(AsRawFd::as_raw_fd).collect();
    let data_len = u32::try_from(size_of_val(raw.as_slice())).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: CMSG_SPACE computes a size; no pointer argument.
    let space = usize::try_from(unsafe { libc::CMSG_SPACE(data_len) }).unwrap_or(0);
    let mut control = vec![0_u64; space.div_ceil(8)];
    let mut iov = libc::iovec {
        iov_base: bytes.as_ptr().cast_mut().cast(),
        iov_len: bytes.len(),
    };
    // SAFETY: an all-zero `msghdr` is valid; its fields are set below.
    let mut msg: libc::msghdr = unsafe { mem::zeroed() };
    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;
    if !raw.is_empty() {
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = space;
        // SAFETY: `msg` names a control buffer of `space` bytes, enough for one header.
        let cmsg = unsafe { libc::CMSG_FIRSTHDR(&raw const msg) };
        // SAFETY: CMSG_LEN computes a size; no pointer argument.
        let cmsg_len = usize::try_from(unsafe { libc::CMSG_LEN(data_len) }).unwrap_or(0);
        // SAFETY: `cmsg` points to the first header inside `control`, aligned and writable.
        unsafe {
            cmsg.write(libc::cmsghdr {
                cmsg_len,
                cmsg_level: libc::SOL_SOCKET,
                cmsg_type: libc::SCM_RIGHTS,
            });
        }
        // SAFETY: the header's data follows it inside `control`, with room for `raw`'s bytes.
        let data = unsafe { libc::CMSG_DATA(cmsg) };
        // SAFETY: `data` has room for `raw.len()` descriptors (CMSG_SPACE above); unaligned copy.
        unsafe { ptr::copy_nonoverlapping(raw.as_ptr().cast::<u8>(), data, size_of_val(raw.as_slice())) };
    }
    // SAFETY: `msg` names live buffers (`iov` over `bytes`, `control`), read by the kernel.
    let r = unsafe { libc::sendmsg(socket.as_raw_fd(), &raw const msg, libc::MSG_NOSIGNAL) };
    usize::try_from(r).map_err(|_| io::Error::last_os_error())
}
/// Receives one message into `buf` with at most `max_fds` descriptors, close-on-exec
/// (`recvmsg(2)`); a message whose descriptors were cut (`MSG_CTRUNC`) is
/// `FdsTruncated<OwnedFd>`, which the typed call gives its own descriptors.
pub(crate) fn recv_fds(socket: BorrowedFd<'_>, buf: &mut [u8], max_fds: usize) -> io::Result<(usize, Vec<OwnedFd>)> {
    let einval = || io::Error::from_raw_os_error(libc::EINVAL);
    let bytes = max_fds.checked_mul(size_of::<c_int>()).ok_or_else(einval)?;
    let data_len = u32::try_from(bytes).map_err(|_| einval())?;
    // SAFETY: CMSG_SPACE computes a size; no pointer argument.
    let space = usize::try_from(unsafe { libc::CMSG_SPACE(data_len.max(1)) }).unwrap_or(0);
    // CMSG_SPACE narrows its sum to `c_uint`: a space short of the data wrapped.
    if space < bytes {
        return Err(einval());
    }
    let mut control = vec![0_u64; space.div_ceil(8)];
    let mut iov = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: buf.len(),
    };
    // SAFETY: an all-zero `msghdr` is valid; its fields are set below.
    let mut msg: libc::msghdr = unsafe { mem::zeroed() };
    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast();
    // Room for exactly `max_fds` descriptors: `CMSG_SPACE` pads to 8 bytes, which would let one
    // more arrive; none at all when `max_fds` is 0, so any descriptor sent is `MSG_CTRUNC`.
    msg.msg_controllen = if max_fds == 0 {
        0
    } else {
        // SAFETY: CMSG_LEN computes a size; no pointer argument.
        usize::try_from(unsafe { libc::CMSG_LEN(data_len) }).unwrap_or(0)
    };
    // SAFETY: `msg` names live, writable buffers the kernel fills.
    let n = unsafe { libc::recvmsg(socket.as_raw_fd(), &raw mut msg, libc::MSG_CMSG_CLOEXEC) };
    let n = usize::try_from(n).map_err(|_| io::Error::last_os_error())?;
    let mut fds = vec![];
    // SAFETY: `msg` was filled by the kernel; the first header, if any, is inside `control`.
    let mut cmsg = unsafe { libc::CMSG_FIRSTHDR(&raw const msg) };
    while !cmsg.is_null() {
        // SAFETY: `cmsg` is a header the kernel wrote inside `control`.
        let h = unsafe { cmsg.read_unaligned() };
        if h.cmsg_level == libc::SOL_SOCKET && h.cmsg_type == libc::SCM_RIGHTS {
            // SAFETY: CMSG_LEN computes a size; no pointer argument.
            let header = usize::try_from(unsafe { libc::CMSG_LEN(0) }).unwrap_or(0);
            let count = h.cmsg_len.saturating_sub(header) / size_of::<c_int>();
            // SAFETY: the header's data follows it inside `control`.
            let data = unsafe { libc::CMSG_DATA(cmsg) };
            for i in 0..count {
                // SAFETY: `data` holds `count` descriptors the kernel installed in this process.
                let raw = unsafe { data.wrapping_add(i * size_of::<c_int>()).cast::<c_int>().read_unaligned() };
                if raw >= 0 {
                    // SAFETY: the kernel installed `raw` in this process for this call; nobody
                    // else owns it. Each is owned at once, so an early return closes the rest.
                    fds.push(unsafe { OwnedFd::from_raw_fd(raw) });
                }
            }
        }
        // SAFETY: `cmsg` is a header inside `msg`'s control buffer.
        cmsg = unsafe { libc::CMSG_NXTHDR(&raw const msg, cmsg) };
    }
    if msg.msg_flags & libc::MSG_CTRUNC != 0 {
        return Err(io::Error::other(FdsTruncated::new(n, fds)));
    }
    Ok((n, fds))
}

#[cfg(test)]
mod tests {
    use std::{io, os::fd::AsFd};

    use super::recv_fds;

    /// A descriptor count whose control buffer overflows is EINVAL, before any call.
    #[test]
    #[cfg_attr(miri, ignore = "names a real descriptor")]
    fn a_descriptor_count_past_the_buffers_size_is_einval() {
        let stdin = io::stdin();
        for max_fds in [usize::MAX, usize::MAX / 4 + 1, usize::try_from(u32::MAX / 4).expect("fits")] {
            let e = recv_fds(stdin.as_fd(), &mut [], max_fds).expect_err("refused");
            assert_eq!(e.raw_os_error(), Some(libc::EINVAL), "{max_fds}");
        }
    }
}
