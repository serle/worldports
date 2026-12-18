//! The devlink family's reads: the ports of every instance, an instance's e-switch mode, and its
//! driver, serials and firmware versions.

use core::sync::atomic::AtomicU16;
use std::{io, vec::Vec};

use super::{
    netdev::{NETLINK_GENERIC, cached_family, genl_attrs, genl_body},
    netlink::{self, Scope, attr, attrs, text_of, u8_of, u16_of, u32_of},
};
use worldports::{DevlinkHandle, DevlinkInfo, DevlinkPort, DevlinkVersion, EswitchMode, PortFlavour};

/// `DEVLINK_GENL_VERSION`.
const VERSION: u8 = 1;
/// `DEVLINK_CMD_PORT_GET`.
const CMD_PORT_GET: u8 = 5;
/// `DEVLINK_CMD_ESWITCH_GET`.
const CMD_ESWITCH_GET: u8 = 29;
/// `DEVLINK_CMD_INFO_GET`.
const CMD_INFO_GET: u8 = 51;

/// `DEVLINK_ATTR_BUS_NAME`.
const BUS_NAME: u16 = 1;
/// `DEVLINK_ATTR_DEV_NAME`.
const DEV_NAME: u16 = 2;
/// `DEVLINK_ATTR_PORT_INDEX`.
const PORT_INDEX: u16 = 3;
/// `DEVLINK_ATTR_PORT_NETDEV_IFINDEX`.
const PORT_NETDEV_IFINDEX: u16 = 6;
/// `DEVLINK_ATTR_PORT_NETDEV_NAME`.
const PORT_NETDEV_NAME: u16 = 7;
/// `DEVLINK_ATTR_ESWITCH_MODE`: a `u16`.
const ESWITCH_MODE: u16 = 25;
/// `DEVLINK_ATTR_PORT_FLAVOUR`: a `u16`.
const PORT_FLAVOUR: u16 = 77;
/// `DEVLINK_ATTR_PORT_NUMBER`.
const PORT_NUMBER: u16 = 78;
/// `DEVLINK_ATTR_INFO_DRIVER_NAME`.
const INFO_DRIVER_NAME: u16 = 98;
/// `DEVLINK_ATTR_INFO_SERIAL_NUMBER`.
const INFO_SERIAL_NUMBER: u16 = 99;
/// `DEVLINK_ATTR_INFO_VERSION_FIXED`: a nest of a name and a value.
const INFO_VERSION_FIXED: u16 = 100;
/// `DEVLINK_ATTR_INFO_VERSION_RUNNING`.
const INFO_VERSION_RUNNING: u16 = 101;
/// `DEVLINK_ATTR_INFO_VERSION_STORED`.
const INFO_VERSION_STORED: u16 = 102;
/// `DEVLINK_ATTR_INFO_VERSION_NAME`.
const INFO_VERSION_NAME: u16 = 103;
/// `DEVLINK_ATTR_INFO_VERSION_VALUE`.
const INFO_VERSION_VALUE: u16 = 104;
/// `DEVLINK_ATTR_PORT_PCI_PF_NUMBER`: a `u16`.
const PORT_PCI_PF_NUMBER: u16 = 127;
/// `DEVLINK_ATTR_PORT_PCI_VF_NUMBER`: a `u16`.
const PORT_PCI_VF_NUMBER: u16 = 128;
/// `DEVLINK_ATTR_INFO_BOARD_SERIAL_NUMBER`.
const INFO_BOARD_SERIAL_NUMBER: u16 = 146;
/// `DEVLINK_ATTR_PORT_EXTERNAL`: a `u8`.
const PORT_EXTERNAL: u16 = 149;
/// `DEVLINK_ATTR_PORT_CONTROLLER_NUMBER`.
const PORT_CONTROLLER_NUMBER: u16 = 150;

/// The devlink family's id once read: 0 until then (as the netdev family's).
static DEVLINK_ID: AtomicU16 = AtomicU16::new(0);

/// The devlink family's id: `EOPNOTSUPP` for a kernel without devlink.
fn devlink_id() -> io::Result<u16> {
    cached_family(&DEVLINK_ID, "devlink")
}

/// The longest bus or device name sent: the kernel's own are a few dozen bytes.
const NAME_MAX: usize = 255;

/// Refuses a handle the kernel could not name: an empty part, a NUL (the kernel would read the
/// name only up to it, and answer for another instance) or a part past [`NAME_MAX`]. `ENODEV`,
/// as for an instance this namespace cannot see.
fn checked(handle: &DevlinkHandle) -> io::Result<()> {
    let bad = |part: &str| part.is_empty() || part.len() > NAME_MAX || part.contains('\0');
    if bad(&handle.bus) || bad(&handle.device) {
        return Err(io::Error::from_raw_os_error(libc::ENODEV));
    }
    Ok(())
}

