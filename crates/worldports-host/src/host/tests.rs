//! Unit tests of composition and of `Host`'s shape, with no file or kernel call, so they run
//! under Miri.

use core::{mem::size_of_val, time::Duration};
use std::ffi::OsString;

use worldports::{Cells, Clock, Env, Scheduled, Threads, World};

use super::without_paths;
use crate::{Host, ManualClock, Parts, StdEnv, StdFs, SystemClock, parts};

#[derive(Clone)]
struct OneVar;

impl<T: Threads> Scheduled<T> for OneVar {}

impl Env for OneVar {
    fn args_os(&self) -> Vec<OsString> {
        Vec::new()
    }
    fn var_os(&self, key: &str) -> Option<OsString> {
        (key == "SPX_FEED_DIR").then(|| "/srv/feeds".into())
    }
    fn vars(&self) -> Vec<(OsString, OsString)> {
        vec![("SPX_FEED_DIR".into(), "/srv/feeds".into())]
    }
}

#[test]
fn an_empty_block_is_hosts_parts() {
    let w = parts! {};
    assert_eq!((w.clock, w.fs, w.env), (SystemClock, StdFs, StdEnv));
    assert_eq!(size_of_val(&w), size_of::<Cells>(), "a composed world holds only its cells");
    assert_eq!(size_of_val(&Host), 0);
    assert_eq!(Parts::host().cells, Cells::PROCESS);
    assert!(format!("{:?}", w.cells).starts_with("Cells(world "), "`parts!` gives each world its own");
    assert_ne!(w.cells, parts! {}.cells, "each `parts!` world is its own");
}

#[test]
fn named_parts_replace_hosts_and_share_the_tests_clock() {
    let clock = ManualClock::at("2026-12-09T14:30:00Z");
    let w = parts! { env: OneVar, clock: clock.clone() };
    clock.advance(Duration::from_secs(90));
    assert_eq!(w.clock().now().to_string(), "t+90s");
    assert_eq!(w.env().var("SPX_FEED_DIR").as_deref(), Some("/srv/feeds"));
    assert_eq!(w.env().temp_dir().to_str(), Some("/tmp"));
    assert_eq!(w.fs, StdFs);
}

#[test]
fn host_names_its_clock() {
    assert_eq!(format!("{Host:?}"), "Host<SystemClock>");
    assert_eq!(without_paths("a::Feed<b::c::Wall, u64>"), "Feed<Wall, u64>");
    assert_eq!(without_paths("Wall"), "Wall");
    assert_eq!(without_paths("a::Feed<&'static b::Wall, [c::Tick; 2]>"), "Feed<&'static Wall, [Tick; 2]>");
    assert_eq!(Host, Host::default());
    assert_eq!(Host::<SystemClock>::default(), Host);
}
