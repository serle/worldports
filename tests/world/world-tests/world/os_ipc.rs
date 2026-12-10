//! Conformance of the device calls: the ethtool call on the loopback every machine has.

use worldports::{World, prelude::*};
use worldports_host::{Host, parts};

use crate::{alike, kernel::counted, shape};

/// The ethtool call on the loopback every machine has, and on an interface no machine has.
pub(crate) fn devices<W: World>(w: &W) -> Vec<String> {
    let os = w.os();
    vec![
        format!("lo {}", shape(&os.ethtool_drvinfo("lo"))),
        format!("no such interface {}", shape(&os.ethtool_drvinfo("ct-none0"))),
    ]
}

/// Doors: `os.ethtool_drvinfo`.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn devices_answer_alike() {
    let host = devices(&Host);
    alike(&host, &devices(&parts! {}));
    alike(&host, &devices(&counted()));
}
