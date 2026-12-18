//! Builds the small C libraries the loader's set tests load: files that use each other's symbols
//! and do not record the files they need, so that none of them loads alone.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

/// One library to build: its family, its name within the family, its source, and the name
/// within the family of a library it records as needed.
struct Toy {
    family: &'static str,
    name: &'static str,
    source: &'static str,
    needs: Option<&'static str>,
}

const fn toy(family: &'static str, name: &'static str, source: &'static str) -> Toy {
    Toy { family, name, source, needs: None }
}

/// Every library, a family for each test: a test's libraries are loaded by no other test, so the
/// tests hold in one process, in any order. A library that another needs comes before it.
const TOYS: &[Toy] = &[
    toy("circle", "x", "pair_x.c"),
    toy("circle", "y", "pair_y.c"),
    toy("coherent", "x", "pair_x.c"),
    toy("coherent", "y", "pair_y.c"),
    toy("audited", "x", "pair_x.c"),
    toy("audited", "y", "pair_y.c"),
    toy("listed", "x", "pair_x.c"),
    toy("listed", "y", "pair_y.c"),
    toy("scope", "m", "clash_m.c"),
    toy("scope", "n", "clash_n.c"),
    toy("scope", "dep", "bystander_dep.c"),
    Toy {
        family: "scope",
        name: "before",
        source: "bystander.c",
        needs: Some("dep"),
    },
    Toy {
        family: "scope",
        name: "after",
        source: "bystander.c",
        needs: Some("dep"),
    },
    toy("global", "m", "clash_m.c"),
    toy("global", "n", "clash_n.c"),
    toy("global", "dep", "bystander_dep.c"),
    Toy {
        family: "global",
        name: "after",
        source: "bystander.c",
        needs: Some("dep"),
    },
    toy("alone", "a", "user_a.c"),
    toy("alone", "base", "base.c"),
    toy("overlap", "a", "user_a.c"),
    toy("overlap", "t", "user_t.c"),
    toy("overlap", "base", "base.c"),
    toy("missing", "a", "user_a.c"),
    toy("missing", "base", "base.c"),
    toy("second", "x", "pair_x.c"),
    toy("second", "y", "pair_y.c"),
    toy("second", "a", "user_a.c"),
    toy("second", "base", "base.c"),
    toy("again", "x", "pair_x.c"),
    toy("again", "y", "pair_y.c"),
    toy("fork", "x", "pair_x.c"),
    toy("fork", "y", "pair_y.c"),
    toy("fork", "a", "user_a.c"),
    toy("fork", "base", "base.c"),
    toy("rival_first", "a", "user_a.c"),
    toy("rival_first", "rival", "rival.c"),
    toy("rival_first", "base", "base.c"),
    toy("base_first", "a", "user_a.c"),
    toy("base_first", "rival", "rival.c"),
    toy("base_first", "base", "base.c"),
    toy("weak_alone", "weak", "weak.c"),
    toy("weak_alone", "base", "base.c"),
    toy("weak_set", "weak", "weak.c"),
    toy("weak_set", "base", "base.c"),
    toy("refused", "x", "pair_x.c"),
    toy("refused", "y", "pair_y.c"),
    toy("denied", "x", "pair_x.c"),
    toy("denied", "y", "pair_y.c"),
];

/// The file name, and soname, of the library `name` of `family`.
fn soname(family: &str, name: &str) -> String {
    format!("libworldtests_{family}_{name}.so.1")
}

fn build(compiler: &str, sources: &Path, out: &Path, toy: &Toy) {
    let soname = soname(toy.family, toy.name);
    let mut command = Command::new(compiler);
    command.args(["-shared", "-fPIC", "-O1", "-Wl,-z,undefs", "-Wl,-z,now"]);
    command.arg(format!("-Wl,-soname,{soname}")).arg("-o").arg(out.join(&soname)).arg(sources.join(toy.source));
    if let Some(needed) = toy.needs {
        command.arg(format!("-L{}", out.display())).arg(format!("-l:{}", self::soname(toy.family, needed)));
    }
    let status = command
        .status()
        .unwrap_or_else(|e| panic!("the loader's set tests load small C libraries, which `{compiler}` builds (set CC to another C compiler): {e}"));
    assert!(status.success(), "`{compiler}` could not build {soname} from toys/{}", toy.source);
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=toys");
    println!("cargo:rerun-if-env-changed=CC");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR for a build script")).join("toys");
    println!("cargo:rustc-env=WORLD_TESTS_TOYS={}", out.display());
    // A build for another machine runs no test, and the host's compiler builds no library of it.
    if env::var("TARGET").ok() != env::var("HOST").ok() {
        return;
    }
    fs::create_dir_all(&out).expect("the build script's own directory can be written");
    let sources = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR")).join("toys");
    let compiler = env::var("CC").unwrap_or_else(|_| String::from("cc"));
    for toy in TOYS {
        build(&compiler, &sources, &out, toy);
    }
    // cargo and nextest put a build script's search paths on the test binary's library path, so
    // the dynamic linker finds each library by its soname.
    println!("cargo:rustc-link-search=native={}", out.display());
}
