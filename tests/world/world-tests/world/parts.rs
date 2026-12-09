//! Composition: `parts!` fills each part not named with `Host`'s, and is the full literal.

use std::{cell::RefCell, ffi::OsString, time::Duration};

use outside::{MapEnv, MemFs};
use worldports::{Clock, Env, Fs, ManualClock, Parts, StdEnv, StdFs, SystemClock, World, parts};

#[test]
fn each_key_replaces_one_part_and_leaves_the_others_as_hosts() {
    let env = MapEnv::default();
    env.set("SPX_FEED_DIR", "/srv/feeds");
    let w = parts! { env: env.clone() };
    assert_eq!((w.clock, w.fs), (SystemClock, StdFs));
    assert_eq!(w.env().var("SPX_FEED_DIR").as_deref(), Some("/srv/feeds"));

    let fs = MemFs::default();
    let w = parts! { fs: fs.clone() };
    w.fs().write("/spx.last", "6050.25").expect("in memory");
    assert_eq!(fs.read_to_string("/spx.last").expect("shared"), "6050.25");
    assert_eq!(w.env, StdEnv);
}

#[test]
fn keys_come_in_any_order_with_or_without_a_trailing_comma() {
    let clock = ManualClock::at("2026-12-09T14:30:00Z");
    let a = parts! { env: MapEnv::default(), clock: clock.clone(), fs: MemFs::default(), };
    let b = parts! { fs: MemFs::default(), clock: clock.clone(), env: MapEnv::default() };
    clock.advance(Duration::from_secs(1));
    assert_eq!(a.clock().now(), b.clock().now());
}

#[test]
fn the_macro_writes_the_full_literal() {
    let clock = ManualClock::at("2026-12-09T14:30:00Z");
    let by_macro: Parts<ManualClock> = parts! { clock: clock.clone() };
    let by_literal: Parts<ManualClock> = Parts { clock, fs: StdFs, env: StdEnv };
    assert_eq!((by_macro.fs, by_macro.env), (by_literal.fs, by_literal.env));
    assert_eq!(by_macro.clock().now(), by_literal.clock().now());
}

#[test]
fn the_clock_is_evaluated_before_the_other_parts() {
    let order = RefCell::new(Vec::new());
    let _w = parts! {
        env: { order.borrow_mut().push("env"); StdEnv },
        clock: { order.borrow_mut().push("clock"); SystemClock },
    };
    assert_eq!(*order.borrow(), ["clock", "env"]);
}

/// An environment that is a unit type: a double with nothing to hold.
#[derive(Clone, Copy)]
struct Empty;

impl Env for Empty {
    fn var(&self, _: &str) -> Option<String> {
        None
    }
    fn var_os(&self, _: &str) -> Option<OsString> {
        None
    }
    fn vars(&self) -> Vec<(OsString, OsString)> {
        Vec::new()
    }
}

#[test]
fn a_world_of_zero_sized_parts_is_zero_sized() {
    assert_eq!(size_of::<Parts<SystemClock, StdFs, Empty>>(), 0);
    assert_eq!(parts! { env: Empty }.env().vars(), []);
}
