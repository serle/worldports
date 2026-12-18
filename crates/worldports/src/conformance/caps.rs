//! What a card offers, read through the world: the loopback's features read, an interface and a
//! devlink instance no machine has are refused.

use std::{
    format,
    io::{self, ErrorKind},
    string::String,
};

use super::{Breach, case::Case};
use crate::{DevlinkHandle, Net, World, errno_of};

const NAMETOINDEX: &str = "net.if_nametoindex";
const NETDEV: &str = "net.xdp_features";
const RINGS: &str = "net.ethtool_rings";
const FEATURES: &str = "net.ethtool_features";
const PORTS: &str = "net.devlink_ports";
const ESWITCH: &str = "net.devlink_eswitch_mode";
const INFO: &str = "net.devlink_info";

/// An interface name no machine has.
const NONE: &str = "ct-none0";

/// The kernel's `EOPNOTSUPP`, which a world that does not serve a call never carries.
const EOPNOTSUPP: i32 = 95;

/// Returns `answer` as [`Case::served`] does, but with the kernel's own `EOPNOTSUPP` (a driver or
/// kernel without the feature) kept as an answer: only an `Unsupported` without it is a world
/// that does not serve `call`.
fn kernel_served<C: crate::Clock, T>(case: &Case<C>, call: &'static str, answer: io::Result<T>) -> Result<io::Result<T>, Breach> {
    match answer {
        Err(e) if errno_of(&e) == Some(EOPNOTSUPP) => Ok(Err(e)),
        answer => case.served(call, answer),
    }
}

/// Whether `r` failed with `kind`.
fn failed<T>(r: &io::Result<T>, kind: ErrorKind) -> bool {
    r.as_ref().err().map(io::Error::kind) == Some(kind)
}

/// Checks the capability reads against the loopback and against names no machine has.
///
/// The loopback's XDP features read; its offload features list `loopback` as on and fixed; its
/// rings are `Unsupported` (the loopback has none). Interface `u32::MAX` and interface `ct-none0`
/// are `NotFound` to each interface read. The devlink ports list; on a kernel with devlink (the
/// list served), instance `pci/0000:ff:1f.7` is `NotFound` to the info read and `NotFound` or
/// `PermissionDenied` (the kernel asks `CAP_NET_ADMIN` first) to the e-switch read.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn capabilities_read<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("capabilities_read", w.clock()), w.net());
    let lo = case.setup(NAMETOINDEX, net.if_nametoindex("lo"))?;
    case.setup(NETDEV, net.xdp_features(lo))?;
    let features = case.setup(FEATURES, net.ethtool_features("lo"))?;
    case.ensure(features.iter().any(|f| f.name == "loopback" && f.active && f.fixed), FEATURES, || {
        format!("the loopback's features {features:?} do not show `loopback` on and fixed")
    })?;
    let rings = kernel_served(&case, RINGS, net.ethtool_rings("lo"))?;
    case.ensure(failed(&rings, ErrorKind::Unsupported), RINGS, || format!("the loopback's rings answered {rings:?}, where it has none"))?;
    let none = (
        case.served(NETDEV, net.xdp_features(u32::MAX))?,
        case.served(RINGS, net.ethtool_rings(NONE))?,
        case.served(FEATURES, net.ethtool_features(NONE))?,
    );
    case.ensure(
        failed(&none.0, ErrorKind::NotFound) && failed(&none.1, ErrorKind::NotFound) && failed(&none.2, ErrorKind::NotFound),
        RINGS,
        || format!("an interface no machine has answered {none:?}, where each is `NotFound`"),
    )?;
    if kernel_served(&case, PORTS, net.devlink_ports())?.is_err_and(|e| e.kind() == ErrorKind::Unsupported) {
        return Ok(());
    }
    let nobody = DevlinkHandle::new(String::from("pci"), String::from("0000:ff:1f.7"));
    let info = case.served(INFO, net.devlink_info(&nobody))?;
    case.ensure(failed(&info, ErrorKind::NotFound), INFO, || format!("instance {nobody:?} answered {info:?}, where it is `NotFound`"))?;
    let mode = case.served(ESWITCH, net.devlink_eswitch_mode(&nobody))?;
    case.ensure(failed(&mode, ErrorKind::NotFound) || failed(&mode, ErrorKind::PermissionDenied), ESWITCH, || {
        format!("instance {nobody:?}'s e-switch answered {mode:?}, where it is `NotFound`, or `PermissionDenied` without `CAP_NET_ADMIN`")
    })
}
