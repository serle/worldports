//! The steps of `LibcNet`'s message calls: one message or a batch, each count checked against
//! the buffers it fills, and the descriptors a message carries.

use std::{
    io,
    os::fd::{BorrowedFd, OwnedFd},
    vec::Vec,
};

use super::{LibcNet, LibcReceivedFd, nothing_yet};
use crate::{Kernel, os::counted};
use worldports::{Clock, FdsTruncated, RecvMsg, SendMsg};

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

    /// `send_fds` of `bytes` and `fds`: the bytes sent, or `None` while the send buffer is full.
    pub(super) fn fds_sent(&self, s: BorrowedFd<'_>, fds: &[BorrowedFd<'_>], bytes: &[u8]) -> io::Result<Option<usize>> {
        Ok(nothing_yet(self.kernel().send_fds(s, fds, bytes))?.map(|n| counted("send_fds", n, bytes.len())))
    }

    /// `recv_fds` into `buf`: the bytes and the descriptors that came with them, or `None` while
    /// nothing has arrived.
    pub(super) fn fds_received(&self, s: BorrowedFd<'_>, buf: &mut [u8], max_fds: usize) -> io::Result<Option<(usize, Vec<LibcReceivedFd<K>>)>> {
        let room = buf.len();
        let answer = self.kernel().recv_fds(s, buf, max_fds).map_err(|e| self.truncated(e));
        let Some((n, fds)) = nothing_yet(answer)? else { return Ok(None) };
        counted("recv_fds", fds.len(), max_fds);
        let fds = fds.into_iter().map(|fd| LibcReceivedFd(self.fd(fd))).collect();
        Ok(Some((counted("recv_fds", n, room), fds)))
    }

    /// `send_fds` on a stream, which carries descriptors only with a byte: none to carry them is
    /// `EINVAL`, as the kernel would answer 0 and drop them.
    pub(super) fn stream_fds_sent(&self, s: BorrowedFd<'_>, fds: &[BorrowedFd<'_>], bytes: &[u8]) -> io::Result<Option<usize>> {
        if bytes.is_empty() && !fds.is_empty() {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        self.fds_sent(s, fds, bytes)
    }

    /// `recv_fds_into` the spare capacity of `fds`, allocating nothing: the bytes read, or `None`
    /// while nothing has arrived. A failure leaves `fds` as it was.
    pub(super) fn stream_fds_received(&self, s: BorrowedFd<'_>, buf: &mut [u8], fds: &mut Vec<LibcReceivedFd<K>>) -> io::Result<Option<usize>> {
        let (room, held, spare) = (buf.len(), fds.len(), fds.capacity() - fds.len());
        let answer = self.kernel().recv_fds_into(s, buf, spare, |fd| {
            counted("recv_fds_into", fds.len() + 1 - held, spare);
            fds.push(LibcReceivedFd(self.fd(fd)));
        });
        match answer {
            Ok(n) => Ok(Some(counted("recv_fds_into", n, room))),
            Err(e) => {
                fds.truncate(held);
                nothing_yet(Err(self.truncated(e)))
            }
        }
    }

    /// The kernel's error, with a cut message's descriptors (`FdsTruncated<OwnedFd>`) made this
    /// part's own (`FdsTruncated<LibcReceivedFd<K>>`), so the caller's downcast by its world
    /// finds them.
    #[cold]
    fn truncated(&self, e: io::Error) -> io::Error {
        FdsTruncated::rewrap(e, |fd: OwnedFd| LibcReceivedFd(self.fd(fd)))
    }
}

#[cfg(test)]
mod tests {
    use core::cell::Cell;
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        io, thread_local,
        vec::Vec,
    };

    use crate::Host;
    use worldports::{AsDescriptor, Net, World};

    /// The system's allocator, counting each thread's allocations: this test binary's own.
    struct Counting;

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    thread_local! {
        static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
    }

    // SAFETY: every call is `System`'s, with the caller's own arguments; counting allocates
    // nothing, as the counter needs no initialiser and no destructor.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            ALLOCATIONS.set(ALLOCATIONS.get() + 1);
            // SAFETY: the caller's promise about `layout`, passed on.
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            // SAFETY: the caller's promise about `ptr` and `layout`, passed on.
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    // A client's reader loop: the same buffer and the same `Vec`, emptied between receives. The
    // receives that find nothing are counted too.
    #[test]
    #[cfg_attr(miri, ignore = "real sockets")]
    fn a_stream_receive_allocates_nothing() -> io::Result<()> {
        let net = Host.net();
        let (a, b) = net.unix_stream_pair()?;
        let (mut buf, mut fds) = ([0; 64], Vec::with_capacity(28));
        for _ in 0..3 {
            net.unix_stream_send_fds(&a, &[&a as &(dyn AsDescriptor<_> + Sync); 28], b"SPX 6050.25")?;
            let before = ALLOCATIONS.get();
            let got = net.unix_stream_recv_fds(&b, &mut buf, &mut fds)?;
            let none = net.unix_stream_recv_fds_by(&b, &mut buf, &mut fds, net.now())?;
            let allocated = ALLOCATIONS.get() - before;
            assert_eq!((got, none, fds.len(), allocated), (Some(11), None, 28, 0));
            fds.clear();
        }
        Ok(())
    }
}
