//! The steps of `LibcNet`'s message calls: one message or a batch, each count checked against
//! the buffers it fills.

use std::{io, os::fd::BorrowedFd};

use super::{LibcNet, nothing_yet};
use crate::{Kernel, os::counted};
use worldports::{Clock, RecvMsg, SendMsg};

impl<C: Clock, K: Kernel> LibcNet<C, K> {
    /// `sendmsg` of `msg`: the bytes sent, or `None` while the send buffer is full.
    pub(super) fn message_sent(&self, fd: BorrowedFd<'_>, msg: &SendMsg<'_>) -> io::Result<Option<usize>> {
        Ok(nothing_yet(self.kernel().sendmsg(fd, msg))?.map(|n| counted("sendmsg", n, msg.bytes.len())))
    }

    /// `recvmsg` into `msg`: the bytes written, or `None` while nothing has arrived.
    pub(super) fn message_received(&self, fd: BorrowedFd<'_>, msg: &mut RecvMsg<'_>) -> io::Result<Option<usize>> {
        let room = msg.buf.len();
        let Some(n) = nothing_yet(self.kernel().recvmsg(fd, msg))? else { return Ok(None) };
        counted("recvmsg", msg.meta.len, room);
        Ok(Some(counted("recvmsg", n, room)))
    }

    /// `sendmmsg` of `msgs`: the count of messages sent, or `None` while the send buffer is full.
    pub(super) fn batch_sent(&self, fd: BorrowedFd<'_>, msgs: &[SendMsg<'_>]) -> io::Result<Option<usize>> {
        Ok(nothing_yet(self.kernel().sendmmsg(fd, msgs))?.map(|n| counted("sendmmsg", n, msgs.len())))
    }

    /// `recvmmsg` into `msgs`: the count of messages received, each one's length checked against
    /// its buffer, or `None` while none has arrived.
    pub(super) fn batch_received(&self, fd: BorrowedFd<'_>, msgs: &mut [RecvMsg<'_>]) -> io::Result<Option<usize>> {
        let Some(n) = nothing_yet(self.kernel().recvmmsg(fd, msgs))? else { return Ok(None) };
        let n = counted("recvmmsg", n, msgs.len());
        for msg in &msgs[..n] {
            counted("recvmmsg", msg.meta.len, msg.buf.len());
        }
        Ok(Some(n))
    }
}
