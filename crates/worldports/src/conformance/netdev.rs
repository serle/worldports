//! A network device's queues and what is bound to them: the word a drain waits on for a binding's
//! end.

use core::time::Duration;
use std::{
    format,
    io::{Error, ErrorKind},
    vec::Vec,
};

use super::{
    Breach,
    case::{Case, SOON},
    xdp::{self, XdpLink},
};
use crate::{Clock, Net, QueueType, World, XdpBind, XdpUmemConfig};

const NAMETOINDEX: &str = "net.if_nametoindex";
const QUEUE_GET: &str = "net.netdev_queue_get";
const QUEUES: &str = "net.netdev_queues";
const UMEM: &str = "net.xdp_umem";

/// Checks that the loopback's queues read with nothing bound, one queue reads as the list says,
/// and a queue past the count and an interface no machine has are refused.
///
/// The loopback lists at least one receive queue, each with nothing bound; its receive queue 0
/// reads the same alone. Receive queue 4096 of the loopback is `InvalidInput`; interface
/// `u32::MAX` is `NotFound`, to the read of one queue and to the list.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn netdev_queues_read<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("netdev_queues_read", w.clock()), w.net());
    let lo = case.setup(NAMETOINDEX, net.if_nametoindex("lo"))?;
    let queues = case.setup(QUEUES, net.netdev_queues(lo))?;
    let rx: Vec<_> = queues.iter().filter(|q| q.kind == QueueType::Rx).collect();
    case.ensure(!rx.is_empty() && queues.iter().all(|q| !q.bindings.any()), QUEUES, || {
        format!("the loopback listed {queues:?}, where it has a receive queue and nothing is bound")
    })?;
    let zero = case.setup(QUEUE_GET, net.netdev_queue_get(lo, 0, QueueType::Rx))?;
    case.ensure(rx.iter().any(|q| q.id == 0 && q.bindings == zero), QUEUE_GET, || {
        format!("receive queue 0 read {zero:?} alone, against the list's {rx:?}")
    })?;
    let past = case.served(QUEUE_GET, net.netdev_queue_get(lo, 4096, QueueType::Rx))?;
    case.ensure(past.as_ref().is_err_and(|e| e.kind() == ErrorKind::InvalidInput), QUEUE_GET, || {
        format!("receive queue 4096 of the loopback answered {past:?}, where it is `InvalidInput`")
    })?;
    let none = case.served(QUEUE_GET, net.netdev_queue_get(u32::MAX, 0, QueueType::Rx))?;
    let listed = case.served(QUEUES, net.netdev_queues(u32::MAX))?;
    let not_found = |kind: Option<ErrorKind>| kind == Some(ErrorKind::NotFound);
    case.ensure(not_found(none.as_ref().err().map(Error::kind)) && not_found(listed.as_ref().err().map(Error::kind)), QUEUES, || {
        format!("interface {} answered {none:?} and {listed:?}, where an interface no machine has is `NotFound`", u32::MAX)
    })
}

/// Checks that a bound `AF_XDP` socket shows on its queue, and that its binding ends once the
/// socket and its UMEM are gone.
///
/// A socket bound to receive queue 0 of the link's `ifindex` shows as an `AF_XDP` binding there,
/// to the read of that queue and in the list. Once the socket's halves and the UMEM are dropped,
/// the queue reads with nothing bound within 10 seconds: the kernel ends the binding at the
/// socket's last release, which can come after the close returns.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn xdp_queue_bound<W: World>(w: &W, link: &XdpLink<'_>) -> Result<(), Breach> {
    let (case, net) = (Case::new("xdp_queue_bound", w.clock()), w.net());
    let umem = case.setup(UMEM, net.xdp_umem(&XdpUmemConfig::default()))?;
    let halves = xdp::bind(&case, w, &umem, &XdpBind::new(link.ifindex, 0))?;
    let bound = case.setup(QUEUE_GET, net.netdev_queue_get(link.ifindex, 0, QueueType::Rx))?;
    case.ensure(bound.xsk, QUEUE_GET, || format!("receive queue 0 read {bound:?} with a socket bound to it"))?;
    let listed = case.setup(QUEUES, net.netdev_queues(link.ifindex))?;
    case.ensure(listed.iter().any(|q| q.kind == QueueType::Rx && q.id == 0 && q.bindings.xsk), QUEUES, || {
        format!("the list {listed:?} did not show the socket bound to receive queue 0")
    })?;
    drop(halves);
    drop(umem);
    let deadline = case.after(SOON);
    loop {
        let now = case.setup(QUEUE_GET, net.netdev_queue_get(link.ifindex, 0, QueueType::Rx))?;
        if !now.xsk {
            return Ok(());
        }
        case.ensure(case.clock.now() < deadline, QUEUE_GET, || {
            format!("receive queue 0 still read {now:?} {SOON:?} after its socket was dropped")
        })?;
        case.clock.sleep_by(case.after(Duration::from_millis(2)));
    }
}

/// The case that takes a link, as the list runs it.
pub(super) fn xdp_queue_bound_listed<W: World>(w: &W, link: XdpLink<'_>) -> Result<(), Breach> {
    xdp_queue_bound(w, &link)
}
