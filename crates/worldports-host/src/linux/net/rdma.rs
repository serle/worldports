//! The RDMA reads over `NETLINK_RDMA`: the subsystem's settings, and one device with its ports.

use std::{io, vec::Vec};

use super::netlink::{self, Scope, attr, text_of, u8_of, u32_of, u64_of};
use worldports::{RdmaDev, RdmaPort, RdmaSys};

/// `NETLINK_RDMA`.
const NETLINK_RDMA: libc::c_int = 20;
/// `RDMA_NL_NLDEV`: the device client, the high bits of every request's type.
const RDMA_NL_NLDEV: u16 = 5;
/// `RDMA_NLDEV_CMD_GET`.
const CMD_GET: u16 = 1;
/// `RDMA_NLDEV_CMD_PORT_GET`.
const CMD_PORT_GET: u16 = 5;
/// `RDMA_NLDEV_CMD_SYS_GET`.
const CMD_SYS_GET: u16 = 6;
/// `RDMA_NLDEV_ATTR_DEV_INDEX`.
const DEV_INDEX: u16 = 1;
/// `RDMA_NLDEV_ATTR_DEV_NAME`.
const DEV_NAME: u16 = 2;
/// `RDMA_NLDEV_ATTR_PORT_INDEX`: on a device, its number of ports.
const PORT_INDEX: u16 = 3;
/// `RDMA_NLDEV_ATTR_FW_VERSION`.
const FW_VERSION: u16 = 5;
/// `RDMA_NLDEV_ATTR_NODE_GUID`.
const NODE_GUID: u16 = 6;
/// `RDMA_NLDEV_ATTR_SYS_IMAGE_GUID`.
const SYS_IMAGE_GUID: u16 = 7;
/// `RDMA_NLDEV_ATTR_PORT_STATE`.
const PORT_STATE: u16 = 12;
/// `RDMA_NLDEV_ATTR_PORT_PHYS_STATE`.
const PORT_PHYS_STATE: u16 = 13;
/// `RDMA_NLDEV_ATTR_DEV_NODE_TYPE`.
const DEV_NODE_TYPE: u16 = 14;
/// `RDMA_NLDEV_ATTR_NDEV_INDEX`.
const NDEV_INDEX: u16 = 50;
/// `RDMA_NLDEV_ATTR_NDEV_NAME`.
const NDEV_NAME: u16 = 51;
/// `RDMA_NLDEV_SYS_ATTR_NETNS_MODE`.
const SYS_NETNS_MODE: u16 = 66;
/// `RDMA_NLDEV_ATTR_DEV_PROTOCOL`.
const DEV_PROTOCOL: u16 = 67;
/// `RDMA_NLDEV_SYS_ATTR_COPY_ON_FORK`.
const SYS_COPY_ON_FORK: u16 = 93;
/// `RDMA_NLDEV_SYS_ATTR_PRIVILEGED_QKEY_MODE`.
const SYS_PRIVILEGED_QKEY: u16 = 96;

/// The request type of device command `cmd` (`RDMA_NL_GET_TYPE`).
const fn of(cmd: u16) -> u16 {
    (RDMA_NL_NLDEV << 10) + cmd
}

/// `RDMA_NLDEV_CMD_SYS_GET`.
pub(crate) fn rdma_sys_get() -> io::Result<RdmaSys> {
    let mut sys = RdmaSys::default();
    netlink::request(NETLINK_RDMA, of(CMD_SYS_GET), Scope::One, &[], |reply| {
        let flag = |ty| attr(reply, ty).and_then(u8_of).is_some_and(|v| v != 0);
        // The netns mode is 1 for shared, 0 for exclusive.
        sys = RdmaSys {
            netns_exclusive: attr(reply, SYS_NETNS_MODE).and_then(u8_of) == Some(0),
            copy_on_fork: flag(SYS_COPY_ON_FORK),
            privileged_qkey: flag(SYS_PRIVILEGED_QKEY),
        };
        Ok(())
    })?;
    Ok(sys)
}

