//! devmem TCP's socket calls: the send from a dma-buf, the receive that answers dma-buf
//! fragments, and the give-back. The control messages are built and parsed as bytes, so only the
//! socket calls are `unsafe`.

use core::{ffi::c_int, mem, ops::Range};
use std::{
    io::{self, IoSliceMut},
    os::fd::{AsRawFd, BorrowedFd},
    vec::Vec,
};

use worldports::{DevmemFragment, DevmemTokens};

/// `MSG_SOCK_DEVMEM`: a receive that may answer dma-buf fragments.
const MSG_SOCK_DEVMEM: c_int = 0x0200_0000;
/// `SO_DEVMEM_LINEAR` (`SCM_DEVMEM_LINEAR`): bytes copied into the receive's buffer.
const SO_DEVMEM_LINEAR: c_int = 78;
/// `SO_DEVMEM_DMABUF` (`SCM_DEVMEM_DMABUF`): bytes left in a bound dma-buf.
const SO_DEVMEM_DMABUF: c_int = 79;
/// `SO_DEVMEM_DONTNEED`: tokens given back.
const SO_DEVMEM_DONTNEED: c_int = 80;
/// The most fragments one receive answers: the control room holds this many messages.
const FRAGMENTS: usize = 64;
/// The length of `struct cmsghdr`.
const CMSG_HEADER: usize = size_of::<libc::cmsghdr>();
/// The length of `struct dmabuf_cmsg`.
const DMABUF_CMSG: usize = 24;

// The control messages are written and read by hand at the offsets of 64-bit Linux's `struct
// cmsghdr`: `cmsg_len` (a `size_t`) at 0, `cmsg_level` at 8, `cmsg_type` at 12, data at 16.
const _: () = {
    assert!(CMSG_HEADER == 16);
    assert!(size_of::<usize>() == 8);
    assert!(core::mem::offset_of!(libc::cmsghdr, cmsg_len) == 0);
    assert!(core::mem::offset_of!(libc::cmsghdr, cmsg_level) == 8);
    assert!(core::mem::offset_of!(libc::cmsghdr, cmsg_type) == 12);
    assert!(align_of::<libc::cmsghdr>() <= align_of::<Control>());
};
/// The control room's length: [`FRAGMENTS`] messages, each `CMSG_SPACE(sizeof(struct dmabuf_cmsg))`.
const ROOM: usize = FRAGMENTS * (CMSG_HEADER + DMABUF_CMSG);

/// The room of one `SCM_DEVMEM_DMABUF` message a send makes: `CMSG_SPACE(sizeof(__u32))`.
const ONE_ID: usize = CMSG_HEADER + align(4);

/// The room of a send's one control message, aligned as `struct cmsghdr` is.
#[repr(C, align(8))]
struct OneId([u8; ONE_ID]);

/// The control room, aligned as `struct cmsghdr` is.
#[repr(C, align(8))]
struct Control([u8; ROOM]);

/// Rounds `n` up to a control message's alignment, that of `size_t`.
const fn align(n: usize) -> usize {
    let a = size_of::<usize>();
    (n + a - 1) & !(a - 1)
}

/// The `N` bytes of `bytes` at `at`.
fn field<const N: usize>(bytes: &[u8], at: usize) -> [u8; N] {
    bytes[at..at + N].try_into().expect("invariant: the caller checked the length")
}

/// Appends the devmem fragments of control messages `control` to `out`, in order: a message of
/// another kind, or one too short, is skipped.
fn fragments_of(control: &[u8], out: &mut Vec<DevmemFragment>) {
    let mut at = 0;
    while at + CMSG_HEADER <= control.len() {
        let len = usize::from_ne_bytes(field(control, at));
        let level = c_int::from_ne_bytes(field(control, at + size_of::<usize>()));
        let ty = c_int::from_ne_bytes(field(control, at + size_of::<usize>() + 4));
        if len < CMSG_HEADER || at + len > control.len() {
            return;
        }
        let data = &control[at + CMSG_HEADER..at + len];
        if level == libc::SOL_SOCKET && data.len() >= DMABUF_CMSG {
            let offset = u64::from_ne_bytes(field(data, 0));
            let size = u32::from_ne_bytes(field(data, 8));
            let token = u32::from_ne_bytes(field(data, 12));
            let binding = u32::from_ne_bytes(field(data, 16));
            match ty {
                SO_DEVMEM_LINEAR => out.push(DevmemFragment::Linear { len: size }),
                SO_DEVMEM_DMABUF => out.push(DevmemFragment::DmaBuf { offset, len: size, token, binding }),
                _ => {}
            }
        }
        at += align(len);
    }
}

