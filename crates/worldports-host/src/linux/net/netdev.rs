//! The netdev generic-netlink family's queue reads (what an `AF_XDP` socket, a devmem binding or
//! an `io_uring` zero-copy area has bound to a queue) and its devmem bindings.

use core::sync::atomic::{AtomicU16, Ordering};
use std::{
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
    vec::Vec,
};

use super::netlink::{self, Scope, attr, attrs, u32_of};
use worldports::{NetdevQueue, QueueBindings, QueueType};

/// `NETLINK_GENERIC`.
pub(super) const NETLINK_GENERIC: libc::c_int = 16;
/// `GENL_ID_CTRL`: the controller family, which names every other family's id.
const GENL_ID_CTRL: u16 = 0x10;
/// `CTRL_CMD_GETFAMILY`.
const CTRL_CMD_GETFAMILY: u8 = 3;
/// `CTRL_ATTR_FAMILY_ID`.
const CTRL_ATTR_FAMILY_ID: u16 = 1;
/// `CTRL_ATTR_FAMILY_NAME`.
const CTRL_ATTR_FAMILY_NAME: u16 = 2;
/// The size of `struct genlmsghdr`, which leads every generic-netlink payload.
const GENL_HEADER: usize = 4;
/// `NETDEV_FAMILY_VERSION`.
const NETDEV_VERSION: u8 = 1;
/// `NETDEV_CMD_QUEUE_GET`.
const CMD_QUEUE_GET: u8 = 10;
/// `NETDEV_CMD_BIND_RX`.
const CMD_BIND_RX: u8 = 13;
/// `NETDEV_CMD_BIND_TX`.
const CMD_BIND_TX: u8 = 15;
/// `NETDEV_A_DMABUF_IFINDEX`.
const DMABUF_IFINDEX: u16 = 1;
/// `NETDEV_A_DMABUF_QUEUES`: one nest per queue, of `NETDEV_A_QUEUE_ID` and `NETDEV_A_QUEUE_TYPE`.
const DMABUF_QUEUES: u16 = 2;
/// `NETDEV_A_DMABUF_FD`.
const DMABUF_FD: u16 = 3;
/// `NETDEV_A_DMABUF_ID`: the binding's id, in the reply.
const DMABUF_ID: u16 = 4;
/// `NLA_F_NESTED`.
const NLA_F_NESTED: u16 = 1 << 15;
/// `NETDEV_A_QUEUE_ID`.
const QUEUE_ID: u16 = 1;
/// `NETDEV_A_QUEUE_IFINDEX`.
const QUEUE_IFINDEX: u16 = 2;
/// `NETDEV_A_QUEUE_TYPE`.
const QUEUE_TYPE: u16 = 3;
/// `NETDEV_A_QUEUE_NAPI_ID`.
const QUEUE_NAPI_ID: u16 = 4;
/// `NETDEV_A_QUEUE_DMABUF`: the devmem binding's id.
const QUEUE_DMABUF: u16 = 5;
/// `NETDEV_A_QUEUE_IO_URING`: an empty nest.
const QUEUE_IO_URING: u16 = 6;
/// `NETDEV_A_QUEUE_XSK`: an empty nest.
const QUEUE_XSK: u16 = 7;

/// The netdev family's id once read: 0 until then. Not a `OnceLock`, so a child forked during the
/// first read finds no lock held; two first reads both ask, and agree.
static NETDEV_ID: AtomicU16 = AtomicU16::new(0);

/// A generic-netlink body: the `genlmsghdr` of command `cmd` at `version`, then `attrs`.
pub(super) fn genl_body(cmd: u8, version: u8, attrs: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(GENL_HEADER + attrs.len());
    body.extend_from_slice(&[cmd, version, 0, 0]);
    body.extend_from_slice(attrs);
    body
}

/// A generic-netlink reply's attributes, past its `genlmsghdr`.
pub(super) fn genl_attrs(reply: &[u8]) -> &[u8] {
    reply.get(GENL_HEADER..).unwrap_or_default()
}

/// The id of the generic-netlink family named `name` (`CTRL_CMD_GETFAMILY`): `ENOENT` for a
/// family this kernel does not have.
pub(super) fn family_id(name: &str) -> io::Result<u16> {
    let mut wanted = Vec::new();
    netlink::push_str(&mut wanted, CTRL_ATTR_FAMILY_NAME, name);
    let mut id = None;
    netlink::request(NETLINK_GENERIC, GENL_ID_CTRL, Scope::One, &genl_body(CTRL_CMD_GETFAMILY, 1, &wanted), |reply| {
        id = attr(genl_attrs(reply), CTRL_ATTR_FAMILY_ID).and_then(netlink::u16_of);
        Ok(())
    })?;
    id.ok_or_else(|| io::Error::other("a family reply without its id"))
}

