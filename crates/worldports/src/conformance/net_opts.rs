//! The socket options a case can check with no capability: the busy-poll options, and
//! zero-copy sends.

use core::time::Duration;
use std::io;

use super::{
    Breach,
    case::{Case, SOON},
    net::{ip_of, loopback},
};
use crate::{Net, SendFlags, SendMeta, SendMsg, SockOpt, TxReport, World};

/// `ENOPROTOOPT`, Linux's number: the answer of a kernel built without the option.
const ENOPROTOOPT: i32 = 92;

/// Checks the three busy-poll options on a UDP socket, as far as a process with no capability
/// can.
///
/// Any process may say how long a receive polls ([`SockOpt::BusyPoll`]), turn the preference
/// off (`PreferBusyPoll(false)`) and set a budget of 0, and may give them when it binds.
/// Turning the preference on and raising the budget need `CAP_NET_ADMIN`: each answers `Ok` to
/// a process that has it and `PermissionDenied` to one that has not, and nothing else. A kernel
/// built without busy polling (`CONFIG_NET_RX_BUSY_POLL`) answers `ENOPROTOOPT` to all five,
/// which the case passes.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn busy_poll_options<W: World>(w: &W) -> Result<(), Breach> {
    const SETSOCKOPT: &str = "net.setsockopt";
    let (case, net) = (Case::new("busy_poll_options", w.clock()), w.net());
    let s = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    let poll = SockOpt::BusyPoll(Duration::from_micros(50));
    let absent = |answer: &io::Result<()>| answer.as_ref().is_err_and(|e| e.raw_os_error() == Some(ENOPROTOOPT));

    let first = case.served(SETSOCKOPT, net.setsockopt(&s, poll))?;
    if absent(&first) {
        for opt in [SockOpt::PreferBusyPoll(false), SockOpt::BusyPollBudget(0), SockOpt::PreferBusyPoll(true), SockOpt::BusyPollBudget(8)] {
            let answer = case.served(SETSOCKOPT, net.setsockopt(&s, opt))?;
            case.ensure(absent(&answer), SETSOCKOPT, || format!("answered {answer:?} for {opt:?}, where {poll:?} was `ENOPROTOOPT`"))?;
        }
        return Ok(());
    }
    case.ensure(first.is_ok(), SETSOCKOPT, || format!("answered {first:?} for {poll:?}, which needs no capability"))?;
    for opt in [SockOpt::PreferBusyPoll(false), SockOpt::BusyPollBudget(0)] {
        let answer = case.served(SETSOCKOPT, net.setsockopt(&s, opt))?;
        case.ensure(answer.is_ok(), SETSOCKOPT, || format!("answered {answer:?} for {opt:?}, which needs no capability"))?;
    }
    for opt in [SockOpt::PreferBusyPoll(true), SockOpt::BusyPollBudget(8)] {
        let answer = case.served(SETSOCKOPT, net.setsockopt(&s, opt))?;
        let as_ruled = answer.as_ref().map_or_else(|e| e.kind() == io::ErrorKind::PermissionDenied, |()| true);
        case.ensure(as_ruled, SETSOCKOPT, || {
            format!("answered {answer:?} for {opt:?}, which is `Ok` with `CAP_NET_ADMIN` and `PermissionDenied` without")
        })?;
    }
    let bound = case.served("net.udp_bind", net.udp_bind(loopback(), &[poll, SockOpt::PreferBusyPoll(false), SockOpt::BusyPollBudget(0)]))?;
    case.ensure(bound.is_ok(), "net.udp_bind", || {
        format!("answered {:?} for the three options no capability is needed for", bound.as_ref().map(drop))
    })
}

/// Checks a zero-copy send over the loopback.
///
/// With [`SockOpt::ZeroCopy`] on, a send with [`SendFlags::ZEROCOPY`] goes whole, and the error
/// queue reports it done as send 0, then the next as send 1. Whether the kernel copied is not checked: the loopback copies, a card may not.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn zero_copy_send<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("zero_copy_send", w.clock()), w.net());
    let rx = case.setup("net.udp_bind", net.udp_bind(loopback(), &[]))?;
    let tx = case.setup("net.udp_bind", net.udp_bind(loopback(), &[SockOpt::ZeroCopy(true)]))?;
    let to = ip_of(net, &case, &rx)?;
    for n in 0..2u32 {
        let meta = SendMeta {
            to: Some(to),
            flags: SendFlags::ZEROCOPY,
            ..SendMeta::default()
        };
        let sent = case.served("net.send_msg", net.send_msg(&tx, &SendMsg { bytes: b"SPX 4500P", meta }))?;
        case.ensure(matches!(sent, Ok(Some(9))), "net.send_msg", || format!("answered {sent:?} for a zero-copy send of 9 bytes"))?;
        let report = case.served("net.recv_errqueue_by", net.recv_errqueue_by(&tx, case.after(SOON)))?;
        case.ensure(
            matches!(&report, Ok(Some(TxReport::ZeroCopyDone { sends, .. })) if sends.first == n && sends.last == n),
            "net.recv_errqueue_by",
            || format!("answered {report:?} after zero-copy send {n}, not that send done"),
        )?;
    }
    Ok(())
}
