//! Conformance of the socket and device calls: a Unix socket pair passing a descriptor, a named
//! listener, and the ethtool call on the loopback every machine has.

use std::{fs, path::Path, process};

use worldports::{FdOf, FdsTruncated, MemfdFlags, World, prelude::*};
use worldports_host::{Host, parts};

use crate::{alike, kernel::counted, shape};

/// A descriptor and bytes over a pair, then over a named socket at `path`.
pub(crate) fn sockets<W: World>(w: &W, path: &Path) -> Vec<String> {
    let os = w.os();
    let (a, b) = os.unix_pair().expect("unix_pair");
    let fd = os.memfd_create(c"passed", MemfdFlags::CLOEXEC).expect("memfd_create");
    let mut out = vec![format!("sent {:?}", os.send_fds(&a, &[&fd], b"hi"))];
    let mut buf = [0u8; 8];
    let got = os.recv_fds(&b, &mut buf, 4);
    out.push(format!("received {:?}", got.as_ref().map(|(n, fds)| (*n, fds.len()))));
    os.send_fds(&a, &[&fd, &fd], b"two").expect("send_fds");
    let cut = os.recv_fds(&b, &mut buf, 1).expect_err("two descriptors into room for one");
    let arrived = cut.get_ref().and_then(|e| e.downcast_ref::<FdsTruncated<FdOf<W>>>()).map(|t| (t.bytes, t.fds.len()));
    out.push(format!("cut to room for one {arrived:?}"));
    let listener = os.unix_bind(path).expect("unix_bind");
    out.push(format!("bound twice {}", shape(&os.unix_bind(path))));
    let c = os.unix_connect(path).expect("unix_connect");
    let s = os.unix_accept(&listener).expect("unix_accept");
    out.push(format!("over the named pair {:?}", os.send_fds(&c, &[], b"x")));
    out.push(format!("read {:?}", os.recv_fds(&s, &mut buf, 0).map(|(n, _)| n)));
    out.push(format!("lo {}", shape(&os.ethtool_drvinfo("lo"))));
    out.push(format!("no such interface {}", shape(&os.ethtool_drvinfo("ct-none0"))));
    out
}

/// Doors: `os.unix_pair`, `os.send_fds`, `os.recv_fds`, `os.unix_bind`, `os.unix_connect`, `os.unix_accept`, `os.ethtool_drvinfo`.
#[test]
#[cfg_attr(miri, ignore = "real sockets")]
fn sockets_answer_alike() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("os-ipc-{}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a directory for the sockets");
    let host = sockets(&Host, &dir.join("host.sock"));
    let composed = sockets(&parts! {}, &dir.join("parts.sock"));
    let over_a_kernel = sockets(&counted(), &dir.join("kernel.sock"));
    fs::remove_dir_all(&dir).expect("clean up");
    assert_eq!(host[2], "cut to room for one Some((3, 1))", "{host:?}");
    alike(&host, &composed);
    alike(&host, &over_a_kernel);
}
