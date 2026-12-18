//! Conformance of the interface and device facts: the loopback every machine has, an interface no
//! machine has, and the RDMA subsystem where the kernel has one.

use std::{io, net::Ipv4Addr};

use worldports::{OperState, QueueType, TimestampFlags, World, XdpUmemConfig, prelude::*};
use worldports_host::{Host, parts};

use crate::{alike, kernel::counted};

/// The calls that reach a kernel only with a card's clock open, which the loopback has none of.
pub(crate) const NEEDS_A_CLOCK: [&str; 2] = ["net.phc_gettime", "net.phc_offset"];

/// The `AF_XDP` calls that take a UMEM or a bound socket, which only a process with
/// `CAP_NET_RAW` has: the tests that run with the capability make them.
pub(crate) const NEEDS_A_CAPABILITY: [&str; 3] = ["net.xdp_bind", "net.xdp_kick_tx", "net.xdp_kick_rx"];

/// An answer as the cases compare it: `ok`, or the error's kind.
fn kind<T>(r: &io::Result<T>) -> String {
    match r {
        Ok(_) => "ok".to_owned(),
        Err(e) => format!("{:?}", e.kind()),
    }
}

/// An RDMA read as the cases compare it: as `kind`, but a kernel without the RDMA core
/// (`Unsupported`) reads as one whose core answered `with_core`.
fn with_rdma<T>(r: &io::Result<T>, with_core: &str) -> String {
    match r {
        Err(e) if e.kind() == io::ErrorKind::Unsupported => with_core.to_owned(),
        other => kind(other),
    }
}

/// Every fact read on the loopback and on an interface no machine has.
pub(crate) fn facts<W: World>(w: &W) -> Vec<String> {
    let net = w.net();
    let none = "ct-none0";
    let lo = net.if_nametoindex("lo").unwrap_or(1);
    vec![
        format!("interfaces {}", kind(&net.interfaces())),
        format!("lo index {}", kind(&net.if_nametoindex("lo"))),
        format!("lo link {}", kind(&net.rtnl_getlink("lo"))),
        format!("lo driver {}", kind(&net.ethtool_drvinfo("lo"))),
        format!("lo channels {}", kind(&net.ethtool_channels("lo"))),
        format!("lo stamps {}", kind(&net.ethtool_ts_info("lo"))),
        format!("lo dcb {}", kind(&net.dcb_get("lo"))),
        format!("lo clock {}", kind(&net.phc_open("lo"))),
        format!("none index {}", kind(&net.if_nametoindex(none))),
        format!("none link {}", kind(&net.rtnl_getlink(none))),
        format!("none driver {}", kind(&net.ethtool_drvinfo(none))),
        format!("none channels {}", kind(&net.ethtool_channels(none))),
        format!("none rings {}", kind(&net.ethtool_ring_sizes(none))),
        format!("none stamps {}", kind(&net.ethtool_ts_info(none))),
        format!("none dcb {}", kind(&net.dcb_get(none))),
        format!("none clock {}", kind(&net.phc_open(none))),
        format!("none rdma {}", with_rdma(&net.rdma_dev_get("ct-none_0"), "NotFound")),
        format!("rdma sys {}", with_rdma(&net.rdma_sys_get(), "ok")),
        format!("lo queue {:?}", net.netdev_queue_get(lo, 0, QueueType::Rx).map_err(|e| e.kind())),
        format!("lo queue past {}", kind(&net.netdev_queue_get(lo, 4096, QueueType::Rx))),
        format!("none queue {}", kind(&net.netdev_queue_get(u32::MAX, 0, QueueType::Rx))),
        format!("none queues {:?}", net.netdev_queues(u32::MAX).map_err(|e| e.kind())),
    ]
}

/// The `AF_XDP` calls a process with no capability can make: a UMEM, which it is refused, and
/// the two reads, on a socket that is not `AF_XDP`.
pub(crate) fn xdp<W: World>(w: &W) -> Vec<String> {
    let net = w.net();
    let udp = net.udp_bind((Ipv4Addr::LOCALHOST, 0).into(), &[]).expect("a UDP socket");
    vec![
        format!("umem {}", kind(&net.xdp_umem(&XdpUmemConfig::default()).map(drop))),
        format!("udp xdp statistics {}", kind(&net.xdp_statistics(&udp))),
        format!("udp xdp options {}", kind(&net.xdp_options(&udp))),
    ]
}