/// A request body naming instance `handle`.
fn handle_body(cmd: u8, handle: &DevlinkHandle) -> Vec<u8> {
    let mut body = Vec::new();
    netlink::push_str(&mut body, BUS_NAME, &handle.bus);
    netlink::push_str(&mut body, DEV_NAME, &handle.device);
    genl_body(cmd, VERSION, &body)
}

/// A reply's instance.
fn handle_of(a: &[u8]) -> DevlinkHandle {
    let text = |ty| attr(a, ty).map(text_of).unwrap_or_default();
    DevlinkHandle::new(text(BUS_NAME), text(DEV_NAME))
}

/// `DEVLINK_CMD_PORT_GET` dumped: every port of every instance this namespace sees.
pub(crate) fn devlink_ports() -> io::Result<Vec<DevlinkPort>> {
    let mut all = Vec::new();
    netlink::request(NETLINK_GENERIC, devlink_id()?, Scope::Dump, &genl_body(CMD_PORT_GET, VERSION, &[]), |reply| {
        all.extend(port_of(genl_attrs(reply)));
        Ok(())
    })?;
    Ok(all)
}

/// A port reply's port: `None` without its index.
fn port_of(a: &[u8]) -> Option<DevlinkPort> {
    let mut p = DevlinkPort::default();
    p.handle = handle_of(a);
    p.index = attr(a, PORT_INDEX).and_then(u32_of)?;
    p.flavour = match attr(a, PORT_FLAVOUR).and_then(u16_of) {
        Some(0) => PortFlavour::Physical,
        Some(1) => PortFlavour::Cpu,
        Some(2) => PortFlavour::Dsa,
        Some(3) => PortFlavour::PciPf,
        Some(4) => PortFlavour::PciVf,
        Some(5) => PortFlavour::Virtual,
        Some(6) => PortFlavour::Unused,
        Some(7) => PortFlavour::PciSf,
        Some(other) => PortFlavour::Other(other),
        None => PortFlavour::Other(u16::MAX),
    };
    p.ifindex = attr(a, PORT_NETDEV_IFINDEX).and_then(u32_of);
    p.ifname = attr(a, PORT_NETDEV_NAME).map(text_of);
    p.number = attr(a, PORT_NUMBER).and_then(u32_of);
    p.pf = attr(a, PORT_PCI_PF_NUMBER).and_then(u16_of);
    p.vf = attr(a, PORT_PCI_VF_NUMBER).and_then(u16_of);
    p.controller = attr(a, PORT_CONTROLLER_NUMBER).and_then(u32_of);
    p.external = attr(a, PORT_EXTERNAL).and_then(u8_of).is_some_and(|b| b != 0);
    Some(p)
}

/// `DEVLINK_CMD_ESWITCH_GET` for `handle`: `EPERM` without `CAP_NET_ADMIN`, `ENODEV` for an
/// instance this namespace cannot see, `EOPNOTSUPP` for a driver without an e-switch.
pub(crate) fn devlink_eswitch_mode(handle: &DevlinkHandle) -> io::Result<EswitchMode> {
    checked(handle)?;
    let mut mode = None;
    netlink::request(NETLINK_GENERIC, devlink_id()?, Scope::One, &handle_body(CMD_ESWITCH_GET, handle), |reply| {
        mode = attr(genl_attrs(reply), ESWITCH_MODE).and_then(u16_of);
        Ok(())
    })?;
    mode_of(mode)
}

/// An e-switch reply's mode; `InvalidData` for a reply without one, which no errno describes.
fn mode_of(mode: Option<u16>) -> io::Result<EswitchMode> {
    match mode {
        Some(0) => Ok(EswitchMode::Legacy),
        Some(1) => Ok(EswitchMode::Switchdev),
        Some(other) => Ok(EswitchMode::Other(other)),
        None => Err(io::Error::new(io::ErrorKind::InvalidData, "devlink answered an e-switch without its mode")),
    }
}

/// `DEVLINK_CMD_INFO_GET` for `handle`: `ENODEV` for an instance this namespace cannot see.
pub(crate) fn devlink_info(handle: &DevlinkHandle) -> io::Result<DevlinkInfo> {
    checked(handle)?;
    let mut info = DevlinkInfo::default();
    netlink::request(NETLINK_GENERIC, devlink_id()?, Scope::One, &handle_body(CMD_INFO_GET, handle), |reply| {
        info = info_of(genl_attrs(reply));
        Ok(())
    })?;
    Ok(info)
}

