//! The busy-poll socket options on the real kernel: the numbers `Host` sets, read back with the
//! C library's `getsockopt`, and what a process without `CAP_NET_ADMIN` is refused.

use std::{
    ffi::c_int,
    fs, io,
    net::{Ipv4Addr, SocketAddr},
    os::fd::{AsFd, AsRawFd},
    time::Duration,
};

use worldports::{SockOpt, World, prelude::*};
use worldports_host::Host;

/// `SO_BUSY_POLL`, `SO_PREFER_BUSY_POLL` and `SO_BUSY_POLL_BUDGET`, Linux's numbers.
const BUSY_POLL: [c_int; 3] = [46, 69, 70];

/// Reads the socket-level option `name` of `fd` as an integer.
fn read(fd: &impl AsFd, name: c_int) -> io::Result<c_int> {
    let (mut value, mut len): (c_int, libc::socklen_t) = (-1, 4);
    // SAFETY: `value` and `len` are live, and `len` is the size of `value`.
    let answered = unsafe { libc::getsockopt(fd.as_fd().as_raw_fd(), libc::SOL_SOCKET, name, (&raw mut value).cast(), &raw mut len) };
    if answered == 0 { Ok(value) } else { Err(io::Error::last_os_error()) }
}

/// Whether this process holds `CAP_NET_ADMIN` (capability 12) in its effective set.
fn is_net_admin() -> bool {
    let status = fs::read_to_string("/proc/self/status").expect("the process's status");
    let effective = status.lines().find_map(|line| line.strip_prefix("CapEff:")).expect("the effective capabilities");
    u64::from_str_radix(effective.trim(), 16).expect("a hexadecimal set") & (1 << 12) != 0
}

#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_busy_poll_options_are_the_kernels() {
    let net = Host.net();
    let socket = net.udp_bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), &[]).expect("a UDP socket");
    let [poll, prefer, budget] = BUSY_POLL;
    assert_eq!((read(&socket, poll).ok(), read(&socket, prefer).ok()), (Some(0), Some(0)), "a new socket polls for no time");

    // How long to poll: any process sets it, and the kernel counts it in microseconds.
    net.setsockopt(&socket, SockOpt::BusyPoll(Duration::from_micros(50))).expect("no capability is needed");
    assert_eq!(read(&socket, poll).ok(), Some(50));
    net.setsockopt(&socket, SockOpt::BusyPoll(Duration::from_secs(1))).expect("no capability is needed");
    assert_eq!(read(&socket, poll).ok(), Some(1_000_000));

    // The preference and the budget: off and 0 for anyone, on and more with `CAP_NET_ADMIN`.
    net.setsockopt(&socket, SockOpt::PreferBusyPoll(false)).expect("no capability is needed");
    net.setsockopt(&socket, SockOpt::BusyPollBudget(0)).expect("no capability is needed");
    let admin = is_net_admin();
    for opt in [SockOpt::PreferBusyPoll(true), SockOpt::BusyPollBudget(8), SockOpt::BusyPollBudget(u16::MAX)] {
        let answer = net.setsockopt(&socket, opt).map_err(|e| e.raw_os_error());
        assert_eq!(answer, if admin { Ok(()) } else { Err(Some(libc::EPERM)) }, "{opt:?}, with CAP_NET_ADMIN: {admin}");
    }
    assert_eq!(read(&socket, prefer).ok(), Some(c_int::from(admin)));
    // The kernel has no read of the budget.
    assert_eq!(read(&socket, budget).map_err(|e| e.raw_os_error()), Err(Some(libc::ENOPROTOOPT)));
}