/// `recvmsg(2)` with `MSG_SOCK_DEVMEM` on `fd` into `buf`, appending its fragments to
/// `fragments`: the bytes received, copied and left in a dma-buf. Bytes received with no
/// control message (a queue not bound) are one linear fragment.
pub(crate) fn recv_devmem(fd: BorrowedFd<'_>, buf: &mut [u8], fragments: &mut Vec<DevmemFragment>) -> io::Result<usize> {
    let mut control = Control([0; ROOM]);
    let mut iov = IoSliceMut::new(buf);
    // SAFETY: an all-zero `msghdr` is valid: no address, no buffers.
    let mut h: libc::msghdr = unsafe { mem::zeroed() };
    h.msg_iov = (&raw mut iov).cast();
    h.msg_iovlen = 1;
    h.msg_control = control.0.as_mut_ptr().cast();
    h.msg_controllen = ROOM;
    // SAFETY: `h` names live, writable buffers (`iov` over `buf`, `control`) of the lengths it
    // states; the kernel writes at most those lengths.
    let n = unsafe { libc::recvmsg(fd.as_raw_fd(), &raw mut h, libc::MSG_DONTWAIT | MSG_SOCK_DEVMEM) };
    let n = usize::try_from(n).map_err(|_| io::Error::last_os_error())?;
    let before = fragments.len();
    let written = h.msg_controllen.min(ROOM);
    fragments_of(&control.0[..written], fragments);
    if n > 0 && fragments.len() == before {
        fragments.push(DevmemFragment::Linear {
            len: u32::try_from(n).unwrap_or(u32::MAX),
        });
    }
    Ok(n)
}

/// `sendmsg(2)` with `MSG_ZEROCOPY` on `fd` of bytes `range` of the dma-buf send binding `binding`
/// holds, named by an `SCM_DEVMEM_DMABUF` control message, the iovec's base being the range's
/// offset into the dma-buf: the bytes the kernel took. An empty range is `InvalidInput`, refused
/// before the send. On a socket without `SO_ZEROCOPY` the kernel refuses a message naming a
/// binding with `EINVAL` (`tcp_sendmsg_locked`).
///
/// # Safety
///
/// The socket's route offers scatter-gather (no TCP-MD5 or TCP-AO key, no `IPsec` without offload,
/// the interface's `sg` on): without it the kernel copies the iovec from this program's addresses.
pub(crate) unsafe fn send_devmem(fd: BorrowedFd<'_>, binding: u32, range: Range<u64>) -> io::Result<usize> {
    let len = range.end.checked_sub(range.start).filter(|n| *n > 0).and_then(|n| usize::try_from(n).ok());
    let (Some(len), Ok(offset)) = (len, usize::try_from(range.start)) else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "an empty devmem range"));
    };
    let mut control = OneId([0; ONE_ID]);
    control.0[..size_of::<usize>()].copy_from_slice(&(CMSG_HEADER + 4).to_ne_bytes());
    control.0[size_of::<usize>()..size_of::<usize>() + 4].copy_from_slice(&libc::SOL_SOCKET.to_ne_bytes());
    control.0[size_of::<usize>() + 4..CMSG_HEADER].copy_from_slice(&SO_DEVMEM_DMABUF.to_ne_bytes());
    control.0[CMSG_HEADER..CMSG_HEADER + 4].copy_from_slice(&binding.to_ne_bytes());
    // The base is an offset into the dma-buf, not an address: it carries no provenance.
    let mut iov = libc::iovec {
        iov_base: core::ptr::without_provenance_mut(offset),
        iov_len: len,
    };
    // SAFETY: an all-zero `msghdr` is valid: no address, no buffers.
    let mut h: libc::msghdr = unsafe { mem::zeroed() };
    h.msg_iov = &raw mut iov;
    h.msg_iovlen = 1;
    h.msg_control = control.0.as_mut_ptr().cast();
    h.msg_controllen = ONE_ID;
    // SAFETY: `h` names `control`, live and readable for its length; with `SO_ZEROCOPY` on and the
    // control message naming a binding, the kernel refuses an id that names no send binding, and
    // over a route with scatter-gather (this fn's contract) reads the iovec as a range of the
    // dma-buf, not of this program's memory.
    let n = unsafe { libc::sendmsg(fd.as_raw_fd(), &raw const h, libc::MSG_ZEROCOPY | libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) };
    usize::try_from(n).map_err(|_| io::Error::last_os_error())
}

