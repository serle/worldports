//! The signal table across a raw `fork`: an inherited subscription answers `Forked`, the child's
//! own subscriptions work, and nothing the child receives reaches the parent's eventfds or a
//! descriptor the child placed on one's number.

use std::{
    env, fs,
    io::{Read, Write},
    os::fd::{AsRawFd, FromRawFd, RawFd},
    path::PathBuf,
    process,
    sync::{
        OnceLock,
        atomic::{AtomicI32, Ordering::Relaxed},
    },
};

use worldports::{AsDescriptor, Forked, Signal, Signals, prelude::*};
use worldports_host::{Host, LibcOs, LibcSubscription};

use super::rt;
use crate::{alone, net::soon, net_messages::in_a_child};

/// The parent's subscription, which the child inherits.
static INHERITED: OnceLock<LibcSubscription> = OnceLock::new();
/// Its eventfd's number in the parent.
static NUMBER: AtomicI32 = AtomicI32::new(-1);
/// The log the daemon child opens.
static LOG: OnceLock<PathBuf> = OnceLock::new();

/// The descriptor number `sub` names in this process.
fn number(sub: &LibcSubscription) -> RawFd {
    AsDescriptor::<LibcOs>::as_descriptor(sub).fd().expect("the parent's eventfd").as_raw_fd()
}

/// In a forked child, the inherited subscription answers `Forked` and names no descriptor; a
/// new one works; and the parent's subscription is not woken by the child's signal.
///
/// Doors: the slot table.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_subscription_inherited_by_a_fork_is_refused_and_a_new_one_works() {
    if !alone() {
        return;
    }
    let sig = rt(21);
    let sub = INHERITED.get_or_init(|| Host.signals().subscribe(sig).expect("subscribe"));
    assert!(in_a_child(|| {
        let s = Host.signals();
        let inherited = INHERITED.get().expect("set before the fork");
        let refused = s.recv(inherited).is_err_and(|e| e.get_ref().is_some_and(|e| e.is::<Forked>()));
        let no_fd = AsDescriptor::<LibcOs>::as_descriptor(inherited).fd().is_err();
        let Ok(own) = s.subscribe(rt(21)) else { return false };
        let raised = s.raise(rt(21)).is_ok();
        refused && no_fd && raised && matches!(s.recv_by(&own, soon(&Host)), Ok(Some(_)))
    }));
    assert_eq!(Host.signals().recv(sub).expect("recv"), None, "the child's signal woke the parent");
}

/// A raw-forked daemon that closes its descriptors and opens its log on an eventfd's number,
/// then receives the signal: the log holds only what the child wrote, the parent is not woken,
/// and the child's first subscription leaves the log open.
///
/// Doors: the slot table.
#[test]
#[cfg_attr(miri, ignore = "fork")]
fn a_daemons_log_on_an_inherited_number_is_never_written() {
    if !alone() {
        return;
    }
    let sub = Host.signals().subscribe(Signal::HUP).expect("subscribe");
    NUMBER.store(number(&sub), Relaxed);
    let log = LOG.get_or_init(|| env::temp_dir().join(format!("worldports-daemon-{}.log", process::id())));
    assert!(in_a_child(|| {
        let n = NUMBER.load(Relaxed);
        let log = LOG.get().expect("set before the fork");
        let Ok(file) = fs::File::create(log) else { return false };
        // SAFETY: the child closes its copy of the eventfd's number, which only the inherited
        // table names, and places the log there, as a daemon reopening its streams does.
        if unsafe { libc::dup2(file.as_raw_fd(), n) } != n {
            return false;
        }
        // SAFETY: `n` now holds a descriptor this code placed, owned from here on.
        let mut placed = unsafe { fs::File::from_raw_fd(n) };
        if placed.write_all(b"started\n").is_err() {
            return false;
        }
        let s = Host.signals();
        let survived = s.raise(Signal::HUP).is_ok();
        let Ok(own) = s.subscribe(Signal::HUP) else { return false };
        let woke = s.raise(Signal::HUP).is_ok() && matches!(s.recv_by(&own, soon(&Host)), Ok(Some(_)));
        // SAFETY: `n` is the log this code placed; `F_GETFD` reads its flags only.
        let open = unsafe { libc::fcntl(n, libc::F_GETFD) } != -1;
        let mut text = String::new();
        let read = fs::File::open(log).and_then(|mut f| f.read_to_string(&mut text)).is_ok();
        survived && woke && open && read && text == "started\n"
    }));
    let _ = fs::remove_file(log);
    assert_eq!(Host.signals().recv(&sub).expect("recv"), None, "the child's signal woke the parent");
}