/// The two reads refuse a socket of another family as an input the part does not take, on both
/// reference worlds; the UMEM is made with `CAP_NET_RAW` and refused without.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn the_xdp_reads_refuse_another_socket_alike() {
    let host = xdp(&Host);
    assert!(host[0] == "umem ok" || host[0] == "umem PermissionDenied", "{host:?}");
    assert_eq!(host[1..], ["udp xdp statistics InvalidInput", "udp xdp options InvalidInput"]);
    assert_eq!(xdp(&parts! {}), host);
}

/// Doors: `net.interfaces`, `net.if_nametoindex`, `net.rtnl_getlink`, `net.ethtool_drvinfo`,
/// `net.ethtool_channels`, `net.ethtool_ring_sizes`, `net.ethtool_ts_info`, `net.rdma_sys_get`,
/// `net.rdma_dev_get`, `net.dcb_get`, `net.phc_open`, `net.netdev_queue_get`, `net.netdev_queues`.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn facts_answer_alike() {
    let host = facts(&Host);
    assert_eq!(
        host,
        [
            "interfaces ok",
            "lo index ok",
            "lo link ok",
            "lo driver Unsupported",
            "lo channels Unsupported",
            "lo stamps ok",
            "lo dcb Unsupported",
            "lo clock NotFound",
            "none index NotFound",
            "none link NotFound",
            "none driver NotFound",
            "none channels NotFound",
            "none rings NotFound",
            "none stamps NotFound",
            "none dcb NotFound",
            "none clock NotFound",
            "none rdma NotFound",
            "rdma sys ok",
            "lo queue Ok(QueueBindings { xsk: false, dmabuf: None, io_uring: false })",
            "lo queue past InvalidInput",
            "none queue NotFound",
            "none queues Err(NotFound)",
        ]
    );
    alike(&host, &facts(&parts! {}));
    alike(&host, &facts(&counted()));
}

/// The loopback reads as the loopback in every fact.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn the_loopback_reads_as_itself() {
    let net = Host.net();
    let interfaces = net.interfaces().expect("interfaces");
    let lo = interfaces.iter().find(|i| i.name == "lo").expect("a loopback");
    let index = net.if_nametoindex("lo").expect("its index");
    assert_eq!(lo.index, index);
    assert_ne!(lo.flags & libc::IFF_LOOPBACK.cast_unsigned(), 0);
    assert!(lo.addrs.iter().any(|a| a.addr == Ipv4Addr::LOCALHOST && a.prefix == 8), "{lo:?}");
    let link = net.rtnl_getlink("lo").expect("its link");
    assert_eq!(
        (link.index, link.name.as_str(), link.speed_mbps, link.kind.as_deref(), link.parent.as_deref()),
        (index, "lo", None, None, None)
    );
    assert!(link.mtu >= 1500 && link.tx_queues >= 1 && link.rx_queues >= 1, "{link:?}");
    assert!(matches!(link.oper_state, OperState::Unknown | OperState::Up), "{link:?}");
    let stamps = net.ethtool_ts_info("lo").expect("its stamps");
    assert_eq!(stamps.phc_index, None);
    assert!(stamps.so_timestamping.contains(TimestampFlags::RX_SOFTWARE), "{stamps:?}");
}

/// An RDMA device the kernel lists reads with its ports; the system settings read wherever the
/// kernel has the RDMA core. Reads the machine's devices, so only with `test_hw`.
#[cfg(feature = "test_hw")]
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn rdma_devices_read_with_their_ports() {
    use std::fs;

    let Ok(listed) = fs::read_dir("/sys/class/infiniband") else {
        return;
    };
    let net = Host.net();
    net.rdma_sys_get().expect("the RDMA core's settings");
    for entry in listed.flatten() {
        let name = entry.file_name().into_string().expect("a device name");
        let dev = net.rdma_dev_get(&name).expect("a listed device");
        assert_eq!(dev.name, name);
        assert!(!dev.ports.is_empty() && dev.ports.iter().all(|p| p.index >= 1), "{dev:?}");
    }
}