/// `setsockopt(SO_DEVMEM_DONTNEED)` of `tokens` on `fd`: the count of tokens freed.
///
/// # Safety
///
/// Each token is one the caller received on `fd` and still holds, given back once, and nothing
/// reads its bytes after: the card may write them again.
pub(crate) unsafe fn devmem_dontneed(fd: BorrowedFd<'_>, tokens: &[DevmemTokens]) -> io::Result<usize> {
    let len = libc::socklen_t::try_from(size_of_val(tokens)).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: `tokens` is readable for `len` bytes, and `DevmemTokens` is `#[repr(C)]` with the
    // fields of `struct dmabuf_token` in its order; the kernel only reads them.
    let n = unsafe { libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, SO_DEVMEM_DONTNEED, tokens.as_ptr().cast(), len) };
    usize::try_from(n).map_err(|_| io::Error::last_os_error())
}

#[cfg(test)]
mod tests {
    use super::{CMSG_HEADER, SO_DEVMEM_DMABUF, SO_DEVMEM_LINEAR, align, fragments_of};
    use worldports::DevmemFragment;

    /// One control message of `ty` carrying a `struct dmabuf_cmsg`, as the kernel writes it.
    fn message(ty: i32, offset: u64, size: u32, token: u32, id: u32) -> Vec<u8> {
        let mut m = Vec::new();
        m.extend_from_slice(&(CMSG_HEADER + 24).to_ne_bytes());
        m.extend_from_slice(&libc::SOL_SOCKET.to_ne_bytes());
        m.extend_from_slice(&ty.to_ne_bytes());
        m.extend_from_slice(&offset.to_ne_bytes());
        for v in [size, token, id, 0] {
            m.extend_from_slice(&v.to_ne_bytes());
        }
        m.resize(align(m.len()), 0);
        m
    }

    #[test]
    fn a_receives_control_reads_as_its_fragments_in_order() {
        let mut control = message(SO_DEVMEM_LINEAR, 0, 66, 0, 0);
        control.extend(message(SO_DEVMEM_DMABUF, 8_192, 4_030, 17, 3));
        control.extend(message(SO_DEVMEM_DMABUF, 12_288, 1_448, 18, 3));
        let mut out = Vec::new();
        fragments_of(&control, &mut out);
        assert_eq!(
            out,
            [
                DevmemFragment::Linear { len: 66 },
                DevmemFragment::DmaBuf {
                    offset: 8_192,
                    len: 4_030,
                    token: 17,
                    binding: 3
                },
                DevmemFragment::DmaBuf {
                    offset: 12_288,
                    len: 1_448,
                    token: 18,
                    binding: 3
                },
            ]
        );
    }

    #[test]
    fn a_short_or_foreign_message_is_skipped_and_a_torn_one_ends_the_read() {
        let mut control = message(1, 0, 9, 0, 0);
        control.extend(message(SO_DEVMEM_DMABUF, 0, 100, 1, 2));
        let torn = message(SO_DEVMEM_DMABUF, 4_096, 100, 2, 2);
        control.extend(&torn[..torn.len() - 8]);
        let mut out = Vec::new();
        fragments_of(&control, &mut out);
        assert_eq!(
            out,
            [DevmemFragment::DmaBuf {
                offset: 0,
                len: 100,
                token: 1,
                binding: 2
            }]
        );
    }
}
