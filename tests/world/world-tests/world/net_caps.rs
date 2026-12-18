//! What this machine's cards offer, read through the world: every interface's XDP features,
//! rings and offload features, and every devlink port with its instance's firmware and e-switch.
//! It reads the machine's devices, so it runs only with `test_hw`; run it again in a namespace
//! holding other cards to read those. Each reading is printed for the build
//! log, and the rules every card keeps are checked.

#![cfg(feature = "test_hw")]

use std::{collections::BTreeSet, io::ErrorKind};

use worldports::{DevlinkHandle, Net as _, World as _, errno_of};
use worldports_host::Host;

/// Every interface but the loopback answers its XDP features, its offload features (each named)
/// and its rings (`Unsupported` from a driver with none); every devlink instance a port names
/// answers its driver, and its e-switch mode or a refusal: `PermissionDenied` without
/// `CAP_NET_ADMIN`, `Unsupported` from a driver without an e-switch.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn every_card_reads_what_it_offers() {
    let net = Host.net();
    let interfaces = net.interfaces().expect("the interfaces");
    for name in interfaces.iter().map(|i| i.name.as_str()).filter(|n| *n != "lo") {
        let index = net.if_nametoindex(name).expect("a listed interface");
        let xdp = net.xdp_features(index).expect("its XDP features");
        let rings = net.ethtool_rings(name);
        assert!(rings.as_ref().is_ok() || errno_of(rings.as_ref().expect_err("an error")) == Some(libc::EOPNOTSUPP), "{name}: {rings:?}");
        let features = net.ethtool_features(name).expect("its offload features");
        assert!(features.iter().all(|f| !f.name.is_empty()), "{name}: {features:?}");
        let on: Vec<_> = features.iter().filter(|f| f.active && !f.fixed).map(|f| f.name.as_str()).collect();
        eprintln!("caps {name}: xdp {:?} xsk {:?} meta {:?} zc-segs {:?}", xdp.actions, xdp.xsk, xdp.rx_metadata, xdp.zc_max_segs);
        eprintln!("caps {name}: rings {rings:?}");
        eprintln!("caps {name}: {} features, changeable and on: {on:?}", features.len());
    }
    let ports = net.devlink_ports().expect("the devlink ports");
    let mut instances = BTreeSet::new();
    for p in &ports {
        eprintln!(
            "caps port {}/{} {}: {:?} {:?} number {:?} pf {:?} vf {:?} controller {:?}",
            p.handle.bus, p.handle.device, p.index, p.flavour, p.ifname, p.number, p.pf, p.vf, p.controller
        );
        instances.insert((p.handle.bus.clone(), p.handle.device.clone()));
    }
    for (bus, device) in instances {
        let handle = DevlinkHandle::new(bus, device);
        let info = net.devlink_info(&handle).expect("a listed instance's info");
        assert!(!info.driver.is_empty(), "{handle:?}: {info:?}");
        let fw: Vec<_> = info.running.iter().map(|v| format!("{}={}", v.name, v.value)).collect();
        eprintln!("caps devlink {}/{}: driver {} running {fw:?}", handle.bus, handle.device, info.driver);
        let mode = net.devlink_eswitch_mode(&handle);
        let kind = mode.as_ref().err().map(std::io::Error::kind);
        assert!(mode.is_ok() || matches!(kind, Some(ErrorKind::PermissionDenied | ErrorKind::Unsupported)), "{handle:?}: {mode:?}");
        eprintln!("caps devlink {}/{}: e-switch {mode:?}", handle.bus, handle.device);
    }
}