/// `RDMA_NLDEV_CMD_GET` dumped for the device named `name`, then `RDMA_NLDEV_CMD_PORT_GET`
/// dumped for its ports: `ENODEV` for a device this namespace cannot see.
pub(crate) fn rdma_dev_get(name: &str) -> io::Result<RdmaDev> {
    let mut found = None;
    netlink::request(NETLINK_RDMA, of(CMD_GET), Scope::Dump, &[], |reply| {
        if found.is_none() && attr(reply, DEV_NAME).map(text_of).as_deref() == Some(name) {
            found = Some(device(reply));
        }
        Ok(())
    })?;
    let mut dev = found.ok_or_else(|| io::Error::from_raw_os_error(libc::ENODEV))?;
    let mut body = Vec::new();
    netlink::push_attr(&mut body, DEV_INDEX, &dev.index.to_ne_bytes());
    netlink::request(NETLINK_RDMA, of(CMD_PORT_GET), Scope::Dump, &body, |reply| {
        dev.ports.push(port(reply));
        Ok(())
    })?;
    Ok(dev)
}

/// A device reply's device, without its ports.
fn device(reply: &[u8]) -> RdmaDev {
    RdmaDev {
        index: attr(reply, DEV_INDEX).and_then(u32_of).unwrap_or_default(),
        name: attr(reply, DEV_NAME).map(text_of).unwrap_or_default(),
        protocol: attr(reply, DEV_PROTOCOL).map(text_of),
        node_type: attr(reply, DEV_NODE_TYPE).and_then(u8_of).unwrap_or_default(),
        node_guid: attr(reply, NODE_GUID).and_then(u64_of).unwrap_or_default(),
        sys_image_guid: attr(reply, SYS_IMAGE_GUID).and_then(u64_of).unwrap_or_default(),
        fw_version: attr(reply, FW_VERSION).map(text_of),
        ports: Vec::new(),
    }
}

/// A port reply's port: its network interface only when this namespace sees it.
fn port(reply: &[u8]) -> RdmaPort {
    RdmaPort {
        index: attr(reply, PORT_INDEX).and_then(u32_of).unwrap_or_default(),
        state: attr(reply, PORT_STATE).and_then(u8_of).unwrap_or_default(),
        phys_state: attr(reply, PORT_PHYS_STATE).and_then(u8_of).unwrap_or_default(),
        netdev: attr(reply, NDEV_NAME).map(text_of),
        netdev_index: attr(reply, NDEV_INDEX).and_then(u32_of),
    }
}

#[cfg(test)]
mod tests {
    use super::{DEV_INDEX, DEV_NAME, DEV_PROTOCOL, NDEV_NAME, NODE_GUID, PORT_INDEX, PORT_STATE, device, of, port};
    use crate::linux::net::netlink::{push_attr, push_str};

    #[test]
    fn replies_read_as_a_device_and_a_port() {
        assert_eq!(of(1), 5121);
        let mut reply = Vec::new();
        push_attr(&mut reply, DEV_INDEX, &3u32.to_ne_bytes());
        push_str(&mut reply, DEV_NAME, "rxe0");
        push_str(&mut reply, DEV_PROTOCOL, "roce");
        push_attr(&mut reply, NODE_GUID, &0x0102_0304_0506_0708u64.to_ne_bytes());
        let dev = device(&reply);
        assert_eq!(
            (dev.index, dev.name.as_str(), dev.protocol.as_deref(), dev.node_guid, dev.fw_version),
            (3, "rxe0", Some("roce"), 0x0102_0304_0506_0708, None)
        );
        let mut reply = Vec::new();
        push_attr(&mut reply, PORT_INDEX, &1u32.to_ne_bytes());
        push_attr(&mut reply, PORT_STATE, &[4]);
        push_str(&mut reply, NDEV_NAME, "eth0");
        let p = port(&reply);
        assert_eq!((p.index, p.state, p.netdev.as_deref(), p.netdev_index), (1, 4, Some("eth0"), None));
    }
}
