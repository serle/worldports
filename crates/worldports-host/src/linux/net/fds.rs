//! Descriptors passed over a Unix socket (`SCM_RIGHTS`).

use core::{
    ffi::c_int,
    mem::{self, MaybeUninit},
    ptr,
};
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    vec,
    vec::Vec,
};

use worldports::FdsTruncated;

/// `sendmsg(2)` of `bytes` with `fds` as `SCM_RIGHTS`, never waiting (`MSG_DONTWAIT`).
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
    let r = unsafe { libc::sendmsg(socket.as_raw_fd(), &raw const msg, libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) };
    usize::try_from(r).map_err(|_| io::Error::last_os_error())
}

/// The most descriptors one message carries (the kernel's `SCM_MAX_FD`).
const MAX_FDS: usize = 253;

/// The words of a control buffer with room for [`MAX_FDS`] descriptors behind their header.
const CONTROL: usize = (size_of::<libc::cmsghdr>() + MAX_FDS * size_of::<c_int>()).div_ceil(size_of::<u64>());

/// [`recv_fds_into`], with the descriptors in a `Vec`.
pub(crate) fn recv_fds(socket: BorrowedFd<'_>, buf: &mut [u8], max_fds: usize) -> io::Result<(usize, Vec<OwnedFd>)> {
    let mut fds = vec![];
    let n = recv_fds_into(socket, buf, max_fds, |fd| fds.push(fd))?;
    Ok((n, fds))
}

/// Receives into `buf`, handing `take` each of at most `max_fds` descriptors, close-on-exec
/// (`recvmsg(2)`, never waiting). The control buffer is on the stack, so nothing is allocated; a
/// message whose descriptors were cut (`MSG_CTRUNC`) or whose bytes were (`MSG_TRUNC`) is
/// `FdsTruncated<OwnedFd>`, which the typed call gives its own descriptors, and `take` is handed
/// none.
pub(crate) fn recv_fds_into(socket: BorrowedFd<'_>, buf: &mut [u8], max_fds: usize, take: impl FnMut(OwnedFd)) -> io::Result<usize> {
    let mut control = MaybeUninit::<[u64; CONTROL]>::uninit();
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
    msg.msg_controllen = match max_fds.min(MAX_FDS) {
        0 => 0,
        fds => size_of::<libc::cmsghdr>() + fds * size_of::<c_int>(),
    };
    // SAFETY: `msg` names live, writable buffers the kernel fills; `msg_controllen` is at most
    // `control`'s size.
    let n = unsafe { libc::recvmsg(socket.as_raw_fd(), &raw mut msg, libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC) };
    let n = usize::try_from(n).map_err(|_| io::Error::last_os_error())?;
    let (bytes_cut, fds_cut) = (msg.msg_flags & libc::MSG_TRUNC != 0, msg.msg_flags & libc::MSG_CTRUNC != 0);
    if !bytes_cut && !fds_cut {
        // SAFETY: the `recvmsg` above filled `msg`, whose `control` is live, and its descriptors
        // are taken here alone.
        unsafe { take_rights(&msg, take) };
        return Ok(n);
    }
    let mut fds = vec![];
    // SAFETY: as above; the branch that returned took none.
    unsafe { take_rights(&msg, |fd| fds.push(fd)) };
    Err(io::Error::other(if bytes_cut {
        FdsTruncated::bytes_cut(n, fds).with_fds_cut(fds_cut)
    } else {
        FdsTruncated::new(n, fds)
    }))
}

/// Hands `take` each descriptor of `msg`'s `SCM_RIGHTS` messages, in order.
///
/// # Safety
/// A successful `recvmsg` filled `msg`, whose control buffer is still live, and its descriptors
/// are taken this once.
unsafe fn take_rights(msg: &libc::msghdr, mut take: impl FnMut(OwnedFd)) {
    // SAFETY: `msg` was filled by the kernel; the first header, if any, is inside its control
    // buffer.
    let mut cmsg = unsafe { libc::CMSG_FIRSTHDR(msg) };
    while !cmsg.is_null() {
        // SAFETY: `cmsg` is a header the kernel wrote inside the control buffer.
        let h = unsafe { cmsg.read_unaligned() };
        if h.cmsg_level == libc::SOL_SOCKET && h.cmsg_type == libc::SCM_RIGHTS {
            let count = h.cmsg_len.saturating_sub(size_of::<libc::cmsghdr>()) / size_of::<c_int>();
            // SAFETY: the header's data follows it inside the control buffer.
            let data = unsafe { libc::CMSG_DATA(cmsg) };
            for i in 0..count {
                // SAFETY: `data` holds `count` descriptors the kernel installed in this process.
                let raw = unsafe { data.wrapping_add(i * size_of::<c_int>()).cast::<c_int>().read_unaligned() };
                if raw >= 0 {
                    // SAFETY: the kernel installed `raw` in this process for this call, and the
                    // caller takes it this once, so nobody else owns it.
                    take(unsafe { OwnedFd::from_raw_fd(raw) });
                }
            }
        }
        // SAFETY: `cmsg` is a header inside `msg`'s control buffer.
        cmsg = unsafe { libc::CMSG_NXTHDR(msg, cmsg) };
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{self, Write as _},
        os::{fd::AsFd, unix::net::UnixStream},
    };

    use super::{CONTROL, MAX_FDS, recv_fds, send_fds};

    // The sizes are written out to be constants; these are the C macros' own.
    #[test]
    fn the_control_buffer_is_cmsg_space_of_the_most_descriptors() {
        let bytes = u32::try_from(MAX_FDS * 4).expect("fits");
        // SAFETY: CMSG_SPACE computes a size; no pointer argument.
        assert_eq!(CONTROL * 8, usize::try_from(unsafe { libc::CMSG_SPACE(bytes) }).expect("fits"));
        // SAFETY: as above.
        assert_eq!(size_of::<libc::cmsghdr>(), usize::try_from(unsafe { libc::CMSG_LEN(0) }).expect("fits"));
    }

    // Room for more descriptors than one message carries is room for a whole message, and one
    // more descriptor than that is the send's own error.
    #[test]
    #[cfg_attr(miri, ignore = "real sockets")]
    fn the_most_descriptors_of_a_message_fit() -> io::Result<()> {
        let (mut a, b) = UnixStream::pair()?;
        a.write_all(b"SPX")?;
        assert_eq!(send_fds(a.as_fd(), &[a.as_fd(); MAX_FDS], b"!")?, 1);
        let (n, fds) = recv_fds(b.as_fd(), &mut [0; 8], usize::MAX)?;
        assert_eq!((n, fds.len()), (4, MAX_FDS));
        let refused = send_fds(a.as_fd(), &[a.as_fd(); MAX_FDS + 1], b"!").expect_err("past SCM_MAX_FD");
        assert_eq!(refused.raw_os_error(), Some(libc::EINVAL));
        Ok(())
    }
}
