//! One netlink request and its replies: the transport `rtnl_getlink`, `dcb_get` and the RDMA reads
//! share. Every message is parsed from bytes, so only the socket calls are `unsafe`.

use core::{ffi::c_int, iter};
use std::{io, os::fd::AsRawFd, vec::Vec};

use super::owned;

/// `NLMSG_ERROR`: an error, or the acknowledgement that a request is done.
const NLMSG_ERROR: u16 = 2;
/// `NLMSG_DONE`: the end of a dump.
const NLMSG_DONE: u16 = 3;
/// `NLM_F_REQUEST`.
const NLM_F_REQUEST: u16 = 1;
/// `NLM_F_DUMP`: every object, not one.
const NLM_F_DUMP: u16 = 0x300;
/// `NLA_TYPE_MASK`: an attribute's type without its nested and byte-order bits.
const NLA_TYPE_MASK: u16 = 0x3fff;
/// The length of `struct nlmsghdr`.
const HEADER: usize = 16;
/// The sequence number of the one request a socket sends.
const SEQ: u32 = 1;
/// Room for one read of replies: a dump's batch fits a page's worth of messages, several pages.
const ROOM: usize = 64 * 1024;

/// Whether a request asks for one object or every object.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    /// One object: the first reply answers.
    One,
    /// Every object: replies until `NLMSG_DONE`.
    Dump,
}

/// Rounds `n` up to netlink's 4-byte alignment.
const fn align(n: usize) -> usize {
    (n + 3) & !3
}

/// Appends attribute `ty` with `payload` to `msg`, padded.
pub(super) fn push_attr(msg: &mut Vec<u8>, ty: u16, payload: &[u8]) {
    let len = u16::try_from(4 + payload.len()).expect("an attribute this module builds is small");
    msg.extend_from_slice(&len.to_ne_bytes());
    msg.extend_from_slice(&ty.to_ne_bytes());
    msg.extend_from_slice(payload);
    msg.resize(align(msg.len()), 0);
}

/// Appends a string attribute: its bytes and a NUL.
pub(super) fn push_str(msg: &mut Vec<u8>, ty: u16, text: &str) {
    let mut payload = Vec::with_capacity(text.len() + 1);
    payload.extend_from_slice(text.as_bytes());
    payload.push(0);
    push_attr(msg, ty, &payload);
}

/// The attributes in `bytes`, each its type (nested bit cleared) and its payload. A malformed
/// length ends the walk.
pub(super) fn attrs(mut bytes: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    iter::from_fn(move || {
        let len = usize::from(u16::from_ne_bytes([*bytes.first()?, *bytes.get(1)?]));
        let ty = u16::from_ne_bytes([*bytes.get(2)?, *bytes.get(3)?]) & NLA_TYPE_MASK;
        if len < 4 || len > bytes.len() {
            return None;
        }
        let payload = &bytes[4..len];
        bytes = bytes.get(align(len)..).unwrap_or_default();
        Some((ty, payload))
    })
}

/// The payload of the first attribute `ty` in `bytes`.
pub(super) fn attr(bytes: &[u8], ty: u16) -> Option<&[u8]> {
    attrs(bytes).find(|(t, _)| *t == ty).map(|(_, p)| p)
}

/// An attribute's payload as a `u8`.
pub(super) fn u8_of(p: &[u8]) -> Option<u8> {
    p.first().copied()
}

/// An attribute's payload as a `u16`.
pub(super) fn u16_of(p: &[u8]) -> Option<u16> {
    Some(u16::from_ne_bytes(p.get(..2)?.try_into().ok()?))
}

/// An attribute's payload as a `u32`.
pub(super) fn u32_of(p: &[u8]) -> Option<u32> {
    Some(u32::from_ne_bytes(p.get(..4)?.try_into().ok()?))
}

/// An attribute's payload as a `u64`.
pub(super) fn u64_of(p: &[u8]) -> Option<u64> {
    Some(u64::from_ne_bytes(p.get(..8)?.try_into().ok()?))
}

/// An attribute's payload as text, up to its NUL.
pub(super) fn text_of(p: &[u8]) -> String {
    let end = p.iter().position(|b| *b == 0).unwrap_or(p.len());
    String::from_utf8_lossy(&p[..end]).into_owned()
}