/// The netdev family's id, read once.
pub(super) fn netdev_id() -> io::Result<u16> {
    cached_family(&NETDEV_ID, "netdev")
}

/// The id of family `name`, read once into `slot` (0 until read): `EOPNOTSUPP` for a family this
/// kernel does not have.
pub(super) fn cached_family(slot: &AtomicU16, name: &str) -> io::Result<u16> {
    match slot.load(Ordering::Relaxed) {
        0 => {
            let id = family_id(name).map_err(|e| {
                if worldports::errno_of(&e) == Some(libc::ENOENT) {
                    io::Error::from_raw_os_error(libc::EOPNOTSUPP)
                } else {
                    e
                }
            })?;
            slot.store(id, Ordering::Relaxed);
            Ok(id)
        }
        id => Ok(id),
    }
}

/// `enum netdev_queue_type`'s value for `kind`.
const fn type_of(kind: QueueType) -> u32 {
    match kind {
        QueueType::Rx => 0,
        QueueType::Tx => 1,
        // A type this host does not know yet: no queue type has it, so the kernel refuses it.
        _ => u32::MAX,
    }
}

/// A queue reply's queue: `None` for a type this crate does not know.
fn queue(reply: &[u8]) -> Option<NetdevQueue> {
    let a = genl_attrs(reply);
    let kind = match attr(a, QUEUE_TYPE).and_then(u32_of)? {
        0 => QueueType::Rx,
        1 => QueueType::Tx,
        _ => return None,
    };
    let bound = |ty| attrs(a).any(|(t, _)| t == ty);
    Some(NetdevQueue::new(
        attr(a, QUEUE_ID).and_then(u32_of)?,
        kind,
        attr(a, QUEUE_NAPI_ID).and_then(u32_of),
        QueueBindings::new(bound(QUEUE_XSK), attr(a, QUEUE_DMABUF).and_then(u32_of), bound(QUEUE_IO_URING)),
    ))
}

/// `NETDEV_CMD_QUEUE_GET` for queue `id` of type `kind` on interface `ifindex`: `ENODEV` for an
/// interface this namespace cannot see, `EINVAL` for a queue past its count.
pub(crate) fn netdev_queue_get(ifindex: u32, id: u32, kind: QueueType) -> io::Result<QueueBindings> {
    let mut body = Vec::new();
    netlink::push_attr(&mut body, QUEUE_IFINDEX, &ifindex.to_ne_bytes());
    netlink::push_attr(&mut body, QUEUE_TYPE, &type_of(kind).to_ne_bytes());
    netlink::push_attr(&mut body, QUEUE_ID, &id.to_ne_bytes());
    let mut found = None;
    netlink::request(NETLINK_GENERIC, netdev_id()?, Scope::One, &genl_body(CMD_QUEUE_GET, NETDEV_VERSION, &body), |reply| {
        found = queue(reply);
        Ok(())
    })?;
    found.map(|q| q.bindings).ok_or_else(|| io::Error::other("a queue reply without its id or type"))
}

/// `NETDEV_CMD_QUEUE_GET` dumped for interface `ifindex`: its receive queues, then its transmit
/// queues; `ENODEV` for an interface this namespace cannot see.
pub(crate) fn netdev_queues(ifindex: u32) -> io::Result<Vec<NetdevQueue>> {
    let mut body = Vec::new();
    netlink::push_attr(&mut body, QUEUE_IFINDEX, &ifindex.to_ne_bytes());
    let mut all = Vec::new();
    netlink::request(NETLINK_GENERIC, netdev_id()?, Scope::Dump, &genl_body(CMD_QUEUE_GET, NETDEV_VERSION, &body), |reply| {
        all.extend(queue(reply));
        Ok(())
    })?;
    Ok(all)
}

/// A bind request's attributes: interface `ifindex`, receive queues `queues` (none for a send
/// binding), dma-buf `dmabuf`.
fn bind_attrs(ifindex: u32, queues: &[u32], dmabuf: BorrowedFd<'_>) -> Vec<u8> {
    let mut a = Vec::new();
    netlink::push_attr(&mut a, DMABUF_IFINDEX, &ifindex.to_ne_bytes());
    netlink::push_attr(&mut a, DMABUF_FD, &dmabuf.as_raw_fd().to_ne_bytes());
    for q in queues {
        let mut nest = Vec::new();
        netlink::push_attr(&mut nest, QUEUE_ID, &q.to_ne_bytes());
        netlink::push_attr(&mut nest, QUEUE_TYPE, &type_of(QueueType::Rx).to_ne_bytes());
        netlink::push_attr(&mut a, DMABUF_QUEUES | NLA_F_NESTED, &nest);
    }
    a
}