/// An info reply's driver, serials and versions, each list in the driver's order.
fn info_of(a: &[u8]) -> DevlinkInfo {
    let mut info = DevlinkInfo::default();
    info.driver = attr(a, INFO_DRIVER_NAME).map(text_of).unwrap_or_default();
    info.serial = attr(a, INFO_SERIAL_NUMBER).map(text_of);
    info.board_serial = attr(a, INFO_BOARD_SERIAL_NUMBER).map(text_of);
    for (ty, nest) in attrs(a) {
        let list = match ty {
            INFO_VERSION_FIXED => &mut info.fixed,
            INFO_VERSION_RUNNING => &mut info.running,
            INFO_VERSION_STORED => &mut info.stored,
            _ => continue,
        };
        let text = |ty| attr(nest, ty).map(text_of).unwrap_or_default();
        list.push(DevlinkVersion::new(text(INFO_VERSION_NAME), text(INFO_VERSION_VALUE)));
    }
    info
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::{
        BUS_NAME, DEV_NAME, INFO_DRIVER_NAME, INFO_VERSION_NAME, INFO_VERSION_RUNNING, INFO_VERSION_STORED, INFO_VERSION_VALUE, PORT_CONTROLLER_NUMBER, PORT_EXTERNAL, PORT_FLAVOUR, PORT_INDEX,
        PORT_NETDEV_NAME, PORT_PCI_PF_NUMBER, info_of, mode_of, port_of,
    };
    use crate::linux::net::netlink::push_attr;
    use worldports::{EswitchMode, PortFlavour};

    fn text(t: &str) -> Vec<u8> {
        let mut v = t.as_bytes().to_vec();
        v.push(0);
        v
    }

    #[test]
    fn a_handle_the_kernel_could_not_name_is_refused_unsent() {
        use worldports::DevlinkHandle;
        let long = "x".repeat(70_000);
        for (bus, device) in [("pci", long.as_str()), ("pci\0x", "0000:01:00.0"), ("", "0000:01:00.0"), ("pci", "")] {
            let handle = DevlinkHandle::new(bus.into(), device.into());
            assert_eq!(super::devlink_info(&handle).map(drop).map_err(|e| e.raw_os_error()), Err(Some(libc::ENODEV)));
            assert_eq!(super::devlink_eswitch_mode(&handle).map(drop).map_err(|e| e.raw_os_error()), Err(Some(libc::ENODEV)));
        }
    }

    #[test]
    fn a_port_reply_reads_its_instance_flavour_and_controller() {
        let mut a = Vec::new();
        push_attr(&mut a, BUS_NAME, &text("pci"));
        push_attr(&mut a, DEV_NAME, &text("0000:01:00.0"));
        push_attr(&mut a, PORT_INDEX, &65_535u32.to_ne_bytes());
        push_attr(&mut a, PORT_FLAVOUR, &3u16.to_ne_bytes());
        push_attr(&mut a, PORT_NETDEV_NAME, &text("pf0hpf"));
        push_attr(&mut a, PORT_PCI_PF_NUMBER, &0u16.to_ne_bytes());
        push_attr(&mut a, PORT_CONTROLLER_NUMBER, &1u32.to_ne_bytes());
        push_attr(&mut a, PORT_EXTERNAL, &[1]);
        let p = port_of(&a).expect("an index");
        assert_eq!((p.handle.bus.as_str(), p.handle.device.as_str(), p.index), ("pci", "0000:01:00.0", 65_535));
        assert_eq!(
            (p.flavour, p.ifname.as_deref(), p.pf, p.vf, p.controller, p.external),
            (PortFlavour::PciPf, Some("pf0hpf"), Some(0), None, Some(1), true)
        );
        assert!(port_of(&[]).is_none(), "no index, no port");
    }

    #[test]
    fn an_attribute_the_driver_left_out_is_not_made_up() {
        let mut a = Vec::new();
        push_attr(&mut a, PORT_INDEX, &1u32.to_ne_bytes());
        assert_eq!(port_of(&a).map(|p| p.flavour), Some(PortFlavour::Other(u16::MAX)));
        assert_eq!(mode_of(None).map_err(|e| e.kind()), Err(std::io::ErrorKind::InvalidData));
        assert_eq!(mode_of(Some(1)).ok(), Some(EswitchMode::Switchdev));
    }

    #[test]
    fn an_info_reply_keeps_each_version_list_in_order() {
        let version = |name: &str, value: &str| {
            let mut n = Vec::new();
            push_attr(&mut n, INFO_VERSION_NAME, &text(name));
            push_attr(&mut n, INFO_VERSION_VALUE, &text(value));
            n
        };
        let mut a = Vec::new();
        push_attr(&mut a, INFO_DRIVER_NAME, &text("ice"));
        push_attr(&mut a, INFO_VERSION_RUNNING, &version("fw.mgmt", "7.3.4"));
        push_attr(&mut a, INFO_VERSION_RUNNING, &version("fw.app", "1.3.43.0"));
        push_attr(&mut a, INFO_VERSION_STORED, &version("fw.app", "1.3.50.0"));
        let info = info_of(&a);
        assert_eq!((info.driver.as_str(), info.serial.as_deref(), info.running.len()), ("ice", None, 2));
        assert_eq!((info.running_version("fw.app"), info.stored[0].value.as_str()), (Some("1.3.43.0"), "1.3.50.0"));
    }
}