/// Sends one request of type `ty` with `body` on a new netlink socket of `protocol`, and hands
/// each reply's payload to `each`: the first only for [`Scope::One`], every one up to
/// `NLMSG_DONE` for [`Scope::Dump`].
///
/// # Errors
/// As `socket(2)`, `send(2)` and `recv(2)`; the error a reply carries, as its errno.
pub(super) fn request(protocol: c_int, ty: u16, scope: Scope, body: &[u8], mut each: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
    // SAFETY: no pointer argument; the descriptor returned is new.
    let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, protocol) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    let socket = unsafe { owned(fd) }?;
    let flags = match scope {
        Scope::One => NLM_F_REQUEST,
        Scope::Dump => NLM_F_REQUEST | NLM_F_DUMP,
    };
    let mut msg = Vec::with_capacity(HEADER + body.len());
    let len = u32::try_from(HEADER + body.len()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    msg.extend_from_slice(&len.to_ne_bytes());
    msg.extend_from_slice(&ty.to_ne_bytes());
    msg.extend_from_slice(&flags.to_ne_bytes());
    msg.extend_from_slice(&SEQ.to_ne_bytes());
    msg.extend_from_slice(&0u32.to_ne_bytes());
    msg.extend_from_slice(body);
    // SAFETY: `msg` is readable for its length; the kernel addresses a netlink socket's default
    // peer, the kernel itself.
    check_len(unsafe { libc::send(socket.as_raw_fd(), msg.as_ptr().cast(), msg.len(), 0) })?;
    let mut room = vec![0u8; ROOM];
    loop {
        // SAFETY: `room` is writable for its length; `MSG_TRUNC` answers a longer message's real
        // length rather than writing past it.
        let n = check_len(unsafe { libc::recv(socket.as_raw_fd(), room.as_mut_ptr().cast(), room.len(), libc::MSG_TRUNC) })?;
        if n > room.len() {
            return Err(io::Error::other("a netlink reply longer than its room"));
        }
        let mut replies = &room[..n];
        while replies.len() >= HEADER {
            let len = usize::try_from(u32::from_ne_bytes(replies[..4].try_into().expect("four bytes"))).unwrap_or(usize::MAX);
            let ty = u16::from_ne_bytes(replies[4..6].try_into().expect("two bytes"));
            let seq = u32::from_ne_bytes(replies[8..12].try_into().expect("four bytes"));
            if len < HEADER || len > replies.len() {
                return Err(io::Error::other("a malformed netlink reply"));
            }
            let payload = &replies[HEADER..len];
            replies = replies.get(align(len)..).unwrap_or_default();
            if seq != SEQ {
                continue;
            }
            match ty {
                NLMSG_ERROR | NLMSG_DONE => {
                    let code = payload.get(..4).map_or(0, |b| i32::from_ne_bytes(b.try_into().expect("four bytes")));
                    return if code < 0 { Err(io::Error::from_raw_os_error(-code)) } else { Ok(()) };
                }
                _ => {
                    each(payload)?;
                    if scope == Scope::One {
                        return Ok(());
                    }
                }
            }
        }
    }
}

/// A byte count from `send(2)` or `recv(2)`, or its errno.
fn check_len(n: isize) -> io::Result<usize> {
    usize::try_from(n).map_err(|_| io::Error::last_os_error())
}

#[cfg(test)]
mod tests {
    use super::{attr, attrs, push_attr, push_str, u32_of};

    #[test]
    fn attributes_round_trip_padded() {
        let mut msg = Vec::new();
        push_str(&mut msg, 3, "lo");
        push_attr(&mut msg, 4, &65_536u32.to_ne_bytes());
        assert_eq!(msg.len(), 8 + 8);
        let all: Vec<_> = attrs(&msg).collect();
        assert_eq!(all, [(3, &b"lo\0"[..]), (4, &65_536u32.to_ne_bytes()[..])]);
        assert_eq!(attr(&msg, 4).and_then(u32_of), Some(65_536));
    }

    #[test]
    fn a_malformed_length_ends_the_walk() {
        let bytes = [200u8, 0, 1, 0, 9, 9];
        assert_eq!(attrs(&bytes).count(), 0);
        assert_eq!(attrs(&[2u8, 0, 1, 0]).count(), 0);
    }
}