/// Command `cmd` with `attrs` on a generic-netlink socket of its own: the binding's id, and the
/// socket, which holds the binding.
fn bind(cmd: u8, attrs: &[u8]) -> io::Result<(u32, OwnedFd)> {
    let family = netdev_id()?;
    let socket = netlink::open(NETLINK_GENERIC)?;
    let mut id = None;
    netlink::request_on(socket.as_fd(), family, Scope::One, &genl_body(cmd, NETDEV_VERSION, attrs), |reply| {
        id = attr(genl_attrs(reply), DMABUF_ID).and_then(u32_of);
        Ok(())
    })?;
    let id = id.ok_or_else(|| io::Error::other("a bind reply without the binding's id"))?;
    Ok((id, socket))
}

/// `NETDEV_CMD_BIND_RX` of dma-buf `dmabuf` to receive queues `queues` of interface `ifindex`.
///
/// # Safety
///
/// While the binding lives the card may write the dma-buf's memory, which the caller keeps apart
/// from Rust references.
pub(crate) unsafe fn devmem_bind_rx(ifindex: u32, queues: &[u32], dmabuf: BorrowedFd<'_>) -> io::Result<(u32, OwnedFd)> {
    bind(CMD_BIND_RX, &bind_attrs(ifindex, queues, dmabuf))
}

/// `NETDEV_CMD_BIND_TX` of dma-buf `dmabuf` on interface `ifindex`.
pub(crate) fn devmem_bind_tx(ifindex: u32, dmabuf: BorrowedFd<'_>) -> io::Result<(u32, OwnedFd)> {
    bind(CMD_BIND_TX, &bind_attrs(ifindex, &[], dmabuf))
}

#[cfg(test)]
mod tests {
    use super::{DMABUF_FD, DMABUF_IFINDEX, DMABUF_QUEUES, GENL_HEADER, NLA_F_NESTED, QUEUE_DMABUF, QUEUE_ID, QUEUE_NAPI_ID, QUEUE_TYPE, QUEUE_XSK, bind_attrs, genl_body, queue};
    use crate::linux::net::netlink::{attr, attrs, push_attr, u32_of};
    use std::os::fd::{AsFd, AsRawFd};
    use worldports::{NetdevQueue, QueueBindings, QueueType};

    #[test]
    fn a_reply_reads_as_a_queue_and_its_bindings() {
        let mut a = Vec::new();
        push_attr(&mut a, QUEUE_ID, &3u32.to_ne_bytes());
        push_attr(&mut a, QUEUE_TYPE, &0u32.to_ne_bytes());
        push_attr(&mut a, QUEUE_NAPI_ID, &8_193u32.to_ne_bytes());
        push_attr(&mut a, QUEUE_DMABUF, &7u32.to_ne_bytes());
        push_attr(&mut a, QUEUE_XSK | 0x8000, &[]);
        let reply = genl_body(10, 1, &a);
        assert_eq!(reply.len(), GENL_HEADER + a.len());
        let bindings = QueueBindings::new(true, Some(7), false);
        assert_eq!(queue(&reply), Some(NetdevQueue::new(3, QueueType::Rx, Some(8_193), bindings)));
        assert!(bindings.any());
    }

    #[test]
    #[cfg_attr(miri, ignore = "opens `/dev/null` for a descriptor to name")]
    fn a_receive_binds_request_nests_each_queue() {
        let null = std::fs::File::open("/dev/null").expect("/dev/null opens");
        let a = bind_attrs(4, &[2, 3], null.as_fd());
        assert_eq!(attr(&a, DMABUF_IFINDEX).and_then(u32_of), Some(4));
        assert_eq!(attr(&a, DMABUF_FD).and_then(u32_of), u32::try_from(null.as_raw_fd()).ok());
        let queues: Vec<_> = attrs(&a)
            .filter(|&(t, _)| t == DMABUF_QUEUES)
            .map(|(_, nest)| (attr(nest, QUEUE_ID).and_then(u32_of), attr(nest, QUEUE_TYPE).and_then(u32_of)))
            .collect();
        assert_eq!(queues, [(Some(2), Some(0)), (Some(3), Some(0))]);
        // The first nest follows two attributes of eight bytes, and carries the nested bit.
        assert_eq!(u16::from_ne_bytes([a[18], a[19]]), DMABUF_QUEUES | NLA_F_NESTED);
    }

    #[test]
    fn a_reply_without_its_type_is_skipped() {
        let mut a = Vec::new();
        push_attr(&mut a, QUEUE_ID, &0u32.to_ne_bytes());
        assert_eq!(queue(&genl_body(10, 1, &a)), None);
        push_attr(&mut a, QUEUE_TYPE, &9u32.to_ne_bytes());
        assert_eq!(queue(&genl_body(10, 1, &a)), None);
    }
}
