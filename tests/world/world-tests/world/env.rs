//! Conformance of the environment.
//!
//! Doors: `env.var`, `env.var_os`, `env.vars`, `env.temp_dir`.

use std::path::PathBuf;

use outside::Bench;
use worldports::{Env, World};
use worldports_host::Host;

use crate::on_every_world;

fn reads_agree<W: World>(w: &W, world: &str) {
    let env = w.env();
    assert_eq!(env.var("WORLDPORTS_NEVER_SET"), None, "{world}");
    assert_eq!(env.var_os("WORLDPORTS_NEVER_SET"), None, "{world}");
    for (key, value) in env.vars() {
        if let (Some(k), Some(v)) = (key.to_str(), value.to_str()) {
            assert_eq!(env.var(k).as_deref(), Some(v), "{world}: `vars` and `var` agree on {k}");
        }
    }
    let expected = env.var_os("TMPDIR").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    assert_eq!(env.temp_dir(), expected, "{world}");
}

#[test]
fn every_read_agrees_with_the_others() {
    on_every_world!(reads_agree);
}

#[test]
fn host_lists_the_variables_it_reads() {
    // Cargo and nextest set it for every test they run.
    let key = "CARGO_MANIFEST_DIR";
    let value = Host.env().var_os(key).expect("the test runner sets CARGO_MANIFEST_DIR");
    assert!(Host.env().vars().contains(&(key.into(), value)), "`vars` lists {key}");
}

#[test]
fn a_replaced_environment_is_all_the_program_sees() {
    let bench = Bench::new();
    bench.env.set("SPX_FEED_DIR", "/srv/feeds");
    bench.env.set("TMPDIR", "/srv/tmp");
    assert_eq!(bench.env().var("SPX_FEED_DIR").as_deref(), Some("/srv/feeds"));
    assert_eq!(bench.env().temp_dir(), PathBuf::from("/srv/tmp"));
    assert_eq!(bench.env().vars().len(), 2);
}
