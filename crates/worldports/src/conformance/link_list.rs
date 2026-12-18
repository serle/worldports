//! The list of the `AF_XDP` cases that need a link, which the caller gives.

use super::{
    ListedCase,
    netdev::xdp_queue_bound_listed,
    xdp::{xdp_drop_counted_listed, xdp_fill_ring_full_listed, xdp_link_down_listed, xdp_round_trip_listed, xdp_shared_umem_listed},
    xdp_booked::xdp_booked_parts_listed,
};
use crate::World;

/// Returns the `AF_XDP` cases that move frames over a link the caller gives.
///
/// The link is [`Served::xdp_link`](super::Served::xdp_link): two ends nothing else uses, and the
/// caller's way to steer a queue's frames to a socket. Without one the cases are not run.
pub fn link_cases<W: World>() -> impl Iterator<Item = ListedCase<W>> {
    [
        ListedCase::on_link(
            "xdp_round_trip",
            xdp_round_trip_listed,
            &["net.xdp_bind", "net.xdp_kick_tx", "net.xdp_options", "net.xdp_statistics", "net.xdp_umem"],
        ),
        ListedCase::on_link("xdp_drop_counted", xdp_drop_counted_listed, &["net.xdp_bind", "net.xdp_kick_tx", "net.xdp_statistics", "net.xdp_umem"]),
        ListedCase::on_link("xdp_shared_umem", xdp_shared_umem_listed, &["net.xdp_bind", "net.xdp_kick_tx", "net.xdp_umem"]),
        ListedCase::on_link("xdp_link_down", xdp_link_down_listed, &["net.xdp_bind", "net.xdp_kick_tx", "net.xdp_umem"]),
        ListedCase::on_link("xdp_fill_ring_full", xdp_fill_ring_full_listed, &["net.xdp_bind", "net.xdp_umem"]),
        ListedCase::on_link("xdp_booked_parts", xdp_booked_parts_listed, &["net.xdp_bind", "net.xdp_kick_tx", "net.xdp_umem"]),
        ListedCase::on_link(
            "xdp_queue_bound",
            xdp_queue_bound_listed,
            &["net.netdev_queue_get", "net.netdev_queues", "net.xdp_bind", "net.xdp_umem"],
        ),
    ]
    .into_iter()
}
